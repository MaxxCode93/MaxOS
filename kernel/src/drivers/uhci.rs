//! UHCI (USB 1.1) host controller driver for x86_64 (Intel / VIA companion controllers).
//!
//! Handles BIOS legacy-support disable (`LEGSUP`), port reset, Low-Speed & Full-Speed
//! HID enumeration (keyboards, mice, composite devices), Interrupt IN polling via
//! Periodic Frame List, and hot-plug.

#![cfg(target_arch = "x86_64")]

use crate::arch::x86_64::cpu::{inw, outl, outw};
use crate::drivers::pci::config;
use crate::drivers::usb_hid::{self, HidDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::{info, warn};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering, fence};
use core::time::Duration;

const CLASS_USB: u32 = 0x0C03;
const PROG_IF_UHCI: u32 = 0x00;

// UHCI I/O registers
const REG_USBCMD: u16 = 0x00;
const REG_USBSTS: u16 = 0x02;
const REG_USBINTR: u16 = 0x04;
const REG_FRNUM: u16 = 0x06;
const REG_FRBASEADD: u16 = 0x08;
const REG_SOFMOD: u16 = 0x0C;
const REG_PORTSC1: u16 = 0x10;
const REG_PORTSC2: u16 = 0x12;

const CMD_RS: u16 = 1 << 0;
const CMD_HCRESET: u16 = 1 << 1;
const CMD_GRESET: u16 = 1 << 2;
const CMD_CF: u16 = 1 << 6;
const CMD_MAXP: u16 = 1 << 7;

const PORTSC_CCS: u16 = 1 << 0;
const PORTSC_CSC: u16 = 1 << 1;
const PORTSC_PE: u16 = 1 << 2;
const PORTSC_PEC: u16 = 1 << 3;
const PORTSC_LSDA: u16 = 1 << 8;
const PORTSC_PR: u16 = 1 << 9;
const PORTSC_W1C: u16 = PORTSC_CSC | PORTSC_PEC;

// UHCI TD/QH bits
const LINK_T: u32 = 1 << 0;
const LINK_Q: u32 = 1 << 1;
const LINK_VF: u32 = 1 << 2;

const TD_ACTIVE: u32 = 1 << 23;
const TD_STALLED: u32 = 1 << 22;
const TD_LS: u32 = 1 << 26;
const TD_CERR3: u32 = 3 << 27;
const TD_SPD: u32 = 1 << 29;
const TD_ERR_MASK: u32 = 0x0076_0000; // Stalled, DataBuf, Babble, CRC/Timeout, Bitstuff (excl. NAK)

const PID_SETUP: u32 = 0x2D;
const PID_IN: u32 = 0x69;
const PID_OUT: u32 = 0xE1;

// Controller DMA layout (2 pages = 0x2000)
const FL_OFF: usize = 0x0000; // 1024 * 4 = 4096 bytes
const CTL_QH_OFF: usize = 0x1000; // 16 bytes
const SETUP_BUF_OFF: usize = 0x1040; // 8 bytes
const DATA_BUF_OFF: usize = 0x1080; // up to 1024 bytes
const TD_POOL_OFF: usize = 0x1500; // up to 64 TDs * 32 bytes = 2048 bytes
const CTRL_MEM_SIZE: usize = 0x2000;

// Per-HID-endpoint DMA layout (1 page = 0x1000)
const HID_QH_OFF: usize = 0x0000;
const HID_TD_OFF: usize = 0x0020;
const HID_BUF_OFF: usize = 0x0100;
const HID_MEM_SIZE: usize = 0x1000;

struct UhciHid {
    port: usize,
    addr: u8,
    ep: u8,
    mps: u32,
    ls: bool,
    toggle: bool,
    mem: DmaBuf,
    dev: HidDevice,
}

struct Uhci {
    io: u16,
    mem: DmaBuf,
    next_addr: u8,
    hid: Vec<UhciHid>,
    known_ports: u8,
}

static CONTROLLERS: crate::sync::SpinLock<Vec<Uhci>> = crate::sync::SpinLock::new(Vec::new());
static WATCH_ON: AtomicBool = AtomicBool::new(false);

