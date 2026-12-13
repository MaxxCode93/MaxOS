//! The pure half of the MaxOS UEFI loader (x86_64): everything that can be decided without
//! calling the firmware, so it is tested on the host.
//!
//! * [`KernelHeader`] — the `MAXOSKRN` header of `kernel.bin` (size with `.bss`);
//! * [`acpi`] — MADT / MCFG / XSDT parsing (APIC layout, PCI ECAM) from raw table bytes;
//! * [`x86_tree`] — the synthetic device tree (memory comes later, from [`patch`]);
//! * [`add_reserved`] — extra reservations (low 1 MiB, boot page tables);
//! * [`reserved_ranges`] — UEFI memory map → physical ranges the kernel must leave alone
//!   (runtime services, ACPI, reserved, ...), merged;
//! * [`place_kernel`] — a 2 MiB aligned address for the kernel plus room for its early
//!   allocator, inside one 1 GiB block (what the kernel's boot page tables can map);
//! * [`cmdline`] — the ESP's `vibeos/cmdline.txt` → `bootargs`;
//! * [`patch`] — the firmware's device tree + what the loader knows → the tree handed to the
//!   kernel (`/chosen` bootargs and initrd, `simple-framebuffer` from GOP, `/memreserve/`).

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

use alloc::string::String;
use alloc::vec::Vec;

use vibe_fdt::DtbError;
use vibe_fdt::tree::{Tree, reg};

#[cfg(test)]
mod tests;

pub const PAGE: u64 = 4096;
const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Room the kernel's early (bump) allocator gets right after its image (one byte of frame
/// metadata per page of RAM: 16 MiB covers 64 GiB).
pub const EARLY_SLACK: u64 = 16 * MIB;

/// Magic at offset 16 of `kernel.bin`.
pub const KERNEL_MAGIC: &[u8; 8] = b"MAXOSKRN";
/// Bytes of the `kernel.bin` header the loader reads first.
pub const HEADER_LEN: usize = 64;
/// Largest memory footprint (with `.bss`) the loader accepts for the kernel.
pub const MAX_KERNEL_MEM: u64 = 256 * MIB;

/// The `kernel.bin` header: offset 0 `jmp`, 0x10 `MAXOSKRN`, 0x18 u64 memory size of the
/// image with `.bss` and stack, 0x20 u64 header version (1). Code starts at 0x40.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KernelHeader {
    /// Bytes from the load address to the end of the image in memory (with `.bss`).
    pub mem_size: u64,
    pub version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    TooShort,
    BadMagic,
    /// `mem_size` smaller than the file, or larger than [`MAX_KERNEL_MEM`].
    BadSize,
    BadVersion,
}

impl KernelHeader {
    /// `hdr`: at least the first [`HEADER_LEN`] bytes of the file; `file_len`: its size.
    pub fn parse(hdr: &[u8], file_len: u64) -> Result<KernelHeader, ImageError> {
        if hdr.len() < HEADER_LEN || file_len < HEADER_LEN as u64 {
            return Err(ImageError::TooShort);
        }
        if &hdr[16..24] != KERNEL_MAGIC {
            return Err(ImageError::BadMagic);
        }
        let u64_at = |o: usize| u64::from_le_bytes(hdr[o..o + 8].try_into().unwrap());
        let h = KernelHeader {
            mem_size: u64_at(24),
            version: u64_at(32),
        };
        if h.version != 1 {
            return Err(ImageError::BadVersion);
        }
        if h.mem_size < file_len || h.mem_size > MAX_KERNEL_MEM {
            return Err(ImageError::BadSize);
        }
        Ok(h)
    }
}

