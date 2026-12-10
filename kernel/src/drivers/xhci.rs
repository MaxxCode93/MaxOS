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
    // A15b diag: log the first interrupts.
    static IRQS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
    let nirq = IRQS.fetch_add(1, Ordering::Relaxed);
    if nirq < 8 {
        info!("xhci: irq #{} iman {:#x} usbsts {:#x}", nirq, x.bar.read32(ir + IR_IMAN), x.bar.read32(x.op + OP_USBSTS));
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
        let (_, status, _) = self.wait_event(EV_TRANSFER)?;
        Ok(status >> 24)
    }

    /// Handles an event nobody is waiting for: HID reports are decoded and the endpoint re-armed.
    fn dispatch(&mut self, ev: (u64, u32, u32)) {
        if (ev.2 >> 10) & 0x3f != EV_TRANSFER {
            return;
        }
        let code = ev.1 >> 24;
        let slot = ev.2 >> 24;
        let Some(idx) = self.hid.iter().position(|h| h.dev.slot == slot) else {
            return;
        };
        if code == 1 || code == 13 {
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
        let id = input::register_device(InputDeviceInfo {
            id: 0,
            kind,
            name: alloc::format!("USB HID {:04x}:{:04x}", vid, pid),
            abs,
            keys: if h.kbd { 104 } else { buttons },
            ids: (3, vid as u16, pid as u16, 0x0100),
        });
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

    /// Port reset, Enable Slot, Address Device and GET_DESCRIPTOR(device).
    fn enumerate(&mut self, port: usize) -> Result<(), &'static str> {
        let speed = self.reset_port(port)?;
        let (code, slot) = self.command(0, 0, TRB_ENABLE_SLOT << 10)?;
        if code != 1 || slot == 0 {
            return Err("Enable Slot failed");
        }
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
        // Slot context: speed, one context entry, root hub port.
        d.mem.write(IN_OFF + cs, (speed << 20) | (1 << 27));
        d.mem.write(IN_OFF + cs + 4, (port as u32) << 16);
        // EP0 context: control endpoint, CErr 3, max packet size, dequeue pointer with DCS.
        let ep = IN_OFF + 2 * cs;
        d.mem.write(ep + 4, (3u32 << 1) | (4 << 3) | (mps << 16));
        d.mem.write(ep + 8, (tr_pa as u32) | 1);
        d.mem.write(ep + 12, (tr_pa >> 32) as u32);
        d.mem.write(ep + 16, 8u32);
        let in_pa = d.mem.pa(IN_OFF).as_usize() as u64;
        let (code, _) = self.command(in_pa, 0, (TRB_ADDRESS_DEVICE << 10) | (slot << 24))?;
        if code != 1 {
            warn!("xhci: Address Device completion code {}", code);
            return Err("Address Device failed");
        }
        // GET_DESCRIPTOR(device, 18 bytes): bmRequestType 0x80, bRequest 6, wValue 0x0100.
        let code = self.control(&mut d, 0x0012_0000_0100_0680, 18)?;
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
        match self.configure(&mut d, speed)? {
            Some(h) => self.attach(d, vid, pid, h),
            // Keep the slot's memory alive: the controller still knows it.
            None => core::mem::forget(d),
        }
        Ok(())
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
        let mut found = 0;
        for n in 0..ports {
            let sc = x.bar.read32(op + OP_PORTS + n * 0x10);
            if sc & PORTSC_CCS == 0 || found == 4 {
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
        if x.hid.is_empty() {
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
        // MSI-X (vector 0 = interrupter 0) unless `pci=nomsi`; the INTx line is the fallback.
        let mut mode = "";
        if crate::bootargs::value("pci") != Some("nomsi") && d.msix_vectors().is_some() {
            match d.enable_msix(1) {
                Ok(first) => match crate::drivers::pci::register_msi(first, xhci_irq, ctx) {
                    Ok(()) => mode = "MSI-X",
                    Err(e) => {
                        warn!("xhci: pci {}: MSI-X handler: {:?}", d.address, e);
                        d.disable_msix();
                    }
                },
                Err(e) => info!("xhci: pci {}: MSI-X unavailable ({:?}), using INTx", d.address, e),
            }
        }
        if mode.is_empty() {
            match d.intx() {
                Some(spec) => {
                    if crate::drivers::pci::register_intx(spec, xhci_irq, ctx).is_err() {
                        warn!("xhci: pci {}: cannot register the interrupt", d.address);
                        continue;
                    }
                    mode = "INTx";
                }
                None => {
                    warn!("xhci: pci {}: no interrupt route, HID input disabled", d.address);
                    continue;
                }
            }
        }
        // IP stays untouched so an event posted meanwhile still raises the line.
        x.bar.write32(rt + RT_IR0 + IR_IMAN, IMAN_IE);
        x.bar.write32(op + OP_USBCMD, CMD_RS | CMD_INTE);
        info!("xhci: {} interrupts enabled, {} HID device(s) running", mode, n);
        info!(
            "xhci: iman {:#x} usbcmd {:#x} usbsts {:#x} erdp {:#x}",
            x.bar.read32(rt + RT_IR0 + IR_IMAN),
            x.bar.read32(op + OP_USBCMD),
            x.bar.read32(op + OP_USBSTS),
            x.bar.read32(rt + RT_IR0 + IR_ERDP)
        );
    }
}
