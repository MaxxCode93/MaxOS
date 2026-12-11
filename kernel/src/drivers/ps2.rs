//! PS/2 (i8042) keyboard and mouse, translated into [`input`] events (evdev key codes).
//!
//! A fallback for machines without virtio-input (VirtualBox, real hardware): the driver only
//! attaches when no other input device is registered, or when `ps2` is on the kernel command
//! line. Keyboard: scancode set 1 (the controller's translation is left on). Mouse: standard
//! 3-byte packets, 4 bytes with the IntelliMouse wheel.

#[cfg(target_arch = "x86_64")]
mod imp {
    use crate::arch::cpu::{inb, outb};
    use crate::drivers::input::{self, DeviceKind, InputDeviceInfo, InputEvent, ev};
    use crate::sync::SpinLock;
    use crate::time::Instant;
    use crate::{bootargs, info, warn};
    use alloc::string::String;

    const DATA: u16 = 0x60;
    const STATUS: u16 = 0x64;
    const IRQ_KBD: u32 = 32 + 1;
    const IRQ_MOUSE: u32 = 32 + 12;

    fn wait_write() -> bool {
        for _ in 0..100_000 {
            if inb(STATUS) & 2 == 0 {
                return true;
            }
        }
        false
    }

    fn read_data() -> Option<u8> {
        for _ in 0..100_000 {
            if inb(STATUS) & 1 != 0 {
                return Some(inb(DATA));
            }
        }
        None
    }

    fn cmd(c: u8) -> bool {
        wait_write() && {
            outb(STATUS, c);
            true
        }
    }

    fn write_data(b: u8) -> bool {
        wait_write() && {
            outb(DATA, b);
            true
        }
    }

    fn kbd_send(b: u8) -> bool {
        write_data(b) && read_data() == Some(0xfa)
    }

    fn mouse_send(b: u8) -> bool {
        cmd(0xd4) && write_data(b) && read_data() == Some(0xfa)
    }

    struct Out {
        ev: [InputEvent; 32],
        n: usize,
        now: u64,
    }

    impl Out {
        fn push(&mut self, dev: u8, kind: DeviceKind, ty: u16, code: u16, value: i32) {
            if self.n == self.ev.len() {
                self.flush();
            }
            self.ev[self.n] = InputEvent {
                time_ns: self.now,
                device: dev,
                kind: kind as u8,
                ev_type: ty,
                code,
                _reserved: 0,
                value,
                raw: value,
            };
            self.n += 1;
        }

        fn syn(&mut self, dev: u8, kind: DeviceKind) {
            self.push(dev, kind, ev::EV_SYN, ev::SYN_REPORT, 0);
        }

        fn flush(&mut self) {
            input::publish(&self.ev[..self.n]);
            self.n = 0;
        }
    }

    struct State {
        kbd_id: u8,
        mouse_id: u8,
        wheel: bool,
        ext: bool,
        skip: u8,
        down: [u64; 2],
        pkt: [u8; 4],
        idx: usize,
        buttons: u8,
    }

    static STATE: SpinLock<State> = SpinLock::new(State {
        kbd_id: 0,
        mouse_id: 0,
        wheel: false,
        ext: false,
        skip: 0,
        down: [0; 2],
        pkt: [0; 4],
        idx: 0,
        buttons: 0,
    });

    impl State {
        fn kbd_byte(&mut self, b: u8, out: &mut Out) {
            if self.skip > 0 {
                self.skip -= 1;
                return;
            }
            match b {
                0xe0 => {
                    self.ext = true;
                    return;
                }
                0xe1 => {
                    self.skip = 5; // Pause/Break: ignored
                    return;
                }
                0x00 | 0xfa | 0xfe | 0xff => return,
                _ => {}
            }
            let make = b & 0x80 == 0;
            let sc = b & 0x7f;
            let ext = core::mem::take(&mut self.ext);
            let code: u16 = if ext {
                match sc {
                    0x1c => 96,
                    0x1d => 97,
                    0x35 => 98,
                    0x37 => 99,
                    0x38 => 100,
                    0x47 => 102,
                    0x48 => 103,
                    0x49 => 104,
                    0x4b => 105,
                    0x4d => 106,
                    0x4f => 107,
                    0x50 => 108,
                    0x51 => 109,
                    0x52 => 110,
                    0x53 => 111,
                    0x5b => 125,
                    0x5c => 126,
                    0x5d => 127,
                    _ => return,
                }
            } else {
                if sc == 0 || sc > 0x58 {
                    return;
                }
                sc as u16
            };
            let (w, bit) = (code as usize / 64, 1u64 << (code % 64));
            let value = if make {
                if self.down[w] & bit != 0 {
                    2
                } else {
                    self.down[w] |= bit;
                    1
                }
            } else {
                self.down[w] &= !bit;
                0
            };
            out.push(self.kbd_id, DeviceKind::Keyboard, ev::EV_KEY, code, value);
            out.syn(self.kbd_id, DeviceKind::Keyboard);
        }

