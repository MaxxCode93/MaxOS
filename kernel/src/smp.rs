//! Secondary CPU bring-up (INIT/SIPI + real-mode trampoline).
//!
//! The loader reserves four pages below 640 KiB (`/cpus/maxos,trampoline`): page 0 holds the
//! trampoline (`arch/x86_64/trampoline.rs`, real -> protected -> long mode), pages 1-3 its
//! temporary page tables (PML4 -> PDPT -> PD, identity-mapping the first 2 MiB; the upper half is
//! copied from the final kernel PML4). The AP then jumps to `arch::boot::secondary_entry` with a
//! [`SecondaryBoot`], switches to the final tables and runs [`secondary_main`].
//!
//! Until TLB shootdown exists (A21-5) the secondaries only start with the `smptest` boot argument.
//! Disable with `nosmp`.

use alloc::boxed::Box;
use core::ptr::{copy_nonoverlapping, read_volatile, write_bytes, write_volatile};
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering, fence};
use core::time::Duration;

use crate::arch::boot::{SecondaryBoot, secondary_entry_va};
use crate::arch::trampoline as tramp;
use crate::arch::{self, mmu};
use crate::mm;
use crate::mm::addr::PhysAddr;
use crate::mm::kstack::KernelStack;
use crate::percpu::{self, MAX_CPUS};
use crate::sync::{Semaphore, SpinLock};
use crate::{bootargs, dtb, info, irq, sched, time, warn};

/// Stack handed to each secondary (becomes its idle thread's stack).
static STACKS: SpinLock<[Option<KernelStack>; MAX_CPUS]> =
    SpinLock::new([const { None }; MAX_CPUS]);
static ONLINE_SIGNAL: Semaphore = Semaphore::new(0);

/// How many secondaries `init` starts (A21-2: one; A21-3 raises it to all).
const START_LIMIT: usize = MAX_CPUS;
const PAGE: u64 = 4096;

/// IPIs of kind `Ipi::Ping` received, per CPU.
static PING_ACKS: [AtomicU32; MAX_CPUS] = [const { AtomicU32::new(0) }; MAX_CPUS];

/// `Ipi::Ping` handler (IRQ context): just counts.
pub fn ipi_ping() {
    PING_ACKS[percpu::id()].fetch_add(1, Ordering::Release);
}

static STRESS_DONE: AtomicU32 = AtomicU32::new(0);

/// A few threads broadcast TLB shootdowns at the same time (they spread over the CPUs): checks
/// that nobody deadlocks and prints the average cost. `smptest` only.
fn tlb_stress() {
    const THREADS: u32 = 4;
    const ITER: u32 = 300;
    let t0 = time::now_ns();
    let hs: Vec<_> = (0..THREADS)
        .filter_map(|_| {
            sched::spawn("tlbtest", || {
                for _ in 0..ITER {
                    mmu::flush_tlb_asid(1);
                }
                STRESS_DONE.fetch_add(1, Ordering::Release);
            })
            .ok()
        })
        .collect();
    while STRESS_DONE.load(Ordering::Acquire) < hs.len() as u32 {
        if time::now_ns() - t0 > 30_000_000_000 {
            warn!("smp: TLB shootdown stress did not finish within 30 s");
            return;
        }
        sched::sleep(Duration::from_millis(1));
    }
    let dt = time::now_ns() - t0;
    info!(
        "smp: {} threads x {} TLB shootdowns in {} ms ({} us each)",
        hs.len(),
        ITER,
        dt / 1_000_000,
        dt / 1000 / (hs.len() as u64 * ITER as u64).max(1)
    );
}

