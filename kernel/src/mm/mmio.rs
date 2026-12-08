//! Typed access to memory-mapped device registers.
//!
//! Every accessor is one volatile load/store of the access width, so the compiler cannot merge,
//! split or reorder register accesses (x86 `mov` is naturally atomic for aligned accesses).

use crate::mm::addr::VirtAddr;

/// A mapped MMIO window. Cheap to copy; bounds-checked accessors.
#[derive(Clone, Copy, Debug)]
pub struct MmioRegion {
    base: usize,
    len: usize,
}

macro_rules! accessors {
    ($($read:ident, $write:ident, $t:ty);* $(;)?) => {$(
        #[inline]
        pub fn $read(&self, off: usize) -> $t {
            let a = self.addr(off, core::mem::size_of::<$t>());
            // SAFETY: `a` is inside the mapped device window and aligned (checked by `addr`).
            unsafe { (a as *const $t).read_volatile() }
        }

        #[inline]
        pub fn $write(&self, off: usize, val: $t) {
            let a = self.addr(off, core::mem::size_of::<$t>());
            // SAFETY: as in the read accessor.
            unsafe { (a as *mut $t).write_volatile(val) }
        }
    )*};
}

impl MmioRegion {
    /// # Safety
    /// `[base, base+len)` must be mapped as device memory for the lifetime of the kernel (or of
    /// every copy of the returned value).
    pub const unsafe fn from_raw(base: usize, len: usize) -> Self {
        Self { base, len }
    }

    pub fn base(&self) -> VirtAddr {
        VirtAddr::new(self.base)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Sub-window `[off, off+len)`.
    pub fn subregion(&self, off: usize, len: usize) -> MmioRegion {
        assert!(
            off.checked_add(len).is_some_and(|e| e <= self.len),
            "MMIO subregion out of bounds"
        );
        MmioRegion {
            base: self.base + off,
            len,
        }
    }

    #[inline(always)]
    fn addr(&self, off: usize, size: usize) -> usize {
        assert!(
            off + size <= self.len && off.is_multiple_of(size),
            "MMIO access out of bounds/misaligned"
        );
        self.base + off
    }

    accessors! {
        read8, write8, u8;
        read16, write16, u16;
        read32, write32, u32;
        read64, write64, u64;
    }
}
