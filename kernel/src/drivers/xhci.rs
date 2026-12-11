//! xHCI (USB 3) host controller. Stage 3: port reset, Enable Slot, Address Device and a
//! control transfer that reads the device descriptor. Polling only; no interrupts yet.
//! The controller is halted again at the end.

use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::{info, warn};
use crate::drivers::input::{self, AbsInfo, DeviceKind, InputDeviceInfo, InputEvent};
use core::fmt::Write as _;
use core::sync::atomic::{fence, Ordering};
use core::time::Duration;

const CLASS_USB: u32 = 0x0C03; // class << 8 | subclass
const PROG_IF_XHCI: u32 = 0x30;

// Capability registers (offsets from BAR0).
const CAP_HCSPARAMS1: usize = 0x04;
const CAP_HCSPARAMS2: usize = 0x08;
const CAP_HCCPARAMS1: usize = 0x10;
const CAP_DBOFF: usize = 0x14;
const CAP_RTSOFF: usize = 0x18;
// Operational registers (offsets from CAPLENGTH).
const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_PAGESIZE: usize = 0x08;
const OP_CRCR: usize = 0x18;
const OP_DCBAAP: usize = 0x30;
const OP_CONFIG: usize = 0x38;
const OP_PORTS: usize = 0x400;
// Interrupter 0 (offsets from the runtime registers).
const RT_IR0: usize = 0x20;
const IR_IMAN: usize = 0x00;
const IMAN_IP: u32 = 1 << 0;
const IMAN_IE: u32 = 1 << 1;
const IR_ERSTSZ: usize = 0x08;
const IR_ERSTBA: usize = 0x10;
const IR_ERDP: usize = 0x18;

const CMD_RS: u32 = 1 << 0;
const CMD_HCRST: u32 = 1 << 1;
const CMD_INTE: u32 = 1 << 2;
const STS_HCH: u32 = 1 << 0;
const STS_HSE: u32 = 1 << 2;
const STS_EINT: u32 = 1 << 3;
const STS_CNR: u32 = 1 << 11;
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PED: u32 = 1 << 1;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PRC: u32 = 1 << 21;
/// Bits that are cleared by writing 1: never write them back by accident.
const PORTSC_RW1C: u32 = PORTSC_PED | (0x7f << 17);
const ERDP_EHB: u64 = 1 << 3;

// TRB types and bits.
const TRB_NORMAL: u32 = 1;
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_NOOP_CMD: u32 = 23;
const EV_TRANSFER: u32 = 32;
const EV_CMD_COMPLETION: u32 = 33;
const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_DIR_IN: u32 = 1 << 16;
const TRT_IN: u32 = 3 << 16;
const LINK_TC: u32 = 1 << 1;

// Controller DMA buffer: DCBAA, command ring, event ring, ERST.
const RING_TRBS: usize = 16;
const DCBAA_OFF: usize = 0x0000;
const CMD_OFF: usize = 0x1000;
const EV_OFF: usize = 0x2000;
const ERST_OFF: usize = 0x3000;
const MEM_SIZE: usize = 0x4000;
// Per-device DMA buffer: output context, input context, EP0 transfer ring, data.
const OUT_OFF: usize = 0x0000;
const IN_OFF: usize = 0x1000;
const TR_OFF: usize = 0x2000;
const DATA_OFF: usize = 0x3000;
const INT_TR_OFF: usize = 0x4000; // interrupt IN endpoint transfer ring
const INT_BUF_OFF: usize = 0x5000; // interrupt IN report buffer
const DEV_MEM_SIZE: usize = 0x6000;

/// Polls `done` every millisecond for up to one second.
fn wait(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..1000 {
        if done() {
            return true;
        }
        crate::sched::sleep(Duration::from_millis(1));
    }
    done()
}

/// Halts and resets the controller (xHCI 4.2). Must run before the rings are programmed.
fn reset(bar: &MmioRegion, op: usize) -> Result<(), &'static str> {
    let cmd = bar.read32(op + OP_USBCMD);
    if cmd & CMD_RS != 0 {
        bar.write32(op + OP_USBCMD, cmd & !CMD_RS);
    }
    if !wait(|| bar.read32(op + OP_USBSTS) & STS_HCH != 0) {
        return Err("did not halt");
    }
    bar.write32(op + OP_USBCMD, CMD_HCRST);
    if !wait(|| {
        bar.read32(op + OP_USBCMD) & CMD_HCRST == 0 && bar.read32(op + OP_USBSTS) & STS_CNR == 0
    }) {
        return Err("reset timed out");
    }
    Ok(())
}

/// Writes a TRB; the control word (with the cycle bit) goes last.
fn put(mem: &mut DmaBuf, off: usize, param: u64, status: u32, control: u32) {
    mem.write(off, param);
    mem.write(off + 8, status);
    fence(Ordering::SeqCst);
    mem.write(off + 12, control);
}

/// Reads one byte of DMA memory (through an aligned 32-bit read).
fn rd8(mem: &DmaBuf, off: usize) -> u8 {
    let w: u32 = mem.read(off & !3);
    (w >> ((off & 3) * 8)) as u8
}

/// Appends a TRB to a ring of `RING_TRBS` entries whose last entry is a Link TRB.
fn ring_push(mem: &mut DmaBuf, base: usize, enq: &mut usize, pcs: &mut u32, param: u64, status: u32, control: u32) {
    put(mem, base + *enq * 16, param, status, control | *pcs);
    *enq += 1;
    if *enq == RING_TRBS - 1 {
        // Hand the link TRB over with the current cycle bit and wrap.
        let pa = mem.pa(base).as_usize() as u64;
        put(mem, base + (RING_TRBS - 1) * 16, pa, 0, (TRB_LINK << 10) | LINK_TC | *pcs);
        *enq = 0;
        *pcs ^= 1;
    }
}

/// One addressed USB device: its slot, DMA memory and EP0 transfer ring state.
struct Dev {
    slot: u32,
    mem: DmaBuf,
    enq: usize,
    pcs: u32,
    int_enq: usize,
    int_pcs: u32,
}

/// HID keyboard usage (0x04..) -> Linux key code; 0 = unmapped.
const HID_KEYS: [u16; 102] = [0, 0, 0, 0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, 27, 43, 43, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 99, 70, 119, 110, 102, 104, 111, 107, 109, 106, 105, 108, 103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, 72, 73, 82, 83, 86, 127];
/// Modifier bits of byte 0 (LCtrl, LShift, LAlt, LGui, RCtrl, RShift, RAlt, RGui) -> Linux codes.
const HID_MODS: [u16; 8] = [29, 42, 56, 125, 97, 54, 100, 126];

/// Boot-protocol keyboard report: modifiers, reserved, 6 keys. Publishes the differences
/// against the previous report as EV_KEY (1 = press, 0 = release).
fn report_kbd(h: &mut Hid) {
    let mut r = [0u8; 8];
    for (i, b) in r.iter_mut().enumerate() {
        *b = rd8(&h.dev.mem, INT_BUF_OFF + i);
    }
    if r[2] == 1 {
        return; // phantom state: too many keys held, keep the previous report
    }
    let now = crate::time::now_ns();
    let mut batch = [InputEvent::default(); 32];
    let mut n = 0;
    for (i, code) in HID_MODS.iter().enumerate() {
        let bit = 1u8 << i;
        if (r[0] ^ h.prev[0]) & bit != 0 {
            let v = (r[0] & bit != 0) as i32;
            batch[n] = mk(h, now, input::ev::EV_KEY, *code, v, v);
            n += 1;
        }
    }
    for k in 2..8 {
        let (old, new) = (h.prev[k], r[k]);
        if old != 0 && !r[2..].contains(&old) {
            if let Some(&c) = HID_KEYS.get(old as usize).filter(|&&c| c != 0) {
                batch[n] = mk(h, now, input::ev::EV_KEY, c, 0, 0);
                n += 1;
            }
        }
        if new != 0 && !h.prev[2..].contains(&new) {
            if let Some(&c) = HID_KEYS.get(new as usize).filter(|&&c| c != 0) {
                batch[n] = mk(h, now, input::ev::EV_KEY, c, 1, 1);
                n += 1;
            }
        }
    }
    h.prev = r;
    if n > 0 {
        batch[n] = mk(h, now, input::ev::EV_SYN, input::ev::SYN_REPORT, 0, 0);
        n += 1;
        input::publish(&batch[..n]);
    }
}

const MAX_FIELDS: usize = 16;
const K_X: u8 = 1;
const K_Y: u8 = 2;
const K_WHEEL: u8 = 3;
const K_BTN: u8 = 16; // K_BTN + n = button n + 1

/// One input field of a HID report: where it sits and what it means.
#[derive(Clone, Copy, Default)]
struct Field {
    kind: u8,
    off: u32,
    size: u32,
    signed: bool,
    rel: bool,
    min: i32,
    max: i32,
}

/// Result of configuring a HID pointer endpoint.
struct HidInfo {
    dci: usize,
    mps: u32,
    fields: [Field; MAX_FIELDS],
    nfields: usize,
    bits: u32,
    kbd: bool,
}

/// A running HID pointer.
struct Hid {
    dev: Dev,
    dci: usize,
    rep_len: usize,
    id: u8,
    kind: DeviceKind,
    abs: [Option<AbsInfo>; 2],
    fields: [Field; MAX_FIELDS],
    nfields: usize,
    x: i32,
    y: i32,
    btn: u32,
    kbd: bool,
    prev: [u8; 8],
}

/// Minimal HID report descriptor parser: buttons, X, Y and wheel input fields.
/// Returns the fields and the total report size in bits; `None` if report ids are used.
fn parse_report(desc: &[u8]) -> Option<([Field; MAX_FIELDS], usize, u32)> {
    let mut f = [Field::default(); MAX_FIELDS];
    let mut nf = 0;
    let (mut page, mut size, mut count) = (0u32, 0u32, 0u32);
    let (mut lmin, mut lmax) = (0i32, 0i32);
    let mut usages = [0u32; 8];
    let mut nu = 0usize;
    let (mut umin, mut umax) = (0u32, 0u32);
    let mut off = 0u32;
    let mut i = 0;
    while i < desc.len() {
        let b = desc[i];
        if b == 0xfe {
            // Long item: skip it.
            if i + 1 >= desc.len() {
                break;
            }
            i += 3 + desc[i + 1] as usize;
            continue;
        }
        let sz = match b & 3 {
            3 => 4,
            n => n as usize,
        };
        if i + 1 + sz > desc.len() {
            break;
        }
        let mut v = 0u32;
        for k in 0..sz {
            v |= (desc[i + 1 + k] as u32) << (8 * k);
        }
        let sv = match sz {
            1 => v as u8 as i8 as i32,
            2 => v as u16 as i16 as i32,
            _ => v as i32,
        };
        i += 1 + sz;
        match (b >> 2) & 3 {
            0 => {
                if b >> 4 == 8 {
                    // Input item.
                    for k in 0..count {
                        let usage = if nu > 0 {
                            usages[(k as usize).min(nu - 1)]
                        } else if umin != 0 || umax != 0 {
                            umin + k
                        } else {
                            0
                        };
                        let constant = v & 1 != 0;
                        let kind = match (page, usage) {
                            (9, u) if (1..=8).contains(&u) => K_BTN + (u - 1) as u8,
                            (1, 0x30) => K_X,
                            (1, 0x31) => K_Y,
                            (1, 0x38) => K_WHEEL,
                            _ => 0,
                        };
                        if !constant && kind != 0 && nf < MAX_FIELDS {
                            f[nf] = Field {
                                kind,
                                off: off + k * size,
                                size,
                                signed: lmin < 0,
                                rel: v & 4 != 0,
                                min: lmin,
                                max: lmax,
                            };
                            nf += 1;
                        }
                    }
                    off += count * size;
                }
                // Local items are cleared after every main item.
                nu = 0;
                umin = 0;
                umax = 0;
            }
            1 => match b >> 4 {
                0 => page = v,
                1 => lmin = sv,
                2 => lmax = if lmin >= 0 { v as i32 } else { sv },
                7 => size = v,
                8 => return None, // report ids are not supported yet
                9 => count = v,
                _ => {}
            },
            2 => match b >> 4 {
                0 => {
                    if nu < 8 {
                        usages[nu] = v;
                        nu += 1;
                    }
                }
                1 => umin = v,
                2 => umax = v,
                _ => {}
            },
            _ => {}
        }
    }
    Some((f, nf, off))
}

/// Extracts `size` bits starting at bit `off` (little-endian bit order).
fn get_bits(r: &[u8], off: u32, size: u32) -> u32 {
    let mut v = 0u32;
    for b in 0..size.min(32) {
        let bit = off + b;
        let byte = (bit / 8) as usize;
        if byte < r.len() && (r[byte] >> (bit % 8)) & 1 != 0 {
            v |= 1 << b;
        }
    }
    v
}

fn mk(h: &Hid, now: u64, ev_type: u16, code: u16, value: i32, raw: i32) -> InputEvent {
    InputEvent {
        time_ns: now,
        device: h.id,
        kind: h.kind as u8,
        ev_type,
        code,
        _reserved: 0,
        value,
        raw,
    }
}

