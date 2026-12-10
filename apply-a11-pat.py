#!/usr/bin/env python3
"""A11: PAT con write-combining (entrada 1 = PWT) para el framebuffer en x86. Solo toca
kernel/src/arch/x86_64/mmu.rs. Uso: cd ~/vibeOS && python3 ~/apply-a11-pat.py"""
import os, sys
p = 'kernel/src/arch/x86_64/mmu.rs'
if not os.path.isfile(p): sys.exit("Ejecuta desde ~/vibeOS")
s = open(p, newline='').read()
if 'fn init_pat' in s: sys.exit("ya aplicado")
crlf = '\r\n' in s
def sub(s, old, new, label):
    if crlf: old, new = old.replace('\n', '\r\n'), new.replace('\n', '\r\n')
    if s.count(old) != 1: sys.exit(f"ERROR: {label}: {s.count(old)} veces (esperado 1). Nada escrito.")
    return s.replace(old, new)
s = sub(s, 'static HUGE_1G: AtomicBool = AtomicBool::new(false);\n',
 'static HUGE_1G: AtomicBool = AtomicBool::new(false);\n'
 '/// PAT entry 1 (PWT only) was reprogrammed to write-combining: `UNCACHED` maps with it.\n'
 'static PAT_WC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);\n', 'static')
s = sub(s, '    /// Uncached normal memory (PCD only, UC- with the default PAT).\n',
 '    /// Framebuffer memory: write-combining via PAT entry 1 (PWT only); plain UC- (PCD only)\n'
 '    /// if the CPU has no PAT.\n', 'doc')
s = sub(s, '        } else if flags.contains(MapFlags::UNCACHED) {\n            d |= PCD;\n',
 '        } else if flags.contains(MapFlags::UNCACHED) {\n'
 '            d |= if PAT_WC.load(core::sync::atomic::Ordering::Relaxed) { PWT } else { PCD };\n', 'leaf')
s = sub(s, '''        if e & PCD != 0 {
            f = f | if e & PWT != 0 {
                MapFlags::DEVICE
            } else {
                MapFlags::UNCACHED
            };
        }
''', '''        if e & PCD != 0 {
            f = f | if e & PWT != 0 {
                MapFlags::DEVICE
            } else {
                MapFlags::UNCACHED
            };
        } else if e & PWT != 0 {
            f = f | MapFlags::UNCACHED;
        }
''', 'decode')
s = sub(s, 'pub fn init_cpu() {\n', 'pub fn init_cpu() {\n    init_pat();\n', 'init_cpu')
FN = '''
/// Reprograms PAT entry 1 (PWT only, otherwise unused) from write-through to write-combining.
/// Runs on every CPU; a no-op without PAT (CPUID.1:EDX bit 16).
fn init_pat() {
    use crate::arch::cpu::{has_feature_edx1, rdmsr, wrmsr};
    const IA32_PAT: u32 = 0x277;
    if !has_feature_edx1(16) {
        return;
    }
    let pat = (rdmsr(IA32_PAT) & !0xff00) | 0x0100;
    // SAFETY: IA32_PAT exists when CPUID reports PAT; entry 1 is not used by any mapping
    // (the kernel maps with PCD, PCD|PWT or neither), so changing it is harmless.
    unsafe { wrmsr(IA32_PAT, pat) };
    PAT_WC.store(true, core::sync::atomic::Ordering::Relaxed);
}
'''
if crlf: FN = FN.replace('\n', '\r\n')
s = s.rstrip('\r\n') + ('\r\n' if crlf else '\n') + FN
open(p, 'w', newline='').write(s)
print("OK:", p)