        fn mouse_byte(&mut self, b: u8, out: &mut Out) {
            let need = if self.wheel { 4 } else { 3 };
            if self.idx == 0 && b & 8 == 0 {
                return; // out of sync: wait for a first byte
            }
            self.pkt[self.idx] = b;
            self.idx += 1;
            if self.idx < need {
                return;
            }
            self.idx = 0;
            let p = self.pkt;
            if p[0] & 0xc0 != 0 {
                return; // overflow
            }
            let dx = p[1] as i32 - (((p[0] as i32) << 4) & 0x100);
            let dy = p[2] as i32 - (((p[0] as i32) << 3) & 0x100);
            let z = if need == 4 {
                let z = (p[3] & 0xf) as i32;
                if z >= 8 { z - 16 } else { z }
            } else {
                0
            };
            let (id, k) = (self.mouse_id, DeviceKind::Mouse);
            if dx != 0 {
                out.push(id, k, ev::EV_REL, ev::REL_X, dx);
            }
            if dy != 0 {
                out.push(id, k, ev::EV_REL, ev::REL_Y, -dy);
            }
            if z != 0 {
                out.push(id, k, ev::EV_REL, ev::REL_WHEEL, -z);
            }
            let now = p[0] & 7;
            let changed = now ^ self.buttons;
            for (bit, code) in [
                (1u8, ev::BTN_LEFT),
                (2, ev::BTN_RIGHT),
                (4, ev::BTN_MIDDLE),
            ] {
                if changed & bit != 0 {
                    out.push(id, k, ev::EV_KEY, code, (now & bit != 0) as i32);
                }
            }
            self.buttons = now;
            out.syn(id, k);
        }
    }

    fn irq(_intid: u32, _ctx: usize) {
        let mut st = STATE.lock();
        let mut out = Out {
            ev: [InputEvent::default(); 32],
            n: 0,
            now: Instant::now().as_nanos() as u64,
        };
        for _ in 0..64 {
            let s = inb(STATUS);
            if s & 1 == 0 {
                break;
            }
            let b = inb(DATA);
            if s & 0x20 != 0 {
                st.mouse_byte(b, &mut out);
            } else {
                // Diagnostic: the first few bytes prove the keyboard IRQ arrives.
                static SEEN: core::sync::atomic::AtomicU32 =
                    core::sync::atomic::AtomicU32::new(0);
                if SEEN.fetch_add(1, core::sync::atomic::Ordering::Relaxed) < 12 {
                    info!("ps2: key byte {:#04x}", b);
                }
                st.kbd_byte(b, &mut out);
            }
        }
        out.flush();
    }

    pub fn init() {
        if inb(STATUS) == 0xff {
            info!("ps2: no i8042 controller");
            return;
        }
        if input::devices().iter().any(|d| matches!(d.kind, input::DeviceKind::Keyboard))
            && !bootargs::has("ps2")
        {
            info!("ps2: a keyboard is already present, not attaching (add 'ps2' to force)");
            return;
        }
        cmd(0xad);
        cmd(0xa7);
        for _ in 0..16 {
            if inb(STATUS) & 1 == 0 {
                break;
            }
            inb(DATA);
        }
        if !cmd(0x20) {
            warn!("ps2: controller not responding");
            return;
        }
        let Some(mut cfg) = read_data() else {
            warn!("ps2: no configuration byte");
            return;
        };
        cfg &= !(0b11 | (1 << 4) | (1 << 5)); // IRQs off, both clocks on (translation stays)
        cmd(0x60);
        write_data(cfg);

        cmd(0xae);
        let kbd = kbd_send(0xf4);
        cmd(0xa8);
        let mut mouse = mouse_send(0xf6);
        let mut wheel = false;
        if mouse {
            if mouse_send(0xf3)
                && mouse_send(200)
                && mouse_send(0xf3)
                && mouse_send(100)
                && mouse_send(0xf3)
                && mouse_send(80)
                && mouse_send(0xf2)
            {
                wheel = read_data() == Some(3);
            }
            mouse = mouse_send(0xf4);
        }
        if !kbd {
            cmd(0xad);
        }
        if !mouse {
            cmd(0xa7);
        }
        if !kbd && !mouse {
            warn!("ps2: neither keyboard nor mouse answered");
            return;
        }
        {
            let mut st = STATE.lock();
            if kbd {
                st.kbd_id = input::register_device(InputDeviceInfo {
                    id: 0,
                    kind: DeviceKind::Keyboard,
                    name: String::from("PS/2 Keyboard"),
                    abs: [None, None],
                    keys: 128,
                    ids: (0x11, 1, 1, 0xab41),
                });
            }
            if mouse {
                st.mouse_id = input::register_device(InputDeviceInfo {
                    id: 0,
                    kind: DeviceKind::Mouse,
                    name: String::from(if wheel { "PS/2 Wheel Mouse" } else { "PS/2 Mouse" }),
                    abs: [None, None],
                    keys: 3,
                    ids: (0x11, 2, 1, 0),
                });
                st.wheel = wheel;
            }
        }
        if kbd {
            if let Err(e) = crate::irq::register(IRQ_KBD, irq, 0) {
                warn!("ps2: keyboard irq: {:?}", e);
            } else {
                cfg |= 1;
                crate::irq::enable(IRQ_KBD);
            }
        }
        if mouse {
            if let Err(e) = crate::irq::register(IRQ_MOUSE, irq, 0) {
                warn!("ps2: mouse irq: {:?}", e);
            } else {
                cfg |= 2;
                crate::irq::enable(IRQ_MOUSE);
            }
        }
        cmd(0x60);
        write_data(cfg);
        info!(
            "ps2: keyboard {}, mouse {}{} (irq 1/12)",
            if kbd { "ok" } else { "absent" },
            if mouse { "ok" } else { "absent" },
            if wheel { " with wheel" } else { "" }
        );
    }
}

pub fn init() {
    #[cfg(target_arch = "x86_64")]
    imp::init();
}
