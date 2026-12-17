use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use maxos_fdt::Fdt;
use maxos_fdt::tree::Tree;

use crate::*;

/// QEMU's `virt` tree (shared with maxos-fdt's tests).
const QEMU_VIRT: &[u8] = include_bytes!("../../../libs/fdt/testdata/qemu-virt.dtb");

fn d(ty: u32, start: u64, pages: u64) -> MemDesc {
    MemDesc { ty, start, pages }
}

#[test]
fn kernel_header() {
    let mut h = vec![0u8; 64];
    h[16..24].copy_from_slice(KERNEL_MAGIC);
    h[24..32].copy_from_slice(&(1u64 << 20).to_le_bytes());
    h[32..40].copy_from_slice(&1u64.to_le_bytes());
    let k = KernelHeader::parse(&h, 4096).unwrap();
    assert_eq!((k.mem_size, k.version), (1 << 20, 1));
    assert_eq!(KernelHeader::parse(&h[..63], 4096), Err(ImageError::TooShort));
    // Memory size smaller than the file, or absurdly large.
    assert_eq!(KernelHeader::parse(&h, 2 << 20), Err(ImageError::BadSize));
    let mut big = h.clone();
    big[24..32].copy_from_slice(&(1u64 << 40).to_le_bytes());
    assert_eq!(KernelHeader::parse(&big, 4096), Err(ImageError::BadSize));
    let mut v2 = h.clone();
    v2[32] = 2;
    assert_eq!(KernelHeader::parse(&v2, 4096), Err(ImageError::BadVersion));
    h[16] = b'X';
    assert_eq!(KernelHeader::parse(&h, 4096), Err(ImageError::BadMagic));
}

/// A table with a valid header and checksum.
fn sdt(sig: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = vec![0u8; 36];
    v[..4].copy_from_slice(sig);
    v.extend_from_slice(body);
    let len = v.len() as u32;
    v[4..8].copy_from_slice(&len.to_le_bytes());
    let sum = v.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    v[9] = 0u8.wrapping_sub(sum);
    v
}

fn madt_bytes() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&0xfee0_0000u32.to_le_bytes());
    b.extend_from_slice(&1u32.to_le_bytes());
    for (id, flags) in [(0u8, 1u32), (1, 1), (2, 0)] {
        b.extend_from_slice(&[0, 8, id, id]);
        b.extend_from_slice(&flags.to_le_bytes());
    }
    b.extend_from_slice(&[1, 12, 2, 0]);
    b.extend_from_slice(&0xfec0_0000u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    sdt(b"APIC", &b)
}

#[test]
fn acpi_tables() {
    let m = acpi::parse_madt(&madt_bytes()).unwrap();
    assert_eq!(m.lapic_addr, 0xfee0_0000);
    // The disabled CPU is skipped.
    assert_eq!(m.cpus, [0, 1]);
    assert_eq!(
        m.ioapics,
        [acpi::IoApic {
            id: 2,
            addr: 0xfec0_0000,
            gsi_base: 0
        }]
    );
    // A corrupt checksum or the wrong signature is refused.
    let mut bad = madt_bytes();
    bad[40] ^= 1;
    assert_eq!(acpi::parse_madt(&bad), None);
    assert_eq!(acpi::parse_madt(&sdt(b"FACP", &[0; 8])), None);

    let mut e = Vec::new();
    e.extend_from_slice(&[0u8; 8]);
    e.extend_from_slice(&0xb000_0000u64.to_le_bytes());
    e.extend_from_slice(&[0, 0, 0, 0xff, 0, 0, 0, 0]);
    let r = acpi::parse_mcfg(&sdt(b"MCFG", &e));
    assert_eq!(
        r,
        [acpi::EcamRange {
            base: 0xb000_0000,
            segment: 0,
            start_bus: 0,
            end_bus: 0xff
        }]
    );

    let mut x = Vec::new();
    x.extend_from_slice(&0x1000u64.to_le_bytes());
    x.extend_from_slice(&0x2000u64.to_le_bytes());
    assert_eq!(acpi::xsdt_entries(&sdt(b"XSDT", &x)), [0x1000, 0x2000]);

    let mut rsdp = vec![0u8; 36];
    rsdp[..8].copy_from_slice(b"RSD PTR ");
    rsdp[15] = 2;
    rsdp[20..24].copy_from_slice(&36u32.to_le_bytes());
    rsdp[24..32].copy_from_slice(&0x7fe0_0000u64.to_le_bytes());
    let s1 = rsdp[..20].iter().fold(0u8, |a, &b| a.wrapping_add(b));
    rsdp[8] = 0u8.wrapping_sub(s1);
    let s2 = rsdp.iter().fold(0u8, |a, &b| a.wrapping_add(b));
    rsdp[32] = 0u8.wrapping_sub(s2);
    assert_eq!(acpi::rsdp_xsdt(&rsdp), Some(0x7fe0_0000));
    rsdp[24] ^= 1;
    assert_eq!(acpi::rsdp_xsdt(&rsdp), None);
}

