# MaxOS AP trampoline (A21-2): real mode -> protected mode -> long mode.
# Copied by the BSP to a 4 KiB page below 1 MiB (base B); SIPI vector = B >> 12, so the AP
# starts with CS = B >> 4, IP = 0. Position independent: B is derived from CS in real mode and
# kept in EBX/RBX. Data fields (below) are patched by the BSP before the SIPI.
#
# Stages written to `stage` (readable by the BSP if the AP never comes online):
#   1 real mode entered, 2 protected mode, 3 long mode, then jumps to `entry`.
    .text
    .code16
    .globl tramp_start
tramp_start:
    cli
    movw    %cs, %ax
    movw    %ax, %ds
    movzwl  %ax, %ebx
    shll    $4, %ebx                 # ebx = B
    movl    $1, stage
    lgdtl   gdtr                     # 32-bit base
    movl    $0x11, %eax              # CR0 = PE | ET (CD/NW cleared)
    movl    %eax, %cr0
    ljmpl   *ptr_prot                # -> prot32 (selector 0x08, offset B + prot32)

    .code32
    .globl prot32
prot32:
    movw    $0x10, %ax
    movw    %ax, %ds
    movw    %ax, %es
    movw    %ax, %ss
    movl    $2, stage(%ebx)
    movl    $0x20, %eax              # CR4 = PAE
    movl    %eax, %cr4
    movl    pml4(%ebx), %eax         # temporary PML4 (below 4 GiB)
    movl    %eax, %cr3
    movl    $0xC0000080, %ecx        # EFER
    movl    $0x900, %eax             # EFER = LME | NXE (kernel PTEs use NX)
    xorl    %edx, %edx
    wrmsr
    movl    $0x80010033, %eax        # CR0 = PG | WP | NE | ET | MP | PE (UEFI's value)
    movl    %eax, %cr0
    ljmp    *ptr_long(%ebx)          # -> start64 (selector 0x18, offset B + start64)

    .code64
    .globl start64
start64:
    movl    $3, stage(%rbx)
    movq    boot_va(%rbx), %rdi      # &SecondaryBoot (direct map)
    movq    entry_va(%rbx), %rax     # secondary_entry (kernel high address)
    jmp     *%rax

    .balign 16
gdt:
    .quad   0x0000000000000000
    .quad   0x00CF9A000000FFFF       # 0x08 code32 flat
    .quad   0x00CF92000000FFFF       # 0x10 data32 flat
    .quad   0x00AF9A000000FFFF       # 0x18 code64
gdt_end:

    .balign 8
    .globl gdtr
gdtr:       .word gdt_end - gdt - 1
            .long 0                  # = B + gdt            (patched)
    .balign 8
    .globl ptr_prot
ptr_prot:   .long 0                  # = B + prot32         (patched)
            .word 0x08
    .balign 8
    .globl ptr_long
ptr_long:   .long 0                  # = B + start64        (patched)
            .word 0x18
    .balign 8
    .globl pml4
pml4:       .long 0                  # temporary CR3        (patched)
    .balign 8
    .globl boot_va
boot_va:    .quad 0                  # VA of SecondaryBoot  (patched)
    .globl entry_va
entry_va:   .quad 0                  # VA of secondary_entry (patched)
    .globl stage
stage:      .long 0                  # progress, written by the AP
    .balign 8
    .globl tramp_end
tramp_end:
