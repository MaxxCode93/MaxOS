//! Pure `no_std` FAT12/FAT16/FAT32 filesystem (read/write, LFN/VFAT long names + 8.3).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Io,
    Invalid,
    NotFound,
    AlreadyExists,
    IsDir,
    NotDir,
    NotEmpty,
    NoSpace,
    ReadOnly,
}

pub trait BlockDevice {
    fn block_size(&self) -> usize;
    fn num_blocks(&self) -> u64;
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error>;
    fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), Error>;
    fn flush(&self) -> Result<(), Error>;
}

const EOC32: u32 = 0x0FFF_FFFF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FatKind {
    Fat12,
    Fat16,
    Fat32,
}

const ATTR_RO: u8 = 0x01;
const ATTR_HIDDEN: u8 = 0x02;
const ATTR_SYSTEM: u8 = 0x04;
const ATTR_VOL_ID: u8 = 0x08;
const ATTR_DIR: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_LFN: u8 = ATTR_RO | ATTR_HIDDEN | ATTR_SYSTEM | ATTR_VOL_ID;

#[derive(Clone, Debug)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub first_cluster: u32,
    pub size: u32,
    pub mtime: u64,
    pub entry_sector: u64,
    pub entry_off: usize,
    pub lfn_count: usize,
}

pub struct Fat32<D: BlockDevice> {
    dev: D,
    pub kind: FatKind,
    pub bytes_per_sector: usize,
    pub sectors_per_cluster: usize,
    pub reserved_sectors: u64,
    pub num_fats: u64,
    pub fat_size: u64,
    pub root_entry_count: u64,
    pub root_dir_start: u64,
    pub root_dir_sectors: u64,
    pub root_cluster: u32,
    pub data_start: u64,
    pub total_clusters: u32,
    pub read_only: bool,
    free_cache: AtomicU64,
    /// Single-slot lock-free cluster seek cache: `(first_cluster[20] | pos_idx[20] | cur[24])`.
    seek_cache: AtomicU64,
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn put_le16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_le32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

impl<D: BlockDevice> Fat32<D> {
    pub fn mount(dev: D, read_only: bool) -> Result<Self, Error> {
        let bs = dev.block_size();
        if bs < 512 || bs > 4096 || !bs.is_power_of_two() {
            return Err(Error::Invalid);
        }
        let mut bpb = vec![0u8; bs];
        dev.read_block(0, &mut bpb)?;
        if bpb[510] != 0x55 || bpb[511] != 0xAA {
            return Err(Error::Invalid);
        }
        let bytes_per_sector = le16(&bpb, 11) as usize;
        let sectors_per_cluster = bpb[13] as usize;
        let reserved_sectors = le16(&bpb, 14) as u64;
        let num_fats = bpb[16] as u64;
        let root_entry_count = le16(&bpb, 17) as u64;
        let tot16 = le16(&bpb, 19) as u64;
        let tot32 = le32(&bpb, 32) as u64;
        let total_sectors = if tot16 != 0 { tot16 } else { tot32 };
        let fat16 = le16(&bpb, 22) as u64;
        let fat32 = le32(&bpb, 36) as u64;
        let fat_size = if fat16 != 0 { fat16 } else { fat32 };
        let root_cluster_raw = le32(&bpb, 44);

        if bytes_per_sector != bs
            || sectors_per_cluster == 0
            || !sectors_per_cluster.is_power_of_two()
            || num_fats == 0
            || fat_size == 0
        {
            return Err(Error::Invalid);
        }
        let root_dir_sectors = (root_entry_count * 32 + bs as u64 - 1) / bs as u64;
        let root_dir_start = reserved_sectors + num_fats * fat_size;
        let data_start = root_dir_start + root_dir_sectors;
        if total_sectors <= data_start {
            return Err(Error::Invalid);
        }
        let data_sectors = total_sectors - data_start;
        let total_clusters = (data_sectors / sectors_per_cluster as u64) as u32;
        if total_clusters < 2 {
            return Err(Error::Invalid);
        }

        let kind = if fat16 == 0 && root_entry_count == 0 {
            if root_cluster_raw < 2 {
                return Err(Error::Invalid);
            }
            FatKind::Fat32
        } else if total_clusters < 4085 {
            FatKind::Fat12
        } else if total_clusters < 65525 {
            FatKind::Fat16
        } else {
            if root_cluster_raw < 2 {
                return Err(Error::Invalid);
            }
            FatKind::Fat32
        };
        let root_cluster = if kind == FatKind::Fat32 { root_cluster_raw } else { 0 };

        Ok(Self {
            dev,
            kind,
            bytes_per_sector,
            sectors_per_cluster,
            reserved_sectors,
            num_fats,
            fat_size,
            root_entry_count,
            root_dir_start,
            root_dir_sectors,
            root_cluster,
            data_start,
            total_clusters,
            read_only,
            free_cache: AtomicU64::new(u64::MAX),
            seek_cache: AtomicU64::new(0),
        })
    }

    fn is_eoc(&self, val: u32) -> bool {
        match self.kind {
            FatKind::Fat12 => val >= 0x0FF8,
            FatKind::Fat16 => val >= 0xFFF8,
            FatKind::Fat32 => val >= 0x0FFF_FFF8,
        }
    }

    fn eoc_val(&self) -> u32 {
        match self.kind {
            FatKind::Fat12 => 0x0FFF,
            FatKind::Fat16 => 0xFFFF,
            FatKind::Fat32 => EOC32,
        }
    }

    pub fn cluster_bytes(&self) -> usize {
        self.bytes_per_sector * self.sectors_per_cluster
    }

    pub fn cluster_lba(&self, cluster: u32) -> u64 {
        self.data_start + (cluster.saturating_sub(2) as u64) * self.sectors_per_cluster as u64
    }

