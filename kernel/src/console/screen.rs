//! Boot log painted on the firmware framebuffer, for PCs without a serial port.
//! Enabled by the `screenlog` boot argument.

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use crate::drivers::display::{Framebuffer, ModeInfo, PixelFormat};
use crate::{bootargs, dtb, info};

// B1 (boot splash). `allow(dead_code)` until S3 uses the pulse and the bar.
#[allow(dead_code)]
#[path = "splash_render.rs"]
mod splash_render;

static BASE: AtomicUsize = AtomicUsize::new(0);
static STRIDE: AtomicUsize = AtomicUsize::new(0);
static WIDTH: AtomicUsize = AtomicUsize::new(0);
static HEIGHT: AtomicUsize = AtomicUsize::new(0);
static COL: AtomicUsize = AtomicUsize::new(0);
static ROW: AtomicUsize = AtomicUsize::new(0);
static PAGE: AtomicUsize = AtomicUsize::new(1);
static COLOR: AtomicUsize = AtomicUsize::new(0x00ff_ffff);
/// The splash is on screen: `line` paints nothing, `panic` clears it first.
static SPLASH: AtomicBool = AtomicBool::new(false);

const CW: usize = 12;
const CH: usize = 18;

/// (physical base, width, height, stride in bytes) of the simple-framebuffer node.
fn node() -> Option<(u64, u32, u32, u32)> {
    let n = dtb::get().find_compatible("simple-framebuffer").next()?;
    let (base, _) = n.reg().next()?;
    Some((base, n.prop_u32("width")?, n.prop_u32("height")?, n.prop_u32("stride")?))
}

fn attach(ptr: usize, w: u32, h: u32, stride: u32) {
    STRIDE.store(stride as usize / 4, Relaxed);
    WIDTH.store(w as usize, Relaxed);
    HEIGHT.store(h as usize, Relaxed);
    BASE.store(ptr, Relaxed);
}

#[cfg(not(target_arch = "x86_64"))]
fn map_early(_pa: u64, _len: u64) -> bool {
    false
}

#[cfg(target_arch = "x86_64")]
/// The boot tables only map RAM and the first 4 GiB: add a 1 GiB page for a high framebuffer.
fn map_early(pa: u64, len: u64) -> bool {
    use core::arch::x86_64::__cpuid;
    const ADDR: u64 = 0x000f_ffff_ffff_f000;
    let direct = crate::mm::layout::DIRECT_MAP_BASE as u64;
    let (first, last) = (pa >> 30, (pa + len - 1) >> 30);
    if last >= 512 {
        return false;
    }
    // SAFETY: CPUID has no side effects. CR3 holds the loader's boot tables, which are in RAM
    // and so reachable through the direct map; only non-present PDPT entries are written,
    // before any other CPU or thread exists.
    #[allow(unused_unsafe)]
    unsafe {
        let gib_pages = __cpuid(0x8000_0001).edx & (1 << 26) != 0;
        let cr3: u64;
        core::arch::asm!("mov {}, cr3", out(reg) cr3);
        let pml4 = (direct + (cr3 & ADDR)) as *const u64;
        let pdpt = (direct + (pml4.read_volatile() & ADDR)) as *mut u64;
        for g in first..=last {
            let e = pdpt.add(g as usize);
            if e.read_volatile() & 1 == 0 {
                if !gib_pages {
                    return false;
                }
                // present, writable, uncached, 1 GiB
                e.write_volatile((g << 30) | 1 | 2 | (1 << 4) | (1 << 7));
            }
        }
    }
    true
}

/// Before `mm::init`: through the boot tables.
pub fn early() {
    if !wants_screen() {
        return;
    }
    let Some((pa, w, h, stride)) = node() else { return };
    if map_early(pa, stride as u64 * h as u64) {
        attach(crate::mm::layout::DIRECT_MAP_BASE + pa as usize, w, h, stride);
        if splash_wanted() {
            splash_show();
        } else {
            info!("screen: early log, framebuffer at {:#x}", pa);
        }
    }
}

/// The boot tables are about to be replaced.
pub fn detach() {
    BASE.store(0, Relaxed);
}

