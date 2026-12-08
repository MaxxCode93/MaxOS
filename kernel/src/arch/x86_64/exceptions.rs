//! GDT, TSS, IDT, the [`TrapFrame`] and the entry/exit paths for exceptions, interrupts and
//! system calls.
//!
//! Every entry saves a full `TrapFrame` on the current kernel stack. For entries from user mode
//! that is the top of the thread's kernel stack (`TSS.rsp0` = `ArchCpu.kstack_top`), so a user
//! thread's saved state always sits at `kstack_top - size_of::<TrapFrame>()`, exactly as on
//! arm64.
//!
//! * Exceptions (vectors 0-31): from user mode they go to `proc::user_fault`; from kernel mode
//!   a page fault inside the user-copy routines is offered to `proc::kernel_fault_fixup`,
//!   everything else is fatal. `#DF` and `#NMI`/`#MC` run on their own IST stacks, so a kernel
//!   stack overflow (the guard page faults while pushing the exception frame) ends in a
//!   readable panic instead of a triple fault.
//! * Interrupts (vectors 32-255) go to `irq::dispatch(vector)`.
//! * System calls use `syscall` (LSTAR → `syscall_entry`), which builds the same frame with
//!   the pseudo-vector [`SYSCALL_VECTOR`] and returns with `iretq` (a `sysret` fast path can
//!   come later). ABI: number in `rax`, arguments `rdi rsi rdx r10 r8 r9`, result in `rax`;
//!   `rcx` and `r11` are clobbered by the instruction.
//! * GS base: in kernel mode it points at this CPU's [`ArchCpu`]; `swapgs` on every
//!   user↔kernel transition (decided by the saved CS).

use core::arch::global_asm;
use core::cell::UnsafeCell;
use core::fmt;

use super::cpu;
use crate::percpu::MAX_CPUS;

// GDT selectors. The order (kernel code, kernel data, user data, user code) is what
// SYSRET needs: STAR[63:48] = 0x10 gives SS = 0x18|3 and CS = 0x20|3.
pub const KERNEL_CS: u16 = 0x08;
pub const KERNEL_DS: u16 = 0x10;
pub const USER_DS: u16 = 0x18 | 3;
pub const USER_CS: u16 = 0x20 | 3;
const TSS_SEL: u16 = 0x28;

/// Pseudo-vector recorded in the frame of a `syscall` entry.
pub const SYSCALL_VECTOR: u64 = 0x80;

const IST_SIZE: usize = 16 * 1024;
const IST_DF: u8 = 1;
const IST_NMI_MCE: u8 = 2;

/// Exception vector numbers.
pub mod vec {
    pub const DIVIDE: u64 = 0;
    pub const DEBUG: u64 = 1;
    pub const NMI: u64 = 2;
    pub const BREAKPOINT: u64 = 3;
    pub const OVERFLOW: u64 = 4;
    pub const BOUND: u64 = 5;
    pub const INVALID_OPCODE: u64 = 6;
    pub const DEVICE_NA: u64 = 7;
    pub const DOUBLE_FAULT: u64 = 8;
    pub const INVALID_TSS: u64 = 10;
    pub const SEGMENT_NP: u64 = 11;
    pub const STACK_FAULT: u64 = 12;
    pub const GENERAL_PROTECTION: u64 = 13;
    pub const PAGE_FAULT: u64 = 14;
    pub const X87: u64 = 16;
    pub const ALIGNMENT: u64 = 17;
    pub const MACHINE_CHECK: u64 = 18;
    pub const SIMD: u64 = 19;
}

pub fn vector_name(v: u64) -> &'static str {
    match v {
        0 => "divide error",
        1 => "debug",
        2 => "NMI",
        3 => "breakpoint",
        4 => "overflow",
        5 => "bound range exceeded",
        6 => "invalid opcode",
        7 => "device not available",
        8 => "double fault",
        10 => "invalid TSS",
        11 => "segment not present",
        12 => "stack-segment fault",
        13 => "general protection fault",
        14 => "page fault",
        16 => "x87 floating-point error",
        17 => "alignment check",
        18 => "machine check",
        19 => "SIMD floating-point error",
        21 => "control protection",
        0x80 => "system call",
        _ if v < 32 => "reserved exception",
        _ => "interrupt",
    }
}