#[test]
fn synthetic_x86_tree() {
    let m = acpi::parse_madt(&madt_bytes()).unwrap();
    let blob = x86_tree(Some(&m)).to_blob();
    let f = Fdt::new(&blob).unwrap();
    let uart = f.find_compatible("maxos,uart16550").next().unwrap();
    assert_eq!(uart.reg().next(), Some((0x3f8, 8)));
    assert!(f.find_path("/serial@3f8").is_some());
    let apic = f.find_compatible("maxos,apic").next().unwrap();
    assert_eq!(apic.reg().next(), Some((0xfee0_0000, 0x1000)));
    let io = f.find_compatible("maxos,ioapic").next().unwrap();
    assert_eq!(io.reg().next(), Some((0xfec0_0000, 0x1000)));
    assert_eq!(io.prop_u32("maxos,gsi-base"), Some(0));
    assert!(f.find_path("/cpus/cpu@1").is_some());
    // Without ACPI: the architectural defaults.
    let blob = x86_tree(None).to_blob();
    let f = Fdt::new(&blob).unwrap();
    assert!(f.find_path("/apic@fee00000").is_some());
    assert!(f.find_path("/ioapic@fec00000").is_some());
    // Patched like the real loader does: memory comes from the UEFI map.
    let mut t = x86_tree(None);
    patch(&mut t, &info());
    let blob = t.to_blob();
    let f = Fdt::new(&blob).unwrap();
    assert_eq!(f.bootargs(), "scale=150 kbd=fr");
    assert_eq!(f.memory_regions().count(), 2);
}

#[test]
fn extra_reservations() {
    let mut v = vec![(0x5c30_0000, 0x5c38_0000)];
    add_reserved(&mut v, &[(0x5c38_0000, 0x5c39_0000), (0, 0x10_0000)]);
    assert_eq!(v, [(0, 0x10_0000), (0x5c30_0000, 0x5c39_0000)]);
}

/// A memory map shaped like EDK2's on QEMU `virt` (512 MiB at 1 GiB).
fn edk2_like() -> Vec<MemDesc> {
    vec![
        d(mem::MMIO, 0x0400_0000, 0x4000),
        d(mem::CONVENTIONAL, 0x4000_0000, 0x1000),
        d(mem::LOADER_DATA, 0x4100_0000, 0x100),
        d(mem::BOOT_SERVICES_DATA, 0x4110_0000, 0x200),
        d(mem::CONVENTIONAL, 0x4130_0000, 0x1b000),
        d(mem::ACPI_RECLAIM, 0x5c30_0000, 0x10),
        d(mem::RUNTIME_SERVICES_DATA, 0x5c31_0000, 0x40),
        d(mem::RUNTIME_SERVICES_CODE, 0x5c35_0000, 0x30),
        d(mem::BOOT_SERVICES_CODE, 0x5c38_0000, 0x800),
        d(mem::RESERVED, 0x5cb8_0000, 0x10),
        d(mem::RUNTIME_SERVICES_DATA, 0x5f00_0000, 0x10),
        d(mem::ACPI_NVS, 0x5f01_0000, 0x10),
        d(mem::BOOT_SERVICES_DATA, 0x5f02_0000, 0xfe0),
        d(mem::UNUSABLE, 0x7000_0000, 0),
    ]
}

#[test]
fn memory_map_to_reserved() {
    let r = reserved_ranges(&edk2_like());
    // ACPI reclaim + runtime data + runtime code are adjacent: one range. MMIO and empty
    // entries are not reservations. `ram_ranges` leaves out the RESERVED hole at 0x5cb8_0000.
    assert_eq!(
        r,
        [
            (0x5c30_0000, 0x5c38_0000),
            (0x5cb8_0000, 0x5cb9_0000),
            (0x5f00_0000, 0x5f02_0000)
        ]
    );
    // Overlapping and unsorted input still merges.
    let r = reserved_ranges(&[
        d(mem::RESERVED, 0x3000, 2),
        d(mem::PAL_CODE, 0x1000, 3),
        d(mem::PERSISTENT, 0x9000, 1),
    ]);
    assert_eq!(r, [(0x1000, 0x5000), (0x9000, 0xa000)]);
    // Absurd sizes saturate instead of wrapping.
    let r = reserved_ranges(&[d(mem::RESERVED, u64::MAX - 4095, u64::MAX)]);
    assert_eq!(r, [(u64::MAX - 4095, u64::MAX)]);
    // The allocation-free variant agrees, and says when its buffer is too small.
    let mut buf = [(0, 0); 16];
    let n = reserved_ranges_into(edk2_like().into_iter(), &mut buf).unwrap();
    assert_eq!(&buf[..n], reserved_ranges(&edk2_like()).as_slice());
    let mut tiny = [(0, 0); 2];
    assert_eq!(
        reserved_ranges_into(edk2_like().into_iter(), &mut tiny),
        None
    );
    assert_eq!(
        ram_ranges(&edk2_like()),
        [(0x4000_0000, 0x5cb8_0000), (0x5f00_0000, 0x6000_0000)]
    );
}