/// UEFI memory types (`EFI_MEMORY_TYPE`).
pub mod mem {
    pub const RESERVED: u32 = 0;
    pub const LOADER_CODE: u32 = 1;
    pub const LOADER_DATA: u32 = 2;
    pub const BOOT_SERVICES_CODE: u32 = 3;
    pub const BOOT_SERVICES_DATA: u32 = 4;
    pub const RUNTIME_SERVICES_CODE: u32 = 5;
    pub const RUNTIME_SERVICES_DATA: u32 = 6;
    pub const CONVENTIONAL: u32 = 7;
    pub const UNUSABLE: u32 = 8;
    pub const ACPI_RECLAIM: u32 = 9;
    pub const ACPI_NVS: u32 = 10;
    pub const MMIO: u32 = 11;
    pub const MMIO_PORT_SPACE: u32 = 12;
    pub const PAL_CODE: u32 = 13;
    pub const PERSISTENT: u32 = 14;
    pub const UNACCEPTED: u32 = 15;
}

/// One memory map entry (the fields of `EFI_MEMORY_DESCRIPTOR` the loader uses).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemDesc {
    pub ty: u32,
    pub start: u64,
    pub pages: u64,
}

impl MemDesc {
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.pages.saturating_mul(PAGE))
    }

    /// RAM the kernel may use once boot services are gone.
    pub fn is_free_after_exit(&self) -> bool {
        matches!(
            self.ty,
            mem::LOADER_CODE
                | mem::LOADER_DATA
                | mem::BOOT_SERVICES_CODE
                | mem::BOOT_SERVICES_DATA
                | mem::CONVENTIONAL
        )
    }

    /// Memory that must stay untouched (firmware runtime, ACPI tables and NVS, reserved,
    /// unusable...). MMIO ranges are not RAM and are left to the device tree.
    pub fn must_reserve(&self) -> bool {
        !self.is_free_after_exit() && !matches!(self.ty, mem::MMIO | mem::MMIO_PORT_SPACE)
    }
}

/// Sorted, merged `[start, end)` ranges of everything [`MemDesc::must_reserve`] says.
pub fn reserved_ranges(map: &[MemDesc]) -> Vec<(u64, u64)> {
    let mut v: Vec<(u64, u64)> = map
        .iter()
        .filter(|d| d.must_reserve() && d.pages > 0)
        .map(|d| (d.start, d.end()))
        .collect();
    merge(&mut v);
    v
}

/// [`reserved_ranges`] without allocating (between the last `GetMemoryMap` and
/// `ExitBootServices` nothing may allocate): into `out`, returns how many, or `None` if
/// `out` is too small.
pub fn reserved_ranges_into(
    map: impl Iterator<Item = MemDesc>,
    out: &mut [(u64, u64)],
) -> Option<usize> {
    let mut n = 0;
    for d in map.filter(|d| d.must_reserve() && d.pages > 0) {
        *out.get_mut(n)? = (d.start, d.end());
        n += 1;
    }
    let v = &mut out[..n];
    v.sort_unstable();
    let mut k = 0;
    for i in 0..n {
        if k > 0 && v[i].0 <= v[k - 1].1 {
            v[k - 1].1 = v[k - 1].1.max(v[i].1);
        } else {
            v[k] = v[i];
            k += 1;
        }
    }
    Some(k)
}

/// Adds `extra` `[start, end)` ranges to `v` and merges (low memory, the boot page tables).
pub fn add_reserved(v: &mut Vec<(u64, u64)>, extra: &[(u64, u64)]) {
    v.extend_from_slice(extra);
    merge(v);
}

/// Sorted, merged ranges of RAM (everything except MMIO and `RESERVED` holes such as the PCI
/// ECAM and 64-bit windows), for a tree without memory nodes.
pub fn ram_ranges(map: &[MemDesc]) -> Vec<(u64, u64)> {
    let mut v: Vec<(u64, u64)> = map
        .iter()
        .filter(|d| {
            !matches!(d.ty, mem::RESERVED | mem::MMIO | mem::MMIO_PORT_SPACE) && d.pages > 0
        })
        .map(|d| (d.start, d.end()))
        .collect();
    merge(&mut v);
    v
}

