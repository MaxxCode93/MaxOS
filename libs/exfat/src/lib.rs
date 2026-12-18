//! Pure `no_std` exFAT filesystem (read/write, UTF-16LE names, Allocation Bitmap + FAT).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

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

const ATTR_DIR: u16 = 0x0010;
const ATTR_ARCHIVE: u16 = 0x0020;

const FLAG_ALLOC_POSSIBLE: u8 = 0x01;
const FLAG_NO_FAT_CHAIN: u8 = 0x02;

const EOC: u32 = 0xFFFF_FFFF;

#[derive(Clone, Debug)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub first_cluster: u32,
    pub size: u64,
    pub mtime: u64,
    pub no_fat_chain: bool,
    pub entry_sector: u64,
    pub entry_off: usize,
    pub secondary_count: u8,
}

pub struct ExFat<D: BlockDevice> {
    dev: D,
    pub bytes_per_sector: usize,
    pub sectors_per_cluster: usize,
    pub fat_offset: u64,
    pub fat_length: u64,
    pub cluster_heap_offset: u64,
    pub cluster_count: u32,
    pub root_cluster: u32,
    pub bitmap_cluster: u32,
    pub bitmap_size: u64,
    pub volume_label: String,
    pub dirty: bool,
    pub read_only: bool,
}

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn le64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([
        b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7],
    ])
}

fn put_le16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_le32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_le64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

