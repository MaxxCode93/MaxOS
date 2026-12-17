//! EHCI (USB 2.0) host controller driver.
//!
//! Performs BIOS handoff (`USBLEGSUP`), delegates Low-Speed and Full-Speed ports to
//! companion UHCI/OHCI controllers (`PORT_OWNER`), and enumerates High-Speed HID
//! devices (keyboards, mice, wireless dongles) via EHCI async/periodic schedules.

use crate::drivers::usb_hid::{self, HidDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::{info, warn};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, Ordering, fence};
use core::time::Duration;

const CLASS_USB: u32 = 0x0C03;
const PROG_IF_EHCI: u32 = 0x20;

// Capability registers
const CAP_HCSPARAMS: usize = 0x04;
const CAP_HCCPARAMS: usize = 0x08;

// Operational registers (offset from CAPLENGTH)
const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_USBINTR: usize = 0x08;
const OP_CTRLDSSEGMENT: usize = 0x10;
const OP_PERIODICLISTBASE: usize = 0x14;
const OP_ASYNCLISTADDR: usize = 0x18;
const OP_CONFIGFLAG: usize = 0x40;
const OP_PORTSC: usize = 0x44;

const CMD_RS: u32 = 1 << 0;
const CMD_HCRESET: u32 = 1 << 1;
const CMD_PSE: u32 = 1 << 4;
const CMD_ASE: u32 = 1 << 5;

const STS_HCH: u32 = 1 << 12;

const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_CSC: u32 = 1 << 1;
const PORTSC_PE: u32 = 1 << 2;
const PORTSC_PEC: u32 = 1 << 3;
const PORTSC_OCC: u32 = 1 << 5;
const PORTSC_PR: u32 = 1 << 8;
const PORTSC_LS_MASK: u32 = 3 << 10;
const PORTSC_LS_K: u32 = 1 << 10;
const PORTSC_PP: u32 = 1 << 12;
const PORTSC_OWNER: u32 = 1 << 13;
const PORTSC_W1C: u32 = PORTSC_CSC | PORTSC_PEC | PORTSC_OCC;

// QH & qTD constants
const QH_TYP_QH: u32 = 1 << 1;
const QTD_TERMINATE: u32 = 1;
const QTD_ACTIVE: u32 = 1 << 7;
const QTD_HALTED: u32 = 1 << 6;
const QTD_PID_OUT: u32 = 0 << 8;
const QTD_PID_IN: u32 = 1 << 8;
const QTD_PID_SETUP: u32 = 2 << 8;
const QTD_CERR3: u32 = 3 << 10;
const QTD_TOGGLE: u32 = 1 << 31;

// DMA layout for controller (2 pages = 0x2000)
const FL_OFF: usize = 0x0000; // 1024 * 4 = 4096 bytes
const ASYNC_QH_OFF: usize = 0x1000; // 64 bytes
const CTL_QH_OFF: usize = 0x1040; // 64 bytes
const QTD_SETUP_OFF: usize = 0x1080; // 32 bytes
const QTD_DATA_OFF: usize = 0x10A0; // 32 bytes
const QTD_STAT_OFF: usize = 0x10C0; // 32 bytes
const SETUP_BUF_OFF: usize = 0x1100; // 8 bytes
const DATA_BUF_OFF: usize = 0x1200; // up to 1024 bytes
const CTRL_MEM_SIZE: usize = 0x2000;

// Per-HID-endpoint DMA layout (1 page = 0x1000)
const HID_QH_OFF: usize = 0x0000;
const HID_QTD_OFF: usize = 0x0040;
const HID_BUF_OFF: usize = 0x0100;
const HID_MEM_SIZE: usize = 0x1000;

struct EhciHid {
    port: usize,
    addr: u8,
    ep: u8,
    mps: u32,
    toggle: bool,
    mem: DmaBuf,
    dev: HidDevice,
}

struct Ehci {
    bar: MmioRegion,
    op: usize,
    n_ports: usize,
    mem: DmaBuf,
    next_addr: u8,
    hid: Vec<EhciHid>,
    hs_ports: u32,
}

static CONTROLLERS: crate::sync::SpinLock<Vec<Ehci>> = crate::sync::SpinLock::new(Vec::new());
static WATCH_ON: AtomicBool = AtomicBool::new(false);