fn merge(v: &mut Vec<(u64, u64)>) {
    v.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(v.len());
    for &(s, e) in v.iter() {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    *v = out;
}

/// Lowest address where `size` bytes (2 MiB aligned start) fit in one free region of the map
/// without crossing a 1 GiB boundary (the kernel's boot page tables map the kernel's 1 GiB
/// block only, and its early allocator works inside it).
pub fn place_kernel(map: &[MemDesc], size: u64) -> Option<u64> {
    const ALIGN: u64 = 2 * MIB;
    let mut free: Vec<(u64, u64)> = map
        .iter()
        .filter(|d| d.ty == mem::CONVENTIONAL)
        .map(|d| (d.start, d.end()))
        .collect();
    merge(&mut free);
    for (s, e) in free {
        let mut a = s.checked_add(ALIGN - 1)? & !(ALIGN - 1);
        while a.checked_add(size)? <= e {
            let last = a + size - 1;
            if a / GIB == last / GIB {
                return Some(a);
            }
            // Next 1 GiB block.
            a = (a / GIB + 1) * GIB;
        }
    }
    None
}

/// `bootargs` from the ESP's command-line file: `#` comments and blank lines dropped, lines
/// joined with spaces, whitespace collapsed. Non-UTF-8 bytes are skipped.
pub fn cmdline(file: &[u8]) -> String {
    let text = String::from_utf8_lossy(file);
    let mut out = String::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        for w in line.split_whitespace() {
            if w.contains('\u{fffd}') {
                continue;
            }
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    out
}

/// `res=WxH` in a command line.
pub fn wanted_res(bootargs: &str) -> Option<(u32, u32)> {
    let v = bootargs
        .split_whitespace()
        .find_map(|t| t.strip_prefix("res="))?;
    let (w, h) = v.split_once(['x', 'X'])?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// The largest screen the loader picks on its own (the desktop's comfortable maximum).
pub const AUTO_MAX: (u32, u32) = (1920, 1200);

/// Which GOP mode to use, from `(mode number, width, height)` of the usable modes: exactly
/// `wanted` (`res=WxH`) if offered; else the largest within [`AUTO_MAX`] (firmware defaults
/// are conservative: EDK2 starts ramfb at 800x600); else the current one (`None` = keep).
pub fn pick_mode(
    modes: &[(u32, u32, u32)],
    current: u32,
    wanted: Option<(u32, u32)>,
) -> Option<u32> {
    if let Some((w, h)) = wanted
        && let Some(m) = modes.iter().find(|m| (m.1, m.2) == (w, h))
    {
        return Some(m.0);
    }
    modes
        .iter()
        .filter(|m| m.1 <= AUTO_MAX.0 && m.2 <= AUTO_MAX.1)
        .max_by_key(|m| (m.1 as u64 * m.2 as u64, m.1, m.0 == current))
        .map(|m| m.0)
        .or(Some(current))
}

/// A linear framebuffer from GOP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pub base: u64,
    pub size: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// `simple-framebuffer` format name (`x8r8g8b8`, `x8b8g8r8`).
    pub format: &'static str,
}

/// GOP pixel formats (`EFI_GRAPHICS_PIXEL_FORMAT`).
pub mod gop {
    pub const RGB_RESERVED_8: u32 = 0;
    pub const BGR_RESERVED_8: u32 = 1;
    pub const BIT_MASK: u32 = 2;
    pub const BLT_ONLY: u32 = 3;
}

/// The `simple-framebuffer` format of a GOP mode (`None`: no linear framebuffer, or a layout
/// simplefb cannot describe). Masks are `[red, green, blue]` for `BIT_MASK`.
pub fn gop_format(pixel_format: u32, masks: [u32; 3]) -> Option<&'static str> {
    match pixel_format {
        // Memory B, G, R, X: a little-endian 0xXXRRGGBB.
        gop::BGR_RESERVED_8 => Some("x8r8g8b8"),
        gop::RGB_RESERVED_8 => Some("x8b8g8r8"),
        gop::BIT_MASK => match masks {
            [0x00ff_0000, 0x0000_ff00, 0x0000_00ff] => Some("x8r8g8b8"),
            [0x0000_00ff, 0x0000_ff00, 0x00ff_0000] => Some("x8b8g8r8"),
            [0xf800, 0x07e0, 0x001f] => Some("r5g6b5"),
            _ => None,
        },
        _ => None,
    }
}

/// What the loader hands the kernel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BootInfo {
    pub bootargs: String,
    /// System image `[start, end)`.
    pub initrd: Option<(u64, u64)>,
    pub framebuffer: Option<Framebuffer>,
    /// From the UEFI memory map ([`reserved_ranges`]).
    pub reserved: Vec<(u64, u64)>,
    /// RAM from the memory map, used only if the tree has no memory node.
    pub ram: Vec<(u64, u64)>,
    /// TSC value when the loader started (`/chosen/vibeos,loader-ticks`).
    pub loader_ticks: u64,
    /// Physical base of 4 pages below 640 KiB reserved for the AP trampoline
    /// (`/cpus/maxos,trampoline`); 0 = none.
    pub trampoline: u64,
}