#[test]
fn kernel_placement() {
    let map = edk2_like();
    let size = 2 * MIB + EARLY_SLACK;
    // First conventional region is 16 MiB: too small; the next starts 2 MiB aligned.
    let a = place_kernel(&map, size).unwrap();
    assert_eq!(a, 0x4140_0000);
    assert_eq!(a % (2 * MIB), 0);
    // Never across a 1 GiB boundary: a region straddling one gets the second block.
    let m = [d(mem::CONVENTIONAL, GIB - 4 * MIB, (8 * MIB) / PAGE)];
    assert_eq!(place_kernel(&m, 6 * MIB), None);
    let m = [d(mem::CONVENTIONAL, GIB - 4 * MIB, (12 * MIB) / PAGE)];
    assert_eq!(place_kernel(&m, 6 * MIB), Some(GIB));
    // Adjacent free entries are one region.
    let m = [
        d(mem::CONVENTIONAL, 0x4000_0000, 0x100),
        d(mem::CONVENTIONAL, 0x4010_0000, 0x700),
    ];
    assert_eq!(place_kernel(&m, 8 * MIB), Some(0x4000_0000));
    assert_eq!(place_kernel(&[], 1), None);
    assert_eq!(
        place_kernel(&[d(mem::CONVENTIONAL, u64::MAX - 4095, 1)], 4096),
        None
    );
}

#[test]
fn cmdline_file() {
    assert_eq!(
        cmdline(b"# MaxOS boot arguments\nscale=150  res=1920x1200\n\n kbd=fr # layout\r\n"),
        "scale=150 res=1920x1200 kbd=fr"
    );
    assert_eq!(cmdline(b""), "");
    assert_eq!(cmdline(b"a\xffb c"), "c");
    assert_eq!(wanted_res("x res=1024x768 y"), Some((1024, 768)));
    assert_eq!(wanted_res("res=big"), None);
}

#[test]
fn gop_formats() {
    assert_eq!(gop_format(gop::BGR_RESERVED_8, [0; 3]), Some("x8r8g8b8"));
    assert_eq!(gop_format(gop::RGB_RESERVED_8, [0; 3]), Some("x8b8g8r8"));
    assert_eq!(
        gop_format(gop::BIT_MASK, [0xff0000, 0xff00, 0xff]),
        Some("x8r8g8b8")
    );
    assert_eq!(
        gop_format(gop::BIT_MASK, [0xf800, 0x7e0, 0x1f]),
        Some("r5g6b5")
    );
    assert_eq!(
        gop_format(gop::BIT_MASK, [0x3ff00000, 0xffc00, 0x3ff]),
        None
    );
    assert_eq!(gop_format(gop::BLT_ONLY, [0; 3]), None);
}

fn info() -> BootInfo {
    BootInfo {
        bootargs: String::from("scale=150 kbd=fr"),
        initrd: Some((0x5000_0000, 0x5054_5000)),
        framebuffer: Some(Framebuffer {
            base: 0x5800_0000,
            size: 1280 * 800 * 4,
            width: 1280,
            height: 800,
            stride: 5120,
            format: "x8r8g8b8",
        }),
        reserved: reserved_ranges(&edk2_like()),
        ram: ram_ranges(&edk2_like()),
        loader_ticks: 123_456,
        trampoline: 0,
    }
}

