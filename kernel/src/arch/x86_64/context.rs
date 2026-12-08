//! Kernel thread context switch.
//!
//! Only callee-saved state is switched here (the switch is a function call): `rbx rbp r12-r15`,
//! the stack pointer and the resume address. Caller-saved and exception state already lives on
//! the thread's own stack. FP/SSE state is NOT switched: the kernel is soft-float; user threads
//! save/restore it around switches (see `fpu`). The user TLS base (FS) is switched by
//! [`switch`] with `wrmsr`, and only when it differs between the two threads.

use core::arch::global_asm;

/// Callee-saved registers of a switched-out thread. Layout shared with `cpu_switch_to`.
#[repr(C)]
#[derive(Default, Debug)]
pub struct Context {
    pub rbx: u64,
    pub rbp: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rsp: u64,
    /// Where the thread resumes: `thread_trampoline` for a new thread, the `ret` at the end of
    /// `cpu_switch_to` for a thread that was switched out.
    pub rip: u64,
    /// User TLS base (FS), switched with the thread. Kept in memory so the switch needs no
    /// `rdmsr`: whoever changes the running thread's FS base must update this field too.
    pub fs_base: u64,
}

impl Context {
    /// Context for a new thread: starts in `thread_trampoline`, which calls
    /// `thread_start(arg0, arg1)` on the given stack (`stack_top` must be 16-byte aligned).
    pub fn new_thread(stack_top: usize, arg0: usize, arg1: usize) -> Self {
        debug_assert!(stack_top.is_multiple_of(16));
        Self {
            rbx: arg0 as u64,
            r12: arg1 as u64,
            rsp: stack_top as u64,
            rip: thread_trampoline as *const () as u64,
            ..Self::default()
        }
    }

    /// Records a new user TLS base for this thread (the caller also applies it with
    /// `cpu::set_fs_base` when this is the running thread).
    pub fn set_tls(&mut self, v: u64) {
        self.fs_base = v;
    }
}

global_asm!(
    r#"
.section .text
.global cpu_switch_to
cpu_switch_to:
    // rdi = prev, rsi = next
    mov     [rdi + 0], rbx
    mov     [rdi + 8], rbp
    mov     [rdi + 16], r12
    mov     [rdi + 24], r13
    mov     [rdi + 32], r14
    mov     [rdi + 40], r15
    mov     [rdi + 48], rsp
    lea     rax, [rip + 2f]
    mov     [rdi + 56], rax
    mov     rbx, [rsi + 0]
    mov     rbp, [rsi + 8]
    mov     r12, [rsi + 16]
    mov     r13, [rsi + 24]
    mov     r14, [rsi + 32]
    mov     r15, [rsi + 40]
    mov     rsp, [rsi + 48]
    jmp     [rsi + 56]
2:
    ret

.global thread_trampoline
thread_trampoline:
    mov     rdi, rbx
    mov     rsi, r12
    xor     ebp, ebp                // terminate frame-pointer chains
    call    thread_start
    ud2
"#
);

unsafe extern "C" {
    fn cpu_switch_to(prev: *mut Context, next: *const Context);
    fn thread_trampoline();
}

/// Saves the current callee-saved state into `prev` and resumes `next`.
///
/// # Safety
/// IRQs must be masked; `prev` must be the running thread's context and `next` a context that
/// was saved by this function or built with [`Context::new_thread`], whose stack is still alive.
#[inline(always)]
pub unsafe fn switch(prev: *mut Context, next: *const Context) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (p, n) = (&*prev, &*next);
        if p.fs_base != n.fs_base {
            super::cpu::wrmsr(super::cpu::MSR_FS_BASE, n.fs_base);
        }
        cpu_switch_to(prev, next)
    }
}
