//! xHCI (USB 3) host controller. Stage 2: DCBAA, command and event rings, run, and a
//! No-Op command by polling. No interrupts yet; the controller is halted again at the end.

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
const ERDP_EHB: u64 = 1 << 3;

// TRB types and bits.
const TRB_LINK: u32 = 6;
const TRB_NOOP_CMD: u32 = 23;
const EV_CMD_COMPLETION: u32 = 33;
const LINK_TC: u32 = 1 << 1;

// One DMA buffer holds every structure: DCBAA, command ring, event ring, ERST.
const RING_TRBS: usize = 16;
const DCBAA_OFF: usize = 0x0000;
const CMD_OFF: usize = 0x1000;
const EV_OFF: usize = 0x2000;
const ERST_OFF: usize = 0x3000;
const MEM_SIZE: usize = 0x4000;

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

struct Xhci {
    bar: MmioRegion,
    op: usize,
    rt: usize,
    db: usize,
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

    /// Writes a TRB; the control word (with the cycle bit) goes last.
    fn put(&mut self, off: usize, param: u64, status: u32, control: u32) {
        self.mem.write(off, param);
        self.mem.write(off + 8, status);
        fence(Ordering::SeqCst);
        self.mem.write(off + 12, control);
    }

    /// Programs DCBAA, command ring and event ring (controller halted).
    fn new(bar: MmioRegion, op: usize, slots: u32, scratch: u32) -> Result<Xhci, &'static str> {
        let rt = (bar.read32(CAP_RTSOFF) & !0x1f) as usize;
        let db = (bar.read32(CAP_DBOFF) & !0x3) as usize;
        let mem = DmaBuf::new(MEM_SIZE).ok_or("out of DMA memory")?;
        let mut x = Xhci {
            bar,
            op,
            rt,
            db,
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
        // Command ring: the last TRB links back to the start.
        let cmd_pa = x.pa(CMD_OFF);
        x.put(CMD_OFF + (RING_TRBS - 1) * 16, cmd_pa, 0, (TRB_LINK << 10) | LINK_TC);
        x.write64(op + OP_CRCR, cmd_pa | 1);
        // Event ring: one segment described by a one-entry ERST.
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

    /// Queues one command TRB and waits (polling) for its completion event.
    /// Returns (completion code, slot id); code 1 is success.
    fn command(&mut self, param: u64, status: u32, control: u32) -> Result<(u32, u32), &'static str> {
        let off = CMD_OFF + self.cmd_enq * 16;
        let pcs = self.cmd_pcs;
        self.put(off, param, status, control | pcs);
        self.cmd_enq += 1;
        if self.cmd_enq == RING_TRBS - 1 {
            // Hand the link TRB over with the current cycle and wrap.
            let cmd_pa = self.pa(CMD_OFF);
            self.put(CMD_OFF + (RING_TRBS - 1) * 16, cmd_pa, 0, (TRB_LINK << 10) | LINK_TC | pcs);
            self.cmd_enq = 0;
            self.cmd_pcs ^= 1;
        }
        fence(Ordering::SeqCst);
        self.bar.write32(self.db, 0);
        for _ in 0..1000 {
            while let Some((_, status, control)) = self.next_event() {
                if (control >> 10) & 0x3f == EV_CMD_COMPLETION {
                    return Ok((status >> 24, control >> 24));
                }
            }
            crate::sched::sleep(Duration::from_millis(1));
        }
        Err("command timed out")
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
            if hcc1 & (1 << 2) != 0 { 64 } else { 32 }
        );
        match reset(&bar, op) {
            Ok(()) => info!("xhci: reset ok, page size {:#x}", bar.read32(op + OP_PAGESIZE) << 12),
            Err(e) => {
                warn!("xhci: pci {}: {}", d.address, e);
                continue;
            }
        }
        // The reset cleared the registers, so the rings are programmed after it.
        let mut x = match Xhci::new(bar, op, slots, scratch) {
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
        if x.bar.read32(op + OP_USBSTS) & STS_HSE != 0 {
            warn!("xhci: host system error flagged");
        }
        for n in 0..ports {
            let sc = x.bar.read32(op + OP_PORTS + n * 0x10);
            if sc & PORTSC_CCS != 0 {
                info!("xhci: port {} connected, portsc {:#010x}, speed id {}", n + 1, sc, (sc >> 10) & 0xf);
            }
        }
        x.stop();
    }
}