    pub fn read_fat(&self, cluster: u32) -> Result<u32, Error> {
        if cluster < 2 || cluster >= self.total_clusters + 2 {
            return Err(Error::Invalid);
        }
        let bs = self.bytes_per_sector as u64;
        let mut buf = vec![0u8; self.bytes_per_sector];
        match self.kind {
            FatKind::Fat32 => {
                let byte_off = cluster as u64 * 4;
                let sec = self.reserved_sectors + byte_off / bs;
                let off = (byte_off % bs) as usize;
                self.dev.read_block(sec, &mut buf)?;
                Ok(le32(&buf, off) & 0x0FFF_FFFF)
            }
            FatKind::Fat16 => {
                let byte_off = cluster as u64 * 2;
                let sec = self.reserved_sectors + byte_off / bs;
                let off = (byte_off % bs) as usize;
                self.dev.read_block(sec, &mut buf)?;
                Ok(le16(&buf, off) as u32)
            }
            FatKind::Fat12 => {
                let byte_off = cluster as u64 + cluster as u64 / 2;
                let sec = self.reserved_sectors + byte_off / bs;
                let off = (byte_off % bs) as usize;
                self.dev.read_block(sec, &mut buf)?;
                let b0 = buf[off] as u16;
                let b1 = if off + 1 < self.bytes_per_sector {
                    buf[off + 1] as u16
                } else {
                    self.dev.read_block(sec + 1, &mut buf)?;
                    buf[0] as u16
                };
                let raw = b0 | (b1 << 8);
                let val = if cluster & 1 == 0 { raw & 0x0FFF } else { raw >> 4 };
                Ok(val as u32)
            }
        }
    }