/// Applies `info` to the firmware's tree (see the module docs). Existing `/chosen` initrd,
/// bootargs and `simple-framebuffer` nodes are replaced: the loader's are the truth.
pub fn patch(tree: &mut Tree, info: &BootInfo) {
    let (ac, sc) = tree.root.child_cells();
    let has_memory = tree.root.children.iter().any(|n| {
        n.prop("device_type")
            .is_some_and(|v| v.split(|&c| c == 0).next() == Some(b"memory".as_slice()))
    });
    if !has_memory && !info.ram.is_empty() {
        let base = info.ram[0].0;
        let mut name = String::from("memory@");
        push_hex(&mut name, base);
        let m = tree.root.child_or_insert(&name);
        m.set_str("device_type", "memory");
        let regs: Vec<(u64, u64)> = info.ram.iter().map(|&(s, e)| (s, e - s)).collect();
        m.set_prop("reg", &reg(ac, sc, &regs));
    }
    if info.trampoline != 0 {
        tree.ensure("/cpus").set_u64("maxos,trampoline", info.trampoline);
    }
    let ch = tree.ensure("/chosen");
    ch.remove_children("framebuffer");
    // A `reg` below /chosen is read with /chosen's cells: make them the root's.
    ch.set_u32("#address-cells", ac);
    ch.set_u32("#size-cells", sc);
    ch.set_prop("ranges", &[]);
    ch.set_str("bootargs", &info.bootargs);
    match info.initrd {
        Some((s, e)) => {
            ch.set_u64("linux,initrd-start", s);
            ch.set_u64("linux,initrd-end", e);
        }
        None => {
            ch.remove_prop("linux,initrd-start");
            ch.remove_prop("linux,initrd-end");
        }
    }
    ch.set_u64("vibeos,loader-ticks", info.loader_ticks);
    if let Some(fb) = info.framebuffer {
        let mut name = String::from("framebuffer@");
        push_hex(&mut name, fb.base);
        let n = ch.child_or_insert(&name);
        n.set_str("compatible", "simple-framebuffer");
        n.set_prop("reg", &reg(ac, sc, &[(fb.base, fb.size)]));
        n.set_u32("width", fb.width);
        n.set_u32("height", fb.height);
        n.set_u32("stride", fb.stride);
        n.set_str("format", fb.format);
        n.set_str("status", "okay");
    }
    for &(s, e) in &info.reserved {
        let r = (s, e - s);
        if !tree.reservations.contains(&r) {
            tree.reservations.push(r);
        }
    }
}

/// Parses, patches and serialises: the blob the kernel receives.
pub fn patch_blob(dtb: &[u8], info: &BootInfo) -> Result<Vec<u8>, DtbError> {
    let mut t = Tree::from_blob(dtb)?;
    patch(&mut t, info);
    Ok(t.to_blob())
}

fn push_hex(s: &mut String, v: u64) {
    const D: &[u8; 16] = b"0123456789abcdef";
    let digits = (64 - v.leading_zeros()).div_ceil(4).max(1);
    for i in (0..digits).rev() {
        s.push(D[((v >> (4 * i)) & 0xf) as usize] as char);
    }
}

