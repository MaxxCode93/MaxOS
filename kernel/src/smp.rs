//! Secondary CPU bring-up (INIT/SIPI; see [`init`] for what is still missing).
//!
//! A secondary enters `secondary_entry` (arch/x86_64/boot.rs) in long mode, switches to the final
//! kernel page tables, then runs [`secondary_main`]: LAPIC, timer, idle thread.
//! Disable with the `nosmp` boot argument.

use crate::arch::mmu;
use crate::mm;
use crate::mm::kstack::KernelStack;
use crate::percpu::{self, MAX_CPUS};
use crate::sync::{Semaphore, SpinLock};
use crate::{bootargs, info, irq, sched, time};

/// Stack handed to each secondary (becomes its idle thread's stack).
static STACKS: SpinLock<[Option<KernelStack>; MAX_CPUS]> =
    SpinLock::new([const { None }; MAX_CPUS]);
static ONLINE_SIGNAL: Semaphore = Semaphore::new(0);

/// Starts the secondary CPUs. Not done yet on x86_64: it needs the real-mode trampoline that an
/// INIT/SIPI target runs (real -> protected -> long mode, then `arch::boot::secondary_entry`
/// with a [`SecondaryBoot`]), plus TLB shootdown IPIs. Until then the system runs on the boot
/// CPU (`arch::power::cpu_on` and `arch::apic::send_*` are ready for it).
pub fn init() {
    if bootargs::has("nosmp") {
        return;
    }
    info!("smp: secondary CPU start-up not implemented on x86_64 yet; running on the boot CPU");
}

#[unsafe(no_mangle)]
extern "C" fn secondary_main(index: usize) -> ! {
    let c = percpu::get(index);
    mmu::set_user_root(mm::vm::kernel_only_ttbr0());
    irq::init_cpu();
    time::timer::init_cpu();
    let stack = STACKS.lock()[index].take();
    sched::init_cpu(c, stack);
    percpu::mark_online(c);
    ONLINE_SIGNAL.release();
    crate::debug!("smp: cpu{} online (apic id {:#x})", index, c.hw_id());
    sched::idle_loop()
}
