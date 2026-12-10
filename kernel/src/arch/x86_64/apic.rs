//! Local APIC (per CPU) and IOAPIC (device interrupts), the x86 counterpart of the GIC.
//!
//! The kernel keeps the GIC-style interrupt numbering ("intid") so `irq/` stays unchanged:
//!
//! | intid      | meaning                    | vector              |
//! |------------|----------------------------|---------------------|
//! | 0..=14     | IPIs (`Ipi` enum)          | `0xF0 + intid`      |
//! | 16..=31    | per-CPU local (16 = timer) | `0xE0 + intid - 16` |
//! | 32..=207   | IOAPIC GSI `intid - 32`    | `0x30 + gsi`        |
//!
//! Vector `0xFF` is the LAPIC spurious vector (never EOI'd). The hardware found is described
//! by the device tree the loader synthesises: a `maxos,apic` node (`reg` = LAPIC MMIO) and one
//! `maxos,ioapic` node (`reg`, `maxos,gsi-base`). x2APIC is used when the CPU has it.

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

use super::cpu;
use crate::dtb::Fdt;
use crate::mm::{self, mmio::MmioRegion};
use crate::percpu::MAX_CPUS;
use crate::sync::{Once, SpinLock};

pub const SPURIOUS_VECTOR: u8 = 0xff;
pub const IPI_VECTOR_BASE: u8 = 0xf0;
pub const LOCAL_VECTOR_BASE: u8 = 0xe0;
pub const GSI_VECTOR_BASE: u8 = 0x30;
/// Local interrupt (intid 16): the LAPIC timer.
pub const TIMER_INTID: u32 = 16;
pub const TIMER_VECTOR: u8 = LOCAL_VECTOR_BASE;
const GSI_COUNT: u32 = (LOCAL_VECTOR_BASE - GSI_VECTOR_BASE) as u32;

// LAPIC registers (byte offsets from the MMIO base; x2APIC MSR = 0x800 + off / 16).
const LAPIC_ID: usize = 0x20;
const LAPIC_TPR: usize = 0x80;
const LAPIC_EOI: usize = 0xb0;
const LAPIC_SVR: usize = 0xf0;
const LAPIC_ICR_LO: usize = 0x300;
const LAPIC_ICR_HI: usize = 0x310;
const LAPIC_LVT_CMCI: usize = 0x2f0;
const LAPIC_LVT_THERMAL: usize = 0x330;
const LAPIC_LVT_PERF: usize = 0x340;
const LAPIC_LVT_LINT0: usize = 0x350;
const LAPIC_LVT_LINT1: usize = 0x360;
const LAPIC_LVT_ERROR: usize = 0x370;
pub const LAPIC_LVT_TIMER: usize = 0x320;
pub const LAPIC_TIMER_INIT: usize = 0x380;
pub const LAPIC_TIMER_CUR: usize = 0x390;
pub const LAPIC_TIMER_DIV: usize = 0x3e0;

const LVT_MASKED: u32 = 1 << 16;
const ICR_DELIVERY_PENDING: u32 = 1 << 12;
const ICR_ASSERT: u32 = 1 << 14;
const ICR_LEVEL: u32 = 1 << 15;
const ICR_INIT: u32 = 5 << 8;
const ICR_STARTUP: u32 = 6 << 8;

const APIC_BASE_X2APIC: u64 = 1 << 10;
const APIC_BASE_ENABLE: u64 = 1 << 11;

const IOAPIC_REGSEL: usize = 0x00;
const IOAPIC_WIN: usize = 0x10;
const IOAPIC_VER: u32 = 1;
const IOAPIC_REDIR: u32 = 0x10;

/// Virtual base of the xAPIC MMIO window (0 until mapped).
static XAPIC_BASE: AtomicUsize = AtomicUsize::new(0);
static X2APIC: AtomicBool = AtomicBool::new(false);

#[inline]
fn lapic_read(reg: usize) -> u32 {
    if X2APIC.load(Ordering::Relaxed) {
        cpu::rdmsr(0x800 + (reg as u32 >> 4)) as u32
    } else {
        let base = XAPIC_BASE.load(Ordering::Relaxed);
        // SAFETY: `base` is the ioremapped LAPIC window (set in `init`), `reg` a 16-byte aligned
        // register offset inside its 4 KiB.
        unsafe { ((base + reg) as *const u32).read_volatile() }
    }
}