/// Register state saved on entry. Layout is shared with the assembly below: the 15 general
/// registers are pushed by the common stub (`rax` first), `vector`/`error` by the per-vector
/// stub, the rest by the CPU (`ss rsp rflags cs rip`, always, in 64-bit mode).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    /// Hardware error code, or 0 for vectors that have none.
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

pub const TRAP_FRAME_SIZE: usize = core::mem::size_of::<TrapFrame>();
const _: () = assert!(TRAP_FRAME_SIZE == 176 && TRAP_FRAME_SIZE.is_multiple_of(16));

/// RFLAGS for a new user thread: IF set, reserved bit 1.
const RFLAGS_USER: u64 = 0x202;

impl TrapFrame {
    /// Builds a frame that `return_to_user` turns into a jump to `entry` in user mode with
    /// stack `sp` and `rdi = arg`.
    pub fn new_user(entry: u64, sp: u64, arg: u64) -> Self {
        Self {
            rip: entry,
            rsp: sp,
            rflags: RFLAGS_USER,
            cs: USER_CS as u64,
            ss: USER_DS as u64,
            rdi: arg,
            ..Default::default()
        }
    }

    /// True if the entry came from user mode.
    pub fn is_from_user(&self) -> bool {
        self.cs & 3 == 3
    }

    /// Program counter at the time of the entry (for a fault: the faulting instruction).
    pub fn pc(&self) -> u64 {
        self.rip
    }

    pub fn set_pc(&mut self, pc: u64) {
        self.rip = pc;
    }

    pub fn sp(&self) -> u64 {
        self.rsp
    }

    /// Hardware error code / syndrome, for diagnostics.
    pub fn fault_code(&self) -> u64 {
        self.error
    }

    pub fn syscall_nr(&self) -> u64 {
        self.rax
    }

    /// System call argument `i` (0..=5): `rdi rsi rdx r10 r8 r9`.
    pub fn arg(&self, i: usize) -> u64 {
        match i {
            0 => self.rdi,
            1 => self.rsi,
            2 => self.rdx,
            3 => self.r10,
            4 => self.r8,
            5 => self.r9,
            _ => 0,
        }
    }

    pub fn set_ret(&mut self, v: u64) {
        self.rax = v;
    }
}

/// Decoded page-fault (or other exception) information.
#[derive(Clone, Copy, Debug)]
pub struct FaultInfo {
    pub vector: u64,
    /// Faulting address (CR2) for page faults, 0 otherwise.
    pub addr: u64,
    pub write: bool,
    /// Instruction fetch.
    pub exec: bool,
    /// The access came from user mode.
    pub user: bool,
    /// Page fault on a missing translation (P=0): the case lazy commit can resolve. A fault
    /// with P=1 is a protection violation.
    pub not_present: bool,
    pub reserved_bit: bool,
    pub error: u64,
}

impl FaultInfo {
    pub fn from_frame(tf: &TrapFrame, cr2: u64) -> Self {
        let e = tf.error;
        let pf = tf.vector == vec::PAGE_FAULT;
        Self {
            vector: tf.vector,
            addr: if pf { cr2 } else { 0 },
            write: pf && e & 2 != 0,
            exec: pf && e & 16 != 0,
            user: pf && e & 4 != 0,
            not_present: pf && e & 1 == 0,
            reserved_bit: pf && e & 8 != 0,
            error: e,
        }
    }

    pub fn is_page_fault(&self) -> bool {
        self.vector == vec::PAGE_FAULT
    }

    pub fn kind(&self) -> &'static str {
        if !self.is_page_fault() {
            vector_name(self.vector)
        } else if self.reserved_bit {
            "reserved bit"
        } else if self.not_present {
            "translation"
        } else {
            "permission"
        }
    }
}