fn eq_ignore_ascii_case_utf8(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn upcase_u16(c: u16) -> u16 {
    if c >= b'a' as u16 && c <= b'z' as u16 {
        c - 32
    } else {
        c
    }
}

fn exfat_name_hash(name_utf16: &[u16]) -> u16 {
    let mut hash: u16 = 0;
    for &ch in name_utf16 {
        let uc = upcase_u16(ch).to_le_bytes();
        for &byte in &uc {
            hash = hash.rotate_right(1).wrapping_add(byte as u16);
        }
    }
    hash
}

fn entry_set_checksum(entries: &[u8]) -> u16 {
    let mut sum: u16 = 0;
    for (i, &b) in entries.iter().enumerate() {
        if i == 2 || i == 3 {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(b as u16);
    }
    sum
}

fn decode_utf16_le(bytes: &[u8], max_chars: usize) -> String {
    let mut units = Vec::with_capacity(max_chars);
    let count = max_chars.min(bytes.len() / 2);
    for i in 0..count {
        let u = le16(bytes, i * 2);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}

fn encode_utf16(name: &str) -> Vec<u16> {
    name.encode_utf16().collect()
}

fn dos_ts_to_unix(ts: u32) -> u64 {
    let sec = ((ts & 0x1f) * 2) as u64;
    let min = ((ts >> 5) & 0x3f) as u64;
    let hour = ((ts >> 11) & 0x1f) as u64;
    let day = ((ts >> 16) & 0x1f).max(1) as u64;
    let mon = ((ts >> 21) & 0x0f).clamp(1, 12) as u64;
    let year = 1980 + ((ts >> 25) & 0x7f) as u64;
    let mut days = (year.saturating_sub(1970)) * 365 + (year.saturating_sub(1969)) / 4;
    const MDAYS: [u64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    days += MDAYS[(mon - 1) as usize];
    if mon > 2 && year % 4 == 0 {
        days += 1;
    }
    days += day - 1;
    (days * 86400 + hour * 3600 + min * 60 + sec) * 1_000_000_000
}

impl<D: BlockDevice> ExFat<D> {
    pub fn mount(dev: D, read_only: bool) -> Result<Self, Error> {
        let bs = dev.block_size();
        if bs < 512 {
            return Err(Error::Invalid);
        }
        let mut sec = vec![0u8; bs];
        dev.read_block(0, &mut sec)?;
        if &sec[3..11] != b"EXFAT   " || sec[510] != 0x55 || sec[511] != 0xAA {
            return Err(Error::Invalid);
        }
        let bps_shift = sec[0x6C];
        let spc_shift = sec[0x6D];
        if bps_shift < 9 || bps_shift > 12 || spc_shift > 25 {
            return Err(Error::Invalid);
        }
        let bytes_per_sector = 1usize << bps_shift;
        if bytes_per_sector != bs {
            return Err(Error::Invalid);
        }
        let sectors_per_cluster = 1usize << spc_shift;
        let fat_offset = le32(&sec, 0x50) as u64;
        let fat_length = le32(&sec, 0x54) as u64;
        let cluster_heap_offset = le32(&sec, 0x58) as u64;
        let cluster_count = le32(&sec, 0x5C);
        let root_cluster = le32(&sec, 0x60);
        let volume_flags = le16(&sec, 0x6A);
        let dirty = (volume_flags & 0x0002) != 0;

        if cluster_count == 0 || root_cluster < 2 || cluster_heap_offset == 0 {
            return Err(Error::Invalid);
        }

        let mut fs = Self {
            dev,
            bytes_per_sector,
            sectors_per_cluster,
            fat_offset,
            fat_length,
            cluster_heap_offset,
            cluster_count,
            root_cluster,
            bitmap_cluster: 0,
            bitmap_size: 0,
            volume_label: String::new(),
            dirty,
            read_only: read_only || dirty,
        };

        fs.scan_root_meta()?;
        if fs.bitmap_cluster < 2 {
            return Err(Error::Invalid);
        }
        Ok(fs)
    }

    pub fn cluster_bytes(&self) -> usize {
        self.bytes_per_sector * self.sectors_per_cluster
    }

    fn cluster_lba(&self, cluster: u32) -> u64 {
        self.cluster_heap_offset + (cluster as u64 - 2) * (self.sectors_per_cluster as u64)
    }

    fn valid_cluster(&self, cluster: u32) -> bool {
        cluster >= 2 && cluster < 2 + self.cluster_count
    }

    fn read_sector(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error> {
        self.dev.read_block(lba, buf)
    }

    fn write_sector(&self, lba: u64, buf: &[u8]) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        self.dev.write_block(lba, buf)
    }

    fn fat_get(&self, cluster: u32) -> Result<u32, Error> {
        if !self.valid_cluster(cluster) {
            return Err(Error::Invalid);
        }
        let byte_off = (cluster as u64) * 4;
        let sec_lba = self.fat_offset + byte_off / (self.bytes_per_sector as u64);
        let off = (byte_off % (self.bytes_per_sector as u64)) as usize;
        let mut buf = vec![0u8; self.bytes_per_sector];
        self.read_sector(sec_lba, &mut buf)?;
        Ok(le32(&buf, off))
    }

    fn fat_set(&self, cluster: u32, val: u32) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if !self.valid_cluster(cluster) {
            return Err(Error::Invalid);
        }
        let byte_off = (cluster as u64) * 4;
        let sec_lba = self.fat_offset + byte_off / (self.bytes_per_sector as u64);
        let off = (byte_off % (self.bytes_per_sector as u64)) as usize;
        let mut buf = vec![0u8; self.bytes_per_sector];
        self.read_sector(sec_lba, &mut buf)?;
        put_le32(&mut buf, off, val);
        self.write_sector(sec_lba, &buf)
    }

    fn cluster_chain(&self, start: u32, no_fat_chain: bool, size: u64) -> Result<Vec<u32>, Error> {
        let mut chain = Vec::new();
        if start < 2 {
            return Ok(chain);
        }
        if no_fat_chain {
            let cb = self.cluster_bytes() as u64;
            let count = if size == 0 {
                1
            } else {
                ((size + cb - 1) / cb) as u32
            };
            for i in 0..count {
                let c = start + i;
                if !self.valid_cluster(c) {
                    break;
                }
                chain.push(c);
            }
            return Ok(chain);
        }
        let mut cur = start;
        let limit = self.cluster_count.min(1_048_576) as usize;
        while self.valid_cluster(cur) && chain.len() < limit {
            chain.push(cur);
            let next = self.fat_get(cur)?;
            if next == EOC || next == 0 || next >= 0xFFFF_FFF8 {
                break;
            }
            cur = next;
        }
        Ok(chain)
    }

    fn read_cluster(&self, cluster: u32, out: &mut [u8]) -> Result<(), Error> {
        let lba = self.cluster_lba(cluster);
        for s in 0..self.sectors_per_cluster {
            let off = s * self.bytes_per_sector;
            self.read_sector(lba + s as u64, &mut out[off..off + self.bytes_per_sector])?;
        }
        Ok(())
    }

    fn write_cluster(&self, cluster: u32, data: &[u8]) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let lba = self.cluster_lba(cluster);
        for s in 0..self.sectors_per_cluster {
            let off = s * self.bytes_per_sector;
            self.write_sector(lba + s as u64, &data[off..off + self.bytes_per_sector])?;
        }
        Ok(())
    }

    fn zero_cluster(&self, cluster: u32) -> Result<(), Error> {
        let zeros = vec![0u8; self.cluster_bytes()];
        self.write_cluster(cluster, &zeros)
    }

    fn scan_root_meta(&mut self) -> Result<(), Error> {
        let chain = self.cluster_chain(self.root_cluster, false, 0)?;
        let cb = self.cluster_bytes();
        let mut buf = vec![0u8; cb];
        for c in chain {
            self.read_cluster(c, &mut buf)?;
            for off in (0..cb).step_by(32) {
                let t = buf[off];
                if t == 0x00 {
                    return Ok(());
                }
                match t {
                    0x81 => {
                        self.bitmap_cluster = le32(&buf, off + 20);
                        self.bitmap_size = le64(&buf, off + 24);
                    }
                    0x83 => {
                        let chars = buf[off + 1] as usize;
                        if chars > 0 && chars <= 11 {
                            self.volume_label = decode_utf16_le(&buf[off + 2..off + 24], chars);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn bitmap_loc(&self, cluster: u32) -> Option<(u64, usize, u8)> {
        if !self.valid_cluster(cluster) {
            return None;
        }
        let bit_idx = (cluster - 2) as u64;
        let byte_idx = bit_idx / 8;
        if byte_idx >= self.bitmap_size {
            return None;
        }
        let cb = self.cluster_bytes() as u64;
        let cl_idx = (byte_idx / cb) as u32;
        let in_cl = (byte_idx % cb) as usize;
        let sec_idx = (in_cl / self.bytes_per_sector) as u64;
        let in_sec = in_cl % self.bytes_per_sector;
        let lba = self.cluster_lba(self.bitmap_cluster + cl_idx) + sec_idx;
        Some((lba, in_sec, 1u8 << (bit_idx % 8)))
    }

    fn bitmap_set(&self, cluster: u32, used: bool) -> Result<(), Error> {
        let (lba, off, mask) = self.bitmap_loc(cluster).ok_or(Error::Invalid)?;
        let mut sec = vec![0u8; self.bytes_per_sector];
        self.read_sector(lba, &mut sec)?;
        if used {
            sec[off] |= mask;
        } else {
            sec[off] &= !mask;
        }
        self.write_sector(lba, &sec)
    }

    fn alloc_cluster(&self) -> Result<u32, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let cb = self.cluster_bytes();
        let total_bytes = ((self.cluster_count as usize) + 7) / 8;
        let mut sec = vec![0u8; self.bytes_per_sector];
        let mut checked_bytes = 0usize;
        let mut cl_off = 0u32;
        while checked_bytes < total_bytes {
            let lba_base = self.cluster_lba(self.bitmap_cluster + cl_off);
            for s in 0..self.sectors_per_cluster {
                if checked_bytes >= total_bytes {
                    break;
                }
                self.read_sector(lba_base + s as u64, &mut sec)?;
                let lim = (total_bytes - checked_bytes).min(self.bytes_per_sector);
                for (i, &byte) in sec[..lim].iter().enumerate() {
                    if byte != 0xFF {
                        for b in 0..8u32 {
                            if (byte & (1 << b)) == 0 {
                                let cluster = 2 + ((checked_bytes + i) as u32) * 8 + b;
                                if self.valid_cluster(cluster) {
                                    sec[i] |= 1 << b;
                                    self.write_sector(lba_base + s as u64, &sec)?;
                                    self.fat_set(cluster, EOC)?;
                                    return Ok(cluster);
                                }
                            }
                        }
                    }
                }
                checked_bytes += lim;
            }
            cl_off += 1;
            let _ = cb;
        }
        Err(Error::NoSpace)
    }

    fn free_chain(&self, start: u32, no_fat_chain: bool, size: u64) -> Result<(), Error> {
        let chain = self.cluster_chain(start, no_fat_chain, size)?;
        for c in chain {
            let _ = self.bitmap_set(c, false);
            if !no_fat_chain {
                let _ = self.fat_set(c, 0);
            }
        }
        Ok(())
    }

    pub fn free_clusters(&self) -> Result<u32, Error> {
        let total_bytes = ((self.cluster_count as usize) + 7) / 8;
        let mut sec = vec![0u8; self.bytes_per_sector];
        let mut free = 0u32;
        let mut checked_clusters = 0u32;
        let mut checked_bytes = 0usize;
        let mut cl_off = 0u32;
        while checked_bytes < total_bytes && checked_clusters < self.cluster_count {
            let lba_base = self.cluster_lba(self.bitmap_cluster + cl_off);
            for s in 0..self.sectors_per_cluster {
                if checked_bytes >= total_bytes || checked_clusters >= self.cluster_count {
                    break;
                }
                self.read_sector(lba_base + s as u64, &mut sec)?;
                let lim = (total_bytes - checked_bytes).min(self.bytes_per_sector);
                for &byte in &sec[..lim] {
                    let rem = self.cluster_count - checked_clusters;
                    if rem >= 8 {
                        free += byte.count_zeros();
                        checked_clusters += 8;
                    } else {
                        for b in 0..rem {
                            if (byte & (1 << b)) == 0 {
                                free += 1;
                            }
                        }
                        checked_clusters += rem;
                        break;
                    }
                }
                checked_bytes += lim;
            }
            cl_off += 1;
        }
        Ok(free)
    }

    pub fn read_dir(&self, dir_cluster: u32) -> Result<Vec<DirEntry>, Error> {
        self.read_dir_ext(dir_cluster, false)
    }

    pub fn read_dir_ext(&self, dir_cluster: u32, no_fat_chain: bool) -> Result<Vec<DirEntry>, Error> {
        let chain = self.cluster_chain(dir_cluster, no_fat_chain, 0)?;
        let cb = self.cluster_bytes();
        let mut buf = vec![0u8; cb];
        let mut out = Vec::new();

        #[derive(Default)]
        struct Pending {
            active: bool,
            sec_count: u8,
            seen: u8,
            is_dir: bool,
            mtime: u64,
            entry_sector: u64,
            entry_off: usize,
            first_cluster: u32,
            size: u64,
            no_fat_chain: bool,
            name_len: usize,
            name_units: Vec<u16>,
        }

        let mut cur = Pending::default();
        'outer: for &c in &chain {
            self.read_cluster(c, &mut buf)?;
            let lba_base = self.cluster_lba(c);
            for off in (0..cb).step_by(32) {
                let slot = &buf[off..off + 32];
                let t = slot[0];
                if t == 0x00 {
                    break 'outer;
                }
                if t == 0x85 {
                    cur = Pending {
                        active: true,
                        sec_count: slot[1],
                        seen: 0,
                        is_dir: (le16(slot, 4) & ATTR_DIR) != 0,
                        mtime: dos_ts_to_unix(le32(slot, 12)),
                        entry_sector: lba_base + (off / self.bytes_per_sector) as u64,
                        entry_off: off % self.bytes_per_sector,
                        ..Pending::default()
                    };
                    continue;
                }
                if !cur.active {
                    continue;
                }
                if t == 0xC0 {
                    let flags = slot[1];
                    cur.no_fat_chain = (flags & FLAG_NO_FAT_CHAIN) != 0;
                    cur.name_len = slot[3] as usize;
                    cur.first_cluster = le32(slot, 20);
                    cur.size = le64(slot, 24);
                    cur.seen += 1;
                } else if t == 0xC1 {
                    for i in 0..15 {
                        if cur.name_units.len() < cur.name_len {
                            cur.name_units.push(le16(slot, 2 + i * 2));
                        }
                    }
                    cur.seen += 1;
                    if cur.seen >= cur.sec_count {
                        let name = String::from_utf16_lossy(&cur.name_units);
                        if !name.is_empty() {
                            out.push(DirEntry {
                                name,
                                is_dir: cur.is_dir,
                                first_cluster: cur.first_cluster,
                                size: cur.size,
                                mtime: cur.mtime,
                                no_fat_chain: cur.no_fat_chain,
                                entry_sector: cur.entry_sector,
                                entry_off: cur.entry_off,
                                secondary_count: cur.sec_count,
                            });
                        }
                        cur.active = false;
                    }
                } else {
                    cur.active = false;
                }
            }
        }
        Ok(out)
    }

    pub fn lookup(&self, dir_cluster: u32, dir_no_fat: bool, name: &str) -> Result<DirEntry, Error> {
        let entries = self.read_dir_ext(dir_cluster, dir_no_fat)?;
        entries
            .into_iter()
            .find(|e| eq_ignore_ascii_case_utf8(&e.name, name))
            .ok_or(Error::NotFound)
    }

    pub fn read_file(&self, entry: &DirEntry, offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        if entry.is_dir {
            return Err(Error::IsDir);
        }
        if offset >= entry.size || out.is_empty() {
            return Ok(0);
        }
        let avail = (entry.size - offset).min(out.len() as u64) as usize;
        let chain = self.cluster_chain(entry.first_cluster, entry.no_fat_chain, entry.size)?;
        let cb = self.cluster_bytes();
        let mut cbuf = vec![0u8; cb];
        let mut done = 0usize;
        while done < avail {
            let pos = offset as usize + done;
            let ci = pos / cb;
            let in_c = pos % cb;
            let Some(&cluster) = chain.get(ci) else {
                break;
            };
            self.read_cluster(cluster, &mut cbuf)?;
            let take = (cb - in_c).min(avail - done);
            out[done..done + take].copy_from_slice(&cbuf[in_c..in_c + take]);
            done += take;
        }
        Ok(done)
    }

    fn materialise_fat_chain(&self, entry: &mut DirEntry) -> Result<(), Error> {
        if !entry.no_fat_chain || entry.first_cluster < 2 {
            return Ok(());
        }
        let chain = self.cluster_chain(entry.first_cluster, true, entry.size)?;
        for w in chain.windows(2) {
            self.fat_set(w[0], w[1])?;
        }
        if let Some(&last) = chain.last() {
            self.fat_set(last, EOC)?;
        }
        entry.no_fat_chain = false;
        Ok(())
    }

    fn update_entry_set_meta(&self, dir_cluster: u32, dir_no_fat: bool, entry: &DirEntry) -> Result<(), Error> {
        let chain = self.cluster_chain(dir_cluster, dir_no_fat, 0)?;
        let cb = self.cluster_bytes();
        let mut raw_slots: Vec<(u64, usize, [u8; 32])> = Vec::new();
        let mut buf = vec![0u8; cb];
        let mut found = false;
        let need = 1 + entry.secondary_count as usize;
        'outer: for &c in &chain {
            self.read_cluster(c, &mut buf)?;
            let lba_base = self.cluster_lba(c);
            for off in (0..cb).step_by(32) {
                let sec_lba = lba_base + (off / self.bytes_per_sector) as u64;
                let sec_off = off % self.bytes_per_sector;
                if !found && sec_lba == entry.entry_sector && sec_off == entry.entry_off {
                    found = true;
                }
                if found {
                    let mut arr = [0u8; 32];
                    arr.copy_from_slice(&buf[off..off + 32]);
                    raw_slots.push((sec_lba, sec_off, arr));
                    if raw_slots.len() == need {
                        break 'outer;
                    }
                }
            }
        }
        if raw_slots.len() < 2 {
            return Err(Error::NotFound);
        }
        // Update Stream Extension (slot 1)
        let stream = &mut raw_slots[1].2;
        stream[1] = if entry.no_fat_chain {
            FLAG_ALLOC_POSSIBLE | FLAG_NO_FAT_CHAIN
        } else {
            FLAG_ALLOC_POSSIBLE
        };
        put_le64(stream, 8, entry.size);
        put_le32(stream, 20, entry.first_cluster);
        put_le64(stream, 24, entry.size);

        // Recompute EntrySetChecksum over all slots
        let mut flat = Vec::with_capacity(raw_slots.len() * 32);
        for (_, _, s) in &raw_slots {
            flat.extend_from_slice(s);
        }
        let csum = entry_set_checksum(&flat);
        put_le16(&mut raw_slots[0].2, 2, csum);

        // Write back modified slots (0 and 1)
        for idx in 0..2 {
            let (lba, off, ref arr) = raw_slots[idx];
            let mut sec = vec![0u8; self.bytes_per_sector];
            self.read_sector(lba, &mut sec)?;
            sec[off..off + 32].copy_from_slice(arr);
            self.write_sector(lba, &sec)?;
        }
        Ok(())
    }

    pub fn write_file(
        &self,
        dir_cluster: u32,
        dir_no_fat: bool,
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
        if entry.no_fat_chain {
            self.materialise_fat_chain(entry)?;
        }
        let cb = self.cluster_bytes();
        let end_pos = offset.checked_add(data.len() as u64).ok_or(Error::NoSpace)?;
        let need_clusters = ((end_pos + cb as u64 - 1) / cb as u64) as usize;

        let mut chain = self.cluster_chain(entry.first_cluster, false, entry.size)?;
        while chain.len() < need_clusters {
            let new_c = self.alloc_cluster()?;
            self.zero_cluster(new_c)?;
            if let Some(&prev) = chain.last() {
                self.fat_set(prev, new_c)?;
            } else {
                entry.first_cluster = new_c;
            }
            chain.push(new_c);
        }

        let mut cbuf = vec![0u8; cb];
        let mut done = 0usize;
        while done < data.len() {
            let pos = offset as usize + done;
            let ci = pos / cb;
            let in_c = pos % cb;
            let c = chain[ci];
            let take = (cb - in_c).min(data.len() - done);
            if in_c != 0 || take < cb {
                self.read_cluster(c, &mut cbuf)?;
            }
            cbuf[in_c..in_c + take].copy_from_slice(&data[done..done + take]);
            self.write_cluster(c, &cbuf)?;
            done += take;
        }

        if end_pos > entry.size {
            entry.size = end_pos;
        }
        self.update_entry_set_meta(dir_cluster, dir_no_fat, entry)?;
        Ok(done)
    }

    pub fn truncate(
        &self,
        dir_cluster: u32,
        dir_no_fat: bool,
        entry: &mut DirEntry,
        new_size: u64,
    ) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if entry.is_dir {
            return Err(Error::IsDir);
        }
        if new_size == entry.size {
            return Ok(());
        }
        if new_size < entry.size {
            if entry.no_fat_chain {
                self.materialise_fat_chain(entry)?;
            }
            let cb = self.cluster_bytes() as u64;
            let keep = if new_size == 0 { 0 } else { ((new_size + cb - 1) / cb) as usize };
            let chain = self.cluster_chain(entry.first_cluster, false, entry.size)?;
            if keep == 0 {
                for c in chain {
                    let _ = self.bitmap_set(c, false);
                    let _ = self.fat_set(c, 0);
                }
                entry.first_cluster = 0;
            } else if chain.len() > keep {
                self.fat_set(chain[keep - 1], EOC)?;
                for &c in &chain[keep..] {
                    let _ = self.bitmap_set(c, false);
                    let _ = self.fat_set(c, 0);
                }
            }
            entry.size = new_size;
            self.update_entry_set_meta(dir_cluster, dir_no_fat, entry)?;
        } else {
            let zeros = vec![0u8; (new_size - entry.size).min(4096) as usize];
            let mut off = entry.size;
            while off < new_size {
                let chunk = ((new_size - off) as usize).min(zeros.len());
                self.write_file(dir_cluster, dir_no_fat, entry, off, &zeros[..chunk])?;
                off += chunk as u64;
            }
        }
        Ok(())
    }

    pub fn create(
        &self,
        dir_cluster: u32,
        dir_no_fat: bool,
        name: &str,
        is_dir: bool,
    ) -> Result<DirEntry, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if name.is_empty() || name == "." || name == ".." {
            return Err(Error::Invalid);
        }
        if self.lookup(dir_cluster, dir_no_fat, name).is_ok() {
            return Err(Error::AlreadyExists);
        }
        let units = encode_utf16(name);
        if units.is_empty() || units.len() > 255 {
            return Err(Error::Invalid);
        }
        let n_name_slots = (units.len() + 14) / 15;
        let need_slots = 2 + n_name_slots;

        let new_cluster = if is_dir {
            let c = self.alloc_cluster()?;
            self.zero_cluster(c)?;
            c
        } else {
            0
        };

        let mut raw_slots = vec![0u8; need_slots * 32];
        // 0x85 File Directory Entry
        raw_slots[0] = 0x85;
        raw_slots[1] = (1 + n_name_slots) as u8;
        put_le16(&mut raw_slots, 4, if is_dir { ATTR_DIR } else { ATTR_ARCHIVE });
        // 0xC0 Stream Extension
        let s1 = 32;
        raw_slots[s1] = 0xC0;
        raw_slots[s1 + 1] = FLAG_ALLOC_POSSIBLE;
        raw_slots[s1 + 3] = units.len() as u8;
        put_le16(&mut raw_slots, s1 + 4, exfat_name_hash(&units));
        put_le32(&mut raw_slots, s1 + 20, new_cluster);
        // 0xC1 File Name Entries
        for i in 0..n_name_slots {
            let so = (2 + i) * 32;
            raw_slots[so] = 0xC1;
            for j in 0..15 {
                let idx = i * 15 + j;
                let u = if idx < units.len() { units[idx] } else { 0 };
                put_le16(&mut raw_slots, so + 2 + j * 2, u);
            }
        }
        let csum = entry_set_checksum(&raw_slots);
        put_le16(&mut raw_slots, 2, csum);

        // Find contiguous free slots in dir_cluster
        let mut chain = self.cluster_chain(dir_cluster, dir_no_fat, 0)?;
        let cb = self.cluster_bytes();
        let slots_per_cluster = cb / 32;
        let mut buf = vec![0u8; cb];

        let mut free_run: Vec<(u32, usize)> = Vec::new();
        'search: for &c in &chain {
            self.read_cluster(c, &mut buf)?;
            for si in 0..slots_per_cluster {
                let t = buf[si * 32];
                if t == 0x00 || (t & 0x80) == 0 {
                    free_run.push((c, si * 32));
                    if free_run.len() == need_slots {
                        break 'search;
                    }
                } else {
                    free_run.clear();
                }
            }
        }

        while free_run.len() < need_slots {
            let next_c = self.alloc_cluster()?;
            self.zero_cluster(next_c)?;
            if let Some(&prev) = chain.last() {
                if dir_no_fat {
                    // Cannot extend NoFatChain non-contiguously without FAT; root is normally FAT-chained
                    return Err(Error::NoSpace);
                }
                self.fat_set(prev, next_c)?;
            }
            chain.push(next_c);
            for si in 0..slots_per_cluster {
                free_run.push((next_c, si * 32));
                if free_run.len() == need_slots {
                    break;
                }
            }
        }

        // Write slots
        for (idx, &(c, off)) in free_run.iter().enumerate() {
            let lba = self.cluster_lba(c) + (off / self.bytes_per_sector) as u64;
            let sec_off = off % self.bytes_per_sector;
            let mut sec = vec![0u8; self.bytes_per_sector];
            self.read_sector(lba, &mut sec)?;
            sec[sec_off..sec_off + 32].copy_from_slice(&raw_slots[idx * 32..(idx + 1) * 32]);
            self.write_sector(lba, &sec)?;
        }

        let (first_c, first_off) = free_run[0];
        Ok(DirEntry {
            name: String::from(name),
            is_dir,
            first_cluster: new_cluster,
            size: 0,
            mtime: 0,
            no_fat_chain: false,
            entry_sector: self.cluster_lba(first_c) + (first_off / self.bytes_per_sector) as u64,
            entry_off: first_off % self.bytes_per_sector,
            secondary_count: (1 + n_name_slots) as u8,
        })
    }

    pub fn remove(
        &self,
        dir_cluster: u32,
        dir_no_fat: bool,
        name: &str,
        must_be_dir: bool,
    ) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let e = self.lookup(dir_cluster, dir_no_fat, name)?;
        if must_be_dir && !e.is_dir {
            return Err(Error::NotDir);
        }
        if !must_be_dir && e.is_dir {
            return Err(Error::IsDir);
        }
        if e.is_dir && e.first_cluster >= 2 && !self.read_dir_ext(e.first_cluster, e.no_fat_chain)?.is_empty() {
            return Err(Error::NotEmpty);
        }
        if e.first_cluster >= 2 {
            self.free_chain(e.first_cluster, e.no_fat_chain, e.size)?;
        }
        // Mark entry set as deleted (clear bit 7 of slot type)
        let chain = self.cluster_chain(dir_cluster, dir_no_fat, 0)?;
        let cb = self.cluster_bytes();
        let mut buf = vec![0u8; cb];
        let mut remaining = 1 + e.secondary_count as usize;
        let mut deleting = false;
        'outer: for &c in &chain {
            self.read_cluster(c, &mut buf)?;
            let lba_base = self.cluster_lba(c);
            for off in (0..cb).step_by(32) {
                let sec_lba = lba_base + (off / self.bytes_per_sector) as u64;
                let sec_off = off % self.bytes_per_sector;
                if !deleting && sec_lba == e.entry_sector && sec_off == e.entry_off {
                    deleting = true;
                }
                if deleting {
                    let mut sec = vec![0u8; self.bytes_per_sector];
                    self.read_sector(sec_lba, &mut sec)?;
                    sec[sec_off] &= 0x7F;
                    self.write_sector(sec_lba, &sec)?;
                    remaining -= 1;
                    if remaining == 0 {
                        break 'outer;
                    }
                }
            }
        }
        Ok(())
    }

    pub fn sync(&self) -> Result<(), Error> {
        self.dev.flush()
    }

    /// Updates (or creates) the volume label entry (`0x83`) in the root directory.
    pub fn set_label(&mut self, label: &str) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let units: Vec<u16> = label.trim().encode_utf16().take(11).collect();
        let lba = self.cluster_lba(self.root_cluster);
        let mut buf = vec![0u8; self.bytes_per_sector];
        self.dev.read_block(lba, &mut buf)?;
        let mut found = false;
        let mut free_off = None;
        for eo in (0..self.bytes_per_sector).step_by(32) {
            let ty = buf[eo];
            if ty == 0x00 || (ty & 0x80) == 0 {
                if free_off.is_none() {
                    free_off = Some(eo);
                }
                if ty == 0x00 {
                    break;
                }
                continue;
            }
            if ty == 0x83 {
                buf[eo..eo + 32].fill(0);
                buf[eo] = 0x83;
                buf[eo + 1] = units.len() as u8;
                for (i, &u) in units.iter().enumerate() {
                    put_le16(&mut buf, eo + 2 + i * 2, u);
                }
                found = true;
                break;
            }
        }
        if !found && let Some(eo) = free_off {
            buf[eo..eo + 32].fill(0);
            buf[eo] = 0x83;
            buf[eo + 1] = units.len() as u8;
            for (i, &u) in units.iter().enumerate() {
                put_le16(&mut buf, eo + 2 + i * 2, u);
            }
        }
        self.dev.write_block(lba, &buf)?;
        self.volume_label = String::from_utf16_lossy(&units);
        self.dev.flush()
    }
}

