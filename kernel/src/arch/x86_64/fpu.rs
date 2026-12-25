//! x87/SSE/AVX register file save/restore for user threads.
//!
//! Uses `XSAVE64`/`XRSTOR64` (832 bytes: legacy 512 + 64-byte XSAVE header + 256-byte YMM0-15
//! upper halves) when CPUID reports `XSAVE` + `AVX`, enabling AVX/AVX2/FMA in userland.
//! Falls back to `FXSAVE64`/`FXRSTOR64` on CPUs without XSAVE+AVX.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

use super::cpu;

/// XCR0 mask for x87 (bit 0) + SSE (bit 1) + AVX (bit 2).
const XCR0_AVX_MASK: u32 = 0b111;

static XSAVE_ENABLED: AtomicBool = AtomicBool::new(false);

/// XSAVE area (64-byte aligned): 512-byte legacy + 64-byte header + 256-byte YMM0-15 high.
#[repr(C, align(64))]
pub struct FpState {
    area: [u8; 832],
}

impl FpState {
    /// Power-on defaults: FCW = 0x037f (all exceptions masked, extended precision),
    /// MXCSR = 0x1f80 (all exceptions masked), XSTATE_BV = 0 (init state for XRSTOR).
    pub const fn new() -> Self {
        let mut area = [0u8; 832];
        area[0] = 0x7f;
        area[1] = 0x03;
        area[24] = 0x80;
        area[25] = 0x1f;
        Self { area }
    }
}

impl Default for FpState {
    fn default() -> Self {
        Self::new()
    }
}

const _: () = assert!(core::mem::size_of::<FpState>() == 832);

/// Enables x87/SSE (and AVX via XSAVE/XCR0 when supported) for user code on this CPU.
pub fn init_cpu() {
    let leaf1 = cpu::cpuid(1, 0);
    let has_xsave = (leaf1.ecx & (1 << 26)) != 0;
    let has_avx = (leaf1.ecx & (1 << 28)) != 0;

    // SAFETY: standard FPU/XSAVE bring-up; only touches FPU/XSAVE control bits.
    unsafe {
        let cr0 = (cpu::read_cr0() | cpu::CR0_MP) & !(cpu::CR0_EM | cpu::CR0_TS);
        cpu::write_cr0(cr0);
        let mut cr4 = cpu::read_cr4() | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT;
        if has_xsave && has_avx {
            cr4 |= cpu::CR4_OSXSAVE;
        }
        cpu::write_cr4(cr4);
        asm!("fninit", options(nomem, nostack));

        if has_xsave && has_avx {
            asm!(
                "xsetbv",
                in("ecx") 0u32,
                in("eax") XCR0_AVX_MASK,
                in("edx") 0u32,
                options(nomem, nostack)
            );
            XSAVE_ENABLED.store(true, Ordering::Release);
        }
    }
}

/// Stores this CPU's x87/SSE(/AVX) registers into `state`.
///
/// # Safety
/// `state` must be valid for writes and not accessed concurrently.
#[inline]
pub unsafe fn save(state: *mut FpState) {
    if XSAVE_ENABLED.load(Ordering::Relaxed) {
        // SAFETY: guaranteed by the caller; `FpState` is 64-byte aligned and 832 bytes,
        // sufficient for XCR0 = 0b111 (x87 + SSE + AVX).
        unsafe {
            asm!(
                "xsave64 [{0}]",
                in(reg) state,
                in("eax") XCR0_AVX_MASK,
                in("edx") 0u32,
                options(nostack, preserves_flags)
            );
        }
    } else {
        // SAFETY: guaranteed by the caller; FXSAVE64 writes 512 bytes at 16-aligned address.
        unsafe { asm!("fxsave64 [{0}]", in(reg) state, options(nostack, preserves_flags)) };
    }
}

/// Loads this CPU's x87/SSE(/AVX) registers from `state`.
///
/// # Safety
/// `state` must be valid for reads, hold a state written by [`save`] or [`FpState::new`], and
/// not be written concurrently.
#[inline]
pub unsafe fn restore(state: *const FpState) {
    if XSAVE_ENABLED.load(Ordering::Relaxed) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            asm!(
                "xrstor64 [{0}]",
                in(reg) state,
                in("eax") XCR0_AVX_MASK,
                in("edx") 0u32,
                options(nostack, preserves_flags)
            );
        }
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { asm!("fxrstor64 [{0}]", in(reg) state, options(nostack, preserves_flags)) };
    }
}