/// After `mm::init`: through a mapping of the kernel's own.
pub fn late() {
    if !wants_screen() {
        return;
    }
    let Some((pa, width, height, stride)) = node() else { return };
    let mode = ModeInfo { width, height, stride, format: PixelFormat::Xrgb8888 };
    if let Ok(fb) = Framebuffer::firmware(pa, mode, false) {
        attach(fb.as_ptr() as usize, width, height, stride);
        core::mem::forget(fb); // keep the mapping for good
        info!("screen: mm::init done, log remapped");
    }
}

/// On by default: the splash replaces the on-screen log. `screenlog` (text wanted) and
/// `nosplash` turn it off.
fn splash_wanted() -> bool {
    // dec. 81 (S2b): on by default; the old `splash` argument is accepted and does nothing.
    !bootargs::has("screenlog") && !bootargs::has("nosplash")
}

/// The framebuffer is needed for the log or for the splash.
fn wants_screen() -> bool {
    bootargs::has("screenlog") || splash_wanted()
}

/// Draws the splash's first frame on the mapped framebuffer and hides the log from now on.
fn splash_show() {
    let base = BASE.load(Relaxed) as *mut u32;
    let (w, h, stride) = (WIDTH.load(Relaxed), HEIGHT.load(Relaxed), STRIDE.load(Relaxed));
    if base.is_null() || w == 0 || h == 0 || stride < w {
        return;
    }
    let t0 = crate::time::ticks();
    // SAFETY: `attach` recorded a mapping of `stride * height` pixels; nothing else draws on it
    // while the splash is up (`line` is muted), and the renderer only writes.
    let px = unsafe { core::slice::from_raw_parts_mut(base, stride * h) };
    let mut surface = splash_render::Surface { px, width: w, height: h, stride };
    // Dec. 150: the loader already painted this frame; clearing it again shows as a wipe.
    let corners = [0, w - 1, (h - 1) * stride, (h - 1) * stride + w - 1];
    let painted = corners.iter().all(|&i| {
        // SAFETY: a reference into the slice, valid for a volatile read.
        let p = unsafe { core::ptr::read_volatile(&surface.px[i]) };
        p & 0x00ff_ffff == splash_render::BG
    });
    if !painted {
        splash_render::clear(&mut surface);
    }
    splash_render::draw_mark(&mut surface, 0); // no loading bar (dec. 83)
    SPLASH.store(true, Relaxed);
    let us = (crate::time::ticks() - t0) * 1_000_000 / crate::time::frequency().max(1);
    info!("splash: first frame {}x{} drawn in {} us", w, h, us);
    // Test only: the panic must take the splash down and show its text.
    if bootargs::has("splashpanic") {
        panic!("splashpanic: test panic with the splash on screen");
    }
}

/// A panic must be readable: take the splash down and blank the screen for the text.
fn splash_reveal() {
    let base = BASE.load(Relaxed) as *mut u32;
    let n = STRIDE.load(Relaxed) * HEIGHT.load(Relaxed);
    for i in 0..n {
        // SAFETY: `attach` recorded a mapping of `stride * height` pixels.
        unsafe { base.add(i).write_volatile(0) };
    }
    ROW.store(0, Relaxed);
    COL.store(0, Relaxed);
}

/// The node's pulse runs on its own thread until the compositor takes the screen. Atomics only:
/// a panic must never wait for the splash. `DRAWING` guards the painter, `ANIM` is the on/off.
static ANIM: AtomicBool = AtomicBool::new(false);
static DRAWING: AtomicBool = AtomicBool::new(false);
static PULSE_TIMED: AtomicBool = AtomicBool::new(false);
/// One pulse cycle, in nanoseconds; the phase comes from the clock, so the rhythm does not
/// depend on how long a frame takes.
const PULSE_NS: u64 = 1_200_000_000;