    pub fn write_fat(&mut self, cluster: u32, val: u32) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if cluster < 2 || cluster >= self.total_clusters + 2 {
            return Err(Error::Invalid);
        }
        self.free_cache.store(u64::MAX, Ordering::Relaxed);
        self.seek_cache.store(0, Ordering::Relaxed);
        let bs = self.bytes_per_sector as u64;
        let mut buf = vec![0u8; self.bytes_per_sector];
        for f in 0..self.num_fats {
            let fat_base = self.reserved_sectors + f * self.fat_size;
            match self.kind {
                FatKind::Fat32 => {
                    let byte_off = cluster as u64 * 4;
                    let sec = fat_base + byte_off / bs;
                    let off = (byte_off % bs) as usize;
                    self.dev.read_block(sec, &mut buf)?;
                    let old = le32(&buf, off);
                    put_le32(&mut buf, off, (old & 0xF000_0000) | (val & 0x0FFF_FFFF));
                    self.dev.write_block(sec, &buf)?;
                }
                FatKind::Fat16 => {
                    let byte_off = cluster as u64 * 2;
                    let sec = fat_base + byte_off / bs;
                    let off = (byte_off % bs) as usize;
                    self.dev.read_block(sec, &mut buf)?;
                    put_le16(&mut buf, off, val as u16);
                    self.dev.write_block(sec, &buf)?;
                }
                FatKind::Fat12 => {
                    let byte_off = cluster as u64 + cluster as u64 / 2;
                    let sec = fat_base + byte_off / bs;
                    let off = (byte_off % bs) as usize;
                    self.dev.read_block(sec, &mut buf)?;
                    let mut buf2 = vec![0u8; self.bytes_per_sector];
                    let spans = off + 1 >= self.bytes_per_sector;
                    if spans {
                        self.dev.read_block(sec + 1, &mut buf2)?;
                    }
                    let b0 = buf[off];
                    let b1 = if spans { buf2[0] } else { buf[off + 1] };
                    let mut raw = (b0 as u16) | ((b1 as u16) << 8);
                    let v12 = (val as u16) & 0x0FFF;
                    if cluster & 1 == 0 {
                        raw = (raw & 0xF000) | v12;
                    } else {
                        raw = (raw & 0x000F) | (v12 << 4);
                    }
                    buf[off] = (raw & 0xFF) as u8;
                    self.dev.write_block(sec, &buf)?;
                    if spans {
                        buf2[0] = (raw >> 8) as u8;
                        self.dev.write_block(sec + 1, &buf2)?;
                    } else {
                        buf[off + 1] = (raw >> 8) as u8;
                        self.dev.write_block(sec, &buf)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn alloc_cluster(&mut self, prev: Option<u32>) -> Result<u32, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let max_c = self.total_clusters + 2;
        let eoc = self.eoc_val();
        for c in 2..max_c {
            if self.read_fat(c)? == 0 {
                self.write_fat(c, eoc)?;
                if let Some(p) = prev {
                    self.write_fat(p, c)?;
                }
                let zero = vec![0u8; self.bytes_per_sector];
                let base = self.cluster_lba(c);
                for s in 0..self.sectors_per_cluster as u64 {
                    self.dev.write_block(base + s, &zero)?;
                }
                return Ok(c);
            }
        }
        Err(Error::NoSpace)
    }

    pub fn free_chain(&mut self, start: u32) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let mut cur = start;
        while cur >= 2 && cur < self.total_clusters + 2 {
            let next = self.read_fat(cur)?;
            self.write_fat(cur, 0)?;
            if self.is_eoc(next) || next < 2 {
                break;
            }
            cur = next;
        }
        Ok(())
    }

    /// Fast cached FAT lookup reusing `buf` and `cached_sec` (`u64::MAX` = empty).
    fn read_fat_cached(
        &self,
        cluster: u32,
        cached_sec: &mut u64,
        buf: &mut [u8],
    ) -> Result<u32, Error> {
        if cluster < 2 || cluster >= self.total_clusters + 2 {
            return Err(Error::Invalid);
        }
        let bs = self.bytes_per_sector as u64;
        match self.kind {
            FatKind::Fat32 => {
                let byte_off = cluster as u64 * 4;
                let sec = self.reserved_sectors + byte_off / bs;
                let off = (byte_off % bs) as usize;
                if *cached_sec != sec {
                    self.dev.read_block(sec, buf)?;
                    *cached_sec = sec;
                }
                Ok(le32(buf, off) & 0x0FFF_FFFF)
            }
            FatKind::Fat16 => {
                let byte_off = cluster as u64 * 2;
                let sec = self.reserved_sectors + byte_off / bs;
                let off = (byte_off % bs) as usize;
                if *cached_sec != sec {
                    self.dev.read_block(sec, buf)?;
                    *cached_sec = sec;
                }
                Ok(le16(buf, off) as u32)
            }
            FatKind::Fat12 => self.read_fat(cluster),
        }
    }

    pub fn free_clusters(&self) -> Result<u32, Error> {
        let cached = self.free_cache.load(Ordering::Relaxed);
        if cached != u64::MAX {
            return Ok(cached as u32);
        }
        let max_c = self.total_clusters + 2;
        if self.kind == FatKind::Fat32 && self.reserved_sectors > 1 {
            let mut fsinfo = vec![0u8; self.bytes_per_sector];
            if self.dev.read_block(1, &mut fsinfo).is_ok()
                && fsinfo.len() >= 512
                && le32(&fsinfo, 0) == 0x4161_5252
                && le32(&fsinfo, 484) == 0x6141_7272
            {
                let cnt = le32(&fsinfo, 488);
                if cnt <= self.total_clusters {
                    self.free_cache.store(cnt as u64, Ordering::Relaxed);
                    return Ok(cnt);
                }
            }
        }
        let mut free = 0u32;
        if self.kind == FatKind::Fat12 {
            for c in 2..max_c {
                if self.read_fat(c)? == 0 {
                    free += 1;
                }
            }
            self.free_cache.store(free as u64, Ordering::Relaxed);
            return Ok(free);
        }
        let mut buf = vec![0u8; self.bytes_per_sector];
        let step = if self.kind == FatKind::Fat16 { 2 } else { 4 };
        let entries_per_sec = self.bytes_per_sector / step;
        for sec_idx in 0..self.fat_size {
            self.dev.read_block(self.reserved_sectors + sec_idx, &mut buf)?;
            for i in 0..entries_per_sec {
                let c = (sec_idx as usize * entries_per_sec + i) as u32;
                if c < 2 {
                    continue;
                }
                if c >= max_c {
                    self.free_cache.store(free as u64, Ordering::Relaxed);
                    return Ok(free);
                }
                let val = if step == 2 {
                    le16(&buf, i * 2) as u32
                } else {
                    le32(&buf, i * 4) & 0x0FFF_FFFF
                };
                if val == 0 {
                    free += 1;
                }
            }
        }
        self.free_cache.store(free as u64, Ordering::Relaxed);
        Ok(free)
    }

    fn dir_sectors(&self, dir_cluster: u32) -> Result<Vec<u64>, Error> {
        let mut out = Vec::new();
        if dir_cluster == 0 {
            if self.kind == FatKind::Fat32 {
                return Err(Error::Invalid);
            }
            for s in 0..self.root_dir_sectors {
                out.push(self.root_dir_start + s);
            }
            return Ok(out);
        }
        let mut cur = dir_cluster;
        while cur >= 2 && cur < self.total_clusters + 2 {
            let base = self.cluster_lba(cur);
            for s in 0..self.sectors_per_cluster as u64 {
                out.push(base + s);
            }
            let next = self.read_fat(cur)?;
            if self.is_eoc(next) {
                break;
            }
            cur = next;
        }
        Ok(out)
    }

    pub fn read_dir(&self, start_cluster: u32) -> Result<Vec<DirEntry>, Error> {
        let mut out = Vec::new();
        let mut lfn_parts: Vec<(u8, [u16; 13])> = Vec::new();
        let mut sec_buf = vec![0u8; self.bytes_per_sector];
        let sectors = self.dir_sectors(start_cluster)?;

        for lba in sectors {
            self.dev.read_block(lba, &mut sec_buf)?;
            for off in (0..self.bytes_per_sector).step_by(32) {
                let e = &sec_buf[off..off + 32];
                let first = e[0];
                if first == 0x00 {
                    return Ok(out);
                }
                if first == 0xE5 {
                    lfn_parts.clear();
                    continue;
                }
                let attr = e[11];
                if attr == ATTR_LFN {
                    let ord = first & 0x1F;
                    let mut chars = [0u16; 13];
                    for k in 0..5 {
                        chars[k] = le16(e, 1 + k * 2);
                    }
                    for k in 0..6 {
                        chars[5 + k] = le16(e, 14 + k * 2);
                    }
                    for k in 0..2 {
                        chars[11 + k] = le16(e, 28 + k * 2);
                    }
                    lfn_parts.push((ord, chars));
                    continue;
                }
                if attr & ATTR_VOL_ID != 0 {
                    lfn_parts.clear();
                    continue;
                }
                let lfn_count = lfn_parts.len();
                let name = if !lfn_parts.is_empty() {
                    lfn_parts.sort_by_key(|p| p.0);
                    let mut utf16 = Vec::new();
                    for (_, ch) in &lfn_parts {
                        for &u in ch {
                            if u == 0x0000 || u == 0xFFFF {
                                break;
                            }
                            utf16.push(u);
                        }
                    }
                    lfn_parts.clear();
                    String::from_utf16_lossy(&utf16)
                } else {
                    short_name(e)
                };
                if name == "." || name == ".." {
                    continue;
                }
                let hi = if self.kind == FatKind::Fat32 { le16(e, 20) as u32 } else { 0 };
                let lo = le16(e, 26) as u32;
                let first_cluster = (hi << 16) | lo;
                let size = le32(e, 28);
                out.push(DirEntry {
                    name,
                    is_dir: attr & ATTR_DIR != 0,
                    first_cluster,
                    size,
                    mtime: 0,
                    entry_sector: lba,
                    entry_off: off,
                    lfn_count,
                });
            }
        }
        Ok(out)
    }

    pub fn lookup(&self, dir_cluster: u32, name: &str) -> Result<DirEntry, Error> {
        let entries = self.read_dir(dir_cluster)?;
        entries
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .ok_or(Error::NotFound)
    }

    pub fn read_file(&self, first_cluster: u32, file_size: u32, offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        if offset >= file_size as u64 || out.is_empty() || first_cluster < 2 {
            return Ok(0);
        }
        let max_read = ((file_size as u64 - offset) as usize).min(out.len());
        let cb = self.cluster_bytes();
        let target_idx = offset / (cb as u64);
        let mut cur = first_cluster;
        let mut pos_idx = 0u64;

        // Jump from the last sequential position if this read continues forward in the same file.
        let packed = self.seek_cache.load(Ordering::Relaxed);
        if packed != 0 && (first_cluster as u64) < (1 << 20) {
            let c_first = (packed >> 44) & 0xF_FFFF;
            let c_idx = (packed >> 24) & 0xF_FFFF;
            let c_cur = (packed & 0xFF_FFFF) as u32;
            if c_first == first_cluster as u64 && c_idx <= target_idx && c_cur >= 2 {
                cur = c_cur;
                pos_idx = c_idx;
            }
        }

        let mut pos = pos_idx * (cb as u64);
        let mut sec_buf = vec![0u8; self.bytes_per_sector];
        let mut fat_buf = vec![0u8; self.bytes_per_sector];
        let mut cached_fat_sec = u64::MAX;
        let mut written = 0usize;

        while cur >= 2 && cur < self.total_clusters + 2 && written < max_read {
            if pos >= offset && (max_read - written) >= cb {
                let start_cur = cur;
                let max_clusters = ((max_read - written) / cb).min((64 * 1024 / cb).max(1));
                let mut run = 1usize;
                loop {
                    let next = self.read_fat_cached(cur, &mut cached_fat_sec, &mut fat_buf)?;
                    if run < max_clusters
                        && !self.is_eoc(next)
                        && next == cur + 1
                        && next < self.total_clusters + 2
                    {
                        cur = next;
                        run += 1;
                    } else {
                        let bytes = run * cb;
                        self.dev.read_block(
                            self.cluster_lba(start_cur),
                            &mut out[written..written + bytes],
                        )?;
                        written += bytes;
                        pos += bytes as u64;
                        pos_idx += run as u64;
                        if self.is_eoc(next) {
                            cur = u32::MAX;
                        } else {
                            cur = next;
                        }
                        break;
                    }
                }
                if cur == u32::MAX {
                    break;
                }
                continue;
            }
            let c_end = pos + cb as u64;
            if c_end > offset {
                let base = self.cluster_lba(cur);
                for s in 0..self.sectors_per_cluster as u64 {
                    let s_start = pos + s * self.bytes_per_sector as u64;
                    let s_end = s_start + self.bytes_per_sector as u64;
                    if s_end <= offset {
                        continue;
                    }
                    if written >= max_read {
                        break;
                    }
                    self.dev.read_block(base + s, &mut sec_buf)?;
                    let in_sec = offset.saturating_sub(s_start) as usize;
                    let avail = (self.bytes_per_sector - in_sec).min(max_read - written);
                    out[written..written + avail].copy_from_slice(&sec_buf[in_sec..in_sec + avail]);
                    written += avail;
                }
            }
            pos = c_end;
            pos_idx += 1;
            let next = self.read_fat_cached(cur, &mut cached_fat_sec, &mut fat_buf)?;
            if self.is_eoc(next) {
                break;
            }
            cur = next;
        }
        if (first_cluster as u64) < (1 << 20)
            && pos_idx < (1 << 20)
            && (cur as u64) < (1 << 24)
            && cur >= 2
        {
            let val = ((first_cluster as u64) << 44) | (pos_idx << 24) | (cur as u64);
            self.seek_cache.store(val, Ordering::Relaxed);
        }
        Ok(written)
    }

    pub fn write_file(
        &mut self,
        entry: &mut DirEntry,
        offset: u64,
        data: &[u8],
    ) -> Result<usize, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if entry.is_dir {
            return Err(Error::IsDir);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let end = offset + data.len() as u64;
        let cb = self.cluster_bytes() as u64;
        let need_clusters = ((end + cb - 1) / cb) as usize;

        // Ensure cluster chain is long enough
        let mut chain = Vec::new();
        if entry.first_cluster >= 2 {
            let mut cur = entry.first_cluster;
            while cur >= 2 && cur < self.total_clusters + 2 {
                chain.push(cur);
                let next = self.read_fat(cur)?;
                if self.is_eoc(next) {
                    break;
                }
                cur = next;
            }
        }
        while chain.len() < need_clusters {
            let prev = chain.last().copied();
            let c = self.alloc_cluster(prev)?;
            chain.push(c);
        }
        if entry.first_cluster < 2 && !chain.is_empty() {
            entry.first_cluster = chain[0];
        }

        let mut sec_buf = vec![0u8; self.bytes_per_sector];
        let mut done = 0usize;
        for (ci, &c) in chain.iter().enumerate() {
            let c_start = ci as u64 * cb;
            let c_end = c_start + cb;
            if c_end <= offset || c_start >= end {
                continue;
            }
            let base = self.cluster_lba(c);
            for s in 0..self.sectors_per_cluster as u64 {
                let s_start = c_start + s * self.bytes_per_sector as u64;
                let s_end = s_start + self.bytes_per_sector as u64;
                if s_end <= offset || s_start >= end {
                    continue;
                }
                let in_sec = offset.saturating_sub(s_start) as usize;
                let avail = (self.bytes_per_sector - in_sec).min(data.len() - done);
                if in_sec != 0 || avail != self.bytes_per_sector {
                    self.dev.read_block(base + s, &mut sec_buf)?;
                }
                sec_buf[in_sec..in_sec + avail].copy_from_slice(&data[done..done + avail]);
                self.dev.write_block(base + s, &sec_buf)?;
                done += avail;
            }
        }

        if end > entry.size as u64 {
            entry.size = end as u32;
        }
        self.update_entry_meta(entry)?;
        Ok(done)
    }

    pub fn truncate(&mut self, entry: &mut DirEntry, new_size: u64) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if entry.is_dir {
            return Err(Error::IsDir);
        }
        let cb = self.cluster_bytes() as u64;
        let need_clusters = if new_size == 0 {
            0
        } else {
            ((new_size + cb - 1) / cb) as usize
        };
        let mut chain = Vec::new();
        if entry.first_cluster >= 2 {
            let mut cur = entry.first_cluster;
            while cur >= 2 && cur < self.total_clusters + 2 {
                chain.push(cur);
                let next = self.read_fat(cur)?;
                if self.is_eoc(next) {
                    break;
                }
                cur = next;
            }
        }
        if need_clusters < chain.len() {
            if need_clusters == 0 {
                self.free_chain(entry.first_cluster)?;
                entry.first_cluster = 0;
            } else {
                let last = chain[need_clusters - 1];
                let drop_head = chain[need_clusters];
                let eoc = self.eoc_val();
                self.write_fat(last, eoc)?;
                self.free_chain(drop_head)?;
            }
        } else {
            while chain.len() < need_clusters {
                let prev = chain.last().copied();
                let c = self.alloc_cluster(prev)?;
                chain.push(c);
            }
            if entry.first_cluster < 2 && !chain.is_empty() {
                entry.first_cluster = chain[0];
            }
        }
        entry.size = new_size as u32;
        self.update_entry_meta(entry)
    }

    fn update_entry_meta(&mut self, entry: &DirEntry) -> Result<(), Error> {
        let mut buf = vec![0u8; self.bytes_per_sector];
        self.dev.read_block(entry.entry_sector, &mut buf)?;
        let o = entry.entry_off;
        let hi = if self.kind == FatKind::Fat32 {
            (entry.first_cluster >> 16) as u16
        } else {
            0
        };
        put_le16(&mut buf, o + 20, hi);
        put_le16(&mut buf, o + 26, (entry.first_cluster & 0xFFFF) as u16);
        put_le32(&mut buf, o + 28, entry.size);
        self.dev.write_block(entry.entry_sector, &buf)
    }

    pub fn create(&mut self, dir_cluster: u32, name: &str, is_dir: bool) -> Result<DirEntry, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(Error::Invalid);
        }
        if self.lookup(dir_cluster, name).is_ok() {
            return Err(Error::AlreadyExists);
        }
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let lfn_needed = (utf16.len() + 12) / 13;
        let total_slots = lfn_needed + 1;

