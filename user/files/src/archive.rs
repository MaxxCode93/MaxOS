//! Browse `.zip` and `.tar` archives as read-only folders (`<archive_path>::<inner_dir>`).

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use files_core::kinds::{self, FOLDER};
use files_core::listing::Entry;
use maxos_archive::{tar, zip};
use maxos_rt::error::Error;
use maxos_rt::fs::{self, File};

pub fn is_archive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".zip") || lower.ends_with(".tar")
}

pub fn split(path: &str) -> Option<(&str, &str)> {
    path.split_once("::")
}

pub fn parent_path(path: &str) -> Option<String> {
    let (arch, inner) = split(path)?;
    let trimmed = inner.trim_end_matches('/');
    if trimmed.is_empty() {
        let p = files_core::path::parent(arch).unwrap_or("/");
        Some(String::from(p))
    } else if let Some((up, _)) = trimmed.rsplit_once('/') {
        Some(alloc::format!("{arch}::{up}"))
    } else {
        Some(alloc::format!("{arch}::"))
    }
}

pub fn join_inner(arch: &str, inner: &str, name: &str) -> String {
    let base = inner.trim_matches('/');
    if base.is_empty() {
        alloc::format!("{arch}::{name}")
    } else {
        alloc::format!("{arch}::{base}/{name}")
    }
}

fn push_child(
    children: &mut BTreeMap<String, (bool, u64, u64)>,
    rel: &str,
    is_dir: bool,
    size: u64,
    mtime: u64,
) {
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() {
        return;
    }
    if let Some((head, rest)) = rel.split_once('/') {
        if head.is_empty() {
            return;
        }
        let entry = children.entry(String::from(head)).or_insert((true, 0, mtime));
        entry.0 = true;
        if !rest.is_empty() {
            entry.1 += 1;
        }
    } else {
        let entry = children.entry(String::from(rel)).or_insert((is_dir, size, mtime));
        if is_dir {
            entry.0 = true;
        } else {
            *entry = (false, size, mtime);
        }
    }
}

pub fn list_dir(archive_path: &str, inner_dir: &str) -> maxos_rt::Result<Vec<Entry>> {
    let prefix = inner_dir.trim_matches('/');
    let mut children: BTreeMap<String, (bool, u64, u64)> = BTreeMap::new();
    let lower = archive_path.to_ascii_lowercase();

    if lower.ends_with(".zip") {
        let meta = fs::metadata(archive_path)?;
        let file_len = meta.size;
        let f = File::open(archive_path)?;
        let tail_len = (file_len as usize).min(zip::TAIL);
        let tail_off = file_len - tail_len as u64;
        f.seek(maxos_rt::fs::SeekFrom::Start(tail_off))?;
        let mut tail = vec![0u8; tail_len];
        let n = read_exact_at_most(&f, &mut tail)?;
        tail.truncate(n);
        let dir = zip::find_directory(&tail, file_len).map_err(|_| Error::INVALID)?;
        if dir.size > zip::MAX_CENTRAL_DIRECTORY {
            return Err(Error::INVALID);
        }
        f.seek(maxos_rt::fs::SeekFrom::Start(dir.offset))?;
        let mut cd = vec![0u8; dir.size as usize];
        let n = read_exact_at_most(&f, &mut cd)?;
        cd.truncate(n);
        for item in zip::Entries::new(&cd, dir.entries) {
            let Ok(e) = item else { break };
            let Some(raw_name) = e.name_text() else { continue };
            let clean = raw_name.trim_start_matches("./").trim_end_matches('/');
            let rel = if prefix.is_empty() {
                clean
            } else if let Some(r) = clean.strip_prefix(prefix).and_then(|s| s.strip_prefix('/')) {
                r
            } else {
                continue;
            };
            push_child(
                &mut children,
                rel,
                e.is_dir(),
                e.size,
                e.mtime().unwrap_or(0),
            );
        }
    } else if lower.ends_with(".tar") {
        let f = File::open(archive_path)?;
        let mut r = tar::Reader::new();
        let mut block = [0u8; tar::BLOCK];
        loop {
            if !read_full(&f, &mut block)? {
                break;
            }
            match r.block(&block) {
                Ok(tar::Event::Entry(e)) => {
                    let raw_name = core::str::from_utf8(&e.name).unwrap_or("");
                    let clean = raw_name.trim_start_matches("./").trim_end_matches('/');
                    let rel = if prefix.is_empty() {
                        Some(clean)
                    } else {
                        clean.strip_prefix(prefix).and_then(|s| s.strip_prefix('/'))
                    };
                    if let Some(rel) = rel {
                        let is_dir = matches!(e.kind, tar::Kind::Dir);
                        push_child(
                            &mut children,
                            rel,
                            is_dir,
                            e.size,
                            e.mtime.unwrap_or(0),
                        );
                    }
                }
                Ok(tar::Event::End) => break,
                Ok(_) => {}
                Err(_) => return Err(Error::INVALID),
            }
        }
    } else {
        return Err(Error::UNSUPPORTED);
    }

    let mut out = Vec::with_capacity(children.len());
    for (name, (is_dir, size, mtime)) in children {
        let ty = if is_dir {
            FOLDER
        } else {
            kinds::of_file(&name, false)
        };
        out.push(Entry::new(&name, size, mtime, ty));
    }
    Ok(out)
}