/// Sends a ping to every other online CPU and waits (short, bounded busy-wait, boot time only)
/// for each to count it.
fn ping_test() {
    let me = percpu::id();
    for c in percpu::online_cpus() {
        let i = c.id();
        if i == me {
            continue;
        }
        let before = PING_ACKS[i].load(Ordering::Acquire);
        let t0 = time::now_ns();
        irq::send_ipi(i, irq::Ipi::Ping);
        let mut ok = false;
        while time::now_ns() - t0 < 100_000_000 {
            if PING_ACKS[i].load(Ordering::Acquire) != before {
                ok = true;
                break;
            }
            arch::cpu::pause();
        }
        if ok {
            info!("smp: IPI ping to cpu{} acknowledged after {} us", i, (time::now_ns() - t0) / 1000);
        } else {
            warn!("smp: IPI ping to cpu{} NOT acknowledged within 100 ms", i);
        }
    }
}

/// Starts the secondary CPUs (only with `smptest`, see the module docs).
pub fn init() {
    if bootargs::has("nosmp") {
        return;
    }
    if !bootargs::has("smptest") {
        info!("smp: secondary CPUs stay off until TLB shootdown exists; boot with `smptest` to start one");
        return;
    }
    let Some(tpa) = trampoline_base() else {
        warn!("smp: no usable trampoline pages; running on the boot CPU");
        return;
    };
    let Some(cpus) = dtb::get().find_path("/cpus") else {
        warn!("smp: no /cpus node; running on the boot CPU");
        return;
    };
    // `maxcpus=N`: N CPUs in total, boot CPU included (like Linux); `maxcpus=1` starts no secondary.
    let limit = match bootargs::value("maxcpus") {
        Some(v) => match v.parse::<usize>() {
            Ok(n) => n.saturating_sub(1).min(START_LIMIT),
            Err(_) => {
                warn!("smp: bad maxcpus={}, starting all CPUs", v);
                START_LIMIT
            }
        },
        None => START_LIMIT,
    };
    if limit == 0 {
        info!("smp: maxcpus=1, running on the boot CPU");
        return;
    }
    let me = arch::cpu::hw_id();
    let mut index = 0usize;
    let mut started = 0usize;
    for node in cpus
        .children()
        .filter(|n| n.prop_str("device_type") == Some("cpu"))
    {
        let Some((id, _)) = node.reg().next() else {
            continue;
        };
        if id == me {
            continue;
        }
        if started >= limit {
            break;
        }
        index += 1;
        if index >= MAX_CPUS {
            warn!("smp: more than {} CPUs, ignoring the rest", MAX_CPUS);
            break;
        }
        if start_cpu(index, id as u32, tpa) {
            started += 1;
        }
    }
    info!("smp: {} CPUs online", percpu::online_count());
    ping_test();
    tlb_stress();
}

/// Physical base of the loader's trampoline pages, if they are usable: a sane address below
/// 640 KiB and inside RAM (so the direct map covers it).
fn trampoline_base() -> Option<u64> {
    let tpa = dtb::get().find_path("/cpus")?.prop_u64("maxos,trampoline")?;
    if tpa < 0x1000 || tpa & 0xfff != 0 || tpa + 4 * PAGE > 0xa_0000 {
        warn!("smp: bad trampoline address {:#x}", tpa);
        return None;
    }
    let covered = dtb::get()
        .memory_regions()
        .any(|(base, size)| base <= tpa && tpa + 4 * PAGE <= base + size);
    if !covered {
        warn!("smp: trampoline pages at {:#x} are not in the direct map (not in a memory node)", tpa);
        return None;
    }
    Some(tpa)
}