        let short = make_short_name(name);
        let csum = short_checksum(&short);

        let first_cluster = if is_dir {
            self.alloc_cluster(None)?
        } else {
            0
        };

        if is_dir {
            let mut dot = vec![0u8; self.bytes_per_sector];
            dot[0..11].copy_from_slice(b".          ");
            dot[11] = ATTR_DIR;
            put_le16(&mut dot, 20, (first_cluster >> 16) as u16);
            put_le16(&mut dot, 26, (first_cluster & 0xFFFF) as u16);
            dot[32..43].copy_from_slice(b"..         ");
            dot[43] = ATTR_DIR;
            let parent_c = if dir_cluster == self.root_cluster { 0 } else { dir_cluster };
            put_le16(&mut dot, 52, (parent_c >> 16) as u16);
            put_le16(&mut dot, 58, (parent_c & 0xFFFF) as u16);
            self.dev.write_block(self.cluster_lba(first_cluster), &dot)?;
        }

        // Find `total_slots` contiguous free 32-byte slots in `dir_cluster`
        let (slots, _) = self.alloc_dir_slots(dir_cluster, total_slots)?;
        let mut sec_buf = vec![0u8; self.bytes_per_sector];

        // Write LFN entries in reverse order (last chunk first)
        for i in 0..lfn_needed {
            let ord = (lfn_needed - i) as u8 | if i == 0 { 0x40 } else { 0 };
            let chunk_start = (lfn_needed - 1 - i) * 13;
            let mut chars = [0xFFFFu16; 13];
            for k in 0..13 {
                let idx = chunk_start + k;
                if idx < utf16.len() {
                    chars[k] = utf16[idx];
                } else if idx == utf16.len() {
                    chars[k] = 0x0000;
                }
            }
            let (lba, off) = slots[i];
            self.dev.read_block(lba, &mut sec_buf)?;
            let e = &mut sec_buf[off..off + 32];
            e.fill(0);
            e[0] = ord;
            for k in 0..5 {
                put_le16(e, 1 + k * 2, chars[k]);
            }
            e[11] = ATTR_LFN;
            e[13] = csum;
            for k in 0..6 {
                put_le16(e, 14 + k * 2, chars[5 + k]);
            }
            for k in 0..2 {
                put_le16(e, 28 + k * 2, chars[11 + k]);
            }
            self.dev.write_block(lba, &sec_buf)?;
        }

