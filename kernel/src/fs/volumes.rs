//! Volume list (B3/V1): every partition of every disk (GPT, MBR, or a bare filesystem on the
//! whole disk) with the filesystem found in it, its policy and its mount state.
//!
//! **Read-only by construction**: it reads the partition tables and the first 8 KiB of each
//! volume and nothing else. It never writes (not even to `sda`) and it does not register, mount
//! or change anything: [`log_all`] only prints the list at boot (`volumes: ...`). V2 hands the
//! list to userland.
#![allow(dead_code)] // V2 onwards use the rest

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::disk::{DiskFs, map_err};
use super::exfat::{ExFatFs, map_err as exfat_err};
use super::ext::{ExtFs, map_err as ext_err};
use super::fat::{FatFs, map_err as fat_err};
use super::ntfs::{NtfsFs, map_err as ntfs_err};
use super::mounted;
use crate::drivers::block::{self, BlockDevice};
use crate::drivers::partition::{Partition, crc32, le32, le64};
use crate::info;
use crate::object::{Error, KResult};

/// Largest GPT entry array read (same bound as `drivers::partition`).
const MAX_ARRAY: usize = 64 * 1024;
/// Bytes read from the start of a volume to recognise its filesystem.
const PROBE_BYTES: usize = 8192;

/// High bit of the `fs_kind` byte of `FS_FORMAT` (`format_dev_with`): the user confirmed erasing
/// a **protected** volume. Without it a protected volume is never formatted. Files sets it only
/// after two confirmations (same value as `FORMAT_ERASE_PROTECTED` in `user/files/src/computer.rs`).
pub const FORMAT_ERASE_PROTECTED: u8 = 0x80;

/// GPT type GUIDs (on-disk byte order) of partitions hidden by default.
/// EFI System `C12A7328-F81F-11D2-BA4B-00A0C93EC93B`.
const ESP_TYPE: [u8; 16] = [
    0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
];
/// Microsoft recovery `DE94BBA4-06D1-4D40-A16A-BFD50179D6AC`.
const MS_RECOVERY_TYPE: [u8; 16] = [
    0xa4, 0xbb, 0x94, 0xde, 0xd1, 0x06, 0x40, 0x4d, 0xa1, 0x6a, 0xbf, 0xd5, 0x01, 0x79, 0xd6, 0xac,
];
/// Microsoft reserved `E3C9E316-0B5C-4DB8-817D-F92DF00215AE`.
const MS_RESERVED_TYPE: [u8; 16] = [
    0x16, 0xe3, 0xc9, 0xe3, 0x5c, 0x0b, 0xb8, 0x4d, 0x81, 0x7d, 0xf9, 0x2d, 0xf0, 0x02, 0x15, 0xae,
];

/// Filesystem found in a volume (by signature only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fs {
    /// MaxOS's own filesystem (`maxfs` in the code).
    MaxFs,
    Fat32,
    Fat16,
    Fat12,
    ExFat,
    Ntfs,
    Ext,
    LinuxSwap,
    Btrfs,
    Xfs,
    /// First sector all zeroes.
    Blank,
    Unknown,
}

impl Fs {
    pub fn label(self) -> &'static str {
        match self {
            Fs::MaxFs => "MaxFS",
            Fs::Fat32 => "FAT32",
            Fs::Fat16 => "FAT16",
            Fs::Fat12 => "FAT12",
            Fs::ExFat => "exFAT",
            Fs::Ntfs => "NTFS",
            Fs::Ext => "ext",
            Fs::LinuxSwap => "Linux Swap",
            Fs::Btrfs => "Btrfs",
            Fs::Xfs => "XFS",
            Fs::Blank => "blank",
            Fs::Unknown => "unknown",
        }
    }

    /// The kernel has a driver for it.
    pub fn supported(self) -> bool {
        matches!(
            self,
            Fs::MaxFs | Fs::Fat32 | Fs::Fat16 | Fs::Fat12 | Fs::ExFat | Fs::Ntfs | Fs::Ext
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bus {
    Sata,
    Virtio,
    Usb,
    Other,
}

impl Bus {
    pub fn as_str(self) -> &'static str {
        match self {
            Bus::Sata => "sata",
            Bus::Virtio => "virtio",
            Bus::Usb => "usb",
            Bus::Other => "other",
        }
    }
}

/// What MaxOS may do with the volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    ReadWrite,
    ReadOnly,
    /// Never written (and, until a driver says otherwise, never mounted).
    Protected,
}

