//! MaxOS UEFI loader (`EFI/BOOT/BOOTX64.EFI`, x86_64): loads the kernel (and, if present, the
//! system image) from the EFI System Partition, builds the synthetic device tree and the boot
//! page tables, exits boot services and enters the kernel in 64-bit long mode.
//!
//! Files on the ESP: `\\maxos\\kernel.bin` (flat kernel, header `MAXOSKRN`, linked at
//! `0xFFFFFFFF80000000`), `\\maxos\\system.img` (optional initrd), `\\maxos\\cmdline.txt`
//! (optional kernel command line). The device tree is built from scratch (`maxos_efi::x86_tree`:
//! UART, CPUs, APIC and IOAPIC from ACPI's MADT) and patched with `maxos_efi::patch` (memory,
//! `bootargs`, initrd, GOP framebuffer, `/memreserve/`). The kernel is entered with the System V
//! registers of decision 4: `rdi` = device tree, `rsi` = kernel physical address, `rdx` = TSC,
//! `rcx` = 0; interrupts off, boot tables in `CR3`.
//!
//! Messages go to the UEFI console (which OVMF mirrors on the serial port) until boot services
//! exit; failures print a reason and return to the firmware.

#![no_std]
#![no_main]

extern crate alloc;

mod efi;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use core::arch::asm;
use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use efi::{BootServices, Guid, Handle, Status, SystemTable};
use maxos_efi::{BootInfo, Framebuffer, HEADER_LEN, KernelHeader, MemDesc, PAGE, acpi};

/// S5: the kernel's splash renderer (pure, no allocation), shared so the loader paints the same logo.
#[path = "../../../kernel/src/console/splash_render.rs"]
#[allow(dead_code)]
mod splash_render;

/// `EFI_MEMORY_TYPE` of everything the loader allocates.
const LOADER_DATA: u32 = maxos_efi::mem::LOADER_DATA;

static ST: AtomicPtr<SystemTable> = AtomicPtr::new(ptr::null_mut());
/// Boot services are gone: no console, no allocation.
static EXITED: AtomicBool = AtomicBool::new(false);
/// S5 (dec. 146): while the splash is on screen the loader prints nothing; `fail` and the
/// panic handler clear it so an error is always visible.
static QUIET: AtomicBool = AtomicBool::new(true);

fn st() -> &'static SystemTable {
    // SAFETY: set once at entry to the firmware's system table, which outlives the loader.
    unsafe { &*ST.load(Ordering::Relaxed) }
}

fn bs() -> &'static BootServices {
    // SAFETY: boot services are valid until `ExitBootServices`; callers check `EXITED`.
    unsafe { &*st().boot_services }
}

// ---- console --------------------------------------------------------------------------------

fn print(s: &str) {
    if EXITED.load(Ordering::Relaxed) || QUIET.load(Ordering::Relaxed) {
        return;
    }
    let out = st().con_out;
    if out.is_null() {
        return;
    }
    let mut buf = [0u16; 128];
    let mut n = 0;
    let flush = |buf: &mut [u16; 128], n: &mut usize| {
        buf[*n] = 0;
        // SAFETY: `out` is the firmware console; the buffer is NUL-terminated UCS-2.
        unsafe { ((*out).output_string)(out, buf.as_ptr()) };
        *n = 0;
    };
    for c in s.chars() {
        if c == '\n' {
            buf[n] = b'\r' as u16;
            n += 1;
        }
        buf[n] = if (c as u32) < 0x10000 {
            c as u16
        } else {
            b'?' as u16
        };
        n += 1;
        if n >= buf.len() - 3 {
            flush(&mut buf, &mut n);
        }
    }
    if n > 0 {
        flush(&mut buf, &mut n);
    }
}

/// Message builder without `core::fmt` (keeps the loader small).
struct Msg(String);