        // Write 8.3 entry
        let (lba, off) = slots[lfn_needed];
        self.dev.read_block(lba, &mut sec_buf)?;
        let e = &mut sec_buf[off..off + 32];
        e.fill(0);
        e[0..11].copy_from_slice(&short);
        e[11] = if is_dir { ATTR_DIR } else { ATTR_ARCHIVE };
        let hi = if self.kind == FatKind::Fat32 {
            (first_cluster >> 16) as u16
        } else {
            0
        };
        put_le16(e, 20, hi);
        put_le16(e, 26, (first_cluster & 0xFFFF) as u16);
        put_le32(e, 28, 0);
        self.dev.write_block(lba, &sec_buf)?;

        Ok(DirEntry {
            name: String::from(name),
            is_dir,
            first_cluster,
            size: 0,
            mtime: 0,
            entry_sector: lba,
            entry_off: off,
            lfn_count: lfn_needed,
        })
    }

    fn alloc_dir_slots(&mut self, dir_cluster: u32, count: usize) -> Result<(Vec<(u64, usize)>, u32), Error> {
        let mut sec_buf = vec![0u8; self.bytes_per_sector];
        let mut run: Vec<(u64, usize)> = Vec::new();
        let sectors = self.dir_sectors(dir_cluster)?;
        for lba in sectors {
            self.dev.read_block(lba, &mut sec_buf)?;
            for off in (0..self.bytes_per_sector).step_by(32) {
                let b0 = sec_buf[off];
                if b0 == 0x00 || b0 == 0xE5 {
                    run.push((lba, off));
                    if run.len() == count {
                        return Ok((run, dir_cluster));
                    }
                } else {
                    run.clear();
                }
            }
        }
        if dir_cluster == 0 {
            return Err(Error::NoSpace);
        }
        let mut last = dir_cluster;
        loop {
            let next = self.read_fat(last)?;
            if self.is_eoc(next) || next < 2 {
                break;
            }
            last = next;
        }
        // Extend directory by one cluster
        let new_c = self.alloc_cluster(Some(last))?;
        let base = self.cluster_lba(new_c);
        for s in 0..self.sectors_per_cluster as u64 {
            let lba = base + s;
            for off in (0..self.bytes_per_sector).step_by(32) {
                run.push((lba, off));
                if run.len() == count {
                    return Ok((run, new_c));
                }
            }
        }
        Err(Error::NoSpace)
    }