// ---- ACPI (pure parsing of raw table bytes) ---------------------------------------------------

/// The parts of ACPI the loader turns into device tree nodes. All functions take the bytes of
/// a table the firmware already put in memory; nothing here touches memory by address.
pub mod acpi {
    use alloc::vec::Vec;

    fn le32(b: &[u8], o: usize) -> u32 {
        u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
    }
    fn le64(b: &[u8], o: usize) -> u64 {
        u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
    }

    /// An IOAPIC entry of the MADT.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct IoApic {
        pub id: u8,
        pub addr: u32,
        pub gsi_base: u32,
    }

    /// What the loader needs from the MADT.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct Madt {
        pub lapic_addr: u64,
        /// APIC ids of the enabled (or online-capable) CPUs.
        pub cpus: Vec<u32>,
        pub ioapics: Vec<IoApic>,
    }

    /// One MCFG allocation: the ECAM window of buses `start_bus ..= end_bus`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct EcamRange {
        pub base: u64,
        pub segment: u16,
        pub start_bus: u8,
        pub end_bus: u8,
    }

    /// The bytes of an ACPI structure add up to 0 (mod 256).
    pub fn checksum_ok(t: &[u8]) -> bool {
        t.iter().fold(0u8, |a, &b| a.wrapping_add(b)) == 0
    }

    /// Physical address of the XSDT from an ACPI 2.0+ RSDP (`rsdp`: its 36 bytes).
    pub fn rsdp_xsdt(rsdp: &[u8]) -> Option<u64> {
        if rsdp.len() < 36 || &rsdp[..8] != b"RSD PTR " || !checksum_ok(&rsdp[..20]) {
            return None;
        }
        if rsdp[15] < 2 {
            return None;
        }
        let len = le32(rsdp, 20) as usize;
        if len < 36 || len > rsdp.len() || !checksum_ok(&rsdp[..len]) {
            return None;
        }
        let x = le64(rsdp, 24);
        (x != 0).then_some(x)
    }

    /// Validates the common 36-byte header of a table of signature `sig`: returns its bytes
    /// trimmed to the declared length. `t` may be longer than the table.
    fn table<'a>(t: &'a [u8], sig: &[u8; 4]) -> Option<&'a [u8]> {
        if t.len() < 36 || &t[..4] != sig {
            return None;
        }
        let len = le32(t, 4) as usize;
        if len < 36 || len > t.len() {
            return None;
        }
        let t = &t[..len];
        checksum_ok(t).then_some(t)
    }

    /// Physical addresses of the tables an XSDT lists.
    pub fn xsdt_entries(t: &[u8]) -> Vec<u64> {
        let Some(t) = table(t, b"XSDT") else {
            return Vec::new();
        };
        (36..t.len().saturating_sub(7))
            .step_by(8)
            .map(|o| le64(t, o))
            .filter(|&a| a != 0)
            .collect()
    }

    /// The MADT: local APIC address (with the 64-bit override), enabled CPUs, IOAPICs.
    pub fn parse_madt(t: &[u8]) -> Option<Madt> {
        let t = table(t, b"APIC")?;
        if t.len() < 44 {
            return None;
        }
        let mut m = Madt {
            lapic_addr: le32(t, 36) as u64,
            ..Madt::default()
        };
        let mut off = 44;
        while off + 2 <= t.len() {
            let ty = t[off];
            let l = t[off + 1] as usize;
            if l < 2 || off + l > t.len() {
                break;
            }
            match ty {
                // Processor Local APIC: flags bit 0 enabled, bit 1 online capable.
                0 if l >= 8 => {
                    if le32(t, off + 4) & 3 != 0 {
                        m.cpus.push(t[off + 3] as u32);
                    }
                }
                1 if l >= 12 => m.ioapics.push(IoApic {
                    id: t[off + 2],
                    addr: le32(t, off + 4),
                    gsi_base: le32(t, off + 8),
                }),
                // Local APIC address override.
                5 if l >= 12 => m.lapic_addr = le64(t, off + 4),
                // Processor Local x2APIC.
                9 if l >= 16 => {
                    if le32(t, off + 8) & 3 != 0 {
                        m.cpus.push(le32(t, off + 4));
                    }
                }
                _ => {}
            }
            off += l;
        }
        Some(m)
    }

    /// The MCFG allocations (PCI ECAM windows).
    pub fn parse_mcfg(t: &[u8]) -> Vec<EcamRange> {
        let Some(t) = table(t, b"MCFG") else {
            return Vec::new();
        };
        let mut v = Vec::new();
        let mut off = 44;
        while off + 16 <= t.len() {
            v.push(EcamRange {
                base: le64(t, off),
                segment: u16::from_le_bytes([t[off + 8], t[off + 9]]),
                start_bus: t[off + 10],
                end_bus: t[off + 11],
            });
            off += 16;
        }
        v
    }
}