pub fn read_member_preview(archive_path: &str, member_path: &str, max: usize) -> Option<Vec<u8>> {
    let target = member_path.trim_matches('/');
    let lower = archive_path.to_ascii_lowercase();
    if lower.ends_with(".tar") {
        let f = File::open(archive_path).ok()?;
        let mut r = tar::Reader::new();
        let mut block = [0u8; tar::BLOCK];
        let mut collecting = false;
        let mut out = Vec::new();
        loop {
            if !read_full(&f, &mut block).ok()? {
                break;
            }
            match r.block(&block).ok()? {
                tar::Event::Entry(e) => {
                    let raw = core::str::from_utf8(&e.name).unwrap_or("");
                    let clean = raw.trim_start_matches("./").trim_end_matches('/');
                    collecting = clean == target && !matches!(e.kind, tar::Kind::Dir);
                    if collecting && e.size == 0 {
                        return Some(out);
                    }
                }
                tar::Event::Data(n) if collecting => {
                    let take = n.min(max.saturating_sub(out.len()));
                    out.extend_from_slice(&block[..take]);
                    if out.len() >= max {
                        return Some(out);
                    }
                }
                tar::Event::End => break,
                _ => {
                    if collecting && !out.is_empty() {
                        return Some(out);
                    }
                    collecting = false;
                }
            }
        }
        if collecting {
            return Some(out);
        }
    } else if lower.ends_with(".zip") {
        let meta = fs::metadata(archive_path).ok()?;
        let file_len = meta.size;
        let f = File::open(archive_path).ok()?;
        let tail_len = (file_len as usize).min(zip::TAIL);
        f.seek(maxos_rt::fs::SeekFrom::Start(file_len - tail_len as u64)).ok()?;
        let mut tail = vec![0u8; tail_len];
        let n = read_exact_at_most(&f, &mut tail).ok()?;
        tail.truncate(n);
        let dir = zip::find_directory(&tail, file_len).ok()?;
        if dir.size > zip::MAX_CENTRAL_DIRECTORY {
            return None;
        }
        f.seek(maxos_rt::fs::SeekFrom::Start(dir.offset)).ok()?;
        let mut cd = vec![0u8; dir.size as usize];
        let n = read_exact_at_most(&f, &mut cd).ok()?;
        cd.truncate(n);
        for item in zip::Entries::new(&cd, dir.entries) {
            let e = item.ok()?;
            let raw = e.name_text()?;
            let clean = raw.trim_start_matches("./").trim_end_matches('/');
            if clean == target && !e.is_dir() && e.method == zip::METHOD_STORED {
                let mut hdr = [0u8; zip::LOCAL_HEADER];
                f.seek(maxos_rt::fs::SeekFrom::Start(e.offset)).ok()?;
                if !read_full(&f, &mut hdr).ok()? {
                    return None;
                }
                let start = zip::local_data_start(&hdr, e.offset).ok()?;
                f.seek(maxos_rt::fs::SeekFrom::Start(start)).ok()?;
                let want = (e.size as usize).min(max);
                let mut out = vec![0u8; want];
                let n = read_exact_at_most(&f, &mut out).ok()?;
                out.truncate(n);
                return Some(out);
            }
        }
    }
    None
}

fn read_exact_at_most(f: &File, buf: &mut [u8]) -> maxos_rt::Result<usize> {
    let mut off = 0;
    while off < buf.len() {
        let n = f.read(&mut buf[off..])?;
        if n == 0 {
            break;
        }
        off += n;
    }
    Ok(off)
}

fn read_full(f: &File, buf: &mut [u8]) -> maxos_rt::Result<bool> {
    let n = read_exact_at_most(f, buf)?;
    Ok(n == buf.len())
}
