//! SSE/x87 register file save/restore for user threads (FXSAVE/FXRSTOR, 512 bytes).
//!
//! The kernel is built soft-float and never touches these registers, so they keep the state of
//! the last *user* thread that ran on a CPU while kernel code runs. The scheduler saves a user
//! thread's registers when it is switched out and restores them only when a different user
//! thread runs next on that CPU, or when the thread last ran on another CPU. Kernel threads
//! pay nothing. (AVX state would need XSAVE; not used yet: user code is soft-float too.)

use core::arch::asm;

use super::cpu;

/// FXSAVE area: x87/MMX state, XMM0-15, MXCSR.
#[repr(C, align(16))]
pub struct FpState {
    area: [u8; 512],
}

impl FpState {
    /// Power-on defaults: FCW = 0x037f (all exceptions masked, extended precision),
    /// MXCSR = 0x1f80 (all exceptions masked).
    pub const fn new() -> Self {
        let mut area = [0u8; 512];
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

const _: () = assert!(core::mem::size_of::<FpState>() == 512);

/// Enables x87/SSE for user code on this CPU: CR0.MP=1, EM=0, TS=0; CR4.OSFXSR/OSXMMEXCPT.
pub fn init_cpu() {
    // SAFETY: standard FPU bring-up; only touches FPU-related control bits.
    unsafe {
        let cr0 = (cpu::read_cr0() | cpu::CR0_MP) & !(cpu::CR0_EM | cpu::CR0_TS);
        cpu::write_cr0(cr0);
        cpu::write_cr4(cpu::read_cr4() | cpu::CR4_OSFXSR | cpu::CR4_OSXMMEXCPT);
        asm!("fninit", options(nomem, nostack));
    }
}

/// Stores this CPU's x87/SSE registers into `state`.
///
/// # Safety
/// `state` must be valid for writes and not accessed concurrently.
#[inline]
pub unsafe fn save(state: *mut FpState) {
    // SAFETY: guaranteed by the caller; FXSAVE64 writes exactly 512 bytes at the 16-aligned
    // address.
    unsafe { asm!("fxsave64 [{0}]", in(reg) state, options(nostack, preserves_flags)) };
}

/// Loads this CPU's x87/SSE registers from `state`.
///
/// # Safety
/// `state` must be valid for reads, hold a state written by [`save`] or [`FpState::new`], and
/// not be written concurrently.
#[inline]
pub unsafe fn restore(state: *const FpState) {
    // SAFETY: guaranteed by the caller.
    unsafe { asm!("fxrstor64 [{0}]", in(reg) state, options(nostack, preserves_flags)) };
}
