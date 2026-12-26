//! AHCI (SATA) host controller, polling, one command slot, 48-bit LBA, 512-byte sectors.
//!
//! Every SATA disk found (`DET == 3`, signature `0x101`) is identified and registered as an
//! `sdX` [`BlockDevice`]. Interrupts stay disabled: commands are issued on slot 0 and
//! completion is polled (yielding the CPU between polls). One command at a time per disk.

use alloc::string::String;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;

use crate::drivers::block::{self, BlockDevice, BlockError};
use crate::drivers::pci;
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::time::Instant;
use crate::{info, warn};

/// `class << 8 | subclass` of a SATA controller in AHCI mode (prog_if is ignored).
const CLASS_SATA: u32 = 0x0106;

const HBA_CAP: usize = 0x00;
const HBA_GHC: usize = 0x04;
const HBA_PI: usize = 0x0c;
const HBA_VS: usize = 0x10;
const GHC_AE: u32 = 1 << 31;
const CAP_S64A: u32 = 1 << 31;

const PORT_BASE: usize = 0x100;
const PORT_STRIDE: usize = 0x80;

const P_CLB: usize = 0x00;
const P_CLBU: usize = 0x04;
const P_FB: usize = 0x08;
const P_FBU: usize = 0x0c;
const P_IS: usize = 0x10;
const P_IE: usize = 0x14;
const P_CMD: usize = 0x18;
const P_TFD: usize = 0x20;
const P_SIG: usize = 0x24;
const P_SSTS: usize = 0x28;
const P_SERR: usize = 0x30;
const P_CI: usize = 0x38;

const CMD_ST: u32 = 1 << 0;
const CMD_FRE: u32 = 1 << 4;
const CMD_FR: u32 = 1 << 14;
const CMD_CR: u32 = 1 << 15;
const TFD_BSY: u32 = 0x80;
const TFD_DRQ: u32 = 0x08;
const TFD_ERR: u32 = 0x01;
const TFD_DF: u32 = 0x20;
const IS_TFES: u32 = 1 << 30;

const SIG_SATA: u32 = 0x0000_0101;

const ATA_READ_EXT: u8 = 0x25;
const ATA_WRITE_EXT: u8 = 0x35;
const ATA_FLUSH_EXT: u8 = 0xea;
const ATA_IDENTIFY: u8 = 0xec;

const SECTOR: usize = 512;
/// Sectors per command (bounce buffer size = 256 KiB).
const MAX_SECT: usize = 512;

// Layout of a port's DMA area: command list (1 KiB, slot 0 used), received FIS (256 B),
// command table (CFIS + PRDT), then the bounce buffer.
const CLB_OFF: usize = 0x000;
const FIS_OFF: usize = 0x400;
const CT_OFF: usize = 0x500;
const PRDT_OFF: usize = 0x80;
const DATA_OFF: usize = 0x1000;

/// Polls `f` until it returns true or `ms` milliseconds pass.
fn wait(mut f: impl FnMut() -> bool, ms: u64) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        crate::sched::yield_now();
    }
}

struct Port {
    r: MmioRegion,
    dma: DmaBuf,
}

impl Port {
    fn stop(&self) -> bool {
        let cmd = self.r.read32(P_CMD);
        self.r.write32(P_CMD, cmd & !(CMD_ST | CMD_FRE));
        wait(|| self.r.read32(P_CMD) & (CMD_CR | CMD_FR) == 0, 500)
    }

    fn start(&self) -> bool {
        if !wait(|| self.r.read32(P_TFD) & (TFD_BSY | TFD_DRQ) == 0, 1000) {
            return false;
        }
        self.r.write32(P_SERR, !0);
        self.r.write32(P_IS, !0);
        self.r.write32(P_CMD, self.r.read32(P_CMD) | CMD_FRE);
        self.r.write32(P_CMD, self.r.read32(P_CMD) | CMD_ST);
        true
    }

    fn recover(&self) {
        self.stop();
        self.start();
    }

    /// Issues one command on slot 0 and polls for completion. `bytes` is the data transfer
    /// length through the bounce buffer (0 for none).
    fn issue(
        &self,
        cmd: u8,
        lba: u64,
        count: u16,
        bytes: usize,
        write: bool,
    ) -> Result<(), BlockError> {
        let ct = CT_OFF;
        self.dma.write_bytes(ct, &[0u8; PRDT_OFF + 16]);
        let fis: [u8; 16] = [
            0x27,
            0x80,
            cmd,
            0,
            lba as u8,
            (lba >> 8) as u8,
            (lba >> 16) as u8,
            0x40,
            (lba >> 24) as u8,
            (lba >> 32) as u8,
            (lba >> 40) as u8,
            0,
            count as u8,
            (count >> 8) as u8,
            0,
            0,
        ];
        self.dma.write_bytes(ct, &fis);
        let prdtl: u32 = if bytes > 0 { 1 } else { 0 };
        if bytes > 0 {
            let data = self.dma.pa(DATA_OFF).as_usize() as u64;
            self.dma.write::<u32>(ct + PRDT_OFF, data as u32);
            self.dma.write::<u32>(ct + PRDT_OFF + 4, (data >> 32) as u32);
            self.dma.write::<u32>(ct + PRDT_OFF + 12, (bytes - 1) as u32);
        }
        let ctba = self.dma.pa(ct).as_usize() as u64;
        self.dma
            .write::<u32>(CLB_OFF, 5 | ((write as u32) << 6) | (prdtl << 16));
        self.dma.write::<u32>(CLB_OFF + 4, 0);
        self.dma.write::<u32>(CLB_OFF + 8, ctba as u32);
        self.dma.write::<u32>(CLB_OFF + 12, (ctba >> 32) as u32);

        self.r.write32(P_IS, !0);
        self.r.write32(P_CI, 1);
        let done = wait(
            || self.r.read32(P_CI) & 1 == 0 || self.r.read32(P_IS) & IS_TFES != 0,
            5000,
        );
        let bad = self.r.read32(P_IS) & IS_TFES != 0
            || self.r.read32(P_TFD) & (TFD_ERR | TFD_DF) != 0;
        if !done || bad {
            warn!(
                "ahci: command {:#x} lba {} failed (done {}, tfd {:#x}, is {:#x})",
                cmd,
                lba,
                done,
                self.r.read32(P_TFD),
                self.r.read32(P_IS)
            );
            self.recover();
            return Err(BlockError::Io);
        }
        Ok(())
    }
}

struct Guard<'a>(&'a AtomicBool);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct AhciDisk {
    model: String,
    name: String,
    port: Port,
    sectors: u64,
    busy: AtomicBool,
}

impl AhciDisk {
    fn lock(&self) -> Guard<'_> {
        while self
            .busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            crate::sched::yield_now();
        }
        Guard(&self.busy)
    }
}