fn td_token(pid: u32, addr: u8, ep: u8, toggle: bool, len: usize) -> u32 {
    let max_len = if len == 0 { 0x7FF } else { (len - 1) as u32 & 0x7FF };
    pid | ((addr as u32 & 0x7F) << 8) | ((ep as u32 & 0x0F) << 15) | ((toggle as u32) << 19) | (max_len << 21)
}

impl Uhci {
    fn pa(&self, off: usize) -> u32 {
        self.mem.pa(off).as_usize() as u32
    }

    fn reset(&mut self) -> Result<(), &'static str> {
        outw(self.io + REG_USBCMD, CMD_GRESET);
        crate::sched::sleep(Duration::from_millis(20));
        outw(self.io + REG_USBCMD, 0);
        crate::sched::sleep(Duration::from_millis(2));

        outw(self.io + REG_USBCMD, CMD_HCRESET);
        let mut ok = false;
        for _ in 0..100 {
            if inw(self.io + REG_USBCMD) & CMD_HCRESET == 0 {
                ok = true;
                break;
            }
            crate::sched::sleep(Duration::from_millis(1));
        }
        if !ok {
            return Err("reset timed out");
        }

        outw(self.io + REG_USBINTR, 0);
        outw(self.io + REG_FRNUM, 0);
        outl(self.io + REG_FRBASEADD, self.pa(FL_OFF));
        crate::arch::x86_64::cpu::outb(self.io + REG_SOFMOD, 64);

        self.mem.write(CTL_QH_OFF, LINK_T);
        self.mem.write(CTL_QH_OFF + 4, LINK_T);
        self.rebuild_frame_list();

