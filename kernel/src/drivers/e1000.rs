//! Intel PRO/1000 (e1000, 82540EM family): the NIC VirtualBox emulates by default and QEMU's
//! `-device e1000`. Legacy descriptors, 128 receive / 64 transmit 2 KiB buffers, INTx.
//!
//! * Receive: all buffers stay posted. The interrupt only wakes the network thread;
//!   [`NetDevice::receive`] hands frames to the stack straight out of the DMA buffers and then
//!   gives the descriptors back with a single tail write.
//! * Transmit: frames are built in place in a slot; `tx_commit` fills the descriptor and
//!   `tx_flush` rings the doorbell. Completions are reclaimed lazily when a slot is needed; the
//!   transmit-done interrupt is enabled only while the ring is full.

use alloc::boxed::Box;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use core::time::Duration;

use crate::drivers::net::{self, NetDevice};
use crate::drivers::pci::{self, PciDevice};
use crate::drivers::virtio::dma::DmaBuf;
use crate::mm::mmio::MmioRegion;
use crate::sync::SpinLock;
use crate::{info, warn};

const VENDOR_INTEL: u16 = 0x8086;
/// 82542, 82543GC, 82544EI, 82540EM (QEMU/VirtualBox default), 82545EM, 82546EB.
const DEVICE_IDS: [u16; 9] = [
    0x1000, 0x1001, 0x1004, 0x1008, 0x100c, 0x100e, 0x100f, 0x1010,
    0x10d3, // 82574L, QEMU `-device e1000e`
];

const CTRL: usize = 0x0000;
const STATUS: usize = 0x0008;
const CTRL_EXT: usize = 0x0018;
const ICR: usize = 0x00c0;
const IMS: usize = 0x00d0;
const IMC: usize = 0x00d8;
const RCTL: usize = 0x0100;
const TCTL: usize = 0x0400;
const TIPG: usize = 0x0410;
const RDBAL: usize = 0x2800;
const RDBAH: usize = 0x2804;
const RDLEN: usize = 0x2808;
const RDH: usize = 0x2810;
const RDT: usize = 0x2818;
const RXDCTL: usize = 0x2828;
const TDBAL: usize = 0x3800;
const TDBAH: usize = 0x3804;
const TDLEN: usize = 0x3808;
const TDH: usize = 0x3810;
const TDT: usize = 0x3818;
const TXDCTL: usize = 0x3828;
const RFCTL: usize = 0x5008;
const MTA: usize = 0x5200;
const RAL0: usize = 0x5400;
const RAH0: usize = 0x5404;
const FWSM: usize = 0x5b54;

const CTRL_EXT_DRV_LOAD: u32 = 1 << 28;
const XDCTL_ENABLE: u32 = 1 << 25;
const TXDCTL_GRAN: u32 = 1 << 24;
const TXDCTL_WTHRESH_1: u32 = 1 << 16;

const CTRL_FD: u32 = 1 << 0;
const CTRL_LRST: u32 = 1 << 3;
const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_ILOS: u32 = 1 << 7;
const CTRL_RST: u32 = 1 << 26;
const CTRL_VME: u32 = 1 << 30;
const CTRL_PHY_RST: u32 = 1 << 31;
const STATUS_LU: u32 = 1 << 1;

const RCTL_EN: u32 = 1 << 1;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_SECRC: u32 = 1 << 26;
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;

const ICR_TXDW: u32 = 1 << 0;
const ICR_LSC: u32 = 1 << 2;
const ICR_RXDMT0: u32 = 1 << 4;
const ICR_RXO: u32 = 1 << 6;
const ICR_RXT0: u32 = 1 << 7;

const N_RX: usize = 128;
const N_TX: usize = 64;
const SLOT: usize = 2048;
const DESC: usize = 16;

struct TxState {
    tail: usize,
    clean: usize,
    reserved: bool,
}

struct E1000 {
    r: MmioRegion,
    mac: [u8; 6],
    rx_ring: DmaBuf,
    rx_mem: DmaBuf,
    tx_ring: DmaBuf,
    tx_mem: DmaBuf,
    rx_next: AtomicUsize,
    rx_dropped: AtomicU64,
    tx: SpinLock<TxState>,
    tx_waiting: AtomicBool,
}

