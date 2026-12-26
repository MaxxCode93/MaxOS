//! Small fork-join pool for `matmul`. The host of the pool spawns the threads (each one runs
//! [`Pool::worker`]) and provides the sleep/wake primitive, so this stays `no_std`.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// Iterations spent spinning before sleeping: jobs arrive hundreds of times per token.
const SPINS: u32 = 20_000;

/// Sleep and wake on a 32-bit word (a futex).
pub trait Waiter: Sync {
    /// Sleeps while `word` still holds `expected`. Spurious returns are fine.
    fn wait(&self, word: &AtomicU32, expected: u32);
    /// Wakes every thread sleeping on `word`.
    fn wake_all(&self, word: &AtomicU32);
}

type Job = *const (dyn Fn(usize) + Sync);

pub struct Pool {
    waiter: &'static dyn Waiter,
    workers: AtomicU32,
    epoch: AtomicU32,
    done: AtomicU32,
    next: AtomicUsize,
    parts: AtomicUsize,
    min_work: AtomicUsize,
    busy: AtomicBool,
    job: UnsafeCell<Option<Job>>,
}

// SAFETY: `job` is written only by the single caller holding `busy`, before the `epoch` bump
// that publishes it, and read by workers only between that bump and their `done` increment.
unsafe impl Sync for Pool {}

impl Pool {
    pub const fn new(waiter: &'static dyn Waiter) -> Self {
        Self {
            waiter,
            workers: AtomicU32::new(0),
            epoch: AtomicU32::new(0),
            done: AtomicU32::new(0),
            next: AtomicUsize::new(0),
            parts: AtomicUsize::new(0),
            min_work: AtomicUsize::new(32 * 1024),
            busy: AtomicBool::new(false),
            job: UnsafeCell::new(None),
        }
    }

    /// Counts one thread that runs (or will run) [`Self::worker`]. Call before the first job.
    pub fn add_worker(&self) {
        self.workers.fetch_add(1, Ordering::SeqCst);
    }

    /// Threads that work on a job, the caller included.
    pub fn threads(&self) -> usize {
        self.workers.load(Ordering::SeqCst) as usize + 1
    }

    /// Smallest `rows * cols` worth splitting.
    pub fn min_work(&self) -> usize {
        self.min_work.load(Ordering::Relaxed)
    }

    pub fn set_min_work(&self, work: usize) {
        self.min_work.store(work, Ordering::Relaxed);
    }

    fn wait_change(&self, word: &AtomicU32, old: u32) -> u32 {
        let mut spins = 0;
        loop {
            let now = word.load(Ordering::Acquire);
            if now != old {
                return now;
            }
            if spins < SPINS {
                spins += 1;
                core::hint::spin_loop();
            } else {
                self.waiter.wait(word, old);
            }
        }
    }

    fn take_parts(&self, f: &(dyn Fn(usize) + Sync)) {
        let parts = self.parts.load(Ordering::Relaxed);
        loop {
            let i = self.next.fetch_add(1, Ordering::Relaxed);
            if i >= parts {
                break;
            }
            f(i);
        }
    }

    /// Body of a pool thread. Never returns.
    pub fn worker(&self) -> ! {
        let mut seen = 0;
        loop {
            seen = self.wait_change(&self.epoch, seen);
            // SAFETY: published by the `epoch` bump just observed; `run` does not return (so
            // the closure stays alive) until this thread has incremented `done`.
            if let Some(job) = unsafe { *self.job.get() } {
                // SAFETY: see above.
                self.take_parts(unsafe { &*job });
            }
            self.done.fetch_add(1, Ordering::AcqRel);
            self.waiter.wake_all(&self.done);
        }
    }

    /// Calls `f(0..parts)`, each index exactly once, and returns when all have finished.
    pub fn run(&self, parts: usize, f: &(dyn Fn(usize) + Sync)) {
        let workers = self.workers.load(Ordering::SeqCst);
        if workers == 0 || self.busy.swap(true, Ordering::Acquire) {
            (0..parts).for_each(f);
            return;
        }
        // SAFETY: only erases the lifetime; the pointer is not used after `run` returns.
        let job = unsafe {
            core::mem::transmute::<*const (dyn Fn(usize) + Sync + '_), Job>(f)
        };
        // SAFETY: we hold `busy` and every worker has finished the previous job.
        unsafe { *self.job.get() = Some(job) };
        self.parts.store(parts, Ordering::Relaxed);
        self.next.store(0, Ordering::Relaxed);
        self.done.store(0, Ordering::Relaxed);
        self.epoch.fetch_add(1, Ordering::Release);
        self.waiter.wake_all(&self.epoch);
        self.take_parts(f);
        let mut done = self.done.load(Ordering::Acquire);
        while done != workers {
            done = self.wait_change(&self.done, done);
        }
        self.busy.store(false, Ordering::Release);
    }
}