    pub fn remove(&mut self, dir_cluster: u32, name: &str, expect_dir: bool) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let target = self.lookup(dir_cluster, name)?;
        if expect_dir != target.is_dir {
            return Err(if expect_dir { Error::NotDir } else { Error::IsDir });
        }
        if expect_dir && !self.read_dir(target.first_cluster)?.is_empty() {
            return Err(Error::NotEmpty);
        }
        // Mark 8.3 entry and preceding LFN entries as deleted (0xE5)
        let mut sec_buf = vec![0u8; self.bytes_per_sector];
        let mut to_mark = Vec::new();
        let mut recent: Vec<(u64, usize)> = Vec::new();
        let sectors = self.dir_sectors(dir_cluster)?;
        'outer: for lba in sectors {
            self.dev.read_block(lba, &mut sec_buf)?;
            for off in (0..self.bytes_per_sector).step_by(32) {
                if lba == target.entry_sector && off == target.entry_off {
                    let start = recent.len().saturating_sub(target.lfn_count);
                    to_mark.extend_from_slice(&recent[start..]);
                    to_mark.push((lba, off));
                    break 'outer;
                }
                recent.push((lba, off));
            }
        }
        for (lba, off) in to_mark {
            self.dev.read_block(lba, &mut sec_buf)?;
            sec_buf[off] = 0xE5;
            self.dev.write_block(lba, &sec_buf)?;
        }
        if target.first_cluster >= 2 {
            self.free_chain(target.first_cluster)?;
        }
        Ok(())
    }

    pub fn sync(&self) -> Result<(), Error> {
        self.dev.flush()
    }
}

fn short_name(e: &[u8]) -> String {
    let base = core::str::from_utf8(&e[0..8]).unwrap_or("").trim_end();
    let ext = core::str::from_utf8(&e[8..11]).unwrap_or("").trim_end();
    if ext.is_empty() {
        String::from(base)
    } else {
        alloc::format!("{}.{}", base, ext)
    }
}

fn make_short_name(name: &str) -> [u8; 11] {
    let mut out = [b' '; 11];
    let (base, ext) = match name.rsplit_once('.') {
        Some((b, e)) if !b.is_empty() => (b, e),
        _ => (name, ""),
    };
    let mut i = 0;
    for c in base.bytes() {
        if i >= 8 {
            break;
        }
        let u = c.to_ascii_uppercase();
        if u.is_ascii_alphanumeric() || u == b'_' || u == b'-' {
            out[i] = u;
            i += 1;
        }
    }
    if i == 0 {
        out[0] = b'F';
    }
    let mut j = 0;
    for c in ext.bytes() {
        if j >= 3 {
            break;
        }
        let u = c.to_ascii_uppercase();
        if u.is_ascii_alphanumeric() {
            out[8 + j] = u;
            j += 1;
        }
    }
    out
}

fn short_checksum(short: &[u8; 11]) -> u8 {
    let mut sum = 0u8;
    for &b in short {
        sum = sum.rotate_right(1).wrapping_add(b);
    }
    sum
}

fn format_vol_label11(label: &str) -> [u8; 11] {
    let mut out = *b"NO NAME    ";
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return out;
    }
    out = [b' '; 11];
    let mut i = 0;
    for ch in trimmed.chars() {
        if i >= 11 {
            break;
        }
        let b = if ch.is_ascii() { ch.to_ascii_uppercase() as u8 } else { b'_' };
        out[i] = b;
        i += 1;
    }
    out
}