impl BlockDevice for AhciDisk {
    fn model(&self) -> &str {
        &self.model
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn block_size(&self) -> usize {
        SECTOR
    }

    fn num_blocks(&self) -> u64 {
        self.sectors
    }

    fn read_only(&self) -> bool {
        false
    }

    fn read_blocks(&self, lba: u64, buf: &mut [u8]) -> Result<(), BlockError> {
        let n = block::check_range(self, lba, buf.len())? as usize;
        let _g = self.lock();
        let mut done = 0usize;
        while done < n {
            let c = core::cmp::min(n - done, MAX_SECT);
            self.port
                .issue(ATA_READ_EXT, lba + done as u64, c as u16, c * SECTOR, false)?;
            self.port
                .dma
                .read_bytes(DATA_OFF, &mut buf[done * SECTOR..(done + c) * SECTOR]);
            done += c;
        }
        Ok(())
    }

    fn write_blocks(&self, lba: u64, buf: &[u8]) -> Result<(), BlockError> {
        let n = block::check_range(self, lba, buf.len())? as usize;
        let _g = self.lock();
        let mut done = 0usize;
        while done < n {
            let c = core::cmp::min(n - done, MAX_SECT);
            self.port
                .dma
                .write_bytes(DATA_OFF, &buf[done * SECTOR..(done + c) * SECTOR]);
            self.port
                .issue(ATA_WRITE_EXT, lba + done as u64, c as u16, c * SECTOR, true)?;
            done += c;
        }
        Ok(())
    }

    fn flush(&self) -> Result<(), BlockError> {
        let _g = self.lock();
        self.port.issue(ATA_FLUSH_EXT, 0, 0, 0, false)
    }
}

fn next_name() -> String {
    let n = block::devices()
        .iter()
        .filter(|d| d.name().starts_with("sd"))
        .count();
    alloc::format!("sd{}", (b'a' + (n % 26) as u8) as char)
}

fn probe_port(abar: MmioRegion, n: usize, s64: bool) {
    let off = PORT_BASE + n * PORT_STRIDE;
    if off + PORT_STRIDE > abar.len() {
        return;
    }
    let r = abar.subregion(off, PORT_STRIDE);
    let det = r.read32(P_SSTS) & 0xf;
    let sig = r.read32(P_SIG);
    info!("ahci: port {} det {} sig {:#010x}", n, det, sig);
    if det != 3 || sig != SIG_SATA {
        return;
    }
    let Some(dma) = DmaBuf::new(DATA_OFF + MAX_SECT * SECTOR) else {
        warn!("ahci: port {}: no memory for DMA area", n);
        return;
    };
    let top = dma.pa(dma.len()).as_usize() as u64;
    if !s64 && top > u32::MAX as u64 {
        warn!("ahci: port {}: DMA area above 4 GiB on a 32-bit controller", n);
        return;
    }
    let port = Port { r, dma };
    if !port.stop() {
        warn!("ahci: port {}: engine did not stop", n);
        return;
    }
    let clb = port.dma.pa(CLB_OFF).as_usize() as u64;
    let fb = port.dma.pa(FIS_OFF).as_usize() as u64;
    r.write32(P_CLB, clb as u32);
    r.write32(P_CLBU, (clb >> 32) as u32);
    r.write32(P_FB, fb as u32);
    r.write32(P_FBU, (fb >> 32) as u32);
    r.write32(P_IE, 0);
    if !port.start() {
        warn!("ahci: port {}: device busy, cannot start", n);
        return;
    }
    if port.issue(ATA_IDENTIFY, 0, 0, SECTOR, false).is_err() {
        warn!("ahci: port {}: IDENTIFY failed", n);
        return;
    }
    let mut id = [0u8; SECTOR];
    port.dma.read_bytes(DATA_OFF, &mut id);
    let w = |i: usize| u16::from_le_bytes([id[2 * i], id[2 * i + 1]]) as u64;
    if w(83) & (1 << 10) == 0 {
        warn!("ahci: port {}: no 48-bit LBA support, ignored", n);
        return;
    }
    let sectors = w(100) | (w(101) << 16) | (w(102) << 32) | (w(103) << 48);
    let w106 = w(106);
    if w106 & 0xc000 == 0x4000 && w106 & (1 << 12) != 0 {
        let words = w(117) | (w(118) << 16);
        if words * 2 != SECTOR as u64 {
            warn!("ahci: port {}: logical sector {} bytes unsupported", n, words * 2);
            return;
        }
    }
    let mut model = String::new();
    for i in 27..47 {
        model.push(id[2 * i + 1] as char);
        model.push(id[2 * i] as char);
    }
    let name = next_name();
    info!(
        "ahci: {} on port {}: {} ({} MiB, {} sectors)",
        name,
        n,
        model.trim(),
        sectors * SECTOR as u64 / (1024 * 1024),
        sectors
    );
    block::register(Arc::new(AhciDisk {
        model: String::from(model.trim()),
        name,
        port,
        sectors,
        busy: AtomicBool::new(false),
    }));
}

pub fn init() {
    for d in pci::devices() {
        if d.class.0 >> 8 != CLASS_SATA {
            continue;
        }
        if let Err(e) = d.claim("ahci") {
            warn!("ahci: pci {}: claim failed: {:?}", d.address, e);
            continue;
        }
        if let Err(e) = d.enable() {
            warn!("ahci: pci {}: enable failed: {:?}", d.address, e);
            continue;
        }
        let abar = match d.map_bar(5) {
            Ok(r) => r,
            Err(e) => {
                warn!("ahci: pci {}: ABAR (BAR5) not usable: {:?}", d.address, e);
                continue;
            }
        };
        abar.write32(HBA_GHC, abar.read32(HBA_GHC) | GHC_AE);
        let cap = abar.read32(HBA_CAP);
        let pi = abar.read32(HBA_PI);
        info!(
            "ahci: pci {} abar {:#x} bytes, vs {:#x}, cap {:#010x}, pi {:#010x}",
            d.address,
            abar.len(),
            abar.read32(HBA_VS),
            cap,
            pi
        );
        for n in 0..32usize {
            if pi & (1 << n) != 0 {
                probe_port(abar, n, cap & CAP_S64A != 0);
            }
        }
    }
}
