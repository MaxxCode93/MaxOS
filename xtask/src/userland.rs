//! Userland build and system-image packing.
//!
//! Every crate under `user/` is a program: it is built for `aarch64-unknown-none`, stripped
//! (only what the loader needs: ELF header, program headers, loadable segments) and installed
//! as `/bin/<name>`. Files under `assets/` (except `*.md`) are installed at the same relative
//! path (e.g. `/fonts/Lato-Regular.ttf`). The image format is `maxos_abi::image`. The test
//! suite (`user/tests`, `/bin/tests`) is only built and installed in the test configuration
//! (`crate::selftest()`).

use std::path::{Path, PathBuf};
use std::process::Command;

use maxos_abi::image::{ALIGN, ENTRY_SIZE, Entry, HEADER_SIZE, Header, MAGIC, VERSION};

/// Userland target; `MAXOS_USER_TARGET=x86_64-unknown-none` selects the x86_64 port.
pub fn user_target() -> String {
    std::env::var("MAXOS_USER_TARGET").unwrap_or_else(|_| "aarch64-unknown-none".into())
}

/// User program package names (directories under `user/` with a Cargo.toml).
pub fn programs(root: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let dir = root.join("user");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Ok(out);
    };
    for e in rd.flatten() {
        let manifest = e.path().join("Cargo.toml");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        let name = text
            .lines()
            .map(str::trim)
            .find_map(|l| {
                l.strip_prefix("name")
                    .map(str::trim_start)
                    .and_then(|r| r.strip_prefix('='))
                    .map(|r| r.trim().trim_matches('"').to_string())
            })
            .ok_or_else(|| format!("{}: no package name", manifest.display()))?;
        out.push(name);
    }
    out.sort();
    Ok(out)
}

/// Keeps only the ELF header, program headers and loadable segment contents.
pub fn strip_elf(elf: &[u8]) -> Result<Vec<u8>, String> {
    let rd16 = |o: usize| -> Result<u16, String> {
        elf.get(o..o + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated ELF".to_string())
    };
    let rd32 = |o: usize| -> Result<u32, String> {
        elf.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "truncated ELF".to_string())
    };
    let rd64 = |o: usize| -> Result<u64, String> {
        elf.get(o..o + 8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
            .ok_or_else(|| "truncated ELF".to_string())
    };
    if elf.get(0..4) != Some(b"\x7fELF") {
        return Err("not an ELF file".into());
    }
    let phoff = rd64(0x20)? as usize;
    let phentsize = rd16(0x36)? as usize;
    let phnum = rd16(0x38)? as usize;
    let mut end = phoff + phentsize * phnum;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if rd32(ph)? == 1 {
            let off = rd64(ph + 8)? as usize;
            let filesz = rd64(ph + 32)? as usize;
            end = end.max(off + filesz);
        }
    }
    let mut out = elf.get(..end).ok_or("segment beyond end of file")?.to_vec();
    // No section headers any more.
    out[0x28..0x30].fill(0); // e_shoff
    out[0x3a..0x40].fill(0); // e_shentsize, e_shnum, e_shstrndx
    Ok(out)
}

fn as_bytes<T>(v: &T) -> &[u8] {
    // SAFETY: only used on the image's repr(C) integer structs.
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

/// Packs `(path, contents)` pairs into a system image.
pub fn pack(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let align = ALIGN as usize;
    let entries_off = align;
    let names_off = entries_off + files.len() * ENTRY_SIZE;
    let names_len: usize = files.iter().map(|f| f.0.len()).sum();
    let mut data_off = (names_off + names_len).next_multiple_of(align);
    let mut entries = Vec::new();
    let mut names = Vec::new();
    let mut placed = Vec::new();
    for (path, data) in files {
        entries.push(Entry {
            name_off: names.len() as u32,
            name_len: path.len() as u32,
            data_off: data_off as u64,
            size: data.len() as u64,
            _reserved: 0,
        });
        names.extend_from_slice(path.as_bytes());
        placed.push(data_off);
        data_off = (data_off + data.len()).next_multiple_of(align);
    }
    let total = data_off.max(align);
    let mut out = vec![0u8; total];
    let h = Header {
        magic: MAGIC,
        version: VERSION,
        entry_count: files.len() as u32,
        total_size: total as u64,
        entries_off: entries_off as u64,
        names_off: names_off as u64,
        names_len: names_len as u64,
    };
    out[..HEADER_SIZE].copy_from_slice(as_bytes(&h));
    for (i, e) in entries.iter().enumerate() {
        let o = entries_off + i * ENTRY_SIZE;
        out[o..o + ENTRY_SIZE].copy_from_slice(as_bytes(e));
    }
    out[names_off..names_off + names_len].copy_from_slice(&names);
    for ((_, data), off) in files.iter().zip(placed) {
        out[off..off + data.len()].copy_from_slice(data);
    }
    out
}

fn collect_assets(dir: &Path, rel: &str, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name.ends_with(".md") {
            continue;
        }
        let path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if e.path().is_dir() {
            collect_assets(&e.path(), &path, out)?;
        } else {
            let data = std::fs::read(e.path()).map_err(|err| format!("{path}: {err}"))?;
            let mapped = if let Some(rest) = path.strip_prefix("etc/") {
                format!(
                    "{}/{rest}",
                    maxos_abi::paths::SYSTEM_CONFIG_DIR.trim_start_matches('/')
                )
            } else if let Some(rest) = path.strip_prefix("fonts/") {
                format!(
                    "{}/{rest}",
                    maxos_abi::paths::FONTS_DIR.trim_start_matches('/')
                )
            } else if let Some(rest) = path.strip_prefix("samples/") {
                format!(
                    "{}/{rest}",
                    maxos_abi::paths::SAMPLES_DIR.trim_start_matches('/')
                )
            } else {
                path
            };
            out.push((mapped, data));
        }
    }
    Ok(())
}