impl Msg {
    fn new(s: &str) -> Msg {
        let mut m = Msg(String::from("MaxOS loader: "));
        m.0.push_str(s);
        m
    }
    fn s(mut self, s: &str) -> Msg {
        self.0.push_str(s);
        self
    }
    fn d(mut self, mut v: u64) -> Msg {
        let mut b = [0u8; 20];
        let mut i = b.len();
        loop {
            i -= 1;
            b[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.0
            .push_str(core::str::from_utf8(&b[i..]).unwrap_or("?"));
        self
    }
    fn x(mut self, v: u64) -> Msg {
        const D: &[u8; 16] = b"0123456789abcdef";
        self.0.push_str("0x");
        let digits = (64 - v.leading_zeros()).div_ceil(4).max(1);
        for i in (0..digits).rev() {
            self.0.push(D[((v >> (4 * i)) & 0xf) as usize] as char);
        }
        self
    }
    fn line(mut self) {
        self.0.push('\n');
        print(&self.0);
    }
}

fn fail(what: &str, s: Status) -> Status {
    crate::QUIET.store(false, core::sync::atomic::Ordering::Relaxed);
    Msg::new("error: ")
        .s(what)
        .s(" (")
        .s(efi::status_name(s))
        .s(")")
        .line();
    if s == efi::SUCCESS {
        efi::LOAD_ERROR
    } else {
        s
    }
}

// ---- memory ---------------------------------------------------------------------------------

/// Pool allocator over boot services (only until they exit).
struct Pool;

unsafe impl GlobalAlloc for Pool {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if EXITED.load(Ordering::Relaxed) || l.align() > 4096 {
            return ptr::null_mut();
        }
        // Pool memory is 8-byte aligned; larger alignments over-allocate and keep the pool
        // pointer just below the returned block.
        let extra = if l.align() > 8 { l.align() } else { 0 };
        let mut p: *mut u8 = ptr::null_mut();
        // SAFETY: plain boot-services call with a valid out pointer.
        let s = unsafe { (bs().allocate_pool)(LOADER_DATA, l.size() + extra, &mut p) };
        if s != efi::SUCCESS || p.is_null() {
            return ptr::null_mut();
        }
        if extra == 0 {
            return p;
        }
        let a = (p as usize + extra) & !(l.align() - 1);
        // SAFETY: `a - 8 >= p` (a is at least 8 bytes past p) and inside the allocation.
        unsafe { ((a - 8) as *mut *mut u8).write(p) };
        a as *mut u8
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if EXITED.load(Ordering::Relaxed) {
            return;
        }
        let base = if l.align() > 8 {
            // SAFETY: written by `alloc` just below the block.
            unsafe { ((p as usize - 8) as *const *mut u8).read() }
        } else {
            p
        };
        // SAFETY: `base` came from AllocatePool.
        unsafe { (bs().free_pool)(base) };
    }
}

#[global_allocator]
static ALLOC: Pool = Pool;

/// Pages from the firmware (`LoaderData`): anywhere, or at `at`.
fn alloc_pages(bytes: u64, at: Option<u64>) -> Result<u64, Status> {
    let pages = bytes.div_ceil(PAGE) as usize;
    let mut addr = at.unwrap_or(0);
    let ty = if at.is_some() {
        efi::ALLOCATE_ADDRESS
    } else {
        efi::ALLOCATE_ANY_PAGES
    };
    // SAFETY: boot-services call with a valid out pointer.
    let s = unsafe { (bs().allocate_pages)(ty, LOADER_DATA, pages, &mut addr) };
    if s == efi::SUCCESS { Ok(addr) } else { Err(s) }
}

/// Allocates `bytes` of memory whose last byte is at or below `max` (UEFI `AllocateMaxAddress`):
/// memory a real-mode CPU can reach. The pages are `LOADER_DATA`.
fn alloc_pages_below(bytes: u64, max: u64) -> Result<u64, Status> {
    let pages = bytes.div_ceil(PAGE) as usize;
    let mut addr = max;
    // SAFETY: boot-services call with a valid out pointer.
    let s = unsafe {
        (bs().allocate_pages)(efi::ALLOCATE_MAX_ADDRESS, LOADER_DATA, pages, &mut addr)
    };
    if s == efi::SUCCESS { Ok(addr) } else { Err(s) }
}

/// A raw memory map in `buf`: `(bytes used, map key, descriptor size)`. Allocates only to
/// grow `buf` (then the map is fetched again), so the key is valid when this returns.
fn raw_map(buf: &mut Vec<u8>) -> Result<(usize, usize, usize), Status> {
    loop {
        let mut size = buf.len();
        let (mut key, mut dsize, mut ver) = (0usize, 0usize, 0u32);
        // SAFETY: `buf` is writable for `size` bytes; out pointers are valid.
        let s = unsafe {
            (bs().get_memory_map)(&mut size, buf.as_mut_ptr(), &mut key, &mut dsize, &mut ver)
        };
        if s == efi::BUFFER_TOO_SMALL {
            // Room for the descriptors this allocation itself (and later ones) may add.
            buf.resize(size + 32 * dsize.max(48), 0);
            continue;
        }
        if s != efi::SUCCESS {
            return Err(s);
        }
        if dsize < core::mem::size_of::<efi::MemoryDescriptor>() {
            return Err(efi::LOAD_ERROR);
        }
        return Ok((size, key, dsize));
    }
}

/// The descriptors of a raw map (no allocation).
fn descs(buf: &[u8], size: usize, dsize: usize) -> impl Iterator<Item = MemDesc> + '_ {
    (0..size).step_by(dsize).map(move |off| {
        // SAFETY: inside the map the firmware wrote (`off + dsize <= size <= buf.len()`);
        // descriptors may be unaligned.
        let d: efi::MemoryDescriptor =
            unsafe { ptr::read_unaligned(buf.as_ptr().add(off) as *const _) };
        MemDesc {
            ty: d.ty,
            start: d.physical_start,
            pages: d.number_of_pages,
        }
    })
}

/// The current memory map as descriptors (allocates).
fn memory_map(buf: &mut Vec<u8>) -> Result<Vec<MemDesc>, Status> {
    let (size, _, dsize) = raw_map(buf)?;
    Ok(descs(buf, size, dsize).collect())
}

// ---- files ----------------------------------------------------------------------------------

