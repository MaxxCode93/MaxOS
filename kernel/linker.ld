/* MaxOS kernel (x86_64). Flat image linked in the top 2 GiB (code model `kernel`).
 * `objcopy -O binary` of the result is what the UEFI loader loads: `.text.head` (jump, magic
 * "MAXOSKRN", __kernel_size, version) must stay first. .bss is NOLOAD, so it is not in the file;
 * the loader reserves __kernel_size bytes and `_start` clears .bss. */

OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(_start)

KERNEL_VBASE = 0xFFFFFFFF80000000;

SECTIONS
{
    . = KERNEL_VBASE;
    __kernel_start = .;

    .text : ALIGN(4096) {
        KEEP(*(.text.head))
        *(.text .text.*)
    }
    . = ALIGN(4096);
    __text_end = .;

    .rodata : ALIGN(4096) {
        *(.rodata .rodata.*)
        /* TODO(1.5b): copy the `.ktests` block (start/end symbols) from the aarch64
           kernel/linker.ld if the `ktest!` macro registers its tests through a section. */
    }
    . = ALIGN(4096);
    __rodata_end = .;

    .data : ALIGN(4096) {
        *(.data .data.*)
        *(.got .got.plt)
    }

    .bss (NOLOAD) : ALIGN(4096) {
        __bss_start = .;
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4096);
        __bss_end = .;
    }

    . = ALIGN(4096);
    __kernel_end = .;
    __kernel_size = __kernel_end - __kernel_start;

    /DISCARD/ : {
        *(.comment)
        *(.eh_frame*)
        *(.note*)
        *(.gnu*)
    }
}
