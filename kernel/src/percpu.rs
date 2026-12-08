//! Per-CPU data, reached through the GS base (`arch::cpu::percpu_ptr`).
//!
//! Threads migrate between CPUs (see `sched`), so `this()` / `id()` name the CPU the caller
//! runs on only while it cannot be preempted and moved: with IRQs masked (IRQ handlers, the
//! scheduler, spinlock sections) or in a pinned thread (idle threads, `sched::spawn_on`).
//! Elsewhere the result is a hint (fine for log prefixes, wrong for touching per-CPU state).

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::arch::cpu;
use crate::mm::heap::CpuCache as HeapCache;
use crate::sched::CpuSched;
use crate::time::timer::CpuTimers;

pub const MAX_CPUS: usize = 8;
/// Padding unit: x86_64 lines are 64 bytes; 128 also covers the adjacent-line prefetcher.
pub const CACHE_LINE: usize = 128;

/// One CPU's block. Aligned and padded to [`CACHE_LINE`] bytes, so no line holds two CPUs'
/// data, nor this block and whatever static the linker puts after [`CPUS`]: each CPU writes
/// its block constantly (heap caches, run queue), and the kernel's atomics are exclusive
/// load/store pairs (no LSE), whose reservation another CPU's write to the same line breaks.
/// With 728-byte blocks, CPU 7's heap counters shared a line with the console lock's ticket
/// words: taking that free lock took up to 2.3 ms on CPU 0 (IRQs masked) while CPU 7 used
/// the heap, and both sides ran at half speed.
#[repr(C, align(128))]
pub struct PerCpu {
    id: AtomicUsize,
    hw_id: AtomicU64,
    online: AtomicBool,
    pub sched: CpuSched,
    pub timers: CpuTimers,
    /// This CPU's kernel heap caches (touched only by this CPU, with IRQs masked).
    pub heap: HeapCache,
}

/// All per-CPU blocks. `CPUS[0]` is installed by `arch::boot::init_boot_cpu`.
pub static CPUS: [PerCpu; MAX_CPUS] = [const { PerCpu::new() }; MAX_CPUS];
// A type's size is a multiple of its alignment: blocks end on a line boundary too.
const _: () = assert!(core::mem::align_of::<PerCpu>() == CACHE_LINE);

static ONLINE: AtomicUsize = AtomicUsize::new(0);

impl PerCpu {
    const fn new() -> Self {
        Self {
            id: AtomicUsize::new(0),
            hw_id: AtomicU64::new(0),
            online: AtomicBool::new(false),
            sched: CpuSched::new(),
            timers: CpuTimers::new(),
            heap: HeapCache::new(),
        }
    }

    #[inline]
    pub fn id(&self) -> usize {
        self.id.load(Ordering::Relaxed)
    }

    /// Hardware identity of this CPU (its APIC ID).
    pub fn hw_id(&self) -> u64 {
        self.hw_id.load(Ordering::Relaxed)
    }

    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Acquire)
    }
}

/// This CPU's block.
#[inline(always)]
pub fn this() -> &'static PerCpu {
    // SAFETY: the arch block of this CPU always holds a pointer into `CPUS` (installed by
    // `arch::exceptions::init_cpu` before any Rust code uses per-CPU data) and `CPUS` is 'static.
    unsafe { &*(cpu::percpu_ptr() as *const PerCpu) }
}

#[inline(always)]
pub fn id() -> usize {
    this().id()
}

pub fn get(cpu: usize) -> &'static PerCpu {
    &CPUS[cpu]
}

/// Number of CPUs that completed bring-up.
pub fn online_count() -> usize {
    ONLINE.load(Ordering::Acquire)
}

pub fn online_cpus() -> impl Iterator<Item = &'static PerCpu> {
    CPUS.iter().filter(|c| c.is_online())
}

/// Fills in the identity of CPU slot `index` (`hw_id` = its APIC ID). Returns the block (not
/// yet marked online).
pub fn init_slot(index: usize, hw_id: u64) -> &'static PerCpu {
    let c = &CPUS[index];
    c.id.store(index, Ordering::Relaxed);
    c.hw_id.store(hw_id, Ordering::Relaxed);
    c
}

pub fn mark_online(c: &PerCpu) {
    c.online.store(true, Ordering::Release);
    ONLINE.fetch_add(1, Ordering::AcqRel);
}