impl fmt::Display for TrapFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "  vector {:#04x} ({})  error {:#x}  cs {:#06x}  ss {:#06x}",
            self.vector,
            vector_name(self.vector),
            self.error,
            self.cs,
            self.ss
        )?;
        writeln!(
            f,
            "  rip {:#018x}  rsp {:#018x}  rflags {:#010x}",
            self.rip, self.rsp, self.rflags
        )?;
        writeln!(
            f,
            "  rax {:#018x}  rbx {:#018x}  rcx {:#018x}",
            self.rax, self.rbx, self.rcx
        )?;
        writeln!(
            f,
            "  rdx {:#018x}  rsi {:#018x}  rdi {:#018x}",
            self.rdx, self.rsi, self.rdi
        )?;
        writeln!(
            f,
            "  rbp {:#018x}  r8  {:#018x}  r9  {:#018x}",
            self.rbp, self.r8, self.r9
        )?;
        writeln!(
            f,
            "  r10 {:#018x}  r11 {:#018x}  r12 {:#018x}",
            self.r10, self.r11, self.r12
        )?;
        write!(
            f,
            "  r13 {:#018x}  r14 {:#018x}  r15 {:#018x}",
            self.r13, self.r14, self.r15
        )
    }
}

// ---------------------------------------------------------------------------------------------
// Per-CPU architecture block: GDT, TSS, IDT, IST stacks. GS base points at it in kernel mode.

#[repr(C, packed)]
struct Tss {
    _r0: u32,
    rsp: [u64; 3],
    _r1: u64,
    ist: [u64; 7],
    _r2: u64,
    _r3: u16,
    iomap_base: u16,
}

const _: () = assert!(core::mem::size_of::<Tss>() == 104);

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    off_lo: u16,
    sel: u16,
    ist: u8,
    attr: u8,
    off_mid: u16,
    off_hi: u32,
    _zero: u32,
}

impl IdtEntry {
    const MISSING: Self = Self {
        off_lo: 0,
        sel: 0,
        ist: 0,
        attr: 0,
        off_mid: 0,
        off_hi: 0,
        _zero: 0,
    };

    fn gate(handler: u64, ist: u8) -> Self {
        Self {
            off_lo: handler as u16,
            sel: KERNEL_CS,
            ist,
            // present, DPL 0, 64-bit interrupt gate (clears IF on entry).
            attr: 0x8e,
            off_mid: (handler >> 16) as u16,
            off_hi: (handler >> 32) as u32,
            _zero: 0,
        }
    }
}

#[repr(C, align(16))]
struct IstStack([u8; IST_SIZE]);

/// Field offsets 0, 8, 16, 24 are used by the assembly (`gs:[..]`) and `cpu::percpu_ptr`.
#[repr(C, align(64))]
pub struct ArchCpu {
    self_ptr: usize,
    scratch_rsp: usize,
    kstack_top: usize,
    percpu: usize,
    gdt: [u64; 7],
    tss: Tss,
    idt: [IdtEntry; 256],
    df_stack: IstStack,
    nmi_stack: IstStack,
}

struct ArchCpus(UnsafeCell<[ArchCpu; MAX_CPUS]>);

// SAFETY: each CPU only touches its own `ArchCpu` (through GS), after the one-time
// initialisation by that CPU itself (or by the boot CPU before the AP starts).
unsafe impl Sync for ArchCpus {}

static ARCH_CPUS: ArchCpus = ArchCpus(UnsafeCell::new(
    [const {
        ArchCpu {
            self_ptr: 0,
            scratch_rsp: 0,
            kstack_top: 0,
            percpu: 0,
            gdt: [0; 7],
            tss: Tss {
                _r0: 0,
                rsp: [0; 3],
                _r1: 0,
                ist: [0; 7],
                _r2: 0,
                _r3: 0,
                iomap_base: 0,
            },
            idt: [IdtEntry::MISSING; 256],
            df_stack: IstStack([0; IST_SIZE]),
            nmi_stack: IstStack([0; IST_SIZE]),
        }
    }; MAX_CPUS],
));