/// Decodes the report in the endpoint's buffer and publishes the changes as input events.
fn report(h: &mut Hid) {
    if h.kbd {
        return report_kbd(h);
    }
    let n_bytes = h.rep_len.min(64);
    let mut r = [0u8; 64];
    for (i, b) in r.iter_mut().enumerate().take(n_bytes) {
        *b = rd8(&h.dev.mem, INT_BUF_OFF + i);
    }
    let r = &r[..n_bytes];
    let now = crate::time::now_ns();
    let screen = crate::drivers::display::screen_size();
    let mut batch = [InputEvent::default(); 16];
    let mut n = 0;
    let mut btn = 0u32;
    for fi in 0..h.nfields {
        let f = h.fields[fi];
        let raw = get_bits(r, f.off, f.size);
        let val = if f.signed && f.size > 0 && f.size < 32 {
            ((raw << (32 - f.size)) as i32) >> (32 - f.size)
        } else {
            raw as i32
        };
        match f.kind {
            K_X | K_Y => {
                let is_x = f.kind == K_X;
                if f.rel {
                    if val != 0 && n < 14 {
                        let code = if is_x { input::ev::REL_X } else { input::ev::REL_Y };
                        batch[n] = mk(h, now, input::ev::EV_REL, code, val, val);
                        n += 1;
                    }
                } else {
                    let last = if is_x { h.x } else { h.y };
                    if last != val && n < 14 {
                        if is_x {
                            h.x = val;
                        } else {
                            h.y = val;
                        }
                        let scaled = match (h.abs[if is_x { 0 } else { 1 }], screen) {
                            (Some(info), Some((w, sh))) => input::scale_abs(val, &info, if is_x { w } else { sh }),
                            _ => val,
                        };
                        let code = if is_x { input::ev::ABS_X } else { input::ev::ABS_Y };
                        batch[n] = mk(h, now, input::ev::EV_ABS, code, scaled, val);
                        n += 1;
                    }
                }
            }
            K_WHEEL => {
                if val != 0 && n < 14 {
                    batch[n] = mk(h, now, input::ev::EV_REL, input::ev::REL_WHEEL, val, val);
                    n += 1;
                }
            }
            k if k >= K_BTN => {
                if val != 0 {
                    btn |= 1 << (k - K_BTN);
                }
            }
            _ => {}
        }
    }
    let codes = [input::ev::BTN_LEFT, input::ev::BTN_RIGHT, input::ev::BTN_MIDDLE];
    for (i, code) in codes.iter().enumerate() {
        let bit = 1u32 << i;
        if (btn ^ h.btn) & bit != 0 && n < 14 {
            let v = (btn & bit != 0) as i32;
            batch[n] = mk(h, now, input::ev::EV_KEY, *code, v, v);
            n += 1;
        }
    }
    h.btn = btn;
    if n > 0 {
        batch[n] = mk(h, now, input::ev::EV_SYN, input::ev::SYN_REPORT, 0, 0);
        n += 1;
        input::publish(&batch[..n]);
    }
}

/// Shared level-triggered INTx handler: acknowledge, then consume every pending event.
fn xhci_irq(_intid: u32, ctx: usize) {
    // SAFETY: registered by `init` with a leaked `Xhci`; once interrupts are on, only this
    // handler touches it.
    let x: &mut Xhci = unsafe { &mut *(ctx as *mut Xhci) };
    let ir = x.rt + RT_IR0;
    usb_count_irq(ctx); // A19-3
    if USB_BUSY.load(Ordering::Acquire) {
        // A19 paso 2c-B: a log flush is polling this event ring; only acknowledge.
        x.bar.write32(x.op + OP_USBSTS, STS_EINT);
        x.bar.write32(ir + IR_IMAN, IMAN_IP | IMAN_IE);
        return;
    }
    // A15c: no IMAN.IP gate. With MSI-X the xHC clears IP itself, so it may read 0 here; on a
    // shared INTx line an empty drain is harmless. Acknowledge, clear EHB (so the next event
    // raises a new interrupt), then drain.
    x.bar.write32(x.op + OP_USBSTS, STS_EINT);
    x.bar.write32(ir + IR_IMAN, IMAN_IP | IMAN_IE);
    let erdp = x.pa(EV_OFF + x.ev_deq * 16) | ERDP_EHB;
    x.write64(ir + IR_ERDP, erdp);
    while let Some(ev) = x.next_event() {
        x.dispatch(ev);
    }
}

// ---- A19-3: xhci-watch (missed-interrupt rescue, diagnostics, periodic log flush) ----
const XH_MAX: usize = 4;
static XH_ALL: [core::sync::atomic::AtomicUsize; XH_MAX] =
    [const { core::sync::atomic::AtomicUsize::new(0) }; XH_MAX];
static XH_IRQS: [core::sync::atomic::AtomicU32; XH_MAX] =
    [const { core::sync::atomic::AtomicU32::new(0) }; XH_MAX];
static XH_RESCUED: [core::sync::atomic::AtomicU32; XH_MAX] =
    [const { core::sync::atomic::AtomicU32::new(0) }; XH_MAX];
static HID_REPORTS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static WATCH_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn usb_count_irq(ctx: usize) {
    for i in 0..XH_MAX {
        if XH_ALL[i].load(Ordering::Relaxed) == ctx {
            XH_IRQS[i].fetch_add(1, Ordering::Relaxed);
            return;
        }
    }
}

// A19-3b: controllers left without an interrupt (polled every 8 ms).
static XH_POLL: [core::sync::atomic::AtomicBool; XH_MAX] =
    [const { core::sync::atomic::AtomicBool::new(false) }; XH_MAX];

fn usb_watch_add(ctx: usize, poll: bool) {
    for i in 0..XH_MAX {
        if XH_ALL[i].compare_exchange(0, ctx, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            XH_POLL[i].store(poll, Ordering::Release);
            return;
        }
    }
}

fn usb_watch_diag() -> bool {
    crate::bootargs::value("xhcidiag") == Some("1")
}

/// The thread only exists when needed: a controller without an interrupt, the USB log
/// (`usblog=`) or `xhcidiag=1`.
fn usb_watch_start() {
    let poll = (0..XH_MAX).any(|i| XH_ALL[i].load(Ordering::Acquire) != 0 && XH_POLL[i].load(Ordering::Acquire));
    let need = poll || XHCI_ST.load(Ordering::Acquire) != 0 || usb_watch_diag();
    if !need || WATCH_ON.swap(true, Ordering::AcqRel) {
        return;
    }
    match crate::sched::spawn("xhci-watch", usb_watch) {
        Ok(h) => core::mem::forget(h),
        Err(_) => warn!("xhci: cannot start xhci-watch"),
    }
}

/// Polls the controllers without an interrupt every 8 ms; otherwise wakes every 5 s for a
/// safety drain of all controllers (events found there mean lost interrupts: warned once),
/// the USB log flush (A19 2c-C) and, with `xhcidiag=1`, the counters.
fn usb_watch() {
    let diag = usb_watch_diag();
    let poll = (0..XH_MAX).any(|i| XH_POLL[i].load(Ordering::Acquire));
    let ms: u64 = if poll { 8 } else { 5000 };
    let mut last = ([0u32; XH_MAX], [0u32; XH_MAX], 0u32);
    let (mut since, mut lines, mut warned) = (0u64, 0u32, false);
    loop {
        since += ms;
        let slow = since >= 5000;
        for i in 0..XH_MAX {
            let p = XH_ALL[i].load(Ordering::Acquire);
            if p == 0 || !(slow || XH_POLL[i].load(Ordering::Relaxed)) {
                continue;
            }
            if USB_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
                continue;
            }
            let g = USB_IRQ_GUARD.lock();
            // SAFETY: `p` is a leaked `Xhci`. USB_BUSY keeps log flushes away and the guard masks
            // local IRQs (SMP is off), so `xhci_irq` cannot touch the event ring meanwhile.
            let x: &mut Xhci = unsafe { &mut *(p as *mut Xhci) };
            let mut k = 0u32;
            while let Some(ev) = x.next_event() {
                x.dispatch(ev);
                k += 1;
            }
            if k > 0 {
                let erdp = x.pa(EV_OFF + x.ev_deq * 16) | ERDP_EHB;
                x.write64(x.rt + RT_IR0 + IR_ERDP, erdp);
                XH_RESCUED[i].fetch_add(k, Ordering::Relaxed);
            }
            USB_BUSY.store(false, Ordering::Release);
            drop(g);
        }
        if slow {
            since = 0;
            let lost = (0..XH_MAX)
                .any(|i| !XH_POLL[i].load(Ordering::Relaxed) && XH_RESCUED[i].load(Ordering::Relaxed) >= 16);
            if lost && !warned {
                warned = true;
                warn!("xhci: events found without an interrupt (lost IRQs?)");
            }
            if diag && lines < 300 {
                let irqs: [u32; XH_MAX] = core::array::from_fn(|i| XH_IRQS[i].load(Ordering::Relaxed));
                let resc: [u32; XH_MAX] = core::array::from_fn(|i| XH_RESCUED[i].load(Ordering::Relaxed));
                let hid = HID_REPORTS.load(Ordering::Relaxed);
                if (irqs, resc, hid) != last {
                    lines += 1;
                    info!("xhci-watch: irqs {:?} rescued {:?} hid reports {}", irqs, resc, hid);
                    last = (irqs, resc, hid);
                }
            }
            usblog_flush();
        }
        crate::sched::sleep(Duration::from_millis(ms));
    }
}

// ---- A20-3b: devices behind a USB hub (one level) ----
/// Where a device behind a hub sits (for its slot context).
#[derive(Clone, Copy)]
struct HubVia {
    speed: u32,    // xHCI speed id of the device (1 FS, 2 LS, 3 HS)
    route: u32,    // route string (hub port in the low nibble)
    hub_slot: u32, // slot of the hub (TT hub slot id)
    hub_port: u32, // hub port number (TT port)
    tt: bool,      // LS/FS device behind a high-speed hub: needs the transaction translator
}

/// A configured hub on a root-hub port; its `Dev` is kept to talk to its EP0.
struct Hub {
    dev: Dev,
    slot: u32,
    root_port: usize,
    speed: u32,
    nports: u32,
    children: [u32; 16], // slot of the device on each port (0 = none)
    failed: u32,         // ports whose device failed to enumerate (bit = port)
    dci: usize,          // A20-3c: status-change interrupt IN endpoint (0 = none: polling)
    mps: u32,            // its max packet size
    armed: bool,         // a Normal TRB is queued on it
    mask: u32,           // ports with a pending change (bit = port; bit 0 = the hub)
}

static LAST_ENUM_SLOT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static HUBS_PRESENT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static HUBWATCH_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static HUBWATCH_EV: crate::sync::event::Event = crate::sync::event::Event::new();
/// A hub without an interrupt endpoint exists: `usb-hubwatch` must poll.
static HUBS_POLL: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Slot of the hub being scanned (out of `Xhci.hubs`) and whether its endpoint reported meanwhile.
static SCAN_SLOT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static SCAN_GOT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn usb_hubwatch_start() {
    if !HUBS_PRESENT.load(Ordering::Acquire) || HUBWATCH_ON.swap(true, Ordering::AcqRel) {
        return;
    }
    match crate::sched::spawn("usb-hubwatch", usb_hubwatch) {
        Ok(h) => core::mem::forget(h),
        Err(_) => warn!("xhci: cannot start usb-hubwatch"),
    }
}

/// Polls the downstream ports of every hub twice a second (hub interrupt endpoint: later).
fn usb_hubwatch() {
    loop {
        if HUBS_POLL.load(Ordering::Acquire) {
            crate::sched::sleep(Duration::from_millis(500)); // a hub without interrupt endpoint
        } else {
            HUBWATCH_EV.wait();
            HUBWATCH_EV.reset();
            crate::sched::sleep(Duration::from_millis(100)); // coalesce bursts
        }
        for i in 0..XH_MAX {
            let p = XH_ALL[i].load(Ordering::Acquire);
            if p == 0 {
                continue;
            }
            let mut tries = 0;
            while USB_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
                tries += 1;
                if tries > 400 {
                    break;
                }
                crate::sched::sleep(Duration::from_millis(5));
            }
            if tries > 400 {
                continue;
            }
            // SAFETY: `p` is a leaked `Xhci`; USB_BUSY (held) keeps `xhci_irq` and log flushes off
            // the event ring until the drain below.
            let x: &mut Xhci = unsafe { &mut *(p as *mut Xhci) };
            let n = x.hubs.len();
            for hi in 0..n {
                x.hub_scan(hi, false);
            }
            let g = USB_IRQ_GUARD.lock();
            while let Some(ev) = x.next_event() {
                x.dispatch(ev);
            }
            USB_BUSY.store(false, Ordering::Release);
            drop(g);
        }
    }
}

// ---- A20-2: hot-plug of HID devices on root-hub ports ----
static XH_PEND: [core::sync::atomic::AtomicU64; XH_MAX] =
    [const { core::sync::atomic::AtomicU64::new(0) }; XH_MAX];
/// Ports in use (bit = port number): boot devices and hot-plugged ones.
static XH_KNOWN: [core::sync::atomic::AtomicU64; XH_MAX] =
    [const { core::sync::atomic::AtomicU64::new(0) }; XH_MAX];