/// The synthetic device tree of an x86_64 machine, as the kernel expects it (decisions 21 and
/// 30 of `MaxOS_PROYECTO.md`): `/serial@3f8` (`maxos,uart16550`, an I/O port) named by
/// `/chosen/stdout-path`, `/cpus`, `maxos,apic` (local APIC) and one `maxos,ioapic` per
/// IOAPIC. Without a MADT the architectural defaults are used (LAPIC 0xFEE00000, one IOAPIC at
/// 0xFEC00000, one CPU). Memory, initrd, bootargs and the framebuffer come from [`patch`].
pub fn x86_tree(madt: Option<&acpi::Madt>) -> Tree {
    x86_tree_pci(madt, &[], None)
}

/// Big-endian 32-bit cells of a device-tree property.
fn cells(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|c| c.to_be_bytes()).collect()
}

/// PCI-1 (decision 50): BAR windows of the host bridge. They only have to *contain* what the
/// firmware assigned (the kernel's keep mode, `drivers/pci/scan.rs`): if a memory BAR falls
/// outside, the kernel renumbers everything and moves the VGA BAR that holds the GOP
/// framebuffer. Wide on purpose; values from OVMF q35 (to be checked with `info pci`).
const PCI_MEM32: (u64, u64) = (0x8000_0000, 0xfc00_0000 - 0x8000_0000);
const PCI_MEM64: (u64, u64) = (0x8_0000_0000, 0xf5_0000_0000);

/// INTx routing on QEMU q35 (ICH9 LPC, `hw/isa/lpc_ich9.c`), as GSI of the IOAPIC.
/// `pin` is 1..=4 (INTA..INTD). Slots 0-24 use PIRQ E-H: GSI = 20 + ((slot + pin0) & 3).
/// Slot 30 (DMI-PCI bridge): 20 + pin0. Slots 25-29 and 31 use the chip's D25IR..D31IR
/// registers (default INTx -> PIRQ x): 16 + pin0 (UNVERIFIED in the QEMU source).
/// q35 only: other chipsets (VirtualBox, real hardware) need the ACPI `_PRT`.
fn q35_intx_gsi(dev: u32, pin: u32) -> u32 {
    let p = pin - 1;
    match dev {
        0..=24 => 20 + ((dev + p) & 3),
        30 => 20 + p,
        _ => 16 + p,
    }
}

/// INTx GSI of `(slot, pin 1..=4)`: the ACPI `_PRT` table read by the loader (A17, decision 61)
/// when it has a valid entry (GSI < 256), the q35 rule otherwise.
pub fn intx_gsi(prt: Option<&[[u32; 4]; 32]>, dev: u32, pin: u32) -> u32 {
    prt.and_then(|t| t.get(dev as usize).map(|s| s[(pin - 1) as usize & 3]))
        .filter(|&g| g < 256)
        .unwrap_or_else(|| q35_intx_gsi(dev, pin))
}