#[repr(C, packed)]
struct DescPtr {
    limit: u16,
    base: u64,
}

unsafe extern "C" {
    static isr_stubs: u8;
    fn syscall_entry();
    fn return_to_user_asm(tf: *const TrapFrame) -> !;
}

/// Brings up the architecture state of CPU `index` on that CPU: GDT, TSS, IDT, GS base,
/// `syscall`/`sysret`, NX, write protection, SMEP, FPU. `percpu` is the address of the
/// kernel's `PerCpu` block for this CPU (returned by `cpu::percpu_ptr`).
///
/// Must run before anything else uses per-CPU data, with IRQs masked, on the CPU itself.
pub fn init_cpu(index: usize, percpu: usize) {
    assert!(index < MAX_CPUS);
    // SAFETY: `index` is this CPU's own slot and nothing else touches it yet.
    let c = unsafe { &mut (*ARCH_CPUS.0.get())[index] };
    c.self_ptr = c as *mut ArchCpu as usize;
    c.percpu = percpu;
    c.kstack_top = 0;

    c.gdt[0] = 0;
    c.gdt[1] = 0x00af_9a00_0000_ffff; // kernel code, 64-bit
    c.gdt[2] = 0x00cf_9200_0000_ffff; // kernel data
    c.gdt[3] = 0x00cf_f200_0000_ffff; // user data
    c.gdt[4] = 0x00af_fa00_0000_ffff; // user code, 64-bit
    let tss_base = &c.tss as *const Tss as u64;
    let limit = (core::mem::size_of::<Tss>() - 1) as u64;
    c.gdt[5] = (limit & 0xffff)
        | ((tss_base & 0xff_ffff) << 16)
        | (0x89u64 << 40)
        | (((limit >> 16) & 0xf) << 48)
        | (((tss_base >> 24) & 0xff) << 56);
    c.gdt[6] = tss_base >> 32;

    c.tss.rsp = [0; 3];
    c.tss.ist = [0; 7];
    c.tss.ist[IST_DF as usize - 1] = c.df_stack.0.as_ptr() as u64 + IST_SIZE as u64;
    c.tss.ist[IST_NMI_MCE as usize - 1] = c.nmi_stack.0.as_ptr() as u64 + IST_SIZE as u64;
    c.tss.iomap_base = core::mem::size_of::<Tss>() as u16;

    // The stub table is `256 * 16` bytes of code emitted below; only its address is taken.
    let stubs = &raw const isr_stubs as u64;
    for (v, e) in c.idt.iter_mut().enumerate() {
        let ist = match v as u64 {
            vec::DOUBLE_FAULT => IST_DF,
            vec::NMI | vec::MACHINE_CHECK => IST_NMI_MCE,
            _ => 0,
        };
        *e = IdtEntry::gate(stubs + 16 * v as u64, ist);
    }

    let gdtr = DescPtr {
        limit: (core::mem::size_of_val(&c.gdt) - 1) as u16,
        base: c.gdt.as_ptr() as u64,
    };
    let idtr = DescPtr {
        limit: (core::mem::size_of_val(&c.idt) - 1) as u16,
        base: c.idt.as_ptr() as u64,
    };
    // SAFETY: the descriptor tables are `'static` per-CPU memory filled in above. Reloading CS
    // through a far return and the data segments with the new selectors is the standard
    // sequence; loading a null GS selector clears the GS base, so it is written afterwards.
    unsafe {
        core::arch::asm!(
            "lgdt [{gdtr}]",
            "push {kcs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ax, {kds}",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "xor eax, eax",
            "mov fs, ax",
            "mov gs, ax",
            "ltr {tss:x}",
            "lidt [{idtr}]",
            gdtr = in(reg) &gdtr,
            idtr = in(reg) &idtr,
            kcs = const KERNEL_CS as u64,
            kds = const KERNEL_DS,
            tss = in(reg) TSS_SEL,
            tmp = out(reg) _,
            out("eax") _,
            options(preserves_flags),
        );
        cpu::wrmsr(cpu::MSR_GS_BASE, c.self_ptr as u64);
        cpu::wrmsr(cpu::MSR_KERNEL_GS_BASE, 0);

        // syscall/sysret: EFER.SCE + NXE, selectors, entry point, RFLAGS bits cleared on entry
        // (IF, TF, DF, IOPL, NT, RF, AC).
        cpu::wrmsr(cpu::MSR_EFER, cpu::rdmsr(cpu::MSR_EFER) | 1 | (1 << 11));
        cpu::wrmsr(cpu::MSR_STAR, (0x10u64 << 48) | ((KERNEL_CS as u64) << 32));
        cpu::wrmsr(cpu::MSR_LSTAR, syscall_entry as *const () as u64);
        cpu::wrmsr(cpu::MSR_SFMASK, 0x0004_7700);

        // Kernel writes honour read-only pages; the kernel never executes user pages.
        cpu::write_cr0(cpu::read_cr0() | cpu::CR0_WP);
        if cpu::has_smep() {
            cpu::write_cr4(cpu::read_cr4() | cpu::CR4_SMEP);
        }
    }
    super::fpu::init_cpu();
}