#[test]
fn patched_qemu_tree_reads_back() {
    let blob = patch_blob(QEMU_VIRT, &info()).unwrap();
    // Read with the kernel's parser.
    let f = Fdt::new(&blob).unwrap();
    assert_eq!(f.bootargs(), "scale=150 kbd=fr");
    assert_eq!(f.initrd(), Some((0x5000_0000, 0x5054_5000)));
    assert_eq!(
        f.chosen().unwrap().prop_u64("maxos,loader-ticks"),
        Some(123_456)
    );
    let fb = f.find_compatible("simple-framebuffer").next().unwrap();
    assert_eq!(fb.name(), "framebuffer@58000000");
    assert_eq!(fb.reg().next(), Some((0x5800_0000, 1280 * 800 * 4)));
    assert_eq!(
        (
            fb.prop_u32("width"),
            fb.prop_u32("height"),
            fb.prop_u32("stride")
        ),
        (Some(1280), Some(800), Some(5120))
    );
    assert_eq!(fb.prop_str("format"), Some("x8r8g8b8"));
    let rsv: Vec<_> = f.mem_reservations().collect();
    assert_eq!(
        rsv,
        [
            (0x5c30_0000, 0x8_0000),
            (0x5cb8_0000, 0x1_0000),
            (0x5f00_0000, 0x2_0000)
        ]
    );
    // The firmware's memory node is kept (not replaced by the UEFI map).
    assert_eq!(
        f.memory_regions().collect::<Vec<_>>(),
        [(0x4000_0000, 0x2000_0000)]
    );
    // Everything else is untouched.
    let orig = Fdt::new(QEMU_VIRT).unwrap();
    let names = |f: &Fdt<'_>| {
        f.nodes()
            .map(|n| String::from(n.name()))
            .collect::<Vec<_>>()
    };
    let mut want = names(&orig);
    want.push(String::from("framebuffer@58000000"));
    let mut got = names(&f);
    want.sort();
    got.sort();
    assert_eq!(got, want);
    // Patching twice is idempotent (one framebuffer, no duplicate reservations).
    let again = patch_blob(&blob, &info()).unwrap();
    assert_eq!(again, blob);
}

#[test]
fn patch_without_framebuffer_initrd_or_memory_node() {
    let mut t = Tree::from_blob(QEMU_VIRT).unwrap();
    t.root.children.retain(|n| !n.name.starts_with("memory"));
    let mut i = info();
    i.framebuffer = None;
    i.initrd = None;
    i.reserved.clear();
    patch(&mut t, &i);
    let blob = t.to_blob();
    let f = Fdt::new(&blob).unwrap();
    assert!(f.find_compatible("simple-framebuffer").next().is_none());
    assert_eq!(f.initrd(), None);
    assert_eq!(f.mem_reservations().count(), 0);
    // A memory node rebuilt from the UEFI map.
    assert_eq!(
        f.memory_regions().collect::<Vec<_>>(),
        [(0x4000_0000, 0x1cb8_0000), (0x5f00_0000, 0x0100_0000)]
    );
    assert!(f.find_path("/memory@40000000").is_some());
}

#[test]
fn hostile_firmware_tree() {
    assert!(patch_blob(&QEMU_VIRT[..100], &info()).is_err());
    assert!(patch_blob(b"not a device tree at all", &info()).is_err());
    let mut bad = QEMU_VIRT.to_vec();
    bad[0x40] = 0x7f;
    assert!(patch_blob(&bad, &info()).is_err());
}

#[test]
fn gop_mode_choice() {
    let ramfb = [(0, 640, 480), (1, 800, 600), (2, 1024, 768)];
    // EDK2's ramfb starts at 800x600: the largest is better for a desktop.
    assert_eq!(pick_mode(&ramfb, 1, None), Some(2));
    assert_eq!(pick_mode(&ramfb, 1, Some((640, 480))), Some(0));
    // A wanted mode that is not offered: the automatic choice.
    assert_eq!(pick_mode(&ramfb, 1, Some((1280, 800))), Some(2));
    // Never larger than AUTO_MAX on its own, but on request yes.
    let big = [(0, 1280, 800), (1, 3840, 2160), (2, 1920, 1080)];
    assert_eq!(pick_mode(&big, 0, None), Some(2));
    assert_eq!(pick_mode(&big, 0, Some((3840, 2160))), Some(1));
    // Nothing usable: keep the current mode.
    assert_eq!(pick_mode(&[], 3, None), Some(3));
}

#[test]
fn intx_gsi_prefers_prt() {
    let mut p = [[u32::MAX; 4]; 32];
    p[3] = [19, 20, 21, 22];
    assert_eq!(crate::intx_gsi(Some(&p), 3, 1), 19);
    assert_eq!(crate::intx_gsi(Some(&p), 3, 4), 22);
    // slot without entry -> q35 rule (slot 5 pin A: 20 + ((5 + 0) & 3) = 21)
    assert_eq!(crate::intx_gsi(Some(&p), 5, 1), 21);
    assert_eq!(crate::intx_gsi(None, 3, 1), 20 + (3 & 3));
}