fn ucs2(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

struct File(*mut efi::File);

impl File {
    fn open(root: *mut efi::File, path: &str) -> Result<File, Status> {
        let name = ucs2(path);
        let mut f: *mut efi::File = ptr::null_mut();
        // SAFETY: `root` is an open directory; the name is NUL-terminated UCS-2.
        let s = unsafe { ((*root).open)(root, &mut f, name.as_ptr(), efi::FILE_MODE_READ, 0) };
        if s == efi::SUCCESS {
            Ok(File(f))
        } else {
            Err(s)
        }
    }

    fn size(&self) -> Result<u64, Status> {
        // EFI_FILE_INFO: Size, FileSize, ... then the name.
        let mut buf = [0u64; 64];
        let mut n = core::mem::size_of_val(&buf);
        // SAFETY: `buf` is writable for `n` bytes.
        let s = unsafe {
            ((*self.0).get_info)(
                self.0,
                &efi::FILE_INFO_GUID,
                &mut n,
                buf.as_mut_ptr() as *mut u8,
            )
        };
        if s == efi::SUCCESS {
            Ok(buf[1])
        } else {
            Err(s)
        }
    }

    /// Reads exactly `len` bytes into `dst`.
    fn read(&self, dst: *mut u8, len: usize) -> Result<(), Status> {
        let mut done = 0;
        while done < len {
            let mut n = len - done;
            // SAFETY: `dst` is writable for `len` bytes (the caller's buffer).
            let s = unsafe { ((*self.0).read)(self.0, &mut n, dst.add(done)) };
            if s != efi::SUCCESS {
                return Err(s);
            }
            if n == 0 {
                return Err(efi::LOAD_ERROR);
            }
            done += n;
        }
        Ok(())
    }
}

impl Drop for File {
    fn drop(&mut self) {
        // SAFETY: an open file handle.
        unsafe { ((*self.0).close)(self.0) };
    }
}

fn protocol<T>(h: Handle, guid: &Guid) -> Result<*mut T, Status> {
    let mut p: *mut c_void = ptr::null_mut();
    // SAFETY: boot-services call with valid pointers.
    let s = unsafe { (bs().handle_protocol)(h, guid, &mut p) };
    if s == efi::SUCCESS && !p.is_null() {
        Ok(p as *mut T)
    } else {
        Err(if s == efi::SUCCESS { efi::NOT_FOUND } else { s })
    }
}

fn config_table(guid: &Guid) -> Option<*mut c_void> {
    let t = st();
    (0..t.number_of_table_entries).find_map(|i| {
        // SAFETY: the firmware's configuration table has `number_of_table_entries` entries.
        let e = unsafe { &*t.configuration_table.add(i) };
        (e.vendor_guid == *guid).then_some(e.vendor_table)
    })
}

// ---- graphics -------------------------------------------------------------------------------

/// GOP's linear framebuffer, after switching to `res=WxH` if the firmware offers it.
fn framebuffer(bootargs: &str) -> Option<Framebuffer> {
    let mut p: *mut c_void = ptr::null_mut();
    // SAFETY: boot-services call with valid pointers.
    let s = unsafe { (bs().locate_protocol)(&efi::GOP_GUID, ptr::null_mut(), &mut p) };
    if s != efi::SUCCESS || p.is_null() {
        Msg::new("no graphics output (GOP): booting without a firmware framebuffer").line();
        return None;
    }
    let gop = p as *mut efi::Gop;
    // SAFETY: a GOP instance; `mode` and `info` are firmware-owned and valid while it lives.
    unsafe {
        // Every mode the firmware offers (linear 32-bit ones only), then pick one.
        let mut modes = Vec::new();
        for m in 0..(*(*gop).mode).max_mode {
            let mut size = 0usize;
            let mut info: *const efi::GopModeInfo = ptr::null();
            if ((*gop).query_mode)(gop, m, &mut size, &mut info) == efi::SUCCESS
                && !info.is_null()
                && matches!((*info).pixel_format, maxos_efi::gop::BGR_RESERVED_8)
            {
                modes.push((
                    m,
                    (*info).horizontal_resolution,
                    (*info).vertical_resolution,
                ));
            }
        }
        let cur = (*(*gop).mode).mode;
        let wanted = maxos_efi::wanted_res(bootargs);
        match maxos_efi::pick_mode(&modes, cur, wanted) {
            Some(m) if m != cur => {
                let s = ((*gop).set_mode)(gop, m);
                Msg::new("GOP mode ")
                    .d(m as u64)
                    .s(if s == efi::SUCCESS {
                        " set"
                    } else {
                        " refused"
                    })
                    .line();
            }
            _ => {}
        }
        if let Some((w, h)) = wanted {
            let i = &*(*(*gop).mode).info;
            if (i.horizontal_resolution, i.vertical_resolution) != (w, h) {
                Msg::new("GOP offers no ")
                    .d(w as u64)
                    .s("x")
                    .d(h as u64)
                    .s(" mode")
                    .line();
            }
        }
        let mode = &*(*gop).mode;
        let i = &*mode.info;
        let fmt = maxos_efi::gop_format(i.pixel_format, [i.red_mask, i.green_mask, i.blue_mask]);
        let Some(format) = fmt.filter(|_| mode.frame_buffer_base != 0) else {
            Msg::new("GOP has no linear framebuffer (pixel format ")
                .d(i.pixel_format as u64)
                .s(")")
                .line();
            return None;
        };
        let bpp = if format == "r5g6b5" { 2 } else { 4 };
        let fb = Framebuffer {
            base: mode.frame_buffer_base,
            size: mode.frame_buffer_size as u64,
            width: i.horizontal_resolution,
            height: i.vertical_resolution,
            stride: i.pixels_per_scan_line * bpp,
            format,
        };
        Msg::new("GOP framebuffer ")
            .d(fb.width as u64)
            .s("x")
            .d(fb.height as u64)
            .s(" ")
            .s(format)
            .s(" at ")
            .x(fb.base)
            .line();
        Some(fb)
    }
}

/// S5 (dec. 146): paints the MaxOS mark on the GOP framebuffer so the screen shows the logo, not
/// text, while the loader works. Only for `x8r8g8b8` (what the kernel's renderer draws); returns
/// whether it drew anything.
fn show_splash(fb: &Framebuffer) -> bool {
    if fb.format != "x8r8g8b8" || fb.base == 0 || fb.width == 0 || fb.height == 0 || fb.stride % 4 != 0 {
        return false;
    }
    let stride_px = (fb.stride / 4) as usize;
    let len = stride_px * fb.height as usize;
    if (len as u64) * 4 > fb.size || stride_px < fb.width as usize {
        return false;
    }
    // SAFETY: GOP's linear framebuffer: UEFI identity-maps it, `len` pixels fit inside `fb.size`, and
    // nothing else touches it while boot services run.
    let px = unsafe { core::slice::from_raw_parts_mut(fb.base as *mut u32, len) };
    let mut s = splash_render::Surface {
        px,
        width: fb.width as usize,
        height: fb.height as usize,
        stride: stride_px,
    };
    splash_render::clear(&mut s);
    splash_render::draw_mark(&mut s, 0);
    true
}

// ---- ACPI -----------------------------------------------------------------------------------

/// A firmware ACPI table as bytes: the header gives the length (UEFI identity maps RAM).
fn acpi_table(pa: u64) -> Option<&'static [u8]> {
    if pa == 0 {
        return None;
    }
    // SAFETY: `pa` comes from the firmware's ACPI tables, identity mapped while boot services
    // run; the length field is read first and bounded.
    unsafe {
        let len = ptr::read_unaligned((pa + 4) as *const u32) as usize;
        if !(36..=(16 << 20)).contains(&len) {
            return None;
        }
        Some(core::slice::from_raw_parts(pa as *const u8, len))
    }
}