/// Turns on SMAP on this CPU (every CPU must call it). Only after the user-copy routines
/// bracket their accesses with `cpu::user_access_begin/end`.
pub fn enable_smap() -> bool {
    if !cpu::has_smap() {
        return false;
    }
    cpu::SMAP_ON.store(true, core::sync::atomic::Ordering::Relaxed);
    // SAFETY: SMAP only adds a restriction on supervisor accesses to user pages.
    unsafe { cpu::write_cr4(cpu::read_cr4() | cpu::CR4_SMAP) };
    true
}

#[inline(always)]
fn this_arch() -> *mut ArchCpu {
    let v: usize;
    // SAFETY: GS base points at this CPU's `ArchCpu` once `init_cpu` ran.
    unsafe {
        core::arch::asm!("mov {0}, gs:[0]", out(reg) v, options(nostack, preserves_flags, readonly))
    };
    v as *mut ArchCpu
}

/// Sets the stack the CPU switches to on the next entry from user mode (the top of the
/// current thread's kernel stack, 16-byte aligned). The scheduler calls it on every switch to
/// a user thread, with IRQs masked.
pub fn set_kernel_stack(top: usize) {
    debug_assert!(top.is_multiple_of(16));
    let c = this_arch();
    // SAFETY: `c` is this CPU's own block; IRQs are masked by the caller, so no entry reads
    // these fields while they change. `tss` is packed: write through a raw pointer.
    unsafe {
        (*c).kstack_top = top;
        (&raw mut (*c).tss.rsp[0]).write_unaligned(top as u64);
    }
}

/// Address of the stack top that `set_kernel_stack` last installed on this CPU.
pub fn kernel_stack() -> usize {
    // SAFETY: this CPU's own block.
    unsafe { (*this_arch()).kstack_top }
}

/// Restores `tf` and `iretq`s to user mode.
///
/// # Safety
/// `tf` must live at the very top of the current thread's kernel stack (the next entry from
/// user mode will reuse that memory) and describe a valid user context (`cs`/`ss` user
/// selectors, canonical, mapped `rip`).
pub unsafe fn return_to_user(tf: *const TrapFrame) -> ! {
    // SAFETY: guaranteed by the caller.
    unsafe { return_to_user_asm(tf) }
}

// ---------------------------------------------------------------------------------------------
// Rust handlers.

#[unsafe(no_mangle)]
extern "C" fn exception_dispatch(tf: &mut TrapFrame) {
    // CR2 first: a nested page fault would overwrite it.
    let cr2 = cpu::read_cr2();
    match tf.vector {
        SYSCALL_VECTOR => handle_syscall(tf),
        0..=31 => handle_exception(tf, cr2),
        _ => handle_irq(tf),
    }
}

fn handle_syscall(tf: &mut TrapFrame) {
    cpu::irq_enable();
    crate::syscall::dispatch(tf);
    cpu::irq_disable();
    crate::sched::preempt_from_irq();
    crate::proc::return_to_user_hook(tf);
}