impl E1000 {
    /// Frees transmitted slots (descriptor `DD` bit).
    fn reclaim(&self, st: &mut TxState) {
        while st.clean != st.tail {
            if self.tx_ring.read::<u8>(st.clean * DESC + 12) & 1 == 0 {
                break;
            }
            st.clean = (st.clean + 1) % N_TX;
        }
    }
}

impl NetDevice for E1000 {
    fn name(&self) -> &str {
        "eth0"
    }

    fn mac(&self) -> [u8; 6] {
        self.mac
    }

    fn link_up(&self) -> bool {
        let n = IRQS.load(Ordering::Relaxed);
        let next = NEXT_LOG.load(Ordering::Relaxed);
        if n >= next {
            NEXT_LOG.store(next.saturating_mul(2), Ordering::Relaxed);
            let id = LAST_INTID.load(Ordering::Relaxed);
            info!(
                "e1000: irqs {} last intid {} gsi {} icr_or {:x}",
                n,
                id,
                id.wrapping_sub(32),
                ICR_OR.load(Ordering::Relaxed)
            );
        }
        self.r.read32(STATUS) & STATUS_LU != 0
    }

    fn mtu(&self) -> usize {
        1500
    }

    fn receive(&self, budget: usize, f: &mut dyn FnMut(&[u8])) -> usize {
        let mut i = self.rx_next.load(Ordering::Relaxed);
        let mut n = 0;
        let mut last = None;
        while n < budget {
            let off = i * DESC;
            let status = self.rx_ring.read::<u8>(off + 12);
            if status & 1 == 0 {
                break; // DD clear: the device has not written this one yet
            }
            let len = self.rx_ring.read::<u16>(off + 8) as usize;
            let err = self.rx_ring.read::<u8>(off + 13);
            if status & 2 != 0 && err == 0 && len > 0 && len <= SLOT {
                let va = self.rx_mem.va(i * SLOT);
                // SAFETY: the device set DD, so it no longer writes this buffer until we give
                // the descriptor back below; `len` bytes were written inside the slot and the
                // slice does not outlive this iteration.
                let frame = unsafe { core::slice::from_raw_parts(va as *const u8, len) };
                f(frame);
            } else {
                self.rx_dropped.fetch_add(1, Ordering::Relaxed);
            }
            self.rx_ring.write::<u8>(off + 12, 0);
            last = Some(i);
            i = (i + 1) % N_RX;
            n += 1;
        }
        self.rx_next.store(i, Ordering::Relaxed);
        if let Some(l) = last {
            self.r.write32(RDT, l as u32);
        }
        n
    }

    fn tx_slot(&self) -> Option<(*mut u8, usize)> {
        let mut st = self.tx.lock();
        let ptr = |s: usize| (self.tx_mem.va(s * SLOT) as *mut u8, SLOT);
        if st.reserved {
            return Some(ptr(st.tail));
        }
        for attempt in 0..2 {
            self.reclaim(&mut st);
            if (st.tail + 1) % N_TX != st.clean {
                if self.tx_waiting.swap(false, Ordering::AcqRel) {
                    self.r.write32(IMC, ICR_TXDW);
                }
                st.reserved = true;
                return Some(ptr(st.tail));
            }
            if attempt == 0 {
                // Full: ask for a transmit-done interrupt, then look once more (race).
                self.tx_waiting.store(true, Ordering::Release);
                self.r.write32(IMS, ICR_TXDW);
            }
        }
        None
    }

    fn tx_commit(&self, len: usize) {
        let mut st = self.tx.lock();
        if !st.reserved {
            return;
        }
        let s = st.tail;
        let off = s * DESC;
        let pa = self.tx_mem.pa(s * SLOT).as_usize() as u64;
        self.tx_ring.write::<u64>(off, pa);
        self.tx_ring.write::<u16>(off + 8, len.min(SLOT) as u16);
        self.tx_ring.write::<u8>(off + 10, 0);
        self.tx_ring.write::<u8>(off + 11, 0x0b); // EOP | IFCS | RS
        self.tx_ring.write::<u8>(off + 12, 0);
        st.tail = (s + 1) % N_TX;
        st.reserved = false;
    }