/// AML integer constant (ZeroOp, OneOp, OnesOp, Byte/Word/DWord prefix) at `*p`.
fn aml_int(d: &[u8], p: &mut usize) -> Option<u32> {
    let b = |k: usize| d.get(*p + k).copied();
    let (v, n) = match b(0)? {
        0x00 => (0, 1),
        0x01 => (1, 1),
        0xff => (u32::MAX, 1),
        0x0a => (b(1)? as u32, 2),
        0x0b => (u16::from_le_bytes([b(1)?, b(2)?]) as u32, 3),
        0x0c => (u32::from_le_bytes([b(1)?, b(2)?, b(3)?, b(4)?]), 5),
        _ => return None,
    };
    *p += n;
    Some(v)
}

/// AML PkgLength at `p`: (length counted from `p`, bytes the encoding uses).
fn aml_pkglen(d: &[u8], p: usize) -> Option<(usize, usize)> {
    let lead = *d.get(p)? as usize;
    let extra = lead >> 6;
    if extra == 0 {
        return Some((lead & 0x3f, 1));
    }
    let mut len = lead & 0x0f;
    for k in 0..extra {
        len |= (*d.get(p + 1 + k)? as usize) << (4 + 8 * k);
    }
    Some((len, 1 + extra))
}

const NO_GSI: u32 = u32::MAX;

/// A17 (decision 61): parses the `Package` at `at` (a `_PRT` table of constants:
/// `{addr 0x000Sffff, pin, source = 0, GSI}`) into `[slot][pin A..D] -> GSI`.
/// `None` if anything is not a plain constant (e.g. `PR00`, whose source is a `LNKx` name).
fn parse_prt(d: &[u8], at: usize) -> Option<[[u32; 4]; 32]> {
    let mut t = [[NO_GSI; 4]; 32];
    if *d.get(at)? != 0x12 {
        return None;
    }
    let (plen, pb) = aml_pkglen(d, at + 1)?;
    let end = at + 1 + plen;
    let count = *d.get(at + 1 + pb)? as usize;
    let mut p = at + 2 + pb;
    for _ in 0..count {
        if *d.get(p)? != 0x12 {
            return None;
        }
        let (elen, eb) = aml_pkglen(d, p + 1)?;
        let eend = p + 1 + elen;
        if eend > end || eend > d.len() {
            return None;
        }
        let mut q = p + 1 + eb;
        if *d.get(q)? != 4 {
            return None;
        }
        q += 1;
        let addr = aml_int(d, &mut q)?;
        let pin = aml_int(d, &mut q)?;
        let src = aml_int(d, &mut q)?;
        let gsi = aml_int(d, &mut q)?;
        if src != 0 || pin > 3 {
            return None;
        }
        let slot = (addr >> 16) as usize;
        if slot > 31 {
            return None;
        }
        if addr & 0xffff == 0xffff {
            t[slot][pin as usize] = gsi;
        }
        p = eend;
    }
    Some(t)
}