/// [`x86_tree`] plus a `pci-host-ecam-generic` node for the first MCFG range (INTx only,
/// parent of the interrupt map = the first IOAPIC, GSI + 32 numbering of decision 14).
pub fn x86_tree_pci(
    madt: Option<&acpi::Madt>,
    ecam: &[acpi::EcamRange],
    prt: Option<&[[u32; 4]; 32]>,
) -> Tree {
    let mut t = Tree::new();
    t.root.set_u32("#address-cells", 2);
    t.root.set_u32("#size-cells", 2);
    t.root.set_str("compatible", "maxos,x86_64");
    t.root.set_str("model", "MaxOS x86_64 (UEFI)");
    let (ac, sc) = t.root.child_cells();

    let lapic = madt
        .map(|m| m.lapic_addr)
        .filter(|&a| a != 0)
        .unwrap_or(0xfee0_0000);
    let mut ioapics: Vec<acpi::IoApic> = madt.map(|m| m.ioapics.clone()).unwrap_or_default();
    if ioapics.is_empty() {
        ioapics.push(acpi::IoApic {
            id: 0,
            addr: 0xfec0_0000,
            gsi_base: 0,
        });
    }
    let mut cpus: Vec<u32> = madt.map(|m| m.cpus.clone()).unwrap_or_default();
    if cpus.is_empty() {
        cpus.push(0);
    }

    {
        let n = t.root.child_or_insert("serial@3f8");
        n.set_str("compatible", "maxos,uart16550");
        n.set_prop("reg", &reg(ac, sc, &[(0x3f8, 8)]));
        n.set_str("status", "okay");
    }
    {
        let mut name = String::from("apic@");
        push_hex(&mut name, lapic);
        let n = t.root.child_or_insert(&name);
        n.set_str("compatible", "maxos,apic");
        n.set_prop("reg", &reg(ac, sc, &[(lapic, 0x1000)]));
    }
    for (ioi, io) in ioapics.iter().enumerate() {
        let mut name = String::from("ioapic@");
        push_hex(&mut name, io.addr as u64);
        let n = t.root.child_or_insert(&name);
        n.set_str("compatible", "maxos,ioapic");
        n.set_prop("reg", &reg(ac, sc, &[(io.addr as u64, 0x1000)]));
        n.set_u32("maxos,gsi-base", io.gsi_base);
        n.set_u32("maxos,id", io.id as u32);
        if ioi == 0 {
            // Parent of the PCI `interrupt-map` (3 cells: type 0, GSI, flags).
            n.set_u32("phandle", 1);
            n.set_prop("interrupt-controller", &[]);
            n.set_u32("#interrupt-cells", 3);
            n.set_u32("#address-cells", 0);
        }
    }
    if let (Some(r), Some(_)) = (ecam.first(), ioapics.first()) {
        let mut name = String::from("pci@");
        push_hex(&mut name, r.base);
        let n = t.root.child_or_insert(&name);
        n.set_str("compatible", "pci-host-ecam-generic");
        n.set_str("device_type", "pci");
        let len = ((r.end_bus as u64) - (r.start_bus as u64) + 1) << 20;
        n.set_prop("reg", &cells(&[(r.base >> 32) as u32, r.base as u32, (len >> 32) as u32, len as u32]));
        n.set_prop("bus-range", &cells(&[r.start_bus as u32, r.end_bus as u32]));
        n.set_u32("#address-cells", 3);
        n.set_u32("#size-cells", 2);
        n.set_u32("#interrupt-cells", 1);
        // child (3 cells) + parent (2) + size (2); space code in bits 24-25: 2 = mem32, 3 = mem64.
        let mut ranges = Vec::new();
        for (space, (base, size)) in [(2u32, PCI_MEM32), (3u32, PCI_MEM64)] {
            ranges.extend(cells(&[
                space << 24,
                (base >> 32) as u32,
                base as u32,
                (base >> 32) as u32,
                base as u32,
                (size >> 32) as u32,
                size as u32,
            ]));
        }
        n.set_prop("ranges", &ranges);
        n.set_prop("interrupt-map-mask", &cells(&[0xf800, 0, 0, 7]));
        let mut map = Vec::new();
        for dev in 0..32u32 {
            for pin in 1..=4u32 {
                let gsi = intx_gsi(prt, dev, pin);
                // child unit address (3) + pin (1) + parent phandle (1) + parent specifier (3)
                map.extend(cells(&[dev << 11, 0, 0, pin, 1, 0, gsi, 4]));
            }
        }
        n.set_prop("interrupt-map", &map);
    }
    {
        let c = t.ensure("/cpus");
        c.set_u32("#address-cells", 1);
        c.set_u32("#size-cells", 0);
        for id in &cpus {
            let mut name = String::from("cpu@");
            push_hex(&mut name, *id as u64);
            let n = c.child_or_insert(&name);
            n.set_str("device_type", "cpu");
            n.set_str("compatible", "maxos,x86_64");
            n.set_u32("reg", *id);
        }
    }
    t.ensure("/chosen").set_str("stdout-path", "/serial@3f8");
    t
}

