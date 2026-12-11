#!/usr/bin/env python3
"""Genera kernel/src/arch/x86_64/trampoline.rs desde tools/trampoline.S (necesita binutils: as, ld, objcopy, nm).
Uso: python3 tools/gen_trampoline.py [salida.rs]   (por defecto kernel/src/arch/x86_64/trampoline.rs)"""
import os, subprocess, sys, tempfile
here = os.path.dirname(os.path.abspath(__file__))
out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "kernel", "src", "arch", "x86_64", "trampoline.rs")
with tempfile.TemporaryDirectory() as d:
    o, e, b = (os.path.join(d, n) for n in ("t.o", "t.elf", "t.bin"))
    subprocess.check_call(["as", "--64", "-o", o, os.path.join(here, "trampoline.S")])
    subprocess.check_call(["ld", "-m", "elf_x86_64", "-N", "-Ttext=0", "-e", "0", "-o", e, o])
    subprocess.check_call(["objcopy", "-O", "binary", "-j", ".text", e, b])
    code = open(b, "rb").read()
    syms = {}
    for line in subprocess.check_output(["nm", e], text=True).split("\n"):
        p = line.split()
        if len(p) == 3:
            syms[p[2]] = int(p[0], 16)
size = syms["tramp_end"]
code = code[:size]
assert size <= 0x800, "el trampolin no cabe en la mitad de la pagina"
names = [("PROT32", "prot32"), ("START64", "start64"), ("GDT", "gdt"), ("GDTR", "gdtr"),
         ("PTR_PROT", "ptr_prot"), ("PTR_LONG", "ptr_long"), ("PML4", "pml4"),
         ("BOOT_VA", "boot_va"), ("ENTRY_VA", "entry_va"), ("STAGE", "stage")]
doc = {"GDTR": "u16 limit, u32 base", "PTR_PROT": "u32 offset, u16 selector", "PTR_LONG": "u32 offset, u16 selector",
       "PML4": "u32", "BOOT_VA": "u64", "ENTRY_VA": "u64", "STAGE": "u32, escrito por la AP (1 real, 2 protegido, 3 largo)"}
r = ["//! AP trampoline (real mode -> protected mode -> long mode). GENERADO por `tools/gen_trampoline.py`",
     "//! a partir de `tools/trampoline.S`: no editar a mano. Offsets dentro de la pagina baja de arranque.", "",
     "pub const LEN: usize = %d;" % size, "", "pub static CODE: [u8; LEN] = ["]
for i in range(0, len(code), 16):
    r.append("    " + ", ".join("0x%02x" % x for x in code[i:i + 16]) + ",")
r.append("];")
r.append("")
for n, s in names:
    c = ("  // " + doc[n]) if n in doc else ""
    r.append("pub const OFF_%s: usize = 0x%x;%s" % (n, syms[s], c))
open(out, "w").write("\n".join(r) + "\n")
print("escrito", out, size, "bytes")