#[inline]
fn lapic_write(reg: usize, val: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        // SAFETY: x2APIC register MSR, enabled in `init_cpu`.
        unsafe { cpu::wrmsr(0x800 + (reg as u32 >> 4), val as u64) };
    } else {
        let base = XAPIC_BASE.load(Ordering::Relaxed);
        // SAFETY: as in `lapic_read`.
        unsafe { ((base + reg) as *mut u32).write_volatile(val) };
    }
}

/// Public register access for the timer (`arch::timer`).
pub fn lapic_reg_read(reg: usize) -> u32 {
    lapic_read(reg)
}

pub fn lapic_reg_write(reg: usize, val: u32) {
    lapic_write(reg, val)
}

/// Is the LAPIC mapped and usable on this CPU?
pub fn ready() -> bool {
    X2APIC.load(Ordering::Relaxed) || XAPIC_BASE.load(Ordering::Relaxed) != 0
}

/// APIC ID of the calling CPU. Before the LAPIC is mapped it comes from CPUID.
pub fn id() -> u32 {
    if X2APIC.load(Ordering::Relaxed) {
        lapic_read(LAPIC_ID)
    } else if XAPIC_BASE.load(Ordering::Relaxed) != 0 {
        lapic_read(LAPIC_ID) >> 24
    } else {
        cpu::initial_apic_id()
    }
}

/// Signals end of interrupt for the one being serviced on this CPU.
#[inline]
pub fn eoi() {
    lapic_write(LAPIC_EOI, 0);
}

fn icr_write(dest: u32, lo: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        // SAFETY: x2APIC ICR is a single 64-bit MSR (destination in bits 63:32).
        unsafe { cpu::wrmsr(0x830, (dest as u64) << 32 | lo as u64) };
    } else {
        while lapic_read(LAPIC_ICR_LO) & ICR_DELIVERY_PENDING != 0 {
            core::hint::spin_loop();
        }
        lapic_write(LAPIC_ICR_HI, dest << 24);
        lapic_write(LAPIC_ICR_LO, lo);
    }
}

/// Sends fixed-delivery `vector` to the CPU with APIC ID `dest`.
pub fn send_ipi_vector(dest: u32, vector: u8) {
    icr_write(dest, vector as u32 | ICR_ASSERT);
}

/// Sends `vector` to the calling CPU.
pub fn send_self(vector: u8) {
    // Destination shorthand "self" (bits 19:18 = 01).
    icr_write(0, vector as u32 | ICR_ASSERT | (1 << 18));
}

/// INIT IPI (level assert) to `dest`, for starting an application processor.
pub fn send_init(dest: u32) {
    icr_write(dest, ICR_INIT | ICR_LEVEL | ICR_ASSERT);
}

/// STARTUP IPI: the target starts in real mode at physical `page << 12` (below 1 MiB).
pub fn send_startup(dest: u32, page: u8) {
    icr_write(dest, ICR_STARTUP | ICR_ASSERT | page as u32);
}

/// Maps an intid to the vector it is delivered on; `None` if it has none.
pub fn vector_for(intid: u32) -> Option<u8> {
    match intid {
        0..=14 => Some(IPI_VECTOR_BASE + intid as u8),
        16..=31 => Some(LOCAL_VECTOR_BASE + (intid - 16) as u8),
        32.. if intid - 32 < GSI_COUNT => Some(GSI_VECTOR_BASE + (intid - 32) as u8),
        _ => None,
    }
}

/// Inverse of [`vector_for`].
pub fn intid_for_vector(v: u32) -> Option<u32> {
    match v {
        0xf0..=0xfe => Some(v - 0xf0),
        0xe0..=0xef => Some(16 + v - 0xe0),
        0x30..=0xdf => Some(32 + v - 0x30),
        _ => None,
    }
}

pub struct Apic {
    ioapic: MmioRegion,
    gsi_base: u32,
    pins: u32,
    /// Level-triggered (true) or edge (false) per GSI; level means active low (PCI INTx).
    level: [AtomicU8; GSI_COUNT as usize],
    /// Destination CPU (kernel index) per GSI.
    target: [AtomicU8; GSI_COUNT as usize],
    lock: SpinLock<()>,
}

static APIC: Once<Apic> = Once::new();

