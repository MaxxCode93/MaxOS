//! Filesystem syscalls (`maxos_abi::sys::FS_FIRST..=FS_LAST`): path operations, stat/statfs,
//! truncate, sync, positional I/O, times, and the secret store (`SECRET_*`, behind a resource
//! with `rights::SECRETS`). `FS_OPEN` and the stream calls live in `handlers`.

use alloc::string::String;
use alloc::vec;
use core::mem::size_of;

use maxos_abi::{Stat, StatFs, VolumeInfo, fs as vfs, limits, rights, sys};

use super::SysResult;
use crate::fs::{self, File, ops, secrets};
use crate::object::{Error, KResult, Resource};
use crate::proc::usercopy::{Pod, check_range, copy_from_user, copy_to_user, copy_vec_from_user, write_user};
use crate::proc;

// SAFETY: repr(C) structs of integers and byte arrays without padding (sizes asserted in
// maxos-abi), so every byte is initialised and any bit pattern is valid.
unsafe impl Pod for Stat {}
// SAFETY: as above.
unsafe impl Pod for StatFs {}

// SAFETY: as above (144 bytes, no padding).
unsafe impl Pod for VolumeInfo {}

/// Copies `s` into a NUL padded field, cutting at a character boundary.
fn copy_str(dst: &mut [u8], s: &str) {
    let mut n = s.len().min(dst.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    dst[..n].copy_from_slice(&s.as_bytes()[..n]);
}

fn volume_info(v: &fs::volumes::Volume) -> VolumeInfo {
    use crate::fs::volumes::{Bus, Fs, Policy, State};
    let mut out = VolumeInfo {
        size_bytes: v.size_bytes(),
        free_bytes: v.free_bytes.unwrap_or(u64::MAX),
        bus: match v.bus {
            Bus::Sata => VolumeInfo::BUS_SATA,
            Bus::Virtio => VolumeInfo::BUS_VIRTIO,
            Bus::Usb => VolumeInfo::BUS_USB,
            Bus::Other => VolumeInfo::BUS_OTHER,
        },
        fs: match v.fs {
            Fs::MaxFs => VolumeInfo::FS_MAXFS,
            Fs::Fat32 => VolumeInfo::FS_FAT32,
            Fs::Fat16 => VolumeInfo::FS_FAT16,
            Fs::Fat12 => VolumeInfo::FS_FAT12,
            Fs::ExFat => VolumeInfo::FS_EXFAT,
            Fs::Ntfs => VolumeInfo::FS_NTFS,
            Fs::Ext => VolumeInfo::FS_EXT,
            Fs::LinuxSwap => VolumeInfo::FS_LINUX_SWAP,
            Fs::Btrfs => VolumeInfo::FS_BTRFS,
            Fs::Xfs => VolumeInfo::FS_XFS,
            Fs::Blank => VolumeInfo::FS_BLANK,
            Fs::Unknown => VolumeInfo::FS_UNKNOWN,
        },
        policy: match v.policy {
            Policy::ReadWrite => VolumeInfo::POLICY_RW,
            Policy::ReadOnly => VolumeInfo::POLICY_RO,
            Policy::Protected => VolumeInfo::POLICY_PROTECTED,
        },
        state: match v.state {
            State::Mounted => VolumeInfo::STATE_MOUNTED,
            State::NotMounted => VolumeInfo::STATE_NOT_MOUNTED,
            State::Unsupported => VolumeInfo::STATE_UNSUPPORTED,
            State::Unformatted => VolumeInfo::STATE_UNFORMATTED,
        },
        ..VolumeInfo::default()
    };
    if v.hidden {
        out.flags |= VolumeInfo::FLAG_HIDDEN;
    }
    if v.removable {
        out.flags |= VolumeInfo::FLAG_REMOVABLE;
    }
    if v.mount_path.as_deref() == Some(maxos_abi::paths::DATA_DIR) {
        out.flags |= VolumeInfo::FLAG_DATA;
    }
    copy_str(&mut out.dev, &v.dev);
    copy_str(&mut out.label, &v.label);
    copy_str(&mut out.model, &v.model);
    out
}

/// Bytes moved per filesystem call by the read/write syscalls: big enough for maxos-fs to do
/// direct multi-block I/O, small enough that one call holds a volume's lock only briefly.
pub const IO_CHUNK: usize = 256 * 1024;

pub fn call(nr: u64, a: &[u64; 6]) -> SysResult {
    match nr {
        sys::FS_MKDIR => ops::mkdir(&path(a[0], a[1])?).map(|_| 0),
        sys::FS_UNLINK => ops::unlink(&path(a[0], a[1])?).map(|_| 0),
        sys::FS_RMDIR => ops::rmdir(&path(a[0], a[1])?).map(|_| 0),
        sys::FS_RENAME => {
            let from = path(a[0], a[1])?;
            let to = path(a[2], a[3])?;
            ops::rename(&from, &to).map(|_| 0)
        }
        sys::FS_STAT => {
            let p = path(a[0], a[1])?;
            put(a[2], a[3], &ops::stat(&p)?)
        }
        sys::FS_STATFS => {
            let p = path(a[0], a[1])?;
            put(a[2], a[3], &ops::statfs(&p)?)
        }
        sys::FS_VOLUMES => {
            let list = fs::volumes::scan();
            let size = size_of::<VolumeInfo>() as u64;
            for (i, v) in list.iter().take(a[1].min(list.len() as u64) as usize).enumerate() {
                put(a[0].wrapping_add(i as u64 * size), size, &volume_info(v))?;
            }
            Ok(list.len() as _)
        }
        sys::FS_MOUNT => {
            let dev = path(a[0], a[1])?;
            fs::volumes::mount_dev(&dev).map(|_| 0)
        }
        sys::FS_EJECT => {
            let dev = path(a[0], a[1])?;
            fs::volumes::eject_dev(&dev).map(|_| 0)
        }
        sys::FS_FORMAT => {
            if !proc::current().has_cap(maxos_abi::caps::DISK_FORMAT) {
                return Err(Error::ACCESS);
            }
            let dev = path(a[0], a[1])?;
            let fs_kind = a[2] as u8;
            let label = if a[4] > 0 {
                path(a[3], a[4])?
            } else {
                alloc::string::String::new()
            };
            fs::volumes::format_dev_with(&dev, fs_kind, &label).map(|_| 0)
        }
        sys::FS_SET_LABEL => {
            if !proc::current().has_cap(maxos_abi::caps::DISK_FORMAT) {
                return Err(Error::ACCESS);
            }
            let dev = path(a[0], a[1])?;
            let label = if a[3] > 0 {
                path(a[2], a[3])?
            } else {
                alloc::string::String::new()
            };
            fs::volumes::set_label_dev(&dev, &label).map(|_| 0)
        }
        sys::FS_SYNC => fs::sync_all().map(|_| 0),
        sys::FILE_STAT => {
            let f = file(a[0], 0)?;
            put(a[1], a[2], &f.stat()?)
        }
        sys::FILE_TRUNCATE => {
            let f = file(a[0], rights::WRITE)?;
            f.node().truncate(a[1]).map(|_| 0)
        }
        sys::FILE_SYNC => {
            let f = file(a[0], 0)?;
            match f.filesystem() {
                Some(fs) => fs.sync().map(|_| 0),
                None => Ok(0),
            }
        }
        sys::FILE_READ_AT => read_at(a[0], a[1], a[2], a[3]),
        sys::FILE_WRITE_AT => write_at(a[0], a[1], a[2], a[3]),
        sys::SECRET_READ => secret_read(a[0], a[1], a[2], a[3], a[4]),
        sys::SECRET_WRITE => secret_write(a[0], a[1], a[2], a[3], a[4]),
        sys::SECRET_REMOVE => {
            let (vol, name) = secret_target(a[0], a[1], a[2])?;
            secrets::remove(&*vol, &name)?;
            secrets::note("removed", &name, proc::current().pid());
            Ok(0)
        }
        sys::FILE_SET_TIMES => {
            let f = file(a[0], rights::WRITE)?;
            let now = crate::drivers::rtc::wall_ns().unwrap_or_else(crate::time::now_ns);
            let t = |v: u64| match v {
                vfs::TIME_OMIT => None,
                vfs::TIME_NOW => Some(now),
                v => Some(v),
            };
            f.node().set_times(t(a[1]), t(a[2])).map(|_| 0)
        }
        _ => Err(Error::NOSYS),
    }
}

/// Copies a path argument in (`NAME_TOO_LONG` over `PATH_MAX`, `INVALID` if not UTF-8).
pub fn path(ptr: u64, len: u64) -> KResult<String> {
    let len = len as usize;
    if len > limits::PATH_MAX {
        return Err(Error::NAME_TOO_LONG);
    }
    let v = copy_vec_from_user(ptr as usize, len, limits::PATH_MAX)?;
    String::from_utf8(v).map_err(|_| Error::INVALID)
}

fn put<T: Pod>(buf: u64, len: u64, v: &T) -> SysResult {
    if (len as usize) < size_of::<T>() {
        return Err(Error::BUFFER_TOO_SMALL);
    }
    write_user(buf as usize, v)?;
    Ok(size_of::<T>() as u64)
}

fn file(h: u64, need: u32) -> KResult<alloc::sync::Arc<File>> {
    let h = u32::try_from(h).map_err(|_| Error::BAD_HANDLE)?;
    proc::current().get::<File>(h, need)
}

fn read_at(h: u64, buf: u64, len: u64, off: u64) -> SysResult {
    let (buf, len) = (buf as usize, len as usize);
    check_range(buf, len)?;
    let f = file(h, rights::READ)?;
    let mut tmp = vec![0u8; len.min(IO_CHUNK)];
    let mut done = 0;
    while done < len {
        let want = (len - done).min(tmp.len());
        let pos = off.checked_add(done as u64).ok_or(Error::OUT_OF_RANGE)?;
        let n = f.node().read_at(pos, &mut tmp[..want])?;
        if n == 0 {
            break;
        }
        copy_to_user(buf + done, &tmp[..n])?;
        done += n;
        if n < want {
            break;
        }
    }
    Ok(done as u64)
}

fn write_at(h: u64, buf: u64, len: u64, off: u64) -> SysResult {
    let (buf, len) = (buf as usize, len as usize);
    check_range(buf, len)?;
    let f = file(h, rights::WRITE)?;
    if off.checked_add(len as u64).is_none_or(|e| e > i64::MAX as u64) {
        return Err(Error::OUT_OF_RANGE);
    }
    let mut tmp = vec![0u8; len.min(IO_CHUNK)];
    let mut done = 0;
    while done < len {
        let n = (len - done).min(tmp.len());
        copy_from_user(&mut tmp[..n], buf + done)?;
        let w = match f.node().write_at(off + done as u64, &tmp[..n]) {
            Ok(w) => w,
            Err(_) if done > 0 => break, // report the bytes written
            Err(e) => return Err(e),
        };
        done += w;
        if w < n {
            break;
        }
    }
    Ok(done as u64)
}

/// Checks the authority (a resource with `SECRETS`: handle, type, then rights), copies and
/// validates the record name, and finds the volume holding the store.
fn secret_target(
    res: u64,
    name: u64,
    len: u64,
) -> KResult<(alloc::sync::Arc<dyn fs::FileSystem>, String)> {
    let res = u32::try_from(res).map_err(|_| Error::BAD_HANDLE)?;
    proc::current().get::<Resource>(res, rights::SECRETS)?;
    let len = len as usize;
    if len == 0 || len > limits::SECRET_NAME_MAX {
        return Err(Error::INVALID);
    }
    let v = copy_vec_from_user(name as usize, len, limits::SECRET_NAME_MAX)?;
    if !vfs::valid_secret_name(&v) {
        return Err(Error::INVALID);
    }
    let name = String::from_utf8(v).map_err(|_| Error::INVALID)?;
    let vol = fs::secret_volume().ok_or(Error::NOT_FOUND)?;
    Ok((vol, name))
}

fn secret_read(res: u64, name: u64, len: u64, buf: u64, cap: u64) -> SysResult {
    let (buf, cap) = (buf as usize, cap as usize);
    let (vol, name) = secret_target(res, name, len)?;
    check_range(buf, cap)?;
    let rec = secrets::read(&*vol, &name)?;
    let data = rec.as_slice();
    if cap < data.len() {
        return Err(Error::BUFFER_TOO_SMALL);
    }
    copy_to_user(buf, data)?;
    Ok(data.len() as u64)
}

fn secret_write(res: u64, name: u64, len: u64, buf: u64, n: u64) -> SysResult {
    let (buf, n) = (buf as usize, n as usize);
    let (vol, name) = secret_target(res, name, len)?;
    if n == 0 || n > limits::SECRET_MAX {
        return Err(Error::INVALID);
    }
    check_range(buf, n)?;
    let mut data = secrets::SecretBuf::zeroed(n);
    copy_from_user(data.as_mut_slice(), buf)?;
    secrets::write(&*vol, &name, data.as_slice())?;
    secrets::note("replaced", &name, proc::current().pid());
    Ok(0)
}
