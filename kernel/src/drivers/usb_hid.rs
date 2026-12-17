//! Shared USB HID descriptor parser, report decoder, and `input` event publisher.
//! Used by xHCI, EHCI, and UHCI drivers.

use crate::drivers::input::{self, AbsInfo, DeviceKind, InputDeviceInfo, InputEvent};
use crate::info;
use crate::sync::SpinLock;
use alloc::vec::Vec;

pub const MAX_FIELDS: usize = 32;
pub const K_X: u8 = 1;
pub const K_Y: u8 = 2;
pub const K_WHEEL: u8 = 3;
pub const K_BTN: u8 = 16; // K_BTN + n = button n + 1

/// HID keyboard usage (0x04..) -> Linux key code; 0 = unmapped.
const HID_KEYS: [u16; 102] = [
    0, 0, 0, 0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20,
    22, 47, 17, 45, 21, 44, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, 27, 43,
    43, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 99, 70, 119,
    110, 102, 104, 111, 107, 109, 106, 105, 108, 103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76,
    77, 71, 72, 73, 82, 83, 86, 127,
];
/// Modifier bits of byte 0 (LCtrl, LShift, LAlt, LGui, RCtrl, RShift, RAlt, RGui) -> Linux codes.
const HID_MODS: [u16; 8] = [29, 42, 56, 125, 97, 54, 100, 126];

/// Input ids of unplugged HIDs, reused by the next device of the same kind (the input layer
/// has no way to remove a device).
static FREE_IDS: SpinLock<Vec<(core::mem::Discriminant<DeviceKind>, u8)>> =
    SpinLock::new(Vec::new());

fn hid_id_take(kind: DeviceKind) -> Option<u8> {
    let mut f = FREE_IDS.lock();
    let k = f.iter().position(|e| e.0 == core::mem::discriminant(&kind))?;
    Some(f.swap_remove(k).1)
}

fn hid_id_put(kind: DeviceKind, id: u8) {
    FREE_IDS.lock().push((core::mem::discriminant(&kind), id));
}

/// One input field of a HID report: where it sits and what it means.
#[derive(Clone, Copy, Default)]
pub struct Field {
    pub kind: u8,
    pub report_id: u8,
    pub off: u32,
    pub size: u32,
    pub signed: bool,
    pub rel: bool,
    pub min: i32,
    pub max: i32,
}

pub struct ParsedReport {
    pub fields: [Field; MAX_FIELDS],
    pub nfields: usize,
    pub bits: u32,
    pub has_rid: bool,
    pub is_kbd: bool,
    pub kbd_rid: u8,
}

pub struct RawHidIf {
    pub iface_num: u8,
    pub sub: u8,
    pub proto: u8,
    pub hid_len: u32,
    pub ep_addr: u8,
    pub mps: u32,
    pub binterval: u8,
}

/// Extracts `(bConfigurationValue, HID interfaces with interrupt IN endpoint)` from a
/// USB configuration descriptor.
pub fn parse_hid_interfaces(cfg: &[u8]) -> (u8, Vec<RawHidIf>) {
    let mut conf_val = 0u8;
    let mut ifaces: Vec<RawHidIf> = Vec::new();
    let mut cur_if: Option<(u8, u8, u8)> = None; // num, sub, proto
    let mut cur_hid_len = 0u32;
    let mut cur_ep: Option<(u8, u32, u8)> = None;

    let flush_if = |ifaces: &mut Vec<RawHidIf>,
                    cur_if: &mut Option<(u8, u8, u8)>,
                    cur_hid_len: &mut u32,
                    cur_ep: &mut Option<(u8, u32, u8)>| {
        if let (Some((iface_num, sub, proto)), Some((ep_addr, mps, binterval))) = (*cur_if, *cur_ep) {
            if ifaces.len() < 4 {
                ifaces.push(RawHidIf {
                    iface_num,
                    sub,
                    proto,
                    hid_len: *cur_hid_len,
                    ep_addr,
                    mps: mps.max(1),
                    binterval,
                });
            }
        }
        *cur_if = None;
        *cur_hid_len = 0;
        *cur_ep = None;
    };

    let mut i = 0;
    while i + 2 <= cfg.len() {
        let len = cfg[i] as usize;
        if len < 2 || i + len > cfg.len() {
            break;
        }
        match cfg[i + 1] {
            2 if len >= 6 => conf_val = cfg[i + 5],
            4 if len >= 9 => {
                flush_if(&mut ifaces, &mut cur_if, &mut cur_hid_len, &mut cur_ep);
                if cfg[i + 3] == 0 && cfg[i + 5] == 3 {
                    cur_if = Some((cfg[i + 2], cfg[i + 6], cfg[i + 7]));
                }
            }
            0x21 if cur_if.is_some() && len >= 9 => {
                cur_hid_len = cfg[i + 7] as u32 | ((cfg[i + 8] as u32) << 8);
            }
            5 if cur_if.is_some() && len >= 7 && cur_ep.is_none() => {
                let (addr, attr) = (cfg[i + 2], cfg[i + 3]);
                if addr & 0x80 != 0 && attr & 3 == 3 {
                    let mps = (cfg[i + 4] as u32 | ((cfg[i + 5] as u32) << 8)) & 0x7ff;
                    cur_ep = Some((addr, mps, cfg[i + 6]));
                }
            }
            _ => {}
        }
        i += len;
    }
    flush_if(&mut ifaces, &mut cur_if, &mut cur_hid_len, &mut cur_ep);
    (conf_val, ifaces)
}

