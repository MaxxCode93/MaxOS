//! Interrupt registration and dispatch (architecture-neutral layer over the APIC).
//!
//! ```ignore
//! fn my_irq(intid: u32, ctx: usize) { let dev = unsafe { &*(ctx as *const MyDev) }; ... }
//! irq::register_spec(spec, my_irq, dev as *const _ as usize)?; // from dtb::Node::interrupts()
//! ```
//! Handlers run in IRQ context with IRQs masked on this CPU: no blocking, keep them short
//! (wake a thread / signal an `Event` for the heavy lifting). EOI is done by the core.

use core::sync::atomic::{AtomicUsize, Ordering};

use crate::arch::apic;
use crate::dtb::{Fdt, IrqSpec, Trigger};

pub type Handler = fn(intid: u32, ctx: usize);

/// Interrupt IDs are the numbers of `arch::apic` (IPIs 0..=14, local 16..=31, GSIs from 32).
pub const MAX_IRQS: usize = 256;

/// Software-generated interrupts used by the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Ipi {
    /// Ask the target CPU to run its scheduler.
    Reschedule = 0,
    /// Stop the target CPU (panic).
    Stop = 1,
    /// Test IPI: the target counts it (`smp::ipi_ping`).
    Ping = 3,
    /// TLB shootdown request (`arch::mmu`).
    TlbShootdown = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqError {
    InvalidIrq,
    AlreadyRegistered,
}

struct Slot {
    handler: AtomicUsize,
    ctx: AtomicUsize,
}

static HANDLERS: [Slot; MAX_IRQS] = [const {
    Slot {
        handler: AtomicUsize::new(0),
        ctx: AtomicUsize::new(0),
    }
}; MAX_IRQS];

/// Brings up the interrupt controller from the device tree and installs the IPI handlers.
pub fn init(fdt: &Fdt) {
    let a = apic::init(fdt).unwrap_or_else(|e| panic!("irq: {e}"));
    crate::info!(
        "irq: APIC ({}), IOAPIC version {:#x}, {} interrupt lines",
        if crate::arch::cpu::has_feature_ecx1(21) { "x2APIC" } else { "xAPIC" },
        a.version(),
        a.num_irqs()
    );
    register(
        Ipi::Reschedule as u32,
        |_, _| crate::sched::ipi_reschedule(),
        0,
    )
    .expect("IPI slot");
    register(Ipi::Stop as u32, |_, _| crate::arch::cpu::halt(), 0).expect("IPI slot");
    register(Ipi::Ping as u32, |_, _| crate::smp::ipi_ping(), 0).expect("IPI slot");
    register(Ipi::TlbShootdown as u32, |_, _| crate::arch::mmu::shootdown_ipi(), 0).expect("IPI slot");
}

/// Per-CPU interrupt controller setup for a secondary CPU.
pub fn init_cpu() {
    apic::get().init_cpu();
}

/// Installs `handler` for `intid` (does not enable it). `ctx` is passed back verbatim.
pub fn register(intid: u32, handler: Handler, ctx: usize) -> Result<(), IrqError> {
    let slot = HANDLERS.get(intid as usize).ok_or(IrqError::InvalidIrq)?;
    if slot.handler.load(Ordering::Acquire) != 0 {
        return Err(IrqError::AlreadyRegistered);
    }
    slot.ctx.store(ctx, Ordering::Relaxed);
    slot.handler
        .compare_exchange(0, handler as usize, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| ())
        .map_err(|_| IrqError::AlreadyRegistered)
}

/// Device-tree flavoured registration: sets the trigger mode, installs the handler and enables
/// the interrupt (SPIs are routed to the boot CPU).
pub fn register_spec(spec: IrqSpec, handler: Handler, ctx: usize) -> Result<(), IrqError> {
    register(spec.intid, handler, ctx)?;
    set_trigger(spec.intid, spec.trigger);
    enable(spec.intid);
    Ok(())
}

/// Disables `intid` and removes its handler.
pub fn unregister(intid: u32) {
    if let Some(slot) = HANDLERS.get(intid as usize) {
        disable(intid);
        slot.handler.store(0, Ordering::Release);
    }
}

/// Enables `intid` (for PPIs/SGIs: on the calling CPU only).
pub fn enable(intid: u32) {
    apic::get().enable(intid);
}

pub fn disable(intid: u32) {
    apic::get().disable(intid);
}

pub fn set_trigger(intid: u32, trigger: Trigger) {
    apic::get().set_trigger(intid, trigger == Trigger::Edge);
}

/// Routes SPI `intid` to `cpu`.
pub fn set_affinity(intid: u32, cpu: usize) {
    apic::get().set_target(intid, cpu);
}

pub fn send_ipi(cpu: usize, ipi: Ipi) {
    apic::get().send_sgi(ipi as u32, cpu);
}

/// Called by the exception entry for interrupt vector `vector`: runs its handler and signals
/// end of interrupt. The spurious vector is ignored (it must not be EOI'd).
pub fn dispatch(vector: u32) {
    let Some(a) = apic::try_get() else { return };
    if vector == apic::SPURIOUS_VECTOR as u32 {
        return;
    }
    crate::sched::irq_enter();
    match apic::intid_for_vector(vector) {
        Some(intid) => {
            let slot = &HANDLERS[intid as usize];
            let h = slot.handler.load(Ordering::Acquire);
            if h != 0 {
                // SAFETY: non-zero slots only ever hold a `Handler` stored by `register`.
                let f: Handler = unsafe { core::mem::transmute::<usize, Handler>(h) };
                f(intid, slot.ctx.load(Ordering::Relaxed));
            } else {
                crate::warn!("irq: unhandled interrupt {}, disabling", intid);
                a.disable(intid);
            }
        }
        None => crate::warn!("irq: unexpected vector {:#x}", vector),
    }
    apic::eoi();
    crate::sched::irq_exit();
}