        outw(self.io + REG_USBCMD, CMD_RS | CMD_CF | CMD_MAXP);
        Ok(())
    }

    fn rebuild_frame_list(&mut self) {
        let ctl_pa = self.pa(CTL_QH_OFF) | LINK_Q;
        let mut int_head = ctl_pa;
        for h in self.hid.iter_mut().rev() {
            let qh_pa = h.mem.pa(HID_QH_OFF).as_usize() as u32;
            h.mem.write(HID_QH_OFF, int_head);
            int_head = qh_pa | LINK_Q;
        }
        fence(Ordering::SeqCst);
        for i in 0..1024 {
            let entry = if i % 8 == 0 { int_head } else { ctl_pa };
            self.mem.write(FL_OFF + i * 4, entry);
        }
        fence(Ordering::SeqCst);
    }

    fn control(&mut self, addr: u8, mps: u16, ls: bool, setup: [u8; 8], data_in: bool, len: usize) -> Result<(), &'static str> {
        let mps = (mps as usize).max(8);
        let s0 = u32::from_le_bytes([setup[0], setup[1], setup[2], setup[3]]);
        let s1 = u32::from_le_bytes([setup[4], setup[5], setup[6], setup[7]]);
        self.mem.write(SETUP_BUF_OFF, s0);
        self.mem.write(SETUP_BUF_OFF + 4, s1);

        let ls_bit = if ls { TD_LS } else { 0 };
        let mut n_tds = 0usize;
        let write_td = |mem: &mut DmaBuf, idx: usize, ctrl: u32, tok: u32, buf: u32| {
            let off = TD_POOL_OFF + idx * 32;
            mem.write(off, LINK_T);
            mem.write(off + 4, ctrl);
            mem.write(off + 8, tok);
            mem.write(off + 12, buf);
        };

        // SETUP TD
        let setup_buf_pa = self.pa(SETUP_BUF_OFF);
        write_td(
            &mut self.mem,
            n_tds,
            TD_ACTIVE | TD_CERR3 | ls_bit,
            td_token(PID_SETUP, addr, 0, false, 8),
            setup_buf_pa,
        );
        n_tds += 1;

        // DATA TDs
        let mut off = 0usize;
        let mut toggle = true;
        let pid = if data_in { PID_IN } else { PID_OUT };
        while off < len && n_tds < 62 {
            let chunk = (len - off).min(mps);
            let data_buf_pa = self.pa(DATA_BUF_OFF + off);
            write_td(
                &mut self.mem,
                n_tds,
                TD_ACTIVE | TD_CERR3 | ls_bit | if data_in { TD_SPD } else { 0 },
                td_token(pid, addr, 0, toggle, chunk),
                data_buf_pa,
            );
            n_tds += 1;
            off += chunk;
            toggle = !toggle;
        }

        // STATUS TD
        let stat_pid = if len > 0 && data_in { PID_OUT } else { PID_IN };
        let stat_idx = n_tds;
        write_td(
            &mut self.mem,
            n_tds,
            TD_ACTIVE | TD_CERR3 | ls_bit,
            td_token(stat_pid, addr, 0, true, 0),
            0,
        );
        n_tds += 1;

        // Chain TDs
        for i in 0..(n_tds - 1) {
            let next_pa = self.pa(TD_POOL_OFF + (i + 1) * 32) | LINK_VF;
            self.mem.write(TD_POOL_OFF + i * 32, next_pa);
        }
        fence(Ordering::SeqCst);

        // Attach to CTL_QH
        self.mem.write(CTL_QH_OFF + 4, self.pa(TD_POOL_OFF));
        fence(Ordering::SeqCst);

        let mut ok = false;
        let stat_off = TD_POOL_OFF + stat_idx * 32;
        for _ in 0..500 {
            let cs: u32 = self.mem.read(stat_off + 4);
            if cs & TD_ACTIVE == 0 {
                ok = true;
                break;
            }
            // Also abort early if any TD stalled/errored
            let mut failed = false;
            for i in 0..n_tds {
                let c: u32 = self.mem.read(TD_POOL_OFF + i * 32 + 4);
                if c & TD_ACTIVE == 0 && (c & TD_ERR_MASK != 0) {
                    failed = true;
                    break;
                }
            }
            if failed {
                break;
            }
            crate::sched::sleep(Duration::from_millis(1));
        }

        self.mem.write(CTL_QH_OFF + 4, LINK_T);
        fence(Ordering::SeqCst);

        if !ok {
            return Err("control transfer failed or timed out");
        }
        let cs: u32 = self.mem.read(stat_off + 4);
        if cs & (TD_STALLED | TD_ERR_MASK) != 0 {
            return Err("control transfer error");
        }
        Ok(())
    }

    fn read_data(&self, len: usize, out: &mut [u8]) {
        for i in 0..len.min(out.len()) {
            let w: u32 = self.mem.read(DATA_BUF_OFF + (i & !3));
            out[i] = (w >> ((i & 3) * 8)) as u8;
        }
    }

    fn arm_hid(h: &mut UhciHid) {
        let td_pa = h.mem.pa(HID_TD_OFF).as_usize() as u32;
        let buf_pa = h.mem.pa(HID_BUF_OFF).as_usize() as u32;
        let len = h.mps.clamp(1, 64) as usize;
        let ls_bit = if h.ls { TD_LS } else { 0 };
        h.mem.write(HID_TD_OFF, LINK_T);
        h.mem.write(HID_TD_OFF + 4, TD_ACTIVE | TD_CERR3 | ls_bit | TD_SPD);
        h.mem.write(HID_TD_OFF + 8, td_token(PID_IN, h.addr, h.ep, h.toggle, len));
        h.mem.write(HID_TD_OFF + 12, buf_pa);
        h.mem.write(HID_QH_OFF + 4, td_pa);
        fence(Ordering::SeqCst);
    }

    fn reset_port(&self, port: usize) -> Option<bool> {
        let reg = self.io + if port == 0 { REG_PORTSC1 } else { REG_PORTSC2 };
        let v = inw(reg);
        if v & PORTSC_CCS == 0 {
            return None;
        }
        outw(reg, (v & !PORTSC_W1C) | PORTSC_PR);
        crate::sched::sleep(Duration::from_millis(50));
        let v = inw(reg);
        outw(reg, v & !(PORTSC_W1C | PORTSC_PR));
        crate::sched::sleep(Duration::from_millis(10));
        let v = inw(reg);
        outw(reg, (v & !PORTSC_W1C) | PORTSC_PE | PORTSC_W1C);
        crate::sched::sleep(Duration::from_millis(20));
        let v = inw(reg);
        if v & PORTSC_PE == 0 {
            return None;
        }
        Some((v & PORTSC_LSDA) != 0)
    }

    fn enumerate_port(&mut self, port: usize) -> Result<(), &'static str> {
        let Some(ls) = self.reset_port(port) else {
            return Ok(());
        };
        let mut dev_desc = [0u8; 18];
        self.control(0, 8, ls, [0x80, 6, 0, 1, 0, 0, 8, 0], true, 8)?;
        self.read_data(8, &mut dev_desc);
        let mps0 = (dev_desc[7] as u16).max(8);

        let addr = self.next_addr;
        self.next_addr = if self.next_addr >= 120 { 1 } else { self.next_addr + 1 };
        self.control(0, mps0, ls, [0x00, 5, addr, 0, 0, 0, 0, 0], false, 0)?;
        crate::sched::sleep(Duration::from_millis(5));

        self.control(addr, mps0, ls, [0x80, 6, 0, 1, 0, 0, 18, 0], true, 18)?;
        self.read_data(18, &mut dev_desc);
        let vid = u16::from_le_bytes([dev_desc[8], dev_desc[9]]) as u32;
        let pid = u16::from_le_bytes([dev_desc[10], dev_desc[11]]) as u32;

        let mut hdr = [0u8; 9];
        self.control(addr, mps0, ls, [0x80, 6, 0, 2, 0, 0, 9, 0], true, 9)?;
        self.read_data(9, &mut hdr);
        let total = u16::from_le_bytes([hdr[2], hdr[3]]).min(0x400) as usize;
        self.control(addr, mps0, ls, [0x80, 6, 0, 2, 0, 0, total as u8, (total >> 8) as u8], true, total)?;
        let mut cfg = [0u8; 0x400];
        self.read_data(total, &mut cfg);

        let (conf_val, ifaces) = usb_hid::parse_hid_interfaces(&cfg[..total]);
        if ifaces.is_empty() {
            return Ok(());
        }
        self.control(addr, mps0, ls, [0x00, 9, conf_val, 0, 0, 0, 0, 0], false, 0)?;

        for rif in &ifaces {
            let mut kbd = rif.sub == 1 && rif.proto == 1;
            let mut boot_ok = false;
            if kbd {
                boot_ok = self.control(addr, mps0, ls, [0x21, 0x0B, 0, 0, rif.iface_num, 0, 0, 0], false, 0).is_ok();
            }
            let rlen = rif.hid_len.min(0x400);
            let mut parsed = None;
            if rlen > 0 {
                if self.control(addr, mps0, ls, [0x81, 6, 0, 0x22, rif.iface_num, 0, rlen as u8, (rlen >> 8) as u8], true, rlen as usize).is_ok() {
                    let mut rep = alloc::vec![0u8; rlen as usize];
                    self.read_data(rlen as usize, &mut rep);
                    parsed = usb_hid::parse_report(&rep);
                }
            }
            if let Some(ref p) = parsed {
                if p.is_kbd {
                    kbd = true;
                }
            }
            let (fields, nfields, bits, has_rid, kbd_rid) = if kbd {
                let (has_rid, kbd_rid) = if !boot_ok {
                    parsed.as_ref().map_or((false, 0), |p| (p.has_rid, p.kbd_rid))
                } else {
                    (false, 0)
                };
                ([usb_hid::Field::default(); usb_hid::MAX_FIELDS], 0, 64, has_rid, kbd_rid)
            } else if let Some(p) = parsed {
                if p.nfields == 0 {
                    continue;
                }
                (p.fields, p.nfields, p.bits, p.has_rid, 0)
            } else {
                continue;
            };

            let Some(mem) = DmaBuf::new(HID_MEM_SIZE) else {
                continue;
            };
            let ep = rif.ep_addr & 0x0f;
            let mps = rif.mps.clamp(1, 64);
            let dev = HidDevice::new("uhci", vid, pid, kbd, kbd_rid, has_rid, fields, nfields, bits);
            let mut h = UhciHid {
                port,
                addr,
                ep,
                mps,
                ls,
                toggle: false,
                mem,
                dev,
            };
            Self::arm_hid(&mut h);
            self.hid.push(h);
        }
        self.rebuild_frame_list();
        self.known_ports |= 1 << port;
        Ok(())
    }

    fn poll(&mut self) {
        for idx in 0..self.hid.len() {
            let cs: u32 = self.hid[idx].mem.read(HID_TD_OFF + 4);
            if cs & TD_ACTIVE == 0 {
                if cs & TD_ERR_MASK == 0 {
                    let n_bytes = (self.hid[idx].mps as usize).clamp(1, 64);
                    let mut buf = [0u8; 64];
                    for i in 0..n_bytes {
                        let w: u32 = self.hid[idx].mem.read(HID_BUF_OFF + (i & !3));
                        buf[i] = (w >> ((i & 3) * 8)) as u8;
                    }
                    self.hid[idx].dev.decode(&buf[..n_bytes]);
                    self.hid[idx].toggle = !self.hid[idx].toggle;
                }
                Self::arm_hid(&mut self.hid[idx]);
            }
        }
        for port in 0..2 {
            let reg = self.io + if port == 0 { REG_PORTSC1 } else { REG_PORTSC2 };
            let v = inw(reg);
            if v & PORTSC_CSC != 0 {
                outw(reg, (v & !PORTSC_W1C) | PORTSC_CSC);
                if v & PORTSC_CCS == 0 {
                    self.known_ports &= !(1 << port);
                    let mut removed = false;
                    while let Some(k) = self.hid.iter().position(|h| h.port == port) {
                        let h = self.hid.swap_remove(k);
                        info!("uhci: port {} disconnected: input{} removed", port + 1, h.dev.id());
                        h.dev.free();
                        removed = true;
                    }
                    if removed {
                        self.rebuild_frame_list();
                    }
                } else if self.known_ports & (1 << port) == 0 {
                    crate::sched::sleep(Duration::from_millis(100));
                    if let Err(e) = self.enumerate_port(port) {
                        warn!("uhci: port {}: {}", port + 1, e);
                    }
                }
            }
        }
    }
}