/// Paints one frame of the node's pulse (only its box, no background clear).
fn splash_pulse(now_ns: u64) {
    use core::sync::atomic::Ordering::SeqCst;
    if !SPLASH.load(Relaxed) || !ANIM.load(SeqCst) {
        return;
    }
    let base = BASE.load(Relaxed) as *mut u32;
    let (w, h, stride) = (WIDTH.load(Relaxed), HEIGHT.load(Relaxed), STRIDE.load(Relaxed));
    if base.is_null() || w == 0 || h == 0 || stride < w {
        return; // between `detach` and `late` the framebuffer is unmapped
    }
    if DRAWING.swap(true, SeqCst) {
        return;
    }
    // `splash_stop` clears ANIM and then waits for DRAWING: look again now that we hold it.
    if ANIM.load(SeqCst) {
        let t0 = crate::time::ticks();
        let phase = ((now_ns % PULSE_NS) * 256 / PULSE_NS) as u32;
        // SAFETY: the mapping `splash_show` draws on; `DRAWING` makes this the only painter and
        // `line` paints nothing while `SPLASH` is set.
        let px = unsafe { core::slice::from_raw_parts_mut(base, stride * h) };
        let mut surface = splash_render::Surface { px, width: w, height: h, stride };
        splash_render::draw_pulse(&mut surface, phase);
        if !PULSE_TIMED.swap(true, Relaxed) {
            let us = (crate::time::ticks() - t0) * 1_000_000 / crate::time::frequency().max(1);
            info!("splash: first pulse frame drawn in {} us", us);
        }
    }
    DRAWING.store(false, SeqCst);
}

fn splash_thread() {
    while SPLASH.load(Relaxed) && ANIM.load(core::sync::atomic::Ordering::SeqCst) {
        splash_pulse(crate::time::now_ns() as u64);
        crate::sched::sleep(core::time::Duration::from_millis(33));
    }
}

/// Starts the pulse (once the scheduler runs). Not with the self-tests: they time threads.
pub fn splash_animate() {
    if SPLASH.load(Relaxed) && !bootargs::has("test") {
        ANIM.store(true, core::sync::atomic::Ordering::SeqCst);
        let _ = crate::sched::spawn("splash", splash_thread);
    }
}

/// The compositor is about to draw: stop the pulse and wait for a frame in flight to end, so
/// nothing of the splash lands on the desktop. The splash itself stays muted-on (`line` paints
/// nothing) and a later panic still blanks the screen for its text.
pub fn splash_stop() {
    use core::sync::atomic::Ordering::SeqCst;
    if !ANIM.swap(false, SeqCst) {
        return;
    }
    let mut spins = 0;
    while DRAWING.load(SeqCst) && spins < 1000 {
        crate::sched::yield_now();
        spins += 1;
    }
}

fn cell(col: usize, row: usize, glyph: u8) {
    let base = BASE.load(Relaxed) as *mut u32;
    let stride = STRIDE.load(Relaxed);
    let g = &FONT[(glyph.clamp(32, 126) - 32) as usize];
    let color = COLOR.load(Relaxed) as u32;
    for y in 0..CH {
        for x in 0..CW {
            let on = x / 2 < 5 && y / 2 < 7 && g[x / 2] & (1 << (y / 2)) != 0;
            let at = (row * CH + y) * stride + col * CW + x;
            // SAFETY: callers keep `col`/`row` inside the mapped width and height.
            unsafe { base.add(at).write_volatile(if on { color } else { 0 }) };
        }
    }
}

fn clear_row(row: usize) {
    for col in 0..WIDTH.load(Relaxed) / CW {
        cell(col, row, b' ');
    }
}

/// Holds the full page on screen so it can be filmed, then wipes it.
fn turn_page(rows: usize) {
    let secs = bootargs::value("screenpause")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0) // dec. 81: no pause unless `screenpause=N` asks for it
        .min(60);
    let end = crate::time::ticks() + secs * crate::time::frequency();
    // Diagnostic only: a busy-wait, because this runs before there is a scheduler.
    while crate::time::ticks() < end {
        core::hint::spin_loop();
        // Answer TLB shootdowns while waiting (this CPU may have IRQs masked).
        #[cfg(target_arch = "x86_64")]
        crate::arch::mmu::poll_shootdown();
    }
    for r in 0..rows {
        clear_row(r);
    }
    ROW.store(0, Relaxed);
    COL.store(0, Relaxed);
    let page = PAGE.fetch_add(1, Relaxed) + 1;
    let _ = write!(Pen, "--- page {} ---", page);
}

fn newline() {
    let rows = (HEIGHT.load(Relaxed) / CH).max(2);
    if ROW.load(Relaxed) + 1 >= rows {
        turn_page(rows);
    }
    let row = ROW.load(Relaxed) + 1;
    ROW.store(row, Relaxed);
    COL.store(0, Relaxed);
    clear_row(row);
}