static HOTPLUG_EV: crate::sync::event::Event = crate::sync::event::Event::new();
static HOTPLUG_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Input ids of unplugged HIDs, reused by the next device of the same kind (the input layer
/// has no way to remove a device).
static FREE_IDS: crate::sync::SpinLock<alloc::vec::Vec<(core::mem::Discriminant<DeviceKind>, u8)>> =
    crate::sync::SpinLock::new(alloc::vec::Vec::new());

fn hid_id_take(kind: DeviceKind) -> Option<u8> {
    let mut f = FREE_IDS.lock();
    let k = f.iter().position(|e| e.0 == core::mem::discriminant(&kind))?;
    Some(f.swap_remove(k).1)
}

fn hid_id_put(kind: DeviceKind, id: u8) {
    FREE_IDS.lock().push((core::mem::discriminant(&kind), id));
}

/// Root-hub port of a running HID (slot context in the output device context).
fn hid_port(h: &Hid) -> usize {
    let v: u32 = h.dev.mem.read(OUT_OFF + 4);
    ((v >> 16) & 0xff) as usize
}

/// From `dispatch` (any context): remembers the port and wakes the hot-plug thread.
fn usb_port_event(ctx: usize, port: u32) {
    if port == 0 || port > 63 {
        return;
    }
    for i in 0..XH_MAX {
        if XH_ALL[i].load(Ordering::Relaxed) == ctx {
            XH_PEND[i].fetch_or(1u64 << port, Ordering::AcqRel);
            HOTPLUG_EV.set();
            return;
        }
    }
}

fn usb_hotplug_add(ctx: usize, known: u64) {
    for i in 0..XH_MAX {
        if XH_ALL[i].load(Ordering::Acquire) == ctx {
            XH_KNOWN[i].store(known, Ordering::Release);
            return;
        }
    }
}

fn usb_hotplug_start() {
    if XH_ALL[0].load(Ordering::Acquire) == 0 || HOTPLUG_ON.swap(true, Ordering::AcqRel) {
        return;
    }
    match crate::sched::spawn("usb-hotplug", usb_hotplug) {
        Ok(h) => core::mem::forget(h),
        Err(_) => warn!("xhci: cannot start usb-hotplug"),
    }
}

/// Sleeps on HOTPLUG_EV; handles the marked ports of each controller with USB_BUSY held
/// (enumeration polls the event ring), then hands the ring back to the interrupt handler.
fn usb_hotplug() {
    loop {
        HOTPLUG_EV.wait();
        HOTPLUG_EV.reset();
        // Connect debounce (USB: at least 100 ms) and coalescing of event bursts.
        crate::sched::sleep(Duration::from_millis(150));
        for i in 0..XH_MAX {
            let p = XH_ALL[i].load(Ordering::Acquire);
            if p == 0 {
                continue;
            }
            let pend = XH_PEND[i].swap(0, Ordering::AcqRel);
            if pend == 0 {
                continue;
            }
            let mut tries = 0;
            while USB_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
                tries += 1;
                if tries > 400 {
                    break;
                }
                crate::sched::sleep(Duration::from_millis(5));
            }
            if tries > 400 {
                XH_PEND[i].fetch_or(pend, Ordering::AcqRel);
                continue;
            }
            // SAFETY: `p` is a leaked `Xhci`; USB_BUSY (held) keeps `xhci_irq` and log flushes off
            // the event ring until the drain below.
            let x: &mut Xhci = unsafe { &mut *(p as *mut Xhci) };
            for port in 1..64usize {
                if pend & (1u64 << port) != 0 {
                    x.hotplug_port(i, port);
                }
            }
            let g = USB_IRQ_GUARD.lock();
            while let Some(ev) = x.next_event() {
                x.dispatch(ev);
            }
            USB_BUSY.store(false, Ordering::Release);
            drop(g);
        }
    }
}

// ---- A19 paso 2c-B: kernel log copied to the USB log area ----
const UL_CAP: usize = 65536;
/// First log sector written by the continuous log (0 = marker, 1 = 2c-A test sector).
const UL_FIRST: u32 = 2;

struct UsbLog {
    buf: [u8; UL_CAP],
    len: usize,
    /// Bytes of the (partial) first sector already on the stick.
    written: usize,
    /// Log sector (counted from `UL_FIRST`) that `buf[0]` belongs to.
    base: u32,
    full: bool,
    failed: bool,
}

impl UsbLog {
    const fn new() -> Self {
        Self { buf: [0; UL_CAP], len: 0, written: 0, base: 0, full: false, failed: false }
    }
}

static USBLOG: crate::sync::SpinLock<UsbLog> = crate::sync::SpinLock::new(UsbLog::new());
/// Masks local IRQs while the event ring is drained at the end of a flush.
static USB_IRQ_GUARD: crate::sync::SpinLock<()> = crate::sync::SpinLock::new(());
/// Set while a flush polls the event ring: `xhci_irq` then only acknowledges.
static USB_BUSY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Panic flush: no scheduler, so waits are bounded spins.
static USB_PANIC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The leaked `Xhci` that owns the log storage (0 = none).
static XHCI_ST: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

struct UlLine {
    b: [u8; 320],
    n: usize,
}

impl core::fmt::Write for UlLine {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &c in s.as_bytes() {
            if self.n < self.b.len() {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
        Ok(())
    }
}

/// Appends text to the RAM buffer ("\n" becomes CRLF); what does not fit is dropped.
fn ul_append(bytes: &[u8]) {
    let mut g = USBLOG.lock();
    for &c in bytes {
        let need = if c == b'\n' { 2 } else { 1 };
        if g.len + need > UL_CAP {
            continue;
        }
        if c == b'\n' {
            let i = g.len;
            g.buf[i] = b'\r';
            g.len = i + 1;
        }
        let i = g.len;
        g.buf[i] = c;
        g.len = i + 1;
    }
}

/// Called by `console::log` for every message (any context: it only copies to RAM).
pub fn usblog_capture(tag: &str, args: core::fmt::Arguments) {
    use core::fmt::Write;
    let ns = crate::time::Instant::now().as_nanos() as u64;
    let mut l = UlLine { b: [0; 320], n: 0 };
    let _ = write!(l, "[{:4}.{:06} {}{}] ", ns / 1_000_000_000, (ns / 1000) % 1_000_000, tag, crate::percpu::id());
    let _ = l.write_fmt(args);
    ul_append(&l.b[..l.n]);
    ul_append(b"\n");
}

/// Writes the buffered log to the USB. Thread context only (it sleeps while polling).
pub fn usblog_flush() {
    usblog_run(false);
}

/// Panic text (no header) and a best-effort flush without the scheduler.
pub fn usblog_panic(args: core::fmt::Arguments) {
    use core::fmt::Write;
    let mut l = UlLine { b: [0; 320], n: 0 };
    let _ = l.write_fmt(args);
    ul_append(&l.b[..l.n]);
    usblog_run(true);
}

fn usblog_run(panic: bool) {
    let p = XHCI_ST.load(Ordering::Acquire);
    if p == 0 || USB_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    if panic {
        USB_PANIC.store(true, Ordering::Release);
    }
    // SAFETY: `p` is a leaked `Xhci`. USB_BUSY (taken above) keeps `xhci_irq` from touching the
    // event ring until the flush is over, and only one flush runs at a time.
    let x: &mut Xhci = unsafe { &mut *(p as *mut Xhci) };
    x.usblog_flush_all();
}

// ---- USB mass storage, Bulk-Only Transport (A19 paso 2b: read-only probe, polling) ----
const ST_OUT_RING: usize = 0x0000;
const ST_IN_RING: usize = 0x1000;
const ST_CBW: usize = 0x2000;
const ST_CSW: usize = 0x2040;
const ST_DATA: usize = 0x3000;
const ST_DATA_MAX: usize = 0x8000;
const ST_MEM_SIZE: usize = 0xb000;

/// Bulk-Only mass storage interface found in a configuration descriptor.
struct MsInfo {
    conf_val: u8,
    iface: u8,
    ep_in: u8,
    ep_out: u8,
    mps_in: u32,
    mps_out: u32,
    burst_in: u32,
    burst_out: u32,
}

/// An addressed mass-storage device: its slot (`dev`), bulk rings and a command/data buffer.
struct Storage {
    dev: Dev,
    mem: DmaBuf,
    dci_in: usize,
    dci_out: usize,
    out_enq: usize,
    out_pcs: u32,
    in_enq: usize,
    in_pcs: u32,
    tag: u32,
    block_size: u32,
    blocks: u64,
    /// Verified log area (first LBA, sectors): the only place `write_sectors` may touch.
    log: Option<(u32, u32)>,
}

/// Looks for a Bulk-Only (class 8, subclass 6, protocol 0x50) interface, alternate setting 0.
fn parse_storage(cfg: &[u8]) -> Option<MsInfo> {
    let mut conf_val = 0u8;
    let mut iface = 0u8;
    let mut in_ms = false;
    let mut found = false;
    let mut ep_in: Option<(u8, u32, u32)> = None; // address, max packet, max burst
    let mut ep_out: Option<(u8, u32, u32)> = None;
    let mut last = 0u8; // endpoint the next SuperSpeed companion belongs to: 1 = IN, 2 = OUT
    let mut i = 0;
    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len < 2 || i + len > cfg.len() {
            break;
        }
        match cfg[i + 1] {
            2 if len >= 6 => conf_val = cfg[i + 5],
            4 if len >= 9 => {
                last = 0;
                in_ms = !found && cfg[i + 3] == 0 && cfg[i + 5] == 8 && cfg[i + 6] == 6 && cfg[i + 7] == 0x50;
                if in_ms {
                    iface = cfg[i + 2];
                    found = true;
                }
            }
            5 if in_ms && len >= 7 && (cfg[i + 3] & 3) == 2 => {
                let addr = cfg[i + 2];
                let mps = (cfg[i + 4] as u32 | ((cfg[i + 5] as u32) << 8)) & 0x7ff;
                if addr & 0x80 != 0 {
                    ep_in = Some((addr, mps, 0));
                    last = 1;
                } else {
                    ep_out = Some((addr, mps, 0));
                    last = 2;
                }
            }
            0x30 if in_ms && len >= 3 => {
                let burst = cfg[i + 2] as u32;
                if last == 1 {
                    if let Some(e) = ep_in.as_mut() {
                        e.2 = burst;
                    }
                } else if last == 2 {
                    if let Some(e) = ep_out.as_mut() {
                        e.2 = burst;
                    }
                }
            }
            _ => {}
        }
        i += len;
    }
    let (ei, eo) = (ep_in?, ep_out?);
    if !found {
        return None;
    }
    Some(MsInfo { conf_val, iface, ep_in: ei.0, ep_out: eo.0, mps_in: ei.1, mps_out: eo.1, burst_in: ei.2, burst_out: eo.2 })
}

/// Copies bytes out of DMA memory.
fn read_dma(mem: &DmaBuf, off: usize, out: &mut [u8]) {
    for (i, b) in out.iter_mut().enumerate() {
        *b = rd8(mem, off + i);
    }
}

fn le64(b: &[u8]) -> u64 {
    let mut v = 0u64;
    for (i, x) in b.iter().take(8).enumerate() {
        v |= (*x as u64) << (8 * i);
    }
    v
}

/// Fills a bulk endpoint context in the input context (xHCI 6.2.3): `ty` 2 = OUT, 6 = IN.
fn set_bulk_ctx(mem: &mut DmaBuf, off: usize, ty: u32, mps: u32, burst: u32, ring: u64) {
    mem.write(off, 0u32);
    mem.write(off + 4, (3u32 << 1) | (ty << 3) | (burst << 8) | (mps << 16)); // CErr 3
    mem.write(off + 8, (ring as u32) | 1); // dequeue pointer + DCS
    mem.write(off + 12, (ring >> 32) as u32);
    mem.write(off + 16, mps); // average TRB length
}

struct Xhci {
    bar: MmioRegion,
    op: usize,
    rt: usize,
    db: usize,
    ctx: usize, // context size in bytes: 32 or 64
    mem: DmaBuf,
    scratch: Option<DmaBuf>,
    cmd_enq: usize,
    cmd_pcs: u32,
    ev_deq: usize,
    ev_ccs: u32,
    hid: alloc::vec::Vec<Hid>,
    storage: alloc::vec::Vec<Storage>,
    hubs: alloc::vec::Vec<Hub>, // A20-3b
}

impl Xhci {
    fn pa(&self, off: usize) -> u64 {
        self.mem.pa(off).as_usize() as u64
    }

    fn write64(&self, reg: usize, v: u64) {
        self.bar.write32(reg, v as u32);
        self.bar.write32(reg + 4, (v >> 32) as u32);
    }

