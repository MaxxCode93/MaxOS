//! vibeOS kernel.
//!
//! Boot path (boot CPU): `arch::boot` (asm) -> [`kmain`]: clock, per-CPU, device tree, console,
//! memory, interrupts, timer, PSCI, scheduler; then the `init` thread runs the ordered late-init
//! stages in [`init::LATE_INIT`] (SMP, drivers, processes...).

#![no_std]
#![no_main]
// Much of the kernel is API surface for subsystems that are not written yet (processes,
// drivers); unused items are expected until they land.
#![allow(dead_code)]

extern crate alloc;

mod arch;
mod bootargs;
mod console;
mod drivers;
mod dtb;
mod fs;
mod init;
mod irq;
mod mm;
mod net;
mod object;
mod panic;
mod percpu;
mod proc;
mod random;
mod sched;
mod smp;
mod sync;
mod syscall;
mod test;
mod time;

use arch::{cpu, power};
use mm::layout::DIRECT_MAP_BASE;

/// Rust entry point on the boot CPU, MMU on (boot page tables), IRQs masked.
#[unsafe(no_mangle)]
extern "C" fn kmain(dtb_pa: usize, kernel_pa: usize, entry_ticks: u64, _entry_el: u64) -> ! {
    // Own GDT/IDT/TSS and the GS-based per-CPU pointer first: the ones UEFI left behind are in
    // memory the kernel does not own.
    arch::boot::init_boot_cpu();
    time::early_init(entry_ticks);
    percpu::init_slot(0, cpu::hw_id());

    // SAFETY: the boot page tables map the 1 GiB block holding the DTB through the direct map;
    // the blob is reserved from the frame allocator and never modified.
    let fdt = unsafe { dtb::init((DIRECT_MAP_BASE + dtb_pa) as *const u8) };
    console::early_init(fdt.as_ref().ok().copied());
    let fdt = fdt.unwrap_or_else(|e| panic!("invalid device tree at {dtb_pa:#x}: {e:?}"));
    bootargs::init(fdt.bootargs());
    if bootargs::has("debug") {
        console::set_max_level(console::Level::Debug);
    }
    console::screen::early();
    info!(
        "MaxOS: kernel at {:#x}, DTB at {:#x}, bootargs \"{}\"",
        kernel_pa,
        dtb_pa,
        bootargs::get()
    );
    // The loader records the TSC when it started; the entry TSC is the loader's last reading.
    if let Some(t) = fdt
        .chosen()
        .and_then(|c| c.prop_u64("vibeos,loader-ticks"))
        .filter(|&t| t <= entry_ticks)
    {
        let ms = |ticks: u64| ticks * 1000 / time::frequency().max(1);
        info!(
            "boot: UEFI firmware {} ms, loader {} ms (kernel entered {} ms after power-on)",
            ms(t),
            ms(entry_ticks - t),
            ms(entry_ticks)
        );
    }

    info!("stage: mm::init");
    console::screen::detach();
    mm::init(fdt, kernel_pa);
    console::screen::late();
    proc::usercopy::init();
    irq::init(fdt);
    info!("stage: irq ok");
    time::timer::init(fdt);
    info!("stage: timer ok");
    power::init(fdt);
    info!(
        "cpu0: signature {:#x}, apic id {}, timer {} Hz, power via {}",
        cpu::signature(),
        cpu::hw_id(),
        time::frequency(),
        power::conduit_name()
    );

    let boot_cpu = percpu::get(0);
    sched::init_cpu(boot_cpu, None);
    percpu::mark_online(boot_cpu);
    sched::start();
    console::screen::splash_animate();
    sched::spawn("init", init::init_thread_main).expect("cannot spawn init thread");
    info!(
        "sched: scheduler running ({} us after kernel entry)",
        time::now_ns() / 1000
    );
    sched::idle_loop()
}