struct Pen;

impl Write for Pen {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            if b == b'\n' {
                newline();
                continue;
            }
            if COL.load(Relaxed) >= WIDTH.load(Relaxed) / CW {
                newline();
            }
            cell(COL.load(Relaxed), ROW.load(Relaxed), b);
            COL.fetch_add(1, Relaxed);
        }
        Ok(())
    }
}

/// One log message on its own line.
pub fn line(args: fmt::Arguments) {
    if BASE.load(Relaxed) != 0 && !SPLASH.load(Relaxed) {
        newline();
        let _ = Pen.write_fmt(args);
    }
}

/// Panic output, in red.
pub fn panic(args: fmt::Arguments) {
    if BASE.load(Relaxed) != 0 {
        if SPLASH.swap(false, Relaxed) {
            splash_reveal();
        }
        COLOR.store(0x00ff_4040, Relaxed);
        let _ = Pen.write_fmt(args);
    }
}

#[rustfmt::skip]
static FONT: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00],
    [0x00, 0x00, 0x5f, 0x00, 0x00],
    [0x00, 0x07, 0x00, 0x07, 0x00],
    [0x14, 0x7f, 0x14, 0x7f, 0x14],
    [0x24, 0x2a, 0x7f, 0x2a, 0x12],
    [0x23, 0x13, 0x08, 0x64, 0x62],
    [0x36, 0x49, 0x55, 0x22, 0x50],
    [0x00, 0x05, 0x03, 0x00, 0x00],
    [0x00, 0x1c, 0x22, 0x41, 0x00],
    [0x00, 0x41, 0x22, 0x1c, 0x00],
    [0x14, 0x08, 0x3e, 0x08, 0x14],
    [0x08, 0x08, 0x3e, 0x08, 0x08],
    [0x00, 0x50, 0x30, 0x00, 0x00],
    [0x08, 0x08, 0x08, 0x08, 0x08],
    [0x00, 0x60, 0x60, 0x00, 0x00],
    [0x20, 0x10, 0x08, 0x04, 0x02],
    [0x3e, 0x51, 0x49, 0x45, 0x3e],
    [0x00, 0x42, 0x7f, 0x40, 0x00],
    [0x42, 0x61, 0x51, 0x49, 0x46],
    [0x21, 0x41, 0x45, 0x4b, 0x31],
    [0x18, 0x14, 0x12, 0x7f, 0x10],
    [0x27, 0x45, 0x45, 0x45, 0x39],
    [0x3c, 0x4a, 0x49, 0x49, 0x30],
    [0x01, 0x71, 0x09, 0x05, 0x03],
    [0x36, 0x49, 0x49, 0x49, 0x36],
    [0x06, 0x49, 0x49, 0x29, 0x1e],
    [0x00, 0x36, 0x36, 0x00, 0x00],
    [0x00, 0x56, 0x36, 0x00, 0x00],
    [0x08, 0x14, 0x22, 0x41, 0x00],
    [0x14, 0x14, 0x14, 0x14, 0x14],
    [0x00, 0x41, 0x22, 0x14, 0x08],
    [0x02, 0x01, 0x51, 0x09, 0x06],
    [0x32, 0x49, 0x79, 0x41, 0x3e],
    [0x7e, 0x11, 0x11, 0x11, 0x7e],
    [0x7f, 0x49, 0x49, 0x49, 0x36],
    [0x3e, 0x41, 0x41, 0x41, 0x22],
    [0x7f, 0x41, 0x41, 0x22, 0x1c],
    [0x7f, 0x49, 0x49, 0x49, 0x41],
    [0x7f, 0x09, 0x09, 0x09, 0x01],
    [0x3e, 0x41, 0x49, 0x49, 0x7a],
    [0x7f, 0x08, 0x08, 0x08, 0x7f],
    [0x00, 0x41, 0x7f, 0x41, 0x00],
    [0x20, 0x40, 0x41, 0x3f, 0x01],
    [0x7f, 0x08, 0x14, 0x22, 0x41],
    [0x7f, 0x40, 0x40, 0x40, 0x40],
    [0x7f, 0x02, 0x0c, 0x02, 0x7f],
    [0x7f, 0x04, 0x08, 0x10, 0x7f],
    [0x3e, 0x41, 0x41, 0x41, 0x3e],
    [0x7f, 0x09, 0x09, 0x09, 0x06],
    [0x3e, 0x41, 0x51, 0x21, 0x5e],
    [0x7f, 0x09, 0x19, 0x29, 0x46],
    [0x46, 0x49, 0x49, 0x49, 0x31],
    [0x01, 0x01, 0x7f, 0x01, 0x01],
    [0x3f, 0x40, 0x40, 0x40, 0x3f],
    [0x1f, 0x20, 0x40, 0x20, 0x1f],
    [0x3f, 0x40, 0x38, 0x40, 0x3f],
    [0x63, 0x14, 0x08, 0x14, 0x63],
    [0x07, 0x08, 0x70, 0x08, 0x07],
    [0x61, 0x51, 0x49, 0x45, 0x43],
    [0x00, 0x7f, 0x41, 0x41, 0x00],
    [0x02, 0x04, 0x08, 0x10, 0x20],
    [0x00, 0x41, 0x41, 0x7f, 0x00],
    [0x04, 0x02, 0x01, 0x02, 0x04],
    [0x40, 0x40, 0x40, 0x40, 0x40],
    [0x00, 0x01, 0x02, 0x04, 0x00],
    [0x20, 0x54, 0x54, 0x54, 0x78],
    [0x7f, 0x48, 0x44, 0x44, 0x38],
    [0x38, 0x44, 0x44, 0x44, 0x20],
    [0x38, 0x44, 0x44, 0x48, 0x7f],
    [0x38, 0x54, 0x54, 0x54, 0x18],
    [0x08, 0x7e, 0x09, 0x01, 0x02],
    [0x0c, 0x52, 0x52, 0x52, 0x3e],
    [0x7f, 0x08, 0x04, 0x04, 0x78],
    [0x00, 0x44, 0x7d, 0x40, 0x00],
    [0x20, 0x40, 0x44, 0x3d, 0x00],
    [0x7f, 0x10, 0x28, 0x44, 0x00],
    [0x00, 0x41, 0x7f, 0x40, 0x00],
    [0x7c, 0x04, 0x18, 0x04, 0x78],
    [0x7c, 0x08, 0x04, 0x04, 0x78],
    [0x38, 0x44, 0x44, 0x44, 0x38],
    [0x7c, 0x14, 0x14, 0x14, 0x08],
    [0x08, 0x14, 0x14, 0x18, 0x7c],
    [0x7c, 0x08, 0x04, 0x04, 0x08],
    [0x48, 0x54, 0x54, 0x54, 0x20],
    [0x04, 0x3f, 0x44, 0x40, 0x20],
    [0x3c, 0x40, 0x40, 0x20, 0x7c],
    [0x1c, 0x20, 0x40, 0x20, 0x1c],
    [0x3c, 0x40, 0x30, 0x40, 0x3c],
    [0x44, 0x28, 0x10, 0x28, 0x44],
    [0x0c, 0x50, 0x50, 0x50, 0x3c],
    [0x44, 0x64, 0x54, 0x4c, 0x44],
    [0x00, 0x08, 0x36, 0x41, 0x00],
    [0x00, 0x00, 0x7f, 0x00, 0x00],
    [0x00, 0x41, 0x36, 0x08, 0x00],
    [0x10, 0x08, 0x08, 0x10, 0x08],
];

/// Leaves the last page up before the desktop covers it, then stops painting.
pub fn hold() {
    // dec. 81 (S2b): no final pause with the splash, nor without an explicit `screenpause`.
    if SPLASH.load(Relaxed) || !bootargs::has("screenpause") {
        return;
    }
    if BASE.load(Relaxed) == 0 {
        return;
    }
    info!("screen: last page, desktop starts in 30 s");
    let end = crate::time::ticks() + 30 * crate::time::frequency();
    // Diagnostic only (`screenlog`); other threads keep running and logging.
    while crate::time::ticks() < end {
        core::hint::spin_loop();
        // Answer TLB shootdowns while waiting (this CPU may have IRQs masked).
        #[cfg(target_arch = "x86_64")]
        crate::arch::mmu::poll_shootdown();
    }
    detach();
}