fn handle_irq(tf: &mut TrapFrame) {
    crate::irq::dispatch(tf.vector as u32);
    crate::sched::preempt_from_irq();
    if tf.is_from_user() {
        crate::proc::return_to_user_hook(tf);
    }
}

fn handle_exception(tf: &mut TrapFrame, cr2: u64) {
    match tf.vector {
        // Must not touch GS (it may still be the user's): just resume.
        vec::NMI => return,
        vec::DOUBLE_FAULT => panic!(
            "double fault (kernel stack overflow?) at rip {:#x}, rsp {:#x}\n{}",
            tf.rip, tf.rsp, tf
        ),
        vec::MACHINE_CHECK => panic!("machine check\n{}", tf),
        _ => {}
    }
    let info = FaultInfo::from_frame(tf, cr2);
    if tf.is_from_user() {
        crate::proc::user_fault(tf, &info);
        cpu::irq_disable();
        crate::sched::preempt_from_irq();
        crate::proc::return_to_user_hook(tf);
        return;
    }
    if info.is_page_fault() && crate::proc::kernel_fault_fixup(tf, &info) {
        return;
    }
    if info.is_page_fault() {
        panic!(
            "kernel {} fault ({}, {}) at {:#x}, rip {:#x}\n{}",
            if info.exec { "instruction" } else { "data" },
            info.kind(),
            if info.write { "write" } else { "read" },
            info.addr,
            tf.rip,
            tf
        );
    }
    panic!("unhandled kernel exception: {}\n{}", vector_name(tf.vector), tf);
}

// ---------------------------------------------------------------------------------------------
// Assembly: per-vector stubs (AT&T so `$i` of the assembler loop is an immediate), common
// save/restore path and the `syscall` entry (Intel).

global_asm!(
    r#"
.section .text
.balign 16
.global isr_stubs
isr_stubs:
.set i, 0
.rept 256
    .balign 16
    .if (i != 8) && ((i < 10) || (i > 14)) && (i != 17) && (i != 21) && (i != 29) && (i != 30)
        pushq $0
    .endif
    pushq $i
    jmp isr_common
    .set i, i + 1
.endr
"#,
    options(att_syntax)
);

global_asm!(
    r#"
.section .text
.global isr_common
isr_common:
    // [rsp] vector, [rsp+8] error, [rsp+16] rip, [rsp+24] cs
    test    byte ptr [rsp + 24], 3
    jz      1f
    swapgs
1:
.global isr_save
isr_save:
    push    rax
    push    rbx
    push    rcx
    push    rdx
    push    rsi
    push    rdi
    push    rbp
    push    r8
    push    r9
    push    r10
    push    r11
    push    r12
    push    r13
    push    r14
    push    r15
    cld
    mov     rdi, rsp
    call    exception_dispatch

.global exception_return
exception_return:
    pop     r15
    pop     r14
    pop     r13
    pop     r12
    pop     r11
    pop     r10
    pop     r9
    pop     r8
    pop     rbp
    pop     rdi
    pop     rsi
    pop     rdx
    pop     rcx
    pop     rbx
    pop     rax
    add     rsp, 16                 // vector, error
    test    byte ptr [rsp + 8], 3   // saved CS
    jz      2f
    swapgs
2:
    iretq

// return_to_user(frame): rdi = TrapFrame at the top of the current kernel stack.
.global return_to_user_asm
return_to_user_asm:
    cli
    mov     rsp, rdi
    jmp     exception_return

// syscall: rcx = user rip, r11 = user rflags, rsp still the user's, IF cleared by SFMASK.
.global syscall_entry
syscall_entry:
    swapgs
    mov     gs:[8], rsp
    mov     rsp, gs:[16]
    push    {user_ss}
    push    qword ptr gs:[8]
    push    r11
    push    {user_cs}
    push    rcx
    push    0
    push    {sysvec}
    jmp     isr_save
"#,
    user_ss = const USER_DS as u64,
    user_cs = const USER_CS as u64,
    sysvec = const SYSCALL_VECTOR,
);