/// HID report descriptor parser: buttons, X, Y, wheel, Report IDs, Push/Pop, and keyboard detection.
pub fn parse_report(desc: &[u8]) -> Option<ParsedReport> {
    let mut f = [Field::default(); MAX_FIELDS];
    let mut nf = 0;
    let (mut page, mut size, mut count) = (0u32, 0u32, 0u32);
    let (mut lmin, mut lmax) = (0i32, 0i32);
    let mut cur_rid = 0u8;
    let mut has_rid = false;
    let mut is_kbd = false;
    let mut kbd_rid = 0u8;
    let mut in_kbd_app = false;
    let mut app_depth = 0u32;

    let mut rids = [(0u8, 0u32); 16];
    let mut nrids = 0usize;
    let mut off = 0u32;

    let mut stack = [(0u32, 0u32, 0u32, 0i32, 0i32, 0u8); 4];
    let mut sp = 0usize;

    let mut usages = [0u32; 8];
    let mut nu = 0usize;
    let (mut umin, mut umax) = (0u32, 0u32);

    let mut i = 0;
    while i < desc.len() {
        let b = desc[i];
        if b == 0xfe {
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
                match b >> 4 {
                    8 => {
                        let constant = v & 1 != 0;
                        let variable = v & 2 != 0;
                        if in_kbd_app && !constant && kbd_rid == 0 && has_rid {
                            kbd_rid = cur_rid;
                        }
                        if !constant && variable {
                            for k in 0..count {
                                let usage = if nu > 0 {
                                    usages[(k as usize).min(nu - 1)]
                                } else if umin != 0 || umax != 0 {
                                    umin + k
                                } else {
                                    0
                                };
                                let kind = match (page, usage) {
                                    (9, u) if (1..=8).contains(&u) => K_BTN + (u - 1) as u8,
                                    (1, 0x30) => K_X,
                                    (1, 0x31) => K_Y,
                                    (1, 0x38) => K_WHEEL,
                                    _ => 0,
                                };
                                if kind != 0 && nf < MAX_FIELDS {
                                    f[nf] = Field {
                                        kind,
                                        report_id: if has_rid { cur_rid } else { 0 },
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
                        }
                        off += count * size;
                        if has_rid {
                            if let Some(slot) = rids[..nrids].iter_mut().find(|r| r.0 == cur_rid) {
                                slot.1 = off;
                            }
                        }
                    }
                    10 => {
                        if v == 1 && app_depth == 0 {
                            let u0 = if nu > 0 { usages[0] } else { 0 };
                            if page == 1 && u0 == 6 {
                                is_kbd = true;
                                in_kbd_app = true;
                            }
                        }
                        app_depth += 1;
                    }
                    12 => {
                        app_depth = app_depth.saturating_sub(1);
                        if app_depth == 0 {
                            in_kbd_app = false;
                        }
                    }
                    _ => {}
                }
                nu = 0;
                umin = 0;
                umax = 0;
            }
            1 => match b >> 4 {
                0 => page = v,
                1 => lmin = sv,
                2 => lmax = if lmin >= 0 { v as i32 } else { sv },
                7 => size = v,
                8 => {
                    if has_rid {
                        if let Some(slot) = rids[..nrids].iter_mut().find(|r| r.0 == cur_rid) {
                            slot.1 = off;
                        }
                    }
                    has_rid = true;
                    cur_rid = v as u8;
                    if let Some(slot) = rids[..nrids].iter().find(|r| r.0 == cur_rid) {
                        off = slot.1;
                    } else {
                        off = 8;
                        if nrids < rids.len() {
                            rids[nrids] = (cur_rid, 8);
                            nrids += 1;
                        }
                    }
                }
                9 => count = v,
                10 => {
                    if sp < stack.len() {
                        stack[sp] = (page, size, count, lmin, lmax, cur_rid);
                        sp += 1;
                    }
                }
                11 => {
                    if sp > 0 {
                        sp -= 1;
                        let s = stack[sp];
                        page = s.0;
                        size = s.1;
                        count = s.2;
                        lmin = s.3;
                        lmax = s.4;
                        cur_rid = s.5;
                        if has_rid {
                            if let Some(slot) = rids[..nrids].iter().find(|r| r.0 == cur_rid) {
                                off = slot.1;
                            }
                        }
                    }
                }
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
    let bits = if has_rid {
        rids[..nrids].iter().map(|r| r.1).max().unwrap_or(off)
    } else {
        off
    };
    Some(ParsedReport {
        fields: f,
        nfields: nf,
        bits,
        has_rid,
        is_kbd,
        kbd_rid,
    })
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

/// Host-controller-independent USB HID device state.
pub struct HidDevice {
    id: u8,
    kind: DeviceKind,
    abs: [Option<AbsInfo>; 2],
    fields: [Field; MAX_FIELDS],
    nfields: usize,
    has_rid: bool,
    x: i32,
    y: i32,
    btn: u32,
    kbd: bool,
    kbd_rid: u8,
    prev: [u8; 8],
}

impl HidDevice {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tag: &str,
        vid: u32,
        pid: u32,
        kbd: bool,
        kbd_rid: u8,
        has_rid: bool,
        fields: [Field; MAX_FIELDS],
        nfields: usize,
        bits: u32,
    ) -> Self {
        let mut abs: [Option<AbsInfo>; 2] = [None, None];
        let mut buttons = 0u32;
        for f in &fields[..nfields] {
            if !f.rel && (f.kind == K_X || f.kind == K_Y) {
                abs[(f.kind - K_X) as usize] = Some(AbsInfo {
                    min: f.min,
                    max: f.max,
                    fuzz: 0,
                    flat: 0,
                    res: 0,
                });
            }
            if f.kind >= K_BTN {
                buttons += 1;
            }
        }
        let kind = if kbd {
            DeviceKind::Keyboard
        } else if abs[0].is_some() {
            DeviceKind::Tablet
        } else {
            DeviceKind::Mouse
        };
        let id = if let Some(id) = hid_id_take(kind) {
            id
        } else {
            input::register_device(InputDeviceInfo {
                id: 0,
                kind,
                name: alloc::format!("USB HID {:04x}:{:04x}", vid, pid),
                abs,
                keys: if kbd { 104 } else { buttons },
                ids: (3, vid as u16, pid as u16, 0x0100),
            })
        };
        info!(
            "{}: input{} {:?} (USB {:04x}:{:04x}), {} buttons, report {} bytes",
            tag,
            id,
            kind,
            vid,
            pid,
            if kbd { 0 } else { buttons },
            (bits + 7) / 8
        );
        Self {
            id,
            kind,
            abs,
            fields,
            nfields,
            has_rid,
            x: i32::MIN,
            y: i32::MIN,
            btn: 0,
            kbd,
            kbd_rid,
            prev: [0; 8],
        }
    }

    pub fn id(&self) -> u8 {
        self.id
    }

    pub fn free(self) {
        hid_id_put(self.kind, self.id);
    }

    fn mk(&self, now: u64, ev_type: u16, code: u16, value: i32, raw: i32) -> InputEvent {
        InputEvent {
            time_ns: now,
            device: self.id,
            kind: self.kind as u8,
            ev_type,
            code,
            _reserved: 0,
            value,
            raw,
        }
    }

    pub fn decode(&mut self, r: &[u8]) {
        if self.kbd {
            self.decode_kbd(r);
        } else {
            self.decode_pointer(r);
        }
    }

    fn decode_kbd(&mut self, raw: &[u8]) {
        let off = if self.has_rid {
            if raw.is_empty() || (self.kbd_rid != 0 && raw[0] != self.kbd_rid) {
                return;
            }
            1
        } else {
            0
        };
        if off + 8 > raw.len() {
            return;
        }
        let mut r = [0u8; 8];
        r.copy_from_slice(&raw[off..off + 8]);
        if r[2] == 1 {
            return;
        }
        let now = crate::time::now_ns();
        let mut batch = [InputEvent::default(); 32];
        let mut n = 0;
        for (i, code) in HID_MODS.iter().enumerate() {
            let bit = 1u8 << i;
            if (r[0] ^ self.prev[0]) & bit != 0 {
                let v = (r[0] & bit != 0) as i32;
                batch[n] = self.mk(now, input::ev::EV_KEY, *code, v, v);
                n += 1;
            }
        }
        for k in 2..8 {
            let (old, new) = (self.prev[k], r[k]);
            if old != 0 && !r[2..].contains(&old) {
                if let Some(&c) = HID_KEYS.get(old as usize).filter(|&&c| c != 0) {
                    batch[n] = self.mk(now, input::ev::EV_KEY, c, 0, 0);
                    n += 1;
                }
            }
            if new != 0 && !self.prev[2..].contains(&new) {
                if let Some(&c) = HID_KEYS.get(new as usize).filter(|&&c| c != 0) {
                    batch[n] = self.mk(now, input::ev::EV_KEY, c, 1, 1);
                    n += 1;
                }
            }
        }
        self.prev = r;
        if n > 0 {
            batch[n] = self.mk(now, input::ev::EV_SYN, input::ev::SYN_REPORT, 0, 0);
            n += 1;
            input::publish(&batch[..n]);
        }
    }

    fn decode_pointer(&mut self, r: &[u8]) {
        if r.is_empty() {
            return;
        }
        let rid = if self.has_rid { r[0] } else { 0 };
        let mut matched = false;
        let now = crate::time::now_ns();
        let screen = crate::drivers::display::screen_size();
        let mut batch = [InputEvent::default(); 16];
        let mut n = 0;
        let mut btn = 0u32;
        for fi in 0..self.nfields {
            let f = self.fields[fi];
            if self.has_rid && f.report_id != rid {
                continue;
            }
            matched = true;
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
                            batch[n] = self.mk(now, input::ev::EV_REL, code, val, val);
                            n += 1;
                        }
                    } else {
                        let last = if is_x { self.x } else { self.y };
                        if last != val && n < 14 {
                            if is_x {
                                self.x = val;
                            } else {
                                self.y = val;
                            }
                            let scaled = match (self.abs[if is_x { 0 } else { 1 }], screen) {
                                (Some(info), Some((w, sh))) => {
                                    input::scale_abs(val, &info, if is_x { w } else { sh })
                                }
                                _ => val,
                            };
                            let code = if is_x { input::ev::ABS_X } else { input::ev::ABS_Y };
                            batch[n] = self.mk(now, input::ev::EV_ABS, code, scaled, val);
                            n += 1;
                        }
                    }
                }
                K_WHEEL => {
                    if val != 0 && n < 14 {
                        batch[n] = self.mk(now, input::ev::EV_REL, input::ev::REL_WHEEL, val, val);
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
        if !matched {
            return;
        }
        let codes = [input::ev::BTN_LEFT, input::ev::BTN_RIGHT, input::ev::BTN_MIDDLE];
        for (i, code) in codes.iter().enumerate() {
            let bit = 1u32 << i;
            if (btn ^ self.btn) & bit != 0 && n < 14 {
                let v = (btn & bit != 0) as i32;
                batch[n] = self.mk(now, input::ev::EV_KEY, *code, v, v);
                n += 1;
            }
        }
        self.btn = btn;
        if n > 0 {
            batch[n] = self.mk(now, input::ev::EV_SYN, input::ev::SYN_REPORT, 0, 0);
            n += 1;
            input::publish(&batch[..n]);
        }
    }
}
