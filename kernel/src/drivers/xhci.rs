//! xHCI (USB 3) host controller. Stage 3: port reset, Enable Slot, Address Device and a
//! control transfer that reads the device descriptor. Polling only; no interrupts yet.
//! The controller is halted again at the end.

use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::{info, warn};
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
const IR_ERSTSZ: usize = 0x08;
const IR_ERSTBA: usize = 0x10;
const IR_ERDP: usize = 0x18;

const CMD_RS: u32 = 1 << 0;
const CMD_HCRST: u32 = 1 << 1;
const STS_HCH: u32 = 1 << 0;
const STS_HSE: u32 = 1 << 2;
const STS_CNR: u32 = 1 << 11;
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PED: u32 = 1 << 1;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PRC: u32 = 1 << 21;
/// Bits that are cleared by writing 1: never write them back by accident.
const PORTSC_RW1C: u32 = PORTSC_PED | (0x7f << 17);
const ERDP_EHB: u64 = 1 << 3;

// TRB types and bits.
const TRB_SETUP: u32 = 2;
const TRB_DATA: u32 = 3;
const TRB_STATUS: u32 = 4;
const TRB_LINK: u32 = 6;
const TRB_ENABLE_SLOT: u32 = 9;
const TRB_ADDRESS_DEVICE: u32 = 11;
const TRB_NOOP_CMD: u32 = 23;
const EV_TRANSFER: u32 = 32;
const EV_CMD_COMPLETION: u32 = 33;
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
const DEV_MEM_SIZE: usize = 0x4000;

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

    /// Control transfer with an IN data stage on EP0; returns the completion code.
    fn control_in(&mut self, d: &mut Dev, setup: u64, len: u32) -> Result<u32, &'static str> {
        let data_pa = d.mem.pa(DATA_OFF).as_usize() as u64;
        ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, setup, 8, (TRB_SETUP << 10) | TRB_IDT | TRT_IN);
        ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, data_pa, len, (TRB_DATA << 10) | TRB_DIR_IN);
        ring_push(&mut d.mem, TR_OFF, &mut d.enq, &mut d.pcs, 0, 0, (TRB_STATUS << 10) | TRB_IOC);
        fence(Ordering::SeqCst);
        self.bar.write32(self.db + 4 * d.slot as usize, 1); // doorbell: EP0 (DCI 1)
        let (_, status, _) = self.wait_event(EV_TRANSFER)?;
        Ok(status >> 24)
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
        let code = self.control_in(&mut d, 0x0012_0000_0100_0680, 18)?;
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
        Ok(())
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
        x.stop();
    }
}