    fn tx_flush(&self) {
        let tail = self.tx.lock().tail;
        self.r.write32(TDT, tail as u32);
    }

    fn rx_dropped(&self) -> u64 {
        self.rx_dropped.load(Ordering::Relaxed)
    }
}

/// A17 diagnostic: IRQs received, last intid, OR of every ICR seen, next log threshold.
/// Logged from `link_up` (task context), never from the handler.
static IRQS: AtomicU32 = AtomicU32::new(0);
static LAST_INTID: AtomicU32 = AtomicU32::new(0);
static ICR_OR: AtomicU32 = AtomicU32::new(0);
static NEXT_LOG: AtomicU32 = AtomicU32::new(1);

fn irq(intid: u32, ctx: usize) {
    // SAFETY: registered by `probe` with a leaked `E1000`.
    let d = unsafe { &*(ctx as *const E1000) };
    let icr = d.r.read32(ICR); // reading clears the causes (and deasserts the level IRQ)
    IRQS.fetch_add(1, Ordering::Relaxed);
    LAST_INTID.store(intid, Ordering::Relaxed);
    ICR_OR.fetch_or(icr, Ordering::Relaxed);
    if icr & ICR_TXDW != 0 {
        d.r.write32(IMC, ICR_TXDW);
        d.tx_waiting.store(false, Ordering::Release);
    }
    net::wake();
}

fn mac_from_ral_rah(ral: u32, rah: u32) -> [u8; 6] {
    [
        ral as u8,
        (ral >> 8) as u8,
        (ral >> 16) as u8,
        (ral >> 24) as u8,
        rah as u8,
        (rah >> 8) as u8,
    ]
}