/// Starts one secondary. Returns whether it reported online within the time limit.
fn start_cpu(index: usize, apic_id: u32, tpa: u64) -> bool {
    let Some(stack) = KernelStack::new() else {
        warn!("smp: cpu{}: no memory for a stack", index);
        return false;
    };
    let stack_top = stack.top() as u64;
    let cr3 = mm::vm::kernel_space().cr3();
    percpu::init_slot(index, apic_id as u64);
    let c = percpu::get(index);
    let boot = Box::new(SecondaryBoot {
        cr3,
        stack_top,
        percpu: core::ptr::from_ref(c) as usize as u64,
        cpu_index: index as u64,
    });
    // Leaked on purpose: a CPU that times out may still read it.
    let boot_va = Box::into_raw(boot) as usize as u64;
    STACKS.lock()[index] = Some(stack);

    let page = PhysAddr::new(tpa as usize).to_virt().as_usize() as *mut u8;
    // SAFETY: `trampoline_base` checked that the four pages at `tpa` are RAM (direct-mapped), and
    // the loader reserved them: nothing else uses them.
    unsafe { build_low_pages(page, tpa, boot_va) };
    fence(Ordering::SeqCst);

    if arch::power::cpu_on(apic_id, tpa).is_err() {
        warn!("smp: cpu{} (apic id {:#x}): INIT/SIPI failed", index, apic_id);
        return false;
    }
    if ONLINE_SIGNAL.acquire_timeout(Duration::from_secs(1)) {
        // A secondary that timed out earlier may have signalled late: confirm it is this one.
        if percpu::online_cpus().any(|c| c.id() == index) {
            return true;
        }
        warn!("smp: cpu{} (apic id {:#x}): online signal came from another CPU", index, apic_id);
        return false;
    }
    // SAFETY: same pages as above; STAGE is a u32 the AP writes (1 real, 2 protected, 3 long).
    let stage = unsafe { read_volatile(page.add(tramp::OFF_STAGE) as *const u32) };
    warn!(
        "smp: cpu{} (apic id {:#x}) did not come online; trampoline stage {} (0 none, 1 real, 2 protected, 3 long)",
        index, apic_id, stage
    );
    false
}

/// Writes the trampoline (patched) into page 0 and its temporary tables into pages 1-3.
///
/// # Safety
/// `base` must be the direct-map address of four writable, unused, 4 KiB pages at physical `tpa`.
unsafe fn build_low_pages(base: *mut u8, tpa: u64, boot_va: u64) {
    let b = tpa as u32;
    let mut code = tramp::CODE;
    let mut put32 = |off: usize, v: u32| code[off..off + 4].copy_from_slice(&v.to_le_bytes());
    put32(tramp::OFF_GDTR + 2, b + tramp::OFF_GDT as u32);
    put32(tramp::OFF_PTR_PROT, b + tramp::OFF_PROT32 as u32);
    put32(tramp::OFF_PTR_LONG, b + tramp::OFF_START64 as u32);
    put32(tramp::OFF_PML4, b + PAGE as u32);
    put32(tramp::OFF_STAGE, 0);
    code[tramp::OFF_BOOT_VA..tramp::OFF_BOOT_VA + 8].copy_from_slice(&boot_va.to_le_bytes());
    code[tramp::OFF_ENTRY_VA..tramp::OFF_ENTRY_VA + 8]
        .copy_from_slice(&secondary_entry_va().to_le_bytes());

    let root = mm::vm::kernel_space().root().to_virt().as_usize() as *const u64;
    // SAFETY: see the function contract; `root` is the final kernel PML4 (512 entries, direct map).
    unsafe {
        write_bytes(base, 0, 4 * PAGE as usize);
        copy_nonoverlapping(code.as_ptr(), base, tramp::LEN);
        let pml4 = base.add(PAGE as usize) as *mut u64;
        let pdpt = base.add(2 * PAGE as usize) as *mut u64;
        let pd = base.add(3 * PAGE as usize) as *mut u64;
        // Upper half (direct map, kernel image) shared with the final tables.
        for i in 256..512 {
            write_volatile(pml4.add(i), read_volatile(root.add(i)));
        }
        write_volatile(pml4, (tpa + 2 * PAGE) | 0x3); // identity 0..512 GiB -> PDPT
        write_volatile(pdpt, (tpa + 3 * PAGE) | 0x3); // -> PD
        write_volatile(pd, 0x83); // 0..2 MiB, P|RW|PS
    }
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