fn exfat_vbr_checksum(sectors: &[[u8; 512]; 11]) -> u32 {
    let mut sum = 0u32;
    for (s_idx, sec) in sectors.iter().enumerate() {
        for (i, &b) in sec.iter().enumerate() {
            if s_idx == 0 && (i == 0x6A || i == 0x6B || i == 0x70) {
                continue;
            }
            sum = sum.rotate_right(1).wrapping_add(b as u32);
        }
    }
    sum
}

/// Formats `dev` as exFAT with an optional volume `label`.
pub fn format_exfat<D: BlockDevice>(dev: &D, label: &str) -> Result<(), Error> {
    if dev.block_size() != 512 {
        return Err(Error::Invalid);
    }
    let total_sectors = dev.num_blocks();
    if total_sectors < 64 {
        return Err(Error::Invalid);
    }
    let spc_shift: u8 = if total_sectors < 524_288 {
        0
    } else if total_sectors < 67_108_864 {
        3
    } else {
        5
    };
    let spc = 1u64 << spc_shift;
    let fat_offset = 24u64;
    let mut fat_len = 1u64;
    for _ in 0..4 {
        let heap = fat_offset + fat_len;
        let clusters = total_sectors.saturating_sub(heap) / spc;
        fat_len = ((clusters + 2) * 4).div_ceil(512).max(1);
    }
    let heap_offset = fat_offset + fat_len;
    if total_sectors <= heap_offset + spc * 4 {
        return Err(Error::Invalid);
    }
    let cluster_count = (total_sectors - heap_offset) / spc;
    let bitmap_bytes = cluster_count.div_ceil(8);
    let cluster_bytes = 512 * spc;
    let bitmap_clusters = bitmap_bytes.div_ceil(cluster_bytes).max(1);
    let upcase_cluster = 2 + bitmap_clusters;
    let root_cluster = upcase_cluster + 1;

    let mut vbr_secs = [[0u8; 512]; 11];
    {
        let vbr = &mut vbr_secs[0];
        vbr[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        vbr[3..11].copy_from_slice(b"EXFAT   ");
        put_le64(vbr, 0x40, 0);
        put_le64(vbr, 0x48, total_sectors);
        put_le32(vbr, 0x50, fat_offset as u32);
        put_le32(vbr, 0x54, fat_len as u32);
        put_le32(vbr, 0x58, heap_offset as u32);
        put_le32(vbr, 0x5C, cluster_count as u32);
        put_le32(vbr, 0x60, root_cluster as u32);
        put_le32(vbr, 0x64, 0x4D41_5845);
        put_le16(vbr, 0x68, 0x0100);
        vbr[0x6C] = 9;
        vbr[0x6D] = spc_shift;
        vbr[0x6E] = 1;
        vbr[0x6F] = 0x80;
        vbr[0x70] = 0xFF;
        vbr[510] = 0x55;
        vbr[511] = 0xAA;
    }
    for s in 1..=8 {
        put_le32(&mut vbr_secs[s], 508, 0xAA55_0000);
    }
    let csum = exfat_vbr_checksum(&vbr_secs);
    let mut csum_sec = [0u8; 512];
    for i in (0..512).step_by(4) {
        put_le32(&mut csum_sec, i, csum);
    }
    for s in 0..11 {
        dev.write_block(s as u64, &vbr_secs[s])?;
        dev.write_block(12 + s as u64, &vbr_secs[s])?;
    }
    dev.write_block(11, &csum_sec)?;
    dev.write_block(23, &csum_sec)?;

    // Zero FAT & write chains for bitmap, upcase, root
    let zero = [0u8; 512];
    for s in 0..fat_len {
        dev.write_block(fat_offset + s, &zero)?;
    }
    let mut fat0 = [0u8; 512];
    put_le32(&mut fat0, 0, 0xFFFF_FFF8);
    put_le32(&mut fat0, 4, 0xFFFF_FFFF);
    for c in 2..upcase_cluster {
        let next = if c + 1 < upcase_cluster { c + 1 } else { EOC as u64 };
        let off = (c as usize) * 4;
        if off + 4 <= 512 {
            put_le32(&mut fat0, off, next as u32);
        }
    }
    let up_off = (upcase_cluster as usize) * 4;
    if up_off + 4 <= 512 {
        put_le32(&mut fat0, up_off, EOC);
    }
    let rt_off = (root_cluster as usize) * 4;
    if rt_off + 4 <= 512 {
        put_le32(&mut fat0, rt_off, EOC);
    }
    dev.write_block(fat_offset, &fat0)?;

    // Allocation Bitmap at cluster 2
    let used_clusters = (bitmap_clusters + 2) as usize;
    let mut bm0 = [0u8; 512];
    for bit in 0..used_clusters {
        bm0[bit / 8] |= 1 << (bit % 8);
    }
    let bm_lba = heap_offset;
    dev.write_block(bm_lba, &bm0)?;
    for s in 1..(bitmap_clusters * spc) {
        dev.write_block(bm_lba + s, &zero)?;
    }

    // Minimal Up-case table (ASCII 128 entries = 256 bytes) at upcase_cluster
    let mut up_sec = [0u8; 512];
    for i in 0u16..128 {
        let u = if (b'a' as u16..=b'z' as u16).contains(&i) {
            i - 32
        } else {
            i
        };
        put_le16(&mut up_sec, (i as usize) * 2, u);
    }
    let mut up_sum = 0u32;
    for &b in &up_sec[..256] {
        up_sum = up_sum.rotate_right(1).wrapping_add(b as u32);
    }
    let up_lba = heap_offset + (upcase_cluster - 2) * spc;
    dev.write_block(up_lba, &up_sec)?;
    for s in 1..spc {
        dev.write_block(up_lba + s, &zero)?;
    }

    // Root Directory at root_cluster: 0x81 Bitmap + 0x82 Upcase + optional 0x83 Label
    let mut root0 = [0u8; 512];
    root0[0] = 0x81;
    put_le32(&mut root0, 20, 2);
    put_le64(&mut root0, 24, bitmap_bytes);

    root0[32] = 0x82;
    put_le32(&mut root0, 32 + 4, up_sum);
    put_le32(&mut root0, 32 + 20, upcase_cluster as u32);
    put_le64(&mut root0, 32 + 24, 256);

    let units: Vec<u16> = label.trim().encode_utf16().take(11).collect();
    if !units.is_empty() {
        root0[64] = 0x83;
        root0[65] = units.len() as u8;
        for (i, &u) in units.iter().enumerate() {
            put_le16(&mut root0, 66 + i * 2, u);
        }
    }
    let root_lba = heap_offset + (root_cluster - 2) * spc;
    dev.write_block(root_lba, &root0)?;
    for s in 1..spc {
        dev.write_block(root_lba + s, &zero)?;
    }
    dev.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::RefCell;

    struct MemDev {
        blocks: RefCell<Vec<[u8; 512]>>,
    }

    impl MemDev {
        fn new_exfat(sectors: usize) -> Self {
            let mut blocks = vec![[0u8; 512]; sectors];
            // VBR at sector 0: 512 bytes/sector, 1 sector/cluster
            let fat_offset = 24u32;
            let fat_len = 8u32;
            let heap_offset = 32u32;
            let cluster_count = (sectors as u32) - heap_offset;
            // Cluster 2 = Allocation Bitmap, Cluster 3 = Root Dir
            let bitmap_cluster = 2u32;
            let root_cluster = 3u32;

            let vbr = &mut blocks[0];
            vbr[3..11].copy_from_slice(b"EXFAT   ");
            put_le64(vbr, 0x48, sectors as u64);
            put_le32(vbr, 0x50, fat_offset);
            put_le32(vbr, 0x54, fat_len);
            put_le32(vbr, 0x58, heap_offset);
            put_le32(vbr, 0x5C, cluster_count);
            put_le32(vbr, 0x60, root_cluster);
            put_le32(vbr, 0x64, 0x1234_5678);
            vbr[0x6C] = 9; // 512 bytes
            vbr[0x6D] = 0; // 1 sector/cluster
            vbr[0x6E] = 1; // 1 FAT
            vbr[510] = 0x55;
            vbr[511] = 0xAA;

            // FAT entries for clusters 2 and 3
            put_le32(&mut blocks[fat_offset as usize], 2 * 4, EOC);
            put_le32(&mut blocks[fat_offset as usize], 3 * 4, EOC);

            // Allocation Bitmap at cluster 2 (sector heap_offset + 0): bits 0 and 1 used
            blocks[heap_offset as usize][0] = 0b0000_0011;

            // Root Dir at cluster 3 (sector heap_offset + 1): 0x81 Bitmap + 0x83 Volume Label
            let root = &mut blocks[(heap_offset + 1) as usize];
            root[0] = 0x81;
            put_le32(root, 20, bitmap_cluster);
            put_le64(root, 24, ((cluster_count + 7) / 8) as u64);

            root[32] = 0x83;
            root[33] = 5; // "MaxOS"
            for (i, ch) in "MaxOS".encode_utf16().enumerate() {
                put_le16(root, 34 + i * 2, ch);
            }

            Self {
                blocks: RefCell::new(blocks),
            }
        }
    }

    impl BlockDevice for MemDev {
        fn block_size(&self) -> usize {
            512
        }
        fn num_blocks(&self) -> u64 {
            self.blocks.borrow().len() as u64
        }
        fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error> {
            buf.copy_from_slice(&self.blocks.borrow()[lba as usize]);
            Ok(())
        }
        fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), Error> {
            self.blocks.borrow_mut()[lba as usize].copy_from_slice(buf);
            Ok(())
        }
        fn flush(&self) -> Result<(), Error> {
            Ok(())
        }
    }

    #[test]
    fn exfat_crud_and_lfn() {
        let dev = MemDev::new_exfat(256);
        let fs = ExFat::mount(dev, false).unwrap();
        assert_eq!(fs.volume_label, "MaxOS");
        let free0 = fs.free_clusters().unwrap();

        let dir = fs.create(fs.root_cluster, false, "Documentos", true).unwrap();
        let mut f = fs
            .create(dir.first_cluster, false, "Nota de prueba larga.txt", false)
            .unwrap();
        let payload = b"Hola exFAT en MaxOS con nombres largos UTF-16!";
        let n = fs.write_file(dir.first_cluster, false, &mut f, 0, payload).unwrap();
        assert_eq!(n, payload.len());

        let got_e = fs.lookup(dir.first_cluster, false, "nota de prueba larga.txt").unwrap();
        assert_eq!(got_e.size, payload.len() as u64);
        let mut out = vec![0u8; payload.len()];
        let rn = fs.read_file(&got_e, 0, &mut out).unwrap();
        assert_eq!(rn, payload.len());
        assert_eq!(&out, payload);

        fs.remove(dir.first_cluster, false, "Nota de prueba larga.txt", false).unwrap();
        fs.remove(fs.root_cluster, false, "Documentos", true).unwrap();
        assert_eq!(fs.free_clusters().unwrap(), free0);
    }

    #[test]
    fn exfat_format_mount_and_set_label() {
        let dev = MemDev {
            blocks: RefCell::new(vec![[0u8; 512]; 512]),
        };
        format_exfat(&dev, "USB-Ex").unwrap();
        let mut fs = ExFat::mount(dev, false).unwrap();
        assert_eq!(fs.volume_label, "USB-Ex");
        let mut f = fs.create(fs.root_cluster, false, "readme.txt", false).unwrap();
        fs.write_file(fs.root_cluster, false, &mut f, 0, b"exfat ok").unwrap();
        let got = fs.lookup(fs.root_cluster, false, "readme.txt").unwrap();
        let mut out = [0u8; 8];
        assert_eq!(fs.read_file(&got, 0, &mut out).unwrap(), 8);
        assert_eq!(&out, b"exfat ok");
        fs.set_label("MaxExFAT").unwrap();
        assert_eq!(fs.volume_label, "MaxExFAT");
    }
}