fn wait(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..500 {
        if done() {
            return true;
        }
        crate::sched::sleep(Duration::from_millis(1));
    }
    done()
}

fn take_from_firmware(bar: &MmioRegion, d: &crate::drivers::pci::PciDevice, hcc: u32) {
    let mut eecp = ((hcc >> 8) & 0xff) as u16;
    for _ in 0..16 {
        if eecp < 0x40 {
            return;
        }
        let cap = d.read32(eecp);
        if (cap & 0xff) == 1 {
            if cap & (1 << 16) != 0 {
                d.write32(eecp, cap | (1 << 24));
                if !wait(|| d.read32(eecp) & (1 << 16) == 0) {
                    warn!("ehci: pci {}: BIOS did not release controller", d.address);
                }
            }
            let ctl = d.read32(eecp + 4);
            d.write32(eecp + 4, ctl & !(1 | (1 << 4) | (7 << 13)));
            let _ = bar;
            return;
        }
        eecp = ((cap >> 8) & 0xff) as u16;
    }
}

fn write_qtd(mem: &mut DmaBuf, off: usize, next: u32, token: u32, buf_pa: u32) {
    mem.write(off, next);
    mem.write(off + 4, 1u32); // alt next = terminate
    mem.write(off + 8, token);
    mem.write(off + 12, buf_pa);
    for i in 1..5 {
        mem.write(off + 12 + i * 4, 0u32);
    }
}

impl Ehci {
    fn pa(&self, off: usize) -> u32 {
        self.mem.pa(off).as_usize() as u32
    }