#[cfg(test)]
mod q35_intx_gsi_tests {
    use super::q35_intx_gsi;

    #[test]
    fn matches_qemu_q35_routing() {
        // Observed with QEMU 10.0 (virtio-blk at 00:03.0 raised IOAPIC pin 23).
        assert_eq!(q35_intx_gsi(3, 1), 23);
        assert_eq!(q35_intx_gsi(2, 1), 22);
        // Rotation with the pin and wrap-around inside PIRQ E-H (GSI 20..=23).
        assert_eq!(q35_intx_gsi(0, 1), 20);
        assert_eq!(q35_intx_gsi(0, 4), 23);
        assert_eq!(q35_intx_gsi(1, 4), 20);
        assert_eq!(q35_intx_gsi(24, 2), 21);
        // Special slots.
        assert_eq!(q35_intx_gsi(30, 3), 22);
        assert_eq!(q35_intx_gsi(31, 1), 16);
        assert_eq!(q35_intx_gsi(25, 4), 19);
    }

    #[test]
    fn always_in_ioapic_pin_range() {
        for dev in 0..32 {
            for pin in 1..=4 {
                let g = q35_intx_gsi(dev, pin);
                assert!((16..=23).contains(&g), "dev {dev} pin {pin} -> {g}");
            }
        }
    }
}

#[cfg(test)]
mod trampoline_prop_tests {
    use super::*;

    #[test]
    fn patch_publishes_the_trampoline_pages_only_when_there_are_some() {
        let mut t = x86_tree(None);
        patch(&mut t, &BootInfo::default());
        assert!(t.ensure("/cpus").prop("maxos,trampoline").is_none());
        let info = BootInfo { trampoline: 0x9_c000, ..Default::default() };
        patch(&mut t, &info);
        assert_eq!(
            t.ensure("/cpus").prop("maxos,trampoline").map(|v| v.to_vec()),
            Some(0x9_c000u64.to_be_bytes().to_vec())
        );
    }
}

/// S5 (dec. 146): the loader paints the boot splash and stays silent unless the command line asks for
/// text. Same rule as the kernel's `splash_wanted()`: neither `screenlog` nor `nosplash`.
pub fn splash_wanted(bootargs: &str) -> bool {
    !bootargs.split_whitespace().any(|t| t == "screenlog" || t == "nosplash")
}

#[cfg(test)]
mod splash_wanted_tests {
    use super::splash_wanted;

    #[test]
    fn the_splash_is_the_default() {
        assert!(splash_wanted(""));
        assert!(splash_wanted("debug ps2 smptest maxcpus=2 usblog=6023,2048,12882cef"));
        assert!(splash_wanted("splash"));
    }

    #[test]
    fn screenlog_and_nosplash_keep_the_text() {
        assert!(!splash_wanted("debug ps2 screenlog screenpause=15"));
        assert!(!splash_wanted("nosplash"));
        assert!(!splash_wanted("ps2 nosplash debug"));
    }

    #[test]
    fn only_whole_words_count() {
        assert!(splash_wanted("screenlogger=1 my-nosplash"));
    }
}