fn probe_device(d: &'static PciDevice, is_i219: bool) -> Result<(), &'static str> {
    d.claim("e1000").map_err(|_| "already claimed")?;
    d.enable().map_err(|_| "enable failed")?;
    let r = d.map_bar(0).map_err(|_| "BAR0 not usable")?;

    let pre_ral = r.read32(RAL0);
    let pre_rah = r.read32(RAH0);
    if is_i219 {
        info!(
            "e1000: i219 pci {} ctrl {:08x} status {:08x} ctrl_ext {:08x} fwsm {:08x}",
            d.address,
            r.read32(CTRL),
            r.read32(STATUS),
            r.read32(CTRL_EXT),
            r.read32(FWSM)
        );
    }

    // Reset, mask everything, bring the link up.
    r.write32(IMC, !0);
    r.write32(CTRL, r.read32(CTRL) | CTRL_RST);
    crate::sched::sleep(Duration::from_millis(20));
    r.write32(IMC, !0);
    r.read32(ICR);
    if is_i219 {
        r.write32(CTRL_EXT, r.read32(CTRL_EXT) | CTRL_EXT_DRV_LOAD);
        r.write32(RFCTL, 0);
    }
    let ctrl = (r.read32(CTRL) | CTRL_SLU | CTRL_ASDE | CTRL_FD)
        & !(CTRL_LRST | CTRL_ILOS | CTRL_VME | CTRL_PHY_RST);
    r.write32(CTRL, ctrl);

    let mut ral = r.read32(RAL0);
    let mut rah = r.read32(RAH0);
    let mut mac = mac_from_ral_rah(ral, rah);
    if is_i219 && (mac == [0; 6] || mac == [0xff; 6]) {
        ral = pre_ral;
        rah = pre_rah;
        r.write32(RAL0, ral);
        mac = mac_from_ral_rah(ral, rah);
    }
    if mac == [0; 6] || mac == [0xff; 6] {
        return Err("no MAC address in RAL/RAH");
    }
    r.write32(RAH0, (rah & 0xffff) | (1 << 31));
    for i in 0..128 {
        r.write32(MTA + 4 * i, 0);
    }

    let rx_ring = DmaBuf::new(N_RX * DESC).ok_or("no memory")?;
    let rx_mem = DmaBuf::new(N_RX * SLOT).ok_or("no memory")?;
    let tx_ring = DmaBuf::new(N_TX * DESC).ok_or("no memory")?;
    let tx_mem = DmaBuf::new(N_TX * SLOT).ok_or("no memory")?;
    for i in 0..N_RX {
        rx_ring.write::<u64>(i * DESC, rx_mem.pa(i * SLOT).as_usize() as u64);
    }
    for i in 0..N_TX {
        tx_ring.write::<u64>(i * DESC, tx_mem.pa(i * SLOT).as_usize() as u64);
    }

    let rb = rx_ring.pa(0).as_usize() as u64;
    r.write32(RDBAL, rb as u32);
    r.write32(RDBAH, (rb >> 32) as u32);
    r.write32(RDLEN, (N_RX * DESC) as u32);
    r.write32(RDH, 0);
    r.write32(RDT, (N_RX - 1) as u32);
    let tb = tx_ring.pa(0).as_usize() as u64;
    r.write32(TDBAL, tb as u32);
    r.write32(TDBAH, (tb >> 32) as u32);
    r.write32(TDLEN, (N_TX * DESC) as u32);
    r.write32(TDH, 0);
    r.write32(TDT, 0);
    r.write32(TIPG, 10 | (8 << 10) | (6 << 20));
    if is_i219 || d.ids.device == 0x10d3 {
        r.write32(RXDCTL, r.read32(RXDCTL) | XDCTL_ENABLE);
        r.write32(TXDCTL, XDCTL_ENABLE | TXDCTL_GRAN | TXDCTL_WTHRESH_1);
    }

    let dev: &'static E1000 = Box::leak(Box::new(E1000 {
        r,
        mac,
        rx_ring,
        rx_mem,
        tx_ring,
        tx_mem,
        rx_next: AtomicUsize::new(0),
        rx_dropped: AtomicU64::new(0),
        tx: SpinLock::new(TxState {
            tail: 0,
            clean: 0,
            reserved: false,
        }),
        tx_waiting: AtomicBool::new(false),
    }));

    // Dec. 158: MSI when the device has it (not the 82540), INTx otherwise or with `pci=nomsi`.
    let ctx = dev as *const E1000 as usize;
    let msi = crate::bootargs::value("pci") != Some("nomsi")
        && match d.enable_msi() {
            Ok(n) => match crate::drivers::pci::register_msi(n, irq, ctx) {
                Ok(()) => true,
                Err(_) => {
                    d.disable_msi();
                    false
                }
            },
            Err(_) => false,
        };
    if !msi {
        let spec = d.intx().ok_or("no INTx routing")?;
        crate::irq::register_spec(spec, irq, ctx).map_err(|_| "cannot register IRQ")?;
    }
    info!("e1000: irq via {}", if msi { "MSI" } else { "INTx" });

    r.write32(RCTL, RCTL_EN | RCTL_BAM | RCTL_MPE | RCTL_SECRC);
    r.write32(TCTL, TCTL_EN | TCTL_PSP | (0x10 << 4) | (0x40 << 12));
    r.write32(IMS, ICR_LSC | ICR_RXDMT0 | ICR_RXO | ICR_RXT0);

    info!(
        "e1000:{} pci {} {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, link {}",
        if is_i219 { " i219" } else { "" },
        d.address,
        mac[0],
        mac[1],
        mac[2],
        mac[3],
        mac[4],
        mac[5],
        if r.read32(STATUS) & STATUS_LU != 0 { "up" } else { "down" }
    );
    net::register(dev);
    Ok(())
}

/// Intel I219 (Tiger Lake PCH), the laptop's wired NIC.
const I219_TGL: u16 = 0x15fc;

pub fn init() {
    for d in pci::devices() {
        if d.ids.vendor != VENDOR_INTEL {
            continue;
        }
        let is_i219 = d.ids.device == I219_TGL;
        if !is_i219 && !DEVICE_IDS.contains(&d.ids.device) {
            continue;
        }
        if let Err(e) = probe_device(d, is_i219) {
            warn!("e1000: pci {}: {}", d.address, e);
        }
    }
}