/// Finds the APICs in the device tree, maps them and initialises the boot CPU's LAPIC.
pub fn init(fdt: &Fdt) -> Result<&'static Apic, &'static str> {
    let lnode = fdt
        .find_compatible("maxos,apic")
        .next()
        .ok_or("no local APIC in device tree")?;
    let (lpa, llen) = lnode.reg().next().ok_or("APIC: missing reg")?;
    let x2 = cpu::has_feature_ecx1(21);
    if x2 {
        X2APIC.store(true, Ordering::Relaxed);
    } else {
        let win = mm::ioremap(lpa as usize, (llen as usize).max(0x1000))
            .map_err(|_| "APIC: ioremap LAPIC")?;
        XAPIC_BASE.store(win.base().as_usize(), Ordering::Relaxed);
    }
    let inode = fdt
        .find_compatible("maxos,ioapic")
        .next()
        .ok_or("no IOAPIC in device tree")?;
    let (ipa, ilen) = inode.reg().next().ok_or("IOAPIC: missing reg")?;
    let ioapic = mm::ioremap(ipa as usize, (ilen as usize).max(0x1000))
        .map_err(|_| "APIC: ioremap IOAPIC")?;
    let gsi_base = inode.prop_u64("maxos,gsi-base").unwrap_or(0) as u32;

    let mut a = Apic {
        ioapic,
        gsi_base,
        pins: 0,
        level: [const { AtomicU8::new(0) }; GSI_COUNT as usize],
        target: [const { AtomicU8::new(0) }; GSI_COUNT as usize],
        lock: SpinLock::new(()),
    };
    a.pins = ((a.io_read(IOAPIC_VER) >> 16) & 0xff) + 1;
    let apic = APIC.set(a).map_err(|_| "APIC initialised twice")?;
    // Mask every pin; `enable` unmasks the ones drivers register.
    for pin in 0..apic.pins {
        apic.redir_write(pin, LVT_MASKED as u64 | 0xff);
    }
    apic.init_cpu();
    Ok(apic)
}

pub fn get() -> &'static Apic {
    APIC.get().expect("APIC not initialised")
}

pub fn try_get() -> Option<&'static Apic> {
    APIC.get()
}

impl Apic {
    fn io_read(&self, reg: u32) -> u32 {
        self.ioapic.write32(IOAPIC_REGSEL, reg);
        self.ioapic.read32(IOAPIC_WIN)
    }

    fn io_write(&self, reg: u32, val: u32) {
        self.ioapic.write32(IOAPIC_REGSEL, reg);
        self.ioapic.write32(IOAPIC_WIN, val);
    }

    fn redir_write(&self, pin: u32, val: u64) {
        let _g = self.lock.lock();
        self.io_write(IOAPIC_REDIR + 2 * pin + 1, (val >> 32) as u32);
        self.io_write(IOAPIC_REDIR + 2 * pin, val as u32);
    }

    /// The IOAPIC pin of kernel `intid`, if it is a GSI this IOAPIC serves.
    fn pin(&self, intid: u32) -> Option<u32> {
        let gsi = intid.checked_sub(32)?;
        let pin = gsi.checked_sub(self.gsi_base)?;
        (pin < self.pins && gsi < GSI_COUNT).then_some(pin)
    }

    pub fn version(&self) -> u8 {
        (self.io_read(IOAPIC_VER) & 0xff) as u8
    }

    /// Per-CPU setup: enable the LAPIC (x2APIC if available), accept all priorities, mask the
    /// legacy/local sources we do not use. Every CPU calls this once while coming online.
    pub fn init_cpu(&self) {
        init_cpu_lapic();
    }

    /// Number of interrupt IDs (including IPIs and local interrupts).
    pub fn num_irqs(&self) -> u32 {
        32 + GSI_COUNT
    }

    /// Kernel intids `[lo, hi)` free for MSI: the GSI numbers above the IOAPIC's pins (those
    /// have no pin, so `enable`/`disable`/`set_trigger` on them do nothing).
    pub fn msi_intids(&self) -> (u32, u32) {
        (32 + (self.gsi_base + self.pins).max(24), 32 + GSI_COUNT)
    }

    /// APIC ID MSIs are sent to: the boot CPU.
    pub fn msi_dest(&self) -> u32 {
        crate::percpu::get(0).hw_id() as u32
    }

    /// Enables `intid`. IPIs and local interrupts are always on.
    pub fn enable(&self, intid: u32) {
        if let Some(pin) = self.pin(intid) {
            let gsi = (intid - 32) as usize;
            let level = self.level[gsi].load(Ordering::Relaxed) != 0;
            let cpu = self.target[gsi].load(Ordering::Relaxed) as usize;
            let dest = crate::percpu::get(cpu).hw_id();
            let mut e = (GSI_VECTOR_BASE as u64 + gsi as u64) | (dest << 56);
            if level {
                e |= (1 << 15) | (1 << 13); // level-triggered, active low
            }
            self.redir_write(pin, e);
        }
    }

