//! Minimal `no_std` replacement for `thread_local!` using a spinlock-guarded `UnsafeCell`.
#![allow(dead_code)]

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct LocalSlot<T> {
    lock: AtomicBool,
    init: fn() -> T,
    val: UnsafeCell<Option<T>>,
}

unsafe impl<T: Send> Sync for LocalSlot<T> {}
unsafe impl<T> Sync for LocalSlotWrapper<T> {}

pub(crate) struct LocalSlotWrapper<T>(pub(crate) LocalSlot<T>);

impl<T> LocalSlotWrapper<T> {
    pub(crate) const fn new(init: fn() -> T) -> Self {
        Self(LocalSlot {
            lock: AtomicBool::new(false),
            init,
            val: UnsafeCell::new(None),
        })
    }

    pub(crate) fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        while self
            .0
            .lock
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        let slot = unsafe { &mut *self.0.val.get() };
        if slot.is_none() {
            *slot = Some((self.0.init)());
        }
        let res = f(slot.as_ref().unwrap());
        self.0.lock.store(false, Ordering::Release);
        res
    }
}

impl<V: Copy> LocalSlotWrapper<core::cell::Cell<V>> {
    pub(crate) fn get(&self) -> V {
        self.with(|c| c.get())
    }

    pub(crate) fn set(&self, val: V) {
        self.with(|c| c.set(val));
    }
}