fn push_dec(s: &mut String, mut v: u32) {
    let mut buf = [0u8; 10];
    let mut n = 0;
    loop {
        buf[n] = b'0' + (v % 10) as u8;
        n += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while n > 0 {
        n -= 1;
        s.push(buf[n] as char);
    }
}

/// A17: finds the first `Name(PRxx, Package..)` of the DSDT that parses and prints one line per
/// slot (`ACPI: PRT slot N: g0 g1 g2 g3`, `-` = no entry). Returns whether one was found.
fn prt_report(dsdt: &[u8]) -> Option<[[u32; 4]; 32]> {
    let mut i = 36;
    while i + 5 <= dsdt.len() {
        if dsdt[i - 1] == 0x08 && &dsdt[i..i + 2] == b"PR" && dsdt[i + 4] == 0x12 {
            if let Some(t) = parse_prt(dsdt, i + 4) {
                let name = core::str::from_utf8(&dsdt[i..i + 4]).unwrap_or("?");
                Msg::new("ACPI: PRT table ").s(name).s(" at DSDT offset ").x(i as u64).line();
                for (slot, g) in t.iter().enumerate() {
                    if g.iter().all(|&v| v == NO_GSI) {
                        continue;
                    }
                    let mut h = String::new();
                    push_dec(&mut h, slot as u32);
                    h.push(':');
                    for &v in g {
                        h.push(' ');
                        if v == NO_GSI {
                            h.push('-');
                        } else {
                            push_dec(&mut h, v);
                        }
                    }
                    Msg::new("ACPI: PRT slot ").s(&h).line();
                }
                return Some(t);
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    None
}

/// Diagnostic (A17): prints the first bytes of up to 3 `_PRT` occurrences found in the DSDT
/// that the FADT points to, to see the real AML layout (VirtualBox, hardware).
fn dump_prt(fadt: &[u8]) -> Option<[[u32; 4]; 32]> {
    let rd32 = |o: usize| u32::from_le_bytes([fadt[o], fadt[o + 1], fadt[o + 2], fadt[o + 3]]) as u64;
    let mut pa = 0u64;
    if fadt.len() >= 148 {
        pa = rd32(140) | (rd32(144) << 32);
    }
    if pa == 0 && fadt.len() >= 44 {
        pa = rd32(40);
    }
    let Some(dsdt) = acpi_table(pa) else {
        Msg::new("ACPI: FADT has no usable DSDT").line();
        return None;
    };
    Msg::new("ACPI: DSDT at ").x(pa).s(", ").d(dsdt.len() as u64).s(" bytes").line();
    if let Some(t) = prt_report(dsdt) {
        return Some(t);
    }
    const D: &[u8; 16] = b"0123456789abcdef";
    let hex = |what: &str, name: &str, at: usize, from: usize, n: usize| {
        let end = (from + n).min(dsdt.len());
        Msg::new("ACPI: ").s(what).s(name).s(" at DSDT offset ").x(at as u64).line();
        for chunk in dsdt[from..end].chunks(32) {
            let mut h = String::new();
            for &b in chunk {
                h.push(D[(b >> 4) as usize] as char);
                h.push(D[(b & 15) as usize] as char);
                h.push(' ');
            }
            Msg::new("ACPI:   ").s(&h).line();
        }
    };
    let mut found = 0;
    let mut i = 36;
    while i + 5 <= dsdt.len() && found < 6 {
        let t = &dsdt[i..i + 4];
        if t == b"_PRT" {
            found += 1;
            hex("Method ", "_PRT", i, i.saturating_sub(4), 128);
            i += 4;
        } else if dsdt[i - 1] == 0x08 && &t[..2] == b"PR" && dsdt[i + 4] == 0x12 {
            found += 1;
            hex("Name ", core::str::from_utf8(t).unwrap_or("?"), i, i - 1, 128);
            i += 4;
        } else {
            i += 1;
        }
    }
    if found == 0 {
        Msg::new("ACPI: no _PRT in the DSDT").line();
    }
    None
}

/// What ACPI tells us: the MADT (APIC layout) and the MCFG (PCI ECAM, only logged for now).
fn probe_acpi() -> (Option<acpi::Madt>, Vec<acpi::EcamRange>, Option<[[u32; 4]; 32]>, Option<u64>) {
    let mut madt = None;
    let mut ecam = Vec::new();
    let mut prt: Option<[[u32; 4]; 32]> = None;
    let Some(rsdp_ptr) = config_table(&efi::ACPI_20_TABLE_GUID) else {
        Msg::new("ACPI: no RSDP in the configuration table, using default APIC addresses").line();
        return (madt, ecam, prt, None);
    };
    let rsdp_pa = rsdp_ptr as u64;
    // SAFETY: an ACPI 2.0 RSDP is 36 bytes, firmware memory.
    let rsdp = unsafe { core::slice::from_raw_parts(rsdp_ptr as *const u8, 36) };
    let Some(xsdt) = acpi::rsdp_xsdt(rsdp).and_then(acpi_table) else {
        Msg::new("ACPI: no usable XSDT, using default APIC addresses").line();
        return (madt, ecam, prt, Some(rsdp_pa));
    };
    for pa in acpi::xsdt_entries(xsdt) {
        let Some(t) = acpi_table(pa) else { continue };
        if &t[..4] == b"APIC" {
            madt = acpi::parse_madt(t);
        } else if &t[..4] == b"MCFG" {
            ecam = acpi::parse_mcfg(t);
        } else if &t[..4] == b"FACP" {
            if let Some(p) = dump_prt(t) {
                prt = Some(p);
            }
        }
    }
    (madt, ecam, prt, Some(rsdp_pa))
}

// ---- x86_64 specifics: boot page tables, TSC, the jump -------------------------------------------

const MIB: u64 = 1 << 20;
const MIB2: u64 = 2 * MIB;
/// Where the kernel is linked (top 2 GiB). Must match `kernel/linker.ld`.
const KERNEL_VBASE: u64 = 0xFFFF_FFFF_8000_0000;
/// Where all RAM is mapped a second time (`mm::layout::DIRECT_MAP_BASE`, decision 16).
const DIRECT_MAP_BASE: u64 = 0xFFFF_8000_0000_0000;

// Page-table entry bits (no NX bit: EFER.NXE may be off).
const P: u64 = 1;
const W: u64 = 2;
const PS: u64 = 1 << 7;

fn rdtsc() -> u64 {
    // SAFETY: reads the time-stamp counter (CR4.TSD is clear in ring 0 anyway).
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// End of the highest physical range that is RAM-like (so the identity map does not try to
/// cover huge MMIO windows the firmware also lists).
fn ram_limit(buf: &[u8], size: usize, dsize: usize) -> u64 {
    descs(buf, size, dsize)
        .filter(|d| matches!(d.ty, 1..=7 | 9 | 10))
        .map(|d| d.end())
        .max()
        .unwrap_or(0)
}

/// The boot tables, in ONE contiguous block (so the kernel can be told to keep it):
/// returns `(PML4 physical address, block start, block length)`.
///
/// * PML4[0] and PML4[DIRECT_MAP_BASE slot] -> one shared PDPT: 2 MiB pages mapping
///   `0 .. gib GiB` (identity and direct map);
/// * PML4[511] -> PDPT[510] -> PD: `kmap` bytes of kernel (image + early slack), 2 MiB
///   pages, from physical `kpa`.
fn build_tables(limit: u64, kpa: u64, kmap: u64) -> Result<(u64, u64, u64), Status> {
    // At least 4 GiB (APIC, legacy MMIO below 4 GiB), at most 512 GiB (one PDPT).
    let gib = limit.div_ceil(1 << 30).clamp(4, 512);
    let len = (gib + 4) * PAGE;
    let base = alloc_pages(len, None)?;
    // SAFETY: `len` bytes at `base` were just allocated for us (identity mapped).
    unsafe { ptr::write_bytes(base as *mut u8, 0, len as usize) };
    let table = |i: u64| (base + i * PAGE) as *mut u64;
    let (pml4, pdpt, kpdpt, kpd) = (table(0), table(1), table(2), table(3));
    for g in 0..gib {
        let pd = table(4 + g);
        for i in 0..512u64 {
            // SAFETY: `pd` is a 512-entry table inside the block.
            unsafe { pd.add(i as usize).write(((g << 30) + (i << 21)) | P | W | PS) };
        }
        // SAFETY: `pdpt` is a 512-entry table and `g < 512`.
        unsafe { pdpt.add(g as usize).write(pd as u64 | P | W) };
    }
    for i in 0..kmap.div_ceil(MIB2).min(512) {
        // SAFETY: `kpd` is a 512-entry table inside the block.
        unsafe { kpd.add(i as usize).write((kpa + i * MIB2) | P | W | PS) };
    }
    // SAFETY: indices are below 512 in tables inside the block.
    unsafe {
        pml4.add(0).write(pdpt as u64 | P | W);
        pml4.add(((DIRECT_MAP_BASE >> 39) & 511) as usize)
            .write(pdpt as u64 | P | W);
        kpdpt
            .add(((KERNEL_VBASE >> 30) & 511) as usize)
            .write(kpd as u64 | P | W);
        pml4.add(((KERNEL_VBASE >> 39) & 511) as usize)
            .write(kpdpt as u64 | P | W);
    }
    Ok((pml4 as u64, base, len))
}

/// Switches to the boot tables and enters the kernel (System V registers, see the module doc).
///
/// # Safety
/// Boot services must have exited; `cr3` must map this code (identity) and the kernel.
unsafe fn jump(cr3: u64, entry: u64, dtb_pa: u64, kpa: u64, tsc: u64) -> ! {
    // SAFETY: per the contract; the instruction after `mov cr3` is fetched through the
    // identity map, which the new tables keep.
    unsafe {
        asm!(
            "cli",
            "mov cr3, r8",
            "jmp rax",
            in("r8") cr3,
            in("rax") entry,
            in("rdi") dtb_pa,
            in("rsi") kpa,
            in("rdx") tsc,
            in("rcx") 0u64,
            options(noreturn)
        )
    }
}

// ---- entry ----------------------------------------------------------------------------------

#[unsafe(export_name = "efi_main")]
extern "efiapi" fn efi_main(image: Handle, system_table: *mut SystemTable) -> Status {
    let t0 = rdtsc();
    ST.store(system_table, Ordering::Relaxed);
    match boot(image, t0) {
        Ok(never) => match never {},
        Err(s) => s,
    }
}

enum Never {}

fn boot(image: Handle, t0: u64) -> Result<Never, Status> {
    // The boot manager's 5-minute watchdog would reset a slow boot; the kernel takes over.
    // SAFETY: boot-services call.
    unsafe { (bs().set_watchdog_timer)(0, 0, 0, ptr::null()) };
    // The volume we were loaded from.
    let li: *mut efi::LoadedImage =
        protocol(image, &efi::LOADED_IMAGE_GUID).map_err(|s| fail("no loaded image", s))?;
    // SAFETY: the firmware's loaded-image protocol for our image.
    let dev = unsafe { (*li).device_handle };
    let sfs: *mut efi::SimpleFileSystem = protocol(dev, &efi::SIMPLE_FILE_SYSTEM_GUID)
        .map_err(|s| fail("the boot device has no file system", s))?;
    let mut root: *mut efi::File = ptr::null_mut();
    // SAFETY: protocol call with a valid out pointer.
    let s = unsafe { ((*sfs).open_volume)(sfs, &mut root) };
    if s != efi::SUCCESS {
        return Err(fail("cannot open the boot volume", s));
    }

    let bootargs = match File::open(root, "\\maxos\\cmdline.txt") {
        Ok(f) => {
            let n = f.size().unwrap_or(0).min(4096) as usize;
            let mut b = vec![0u8; n];
            f.read(b.as_mut_ptr(), n)
                .map_err(|s| fail("cannot read \\maxos\\cmdline.txt", s))?;
            maxos_efi::cmdline(&b)
        }
        Err(_) => String::new(),
    };
    // Dec. 150: decide before the first message, so no text shows ahead of the logo.
    QUIET.store(maxos_efi::splash_wanted(&bootargs), Ordering::Relaxed);

    let mut vendor = String::new();
    // SAFETY: a NUL-terminated UCS-2 string owned by the firmware.
    unsafe {
        let mut p = st().firmware_vendor;
        while !p.is_null() && *p != 0 && vendor.len() < 64 {
            vendor.push(char::from_u32(*p as u32).unwrap_or('?'));
            p = p.add(1);
        }
    }
    Msg::new("firmware ")
        .s(&vendor)
        .s(" rev ")
        .x(st().firmware_revision as u64)
        .line();

    // The device tree: built here from ACPI (the kernel never parses ACPI).
    let (madt, ecam, prt, rsdp_pa) = probe_acpi();
    if let Some(m) = &madt {
        Msg::new("ACPI MADT: ")
            .d(m.cpus.len() as u64)
            .s(" CPU(s), local APIC at ")
            .x(m.lapic_addr)
            .s(", ")
            .d(m.ioapics.len() as u64)
            .s(" IOAPIC(s)")
            .line();
    }
    for e in &ecam {
        Msg::new("ACPI MCFG: PCI ECAM at ")
            .x(e.base)
            .s(" buses ")
            .d(e.start_bus as u64)
            .s("..")
            .d(e.end_bus as u64)
            .line();
    }
    let mut tree = maxos_efi::x86_tree_pci(madt.as_ref(), &ecam, prt.as_ref());
    if let Some(pa) = rsdp_pa {
        tree.root
            .child_or_insert("chosen")
            .set_prop("acpi,rsdp", &pa.to_be_bytes());
    }

    let fb = framebuffer(&bootargs);

    // S5 (dec. 146): logo from here on, unless the command line asks for text (`screenlog`/`nosplash`).
    // No logo (not wanted, or this framebuffer cannot show it): let the text through.
    if !fb
        .as_ref()
        .is_some_and(|f| maxos_efi::splash_wanted(&bootargs) && show_splash(f))
    {
        QUIET.store(false, Ordering::Relaxed);
    }

    // Kernel: header first (it says how much memory the image needs with .bss), then the rest
    // straight into place.
    let kf = File::open(root, "\\maxos\\kernel.bin").map_err(|s| fail("no \\maxos\\kernel.bin", s))?;
    let ksize = kf.size().map_err(|s| fail("kernel size", s))?;
    if (ksize as usize) < HEADER_LEN {
        return Err(fail("kernel.bin is too small", 0));
    }
    let mut hdr = [0u8; HEADER_LEN];
    kf.read(hdr.as_mut_ptr(), HEADER_LEN)
        .map_err(|s| fail("cannot read the kernel", s))?;
    let h = KernelHeader::parse(&hdr, ksize)
        .map_err(|_| fail("\\maxos\\kernel.bin has no valid MAXOSKRN header", 0))?;
    let need = h.mem_size.next_multiple_of(MIB2);
    let total = need + maxos_efi::EARLY_SLACK;
    let mut mapbuf: Vec<u8> = Vec::new();
    let map = memory_map(&mut mapbuf).map_err(|s| fail("memory map", s))?;
    let kpa = maxos_efi::place_kernel(&map, total).ok_or_else(|| fail("no room for the kernel", 0))?;
    drop(map);
    alloc_pages(total, Some(kpa)).map_err(|s| fail("cannot allocate the kernel", s))?;
    // SAFETY: `total` bytes at `kpa` were just allocated for us (identity mapped).
    unsafe {
        ptr::copy_nonoverlapping(hdr.as_ptr(), kpa as *mut u8, HEADER_LEN);
        ptr::write_bytes((kpa + ksize) as *mut u8, 0, (need - ksize) as usize);
    }
    kf.read((kpa + HEADER_LEN as u64) as *mut u8, ksize as usize - HEADER_LEN)
        .map_err(|s| fail("cannot read the kernel", s))?;
    drop(kf);

    // System image (optional until userland exists on x86_64), page aligned.
    let initrd = match File::open(root, "\\maxos\\system.img") {
        Ok(sf) => {
            let isize = sf.size().map_err(|s| fail("system image size", s))?;
            let ipa = alloc_pages(isize.max(1), None)
                .map_err(|s| fail("no memory for the system image", s))?;
            sf.read(ipa as *mut u8, isize as usize)
                .map_err(|s| fail("cannot read the system image", s))?;
            Some((ipa, ipa + isize))
        }
        Err(_) => {
            Msg::new("no \\maxos\\system.img: booting without an initrd").line();
            None
        }
    };
    // SAFETY: an open directory handle from OpenVolume.
    unsafe { ((*root).close)(root) };

    // Boot page tables (they need the RAM extent from the map and live in one block the
    // kernel must not reuse until it has its own tables).
    let (size, _, dsize) = raw_map(&mut mapbuf).map_err(|s| fail("memory map", s))?;
    let limit = ram_limit(&mapbuf, size, dsize);
    let (cr3, tpa, tlen) = build_tables(limit, kpa, total)
        .map_err(|s| fail("no memory for the boot page tables", s))?;
    let extra = [(0u64, MIB), (tpa, tpa + tlen)];

    // A21-1: four pages below 640 KiB for the secondary CPUs' real-mode trampoline and its
    // temporary page tables (page 0 = trampoline, 1 = PML4, 2 = PDPT, 3 = PD). The low MiB is
    // already reserved from the kernel (`extra`). Optional: without them the kernel stays on
    // one CPU.
    let tramp = match alloc_pages_below(4 * PAGE, 0x9_ffff) {
        Ok(a) if a >= 0x1000 && a + 4 * PAGE <= 0xa_0000 => a,
        _ => 0,
    };
    Msg::new("AP trampoline pages at ").x(tramp).line();

    Msg::new("kernel ")
        .d(ksize / 1024)
        .s(" KiB (")
        .d(h.mem_size / 1024)
        .s(" KiB with .bss) at ")
        .x(kpa)
        .s(", RAM up to ")
        .x(limit)
        .s(", CR3 ")
        .x(cr3)
        .s(", initrd ")
        .d(initrd.map_or(0, |(s, e)| (e - s) / 1024))
        .s(" KiB, bootargs \"")
        .s(&bootargs)
        .s("\"")
        .line();

    let mut info = BootInfo {
        bootargs,
        initrd,
        framebuffer: fb,
        reserved: Vec::new(),
        ram: Vec::new(),
        loader_ticks: t0,
        trampoline: tramp,
    };
    // The patched tree depends on the memory map, which our own allocations change: patch,
    // re-read the map, and only exit once the reservations in the tree match the final map.
    // Between the last GetMemoryMap and ExitBootServices nothing may allocate (or print).
    let mut dtb_pa = 0u64;
    let mut dtb_cap = 0u64;
    let mut dtb_len = 0u64;
    let mut patched: Vec<(u64, u64)> = Vec::new();
    let mut scratch = [(0u64, 0u64); 128];
    let mut printed = false;
    let mut exits = 0;
    for round in 0.. {
        let (size, key, dsize) = raw_map(&mut mapbuf).map_err(|s| fail("memory map", s))?;
        let n = maxos_efi::reserved_ranges_into(descs(&mapbuf, size, dsize), &mut scratch)
            .ok_or_else(|| fail("too many reserved memory ranges", 0))?;
        if round == 0 || scratch[..n] != patched[..] {
            // After a failed ExitBootServices only GetMemoryMap may be called: no re-patching.
            if round > 8 || exits > 0 {
                return Err(fail("the memory map does not settle", 0));
            }
            let map: Vec<MemDesc> = descs(&mapbuf, size, dsize).collect();
            patched = scratch[..n].to_vec();
            info.reserved = patched.clone();
            // Low 1 MiB (real-mode trampoline later) and the boot tables are not free either.
            maxos_efi::add_reserved(&mut info.reserved, &extra);
            info.ram = maxos_efi::ram_ranges(&map);
            maxos_efi::patch(&mut tree, &info);
            let blob = tree.to_blob();
            if blob.len() as u64 > dtb_cap {
                dtb_cap = (blob.len() as u64 + 2 * PAGE).next_multiple_of(PAGE);
                dtb_pa =
                    alloc_pages(dtb_cap, None).map_err(|s| fail("no memory for the DTB", s))?;
            }
            // SAFETY: `dtb_cap >= blob.len()` bytes at `dtb_pa` are ours.
            unsafe { ptr::copy_nonoverlapping(blob.as_ptr(), dtb_pa as *mut u8, blob.len()) };
            dtb_len = blob.len() as u64;
            continue;
        }
        if !printed {
            // Last words: the console may allocate, so print before the final map.
            printed = true;
            Msg::new("")
                .d(n as u64)
                .s(" reserved ranges, device tree ")
                .d(dtb_len)
                .s(" bytes at ")
                .x(dtb_pa)
                .s("; entering ")
                .x(KERNEL_VBASE)
                .s(" after ")
                .d(rdtsc().wrapping_sub(t0))
                .s(" cycles in the loader")
                .line();
            continue;
        }
        // SAFETY: boot-services call; on success only the kernel runs after this.
        let s = unsafe { (bs().exit_boot_services)(image, key) };
        if s == efi::SUCCESS {
            break;
        }
        // The map changed under us (an event fired): the spec allows GetMemoryMap + retry.
        exits += 1;
        if exits > 2 {
            return Err(fail("ExitBootServices", s));
        }
    }
    EXITED.store(true, Ordering::Relaxed);
    // SAFETY: boot services are gone; the tables map this code (identity) and the kernel image,
    // which is in place at `kpa` with .bss zeroed; the device tree is in memory the kernel
    // learns about through `rdi`.
    unsafe { jump(cr3, KERNEL_VBASE, dtb_pa, kpa, rdtsc()) }
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo<'_>) -> ! {
    crate::QUIET.store(false, core::sync::atomic::Ordering::Relaxed);
    if let Some(l) = info.location() {
        Msg::new("internal error at ")
            .s(l.file())
            .s(":")
            .d(l.line() as u64)
            .line();
    }
    loop {
        // SAFETY: wait for an event that will not come; nothing else to do.
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}