/// Formats `dev` as FAT32 with an optional volume `label`.
/// Requires `block_size() == 512` and at least ~33 MiB (`66_000` sectors) for FAT32.
pub fn format_fat32<D: BlockDevice>(dev: &D, label: &str) -> Result<(), Error> {
    if dev.block_size() != 512 {
        return Err(Error::Invalid);
    }
    let total_sectors = dev.num_blocks();
    if total_sectors < 66_000 || total_sectors > u32::MAX as u64 {
        return Err(Error::Invalid);
    }
    let spc: u64 = if total_sectors < 524_288 {
        1
    } else if total_sectors < 16_777_216 {
        8
    } else if total_sectors < 33_554_432 {
        16
    } else if total_sectors < 67_108_864 {
        32
    } else {
        64
    };
    let reserved = 32u64;
    let num_fats = 2u64;
    let mut fat_size = 1u64;
    for _ in 0..4 {
        let data_secs = total_sectors.saturating_sub(reserved + num_fats * fat_size);
        let clusters = data_secs / spc;
        fat_size = ((clusters + 2) * 4).div_ceil(512);
    }
    let data_secs = total_sectors.saturating_sub(reserved + num_fats * fat_size);
    let total_clusters = data_secs / spc;
    if total_clusters < 65_525 {
        return Err(Error::Invalid);
    }

    let lab11 = format_vol_label11(label);
    let mut boot = [0u8; 512];
    boot[0..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    boot[3..11].copy_from_slice(b"MAXOS   ");
    put_le16(&mut boot, 11, 512);
    boot[13] = spc as u8;
    put_le16(&mut boot, 14, reserved as u16);
    boot[16] = num_fats as u8;
    put_le16(&mut boot, 17, 0);
    put_le16(&mut boot, 19, 0);
    boot[21] = 0xF8;
    put_le16(&mut boot, 22, 0);
    put_le16(&mut boot, 24, 63);
    put_le16(&mut boot, 26, 255);
    put_le32(&mut boot, 28, 0);
    put_le32(&mut boot, 32, total_sectors as u32);
    put_le32(&mut boot, 36, fat_size as u32);
    put_le16(&mut boot, 40, 0);
    put_le16(&mut boot, 42, 0);
    put_le32(&mut boot, 44, 2); // root cluster = 2
    put_le16(&mut boot, 48, 1); // FSInfo = 1
    put_le16(&mut boot, 50, 6); // backup boot = 6
    boot[64] = 0x80;
    boot[66] = 0x29;
    put_le32(&mut boot, 67, 0x4D41_5833);
    boot[71..82].copy_from_slice(&lab11);
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510] = 0x55;
    boot[511] = 0xAA;

    let mut fsi = [0u8; 512];
    put_le32(&mut fsi, 0, 0x4161_5252);
    put_le32(&mut fsi, 484, 0x6141_7272);
    put_le32(&mut fsi, 488, (total_clusters - 1) as u32);
    put_le32(&mut fsi, 492, 3);
    put_le32(&mut fsi, 508, 0xAA55_0000);

    let zero = [0u8; 512];
    for s in 0..reserved {
        dev.write_block(s, &zero)?;
    }
    dev.write_block(0, &boot)?;
    dev.write_block(1, &fsi)?;
    dev.write_block(6, &boot)?;
    dev.write_block(7, &fsi)?;

    let mut fat0 = [0u8; 512];
    put_le32(&mut fat0, 0, 0x0FFF_FFF8);
    put_le32(&mut fat0, 4, 0x0FFF_FFFF);
    put_le32(&mut fat0, 8, EOC32);
    for f in 0..num_fats {
        let base = reserved + f * fat_size;
        dev.write_block(base, &fat0)?;
        for s in 1..fat_size {
            dev.write_block(base + s, &zero)?;
        }
    }

    let data_start = reserved + num_fats * fat_size;
    let mut root0 = [0u8; 512];
    if !label.trim().is_empty() {
        root0[0..11].copy_from_slice(&lab11);
        root0[11] = ATTR_VOL_ID;
    }
    dev.write_block(data_start, &root0)?;
    for s in 1..spc {
        dev.write_block(data_start + s, &zero)?;
    }
    dev.flush()
}

impl<D: BlockDevice> Fat32<D> {
    /// Updates the volume label in the BPB and root directory.
    pub fn set_label(&self, label: &str) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let lab11 = format_vol_label11(label);
        let mut boot = vec![0u8; self.bytes_per_sector];
        self.dev.read_block(0, &mut boot)?;
        let off = if self.kind == FatKind::Fat32 { 71 } else { 43 };
        boot[off..off + 11].copy_from_slice(&lab11);
        self.dev.write_block(0, &boot)?;
        if self.kind == FatKind::Fat32 {
            let mut root = vec![0u8; self.bytes_per_sector];
            let lba = self.cluster_lba(self.root_cluster);
            self.dev.read_block(lba, &mut root)?;
            let mut found = false;
            let mut free_off = None;
            for eo in (0..self.bytes_per_sector).step_by(32) {
                let b0 = root[eo];
                let attr = root[eo + 11];
                if b0 == 0x00 || b0 == 0xE5 {
                    if free_off.is_none() {
                        free_off = Some(eo);
                    }
                    if b0 == 0x00 {
                        break;
                    }
                    continue;
                }
                if attr != ATTR_LFN && (attr & ATTR_VOL_ID) != 0 {
                    root[eo..eo + 11].copy_from_slice(&lab11);
                    found = true;
                    break;
                }
            }
            if !found && let Some(eo) = free_off {
                root[eo..eo + 32].fill(0);
                root[eo..eo + 11].copy_from_slice(&lab11);
                root[eo + 11] = ATTR_VOL_ID;
            }
            self.dev.write_block(lba, &root)?;
        }
        self.dev.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::RefCell;

    struct MemDisk {
        data: RefCell<Vec<u8>>,
    }

    impl MemDisk {
        fn new_fat32(sectors: usize) -> Self {
            let mut data = vec![0u8; sectors * 512];
            // Minimal valid FAT32 BPB
            put_le16(&mut data, 11, 512); // bytes per sector
            data[13] = 1; // sectors per cluster
            put_le16(&mut data, 14, 32); // reserved sectors
            data[16] = 2; // num FATs
            put_le32(&mut data, 32, sectors as u32);
            put_le32(&mut data, 36, 16); // fat size in sectors
            put_le32(&mut data, 44, 2); // root cluster
            data[510] = 0x55;
            data[511] = 0xAA;
            // FAT[0], FAT[1], FAT[2] (root dir EOC)
            for f in 0..2 {
                let base = (32 + f * 16) * 512;
                put_le32(&mut data, base, 0x0FFF_FFF8);
                put_le32(&mut data, base + 4, EOC32);
                put_le32(&mut data, base + 8, EOC32);
            }
            Self {
                data: RefCell::new(data),
            }
        }

