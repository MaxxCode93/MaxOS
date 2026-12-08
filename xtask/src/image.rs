//! ELF -> flat binary conversion (what `objcopy -O binary` does), so no external tools are
//! needed. The kernel ELF starts with its boot header at its lowest load address.

/// Flattens the PT_LOAD segments of a little-endian ELF64 of `machine` (183 AArch64, 62 x86-64)
/// at their virtual addresses. The entry point must be the lowest loaded address.
fn flatten(elf: &[u8], machine: u16) -> Result<Vec<u8>, String> {
    let u16_at = |o: usize| -> Result<u16, String> {
        elf.get(o..o + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated ELF".to_string())
    };
    let u32_at = |o: usize| -> Result<u32, String> {
        elf.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "truncated ELF".to_string())
    };
    let u64_at = |o: usize| -> Result<u64, String> {
        elf.get(o..o + 8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "truncated ELF".to_string())
    };
    if elf.get(0..4) != Some(b"\x7fELF") || elf.get(4) != Some(&2) || elf.get(5) != Some(&1) {
        return Err("not a little-endian ELF64 file".into());
    }
    if u16_at(0x12)? != machine {
        return Err(format!("ELF machine {} is not the expected {machine}", u16_at(0x12)?));
    }
    let entry = u64_at(0x18)?;
    let phoff = u64_at(0x20)? as usize;
    let phentsize = u16_at(0x36)? as usize;
    let phnum = u16_at(0x38)? as usize;

    let mut loads = Vec::new();
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if u32_at(ph)? != 1 {
            continue; // PT_LOAD only
        }
        let offset = u64_at(ph + 8)? as usize;
        let vaddr = u64_at(ph + 16)?;
        let filesz = u64_at(ph + 32)? as usize;
        if filesz > 0 {
            loads.push((vaddr, offset, filesz));
        }
    }
    let base = loads
        .iter()
        .map(|l| l.0)
        .min()
        .ok_or("no loadable segments")?;
    let end = loads.iter().map(|l| l.0 + l.2 as u64).max().unwrap();
    if entry != base {
        return Err(format!(
            "entry {entry:#x} is not at the image start {base:#x}"
        ));
    }
    let mut out = vec![0u8; (end - base) as usize];
    for (vaddr, offset, filesz) in loads {
        let src = elf
            .get(offset..offset + filesz)
            .ok_or("segment outside file")?;
        let dst = (vaddr - base) as usize;
        out[dst..dst + filesz].copy_from_slice(src);
    }
    Ok(out)
}

/// The arm64 kernel: flat image with the Linux `Image` header.
#[allow(dead_code)]
pub fn elf_to_flat(elf: &[u8]) -> Result<Vec<u8>, String> {
    let out = flatten(elf, 183)?;
    if out.get(56..60) != Some(b"ARM\x64") {
        return Err("missing arm64 Image header magic".into());
    }
    Ok(out)
}

/// The x86_64 kernel (`kernel.bin`): flat image whose header (offset 16: `MAXOSKRN`, offset 24:
/// memory size with `.bss`, offset 32: version 1) is what the MaxOS loader checks.
pub fn elf_to_maxos_flat(elf: &[u8]) -> Result<Vec<u8>, String> {
    let out = flatten(elf, 62)?;
    if out.len() < 64 || &out[16..24] != b"MAXOSKRN" {
        return Err(
            "the kernel has no MAXOSKRN header at offset 16: `_start` (with the `jmp`, the magic, \
             `.quad __kernel_size` and `.quad 1`, see decision 9 of MaxOS_PROYECTO.md) must be the \
             first thing in the image (`.text.head`, KEEP in kernel/linker.ld)"
                .into(),
        );
    }
    let mem = u64::from_le_bytes(out[24..32].try_into().unwrap());
    let version = u64::from_le_bytes(out[32..40].try_into().unwrap());
    if version != 1 {
        return Err(format!("kernel header version {version}, expected 1"));
    }
    if mem < out.len() as u64 {
        return Err(format!(
            "kernel header memory size {mem:#x} is smaller than the image ({:#x} bytes)",
            out.len()
        ));
    }
    Ok(out)
}