/// Builds all user programs and packs the system image; returns its path.
pub fn build(root: &Path, release: bool) -> Result<PathBuf, String> {
    build_for(root, release, &user_target())
}

/// Like [`build`], for an explicit userland target (e.g. `x86_64-unknown-none`).
pub fn build_for(root: &Path, release: bool, target: &str) -> Result<PathBuf, String> {
    let profile = if release { "release" } else { "debug" };
    let mut progs = programs(root)?;
    if !crate::selftest() {
        progs.retain(|p| p != TEST_PROGRAM);
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    if !progs.is_empty() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let mut cmd = Command::new(cargo);
        cmd.current_dir(root).arg("build");
        let x86 = target.starts_with("x86_64");
        if !x86 {
            cmd.args(["--target", target]);
        } else {
            // Hard-float userland: `x86_64-unknown-none` is soft-float (the kernel needs
            // that). A custom target has no prebuilt `core`, so it is built from rust-src.
            cmd.env("RUSTC_BOOTSTRAP", "1").args([
                "--target",
                "targets/x86_64-maxos-user.json",
                "-Zjson-target-spec",
                "-Zbuild-std=core,alloc,compiler_builtins",
                "-Zbuild-std-features=compiler-builtins-mem",
            ]);
            // Same layout as the aarch64 userland (page-aligned segments, zero-copy map).
            cmd.env("CARGO_TARGET_X86_64_MAXOS_USER_RUSTFLAGS",
                "-C link-arg=-zmax-page-size=4096 -C link-arg=-zseparate-loadable-segments \
                 -C force-unwind-tables=no -C relocation-model=static");
        }
        for p in &progs {
            cmd.args(["-p", p]);
        }
        if release {
            cmd.arg("--release");
        }
        let st = cmd.status().map_err(|e| format!("cargo: {e}"))?;
        if !st.success() {
            return Err("userland build failed".into());
        }
        let out_dir = if x86 { "x86_64-maxos-user" } else { target };
        let bin_dir = root.join("target").join(out_dir).join(profile);
        let mut sizes = Vec::new();
        for p in &progs {
            let elf = std::fs::read(bin_dir.join(p)).map_err(|e| format!("{p}: {e}"))?;
            let stripped = strip_elf(&elf).map_err(|e| format!("{p}: {e}"))?;
            sizes.push(format!("{p} {} KiB", stripped.len().div_ceil(1024)));
            files.push((
                format!("{}/{p}", maxos_abi::paths::APPS_DIR.trim_start_matches('/')),
                stripped,
            ));
        }
        eprintln!("xtask: user programs: {}", sizes.join(", "));
    }
    collect_assets(&root.join("assets"), "", &mut files)?;
    let list = image_path(root, release).with_file_name(if crate::selftest() {
        "roots-selftest.txt"
    } else {
        "roots.txt"
    });
    if let Some(roots) = crate::tlsserve::image_roots(root, &list)? {
        files.push((
            maxos_abi::paths::SSL_ROOTS.trim_start_matches('/').into(),
            roots,
        ));
    }
    if crate::selftest() {
        // The TLS test servers' names, so that no test query leaves for the host's DNS.
        let hosts_rel = maxos_abi::paths::HOSTS_CONF.trim_start_matches('/');
        if let Some((_, hosts)) = files.iter_mut().find(|(n, _)| n == hosts_rel) {
            hosts.extend_from_slice(crate::tlsserve::TEST_HOSTS.as_bytes());
        }
    }
    let img = pack(&files);
    let out = image_path(root, release);
    std::fs::create_dir_all(out.parent().expect("dir")).map_err(|e| e.to_string())?;
    std::fs::write(&out, &img).map_err(|e| e.to_string())?;
    eprintln!(
        "xtask: system image {} ({} files, {} KiB)",
        out.display(),
        files.len(),
        img.len().div_ceil(1024)
    );
    Ok(out)
}

/// The test suite program, installed only in the test configuration.
const TEST_PROGRAM: &str = "tests";

/// Path of the packed image for a profile and configuration (whether or not it exists).
pub fn image_path(root: &Path, release: bool) -> PathBuf {
    root.join("target")
        .join("maxos")
        .join(if release { "release" } else { "debug" })
        .join(if crate::selftest() {
            "system-selftest.img"
        } else {
            "system.img"
        })
}