    pub fn disable(&self, intid: u32) {
        if let Some(pin) = self.pin(intid) {
            self.redir_write(pin, LVT_MASKED as u64 | (GSI_VECTOR_BASE as u64 + (intid - 32) as u64));
        }
    }

    /// Edge (true) or level (false) triggered; takes effect at the next `enable`.
    pub fn set_trigger(&self, intid: u32, edge: bool) {
        if let Some(gsi) = intid.checked_sub(32).filter(|&g| g < GSI_COUNT) {
            self.level[gsi as usize].store(!edge as u8, Ordering::Relaxed);
        }
    }

    /// Routes GSI `intid` to CPU `cpu` (kernel CPU index); takes effect at the next `enable`.
    pub fn set_target(&self, intid: u32, cpu: usize) {
        if let Some(gsi) = intid.checked_sub(32).filter(|&g| g < GSI_COUNT) {
            debug_assert!(cpu < MAX_CPUS);
            self.target[gsi as usize].store(cpu as u8, Ordering::Relaxed);
        }
    }

    /// Raises `intid` by software (tests, or kicking a handler): on the CPU a GSI is routed to,
    /// on the calling CPU otherwise.
    pub fn set_pending(&self, intid: u32) {
        let Some(v) = vector_for(intid) else { return };
        match intid.checked_sub(32).filter(|&g| g < GSI_COUNT) {
            // A device interrupt goes to the CPU it is routed to.
            Some(gsi) => {
                let cpu = self.target[gsi as usize].load(Ordering::Relaxed) as usize;
                send_ipi_vector(crate::percpu::get(cpu).hw_id() as u32, v);
            }
            None => send_self(v),
        }
    }

    /// Sends IPI `intid` (0..=14) to CPU `cpu` (kernel CPU index).
    pub fn send_sgi(&self, intid: u32, cpu: usize) {
        send_ipi_vector(crate::percpu::get(cpu).hw_id() as u32, IPI_VECTOR_BASE + intid as u8);
    }
}

/// Enables and configures the calling CPU's LAPIC. Safe to call before [`init`] has found the
/// IOAPIC only if the LAPIC window is already mapped.
pub fn init_cpu_lapic() {
    let mut base = cpu::rdmsr(cpu::MSR_APIC_BASE) | APIC_BASE_ENABLE;
    if X2APIC.load(Ordering::Relaxed) {
        base |= APIC_BASE_X2APIC;
    }
    // SAFETY: enabling this CPU's own LAPIC (and x2APIC mode when chosen at boot).
    unsafe { cpu::wrmsr(cpu::MSR_APIC_BASE, base) };
    lapic_write(LAPIC_TPR, 0);
    lapic_write(LAPIC_SVR, 0x100 | SPURIOUS_VECTOR as u32);
    // The CMCI LVT exists only when IA32_MCG_CAP.MCG_CMCI_P (bit 10) is set; in x2APIC mode
    // writing its MSR (0x82F) on a CPU without it raises #GP (KVM `-cpu host`, some real CPUs).
    // IA32_MCG_CAP itself exists only with CPUID.1:EDX.MCA (bit 14) or MCE (bit 7).
    const MSR_MCG_CAP: u32 = 0x179;
    const MCG_CMCI_P: u64 = 1 << 10;
    // SAFETY: CPUID is always available in 64-bit mode.
    #[allow(unused_unsafe)]
    let has_mca = unsafe { core::arch::x86_64::__cpuid(1) }.edx & ((1 << 14) | (1 << 7)) != 0;
    if has_mca && cpu::rdmsr(MSR_MCG_CAP) & MCG_CMCI_P != 0 {
        lapic_write(LAPIC_LVT_CMCI, LVT_MASKED);
    }
    for reg in [
        LAPIC_LVT_THERMAL,
        LAPIC_LVT_PERF,
        LAPIC_LVT_LINT0,
        LAPIC_LVT_LINT1,
        LAPIC_LVT_TIMER,
    ] {
        lapic_write(reg, LVT_MASKED);
    }
    lapic_write(LAPIC_LVT_ERROR, LVT_MASKED | SPURIOUS_VECTOR as u32);
}