    fn reset(&self) -> Result<(), &'static str> {
        let cmd = self.bar.read32(self.op + OP_USBCMD);
        if cmd & CMD_RS != 0 {
            self.bar.write32(self.op + OP_USBCMD, cmd & !CMD_RS);
            if !wait(|| self.bar.read32(self.op + OP_USBSTS) & STS_HCH != 0) {
                return Err("did not halt");
            }
        }
        self.bar.write32(self.op + OP_USBCMD, CMD_HCRESET);
        if !wait(|| self.bar.read32(self.op + OP_USBCMD) & CMD_HCRESET == 0) {
            return Err("reset timed out");
        }
        Ok(())
    }

    fn setup_schedules(&mut self) {
        self.bar.write32(self.op + OP_USBINTR, 0);
        self.bar.write32(self.op + OP_CTRLDSSEGMENT, 0);

        // Periodic frame list: initially all terminated.
        for i in 0..1024 {
            self.mem.write(FL_OFF + i * 4, QTD_TERMINATE);
        }
        self.bar.write32(self.op + OP_PERIODICLISTBASE, self.pa(FL_OFF));

        // Async reclamation head QH (points to itself, H=1, Halted).
        let async_pa = self.pa(ASYNC_QH_OFF);
        self.mem.write(ASYNC_QH_OFF, async_pa | QH_TYP_QH);
        self.mem.write(ASYNC_QH_OFF + 4, 1u32 << 15); // H = 1
        self.mem.write(ASYNC_QH_OFF + 8, 0u32);
        self.mem.write(ASYNC_QH_OFF + 12, 0u32);
        self.mem.write(ASYNC_QH_OFF + 16, QTD_TERMINATE);
        self.mem.write(ASYNC_QH_OFF + 20, QTD_TERMINATE);
        self.mem.write(ASYNC_QH_OFF + 24, QTD_HALTED);
        self.bar.write32(self.op + OP_ASYNCLISTADDR, async_pa);

        // Start controller with periodic & async schedules enabled.
        self.bar.write32(self.op + OP_USBCMD, (8 << 16) | CMD_PSE | CMD_ASE | CMD_RS);
        self.bar.write32(self.op + OP_CONFIGFLAG, 1);
    }

    fn control(&mut self, addr: u8, mps: u16, setup: [u8; 8], data_in: bool, len: u16) -> Result<(), &'static str> {
        // Write setup packet
        let s0 = u32::from_le_bytes([setup[0], setup[1], setup[2], setup[3]]);
        let s1 = u32::from_le_bytes([setup[4], setup[5], setup[6], setup[7]]);
        self.mem.write(SETUP_BUF_OFF, s0);
        self.mem.write(SETUP_BUF_OFF + 4, s1);

        let setup_pa = self.pa(QTD_SETUP_OFF);
        let data_pa = self.pa(QTD_DATA_OFF);
        let stat_pa = self.pa(QTD_STAT_OFF);
        let setup_buf_pa = self.pa(SETUP_BUF_OFF);
        let data_buf_pa = self.pa(DATA_BUF_OFF);

        let setup_next = if len > 0 { data_pa } else { stat_pa };
        write_qtd(
            &mut self.mem,
            QTD_SETUP_OFF,
            setup_next,
            (8 << 16) | QTD_CERR3 | QTD_PID_SETUP | QTD_ACTIVE,
            setup_buf_pa,
        );

        if len > 0 {
            let pid = if data_in { QTD_PID_IN } else { QTD_PID_OUT };
            write_qtd(
                &mut self.mem,
                QTD_DATA_OFF,
                stat_pa,
                QTD_TOGGLE | ((len as u32) << 16) | QTD_CERR3 | pid | QTD_ACTIVE,
                data_buf_pa,
            );
        }

        let stat_pid = if len > 0 && data_in { QTD_PID_OUT } else { QTD_PID_IN };
        write_qtd(
            &mut self.mem,
            QTD_STAT_OFF,
            QTD_TERMINATE,
            QTD_TOGGLE | QTD_CERR3 | stat_pid | QTD_ACTIVE,
            0,
        );

        // Program CTL_QH (High-Speed: eps = 2)
        let async_pa = self.pa(ASYNC_QH_OFF);
        let ctl_pa = self.pa(CTL_QH_OFF);
        self.mem.write(CTL_QH_OFF, async_pa | QH_TYP_QH);
        self.mem.write(
            CTL_QH_OFF + 4,
            (addr as u32) | (2 << 12) | (1 << 14) | ((mps as u32) << 16),
        );
        self.mem.write(CTL_QH_OFF + 8, 1u32 << 30); // mult = 1
        self.mem.write(CTL_QH_OFF + 12, 0u32);
        self.mem.write(CTL_QH_OFF + 16, setup_pa);
        self.mem.write(CTL_QH_OFF + 20, QTD_TERMINATE);
        self.mem.write(CTL_QH_OFF + 24, 0u32);
        fence(Ordering::SeqCst);

        // Insert into async ring
        self.mem.write(ASYNC_QH_OFF, ctl_pa | QH_TYP_QH);
        fence(Ordering::SeqCst);

        let ok = wait(|| {
            let tok: u32 = self.mem.read(QTD_STAT_OFF + 8);
            tok & QTD_ACTIVE == 0
        });

        // Unlink CTL_QH
        self.mem.write(ASYNC_QH_OFF, async_pa | QH_TYP_QH);
        fence(Ordering::SeqCst);

        if !ok {
            return Err("control transfer timed out");
        }
        let tok: u32 = self.mem.read(QTD_STAT_OFF + 8);
        if tok & QTD_HALTED != 0 {
            return Err("control transfer halted");
        }
        Ok(())
    }

    fn read_data(&self, len: usize, out: &mut [u8]) {
        for i in 0..len.min(out.len()) {
            let w: u32 = self.mem.read(DATA_BUF_OFF + (i & !3));
            out[i] = (w >> ((i & 3) * 8)) as u8;
        }
    }

    fn rebuild_periodic(&mut self) {
        let mut head = QTD_TERMINATE;
        for h in self.hid.iter_mut().rev() {
            let qh_pa = h.mem.pa(HID_QH_OFF).as_usize() as u32;
            h.mem.write(HID_QH_OFF, head);
            head = qh_pa | QH_TYP_QH;
        }
        fence(Ordering::SeqCst);
        for i in 0..1024 {
            if i % 8 == 0 {
                self.mem.write(FL_OFF + i * 4, head);
            } else {
                self.mem.write(FL_OFF + i * 4, QTD_TERMINATE);
            }
        }
        fence(Ordering::SeqCst);
    }

    fn arm_hid(h: &mut EhciHid) {
        let qtd_pa = h.mem.pa(HID_QTD_OFF).as_usize() as u32;
        let buf_pa = h.mem.pa(HID_BUF_OFF).as_usize() as u32;
        let len = h.mps.clamp(1, 64);
        let tog = if h.toggle { QTD_TOGGLE } else { 0 };
        write_qtd(
            &mut h.mem,
            HID_QTD_OFF,
            QTD_TERMINATE,
            tog | (len << 16) | QTD_CERR3 | QTD_PID_IN | QTD_ACTIVE,
            buf_pa,
        );
        h.mem.write(HID_QH_OFF + 16, qtd_pa);
        h.mem.write(HID_QH_OFF + 20, QTD_TERMINATE);
        h.mem.write(HID_QH_OFF + 24, 0u32);
        fence(Ordering::SeqCst);
    }

    fn enumerate_hs(&mut self, port: usize) -> Result<(), &'static str> {
        let mut dev_desc = [0u8; 18];
        self.control(0, 64, [0x80, 6, 0, 1, 0, 0, 8, 0], true, 8)?;
        self.read_data(8, &mut dev_desc);
        let mps0 = (dev_desc[7] as u16).max(8);

        let addr = self.next_addr;
        self.next_addr = if self.next_addr >= 120 { 1 } else { self.next_addr + 1 };
        self.control(0, mps0, [0x00, 5, addr, 0, 0, 0, 0, 0], false, 0)?;
        crate::sched::sleep(Duration::from_millis(5));

        self.control(addr, mps0, [0x80, 6, 0, 1, 0, 0, 18, 0], true, 18)?;
        self.read_data(18, &mut dev_desc);
        let vid = u16::from_le_bytes([dev_desc[8], dev_desc[9]]) as u32;
        let pid = u16::from_le_bytes([dev_desc[10], dev_desc[11]]) as u32;

        let mut hdr = [0u8; 9];
        self.control(addr, mps0, [0x80, 6, 0, 2, 0, 0, 9, 0], true, 9)?;
        self.read_data(9, &mut hdr);
        let total = u16::from_le_bytes([hdr[2], hdr[3]]).min(0x400);
        self.control(addr, mps0, [0x80, 6, 0, 2, 0, 0, total as u8, (total >> 8) as u8], true, total)?;
        let mut cfg = [0u8; 0x400];
        self.read_data(total as usize, &mut cfg);

        let (conf_val, ifaces) = usb_hid::parse_hid_interfaces(&cfg[..total as usize]);
        if ifaces.is_empty() {
            return Ok(());
        }
        self.control(addr, mps0, [0x00, 9, conf_val, 0, 0, 0, 0, 0], false, 0)?;

        for rif in &ifaces {
            let mut kbd = rif.sub == 1 && rif.proto == 1;
            let mut boot_ok = false;
            if kbd {
                boot_ok = self.control(addr, mps0, [0x21, 0x0B, 0, 0, rif.iface_num, 0, 0, 0], false, 0).is_ok();
            }
            let rlen = rif.hid_len.min(0x400) as u16;
            let mut parsed = None;
            if rlen > 0 {
                if self.control(addr, mps0, [0x81, 6, 0, 0x22, rif.iface_num, 0, rlen as u8, (rlen >> 8) as u8], true, rlen).is_ok() {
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
            let ep_num = (rif.ep_addr & 0x0f) as u32;
            let mps = rif.mps.clamp(1, 64);
            mem.write(HID_QH_OFF, QTD_TERMINATE);
            mem.write(HID_QH_OFF + 4, (addr as u32) | (ep_num << 8) | (2 << 12) | (mps << 16));
            mem.write(HID_QH_OFF + 8, (1u32 << 30) | 0x01); // mult=1, smask=bit0
            mem.write(HID_QH_OFF + 12, 0u32);

            let dev = HidDevice::new("ehci", vid, pid, kbd, kbd_rid, has_rid, fields, nfields, bits);
            let mut h = EhciHid {
                port,
                addr,
                ep: ep_num as u8,
                mps,
                toggle: false,
                mem,
                dev,
            };
            Self::arm_hid(&mut h);
            self.hid.push(h);
        }
        self.rebuild_periodic();
        Ok(())
    }

    fn probe_port(&mut self, port: usize) {
        let reg = self.op + OP_PORTSC + port * 4;
        let v = self.bar.read32(reg);
        if v & PORTSC_W1C != 0 {
            self.bar.write32(reg, (v & !PORTSC_W1C) | (v & PORTSC_W1C));
        }
        if v & PORTSC_CCS == 0 {
            return;
        }
        if v & PORTSC_LS_MASK == PORTSC_LS_K {
            info!("ehci: port {} low-speed -> handing to companion", port + 1);
            self.bar.write32(reg, (v & !PORTSC_W1C) | PORTSC_OWNER);
            return;
        }
        self.bar.write32(reg, (v & !(PORTSC_W1C | PORTSC_PE)) | PORTSC_PR);
        crate::sched::sleep(Duration::from_millis(50));
        let v = self.bar.read32(reg);
        self.bar.write32(reg, v & !(PORTSC_W1C | PORTSC_PR));
        let _ = wait(|| self.bar.read32(reg) & PORTSC_PR == 0);
        crate::sched::sleep(Duration::from_millis(10));
        let v = self.bar.read32(reg);
        if v & PORTSC_PE == 0 {
            info!("ehci: port {} full/low-speed -> handing to companion", port + 1);
            self.bar.write32(reg, (v & !PORTSC_W1C) | PORTSC_OWNER);
            return;
        }
        info!("ehci: port {} high-speed enabled", port + 1);
        self.hs_ports |= 1 << port;
        if let Err(e) = self.enumerate_hs(port) {
            warn!("ehci: port {}: {}", port + 1, e);
        }
    }

    fn poll(&mut self) {
        for idx in 0..self.hid.len() {
            let tok: u32 = self.hid[idx].mem.read(HID_QTD_OFF + 8);
            if tok & QTD_ACTIVE == 0 {
                if tok & QTD_HALTED == 0 {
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
        for p in 0..self.n_ports {
            let reg = self.op + OP_PORTSC + p * 4;
            let v = self.bar.read32(reg);
            if v & PORTSC_OWNER != 0 {
                continue;
            }
            if v & PORTSC_CSC != 0 {
                self.bar.write32(reg, (v & !PORTSC_W1C) | PORTSC_CSC);
                if v & PORTSC_CCS == 0 {
                    self.hs_ports &= !(1 << p);
                    let mut removed = false;
                    while let Some(k) = self.hid.iter().position(|h| h.port == p) {
                        let h = self.hid.swap_remove(k);
                        info!("ehci: port {} disconnected: input{} removed", p + 1, h.dev.id());
                        h.dev.free();
                        removed = true;
                    }
                    if removed {
                        self.rebuild_periodic();
                    }
                } else if self.hs_ports & (1 << p) == 0 {
                    crate::sched::sleep(Duration::from_millis(100));
                    self.probe_port(p);
                }
            }
        }
    }
}

fn ehci_watch() {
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
        if d.class.0 >> 8 != CLASS_USB || d.class.0 & 0xff != PROG_IF_EHCI {
            continue;
        }
        if d.claim("ehci").is_err() || d.enable().is_err() {
            continue;
        }
        let Ok(bar) = d.map_bar(0) else { continue };
        let caplen = (bar.read32(0) & 0xff) as usize;
        let hcs = bar.read32(CAP_HCSPARAMS);
        let hcc = bar.read32(CAP_HCCPARAMS);
        let n_ports = (hcs & 0xf) as usize;
        if caplen < 0x10 || n_ports == 0 || caplen + OP_PORTSC + n_ports * 4 > bar.len() {
            continue;
        }
        take_from_firmware(&bar, d, hcc);
        let Some(mem) = DmaBuf::new(CTRL_MEM_SIZE) else {
            continue;
        };
        let mut e = Ehci {
            bar,
            op: caplen,
            n_ports,
            mem,
            next_addr: 1,
            hid: Vec::new(),
            hs_ports: 0,
        };
        if let Err(err) = e.reset() {
            warn!("ehci: pci {}: {}", d.address, err);
            continue;
        }
        e.setup_schedules();
        for p in 0..n_ports {
            let reg = e.op + OP_PORTSC + p * 4;
            let v = e.bar.read32(reg);
            if v & PORTSC_PP == 0 {
                e.bar.write32(reg, (v & !PORTSC_W1C) | PORTSC_PP);
            }
        }
        crate::sched::sleep(Duration::from_millis(100));
        for p in 0..n_ports {
            e.probe_port(p);
        }
        info!("ehci: pci {}: {} ports, {} HS HID device(s)", d.address, n_ports, e.hid.len());
        CONTROLLERS.lock().push(e);
        added += 1;
    }
    if added > 0 && !WATCH_ON.swap(true, Ordering::AcqRel) {
        if let Ok(h) = crate::sched::spawn("ehci-watch", ehci_watch) {
            core::mem::forget(h);
        }
    }
}