fn uhci_watch() {
    loop {
        let any_hid = {
            let mut list = CONTROLLERS.lock();
            let mut has = false;
            for c in list.iter_mut() {
                c.poll();
                if !c.hid.is_empty() {
                    has = true;
                }
            }
            has
        };
        crate::sched::sleep(Duration::from_millis(if any_hid { 8 } else { 200 }));
    }
}

pub fn init() {
    let mut added = 0usize;
    for d in crate::drivers::pci::devices() {
        if d.class.0 >> 8 != CLASS_USB || d.class.0 & 0xff != PROG_IF_UHCI {
            continue;
        }
        if d.claim("uhci").is_err() {
            continue;
        }
        let Some(bar) = d.bar(4) else { continue };
        if bar.kind != crate::drivers::pci::BarKind::Io || !bar.assigned || bar.cpu == 0 {
            continue;
        }
        // Enable I/O space (bit 0) and Bus Master (bit 2).
        let cmd = d.read16(config::COMMAND);
        d.write16(config::COMMAND, cmd | 0x05);
        // Disable BIOS Legacy Support SMI/PS2 emulation (LEGSUP at 0xC0).
        d.write16(0xC0, 0x8F00);

        let Some(mem) = DmaBuf::new(CTRL_MEM_SIZE) else {
            continue;
        };
        let mut u = Uhci {
            io: bar.cpu as u16,
            mem,
            next_addr: 1,
            hid: Vec::new(),
            known_ports: 0,
        };
        if let Err(e) = u.reset() {
            warn!("uhci: pci {}: {}", d.address, e);
            continue;
        }
        for port in 0..2 {
            if let Err(e) = u.enumerate_port(port) {
                warn!("uhci: pci {} port {}: {}", d.address, port + 1, e);
            }
        }
        info!("uhci: pci {} io {:#x}: {} HID device(s)", d.address, u.io, u.hid.len());
        CONTROLLERS.lock().push(u);
        added += 1;
    }
    if added > 0 && !WATCH_ON.swap(true, Ordering::AcqRel) {
        if let Ok(h) = crate::sched::spawn("uhci-watch", uhci_watch) {
            core::mem::forget(h);
        }
    }
}