        fn new_fat16(clusters: usize) -> Self {
            // clusters must be >= 4085 and < 65525
            let fat_sectors = (clusters * 2 + 511) / 512;
            let root_sectors = 32; // 512 root entries
            let sectors = 1 + 2 * fat_sectors + root_sectors + clusters;
            let mut data = vec![0u8; sectors * 512];
            put_le16(&mut data, 11, 512);
            data[13] = 1;
            put_le16(&mut data, 14, 1); // reserved
            data[16] = 2; // num FATs
            put_le16(&mut data, 17, 512); // root entry count
            put_le32(&mut data, 32, sectors as u32);
            put_le16(&mut data, 22, fat_sectors as u16);
            data[510] = 0x55;
            data[511] = 0xAA;
            for f in 0..2 {
                let base = (1 + f * fat_sectors) * 512;
                put_le16(&mut data, base, 0xFFF8);
                put_le16(&mut data, base + 2, 0xFFFF);
            }
            Self {
                data: RefCell::new(data),
            }
        }

        fn new_fat12(clusters: usize) -> Self {
            // clusters < 4085
            let fat_sectors = ((clusters * 3 + 1) / 2 + 511) / 512;
            let root_sectors = 14; // 224 root entries
            let sectors = 1 + 2 * fat_sectors + root_sectors + clusters;
            let mut data = vec![0u8; sectors * 512];
            put_le16(&mut data, 11, 512);
            data[13] = 1;
            put_le16(&mut data, 14, 1);
            data[16] = 2;
            put_le16(&mut data, 17, 224);
            put_le16(&mut data, 19, sectors as u16);
            put_le16(&mut data, 22, fat_sectors as u16);
            data[510] = 0x55;
            data[511] = 0xAA;
            for f in 0..2 {
                let base = (1 + f * fat_sectors) * 512;
                data[base] = 0xF8;
                data[base + 1] = 0xFF;
                data[base + 2] = 0xFF;
            }
            Self {
                data: RefCell::new(data),
            }
        }
    }

    impl BlockDevice for MemDisk {
        fn block_size(&self) -> usize {
            512
        }
        fn num_blocks(&self) -> u64 {
            (self.data.borrow().len() / 512) as u64
        }
        fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error> {
            let d = self.data.borrow();
            let off = lba as usize * 512;
            buf.copy_from_slice(&d[off..off + 512]);
            Ok(())
        }
        fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), Error> {
            let mut d = self.data.borrow_mut();
            let off = lba as usize * 512;
            d[off..off + 512].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&self) -> Result<(), Error> {
            Ok(())
        }
    }

    #[test]
    fn fat32_create_write_read_remove() {
        let dev = MemDisk::new_fat32(512);
        let mut fs = Fat32::mount(dev, false).unwrap();
        let root = fs.root_cluster;

        let dir = fs.create(root, "Documentos", true).unwrap();
        let mut f = fs.create(dir.first_cluster, "Hola Mundo.txt", false).unwrap();
        let payload = b"MaxOS FAT32 funcionando con nombres largos!";
        assert_eq!(fs.write_file(&mut f, 0, payload).unwrap(), payload.len());

        let got = fs.lookup(dir.first_cluster, "hola mundo.txt").unwrap();
        assert_eq!(got.size as usize, payload.len());
        let mut buf = vec![0u8; payload.len()];
        assert_eq!(fs.read_file(got.first_cluster, got.size, 0, &mut buf).unwrap(), payload.len());
        assert_eq!(&buf, payload);

        fs.remove(dir.first_cluster, "Hola Mundo.txt", false).unwrap();
        assert!(fs.read_dir(dir.first_cluster).unwrap().is_empty());
        fs.remove(root, "Documentos", true).unwrap();
        assert!(fs.read_dir(root).unwrap().is_empty());
    }

    #[test]
    fn fat16_and_fat12_crud_and_lfn() {
        for (kind, dev) in [
            (FatKind::Fat16, MemDisk::new_fat16(4200)),
            (FatKind::Fat12, MemDisk::new_fat12(500)),
        ] {
            let mut fs = Fat32::mount(dev, false).unwrap();
            assert_eq!(fs.kind, kind);
            let root = fs.root_cluster;
            assert_eq!(root, 0);

            let dir = fs.create(root, "Mis Archivos", true).unwrap();
            let mut f = fs.create(dir.first_cluster, "Prueba Larga.txt", false).unwrap();
            let payload = b"FAT16 y FAT12 en MaxOS funcionan perfecto!";
            assert_eq!(fs.write_file(&mut f, 0, payload).unwrap(), payload.len());

            let got = fs.lookup(dir.first_cluster, "prueba larga.txt").unwrap();
            let mut buf = vec![0u8; payload.len()];
            assert_eq!(fs.read_file(got.first_cluster, got.size, 0, &mut buf).unwrap(), payload.len());
            assert_eq!(&buf, payload);

            fs.remove(dir.first_cluster, "Prueba Larga.txt", false).unwrap();
            fs.remove(root, "Mis Archivos", true).unwrap();
            assert!(fs.read_dir(root).unwrap().is_empty());
        }
    }

    #[test]
    fn fat32_format_mount_and_set_label() {
        let disk = MemDisk {
            data: RefCell::new(vec![0u8; 70_000 * 512]),
        };
        format_fat32(&disk, "MiUSB").unwrap();
        let mut fs = Fat32::mount(MemDisk { data: RefCell::new(disk.data.borrow().clone()) }, false).unwrap();
        assert_eq!(fs.kind, FatKind::Fat32);
        let root = fs.root_cluster;
        let mut c = fs.create(root, "hello.txt", false).unwrap();
        fs.write_file(&mut c, 0, b"hi fat32").unwrap();
        let got = fs.lookup(root, "hello.txt").unwrap();
        let mut out = [0u8; 8];
        let n = fs.read_file(got.first_cluster, got.size, 0, &mut out).unwrap();
        assert_eq!(&out[..n], b"hi fat32");
        fs.set_label("MaxUSB").unwrap();
        let mut boot = [0u8; 512];
        fs.dev.read_block(0, &mut boot).unwrap();
        assert_eq!(&boot[71..82], b"MAXUSB     ");
    }
}