    /// Programs DCBAA, command ring and event ring (controller halted and reset).
    fn new(bar: MmioRegion, op: usize, slots: u32, scratch: u32, ctx: usize) -> Result<Xhci, &'static str> {
        let rt = (bar.read32(CAP_RTSOFF) & !0x1f) as usize;
        let db = (bar.read32(CAP_DBOFF) & !0x3) as usize;
        let mem = DmaBuf::new(MEM_SIZE).ok_or("out of DMA memory")?;
        let mut x = Xhci {
            bar,
            op,
            rt,
            db,
            ctx,
            mem,
            scratch: None,
            cmd_enq: 0,
            cmd_pcs: 1,
            ev_deq: 0,
            ev_ccs: 1,
            hid: alloc::vec::Vec::new(),
            storage: alloc::vec::Vec::new(),
            hubs: alloc::vec::Vec::new(),
        };
        if scratch > 0 {
            if scratch > 512 {
                return Err("too many scratchpad buffers");
            }
            let sp = DmaBuf::new((1 + scratch as usize) * 0x1000).ok_or("out of DMA memory")?;
            for i in 0..scratch as usize {
                let pa = sp.pa((1 + i) * 0x1000).as_usize() as u64;
                sp.write(i * 8, pa);
            }
            let arr = sp.pa(0).as_usize() as u64;
            x.mem.write(DCBAA_OFF, arr);
            x.scratch = Some(sp);
        }
        x.bar.write32(op + OP_CONFIG, slots);
        let dcbaa = x.pa(DCBAA_OFF);
        x.write64(op + OP_DCBAAP, dcbaa);
        let cmd_pa = x.pa(CMD_OFF);
        put(&mut x.mem, CMD_OFF + (RING_TRBS - 1) * 16, cmd_pa, 0, (TRB_LINK << 10) | LINK_TC);
        x.write64(op + OP_CRCR, cmd_pa | 1);
        let ev_pa = x.pa(EV_OFF);
        x.mem.write(ERST_OFF, ev_pa);
        x.mem.write(ERST_OFF + 8, RING_TRBS as u32);
        x.mem.write(ERST_OFF + 12, 0u32);
        let ir = rt + RT_IR0;
        let erst = x.pa(ERST_OFF);
        x.bar.write32(ir + IR_ERSTSZ, 1);
        x.write64(ir + IR_ERDP, ev_pa);
        x.write64(ir + IR_ERSTBA, erst);
        Ok(x)
    }

    fn start(&self) -> Result<(), &'static str> {
        self.bar.write32(self.op + OP_USBCMD, CMD_RS);
        if !wait(|| self.bar.read32(self.op + OP_USBSTS) & STS_HCH == 0) {
            return Err("did not start");
        }
        Ok(())
    }

    fn stop(&self) {
        let cmd = self.bar.read32(self.op + OP_USBCMD);
        self.bar.write32(self.op + OP_USBCMD, cmd & !CMD_RS);
        wait(|| self.bar.read32(self.op + OP_USBSTS) & STS_HCH != 0);
    }

    /// Takes the next event TRB if the controller has posted one: (param, status, control).
    fn next_event(&mut self) -> Option<(u64, u32, u32)> {
        let off = EV_OFF + self.ev_deq * 16;
        let control: u32 = self.mem.read(off + 12);
        if control & 1 != self.ev_ccs {
            return None;
        }
        let param: u64 = self.mem.read(off);
        let status: u32 = self.mem.read(off + 8);
        self.ev_deq += 1;
        if self.ev_deq == RING_TRBS {
            self.ev_deq = 0;
            self.ev_ccs ^= 1;
        }
        let erdp = self.pa(EV_OFF + self.ev_deq * 16) | ERDP_EHB;
        self.write64(self.rt + RT_IR0 + IR_ERDP, erdp);
        Some((param, status, control))
    }

    /// Waits (polling) for an event of type `kind`; other events are consumed and dropped.
    fn wait_event(&mut self, kind: u32) -> Result<(u64, u32, u32), &'static str> {
        for _ in 0..1000 {
            while let Some(ev) = self.next_event() {
                if (ev.2 >> 10) & 0x3f == kind {
                    return Ok(ev);
                }
                self.dispatch(ev);
            }
            crate::sched::sleep(Duration::from_millis(1));
        }
        Err("event timed out")
    }

    /// Queues one command TRB and waits for its completion: (completion code, slot id).
    fn command(&mut self, param: u64, status: u32, control: u32) -> Result<(u32, u32), &'static str> {
        ring_push(&mut self.mem, CMD_OFF, &mut self.cmd_enq, &mut self.cmd_pcs, param, status, control);
        fence(Ordering::SeqCst);
        self.bar.write32(self.db, 0);
        let (_, status, control) = self.wait_event(EV_CMD_COMPLETION)?;
        Ok((status >> 24, control >> 24))
    }

    /// Resets a root-hub port (1-based) and returns its speed id.
    fn reset_port(&self, port: usize) -> Result<u32, &'static str> {
        let reg = self.op + OP_PORTS + (port - 1) * 0x10;
        let v = self.bar.read32(reg);
        // a19 usb3 skip: a SuperSpeed port that is already enabled and in U0 must not be reset.
        if ((v >> 10) & 0xf) >= 4 && v & PORTSC_PED != 0 && ((v >> 5) & 0xf) == 0 {
            info!("xhci: port {} already enabled (SuperSpeed, U0, portsc {:#x}), no reset", port, v);
            // Acknowledge the change bits only (CSC..CEC); never write PED.
            self.bar.write32(reg, (v & !PORTSC_RW1C) | (v & 0x00fe_0000));
            return Ok((v >> 10) & 0xf);
        }
        self.bar.write32(reg, (v & !PORTSC_RW1C) | PORTSC_PR);
        if !wait(|| self.bar.read32(reg) & PORTSC_PRC != 0) {
            return Err("port reset timed out");
        }
        let v = self.bar.read32(reg);
        self.bar.write32(reg, (v & !PORTSC_RW1C) | PORTSC_PRC); // acknowledge
        let v = self.bar.read32(reg);
        if v & PORTSC_PED == 0 {
            return Err("port not enabled after reset");
        }
        Ok((v >> 10) & 0xf)
    }

    /// Control transfer on EP0: an IN data stage if `len > 0`, otherwise none.
    /// Returns the completion code (1 = success, 13 = short packet).
    fn control(&mut self, d: &mut Dev, setup: u64, len: u32) -> Result<u32, &'static str> {
        let data_pa = d.mem.pa(DATA_OFF).as_usize() as u64;
        if len > 0 {
            ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, setup, 8, (TRB_SETUP << 10) | TRB_IDT | TRT_IN);
            ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, data_pa, len, (TRB_DATA << 10) | TRB_DIR_IN);
            ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, 0, 0, (TRB_STATUS << 10) | TRB_IOC);
        } else {
            ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, setup, 8, (TRB_SETUP << 10) | TRB_IDT);
            ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, 0, 0, (TRB_STATUS << 10) | TRB_IOC | TRB_DIR_IN);
        }
        fence(Ordering::SeqCst);
        self.bar.write32(self.db + 4 * d.slot as usize, 1); // doorbell: EP0 (DCI 1)
        let (_, status, _) = self.wait_transfer(d.slot, 1)?;
        Ok(status >> 24)
    }

    /// Waits (polling) for the Transfer Event of endpoint `dci` of `slot`; every other event
    /// (HID reports, port changes...) goes to `dispatch`, so a report arriving in the middle of a
    /// control transfer is never mistaken for its completion.
    fn wait_transfer(&mut self, slot: u32, dci: u32) -> Result<(u64, u32, u32), &'static str> {
        for _ in 0..1000 {
            while let Some(ev) = self.next_event() {
                if (ev.2 >> 10) & 0x3f == EV_TRANSFER && (ev.2 >> 24) == slot && (ev.2 >> 16) & 0x1f == dci {
                    return Ok(ev);
                }
                self.dispatch(ev);
            }
            crate::sched::sleep(Duration::from_millis(1));
        }
        Err("event timed out")
    }

    /// Handles an event nobody is waiting for: HID reports are decoded and the endpoint re-armed.
    fn dispatch(&mut self, ev: (u64, u32, u32)) {
        if (ev.2 >> 10) & 0x3f == 34 {
            // A20-2: Port Status Change; the port id is in bits 31:24 of the parameter.
            usb_port_event(self as *mut Xhci as usize, ((ev.0 >> 24) & 0xff) as u32);
            return;
        }
        if (ev.2 >> 10) & 0x3f != EV_TRANSFER {
            return;
        }
        let code = ev.1 >> 24;
        let slot = ev.2 >> 24;
        let epid = (ev.2 >> 16) & 0x1f;
        // A20-3c: status-change report of a hub (bitmap: bit n = port n changed).
        if let Some(h) = self.hubs.iter_mut().find(|h| h.slot == slot) {
            if h.dci != 0 && epid == h.dci as u32 {
                h.armed = false;
                if code == 1 || code == 13 {
                    let mut m = 0u32;
                    for k in 0..4 {
                        m |= (rd8(&h.dev.mem, INT_BUF_OFF + k) as u32) << (8 * k);
                    }
                    h.mask |= m;
                } else {
                    h.mask |= 0xffff_fffe; // error: look at every port
                }
                HUBWATCH_EV.set();
            }
            return;
        }
        if slot == SCAN_SLOT.load(Ordering::Acquire) && epid != 1 {
            SCAN_GOT.store(true, Ordering::Release);
            return;
        }
        let Some(idx) = self.hid.iter().position(|h| h.dev.slot == slot) else {
            return;
        };
        if (ev.2 >> 16) & 0x1f != self.hid[idx].dci as u32 {
            return; // not the interrupt endpoint (e.g. a late EP0 completion)
        }
        if code == 1 || code == 13 {
            HID_REPORTS.fetch_add(1, Ordering::Relaxed); // A19-3
            report(&mut self.hid[idx]);
            self.queue_report(idx);
        }
    }

    /// Queues one Normal TRB for the endpoint's next report and rings its doorbell.
    fn queue_report(&mut self, idx: usize) {
        let db = self.db;
        let h = &mut self.hid[idx];
        let pa = h.dev.mem.pa(INT_BUF_OFF).as_usize() as u64;
        let len = h.rep_len as u32;
        let control = (TRB_NORMAL << 10) | TRB_IOC | TRB_ISP;
        ring_push(&mut h.dev.mem, INT_TR_OFF, &mut h.dev.int_enq, &mut h.dev.int_pcs, pa, len, control);
        fence(Ordering::SeqCst);
        self.bar.write32(db + 4 * h.dev.slot as usize, h.dci as u32);
    }

    /// Registers a configured HID pointer as an input device and arms its first report.
    fn attach(&mut self, d: Dev, vid: u32, pid: u32, h: HidInfo) {
        let mut abs: [Option<AbsInfo>; 2] = [None, None];
        let mut buttons = 0u32;
        for f in &h.fields[..h.nfields] {
            if !f.rel && (f.kind == K_X || f.kind == K_Y) {
                abs[(f.kind - K_X) as usize] = Some(AbsInfo { min: f.min, max: f.max, fuzz: 0, flat: 0, res: 0 });
            }
            if f.kind >= K_BTN {
                buttons += 1;
            }
        }
        let kind = if h.kbd {
            DeviceKind::Keyboard
        } else if abs[0].is_some() {
            DeviceKind::Tablet
        } else {
            DeviceKind::Mouse
        };
        let reused = hid_id_take(kind); // A20-2
        let id = if let Some(id) = reused { id } else { input::register_device(InputDeviceInfo {
            id: 0,
            kind,
            name: alloc::format!("USB HID {:04x}:{:04x}", vid, pid),
            abs,
            keys: if h.kbd { 104 } else { buttons },
            ids: (3, vid as u16, pid as u16, 0x0100),
        }) };
        info!("xhci: input{} {:?} (USB {:04x}:{:04x}), {} buttons, report {} bytes", id, kind, vid, pid, if h.kbd { 0 } else { buttons }, (h.bits + 7) / 8);
        self.hid.push(Hid {
            dev: d,
            dci: h.dci,
            rep_len: ((h.bits + 7) / 8).min(h.mps) as usize,
            id,
            kind,
            abs,
            fields: h.fields,
            nfields: h.nfields,
            x: i32::MIN,
            y: i32::MIN,
            btn: 0,
            kbd: h.kbd,
            prev: [0; 8],
        });
        let idx = self.hid.len() - 1;
        self.queue_report(idx);
    }

    /// Reads the whole configuration descriptor (up to 512 bytes).
    fn read_config(&mut self, d: &mut Dev) -> Result<([u8; 0x200], usize), &'static str> {
        let code = self.control(d, 0x0009_0000_0200_0680, 9)?;
        if code != 1 && code != 13 {
            return Err("GET_DESCRIPTOR(config) failed");
        }
        let w0: u32 = d.mem.read(DATA_OFF);
        let total = ((w0 >> 16) & 0xffff).min(0x200) as usize;
        let code = self.control(d, 0x0000_0000_0200_0680 | ((total as u64) << 48), total as u32)?;
        if code != 1 && code != 13 {
            return Err("GET_DESCRIPTOR(config, full) failed");
        }
        let mut raw = [0u8; 0x200];
        for i in 0..total {
            raw[i] = rd8(&d.mem, DATA_OFF + i);
        }
        Ok((raw, total))
    }

    fn read_storage_info(&mut self, d: &mut Dev) -> Result<Option<MsInfo>, &'static str> {
        let (raw, total) = self.read_config(d)?;
        Ok(parse_storage(&raw[..total]))
    }

    /// Takes over a mass-storage device: configures it and runs the read-only probe.
    fn attach_storage(&mut self, d: Dev, speed: u32, vid: u32, pid: u32, ms: MsInfo) -> Result<(), &'static str> {
        let Some(mem) = DmaBuf::new(ST_MEM_SIZE) else {
            core::mem::forget(d);
            return Err("out of DMA memory");
        };
        let mut st = Storage {
            dev: d,
            mem,
            dci_in: (ms.ep_in & 0xf) as usize * 2 + 1,
            dci_out: (ms.ep_out & 0xf) as usize * 2,
            out_enq: 0,
            out_pcs: 1,
            in_enq: 0,
            in_pcs: 1,
            tag: 1,
            block_size: 0,
            blocks: 0,
            log: None,
        };
        let mut r = self.storage_setup(&mut st, speed, vid, pid, &ms);
        if r.is_ok() {
            r = self.storage_probe(&mut st);
        }
        // Keep the DMA memory alive in any case: the controller still knows this slot.
        self.storage.push(st);
        r
    }

    /// SET_CONFIGURATION and Configure Endpoint for the two bulk endpoints.
    fn storage_setup(&mut self, st: &mut Storage, speed: u32, vid: u32, pid: u32, ms: &MsInfo) -> Result<(), &'static str> {
        let slot = st.dev.slot;
        let code = self.control(&mut st.dev, 0x0900 | ((ms.conf_val as u64) << 16), 0)?;
        if code != 1 {
            warn!("usbms: SET_CONFIGURATION completion code {}", code);
            return Err("SET_CONFIGURATION failed");
        }
        let out_pa = st.mem.pa(ST_OUT_RING).as_usize() as u64;
        let in_pa = st.mem.pa(ST_IN_RING).as_usize() as u64;
        put(&mut st.mem, ST_OUT_RING + (RING_TRBS - 1) * 16, out_pa, 0, (TRB_LINK << 10) | LINK_TC);
        put(&mut st.mem, ST_IN_RING + (RING_TRBS - 1) * 16, in_pa, 0, (TRB_LINK << 10) | LINK_TC);
        let cs = self.ctx;
        let maxdci = st.dci_in.max(st.dci_out);
        st.dev.mem.write(IN_OFF + 4, 1u32 | (1u32 << st.dci_in) | (1u32 << st.dci_out));
        st.dev.mem.write(IN_OFF + cs, (speed << 20) | ((maxdci as u32) << 27));
        set_bulk_ctx(&mut st.dev.mem, IN_OFF + (1 + st.dci_out) * cs, 2, ms.mps_out, ms.burst_out, out_pa);
        set_bulk_ctx(&mut st.dev.mem, IN_OFF + (1 + st.dci_in) * cs, 6, ms.mps_in, ms.burst_in, in_pa);
        let ctx_pa = st.dev.mem.pa(IN_OFF).as_usize() as u64;
        let (code, _) = self.command(ctx_pa, 0, (TRB_CONFIGURE_ENDPOINT << 10) | (slot << 24))?;
        if code != 1 {
            warn!("usbms: Configure Endpoint completion code {}", code);
            return Err("Configure Endpoint failed");
        }
        info!(
            "usbms: slot {} USB {:04x}:{:04x} iface {}: bulk IN {:#04x} (dci {}, mps {}, burst {}), OUT {:#04x} (dci {}, mps {}, burst {})",
            slot, vid, pid, ms.iface, ms.ep_in, st.dci_in, ms.mps_in, ms.burst_in, ms.ep_out, st.dci_out, ms.mps_out, ms.burst_out
        );
        Ok(())
    }

    /// One bulk transfer of `len` bytes at `off` in the storage buffer; polls for its event
    /// (events of other endpoints are dispatched). Returns the completion code.
    fn bulk(&mut self, st: &mut Storage, inbound: bool, off: usize, len: u32) -> Result<u32, &'static str> {
        let pa = st.mem.pa(off).as_usize() as u64;
        let control = (TRB_NORMAL << 10) | TRB_IOC | TRB_ISP;
        let dci;
        if inbound {
            ring_push(&mut st.mem, ST_IN_RING, &mut st.in_enq, &mut st.in_pcs, pa, len, control);
            dci = st.dci_in;
        } else {
            ring_push(&mut st.mem, ST_OUT_RING, &mut st.out_enq, &mut st.out_pcs, pa, len, control);
            dci = st.dci_out;
        }
        let slot = st.dev.slot;
        fence(Ordering::SeqCst);
        self.bar.write32(self.db + 4 * slot as usize, dci as u32);
        for _ in 0..2000 {
            while let Some(ev) = self.next_event() {
                if (ev.2 >> 10) & 0x3f == EV_TRANSFER && ev.2 >> 24 == slot && ((ev.2 >> 16) & 0x1f) as usize == dci {
                    return Ok(ev.1 >> 24);
                }
                self.dispatch(ev);
            }
            if USB_PANIC.load(Ordering::Acquire) {
                for _ in 0..200_000 {
                    core::hint::spin_loop();
                }
            } else {
                crate::sched::sleep(Duration::from_millis(1));
            }
        }
        Err("bulk transfer timed out")
    }

    /// One Bulk-Only command: CBW, optional data stage (`len` bytes), CSW.
    fn bot(&mut self, st: &mut Storage, cb: &[u8], len: u32, inbound: bool) -> Result<(), &'static str> {
        if len as usize > ST_DATA_MAX || cb.is_empty() || cb.len() > 16 {
            return Err("bad command size");
        }
        let tag = st.tag;
        st.tag = st.tag.wrapping_add(1);
        let mut cbw = [0u8; 32];
        cbw[0..4].copy_from_slice(&0x4342_5355u32.to_le_bytes()); // "USBC"
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&len.to_le_bytes());
        cbw[12] = if inbound && len > 0 { 0x80 } else { 0 };
        cbw[13] = 0; // LUN 0
        cbw[14] = cb.len() as u8;
        cbw[15..15 + cb.len()].copy_from_slice(cb);
        for w in 0..8 {
            let v = u32::from_le_bytes([cbw[w * 4], cbw[w * 4 + 1], cbw[w * 4 + 2], cbw[w * 4 + 3]]);
            st.mem.write(ST_CBW + w * 4, v);
        }
        let code = self.bulk(st, false, ST_CBW, 31)?;
        if code != 1 {
            warn!("usbms: CBW completion code {}", code);
            return Err("CBW failed");
        }
        if len > 0 {
            let code = self.bulk(st, inbound, ST_DATA, len)?;
            if code != 1 && code != 13 {
                warn!("usbms: data stage completion code {}", code);
                return Err("data stage failed");
            }
        }
        for w in 0..4 {
            st.mem.write(ST_CSW + w * 4, 0u32);
        }
        let code = self.bulk(st, true, ST_CSW, 13)?;
        if code != 1 && code != 13 {
            warn!("usbms: CSW completion code {}", code);
            return Err("CSW failed");
        }
        let sig: u32 = st.mem.read(ST_CSW);
        let ctag: u32 = st.mem.read(ST_CSW + 4);
        let w3: u32 = st.mem.read(ST_CSW + 12);
        if sig != 0x5342_5355 || ctag != tag {
            return Err("bad CSW");
        }
        if w3 & 0xff != 0 {
            return Err("SCSI command failed");
        }
        Ok(())
    }

    /// READ(10) of `count` blocks at `lba` into `out` (at most ST_DATA_MAX bytes).
    fn read_sectors(&mut self, st: &mut Storage, lba: u32, count: u32, out: &mut [u8]) -> Result<(), &'static str> {
        let bytes = count as usize * st.block_size as usize;
        if bytes == 0 || bytes > ST_DATA_MAX || out.len() < bytes {
            return Err("bad read size");
        }
        let mut cb = [0u8; 10];
        cb[0] = 0x28;
        cb[2..6].copy_from_slice(&lba.to_be_bytes());
        cb[7..9].copy_from_slice(&(count as u16).to_be_bytes());
        self.bot(st, &cb, bytes as u32, true)?;
        read_dma(&st.mem, ST_DATA, &mut out[..bytes]);
        Ok(())
    }

    /// Read-only probe: INQUIRY, READ CAPACITY(10), then LBA 0..2 (MBR signature, GPT header,
    /// first partition entry). Nothing is written.
    fn storage_probe(&mut self, st: &mut Storage) -> Result<(), &'static str> {
        self.bot(st, &[0x12, 0, 0, 0, 36, 0], 36, true)?;
        let mut inq = [0u8; 36];
        read_dma(&st.mem, ST_DATA, &mut inq);
        let vendor = core::str::from_utf8(&inq[8..16]).unwrap_or("?").trim();
        let product = core::str::from_utf8(&inq[16..32]).unwrap_or("?").trim();
        info!("usbms: INQUIRY type {:#x}, vendor '{}', product '{}'", inq[0] & 0x1f, vendor, product);
        let mut cap: Option<[u8; 8]> = None;
        for _ in 0..3 {
            match self.bot(st, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8, true) {
                Ok(()) => {
                    let mut c = [0u8; 8];
                    read_dma(&st.mem, ST_DATA, &mut c);
                    cap = Some(c);
                    break;
                }
                Err(e) => {
                    warn!("usbms: READ CAPACITY: {}, retrying after REQUEST SENSE", e);
                    let _ = self.bot(st, &[0x03, 0, 0, 0, 18, 0], 18, true);
                }
            }
        }
        let Some(c) = cap else {
            return Err("READ CAPACITY failed");
        };
        let last = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        let bs = u32::from_be_bytes([c[4], c[5], c[6], c[7]]);
        st.blocks = last as u64 + 1;
        st.block_size = bs;
        info!("usbms: {} blocks of {} bytes ({} MiB)", st.blocks, bs, st.blocks * bs as u64 / (1024 * 1024));
        if bs != 512 || last == 0xffff_ffff {
            return Err("unsupported block size or capacity");
        }
        let mut buf = [0u8; 1536];
        self.read_sectors(st, 0, 3, &mut buf)?;
        let mbr = buf[510] == 0x55 && buf[511] == 0xaa;
        let gpt = &buf[512..520] == b"EFI PART";
        let mut guid = alloc::string::String::new();
        for b in &buf[512 + 56..512 + 72] {
            let _ = write!(guid, "{:02x}", b);
        }
        info!(
            "usbms: LBA0 55AA {}, GPT header {}, disk GUID {}, partition 1: LBA {}..{}",
            mbr,
            gpt,
            guid,
            le64(&buf[1056..1064]),
            le64(&buf[1064..1072])
        );
        if let Err(e) = self.usblog_test(st) {
            warn!("usbms: usblog: {}", e);
        }
        Ok(())
    }

    /// WRITE(10), allowed only inside the verified log area and never on its first sector
    /// (A19 paso 2c-A).
    fn write_sectors(&mut self, st: &mut Storage, lba: u32, count: u32, data: &[u8]) -> Result<(), &'static str> {
        let Some((l0, n)) = st.log else {
            return Err("write refused: no verified log area");
        };
        let bytes = count as usize * 512;
        if st.block_size != 512
            || count == 0
            || bytes > ST_DATA_MAX
            || data.len() != bytes
            || lba <= l0
            || lba as u64 + count as u64 > l0 as u64 + n as u64
        {
            return Err("write refused: outside the log area");
        }
        for (w, ch) in data.chunks(4).enumerate() {
            let mut b = [0u8; 4];
            b[..ch.len()].copy_from_slice(ch);
            st.mem.write(ST_DATA + w * 4, u32::from_le_bytes(b));
        }
        let mut cb = [0u8; 10];
        cb[0] = 0x2a;
        cb[2..6].copy_from_slice(&lba.to_be_bytes());
        cb[7..9].copy_from_slice(&(count as u16).to_be_bytes());
        self.bot(st, &cb, bytes as u32, false)
    }

    /// A19 paso 2c-A: `usblog=LBA,SECTORS,ID` names the preallocated log area. Its first and
    /// last sectors must carry the marker `MAXOSLOG-v1 id=<ID> s=<n>`; then one test sector
    /// (sector 1 of the area) is written, read back and compared.
    fn usblog_test(&mut self, st: &mut Storage) -> Result<(), &'static str> {
        let Some(arg) = crate::bootargs::value("usblog") else {
            return Ok(());
        };
        let mut it = arg.split(',');
        let lba: u32 = it.next().and_then(|v| v.parse().ok()).ok_or("usblog: bad LBA")?;
        let n: u32 = it.next().and_then(|v| v.parse().ok()).ok_or("usblog: bad sector count")?;
        let id = it.next().ok_or("usblog: no id")?;
        if n < 4 || st.block_size != 512 || lba as u64 + n as u64 > st.blocks {
            return Err("usblog: area outside the device");
        }
        let mut sec = [0u8; 512];
        for k in [0, n - 1] {
            self.read_sectors(st, lba + k, 1, &mut sec)?;
            let want = alloc::format!("MAXOSLOG-v1 id={} s={:06}", id, k);
            if &sec[..want.len()] != want.as_bytes() {
                warn!("usbms: usblog: marker for sector {} not found at LBA {}", k, lba + k);
                return Err("usblog: marker not found (not the MaxOS log area)");
            }
        }
        st.log = Some((lba, n));
        info!("usbms: usblog area verified: LBA {}..{} id {}", lba, lba + n - 1, id);
        let msg = alloc::format!("MAXOS usblog test: sector written by the kernel over xHCI Bulk-Only (LBA {})", lba + 1);
        let mut out = [b' '; 512];
        out[..msg.len()].copy_from_slice(msg.as_bytes());
        out[510] = b'\r';
        out[511] = b'\n';
        self.write_sectors(st, lba + 1, 1, &out)?;
        // Optional: not every stick implements SYNCHRONIZE CACHE; the result is ignored.
        let _ = self.bot(st, &[0x35, 0, 0, 0, 0, 0, 0, 0, 0, 0], 0, false);
        let mut back = [0u8; 512];
        self.read_sectors(st, lba + 1, 1, &mut back)?;
        if back != out {
            return Err("usblog: read-back differs");
        }
        info!("usbms: usblog write test OK at LBA {} (read back identical)", lba + 1);
        Ok(())
    }

    /// A19 paso 2c-B: writes the buffered log, sector by sector, into the verified log area
    /// (never sector 0, 1 or the last one); the partial sector is rewritten on the next flush.
    fn usblog_drain(&mut self, st: &mut Storage) -> Result<(), &'static str> {
        let Some((l0, n)) = st.log else {
            return Ok(());
        };
        for _ in 0..4096 {
            let mut out = [b' '; 512];
            let sector: u32;
            let full: bool;
            let len: usize;
            {
                let g = USBLOG.lock();
                if g.failed || g.full {
                    return Ok(());
                }
                len = g.len;
                if len == 0 || (len < 512 && len == g.written) {
                    return Ok(());
                }
                sector = UL_FIRST + g.base;
                full = len >= 512;
                let k = len.min(512);
                out[..k].copy_from_slice(&g.buf[..k]);
            }
            if sector + 1 >= n {
                USBLOG.lock().full = true;
                return Ok(());
            }
            self.write_sectors(st, l0 + sector, 1, &out)?;
            let mut g = USBLOG.lock();
            if full {
                let end = g.len;
                g.buf.copy_within(512..end, 0);
                g.len = end - 512;
                g.base += 1;
                g.written = 0;
            } else {
                g.written = len;
            }
        }
        Ok(())
    }

    /// Runs one flush (USB_BUSY already taken), then hands the event ring back to the IRQ.
    fn usblog_flush_all(&mut self) {
        if let Some(i) = self.storage.iter().position(|s| s.log.is_some()) {
            let mut st = self.storage.swap_remove(i);
            let r = self.usblog_drain(&mut st);
            self.storage.push(st);
            if let Err(e) = r {
                USBLOG.lock().failed = true;
                if !USB_PANIC.load(Ordering::Acquire) {
                    warn!("usbms: usblog flush failed: {}", e);
                }
            }
        }
        // Events that came in while the handler stood aside (HID reports must be re-armed).
        let g = USB_IRQ_GUARD.lock();
        while let Some(ev) = self.next_event() {
            self.dispatch(ev);
        }
        USB_BUSY.store(false, Ordering::Release);
        drop(g);
    }

    // ---- A20-3b ----

    /// Disable Slot (the controller forgets the device); the caller frees its memory afterwards.
    fn disable_slot(&mut self, slot: u32) {
        const TRB_DISABLE_SLOT: u32 = 10;
        match self.command(0, 0, (TRB_DISABLE_SLOT << 10) | (slot << 24)) {
            Ok((1, _)) => {}
            Ok((code, _)) => warn!("xhci: slot {}: Disable Slot completion code {}", slot, code),
            Err(e) => warn!("xhci: slot {}: Disable Slot: {}", slot, e),
        }
        self.mem.write(DCBAA_OFF + slot as usize * 8, 0u64);
    }

    /// Removes the device in `slot` (a HID is freed and its input id kept for reuse).
    fn remove_slot(&mut self, slot: u32) {
        self.disable_slot(slot);
        if let Some(k) = self.hid.iter().position(|h| h.dev.slot == slot) {
            let h = self.hid.swap_remove(k);
            hid_id_put(h.kind, h.id);
            info!("xhci: slot {} removed: input{}", slot, h.id);
        } else {
            info!("xhci: slot {} disabled", slot);
        }
    }

    /// The hub on root port `port` was unplugged: its devices and the hub itself go.
    fn hub_gone(&mut self, i: usize, port: usize) {
        while let Some(k) = self.hubs.iter().position(|h| h.root_port == port) {
            let h = self.hubs.remove(k);
            for p in 1..16 {
                if h.children[p] != 0 {
                    self.remove_slot(h.children[p]);
                }
            }
            self.disable_slot(h.slot);
            XH_KNOWN[i].fetch_and(!(1u64 << port), Ordering::AcqRel);
            info!("xhci: port {} disconnected: hub slot {} removed", port, h.slot);
            drop(h);
        }
    }

    /// Keeps a configured hub, scans its ports now and starts the watcher thread later.
    fn hub_add(&mut self, d: Dev, speed: u32, port: usize, nports: u32, dci: usize, mps: u32) {
        let slot = d.slot;
        if dci != 0 {
            info!("xhci: hub slot {}: status-change endpoint dci {} (max packet {}), no polling", slot, dci, mps);
        } else {
            warn!("xhci: hub slot {}: no interrupt endpoint, polling every 500 ms", slot);
            HUBS_POLL.store(true, Ordering::Release);
        }
        self.hubs.push(Hub { dev: d, slot, root_port: port, speed, nports, children: [0; 16], failed: 0, dci, mps, armed: false, mask: 0 });
        HUBS_PRESENT.store(true, Ordering::Release);
        let hi = self.hubs.len() - 1;
        self.hub_scan(hi, true);
    }

    /// GET_STATUS(port) of a hub: (wPortStatus, wPortChange).
    fn hub_status(&mut self, h: &mut Hub, p: u64) -> Result<(u32, u32), &'static str> {
        let code = self.control(&mut h.dev, 0x0004_0000_0000_00a3u64 | (p << 32), 4)?;
        if code != 1 && code != 13 {
            return Err("hub GET_STATUS failed");
        }
        let v: u32 = h.dev.mem.read(DATA_OFF);
        Ok((v & 0xffff, v >> 16))
    }

    /// A hub class request without a data stage (SET/CLEAR_FEATURE).
    fn hub_req(&mut self, h: &mut Hub, setup: u64) -> Result<(), &'static str> {
        let code = self.control(&mut h.dev, setup, 0)?;
        if code != 1 {
            return Err("hub request failed");
        }
        Ok(())
    }

    /// Resets hub port `p`, reads the device speed and enumerates it. Returns its slot.
    fn hub_enum_port(&mut self, h: &mut Hub, p: usize) -> Result<u32, &'static str> {
        if h.speed >= 4 {
            return Err("ports of SuperSpeed hubs not supported yet");
        }
        let pp = p as u64;
        self.hub_req(h, 0x0004_0323u64 | (pp << 32))?; // SET_FEATURE PORT_RESET
        let mut done = false;
        for _ in 0..50 {
            crate::sched::sleep(Duration::from_millis(10));
            let (_, ch) = self.hub_status(h, pp)?;
            if ch & 0x10 != 0 {
                done = true;
                break;
            }
        }
        if !done {
            return Err("hub port reset timed out");
        }
        self.hub_req(h, 0x0014_0123u64 | (pp << 32))?; // CLEAR_FEATURE C_PORT_RESET
        let (st, _) = self.hub_status(h, pp)?;
        if st & 2 == 0 {
            return Err("hub port not enabled after reset");
        }
        let speed = if st & 0x200 != 0 {
            2
        } else if st & 0x400 != 0 {
            3
        } else {
            1
        };
        crate::sched::sleep(Duration::from_millis(30)); // reset recovery
        info!("xhci: hub slot {} port {}: device status {:#06x}, speed id {}", h.slot, p, st, speed);
        let via = HubVia {
            speed,
            route: (p as u32) & 0xf,
            hub_slot: h.slot,
            hub_port: p as u32,
            tt: h.speed == 3 && speed < 3,
        };
        LAST_ENUM_SLOT.store(0, Ordering::Release);
        self.enumerate_at(h.root_port, Some(via))?;
        match LAST_ENUM_SLOT.load(Ordering::Acquire) {
            0 => Err("no slot after enumeration"),
            s => Ok(s),
        }
    }

    /// Queues one Normal TRB on the hub's status-change endpoint and rings its doorbell.
    fn hub_arm(&mut self, h: &mut Hub) {
        let pa = h.dev.mem.pa(INT_BUF_OFF).as_usize() as u64;
        h.dev.mem.write(INT_BUF_OFF, 0u32);
        let control = (TRB_NORMAL << 10) | TRB_IOC | TRB_ISP;
        ring_push(&mut h.dev.mem, INT_TR_OFF, &mut h.dev.int_enq, &mut h.dev.int_pcs, pa, h.mps, control);
        fence(Ordering::SeqCst);
        self.bar.write32(self.db + 4 * h.slot as usize, h.dci as u32);
        h.armed = true;
    }

    /// Looks at every port of hub number `hi`: new devices are enumerated, gone ones removed.
    /// USB_BUSY must be held (or the controller not yet running on interrupts).
    fn hub_scan(&mut self, hi: usize, full: bool) {
        if hi >= self.hubs.len() {
            return;
        }
        let mut h = self.hubs.remove(hi);
        let full = full || h.dci == 0; // without an endpoint every pass looks at everything
        let mask = core::mem::take(&mut h.mask);
        SCAN_SLOT.store(h.slot, Ordering::Release);
        SCAN_GOT.store(false, Ordering::Release);
        for p in 1..=(h.nports.min(15) as usize) {
            let bit = 1u32 << p;
            if !full && mask & bit == 0 {
                continue;
            }
            let (st, ch) = match self.hub_status(&mut h, p as u64) {
                Ok(v) => v,
                Err(e) => {
                    warn!("xhci: hub slot {} port {}: {}", h.slot, p, e);
                    continue;
                }
            };
            if ch & 1 != 0 {
                // CLEAR_FEATURE C_PORT_CONNECTION (16)
                let _ = self.hub_req(&mut h, 0x0010_0123u64 | ((p as u64) << 32));
            }
            if st & 1 == 0 {
                h.failed &= !bit;
                let s = h.children[p];
                if s != 0 {
                    h.children[p] = 0;
                    info!("xhci: hub slot {} port {}: device removed", h.slot, p);
                    self.remove_slot(s);
                }
                continue;
            }
            if h.children[p] != 0 || h.failed & bit != 0 {
                continue;
            }
            match self.hub_enum_port(&mut h, p) {
                Ok(s) => h.children[p] = s,
                Err(e) => {
                    warn!("xhci: hub slot {} port {}: {}", h.slot, p, e);
                    h.failed |= bit;
                }
            }
        }
        SCAN_SLOT.store(0, Ordering::Release);
        if SCAN_GOT.swap(false, Ordering::AcqRel) {
            // The hub reported while it was out of the list: look at every port again.
            h.armed = false;
            h.mask |= 0xffff_fffe;
            HUBWATCH_EV.set();
        }
        if h.dci != 0 && !h.armed {
            self.hub_arm(&mut h);
        }
        let at = hi.min(self.hubs.len());
        self.hubs.insert(at, h);
    }

    /// A20-2: a port flagged by a Port Status Change event (USB_BUSY held by the caller).
    fn hotplug_port(&mut self, i: usize, port: usize) {
        let reg = self.op + OP_PORTS + (port - 1) * 0x10;
        let v = self.bar.read32(reg);
        self.bar.write32(reg, (v & !PORTSC_RW1C) | (v & 0x00fe_0000)); // acknowledge changes
        let bit = 1u64 << port;
        if v & PORTSC_CCS == 0 {
            self.hub_gone(i, port); // A20-3b
        }
        let hid_idx = self.hid.iter().position(|h| hid_port(h) == port);
        if v & PORTSC_CCS == 0 {
            if let Some(k) = hid_idx {
                let h = self.hid.swap_remove(k);
                let slot = h.dev.slot;
                const TRB_DISABLE_SLOT: u32 = 10;
                match self.command(0, 0, (TRB_DISABLE_SLOT << 10) | (slot << 24)) {
                    Ok((1, _)) => {}
                    Ok((code, _)) => warn!("xhci: slot {}: Disable Slot completion code {}", slot, code),
                    Err(e) => warn!("xhci: slot {}: Disable Slot: {}", slot, e),
                }
                self.mem.write(DCBAA_OFF + slot as usize * 8, 0u64);
                hid_id_put(h.kind, h.id);
                XH_KNOWN[i].fetch_and(!bit, Ordering::AcqRel);
                info!("xhci: port {} disconnected: input{} removed (slot {})", port, h.id, slot);
                drop(h); // the device's DMA memory, now that the slot is disabled
            }
            return;
        }
        if hid_idx.is_some() || XH_KNOWN[i].load(Ordering::Acquire) & bit != 0 {
            return;
        }
        info!("xhci: port {} connected (hot-plug), portsc {:#010x}, speed id {}", port, v, (v >> 10) & 0xf);
        match self.enumerate(port) {
            Ok(()) => {
                XH_KNOWN[i].fetch_or(bit, Ordering::AcqRel);
                usb_hubwatch_start(); // A20-3b
            }
            Err(e) => warn!("xhci: port {}: {}", port, e),
        }
    }

    /// Port reset, Enable Slot, Address Device and GET_DESCRIPTOR(device).
    fn enumerate(&mut self, port: usize) -> Result<(), &'static str> {
        self.enumerate_at(port, None)
    }

    /// `port` is the root-hub port; `via` is set for a device behind a hub (already reset).
    fn enumerate_at(&mut self, port: usize, via: Option<HubVia>) -> Result<(), &'static str> {
        let speed = match via {
            Some(v) => v.speed,
            None => self.reset_port(port)?,
        };
        // USB reset recovery: let the device settle before addressing it.
        crate::sched::sleep(Duration::from_millis(30));
        let (code, slot) = self.command(0, 0, TRB_ENABLE_SLOT << 10)?;
        if code != 1 || slot == 0 {
            return Err("Enable Slot failed");
        }
        LAST_ENUM_SLOT.store(slot, Ordering::Release); // A20-3b
        let mut d = Dev {
            slot,
            mem: DmaBuf::new(DEV_MEM_SIZE).ok_or("out of DMA memory")?,
            enq: 0,
            pcs: 1,
            int_enq: 0,
            int_pcs: 1,
        };
        let cs = self.ctx;
        let mps: u32 = match speed {
            4 | 5 => 512,
            3 => 64,
            _ => 8,
        };
        let out_pa = d.mem.pa(OUT_OFF).as_usize() as u64;
        self.mem.write(DCBAA_OFF + slot as usize * 8, out_pa);
        let tr_pa = d.mem.pa(TR_OFF).as_usize() as u64;
        put(&mut d.mem, TR_OFF + (RING_TRBS - 1) * 16, tr_pa, 0, (TRB_LINK << 10) | LINK_TC);
        // Input control context: add the slot (A0) and EP0 (A1) contexts.
        d.mem.write(IN_OFF + 4, 3u32);
        // Slot context: route string, speed, one context entry, root hub port.
        let route = via.map_or(0, |v| v.route);
        d.mem.write(IN_OFF + cs, (speed << 20) | (1 << 27) | route);
        d.mem.write(IN_OFF + cs + 4, (port as u32) << 16);
        if let Some(v) = via {
            if v.tt {
                // A20-3b: TT hub slot id and TT port of the high-speed hub.
                d.mem.write(IN_OFF + cs + 8, v.hub_slot | (v.hub_port << 8));
            }
        }
        // EP0 context: control endpoint, CErr 3, max packet size, dequeue pointer with DCS.
        let ep = IN_OFF + 2 * cs;
        d.mem.write(ep + 4, (3u32 << 1) | (4 << 3) | (mps << 16));
        d.mem.write(ep + 8, (tr_pa as u32) | 1);
        d.mem.write(ep + 12, (tr_pa >> 32) as u32);
        d.mem.write(ep + 16, 8u32);
        let in_pa = d.mem.pa(IN_OFF).as_usize() as u64;
        let (code, _) = self
            .command(in_pa, 0, (TRB_ADDRESS_DEVICE << 10) | (slot << 24))
            .map_err(|e| {
                warn!("xhci: port {} slot {}: address device: {}", port, slot, e);
                e
            })?;
        if code != 1 {
            warn!("xhci: Address Device completion code {}", code);
            return Err("Address Device failed");
        }
        // A20-1: a Full Speed ep0 is 8, 16, 32 or 64 bytes and was addressed as 8. Read the
        // first 8 bytes (one packet whatever the size), then fix ep0 with Evaluate Context;
        // otherwise a longer reply babbles (completion code 3).
        if speed == 1 {
            let code = self.control(&mut d, 0x0008_0000_0100_0680, 8).map_err(|e| {
                warn!("xhci: port {} slot {}: get descriptor (8): {}", port, slot, e);
                e
            })?;
            if code != 1 && code != 13 {
                warn!("xhci: GET_DESCRIPTOR(8) completion code {}", code);
                return Err("GET_DESCRIPTOR(8) failed");
            }
            let w1: u32 = d.mem.read(DATA_OFF + 4);
            let real = (w1 >> 24) & 0xff;
            if real != mps && matches!(real, 16 | 32 | 64) {
                const TRB_EVALUATE_CONTEXT: u32 = 13;
                d.mem.write(IN_OFF, 0u32); // drop flags
                d.mem.write(IN_OFF + 4, 2u32); // add flags: EP0 only
                d.mem.write(ep + 4, (3u32 << 1) | (4 << 3) | (real << 16));
                let (code, _) = self.command(in_pa, 0, (TRB_EVALUATE_CONTEXT << 10) | (slot << 24))?;
                if code != 1 {
                    warn!("xhci: slot {}: Evaluate Context completion code {}", slot, code);
                    return Err("Evaluate Context failed");
                }
                info!("xhci: slot {}: ep0 max packet {} -> {}", slot, mps, real);
            }
        }
        // GET_DESCRIPTOR(device, 18 bytes): bmRequestType 0x80, bRequest 6, wValue 0x0100.
        let code = self
            .control(&mut d, 0x0012_0000_0100_0680, 18)
            .map_err(|e| {
                warn!("xhci: port {} slot {}: get descriptor: {}", port, slot, e);
                e
            })?;
        if code != 1 && code != 13 {
            warn!("xhci: GET_DESCRIPTOR completion code {}", code);
            return Err("GET_DESCRIPTOR failed");
        }
        let w0: u32 = d.mem.read(DATA_OFF);
        let w1: u32 = d.mem.read(DATA_OFF + 4);
        let w2: u32 = d.mem.read(DATA_OFF + 8);
        info!(
            "xhci: slot {} port {} speed {}: usb {:x}.{:02x}, class {:#x}/{:#x}/{:#x}, ep0 max packet {}, id {:04x}:{:04x}",
            slot,
            port,
            speed,
            (w0 >> 24) & 0xff,
            (w0 >> 16) & 0xff,
            w1 & 0xff,
            (w1 >> 8) & 0xff,
            (w1 >> 16) & 0xff,
            w1 >> 24,
            w2 & 0xffff,
            w2 >> 16
        );
        let (vid, pid) = (w2 & 0xffff, w2 >> 16);
        // A20-3a: a hub (class 9) is configured and probed; its downstream ports are only logged.
        if w1 & 0xff == 9 {
            if via.is_some() {
                warn!("xhci: slot {}: hubs behind hubs are not supported yet", slot);
                core::mem::forget(d);
                return Ok(());
            }
            match self.hub_probe(&mut d, speed, port) {
                Ok((n, dci, mps)) => self.hub_add(d, speed, port, n, dci, mps),
                Err(e) => {
                    warn!("xhci: slot {} port {}: hub: {}", slot, port, e);
                    // Keep the slot's memory alive: the controller still knows it.
                    core::mem::forget(d);
                }
            }
            return Ok(());
        }
        // A19 paso 2b: Bulk-Only mass storage (read-only probe); other devices go on to HID.
        if let Ok(Some(ms)) = self.read_storage_info(&mut d) {
            return self.attach_storage(d, speed, vid, pid, ms);
        }
        match self.configure(&mut d, speed)? {
            Some(h) => self.attach(d, vid, pid, h),
            // Keep the slot's memory alive: the controller still knows it.
            None => core::mem::forget(d),
        }
        Ok(())
    }

    /// A20-3a: configures a hub attached to root-hub port `port`, logs its descriptor and the
    /// status of each downstream port. Does not enumerate the devices behind it yet.
    fn hub_probe(&mut self, d: &mut Dev, speed: u32, port: usize) -> Result<(u32, usize, u32), &'static str> {
        const TRB_CFG_EP: u32 = 12; // Configure Endpoint command
        let slot = d.slot;
        let ss = speed >= 4;
        // Whole configuration: its value and the hub's interrupt IN endpoint (A20-3c).
        let (raw, total) = self.read_config(d)?;
        let conf = raw[5];
        let mut hub_ep: Option<(u8, u32, u8)> = None; // address, max packet, bInterval
        let mut i = 0;
        while i + 2 <= total {
            let len = raw[i] as usize;
            if len < 2 || i + len > total {
                break;
            }
            if raw[i + 1] == 5 && len >= 7 && hub_ep.is_none() {
                let (addr, attr) = (raw[i + 2], raw[i + 3]);
                if addr & 0x80 != 0 && attr & 3 == 3 {
                    let mps = (raw[i + 4] as u32 | ((raw[i + 5] as u32) << 8)) & 0x7ff;
                    hub_ep = Some((addr, mps.max(1), raw[i + 6]));
                }
            }
            i += len;
        }
        let (hub_dci, hub_mps, hub_int) = match hub_ep {
            Some((a, m, b)) => ((((a & 0xf) as usize) * 2 + 1), m, b),
            None => (0usize, 0u32, 0u8),
        };
        // SET_CONFIGURATION: bmRequestType 0, bRequest 9, wValue = configuration.
        let code = self.control(d, 0x0900u64 | ((conf as u64) << 16), 0)?;
        if code != 1 {
            warn!("xhci: slot {}: SET_CONFIGURATION completion code {}", slot, code);
            return Err("SET_CONFIGURATION failed");
        }
        // Hub descriptor: class request, bmRequestType 0xA0, bRequest 6, wValue type<<8
        // (0x29 hub, 0x2A SuperSpeed hub). The fields used sit at the same offsets in both.
        let (setup, len) = if ss {
            (0x000c_0000_2a00_06a0u64, 12u32)
        } else {
            (0x0009_0000_2900_06a0u64, 9u32)
        };
        let code = self.control(d, setup, len)?;
        if code != 1 && code != 13 {
            warn!("xhci: slot {}: hub descriptor completion code {}", slot, code);
            return Err("GET_DESCRIPTOR(hub) failed");
        }
        let nports = rd8(&d.mem, DATA_OFF + 2) as u32;
        let chars = rd8(&d.mem, DATA_OFF + 3) as u32 | ((rd8(&d.mem, DATA_OFF + 4) as u32) << 8);
        let pwr_good = rd8(&d.mem, DATA_OFF + 5) as u32; // units of 2 ms
        let cur = rd8(&d.mem, DATA_OFF + 6);
        info!(
            "xhci: slot {} port {}: hub ({}), {} ports, characteristics {:#06x}, power-on-to-good {} ms, controller current {} mA",
            slot,
            port,
            if ss { "SuperSpeed" } else { "USB 2" },
            nports,
            chars,
            pwr_good * 2,
            cur
        );
        if nports == 0 || nports > 15 {
            return Err("unsupported number of hub ports");
        }
        if ss {
            // SET_HUB_DEPTH: bmRequestType 0x20, bRequest 12, wValue = depth (0: on a root port).
            let code = self.control(d, 0x0c20u64, 0)?;
            if code != 1 {
                warn!("xhci: slot {}: SET_HUB_DEPTH completion code {}", slot, code);
            }
        }
        // Slot context with Hub = 1, number of ports and (high-speed hubs) TT think time;
        // add flags: A0 only. Context entries stay 1 (EP0): the hub interrupt endpoint is
        // not configured in this step.
        let cs = self.ctx;
        let ttt = if speed == 3 { (chars >> 5) & 3 } else { 0 };
        let entries: u32 = if hub_dci != 0 { hub_dci as u32 } else { 1 };
        d.mem.write(IN_OFF, 0u32);
        d.mem.write(IN_OFF + 4, 1u32 | if hub_dci != 0 { 1u32 << hub_dci } else { 0 });
        d.mem.write(IN_OFF + cs, (speed << 20) | (1 << 26) | (entries << 27));
        d.mem.write(IN_OFF + cs + 4, ((port as u32) << 16) | (nports << 24));
        d.mem.write(IN_OFF + cs + 8, ttt << 16);
        if hub_dci != 0 {
            // Endpoint interval field (xHCI 6.2.3.6), as for a HID.
            let interval: u32 = if speed >= 3 {
                (hub_int as u32).clamp(1, 16) - 1
            } else {
                let frames = (hub_int as u32).max(1) * 8;
                let mut e = 0;
                while (1u32 << (e + 1)) <= frames {
                    e += 1;
                }
                e.clamp(3, 10)
            };
            let tr_pa = d.mem.pa(INT_TR_OFF).as_usize() as u64;
            put(&mut d.mem, INT_TR_OFF + (RING_TRBS - 1) * 16, tr_pa, 0, (TRB_LINK << 10) | LINK_TC);
            let e = IN_OFF + (1 + hub_dci) * cs;
            d.mem.write(e, interval << 16);
            d.mem.write(e + 4, (3u32 << 1) | (7 << 3) | (hub_mps << 16)); // CErr 3, Interrupt IN
            d.mem.write(e + 8, (tr_pa as u32) | 1);
            d.mem.write(e + 12, (tr_pa >> 32) as u32);
            d.mem.write(e + 16, hub_mps | (hub_mps << 16)); // average TRB length, max ESIT payload
        }
        let in_pa = d.mem.pa(IN_OFF).as_usize() as u64;
        let (code, _) = self.command(in_pa, 0, (TRB_CFG_EP << 10) | (slot << 24))?;
        if code != 1 {
            warn!("xhci: slot {}: Configure Endpoint (hub) completion code {}", slot, code);
            return Err("Configure Endpoint (hub) failed");
        }
        // Power every downstream port (SET_FEATURE PORT_POWER: 0x23, 3, wValue 8, wIndex = port),
        // wait for power-on-to-good plus the 100 ms a device needs to signal presence.
        for p in 1..=nports as u64 {
            match self.control(d, 0x0008_0323u64 | (p << 32), 0) {
                Ok(1) => {}
                Ok(c) => warn!("xhci: slot {}: hub port {}: PORT_POWER completion code {}", slot, p, c),
                Err(e) => warn!("xhci: slot {}: hub port {}: PORT_POWER: {}", slot, p, e),
            }
        }
        crate::sched::sleep(Duration::from_millis(((pwr_good * 2).max(20) + 100) as u64));
        // GET_STATUS(port): 0xA3, 0, wValue 0, wIndex = port, 4 bytes (wPortStatus, wPortChange).
        for p in 1..=nports as u64 {
            match self.control(d, 0x0004_0000_0000_00a3u64 | (p << 32), 4) {
                Ok(1) | Ok(13) => {
                    let v: u32 = d.mem.read(DATA_OFF);
                    info!(
                        "xhci: slot {} hub port {}: status {:#06x} change {:#06x}{}",
                        slot,
                        p,
                        v & 0xffff,
                        v >> 16,
                        if v & 1 != 0 { " (device connected)" } else { "" }
                    );
                }
                Ok(c) => warn!("xhci: slot {}: hub port {}: GET_STATUS completion code {}", slot, p, c),
                Err(e) => warn!("xhci: slot {}: hub port {}: GET_STATUS: {}", slot, p, e),
            }
        }
        Ok((nports, hub_dci, hub_mps))
    }

    /// Reads the configuration descriptor, selects the configuration and configures the
    /// interrupt IN endpoint of the first HID interface; dumps its report descriptor.
    fn configure(&mut self, d: &mut Dev, speed: u32) -> Result<Option<HidInfo>, &'static str> {
        // Header first (wTotalLength), then the whole configuration.
        let code = self.control(d, 0x0009_0000_0200_0680, 9)?;
        if code != 1 && code != 13 {
            return Err("GET_DESCRIPTOR(config) failed");
        }
        let w0: u32 = d.mem.read(DATA_OFF);
        let total = ((w0 >> 16) & 0xffff).min(0x200);
        let code = self.control(d, 0x0000_0000_0200_0680 | ((total as u64) << 48), total)?;
        if code != 1 && code != 13 {
            return Err("GET_DESCRIPTOR(config, full) failed");
        }
        let mut raw = [0u8; 0x200];
        for i in 0..total as usize {
            raw[i] = rd8(&d.mem, DATA_OFF + i);
        }
        let cfg = &raw[..total as usize];
        let mut conf_val = 0u8;
        let mut iface: Option<(u8, u8, u8, u8)> = None; // number, class, subclass, protocol
        let mut hid_len = 0u32;
        let mut ep: Option<(u8, u32, u8)> = None; // address, max packet, interval
        let mut in_hid = false;
        let mut i = 0;
        while i + 2 <= cfg.len() {
            let len = cfg[i] as usize;
            if len < 2 || i + len > cfg.len() {
                break;
            }
            match cfg[i + 1] {
                2 if len >= 6 => conf_val = cfg[i + 5],
                4 if len >= 9 => {
                    in_hid = iface.is_none() && cfg[i + 5] == 3;
                    if in_hid {
                        iface = Some((cfg[i + 2], cfg[i + 5], cfg[i + 6], cfg[i + 7]));
                    }
                }
                0x21 if in_hid && len >= 9 => hid_len = cfg[i + 7] as u32 | ((cfg[i + 8] as u32) << 8),
                5 if in_hid && len >= 7 && ep.is_none() => {
                    let (addr, attr) = (cfg[i + 2], cfg[i + 3]);
                    if addr & 0x80 != 0 && attr & 3 == 3 {
                        let mps = (cfg[i + 4] as u32 | ((cfg[i + 5] as u32) << 8)) & 0x7ff;
                        ep = Some((addr, mps, cfg[i + 6]));
                    }
                }
                _ => {}
            }
            i += len;
        }
        let slot = d.slot;
        let (iface_num, class, sub, proto) = match iface {
            Some(v) => v,
            None => {
                info!("xhci: slot {}: no HID interface in configuration {}", slot, conf_val);
                return Ok(None);
            }
        };
        let (ep_addr, mps, binterval) = match ep {
            Some(v) => v,
            None => {
                info!("xhci: slot {}: HID interface {} has no interrupt IN endpoint", slot, iface_num);
                return Ok(None);
            }
        };
        let dci = ((ep_addr & 0xf) as usize) * 2 + 1;
        let kbd = sub == 1 && proto == 1;
        // SET_CONFIGURATION (no data stage).
        let code = self.control(d, 0x0900 | ((conf_val as u64) << 16), 0)?;
        if code != 1 {
            warn!("xhci: SET_CONFIGURATION completion code {}", code);
            return Err("SET_CONFIGURATION failed");
        }
        if kbd {
            // SET_PROTOCOL(boot): bmRequestType 0x21, bRequest 0x0B, wValue 0, wIndex = interface.
            let code = self.control(d, 0x0B21 | ((iface_num as u64) << 32), 0)?;
            if code != 1 {
                warn!("xhci: slot {}: SET_PROTOCOL(boot) completion code {}", slot, code);
            }
        }
        // Endpoint interval field (xHCI 6.2.3.6): exponent of 125 us units.
        let interval: u32 = if speed >= 3 {
            (binterval as u32).clamp(1, 16) - 1
        } else {
            let frames = (binterval as u32).max(1) * 8;
            let mut e = 0;
            while (1u32 << (e + 1)) <= frames {
                e += 1;
            }
            e.clamp(3, 10)
        };
        let cs = self.ctx;
        let tr_pa = d.mem.pa(INT_TR_OFF).as_usize() as u64;
        put(&mut d.mem, INT_TR_OFF + (RING_TRBS - 1) * 16, tr_pa, 0, (TRB_LINK << 10) | LINK_TC);
        d.mem.write(IN_OFF + 4, 1u32 | (1u32 << dci)); // add: slot context and this endpoint
        d.mem.write(IN_OFF + cs, (speed << 20) | ((dci as u32) << 27));
        let e = IN_OFF + (1 + dci) * cs;
        d.mem.write(e, interval << 16);
        d.mem.write(e + 4, (3u32 << 1) | (7 << 3) | (mps << 16)); // CErr 3, Interrupt IN
        d.mem.write(e + 8, (tr_pa as u32) | 1);
        d.mem.write(e + 12, (tr_pa >> 32) as u32);
        d.mem.write(e + 16, mps | (mps << 16)); // average TRB length, max ESIT payload
        let in_pa = d.mem.pa(IN_OFF).as_usize() as u64;
        let (code, _) = self.command(in_pa, 0, (TRB_CONFIGURE_ENDPOINT << 10) | (slot << 24))?;
        if code != 1 {
            warn!("xhci: Configure Endpoint completion code {}", code);
            return Err("Configure Endpoint failed");
        }
        info!(
            "xhci: slot {}: HID interface {} class {}/{}/{}, interrupt IN endpoint {:#04x} (dci {}), max packet {}, interval {}, report descriptor {} bytes",
            slot, iface_num, class, sub, proto, ep_addr, dci, mps, interval, hid_len
        );
        // HID report descriptor (GET_DESCRIPTOR, interface recipient, type 0x22).
        let mut hid: Option<HidInfo> = None;
        let rlen = hid_len.min(0x200);
        if rlen > 0 {
            let setup = 0x81u64 | (6u64 << 8) | (0x2200u64 << 16) | ((iface_num as u64) << 32) | ((rlen as u64) << 48);
            let code = self.control(d, setup, rlen)?;
            if code != 1 && code != 13 {
                warn!("xhci: GET_DESCRIPTOR(report) completion code {}", code);
                return Ok(None);
            }
            let mut rep = [0u8; 0x200];
            for i in 0..rlen as usize {
                rep[i] = rd8(&d.mem, DATA_OFF + i);
            }
            for chunk in rep[..rlen as usize].chunks(16) {
                let mut line = alloc::string::String::new();
                for b in chunk {
                    let _ = write!(line, "{:02x} ", b);
                }
                info!("xhci:   {}", line);
            }
            let parsed = if kbd { Some(([Field::default(); MAX_FIELDS], 0, 64)) } else { parse_report(&rep[..rlen as usize]) };
            match parsed {
                Some((fields, nfields, bits)) if nfields > 0 || kbd => {
                    hid = Some(HidInfo { dci, mps, fields, nfields, bits, kbd });
                }
                _ => info!("xhci: slot {}: report layout not supported yet (no pointer fields or report ids)", slot),
            }
        }
        Ok(hid)
    }
}

