//! xHCI (USB 3) host controller. Stage 1: find, reset, report ports.
//! No rings and no interrupts yet; the controller is left halted.

use crate::mm::mmio::MmioRegion;
use crate::{info, warn};
use core::time::Duration;

const CLASS_USB: u32 = 0x0C03; // class << 8 | subclass
const PROG_IF_XHCI: u32 = 0x30;

// Capability registers (offsets from BAR0).
const CAP_HCSPARAMS1: usize = 0x04;
const CAP_HCSPARAMS2: usize = 0x08;
const CAP_HCCPARAMS1: usize = 0x10;
// Operational registers (offsets from CAPLENGTH).
const OP_USBCMD: usize = 0x00;
const OP_USBSTS: usize = 0x04;
const OP_PAGESIZE: usize = 0x08;
const OP_PORTS: usize = 0x400;

const CMD_RS: u32 = 1 << 0;
const CMD_HCRST: u32 = 1 << 1;
const STS_HCH: u32 = 1 << 0;
const STS_CNR: u32 = 1 << 11;
const PORTSC_CCS: u32 = 1 << 0;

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

/// Halts the controller and resets it (xHCI 4.2).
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
        for n in 0..ports {
            let sc = bar.read32(op + OP_PORTS + n * 0x10);
            if sc & PORTSC_CCS != 0 {
                info!("xhci: port {} connected, portsc {:#010x}, speed id {}", n + 1, sc, (sc >> 10) & 0xf);
            }
        }
    }
}