impl Policy {
    pub fn as_str(self) -> &'static str {
        match self {
            Policy::ReadWrite => "rw",
            Policy::ReadOnly => "ro",
            Policy::Protected => "protected",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Mounted,
    /// A format the kernel can mount, but it is not mounted.
    NotMounted,
    /// A known format without a driver ("unsupported format").
    Unsupported,
    /// Blank or unrecognised.
    Unformatted,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Mounted => "mounted",
            State::NotMounted => "not-mounted",
            State::Unsupported => "unsupported",
            State::Unformatted => "unformatted",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Volume {
    /// Stable-ish id: the GPT unique GUID in hex, or `mbr-<disk>-<slot>` / `disk-<disk>`.
    pub id: String,
    /// Block device name a mount would use (`sdb2`, or `sdb` for a bare filesystem).
    pub dev: String,
    pub disk: String,
    /// Partition number from 1; 0 = the whole disk.
    pub index: usize,
    /// First block on the disk and length, in the disk's blocks.
    pub start: u64,
    pub blocks: u64,
    pub block_size: usize,
    pub bus: Bus,
    pub removable: bool,
    pub fs: Fs,
    pub policy: Policy,
    pub state: State,
    /// EFI, recovery and reserved partitions.
    pub hidden: bool,
    /// Disk model from the driver (may be empty).
    pub model: String,
    /// GPT partition name (may be empty).
    pub label: String,
    pub mount_path: Option<String>,
    /// Free bytes, known only for mounted volumes.
    pub free_bytes: Option<u64>,
}

impl Volume {
    pub fn size_bytes(&self) -> u64 {
        self.blocks.saturating_mul(self.block_size as u64)
    }
}

/// A partition table entry before its filesystem is looked at.
struct Entry {
    index: usize,
    start: u64,
    blocks: u64,
    hidden: bool,
    label: String,
    id: String,
}

/// Disks are named `sda`, `vdb`: a letter last. Partitions end in a digit (`vdd2`).
fn is_disk_name(name: &str) -> bool {
    name.chars().last().is_some_and(|c| c.is_ascii_lowercase())
}

fn bus_of(name: &str) -> Bus {
    if name.starts_with("sd") {
        Bus::Sata
    } else if name.starts_with("vd") {
        Bus::Virtio
    } else if name.starts_with("usb") {
        Bus::Usb
    } else {
        Bus::Other
    }
}

/// Reads `blocks` blocks at `lba`; `None` if out of range or on an I/O error.
fn read(disk: &dyn BlockDevice, lba: u64, blocks: u64) -> Option<Vec<u8>> {
    if blocks == 0 || lba.checked_add(blocks)? > disk.num_blocks() {
        return None;
    }
    let mut buf = vec![0u8; (blocks as usize).checked_mul(disk.block_size())?];
    disk.read_blocks(lba, &mut buf).ok()?;
    Some(buf)
}

/// Filesystem signature in the first bytes of a volume.
pub fn classify(b: &[u8]) -> Fs {
    if b.len() < 512 {
        return Fs::Unknown;
    }
    let magic = b"MAXFS\0\0\x01";
    let legacy = b"VIBEFS\0\x01";
    // Superblock slots are blocks 0 and 1 (4 KiB blocks); either may hold the newest commit.
    let s0 = &b[0..8] == magic || &b[0..8] == legacy;
    let s1 = b.len() >= 4104 && (&b[4096..4104] == magic || &b[4096..4104] == legacy);
    if s0 || s1 {
        Fs::MaxFs
    } else if &b[3..11] == b"NTFS    " {
        Fs::Ntfs
    } else if &b[3..11] == b"EXFAT   " {
        Fs::ExFat
    } else if &b[82..90] == b"FAT32   " {
        Fs::Fat32
    } else if &b[54..62] == b"FAT16   " {
        Fs::Fat16
    } else if &b[54..62] == b"FAT12   " {
        Fs::Fat12
    } else if b.len() >= 1082 && b[1080] == 0x53 && b[1081] == 0xef {
        Fs::Ext
    } else if &b[0..4] == b"XFSB" {
        Fs::Xfs
    } else if b.len() >= 4096 && &b[4086..4096] == b"SWAPSPACE2" {
        Fs::LinuxSwap
    } else if b[..512].iter().all(|&x| x == 0) {
        Fs::Blank
    } else {
        Fs::Unknown
    }
}

fn detect(disk: &dyn BlockDevice, start: u64, blocks: u64) -> Fs {
    let n = (PROBE_BYTES.div_ceil(disk.block_size()) as u64).min(blocks);
    let fs = match read(disk, start, n) {
        Some(b) => classify(&b),
        None => Fs::Unknown,
    };
    if fs == Fs::Unknown && blocks > 128 && disk.block_size() == 512 {
        if let Some(sec) = read(disk, start + 128, 1)
            && &sec[0x40..0x48] == b"_BHRfS_M"
        {
            return Fs::Btrfs;
        }
    }
    fs
}

/// The GPT partitions of `disk` (primary header and array, both CRCs checked, like
/// `drivers::partition::find`). `None` if there is no valid GPT.
fn gpt_entries(disk: &dyn BlockDevice) -> Option<Vec<Entry>> {
    let bs = disk.block_size();
    if disk.num_blocks() < 3 {
        return None;
    }
    let mut hdr = read(disk, 1, 1)?;
    if &hdr[0..8] != b"EFI PART" {
        return None;
    }
    let hsize = le32(&hdr, 12) as usize;
    if !(92..=bs).contains(&hsize) {
        return None;
    }
    let want = le32(&hdr, 16);
    hdr[16..20].fill(0);
    if crc32(&hdr[..hsize]) != want || le64(&hdr, 24) != 1 {
        return None;
    }
    let (first_usable, last_usable) = (le64(&hdr, 40), le64(&hdr, 48));
    let entries = le64(&hdr, 72);
    let (n, esz) = (le32(&hdr, 80) as usize, le32(&hdr, 84) as usize);
    if esz < 128 || !esz.is_power_of_two() || n == 0 || n.checked_mul(esz)? > MAX_ARRAY {
        return None;
    }
    let array_blocks = (n * esz).div_ceil(bs) as u64;
    if last_usable >= disk.num_blocks() || entries.checked_add(array_blocks)? > disk.num_blocks() {
        return None;
    }
    let arr = read(disk, entries, array_blocks)?;
    if crc32(&arr[..n * esz]) != le32(&hdr, 88) {
        return None;
    }
    let mut out = Vec::new();
    for (i, e) in arr[..n * esz].chunks(esz).enumerate() {
        let ty = &e[0..16];
        if ty.iter().all(|&b| b == 0) {
            continue;
        }
        let (first, last) = (le64(e, 32), le64(e, 40));
        if first < first_usable || last > last_usable || first > last {
            continue;
        }
        let units = e[56..128]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0);
        let label: String = char::decode_utf16(units)
            .map(|r| r.unwrap_or('?'))
            .take(36)
            .collect();
        let mut id = String::new();
        for b in &e[16..32] {
            id.push_str(&format!("{:02x}", b));
        }
        let hidden = ty == &ESP_TYPE[..]
            || ty == &MS_RECOVERY_TYPE[..]
            || ty == &MS_RESERVED_TYPE[..];
        out.push(Entry {
            index: i + 1,
            start: first,
            blocks: last - first + 1,
            hidden,
            label,
            id,
        });
    }
    Some(out)
}

/// A disk with a filesystem (or nothing at all) from its first block and no partition table.
fn whole_disk(disk: &dyn BlockDevice) -> Option<Vec<Entry>> {
    match detect(disk, 0, disk.num_blocks()) {
        Fs::Unknown => None,
        _ => Some(vec![Entry {
            index: 0,
            start: 0,
            blocks: disk.num_blocks(),
            hidden: false,
            label: String::new(),
            id: format!("disk-{}", disk.name()),
        }]),
    }
}

/// The primary MBR partitions of `disk` (extended partitions are skipped). `None` if there is
/// no MBR, or it is a protective MBR whose GPT was not valid.
fn mbr_entries(disk: &dyn BlockDevice) -> Option<Vec<Entry>> {
    let sec = read(disk, 0, 1)?;
    if sec[510] != 0x55 || sec[511] != 0xaa {
        return None;
    }
    let mut out = Vec::new();
    for slot in 0..4usize {
        let e = &sec[446 + slot * 16..446 + slot * 16 + 16];
        let ty = e[4];
        if ty == 0xee {
            return None;
        }
        if ty == 0 || ty == 0x05 || ty == 0x0f || ty == 0x85 {
            continue;
        }
        let (start, count) = (le32(e, 8) as u64, le32(e, 12) as u64);
        match start.checked_add(count) {
            Some(end) if count > 0 && end <= disk.num_blocks() => {}
            _ => continue,
        }
        out.push(Entry {
            index: slot + 1,
            start,
            blocks: count,
            hidden: ty == 0xef || ty == 0x27,
            label: String::new(),
            id: format!("mbr-{}-{}", disk.name(), slot + 1),
        });
    }
    Some(out)
}

fn policy_for(fs: Fs, removable: bool, read_only: bool, is_sda: bool) -> Policy {
    if is_sda {
        return Policy::Protected;
    }
    match fs {
        Fs::MaxFs | Fs::Fat32 | Fs::Fat16 | Fs::Fat12 | Fs::ExFat | Fs::Ntfs | Fs::Blank
            if read_only =>
        {
            Policy::ReadOnly
        }
        Fs::MaxFs | Fs::Blank => Policy::ReadWrite,
        Fs::Fat32 | Fs::Fat16 | Fs::Fat12 | Fs::ExFat | Fs::Ntfs if removable => Policy::ReadWrite,
        Fs::Ext => Policy::ReadOnly,
        _ if removable => Policy::ReadOnly,
        _ => Policy::Protected,
    }
}

/// Every volume of every disk. Only reads.
pub fn scan() -> Vec<Volume> {
    let mounts = mounted();
    let mut out = Vec::new();
    for disk in block::devices() {
        let dname = String::from(disk.name());
        if !is_disk_name(&dname) || disk.num_blocks() < 2 {
            continue;
        }
        if !(512..=4096).contains(&disk.block_size()) {
            continue;
        }
        let d: &dyn BlockDevice = &*disk;
        let entries = gpt_entries(d)
            .or_else(|| whole_disk(d))
            .or_else(|| mbr_entries(d))
            .unwrap_or_default();
        for e in entries {
            let dev = if e.index == 0 {
                dname.clone()
            } else {
                format!("{}{}", dname, e.index)
            };
            let fs = detect(d, e.start, e.blocks);
            let bus = bus_of(&dname);
            let removable = bus == Bus::Usb;
            let suffix = format!(" {}", dev);
            let mount = mounts
                .iter()
                .find(|(_, m)| m.name().ends_with(suffix.as_str()));
            let (mount_path, free_bytes) = match mount {
                Some((p, m)) => (
                    Some(p.clone()),
                    m.statfs()
                        .ok()
                        .map(|s| s.avail_blocks.saturating_mul(s.block_size as u64)),
                ),
                None => (None, None),
            };
            let state = if mount_path.is_some() {
                State::Mounted
            } else if fs.supported() {
                State::NotMounted
            } else if matches!(fs, Fs::Blank | Fs::Unknown) {
                State::Unformatted
            } else {
                State::Unsupported
            };
            out.push(Volume {
                id: e.id,
                dev,
                disk: dname.clone(),
                index: e.index,
                start: e.start,
                blocks: e.blocks,
                block_size: disk.block_size(),
                bus,
                removable,
                fs,
                policy: policy_for(fs, removable, disk.read_only(), dname == "sda"),
                state,
                hidden: e.hidden,
                model: String::from(disk.model()),
                label: e.label,
                mount_path,
                free_bytes,
            });
        }
    }
    // The system volume (`/data`) always comes first; the rest keeps the disks' order (the
    // sort is stable), so every list built from this one starts with it.
    out.sort_by_key(|v| v.mount_path.as_deref() != Some(maxos_abi::paths::DATA_DIR));
    out
}

/// Mounts a supported volume (`dev`, e.g. `usba1` or `sdb2`) at `/<dev>`. A protected volume
/// (any disk MaxOS did not create, `sda` always) is mounted **read-only**: mounting it never
/// writes to it; only an explicit, confirmed format does (see `FORMAT_ERASE_PROTECTED`).
pub fn mount_dev(dev: &str) -> KResult<String> {
    let list = scan();
    let v = list.into_iter().find(|v| v.dev == dev).ok_or(Error::NOT_FOUND)?;
    if let Some(p) = v.mount_path {
        return Ok(p);
    }
    if !v.fs.supported() {
        return Err(Error::UNSUPPORTED);
    }
    let disk = block::find(&v.disk).ok_or(Error::NOT_FOUND)?;
    let bdev: alloc::sync::Arc<dyn BlockDevice> = if v.index == 0 {
        disk
    } else {
        Partition::slice(disk, String::from(dev), v.start, v.blocks)
    };
    // Read-only unless the policy says read/write: protected volumes are never written.
    let ro = v.policy != Policy::ReadWrite;
    let fs: alloc::sync::Arc<dyn super::FileSystem> = match v.fs {
        Fs::MaxFs => DiskFs::mount(bdev, ro, true).map_err(map_err)?,
        Fs::Fat32 | Fs::Fat16 | Fs::Fat12 => FatFs::mount(bdev, ro).map_err(fat_err)?,
        Fs::ExFat => ExFatFs::mount(bdev, ro).map_err(exfat_err)?,
        Fs::Ntfs => NtfsFs::mount(bdev, ro).map_err(ntfs_err)?,
        Fs::Ext => ExtFs::mount(bdev).map_err(ext_err)?,
        _ => return Err(Error::UNSUPPORTED),
    };
    let path = if maxos_abi::paths::STORAGE_DIR == "/" {
        format!("/{}", dev)
    } else {
        format!("{}/{}", maxos_abi::paths::STORAGE_DIR, dev)
    };
    super::mount(&path, fs)?;
    Ok(path)
}

/// Automatically mounts all non-hidden, non-protected supported volumes (MaxFS, FAT32)
/// that are not mounted yet (never touches `sda` or protected internal disks).
pub fn automount_all() {
    for v in scan() {
        if v.hidden || v.state != State::NotMounted || !v.fs.supported() || v.policy == Policy::Protected {
            continue;
        }
        if let Err(e) = mount_dev(&v.dev) {
            crate::warn!("volumes: automount {} failed: {:?}", v.dev, e);
        }
    }
}

/// Syncs, unmounts and flushes a mounted extra/removable volume (`dev`).
pub fn eject_dev(dev: &str) -> KResult<()> {
    let list = scan();
    let v = list.into_iter().find(|v| v.dev == dev).ok_or(Error::NOT_FOUND)?;
    let path = v.mount_path.ok_or(Error::NOT_FOUND)?;
    if path == "/" || path == maxos_abi::paths::DATA_DIR {
        return Err(Error::BUSY);
    }
    let fs = super::unmount(&path)?;
    let _ = fs.sync();
    if let Some(disk) = block::find(&v.disk) {
        let _ = disk.flush();
    }
    info!("volumes: ejected {} from {}", dev, path);
    Ok(())
}

/// Formats a non-protected, non-system volume (`dev`, e.g. `usba1` or `sdb2`) as MaxFS.
pub fn format_dev(dev: &str) -> KResult<()> {
    format_dev_with(dev, maxos_abi::VolumeInfo::FS_MAXFS, "")
}

/// Formats a non-system volume (`dev`) with the requested filesystem (`fs_kind`) and optional
/// volume `label`. Hidden partitions (EFI, recovery, reserved) and the `/data` volume are never
/// formatted. A protected volume is formatted only if `fs_kind` carries `FORMAT_ERASE_PROTECTED`
/// (the caller says the user confirmed it); the bit is not part of the filesystem kind.
pub fn format_dev_with(dev: &str, fs_kind: u8, label: &str) -> KResult<()> {
    let list = scan();
    let v = list.into_iter().find(|v| v.dev == dev).ok_or(Error::NOT_FOUND)?;
    if v.hidden || v.mount_path.as_deref() == Some(maxos_abi::paths::DATA_DIR) {
        return Err(Error::ACCESS);
    }
    let confirmed = fs_kind & FORMAT_ERASE_PROTECTED != 0;
    let fs_kind = fs_kind & !FORMAT_ERASE_PROTECTED;
    if (v.policy == Policy::Protected || v.disk == "sda") && !confirmed {
        return Err(Error::ACCESS);
    }
    let kind = if fs_kind == 0 {
        maxos_abi::VolumeInfo::FS_MAXFS
    } else {
        fs_kind
    };
    if !matches!(
        kind,
        maxos_abi::VolumeInfo::FS_MAXFS
            | maxos_abi::VolumeInfo::FS_FAT32
            | maxos_abi::VolumeInfo::FS_EXFAT
            | maxos_abi::VolumeInfo::FS_NTFS
    ) {
        return Err(Error::UNSUPPORTED);
    }
    if let Some(ref p) = v.mount_path {
        if p == "/" || p == maxos_abi::paths::DATA_DIR {
            return Err(Error::BUSY);
        }
        let fs = super::unmount(p)?;
        let _ = fs.sync();
    }
    let disk = block::find(&v.disk).ok_or(Error::NOT_FOUND)?;
    let bdev: alloc::sync::Arc<dyn BlockDevice> = if v.index == 0 {
        disk
    } else {
        Partition::slice(disk, String::from(dev), v.start, v.blocks)
    };
    match kind {
        maxos_abi::VolumeInfo::FS_MAXFS => DiskFs::format(&bdev).map_err(map_err)?,
        maxos_abi::VolumeInfo::FS_FAT32 => FatFs::format(bdev.clone(), label)?,
        maxos_abi::VolumeInfo::FS_EXFAT => ExFatFs::format(bdev.clone(), label)?,
        maxos_abi::VolumeInfo::FS_NTFS => NtfsFs::format(bdev.clone(), label)?,
        _ => return Err(Error::UNSUPPORTED),
    }
    let _ = bdev.flush();
    info!("volumes: formatted {} (fs={})", dev, kind);
    Ok(())
}

/// Writes a new on-disk volume label for supported writable filesystems.
pub fn set_label_dev(dev: &str, label: &str) -> KResult<()> {
    let list = scan();
    let v = list.into_iter().find(|v| v.dev == dev).ok_or(Error::NOT_FOUND)?;
    if v.hidden || v.policy != Policy::ReadWrite || v.disk == "sda" {
        return Err(Error::ACCESS);
    }
    let was_mounted = v.mount_path.is_some();
    if let Some(ref p) = v.mount_path {
        if p == "/" || p == maxos_abi::paths::DATA_DIR {
            return Err(Error::BUSY);
        }
        let fs = super::unmount(p)?;
        let _ = fs.sync();
    }
    let disk = block::find(&v.disk).ok_or(Error::NOT_FOUND)?;
    let bdev: alloc::sync::Arc<dyn BlockDevice> = if v.index == 0 {
        disk
    } else {
        Partition::slice(disk, String::from(dev), v.start, v.blocks)
    };
    let res = match v.fs {
        Fs::Fat32 | Fs::Fat16 | Fs::Fat12 => FatFs::set_label(bdev.clone(), label),
        Fs::ExFat => ExFatFs::set_label(bdev.clone(), label),
        Fs::Ntfs => NtfsFs::set_label(bdev.clone(), label),
        _ => Err(Error::UNSUPPORTED),
    };
    let _ = bdev.flush();
    if was_mounted {
        let _ = mount_dev(dev);
    }
    res
}

/// `1.5 GiB`, `64 MiB`, `300 KiB` (one decimal for GiB and TiB).
pub fn fmt_size(b: u64) -> String {
    const K: u64 = 1024;
    if b >= K * K * K * K {
        let u = K * K * K * K;
        format!("{}.{} TiB", b / u, (b % u) * 10 / u)
    } else if b >= K * K * K {
        let u = K * K * K;
        format!("{}.{} GiB", b / u, (b % u) * 10 / u)
    } else if b >= K * K {
        format!("{} MiB", b / (K * K))
    } else {
        format!("{} KiB", b / K)
    }
}

/// Prints the list (one `volumes:` line per volume) to the kernel log.
pub fn log_all() {
    let list = scan();
    if list.is_empty() {
        info!("volumes: none");
        return;
    }
    for v in &list {
        info!(
            "volumes: {} {} {} {} {}/{}{}{}{}{}",
            v.dev,
            fmt_size(v.size_bytes()),
            v.bus.as_str(),
            v.fs.label(),
            v.policy.as_str(),
            v.state.as_str(),
            if v.hidden { " hidden" } else { "" },
            match &v.mount_path {
                Some(p) => format!(" at {}", p),
                None => String::new(),
            },
            match v.free_bytes {
                Some(f) => format!(" ({} free)", fmt_size(f)),
                None => String::new(),
            },
            if v.label.is_empty() {
                String::new()
            } else {
                format!(" \"{}\"", v.label)
            },
        );
    }
}