pub fn init() {
    for d in crate::drivers::pci::devices() {
        if d.class.0 >> 8 != CLASS_USB || d.class.0 & 0xff != PROG_IF_XHCI {
            continue;
        }
        if let Err(e) = d.claim("xhci") {
            warn!("xhci: pci {}: claim failed: {:?}", d.address, e);
            continue;
        }
        if let Err(e) = d.enable() {
            warn!("xhci: pci {}: enable failed: {:?}", d.address, e);
            continue;
        }
        let bar = match d.map_bar(0) {
            Ok(r) => r,
            Err(e) => {
                warn!("xhci: pci {}: BAR0 not usable: {:?}", d.address, e);
                continue;
            }
        };
        let c0 = bar.read32(0);
        let op = (c0 & 0xff) as usize;
        let ver = c0 >> 16;
        let hcs1 = bar.read32(CAP_HCSPARAMS1);
        let hcs2 = bar.read32(CAP_HCSPARAMS2);
        let hcc1 = bar.read32(CAP_HCCPARAMS1);
        let slots = hcs1 & 0xff;
        let intrs = (hcs1 >> 8) & 0x7ff;
        let ports = (hcs1 >> 24) as usize;
        let scratch = ((hcs2 >> 27) & 0x1f) | (((hcs2 >> 21) & 0x1f) << 5);
        let ctx = if hcc1 & (1 << 2) != 0 { 64 } else { 32 };
        if op < 0x10 || op + OP_PORTS + ports * 0x10 > bar.len() {
            warn!("xhci: pci {}: bad capability length {:#x} / {} ports", d.address, op, ports);
            continue;
        }
        info!(
            "xhci: pci {} bar0 {:#x} bytes, hciversion {:#06x}, {} slots, {} interrupters, {} ports, {} scratchpads, ac64 {}, context {} bytes",
            d.address,
            bar.len(),
            ver,
            slots,
            intrs,
            ports,
            scratch,
            hcc1 & 1,
            ctx
        );
        take_from_firmware(&bar, hcc1);
        match reset(&bar, op) {
            Ok(()) => info!("xhci: reset ok, page size {:#x}", bar.read32(op + OP_PAGESIZE) << 12),
            Err(e) => {
                warn!("xhci: pci {}: {}", d.address, e);
                continue;
            }
        }
        // The reset cleared the registers, so the rings are programmed after it.
        let mut x = match Xhci::new(bar, op, slots, scratch, ctx) {
            Ok(x) => x,
            Err(e) => {
                warn!("xhci: pci {}: {}", d.address, e);
                continue;
            }
        };
        if let Err(e) = x.start() {
            warn!("xhci: pci {}: {}", d.address, e);
            continue;
        }
        match x.command(0, 0, TRB_NOOP_CMD << 10) {
            Ok((code, _)) => info!("xhci: running, No-Op command completed with code {} (1 = success)", code),
            Err(e) => warn!("xhci: No-Op: {} (usbsts {:#x})", e, x.bar.read32(op + OP_USBSTS)),
        }
        // Real ports need power and a debounce time before they report a device.
        for n in 0..ports {
            let reg = op + OP_PORTS + n * 0x10;
            let sc = x.bar.read32(reg);
            if sc & (1 << 9) == 0 {
                x.bar.write32(reg, (sc & !PORTSC_RW1C) | (1 << 9)); // Port Power
            }
        }
        crate::sched::sleep(Duration::from_millis(300));
        let mut found = 0;
        for n in 0..ports {
            let sc = x.bar.read32(op + OP_PORTS + n * 0x10);
            if sc & PORTSC_CCS == 0 || found == 16 {
                continue;
            }
            found += 1;
            info!("xhci: port {} connected, portsc {:#010x}, speed id {}", n + 1, sc, (sc >> 10) & 0xf);
            if let Err(e) = x.enumerate(n + 1) {
                warn!("xhci: port {}: {} (usbsts {:#x})", n + 1, e, x.bar.read32(op + OP_USBSTS));
            }
        }
        if x.bar.read32(op + OP_USBSTS) & STS_HSE != 0 {
            warn!("xhci: host system error flagged");
        }
        if x.hid.is_empty() && x.storage.is_empty() && x.hubs.is_empty() {
            x.stop();
            continue;
        }
        // Consume what arrived during enumeration, then switch to interrupts.
        while let Some(ev) = x.next_event() {
            x.dispatch(ev);
        }
        let (op, rt, n) = (x.op, x.rt, x.hid.len());
        let x: &'static mut Xhci = alloc::boxed::Box::leak(alloc::boxed::Box::new(x));
        let ctx = x as *mut Xhci as usize;
        if !x.storage.is_empty() {
            XHCI_ST.store(ctx, Ordering::Release); // A19 paso 2c-B
        }
        // A19-3: MSI-X, then plain MSI, then INTx, else polling by `xhci-watch` (which also
        // rescues events any mode failed to deliver). `xhci=msix|msi|intx|poll` forces one;
        // `pci=nomsi` skips both MSI kinds.
        let force = crate::bootargs::value("xhci");
        let nomsi = crate::bootargs::value("pci") == Some("nomsi");
        let want = |m: &str| force.is_none() || force == Some(m);
        let mut mode = "";
        if !nomsi && want("msix") && d.msix_vectors().is_some() {
            match d.enable_msix(1) {
                Ok(first) => match crate::drivers::pci::register_msi(first, xhci_irq, ctx) {
                    Ok(()) => mode = "MSI-X",
                    Err(e) => {
                        warn!("xhci: pci {}: MSI-X handler: {:?}", d.address, e);
                        d.disable_msix();
                    }
                },
                Err(e) => info!("xhci: pci {}: MSI-X unavailable ({:?})", d.address, e),
            }
        }
        if mode.is_empty() && !nomsi && want("msi") {
            match d.enable_msi() {
                Ok(first) => match crate::drivers::pci::register_msi(first, xhci_irq, ctx) {
                    Ok(()) => mode = "MSI",
                    Err(e) => {
                        warn!("xhci: pci {}: MSI handler: {:?}", d.address, e);
                        d.disable_msi();
                    }
                },
                Err(e) => info!("xhci: pci {}: MSI unavailable ({:?})", d.address, e),
            }
        }
        if mode.is_empty() && want("intx") {
            match d.intx() {
                Some(spec) => {
                    if crate::drivers::pci::register_intx(spec, xhci_irq, ctx).is_err() {
                        warn!("xhci: pci {}: cannot register INTx", d.address);
                    } else {
                        mode = "INTx";
                    }
                }
                None => warn!("xhci: pci {}: no INTx route", d.address),
            }
        }
        if mode.is_empty() {
            mode = "poll";
        }
        let irq_on = mode != "poll";
        usb_watch_add(ctx, !irq_on); // A19-3b
        // A20-2: ports in use now; change bits cleared so later (dis)connects raise events.
        let mut known = 0u64;
        for pn in 0..ports.min(63) {
            let reg = op + OP_PORTS + pn * 0x10;
            let v = x.bar.read32(reg);
            x.bar.write32(reg, (v & !PORTSC_RW1C) | (v & 0x00fe_0000));
            if v & PORTSC_CCS != 0 {
                known |= 1u64 << (pn + 1);
            }
        }
        usb_hotplug_add(ctx, known);
        // IP stays untouched so an event posted meanwhile still raises the line.
        x.bar.write32(rt + RT_IR0 + IR_IMAN, if irq_on { IMAN_IE } else { 0 });
        x.bar.write32(op + OP_USBCMD, CMD_RS | if irq_on { CMD_INTE } else { 0 });
        info!("xhci: {} interrupts enabled, {} HID device(s) running", mode, n);
    }
    usb_watch_start();
    usb_hotplug_start();
    usb_hubwatch_start(); // A20-3b
}

/// USB legacy support: ask the firmware to release the controller and stop its SMIs.
fn take_from_firmware(bar: &MmioRegion, hcc1: u32) {
    let mut off = ((hcc1 >> 16) as usize) << 2;
    for _ in 0..64 {
        if off == 0 || off + 8 > bar.len() {
            return;
        }
        let cap = bar.read32(off);
        if cap & 0xff == 1 {
            if cap & (1 << 16) != 0 {
                bar.write32(off, cap | (1 << 24)); // OS Owned Semaphore
                if !wait(|| bar.read32(off) & (1 << 16) == 0) {
                    warn!("xhci: the firmware did not release the controller");
                }
            }
            let ctl = bar.read32(off + 4);
            bar.write32(off + 4, ctl & !(1 | (1 << 4) | (7 << 13)));
            return;
        }
        let next = ((cap >> 8) & 0xff) as usize;
        if next == 0 {
            return;
        }
        off += next << 2;
    }
}
