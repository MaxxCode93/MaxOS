//! Pure `no_std` NTFS filesystem (read/write: BPB, MFT, USA fixups, $Bitmap, $INDEX_ROOT/$INDEX_ALLOCATION, resident & data-run $DATA).

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::collections::BTreeMap;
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

const ATTR_STANDARD_INFO: u32 = 0x10;
const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_VOLUME_NAME: u32 = 0x60;
const ATTR_VOLUME_INFO: u32 = 0x70;
const ATTR_DATA: u32 = 0x80;
const ATTR_INDEX_ROOT: u32 = 0x90;
const ATTR_INDEX_ALLOCATION: u32 = 0xA0;
const ATTR_BITMAP: u32 = 0xB0;
const ATTR_END: u32 = 0xFFFF_FFFF;

const MFT_FLAG_IN_USE: u16 = 0x0001;
const MFT_FLAG_DIR: u16 = 0x0002;
const FILE_ATTR_INDEX_VIEW: u32 = 0x1000_0000;

#[derive(Clone, Debug)]
pub struct DirEntry {
    pub mft_ref: u64,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: u64,
}

#[derive(Clone, Debug)]
struct DataRun {
    lcn: Option<u64>, // None = sparse (zeros)
    clusters: u64,
}

pub struct Ntfs<D: BlockDevice> {
    dev: D,
    pub bytes_per_sector: usize,
    pub sectors_per_cluster: usize,
    pub cluster_bytes: usize,
    pub total_clusters: u64,
    pub mft_record_size: usize,
    pub index_block_size: usize,
    mft_runs: Vec<DataRun>,
    pub volume_label: String,
    pub dirty: bool,
    pub read_only: bool,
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

fn filetime_to_unix_ns(ft: u64) -> u64 {
    // Windows FILETIME: 100-ns intervals since 1601-01-01.
    // Difference to Unix epoch 1970-01-01 is 11644473600 seconds.
    const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;
    ft.saturating_sub(EPOCH_DIFF_100NS).saturating_mul(100)
}

fn decode_utf16_le(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
    }
    String::from_utf16_lossy(&units)
}

fn apply_usa_fixup(buf: &mut [u8], usa_off: usize, usa_count: usize) -> Result<(), Error> {
    if usa_count < 2 || usa_off + usa_count * 2 > buf.len() {
        return Err(Error::Invalid);
    }
    let usn = le16(buf, usa_off);
    let sectors = usa_count - 1;
    for i in 0..sectors {
        let end = (i + 1) * 512;
        if end > buf.len() {
            break;
        }
        let sector_tail = le16(buf, end - 2);
        if sector_tail != usn {
            return Err(Error::Invalid);
        }
        let orig_off = usa_off + 2 + i * 2;
        buf[end - 2] = buf[orig_off];
        buf[end - 1] = buf[orig_off + 1];
    }
    Ok(())
}

fn make_usa_fixup(buf: &mut [u8], usa_off: usize, usa_count: usize) -> Result<(), Error> {
    if usa_count < 2 || usa_off + usa_count * 2 > buf.len() {
        return Err(Error::Invalid);
    }
    let old_usn = le16(buf, usa_off);
    let usn = if old_usn == 0 || old_usn == 0xFFFF { 1 } else { old_usn.wrapping_add(1) };
    put_le16(buf, usa_off, usn);
    let sectors = usa_count - 1;
    for i in 0..sectors {
        let end = (i + 1) * 512;
        if end > buf.len() {
            break;
        }
        let tail = le16(buf, end - 2);
        put_le16(buf, usa_off + 2 + i * 2, tail);
        put_le16(buf, end - 2, usn);
    }
    Ok(())
}

fn encode_data_runs(runs: &[DataRun]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut prev_lcn: i64 = 0;
    for r in runs {
        if r.clusters == 0 {
            continue;
        }
        let len_bytes = r.clusters.to_le_bytes();
        let mut len_sz = 8;
        while len_sz > 1 && len_bytes[len_sz - 1] == 0 {
            len_sz -= 1;
        }
        match r.lcn {
            None => {
                out.push(len_sz as u8);
                out.extend_from_slice(&len_bytes[..len_sz]);
            }
            Some(lcn) => {
                let delta = (lcn as i64).wrapping_sub(prev_lcn);
                prev_lcn = lcn as i64;
                let off_bytes = delta.to_le_bytes();
                let mut off_sz = 8;
                let sign = if delta < 0 { 0xFFu8 } else { 0x00u8 };
                while off_sz > 1 && off_bytes[off_sz - 1] == sign {
                    let next_msb_neg = (off_bytes[off_sz - 2] & 0x80) != 0;
                    if (delta < 0) == next_msb_neg {
                        off_sz -= 1;
                    } else {
                        break;
                    }
                }
                out.push(((off_sz as u8) << 4) | (len_sz as u8));
                out.extend_from_slice(&len_bytes[..len_sz]);
                out.extend_from_slice(&off_bytes[..off_sz]);
            }
        }
    }
    out.push(0);
    out
}

fn parse_data_runs(raw: &[u8]) -> Result<Vec<DataRun>, Error> {
    let mut runs = Vec::new();
    let mut i = 0usize;
    let mut prev_lcn: i64 = 0;
    while i < raw.len() {
        let header = raw[i];
        i += 1;
        if header == 0 {
            break;
        }
        let len_bytes = (header & 0x0F) as usize;
        let off_bytes = (header >> 4) as usize;
        if len_bytes == 0 || len_bytes > 8 || off_bytes > 8 || i + len_bytes + off_bytes > raw.len() {
            return Err(Error::Invalid);
        }
        let mut len: u64 = 0;
        for b in 0..len_bytes {
            len |= (raw[i + b] as u64) << (b * 8);
        }
        i += len_bytes;

        if off_bytes == 0 {
            runs.push(DataRun {
                lcn: None,
                clusters: len,
            });
        } else {
            let mut delta: i64 = 0;
            for b in 0..off_bytes {
                delta |= (raw[i + b] as i64) << (b * 8);
            }
            if (raw[i + off_bytes - 1] & 0x80) != 0 && off_bytes < 8 {
                delta |= !0i64 << (off_bytes * 8);
            }
            i += off_bytes;
            prev_lcn = prev_lcn.checked_add(delta).ok_or(Error::Invalid)?;
            if prev_lcn < 0 {
                return Err(Error::Invalid);
            }
            runs.push(DataRun {
                lcn: Some(prev_lcn as u64),
                clusters: len,
            });
        }
    }
    Ok(runs)
}

fn decode_record_size(raw: i8, cluster_bytes: usize) -> Result<usize, Error> {
    if raw > 0 {
        Ok((raw as usize) * cluster_bytes)
    } else if raw < 0 && raw >= -30 {
        Ok(1usize << ((-raw) as u32))
    } else {
        Err(Error::Invalid)
    }
}

impl<D: BlockDevice> Ntfs<D> {
    pub fn mount(dev: D, read_only: bool) -> Result<Self, Error> {
        let bs = dev.block_size();
        if bs < 512 {
            return Err(Error::Invalid);
        }
        let mut sec = vec![0u8; bs];
        dev.read_block(0, &mut sec)?;
        if &sec[3..11] != b"NTFS    " || sec[510] != 0x55 || sec[511] != 0xAA {
            return Err(Error::Invalid);
        }
        let bytes_per_sector = le16(&sec, 0x0B) as usize;
        if bytes_per_sector != bs || !bytes_per_sector.is_power_of_two() {
            return Err(Error::Invalid);
        }
        let spc_raw = sec[0x0D];
        let sectors_per_cluster = if spc_raw == 0 {
            return Err(Error::Invalid);
        } else if spc_raw <= 128 {
            spc_raw as usize
        } else {
            1usize << (256u16 - spc_raw as u16) as u32
        };
        let cluster_bytes = bytes_per_sector * sectors_per_cluster;
        let total_sectors = le64(&sec, 0x28);
        let total_clusters = total_sectors / (sectors_per_cluster as u64);
        let mft_lcn = le64(&sec, 0x30);
        let mft_record_size = decode_record_size(sec[0x40] as i8, cluster_bytes)?;
        let index_block_size = decode_record_size(sec[0x44] as i8, cluster_bytes)?;

        if total_clusters == 0 || mft_lcn >= total_clusters || mft_record_size < 512 {
            return Err(Error::Invalid);
        }

        let mut fs = Self {
            dev,
            bytes_per_sector,
            sectors_per_cluster,
            cluster_bytes,
            total_clusters,
            mft_record_size,
            index_block_size,
            mft_runs: vec![DataRun {
                lcn: Some(mft_lcn),
                clusters: ((mft_record_size * 16 + cluster_bytes - 1) / cluster_bytes).max(1) as u64,
            }],
            volume_label: String::new(),
            dirty: false,
            read_only,
        };

        // Read MFT record #0 ($MFT) to get full $MFT data runs
        let mft0 = fs.read_mft_record(0)?;
        if let Some(runs) = fs.find_data_runs(&mft0)? {
            fs.mft_runs = runs;
        }

        // Read MFT record #3 ($Volume) for label & dirty flag (best effort)
        if let Ok(vol) = fs.read_mft_record(3) {
            fs.parse_volume_record(&vol);
        }
        if fs.dirty {
            fs.read_only = true;
        }

        Ok(fs)
    }

    fn read_bytes_from_dev(&self, byte_off: u64, out: &mut [u8]) -> Result<(), Error> {
        let bs = self.bytes_per_sector as u64;
        let mut sec = vec![0u8; self.bytes_per_sector];
        let mut done = 0usize;
        while done < out.len() {
            let pos = byte_off + done as u64;
            let lba = pos / bs;
            let in_sec = (pos % bs) as usize;
            self.dev.read_block(lba, &mut sec)?;
            let take = (self.bytes_per_sector - in_sec).min(out.len() - done);
            out[done..done + take].copy_from_slice(&sec[in_sec..in_sec + take]);
            done += take;
        }
        Ok(())
    }

    fn read_from_runs(&self, runs: &[DataRun], offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        let cb = self.cluster_bytes as u64;
        let mut done = 0usize;
        while done < out.len() {
            let pos = offset + done as u64;
            let target_vcn = pos / cb;
            let in_cluster = (pos % cb) as usize;

            let mut cur_vcn = 0u64;
            let mut found = None;
            for r in runs {
                if target_vcn < cur_vcn + r.clusters {
                    let delta = target_vcn - cur_vcn;
                    found = Some(r.lcn.map(|l| l + delta));
                    break;
                }
                cur_vcn += r.clusters;
            }
            let Some(lcn_opt) = found else {
                break;
            };
            let take = (self.cluster_bytes - in_cluster).min(out.len() - done);
            match lcn_opt {
                Some(lcn) => {
                    let byte_off = lcn * cb + in_cluster as u64;
                    self.read_bytes_from_dev(byte_off, &mut out[done..done + take])?;
                }
                None => {
                    out[done..done + take].fill(0);
                }
            }
            done += take;
        }
        Ok(done)
    }

    fn read_mft_record(&self, mft_idx: u64) -> Result<Vec<u8>, Error> {
        let off = mft_idx * (self.mft_record_size as u64);
        let mut rec = vec![0u8; self.mft_record_size];
        let n = self.read_from_runs(&self.mft_runs, off, &mut rec)?;
        if n < self.mft_record_size || &rec[0..4] != b"FILE" {
            return Err(Error::Invalid);
        }
        let usa_off = le16(&rec, 0x04) as usize;
        let usa_count = le16(&rec, 0x06) as usize;
        apply_usa_fixup(&mut rec, usa_off, usa_count)?;
        Ok(rec)
    }

    fn find_data_runs(&self, rec: &[u8]) -> Result<Option<Vec<DataRun>>, Error> {
        let mut off = le16(rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            let name_len = rec[off + 9];
            if ty == ATTR_DATA && name_len == 0 && non_res != 0 && off + 0x22 <= rec.len() {
                let run_off = le16(rec, off + 0x20) as usize;
                if run_off < len {
                    return Ok(Some(parse_data_runs(&rec[off + run_off..off + len])?));
                }
            }
            off += len;
        }
        Ok(None)
    }

    fn parse_volume_record(&mut self, rec: &[u8]) {
        let mut off = le16(rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            if non_res == 0 && off + 0x18 <= rec.len() {
                let body_len = le32(rec, off + 0x10) as usize;
                let body_off = le16(rec, off + 0x14) as usize;
                if off + body_off + body_len <= off + len {
                    let body = &rec[off + body_off..off + body_off + body_len];
                    if ty == ATTR_VOLUME_NAME {
                        self.volume_label = decode_utf16_le(body);
                    } else if ty == ATTR_VOLUME_INFO && body.len() >= 12 {
                        let flags = le16(body, 10);
                        self.dirty = (flags & 0x0001) != 0;
                    }
                }
            }
            off += len;
        }
    }

    pub fn root_mft(&self) -> u64 {
        5
    }

    pub fn stat_mft(&self, mft_idx: u64, fallback_name: &str) -> Result<DirEntry, Error> {
        let rec = self.read_mft_record(mft_idx)?;
        let flags = le16(&rec, 0x16);
        if (flags & MFT_FLAG_IN_USE) == 0 {
            return Err(Error::NotFound);
        }
        let is_dir = (flags & MFT_FLAG_DIR) != 0;
        let mut size = 0u64;
        let mut mtime = 0u64;
        let mut best_name = String::from(fallback_name);
        let mut best_ns = 2u8; // DOS

        let mut off = le16(&rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(&rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(&rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            let name_len = rec[off + 9];

            if ty == ATTR_FILE_NAME && non_res == 0 && off + 0x18 <= rec.len() {
                let body_len = le32(&rec, off + 0x10) as usize;
                let body_off = le16(&rec, off + 0x14) as usize;
                if body_len >= 0x42 && off + body_off + body_len <= off + len {
                    let b = &rec[off + body_off..off + body_off + body_len];
                    mtime = filetime_to_unix_ns(le64(b, 0x10));
                    let nl = b[0x40] as usize;
                    let ns = b[0x41];
                    if 0x42 + nl * 2 <= b.len() && (ns != 2 || best_ns == 2) {
                        best_name = decode_utf16_le(&b[0x42..0x42 + nl * 2]);
                        best_ns = ns;
                    }
                }
            } else if ty == ATTR_DATA && name_len == 0 {
                if non_res == 0 && off + 0x18 <= rec.len() {
                    size = le32(&rec, off + 0x10) as u64;
                } else if non_res != 0 && off + 0x38 <= rec.len() {
                    size = le64(&rec, off + 0x30);
                }
            }
            off += len;
        }

        Ok(DirEntry {
            mft_ref: mft_idx,
            name: best_name,
            is_dir,
            size,
            mtime,
        })
    }

    fn parse_index_entries(
        buf: &[u8],
        entries_start: usize,
        entries_end: usize,
        by_mft: &mut BTreeMap<u64, (u8, DirEntry)>,
    ) {
        let mut off = entries_start;
        while off + 16 <= entries_end && off + 16 <= buf.len() {
            let mft_ref = le64(buf, off) & 0x0000_FFFF_FFFF_FFFF;
            let entry_len = le16(buf, off + 8) as usize;
            let key_len = le16(buf, off + 10) as usize;
            let flags = le16(buf, off + 12);
            if entry_len < 16 || off + entry_len > buf.len() {
                break;
            }
            if (flags & 0x0002) != 0 {
                break; // LAST_ENTRY
            }
            if key_len >= 0x42 && off + 16 + key_len <= off + entry_len {
                let fn_attr = &buf[off + 16..off + 16 + key_len];
                let nl = fn_attr[0x40] as usize;
                let ns = fn_attr[0x41];
                if 0x42 + nl * 2 <= fn_attr.len() && mft_ref >= 16 {
                    let name = decode_utf16_le(&fn_attr[0x42..0x42 + nl * 2]);
                    if !name.is_empty() && name != "." && !name.starts_with('$') {
                        let mtime = filetime_to_unix_ns(le64(fn_attr, 0x10));
                        let size = le64(fn_attr, 0x30);
                        let file_flags = le32(fn_attr, 0x38);
                        let is_dir = (file_flags & FILE_ATTR_INDEX_VIEW) != 0;
                        let entry = DirEntry {
                            mft_ref,
                            name,
                            is_dir,
                            size,
                            mtime,
                        };
                        let replace = match by_mft.get(&mft_ref) {
                            None => true,
                            Some((prev_ns, _)) => *prev_ns == 2 && ns != 2,
                        };
                        if replace {
                            by_mft.insert(mft_ref, (ns, entry));
                        }
                    }
                }
            }
            off += entry_len;
        }
    }

    pub fn read_dir(&self, dir_mft: u64) -> Result<Vec<DirEntry>, Error> {
        let rec = self.read_mft_record(dir_mft)?;
        let flags = le16(&rec, 0x16);
        if (flags & MFT_FLAG_IN_USE) == 0 {
            return Err(Error::NotFound);
        }
        if (flags & MFT_FLAG_DIR) == 0 {
            return Err(Error::NotDir);
        }

        let mut by_mft: BTreeMap<u64, (u8, DirEntry)> = BTreeMap::new();
        let mut alloc_runs: Option<Vec<DataRun>> = None;

        let mut off = le16(&rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(&rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(&rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            if ty == ATTR_INDEX_ROOT && non_res == 0 && off + 0x18 <= rec.len() {
                let body_len = le32(&rec, off + 0x10) as usize;
                let body_off = le16(&rec, off + 0x14) as usize;
                if body_len >= 32 && off + body_off + body_len <= off + len {
                    let body = &rec[off + body_off..off + body_off + body_len];
                    // INDEX_ROOT (16 bytes) + INDEX_HEADER (16 bytes)
                    let ih_off = 16;
                    let entries_off = le32(body, ih_off) as usize;
                    let total_size = le32(body, ih_off + 4) as usize;
                    let start = ih_off + entries_off;
                    let end = (ih_off + total_size).min(body.len());
                    Self::parse_index_entries(body, start, end, &mut by_mft);
                }
            } else if ty == ATTR_INDEX_ALLOCATION && non_res != 0 && off + 0x22 <= rec.len() {
                let run_off = le16(&rec, off + 0x20) as usize;
                if run_off < len {
                    alloc_runs = Some(parse_data_runs(&rec[off + run_off..off + len])?);
                }
            }
            off += len;
        }

        if let Some(runs) = alloc_runs {
            let total_clusters: u64 = runs.iter().map(|r| r.clusters).sum();
            let total_bytes = total_clusters * (self.cluster_bytes as u64);
            let bs = self.index_block_size as u64;
            let n_blocks = total_bytes / bs;
            let mut blk = vec![0u8; self.index_block_size];
            for bi in 0..n_blocks {
                let n = self.read_from_runs(&runs, bi * bs, &mut blk)?;
                if n < self.index_block_size || &blk[0..4] != b"INDX" {
                    continue;
                }
                let usa_off = le16(&blk, 0x04) as usize;
                let usa_count = le16(&blk, 0x06) as usize;
                if apply_usa_fixup(&mut blk, usa_off, usa_count).is_err() {
                    continue;
                }
                let ih_off = 24;
                if ih_off + 16 <= blk.len() {
                    let entries_off = le32(&blk, ih_off) as usize;
                    let total_size = le32(&blk, ih_off + 4) as usize;
                    let start = ih_off + entries_off;
                    let end = (ih_off + total_size).min(blk.len());
                    Self::parse_index_entries(&blk, start, end, &mut by_mft);
                }
            }
        }

        Ok(by_mft.into_values().map(|(_, e)| e).collect())
    }

    pub fn lookup(&self, dir_mft: u64, name: &str) -> Result<DirEntry, Error> {
        let list = self.read_dir(dir_mft)?;
        let found = list
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
            .ok_or(Error::NotFound)?;
        self.stat_mft(found.mft_ref, &found.name)
    }

    pub fn read_file(&self, mft_idx: u64, offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        if out.is_empty() {
            return Ok(0);
        }
        let rec = self.read_mft_record(mft_idx)?;
        let flags = le16(&rec, 0x16);
        if (flags & MFT_FLAG_IN_USE) == 0 {
            return Err(Error::NotFound);
        }
        if (flags & MFT_FLAG_DIR) != 0 {
            return Err(Error::IsDir);
        }

        let mut off = le16(&rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(&rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(&rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            let name_len = rec[off + 9];
            if ty == ATTR_DATA && name_len == 0 {
                if non_res == 0 && off + 0x18 <= rec.len() {
                    let data_len = le32(&rec, off + 0x10) as u64;
                    let data_off = le16(&rec, off + 0x14) as usize;
                    if offset >= data_len {
                        return Ok(0);
                    }
                    let avail = (data_len - offset).min(out.len() as u64) as usize;
                    let start = off + data_off + offset as usize;
                    if start + avail > off + len {
                        return Err(Error::Invalid);
                    }
                    out[..avail].copy_from_slice(&rec[start..start + avail]);
                    return Ok(avail);
                } else if non_res != 0 && off + 0x38 <= rec.len() {
                    let real_size = le64(&rec, off + 0x30);
                    if offset >= real_size {
                        return Ok(0);
                    }
                    let avail = (real_size - offset).min(out.len() as u64) as usize;
                    let run_off = le16(&rec, off + 0x20) as usize;
                    if run_off >= len {
                        return Err(Error::Invalid);
                    }
                    let runs = parse_data_runs(&rec[off + run_off..off + len])?;
                    return self.read_from_runs(&runs, offset, &mut out[..avail]);
                }
            }
            off += len;
        }
        Ok(0)
    }

    pub fn sync(&self) -> Result<(), Error> {
        self.dev.flush()
    }

    fn write_bytes_to_dev(&self, byte_off: u64, data: &[u8]) -> Result<(), Error> {
        let bs = self.bytes_per_sector as u64;
        let mut sec = vec![0u8; self.bytes_per_sector];
        let mut done = 0usize;
        while done < data.len() {
            let pos = byte_off + done as u64;
            let lba = pos / bs;
            let in_sec = (pos % bs) as usize;
            let take = (self.bytes_per_sector - in_sec).min(data.len() - done);
            if in_sec != 0 || take != self.bytes_per_sector {
                self.dev.read_block(lba, &mut sec)?;
            }
            sec[in_sec..in_sec + take].copy_from_slice(&data[done..done + take]);
            self.dev.write_block(lba, &sec)?;
            done += take;
        }
        Ok(())
    }

    fn write_to_runs(&self, runs: &[DataRun], offset: u64, data: &[u8]) -> Result<usize, Error> {
        let cb = self.cluster_bytes as u64;
        let mut done = 0usize;
        while done < data.len() {
            let pos = offset + done as u64;
            let target_vcn = pos / cb;
            let in_cluster = (pos % cb) as usize;

            let mut cur_vcn = 0u64;
            let mut found = None;
            for r in runs {
                if target_vcn < cur_vcn + r.clusters {
                    let delta = target_vcn - cur_vcn;
                    found = Some(r.lcn.map(|l| l + delta));
                    break;
                }
                cur_vcn += r.clusters;
            }
            let Some(lcn_opt) = found else {
                break;
            };
            let take = (self.cluster_bytes - in_cluster).min(data.len() - done);
            let lcn = lcn_opt.ok_or(Error::Invalid)?;
            let byte_off = lcn * cb + in_cluster as u64;
            self.write_bytes_to_dev(byte_off, &data[done..done + take])?;
            done += take;
        }
        Ok(done)
    }

    fn write_mft_record(&self, mft_idx: u64, rec: &mut [u8]) -> Result<(), Error> {
        if rec.len() != self.mft_record_size {
            return Err(Error::Invalid);
        }
        let usa_off = le16(rec, 0x04) as usize;
        let usa_count = le16(rec, 0x06) as usize;
        make_usa_fixup(rec, usa_off, usa_count)?;
        let off = mft_idx * (self.mft_record_size as u64);
        let n = self.write_to_runs(&self.mft_runs, off, rec)?;
        if n < self.mft_record_size {
            return Err(Error::Io);
        }
        Ok(())
    }

    fn parse_mft_attrs(rec: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut off = le16(rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            out.push(rec[off..off + len].to_vec());
            off += len;
        }
        out
    }

    fn rebuild_mft_record(&self, rec: &mut [u8], attrs: &[Vec<u8>]) -> Result<(), Error> {
        let first_attr = le16(rec, 0x14) as usize;
        let total_attr_bytes: usize = attrs.iter().map(|a| a.len()).sum();
        if first_attr + total_attr_bytes + 4 > rec.len() {
            return Err(Error::NoSpace);
        }
        rec[first_attr..].fill(0);
        let mut off = first_attr;
        for a in attrs {
            rec[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        put_le32(rec, off, ATTR_END);
        let used = (off + 4) as u32;
        if rec.len() >= 0x20 {
            put_le32(rec, 0x18, used);
            put_le32(rec, 0x1C, rec.len() as u32);
        }
        Ok(())
    }

    fn make_resident_attr(ty: u32, name_utf16: &[u16], body: &[u8]) -> Vec<u8> {
        let name_bytes = name_utf16.len() * 2;
        let hdr_len = (24 + name_bytes + 7) & !7;
        let total = (hdr_len + body.len() + 7) & !7;
        let mut a = vec![0u8; total];
        put_le32(&mut a, 0, ty);
        put_le32(&mut a, 4, total as u32);
        a[8] = 0; // resident
        a[9] = name_utf16.len() as u8;
        put_le16(&mut a, 10, 24);
        put_le32(&mut a, 0x10, body.len() as u32);
        put_le16(&mut a, 0x14, hdr_len as u16);
        for (i, &u) in name_utf16.iter().enumerate() {
            put_le16(&mut a, 24 + i * 2, u);
        }
        a[hdr_len..hdr_len + body.len()].copy_from_slice(body);
        a
    }

    fn make_nonresident_attr(
        &self,
        ty: u32,
        name_utf16: &[u16],
        runs: &[DataRun],
        real_size: u64,
    ) -> Vec<u8> {
        let name_bytes = name_utf16.len() * 2;
        let run_off = (0x40 + name_bytes + 7) & !7;
        let encoded = encode_data_runs(runs);
        let total = (run_off + encoded.len() + 7) & !7;
        let total_clusters: u64 = runs.iter().map(|r| r.clusters).sum();
        let alloc_size = total_clusters * self.cluster_bytes as u64;
        let mut a = vec![0u8; total];
        put_le32(&mut a, 0, ty);
        put_le32(&mut a, 4, total as u32);
        a[8] = 1; // non-resident
        a[9] = name_utf16.len() as u8;
        put_le16(&mut a, 10, 0x40);
        put_le64(&mut a, 0x10, 0); // start VCN
        put_le64(&mut a, 0x18, total_clusters.saturating_sub(1)); // last VCN
        put_le16(&mut a, 0x20, run_off as u16);
        put_le64(&mut a, 0x28, alloc_size);
        put_le64(&mut a, 0x30, real_size);
        put_le64(&mut a, 0x38, real_size);
        for (i, &u) in name_utf16.iter().enumerate() {
            put_le16(&mut a, 0x40 + i * 2, u);
        }
        a[run_off..run_off + encoded.len()].copy_from_slice(&encoded);
        a
    }

    fn read_attr_stream(&self, rec: &[u8], target_ty: u32) -> Result<Vec<u8>, Error> {
        let mut off = le16(rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            let name_len = rec[off + 9];
            if ty == target_ty && name_len == 0 {
                if non_res == 0 && off + 0x18 <= rec.len() {
                    let blen = le32(rec, off + 0x10) as usize;
                    let boff = le16(rec, off + 0x14) as usize;
                    if off + boff + blen <= off + len {
                        return Ok(rec[off + boff..off + boff + blen].to_vec());
                    }
                } else if non_res != 0 && off + 0x38 <= rec.len() {
                    let rsize = le64(rec, off + 0x30) as usize;
                    let roff = le16(rec, off + 0x20) as usize;
                    if roff < len {
                        let runs = parse_data_runs(&rec[off + roff..off + len])?;
                        let mut out = vec![0u8; rsize];
                        let n = self.read_from_runs(&runs, 0, &mut out)?;
                        out.truncate(n);
                        return Ok(out);
                    }
                }
            }
            off += len;
        }
        Err(Error::NotFound)
    }

    fn write_attr_stream(&self, mft_idx: u64, target_ty: u32, data: &[u8]) -> Result<(), Error> {
        let mut rec = self.read_mft_record(mft_idx)?;
        let mut off = le16(&rec, 0x14) as usize;
        while off + 16 <= rec.len() {
            let ty = le32(&rec, off);
            if ty == ATTR_END {
                break;
            }
            let len = le32(&rec, off + 4) as usize;
            if len < 16 || off + len > rec.len() {
                break;
            }
            let non_res = rec[off + 8];
            let name_len = rec[off + 9];
            if ty == target_ty && name_len == 0 {
                if non_res == 0 && off + 0x18 <= rec.len() {
                    let blen = le32(&rec, off + 0x10) as usize;
                    let boff = le16(&rec, off + 0x14) as usize;
                    if data.len() <= blen && off + boff + data.len() <= off + len {
                        rec[off + boff..off + boff + data.len()].copy_from_slice(data);
                        return self.write_mft_record(mft_idx, &mut rec);
                    }
                } else if non_res != 0 && off + 0x38 <= rec.len() {
                    let roff = le16(&rec, off + 0x20) as usize;
                    if roff < len {
                        let runs = parse_data_runs(&rec[off + roff..off + len])?;
                        self.write_to_runs(&runs, 0, data)?;
                        return Ok(());
                    }
                }
            }
            off += len;
        }
        Err(Error::NotFound)
    }

    pub fn free_clusters(&self) -> Result<u64, Error> {
        let rec6 = match self.read_mft_record(6) {
            Ok(r) => r,
            Err(_) => return Ok(0),
        };
        let bm = match self.read_attr_stream(&rec6, ATTR_DATA) {
            Ok(b) => b,
            Err(_) => return Ok(0),
        };
        let mut free = 0u64;
        for c in 0..self.total_clusters {
            let byte = (c / 8) as usize;
            let bit = (c % 8) as u8;
            if byte >= bm.len() {
                break;
            }
            if (bm[byte] & (1 << bit)) == 0 {
                free += 1;
            }
        }
        Ok(free)
    }

    fn alloc_clusters(&mut self, count: u64) -> Result<Vec<DataRun>, Error> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let rec6 = self.read_mft_record(6)?;
        let mut bm = self.read_attr_stream(&rec6, ATTR_DATA)?;
        let mut runs: Vec<DataRun> = Vec::new();
        let mut remaining = count;
        let zero = vec![0u8; self.cluster_bytes];

        for c in 0..self.total_clusters {
            if remaining == 0 {
                break;
            }
            let byte = (c / 8) as usize;
            let bit = (c % 8) as u8;
            if byte >= bm.len() {
                break;
            }
            if (bm[byte] & (1 << bit)) == 0 {
                bm[byte] |= 1 << bit;
                self.write_bytes_to_dev(c * self.cluster_bytes as u64, &zero)?;
                if let Some(last) = runs.last_mut() {
                    if last.lcn == Some(c - last.clusters) {
                        last.clusters += 1;
                        remaining -= 1;
                        continue;
                    }
                }
                runs.push(DataRun { lcn: Some(c), clusters: 1 });
                remaining -= 1;
            }
        }
        if remaining > 0 {
            return Err(Error::NoSpace);
        }
        self.write_attr_stream(6, ATTR_DATA, &bm)?;
        Ok(runs)
    }

    fn free_runs(&mut self, runs: &[DataRun]) -> Result<(), Error> {
        let rec6 = self.read_mft_record(6)?;
        let mut bm = self.read_attr_stream(&rec6, ATTR_DATA)?;
        for r in runs {
            if let Some(base) = r.lcn {
                for i in 0..r.clusters {
                    let c = base + i;
                    let byte = (c / 8) as usize;
                    let bit = (c % 8) as u8;
                    if byte < bm.len() {
                        bm[byte] &= !(1 << bit);
                    }
                }
            }
        }
        self.write_attr_stream(6, ATTR_DATA, &bm)
    }

    fn alloc_mft_record(&mut self) -> Result<u64, Error> {
        let rec0 = self.read_mft_record(0)?;
        let mut bm = self.read_attr_stream(&rec0, ATTR_BITMAP)?;
        let mft_cap: u64 = self.mft_runs.iter().map(|r| r.clusters).sum::<u64>()
            * self.cluster_bytes as u64
            / self.mft_record_size as u64;
        for idx in 16..mft_cap {
            let byte = (idx / 8) as usize;
            let bit = (idx % 8) as u8;
            if byte >= bm.len() {
                break;
            }
            if (bm[byte] & (1 << bit)) == 0 {
                bm[byte] |= 1 << bit;
                self.write_attr_stream(0, ATTR_BITMAP, &bm)?;
                return Ok(idx);
            }
        }
        Err(Error::NoSpace)
    }

    fn free_mft_record(&mut self, mft_idx: u64) -> Result<(), Error> {
        if let Ok(rec0) = self.read_mft_record(0) {
            if let Ok(mut bm) = self.read_attr_stream(&rec0, ATTR_BITMAP) {
                let byte = (mft_idx / 8) as usize;
                let bit = (mft_idx % 8) as u8;
                if byte < bm.len() {
                    bm[byte] &= !(1 << bit);
                    let _ = self.write_attr_stream(0, ATTR_BITMAP, &bm);
                }
            }
        }
        if let Ok(mut rec) = self.read_mft_record(mft_idx) {
            put_le16(&mut rec, 0x16, 0);
            let _ = self.write_mft_record(mft_idx, &mut rec);
        }
        Ok(())
    }

    pub fn write_file(&mut self, mft_idx: u64, offset: u64, data: &[u8]) -> Result<usize, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let mut rec = self.read_mft_record(mft_idx)?;
        let flags = le16(&rec, 0x16);
        if (flags & MFT_FLAG_IN_USE) == 0 {
            return Err(Error::NotFound);
        }
        if (flags & MFT_FLAG_DIR) != 0 {
            return Err(Error::IsDir);
        }
        let end = offset + data.len() as u64;
        let mut attrs = Self::parse_mft_attrs(&rec);
        let data_pos = attrs.iter().position(|a| le32(a, 0) == ATTR_DATA && a[9] == 0);

        let mut old_data: Option<Vec<u8>> = None;
        let mut existing_runs: Option<(Vec<DataRun>, u64)> = None;
        if let Some(pos) = data_pos {
            let a = &attrs[pos];
            if a[8] == 0 {
                let blen = le32(a, 0x10) as usize;
                let boff = le16(a, 0x14) as usize;
                old_data = Some(a[boff..boff + blen].to_vec());
            } else {
                let rsize = le64(a, 0x30);
                let roff = le16(a, 0x20) as usize;
                let runs = parse_data_runs(&a[roff..])?;
                existing_runs = Some((runs, rsize));
            }
        }

        // Try resident if currently resident (or absent) and fits comfortably inside the MFT record
        if existing_runs.is_none() && end <= (self.mft_record_size / 2) as u64 {
            let mut buf = old_data.clone().unwrap_or_default();
            if buf.len() < end as usize {
                buf.resize(end as usize, 0);
            }
            buf[offset as usize..end as usize].copy_from_slice(data);
            let new_attr = Self::make_resident_attr(ATTR_DATA, &[], &buf);
            if let Some(pos) = data_pos {
                attrs[pos] = new_attr;
            } else {
                attrs.push(new_attr);
            }
            if self.rebuild_mft_record(&mut rec, &attrs).is_ok() {
                self.write_mft_record(mft_idx, &mut rec)?;
                return Ok(data.len());
            }
            // Fall through to non-resident if MFT record didn't have room
            attrs = Self::parse_mft_attrs(&rec);
        }

        let cb = self.cluster_bytes as u64;
        let (mut runs, old_size) = match existing_runs {
            Some(r) => r,
            None => {
                let rsize = old_data.as_ref().map_or(0, |v| v.len() as u64);
                (Vec::new(), rsize)
            }
        };
        let new_size = old_size.max(end);
        let cur_clusters: u64 = runs.iter().map(|r| r.clusters).sum();
        let need_clusters = (new_size + cb - 1) / cb;
        if need_clusters > cur_clusters {
            let extra = self.alloc_clusters(need_clusters - cur_clusters)?;
            for er in extra {
                if let (Some(last), Some(lcn)) = (runs.last_mut(), er.lcn) {
                    if last.lcn == Some(lcn - last.clusters) {
                        last.clusters += er.clusters;
                        continue;
                    }
                }
                runs.push(er);
            }
        }
        if let Some(ref prev) = old_data {
            if !prev.is_empty() {
                self.write_to_runs(&runs, 0, prev)?;
            }
        }
        self.write_to_runs(&runs, offset, data)?;

        let new_attr = self.make_nonresident_attr(ATTR_DATA, &[], &runs, new_size);
        if let Some(pos) = data_pos {
            attrs[pos] = new_attr;
        } else {
            attrs.push(new_attr);
        }
        self.rebuild_mft_record(&mut rec, &attrs)?;
        self.write_mft_record(mft_idx, &mut rec)?;
        Ok(data.len())
    }

    pub fn truncate(&mut self, mft_idx: u64, new_size: u64) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let mut rec = self.read_mft_record(mft_idx)?;
        let flags = le16(&rec, 0x16);
        if (flags & MFT_FLAG_IN_USE) == 0 {
            return Err(Error::NotFound);
        }
        if (flags & MFT_FLAG_DIR) != 0 {
            return Err(Error::IsDir);
        }
        let mut attrs = Self::parse_mft_attrs(&rec);
        let Some(pos) = attrs.iter().position(|a| le32(a, 0) == ATTR_DATA && a[9] == 0) else {
            if new_size == 0 {
                return Ok(());
            }
            return self.write_file(mft_idx, 0, &vec![0u8; new_size as usize]).map(|_| ());
        };
        if attrs[pos][8] == 0 {
            let blen = le32(&attrs[pos], 0x10) as usize;
            let boff = le16(&attrs[pos], 0x14) as usize;
            let mut buf = attrs[pos][boff..boff + blen].to_vec();
            buf.resize(new_size as usize, 0);
            attrs[pos] = Self::make_resident_attr(ATTR_DATA, &[], &buf);
            if self.rebuild_mft_record(&mut rec, &attrs).is_ok() {
                return self.write_mft_record(mft_idx, &mut rec);
            }
            return self.write_file(mft_idx, 0, &buf).map(|_| ());
        }
        let roff = le16(&attrs[pos], 0x20) as usize;
        let mut runs = parse_data_runs(&attrs[pos][roff..])?;
        let cb = self.cluster_bytes as u64;
        let cur_clusters: u64 = runs.iter().map(|r| r.clusters).sum();
        let need_clusters = (new_size + cb - 1) / cb;
        if need_clusters < cur_clusters {
            let mut keep = Vec::new();
            let mut drop = Vec::new();
            let mut left = need_clusters;
            for r in runs {
                if left == 0 {
                    drop.push(r);
                } else if r.clusters <= left {
                    left -= r.clusters;
                    keep.push(r);
                } else {
                    keep.push(DataRun { lcn: r.lcn, clusters: left });
                    drop.push(DataRun {
                        lcn: r.lcn.map(|l| l + left),
                        clusters: r.clusters - left,
                    });
                    left = 0;
                }
            }
            self.free_runs(&drop)?;
            runs = keep;
        } else if need_clusters > cur_clusters {
            let extra = self.alloc_clusters(need_clusters - cur_clusters)?;
            runs.extend(extra);
        }
        attrs[pos] = self.make_nonresident_attr(ATTR_DATA, &[], &runs, new_size);
        self.rebuild_mft_record(&mut rec, &attrs)?;
        self.write_mft_record(mft_idx, &mut rec)
    }

    fn make_fn_body(parent: u64, name: &str, size: u64, is_dir: bool) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut b = vec![0u8; 0x42 + units.len() * 2];
        put_le64(&mut b, 0, parent);
        put_le64(&mut b, 0x30, size);
        put_le32(&mut b, 0x38, if is_dir { FILE_ATTR_INDEX_VIEW } else { 0 });
        b[0x40] = units.len() as u8;
        b[0x41] = 1; // Win32
        for (i, &u) in units.iter().enumerate() {
            put_le16(&mut b, 0x42 + i * 2, u);
        }
        b
    }

    fn make_index_entry(mft_ref: u64, fn_body: &[u8]) -> Vec<u8> {
        let elen = (16 + fn_body.len() + 7) & !7;
        let mut e = vec![0u8; elen];
        put_le64(&mut e, 0, mft_ref);
        put_le16(&mut e, 8, elen as u16);
        put_le16(&mut e, 10, fn_body.len() as u16);
        e[16..16 + fn_body.len()].copy_from_slice(fn_body);
        e
    }

    fn make_empty_index_root(index_block_size: usize, cluster_bytes: usize) -> Vec<u8> {
        let mut ir = vec![0u8; 16 + 16 + 16];
        put_le32(&mut ir, 0, ATTR_FILE_NAME);
        put_le32(&mut ir, 8, index_block_size as u32);
        ir[12] = (index_block_size / cluster_bytes).max(1) as u8;
        // INDEX_HEADER at 16
        put_le32(&mut ir, 16, 16);
        put_le32(&mut ir, 20, 32);
        put_le32(&mut ir, 24, 32);
        // END entry at 32
        put_le16(&mut ir, 32 + 8, 16);
        put_le16(&mut ir, 32 + 12, 0x0002);
        ir
    }

    fn add_dir_index_entry(&mut self, dir_mft: u64, mft_ref: u64, fn_body: &[u8]) -> Result<(), Error> {
        let mut dir_rec = self.read_mft_record(dir_mft)?;
        let mut attrs = Self::parse_mft_attrs(&dir_rec);
        let new_entry = Self::make_index_entry(mft_ref, fn_body);

        let ia_pos = attrs.iter().position(|a| le32(a, 0) == ATTR_INDEX_ALLOCATION);
        if let Some(pos) = ia_pos {
            let roff = le16(&attrs[pos], 0x20) as usize;
            let mut runs = parse_data_runs(&attrs[pos][roff..])?;
            let total_bytes: u64 = runs.iter().map(|r| r.clusters).sum::<u64>() * self.cluster_bytes as u64;
            let bs = self.index_block_size;
            let n_blocks = total_bytes / bs as u64;
            for bi in 0..n_blocks {
                let mut blk = vec![0u8; bs];
                if self.read_from_runs(&runs, bi * bs as u64, &mut blk)? < bs || &blk[0..4] != b"INDX" {
                    continue;
                }
                let usa_off = le16(&blk, 0x04) as usize;
                let usa_count = le16(&blk, 0x06) as usize;
                if apply_usa_fixup(&mut blk, usa_off, usa_count).is_err() {
                    continue;
                }
                let ih_off = 24;
                let entries_off = le32(&blk, ih_off) as usize;
                let total_size = le32(&blk, ih_off + 4) as usize;
                let end = ih_off + total_size;
                if end + new_entry.len() <= bs {
                    let insert_at = end - 16; // before LAST_ENTRY
                    blk.copy_within(insert_at..end, insert_at + new_entry.len());
                    blk[insert_at..insert_at + new_entry.len()].copy_from_slice(&new_entry);
                    put_le32(&mut blk, ih_off + 4, (total_size + new_entry.len()) as u32);
                    put_le32(&mut blk, ih_off + 8, (bs - ih_off) as u32);
                    let _ = entries_off;
                    make_usa_fixup(&mut blk, usa_off, usa_count)?;
                    self.write_to_runs(&runs, bi * bs as u64, &blk)?;
                    return Ok(());
                }
            }
            // Allocate a new INDX block
            let need_c = (bs + self.cluster_bytes - 1) / self.cluster_bytes;
            let extra = self.alloc_clusters(need_c as u64)?;
            let new_off = total_bytes;
            runs.extend(extra);
            let mut blk = vec![0u8; bs];
            blk[0..4].copy_from_slice(b"INDX");
            let usa_off = 40usize;
            let usa_count = 1 + bs / 512;
            put_le16(&mut blk, 0x04, usa_off as u16);
            put_le16(&mut blk, 0x06, usa_count as u16);
            put_le64(&mut blk, 0x10, new_off / self.cluster_bytes as u64);
            let ih_off = 24;
            let entries_start = (usa_off + usa_count * 2 + 7) & !7;
            put_le32(&mut blk, ih_off, (entries_start - ih_off) as u32);
            let mut p = entries_start;
            blk[p..p + new_entry.len()].copy_from_slice(&new_entry);
            p += new_entry.len();
            put_le16(&mut blk, p + 8, 16);
            put_le16(&mut blk, p + 12, 0x0002);
            p += 16;
            put_le32(&mut blk, ih_off + 4, (p - ih_off) as u32);
            put_le32(&mut blk, ih_off + 8, (bs - ih_off) as u32);
            make_usa_fixup(&mut blk, usa_off, usa_count)?;
            self.write_to_runs(&runs, new_off, &blk)?;
            let new_ia = self.make_nonresident_attr(
                ATTR_INDEX_ALLOCATION,
                &[b'$' as u16, b'I' as u16, b'3' as u16, b'0' as u16],
                &runs,
                new_off + bs as u64,
            );
            attrs[pos] = new_ia;
            self.rebuild_mft_record(&mut dir_rec, &attrs)?;
            return self.write_mft_record(dir_mft, &mut dir_rec);
        }

        // Try inserting into resident $INDEX_ROOT
        let ir_pos = attrs
            .iter()
            .position(|a| le32(a, 0) == ATTR_INDEX_ROOT)
            .ok_or(Error::Invalid)?;
        let blen = le32(&attrs[ir_pos], 0x10) as usize;
        let boff = le16(&attrs[ir_pos], 0x14) as usize;
        let mut ir_body = attrs[ir_pos][boff..boff + blen].to_vec();
        let ih_off = 16;
        let total_size = le32(&ir_body, ih_off + 4) as usize;
        let insert_at = ih_off + total_size - 16;
        ir_body.splice(insert_at..insert_at, new_entry.iter().copied());
        put_le32(&mut ir_body, ih_off + 4, (total_size + new_entry.len()) as u32);
        put_le32(&mut ir_body, ih_off + 8, (total_size + new_entry.len()) as u32);

        let i30 = [b'$' as u16, b'I' as u16, b'3' as u16, b'0' as u16];
        let name_u16 = if attrs[ir_pos][9] == 4 { &i30[..] } else { &[] };
        attrs[ir_pos] = Self::make_resident_attr(ATTR_INDEX_ROOT, name_u16, &ir_body);
        if self.rebuild_mft_record(&mut dir_rec, &attrs).is_ok() {
            return self.write_mft_record(dir_mft, &mut dir_rec);
        }

        // $INDEX_ROOT overflowed: promote entries to a new $INDEX_ALLOCATION INDX block
        attrs = Self::parse_mft_attrs(&dir_rec);
        let bs = self.index_block_size;
        let need_c = (bs + self.cluster_bytes - 1) / self.cluster_bytes;
        let runs = self.alloc_clusters(need_c as u64)?;
        let mut blk = vec![0u8; bs];
        blk[0..4].copy_from_slice(b"INDX");
        let usa_off = 40usize;
        let usa_count = 1 + bs / 512;
        put_le16(&mut blk, 0x04, usa_off as u16);
        put_le16(&mut blk, 0x06, usa_count as u16);
        let blk_ih = 24;
        let entries_start = (usa_off + usa_count * 2 + 7) & !7;
        put_le32(&mut blk, blk_ih, (entries_start - blk_ih) as u32);
        let ir_entries = &ir_body[32..];
        let mut split_new = false;
        let copy_slice: Vec<u8> = if entries_start + ir_entries.len() <= bs {
            ir_entries.to_vec()
        } else {
            // Put existing entries (without new_entry) in block 0, then add new_entry via INDX path
            split_new = true;
            let orig_len = ir_entries.len() - new_entry.len();
            let mut v = Vec::with_capacity(orig_len);
            v.extend_from_slice(&ir_entries[..orig_len - 16]);
            v.extend_from_slice(&ir_entries[ir_entries.len() - 16..]);
            v
        };
        if entries_start + copy_slice.len() > bs {
            return Err(Error::NoSpace);
        }
        blk[entries_start..entries_start + copy_slice.len()].copy_from_slice(&copy_slice);
        put_le32(&mut blk, blk_ih + 4, (entries_start - blk_ih + copy_slice.len()) as u32);
        put_le32(&mut blk, blk_ih + 8, (bs - blk_ih) as u32);
        make_usa_fixup(&mut blk, usa_off, usa_count)?;
        self.write_to_runs(&runs, 0, &blk)?;

        let empty_ir = Self::make_empty_index_root(bs, self.cluster_bytes);
        attrs[ir_pos] = Self::make_resident_attr(ATTR_INDEX_ROOT, &i30, &empty_ir);
        attrs.push(self.make_nonresident_attr(ATTR_INDEX_ALLOCATION, &i30, &runs, bs as u64));
        self.rebuild_mft_record(&mut dir_rec, &attrs)?;
        self.write_mft_record(dir_mft, &mut dir_rec)?;
        if split_new {
            return self.add_dir_index_entry(dir_mft, mft_ref, fn_body);
        }
        Ok(())
    }

    fn remove_dir_index_entry(&mut self, dir_mft: u64, child_mft: u64) -> Result<(), Error> {
        let mut dir_rec = self.read_mft_record(dir_mft)?;
        let mut attrs = Self::parse_mft_attrs(&dir_rec);

        if let Some(ir_pos) = attrs.iter().position(|a| le32(a, 0) == ATTR_INDEX_ROOT) {
            let blen = le32(&attrs[ir_pos], 0x10) as usize;
            let boff = le16(&attrs[ir_pos], 0x14) as usize;
            let mut ir_body = attrs[ir_pos][boff..boff + blen].to_vec();
            let ih_off = 16;
            let entries_off = le32(&ir_body, ih_off) as usize;
            let total_size = le32(&ir_body, ih_off + 4) as usize;
            let mut p = ih_off + entries_off;
            let end = (ih_off + total_size).min(ir_body.len());
            while p + 16 <= end {
                let elen = le16(&ir_body, p + 8) as usize;
                let eflags = le16(&ir_body, p + 12);
                if elen < 16 || p + elen > end {
                    break;
                }
                if (eflags & 0x0002) != 0 {
                    break;
                }
                if (le64(&ir_body, p) & 0x0000_FFFF_FFFF_FFFF) == child_mft {
                    ir_body.drain(p..p + elen);
                    put_le32(&mut ir_body, ih_off + 4, (total_size - elen) as u32);
                    put_le32(&mut ir_body, ih_off + 8, (total_size - elen) as u32);
                    let i30 = [b'$' as u16, b'I' as u16, b'3' as u16, b'0' as u16];
                    let name_u16 = if attrs[ir_pos][9] == 4 { &i30[..] } else { &[] };
                    attrs[ir_pos] = Self::make_resident_attr(ATTR_INDEX_ROOT, name_u16, &ir_body);
                    self.rebuild_mft_record(&mut dir_rec, &attrs)?;
                    return self.write_mft_record(dir_mft, &mut dir_rec);
                }
                p += elen;
            }
        }

        if let Some(pos) = attrs.iter().position(|a| le32(a, 0) == ATTR_INDEX_ALLOCATION) {
            let roff = le16(&attrs[pos], 0x20) as usize;
            let runs = parse_data_runs(&attrs[pos][roff..])?;
            let total_bytes: u64 = runs.iter().map(|r| r.clusters).sum::<u64>() * self.cluster_bytes as u64;
            let bs = self.index_block_size;
            let n_blocks = total_bytes / bs as u64;
            for bi in 0..n_blocks {
                let mut blk = vec![0u8; bs];
                if self.read_from_runs(&runs, bi * bs as u64, &mut blk)? < bs || &blk[0..4] != b"INDX" {
                    continue;
                }
                let usa_off = le16(&blk, 0x04) as usize;
                let usa_count = le16(&blk, 0x06) as usize;
                if apply_usa_fixup(&mut blk, usa_off, usa_count).is_err() {
                    continue;
                }
                let ih_off = 24;
                let entries_off = le32(&blk, ih_off) as usize;
                let total_size = le32(&blk, ih_off + 4) as usize;
                let mut p = ih_off + entries_off;
                let end = (ih_off + total_size).min(bs);
                while p + 16 <= end {
                    let elen = le16(&blk, p + 8) as usize;
                    let eflags = le16(&blk, p + 12);
                    if elen < 16 || p + elen > end {
                        break;
                    }
                    if (eflags & 0x0002) != 0 {
                        break;
                    }
                    if (le64(&blk, p) & 0x0000_FFFF_FFFF_FFFF) == child_mft {
                        blk.copy_within(p + elen..end, p);
                        blk[end - elen..end].fill(0);
                        put_le32(&mut blk, ih_off + 4, (total_size - elen) as u32);
                        make_usa_fixup(&mut blk, usa_off, usa_count)?;
                        self.write_to_runs(&runs, bi * bs as u64, &blk)?;
                        return Ok(());
                    }
                    p += elen;
                }
            }
        }
        Err(Error::NotFound)
    }

    pub fn create(&mut self, dir_mft: u64, name: &str, is_dir: bool) -> Result<DirEntry, Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        if name.is_empty() || name == "." || name == ".." || name.contains('/') {
            return Err(Error::Invalid);
        }
        if self.lookup(dir_mft, name).is_ok() {
            return Err(Error::AlreadyExists);
        }
        let child_mft = self.alloc_mft_record()?;
        let mut rec = vec![0u8; self.mft_record_size];
        rec[0..4].copy_from_slice(b"FILE");
        let usa_off = 48usize;
        let usa_count = 1 + self.mft_record_size / 512;
        let first_attr = (usa_off + usa_count * 2 + 7) & !7;
        put_le16(&mut rec, 0x04, usa_off as u16);
        put_le16(&mut rec, 0x06, usa_count as u16);
        put_le16(&mut rec, 0x14, first_attr as u16);
        put_le16(&mut rec, 0x16, MFT_FLAG_IN_USE | if is_dir { MFT_FLAG_DIR } else { 0 });

        let si_body = vec![0u8; 48];
        let fn_body = Self::make_fn_body(dir_mft, name, 0, is_dir);
        let mut attrs = vec![
            Self::make_resident_attr(ATTR_STANDARD_INFO, &[], &si_body),
            Self::make_resident_attr(ATTR_FILE_NAME, &[], &fn_body),
        ];
        if is_dir {
            let i30 = [b'$' as u16, b'I' as u16, b'3' as u16, b'0' as u16];
            let ir = Self::make_empty_index_root(self.index_block_size, self.cluster_bytes);
            attrs.push(Self::make_resident_attr(ATTR_INDEX_ROOT, &i30, &ir));
        } else {
            attrs.push(Self::make_resident_attr(ATTR_DATA, &[], &[]));
        }
        self.rebuild_mft_record(&mut rec, &attrs)?;
        self.write_mft_record(child_mft, &mut rec)?;
        if let Err(e) = self.add_dir_index_entry(dir_mft, child_mft, &fn_body) {
            let _ = self.free_mft_record(child_mft);
            return Err(e);
        }

        Ok(DirEntry {
            mft_ref: child_mft,
            name: String::from(name),
            is_dir,
            size: 0,
            mtime: 0,
        })
    }

    pub fn remove(&mut self, dir_mft: u64, name: &str, expect_dir: bool) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let target = self.lookup(dir_mft, name)?;
        if expect_dir != target.is_dir {
            return Err(if expect_dir { Error::NotDir } else { Error::IsDir });
        }
        if expect_dir && !self.read_dir(target.mft_ref)?.is_empty() {
            return Err(Error::NotEmpty);
        }
        let rec = self.read_mft_record(target.mft_ref)?;
        for a in Self::parse_mft_attrs(&rec) {
            let ty = le32(&a, 0);
            if (ty == ATTR_DATA || ty == ATTR_INDEX_ALLOCATION) && a[8] != 0 {
                let roff = le16(&a, 0x20) as usize;
                if roff < a.len() {
                    if let Ok(runs) = parse_data_runs(&a[roff..]) {
                        let _ = self.free_runs(&runs);
                    }
                }
            }
        }
        self.remove_dir_index_entry(dir_mft, target.mft_ref)?;
        self.free_mft_record(target.mft_ref)
    }
}

fn write_mft_header_raw(rec: &mut [u8], flags: u16, first_attr: usize) {
    rec[0..4].copy_from_slice(b"FILE");
    put_le16(rec, 0x04, 48); // USA offset
    put_le16(rec, 0x06, 3); // 1 USN + 2 sectors (1024 bytes)
    put_le16(rec, 0x14, first_attr as u16);
    put_le16(rec, 0x16, flags);
}

fn write_resident_attr_raw(rec: &mut [u8], off: usize, ty: u32, body: &[u8]) -> usize {
    let hdr_len = 24;
    let total = (hdr_len + body.len() + 7) & !7;
    put_le32(rec, off, ty);
    put_le32(rec, off + 4, total as u32);
    rec[off + 8] = 0; // resident
    put_le32(rec, off + 0x10, body.len() as u32);
    put_le16(rec, off + 0x14, hdr_len as u16);
    rec[off + hdr_len..off + hdr_len + body.len()].copy_from_slice(body);
    off + total
}

fn write_nonresident_attr_raw(rec: &mut [u8], off: usize, lcn: u64, clusters: u64, data_size: u64) -> usize {
    let mut run = [0u8; 16];
    let mut rlen = 0usize;
    let cl_bytes = clusters.to_le_bytes();
    let cl_n = (8 - clusters.leading_zeros() as usize / 8).max(1);
    let lcn_bytes = (lcn as i64).to_le_bytes();
    let mut lcn_n = 1usize;
    for k in (1..=8).rev() {
        let sign = if lcn_bytes[k - 1] & 0x80 != 0 { 0xFF } else { 0x00 };
        if k == 1 || lcn_bytes[k - 1] != sign || (lcn_bytes[k - 2] & 0x80 != 0) != (sign != 0) {
            lcn_n = k;
            break;
        }
    }
    run[0] = ((lcn_n as u8) << 4) | (cl_n as u8);
    rlen += 1;
    run[rlen..rlen + cl_n].copy_from_slice(&cl_bytes[..cl_n]);
    rlen += cl_n;
    run[rlen..rlen + lcn_n].copy_from_slice(&lcn_bytes[..lcn_n]);
    rlen += lcn_n;
    run[rlen] = 0;
    rlen += 1;
    let total = (64 + rlen + 7) & !7;
    put_le32(rec, off, ATTR_DATA);
    put_le32(rec, off + 4, total as u32);
    rec[off + 8] = 1;
    put_le16(rec, off + 0x20, 64);
    put_le64(rec, off + 0x28, clusters * 1024); // allocated
    put_le64(rec, off + 0x30, data_size);
    rec[off + 64..off + 64 + rlen].copy_from_slice(&run[..rlen]);
    off + total
}

/// Formats `dev` as NTFS with an optional volume `label`.
pub fn format_ntfs<D: BlockDevice>(dev: &D, label: &str) -> Result<(), Error> {
    if dev.block_size() != 512 {
        return Err(Error::Invalid);
    }
    let total_sectors = dev.num_blocks();
    if total_sectors < 128 {
        return Err(Error::Invalid);
    }
    let spc: u64 = if total_sectors >= 4096 { 8 } else { 2 }; // 4 KiB or 1 KiB clusters
    let cluster_bytes = spc * 512;
    let total_clusters = total_sectors / spc;
    let mft_lcn = 4u64;
    let mft_records = 64u64.min((total_clusters / 4).max(16));
    let mft_bytes = mft_records * 1024;
    let mft_clusters = mft_bytes.div_ceil(cluster_bytes);
    let vol_bm_bytes = total_clusters.div_ceil(8);
    let vol_bm_clusters = vol_bm_bytes.div_ceil(cluster_bytes);
    let vol_bm_lcn = mft_lcn + mft_clusters;
    let used_end_lcn = vol_bm_lcn + vol_bm_clusters;
    if used_end_lcn >= total_clusters {
        return Err(Error::Invalid);
    }

    let mut bpb = [0u8; 512];
    bpb[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
    bpb[3..11].copy_from_slice(b"NTFS    ");
    put_le16(&mut bpb, 0x0B, 512);
    bpb[0x0D] = spc as u8;
    bpb[0x15] = 0xF8;
    put_le16(&mut bpb, 0x18, 63);
    put_le16(&mut bpb, 0x1A, 255);
    put_le64(&mut bpb, 0x28, total_sectors);
    put_le64(&mut bpb, 0x30, mft_lcn);
    put_le64(&mut bpb, 0x38, vol_bm_lcn);
    bpb[0x40] = (-10i8) as u8; // 1024 bytes per MFT record
    bpb[0x44] = 1;
    put_le64(&mut bpb, 0x48, 0x4D41_584E_5446_5331);
    bpb[510] = 0x55;
    bpb[511] = 0xAA;
    dev.write_block(0, &bpb)?;

    let zero = [0u8; 512];
    for s in 0..(mft_clusters * spc) {
        dev.write_block(mft_lcn * spc + s, &zero)?;
    }

    let write_mft = |idx: u64, rec: &mut [u8; 1024]| -> Result<(), Error> {
        make_usa_fixup(rec, 48, 3)?;
        let s = mft_lcn * spc + idx * 2;
        dev.write_block(s, &rec[..512])?;
        dev.write_block(s + 1, &rec[512..1024])
    };

    // MFT #0: $MFT
    let mut mft0 = [0u8; 1024];
    write_mft_header_raw(&mut mft0, MFT_FLAG_IN_USE, 56);
    let mut off0 = write_nonresident_attr_raw(&mut mft0, 56, mft_lcn, mft_clusters, mft_bytes);
    put_le64(&mut mft0, 56 + 0x28, mft_clusters * cluster_bytes);
    let mft_bm_len = (mft_records.div_ceil(8) as usize).max(8);
    let mut mft_bm = vec![0u8; mft_bm_len];
    mft_bm[0] = 0xFF;
    mft_bm[1] = 0xFF; // 0..15 reserved
    off0 = write_resident_attr_raw(&mut mft0, off0, ATTR_BITMAP, &mft_bm);
    put_le32(&mut mft0, off0, ATTR_END);
    write_mft(0, &mut mft0)?;

    // MFT #3: $Volume
    let mut mft3 = [0u8; 1024];
    write_mft_header_raw(&mut mft3, MFT_FLAG_IN_USE, 56);
    let label_utf16: Vec<u8> = label
        .trim()
        .encode_utf16()
        .take(64)
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let off3 = if !label_utf16.is_empty() {
        write_resident_attr_raw(&mut mft3, 56, ATTR_VOLUME_NAME, &label_utf16)
    } else {
        56
    };
    put_le32(&mut mft3, off3, ATTR_END);
    write_mft(3, &mut mft3)?;

    // MFT #5: Root directory `.`
    let mut mft5 = [0u8; 1024];
    write_mft_header_raw(&mut mft5, MFT_FLAG_IN_USE | MFT_FLAG_DIR, 56);
    let ir = Ntfs::<D>::make_empty_index_root(1024, cluster_bytes as usize);
    let off5 = write_resident_attr_raw(&mut mft5, 56, ATTR_INDEX_ROOT, &ir);
    put_le32(&mut mft5, off5, ATTR_END);
    write_mft(5, &mut mft5)?;

    // MFT #6: $Bitmap (non-resident at vol_bm_lcn)
    let mut mft6 = [0u8; 1024];
    write_mft_header_raw(&mut mft6, MFT_FLAG_IN_USE, 56);
    let off6 = write_nonresident_attr_raw(&mut mft6, 56, vol_bm_lcn, vol_bm_clusters, vol_bm_bytes);
    put_le64(&mut mft6, 56 + 0x28, vol_bm_clusters * cluster_bytes);
    put_le32(&mut mft6, off6, ATTR_END);
    write_mft(6, &mut mft6)?;

    // Write volume bitmap sectors
    let mut remaining_used = used_end_lcn as usize;
    for s in 0..(vol_bm_clusters * spc) {
        let mut sec = [0u8; 512];
        if remaining_used > 0 {
            let bits_here = remaining_used.min(512 * 8);
            for b in 0..bits_here {
                sec[b / 8] |= 1 << (b % 8);
            }
            remaining_used -= bits_here;
        }
        dev.write_block(vol_bm_lcn * spc + s, &sec)?;
    }

    dev.flush()
}

impl<D: BlockDevice> Ntfs<D> {
    /// Updates the `$VOLUME_NAME` attribute in MFT record #3 (`$Volume`).
    pub fn set_label(&mut self, label: &str) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::ReadOnly);
        }
        let mut rec = vec![0u8; self.mft_record_size];
        write_mft_header_raw(&mut rec, MFT_FLAG_IN_USE, 56);
        let label_utf16: Vec<u8> = label
            .trim()
            .encode_utf16()
            .take(64)
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let off = if !label_utf16.is_empty() {
            write_resident_attr_raw(&mut rec, 56, ATTR_VOLUME_NAME, &label_utf16)
        } else {
            56
        };
        put_le32(&mut rec, off, ATTR_END);
        self.write_mft_record(3, &mut rec)?;
        self.volume_label = String::from(label.trim());
        self.dev.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::RefCell;

    struct MemDev {
        blocks: RefCell<Vec<[u8; 512]>>,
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

    fn make_usa(rec: &mut [u8], usa_off: usize, usn: u16) {
        let sectors = rec.len() / 512;
        put_le16(rec, usa_off, usn);
        for i in 0..sectors {
            let end = (i + 1) * 512;
            put_le16(rec, usa_off + 2 + i * 2, le16(rec, end - 2));
            put_le16(rec, end - 2, usn);
        }
    }

    fn write_mft_header(rec: &mut [u8], flags: u16, first_attr: usize) {
        rec[0..4].copy_from_slice(b"FILE");
        put_le16(rec, 0x04, 48); // USA offset
        put_le16(rec, 0x06, 3); // 1 USN + 2 sectors (1024 bytes)
        put_le16(rec, 0x14, first_attr as u16);
        put_le16(rec, 0x16, flags);
    }

    fn write_resident_attr(rec: &mut [u8], off: usize, ty: u32, body: &[u8]) -> usize {
        let hdr_len = 24;
        let total = (hdr_len + body.len() + 7) & !7;
        put_le32(rec, off, ty);
        put_le32(rec, off + 4, total as u32);
        rec[off + 8] = 0; // resident
        put_le32(rec, off + 0x10, body.len() as u32);
        put_le16(rec, off + 0x14, hdr_len as u16);
        rec[off + hdr_len..off + hdr_len + body.len()].copy_from_slice(body);
        off + total
    }

    fn build_fn_body(parent: u64, name: &str, size: u64, is_dir: bool) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let mut b = vec![0u8; 0x42 + units.len() * 2];
        put_le64(&mut b, 0, parent);
        put_le64(&mut b, 0x30, size);
        put_le32(&mut b, 0x38, if is_dir { FILE_ATTR_INDEX_VIEW } else { 0 });
        b[0x40] = units.len() as u8;
        b[0x41] = 1; // Win32
        for (i, &u) in units.iter().enumerate() {
            put_le16(&mut b, 0x42 + i * 2, u);
        }
        b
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
    fn ntfs_read_root_resident_and_nonresident() {
        // 512 bytes/sector, 2 sectors/cluster (1024 bytes/cluster)
        let mut blocks = vec![[0u8; 512]; 128];
        let bpb = &mut blocks[0];
        bpb[3..11].copy_from_slice(b"NTFS    ");
        put_le16(bpb, 0x0B, 512);
        bpb[0x0D] = 2; // 2 sectors/cluster = 1024 bytes
        put_le64(bpb, 0x28, 128);
        put_le64(bpb, 0x30, 4); // MFT at LCN 4 (sector 8)
        bpb[0x40] = (-10i8) as u8; // 1024 bytes per MFT record
        bpb[0x44] = 1; // 1 cluster per INDX block (1024 bytes)
        bpb[510] = 0x55;
        bpb[511] = 0xAA;

        // Helper to write a 1024-byte MFT record at MFT index `idx` (starting at LCN 4 = sector 8)
        let write_mft = |blocks: &mut Vec<[u8; 512]>, idx: usize, rec: &mut [u8; 1024]| {
            make_usa(rec, 48, 0x1234);
            let s = 8 + idx * 2;
            blocks[s].copy_from_slice(&rec[..512]);
            blocks[s + 1].copy_from_slice(&rec[512..1024]);
        };

        // MFT #0: $MFT (non-resident $DATA covering LCN 4, 24 clusters)
        let mut mft0 = [0u8; 1024];
        write_mft_header(&mut mft0, MFT_FLAG_IN_USE, 56);
        let mut off = 56;
        // Non-resident $DATA: run = 0x11, 24 clusters, LCN 4
        put_le32(&mut mft0, off, ATTR_DATA);
        put_le32(&mut mft0, off + 4, 72);
        mft0[off + 8] = 1;
        put_le16(&mut mft0, off + 0x20, 64);
        put_le64(&mut mft0, off + 0x30, 24 * 1024);
        mft0[off + 64] = 0x11;
        mft0[off + 65] = 24;
        mft0[off + 66] = 4;
        mft0[off + 67] = 0;
        off += 72;
        put_le32(&mut mft0, off, ATTR_END);
        write_mft(&mut blocks, 0, &mut mft0);

        // MFT #3: $Volume
        let mut mft3 = [0u8; 1024];
        write_mft_header(&mut mft3, MFT_FLAG_IN_USE, 56);
        let label_utf16: Vec<u8> = "MaxNTFS"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let off3 = write_resident_attr(&mut mft3, 56, ATTR_VOLUME_NAME, &label_utf16);
        put_le32(&mut mft3, off3, ATTR_END);
        write_mft(&mut blocks, 3, &mut mft3);

        // MFT #16: "hola.txt" (resident)
        let mut mft16 = [0u8; 1024];
        write_mft_header(&mut mft16, MFT_FLAG_IN_USE, 56);
        let payload_res = b"Contenido residente NTFS";
        let fn16 = build_fn_body(5, "hola.txt", payload_res.len() as u64, false);
        let mut off16 = write_resident_attr(&mut mft16, 56, ATTR_FILE_NAME, &fn16);
        off16 = write_resident_attr(&mut mft16, off16, ATTR_DATA, payload_res);
        put_le32(&mut mft16, off16, ATTR_END);
        write_mft(&mut blocks, 16, &mut mft16);

        // MFT #17: "grande.bin" (non-resident at LCN 30, 2 clusters)
        let payload_nonres = vec![0x5Au8; 1500];
        blocks[30 * 2].copy_from_slice(&payload_nonres[..512]);
        blocks[30 * 2 + 1].copy_from_slice(&payload_nonres[512..1024]);
        blocks[31 * 2][..476].copy_from_slice(&payload_nonres[1024..1500]);

        let mut mft17 = [0u8; 1024];
        write_mft_header(&mut mft17, MFT_FLAG_IN_USE, 56);
        let fn17 = build_fn_body(5, "grande.bin", payload_nonres.len() as u64, false);
        let off17 = write_resident_attr(&mut mft17, 56, ATTR_FILE_NAME, &fn17);
        put_le32(&mut mft17, off17, ATTR_DATA);
        put_le32(&mut mft17, off17 + 4, 72);
        mft17[off17 + 8] = 1;
        put_le16(&mut mft17, off17 + 0x20, 64);
        put_le64(&mut mft17, off17 + 0x30, payload_nonres.len() as u64);
        mft17[off17 + 64] = 0x11;
        mft17[off17 + 65] = 2;
        mft17[off17 + 66] = 30;
        mft17[off17 + 67] = 0;
        put_le32(&mut mft17, off17 + 72, ATTR_END);
        write_mft(&mut blocks, 17, &mut mft17);

        // MFT #5: Root directory with $INDEX_ROOT containing MFT #16 and MFT #17
        let make_idx_entry = |mft_ref: u64, fn_body: &[u8]| -> Vec<u8> {
            let elen = (16 + fn_body.len() + 7) & !7;
            let mut e = vec![0u8; elen];
            put_le64(&mut e, 0, mft_ref);
            put_le16(&mut e, 8, elen as u16);
            put_le16(&mut e, 10, fn_body.len() as u16);
            e[16..16 + fn_body.len()].copy_from_slice(fn_body);
            e
        };
        let e16 = make_idx_entry(16, &fn16);
        let e17 = make_idx_entry(17, &fn17);
        let mut last_e = vec![0u8; 16];
        put_le16(&mut last_e, 8, 16);
        put_le16(&mut last_e, 12, 0x0002); // LAST_ENTRY

        let ih_total = 16 + e16.len() + e17.len() + last_e.len();
        let mut ir_body = vec![0u8; 16 + ih_total];
        put_le32(&mut ir_body, 0, ATTR_FILE_NAME);
        put_le32(&mut ir_body, 8, 1024);
        ir_body[12] = 1;
        // INDEX_HEADER at offset 16
        put_le32(&mut ir_body, 16, 16);
        put_le32(&mut ir_body, 20, ih_total as u32);
        let mut p = 32;
        ir_body[p..p + e16.len()].copy_from_slice(&e16);
        p += e16.len();
        ir_body[p..p + e17.len()].copy_from_slice(&e17);
        p += e17.len();
        ir_body[p..p + last_e.len()].copy_from_slice(&last_e);

        let mut mft5 = [0u8; 1024];
        write_mft_header(&mut mft5, MFT_FLAG_IN_USE | MFT_FLAG_DIR, 56);
        let off5 = write_resident_attr(&mut mft5, 56, ATTR_INDEX_ROOT, &ir_body);
        put_le32(&mut mft5, off5, ATTR_END);
        write_mft(&mut blocks, 5, &mut mft5);

        let fs = Ntfs::mount(MemDev { blocks: RefCell::new(blocks) }, true).unwrap();
        assert_eq!(fs.volume_label, "MaxNTFS");
        assert!(!fs.dirty);

        let root = fs.read_dir(fs.root_mft()).unwrap();
        assert_eq!(root.len(), 2);

        let l1 = fs.lookup(fs.root_mft(), "HOLA.TXT").unwrap();
        assert_eq!(l1.size, payload_res.len() as u64);
        let mut buf1 = vec![0u8; l1.size as usize];
        assert_eq!(fs.read_file(l1.mft_ref, 0, &mut buf1).unwrap(), payload_res.len());
        assert_eq!(&buf1, payload_res);

        let l2 = fs.lookup(fs.root_mft(), "grande.bin").unwrap();
        assert_eq!(l2.size, payload_nonres.len() as u64);
        let mut buf2 = vec![0u8; l2.size as usize];
        assert_eq!(fs.read_file(l2.mft_ref, 0, &mut buf2).unwrap(), payload_nonres.len());
        assert_eq!(buf2, payload_nonres);
    }

    #[test]
    fn ntfs_create_write_read_truncate_remove() {
        let mut blocks = vec![[0u8; 512]; 256];
        let bpb = &mut blocks[0];
        bpb[3..11].copy_from_slice(b"NTFS    ");
        put_le16(bpb, 0x0B, 512);
        bpb[0x0D] = 2; // 1024 bytes/cluster
        put_le64(bpb, 0x28, 256);
        put_le64(bpb, 0x30, 4); // MFT at LCN 4
        bpb[0x40] = (-10i8) as u8;
        bpb[0x44] = 1;
        bpb[510] = 0x55;
        bpb[511] = 0xAA;

        let write_mft = |blocks: &mut Vec<[u8; 512]>, idx: usize, rec: &mut [u8; 1024]| {
            make_usa(rec, 48, 1);
            let s = 8 + idx * 2;
            blocks[s].copy_from_slice(&rec[..512]);
            blocks[s + 1].copy_from_slice(&rec[512..1024]);
        };

        // MFT #0: $MFT (48 clusters at LCN 4) + $BITMAP (resident, 8 bytes)
        let mut mft0 = [0u8; 1024];
        write_mft_header(&mut mft0, MFT_FLAG_IN_USE, 56);
        let mut off = 56;
        put_le32(&mut mft0, off, ATTR_DATA);
        put_le32(&mut mft0, off + 4, 72);
        mft0[off + 8] = 1;
        put_le16(&mut mft0, off + 0x20, 64);
        put_le64(&mut mft0, off + 0x30, 48 * 1024);
        mft0[off + 64] = 0x11;
        mft0[off + 65] = 48;
        mft0[off + 66] = 4;
        off += 72;
        let mut mft_bm = [0u8; 8];
        mft_bm[0] = 0xFF;
        mft_bm[1] = 0xFF; // 0..15 reserved
        off = write_resident_attr(&mut mft0, off, ATTR_BITMAP, &mft_bm);
        put_le32(&mut mft0, off, ATTR_END);
        write_mft(&mut blocks, 0, &mut mft0);

        // MFT #6: $Bitmap (resident, 32 bytes = 256 clusters)
        let mut vol_bm = [0u8; 32];
        for c in 0..52 {
            vol_bm[c / 8] |= 1 << (c % 8); // 0..51 used (boot + MFT)
        }
        let mut mft6 = [0u8; 1024];
        write_mft_header(&mut mft6, MFT_FLAG_IN_USE, 56);
        let off6 = write_resident_attr(&mut mft6, 56, ATTR_DATA, &vol_bm);
        put_le32(&mut mft6, off6, ATTR_END);
        write_mft(&mut blocks, 6, &mut mft6);

        // MFT #5: Root directory
        let mut mft5 = [0u8; 1024];
        write_mft_header(&mut mft5, MFT_FLAG_IN_USE | MFT_FLAG_DIR, 56);
        let ir = Ntfs::<MemDev>::make_empty_index_root(1024, 1024);
        let off5 = write_resident_attr(&mut mft5, 56, ATTR_INDEX_ROOT, &ir);
        put_le32(&mut mft5, off5, ATTR_END);
        write_mft(&mut blocks, 5, &mut mft5);

        let mut fs = Ntfs::mount(MemDev { blocks: RefCell::new(blocks) }, false).unwrap();
        assert!(!fs.read_only);
        assert_eq!(fs.free_clusters().unwrap(), 76);

        // 1. Create subdirectory + resident file
        let dir = fs.create(fs.root_mft(), "Notas", true).unwrap();
        let f1 = fs.create(dir.mft_ref, "saludo.txt", false).unwrap();
        let msg = b"Hola NTFS desde MaxOS!";
        assert_eq!(fs.write_file(f1.mft_ref, 0, msg).unwrap(), msg.len());
        let mut out1 = vec![0u8; msg.len()];
        assert_eq!(fs.read_file(f1.mft_ref, 0, &mut out1).unwrap(), msg.len());
        assert_eq!(&out1, msg);

        // 2. Promote to non-resident & truncate
        let big = vec![0xABu8; 2500];
        assert_eq!(fs.write_file(f1.mft_ref, 0, &big).unwrap(), big.len());
        let st = fs.lookup(dir.mft_ref, "SALUDO.TXT").unwrap();
        assert_eq!(st.size, 2500);
        let mut out2 = vec![0u8; 2500];
        assert_eq!(fs.read_file(f1.mft_ref, 0, &mut out2).unwrap(), 2500);
        assert_eq!(out2, big);

        fs.truncate(f1.mft_ref, 100).unwrap();
        assert_eq!(fs.lookup(dir.mft_ref, "saludo.txt").unwrap().size, 100);

        // 3. Overflow $INDEX_ROOT -> $INDEX_ALLOCATION INDX blocks
        for i in 0..12 {
            let name = alloc::format!("archivo_largo_de_prueba_{:02}.txt", i);
            fs.create(dir.mft_ref, &name, false).unwrap();
        }
        let entries = fs.read_dir(dir.mft_ref).unwrap();
        assert_eq!(entries.len(), 13);

        // 4. Remove everything cleanly
        fs.remove(dir.mft_ref, "saludo.txt", false).unwrap();
        for i in 0..12 {
            let name = alloc::format!("archivo_largo_de_prueba_{:02}.txt", i);
            fs.remove(dir.mft_ref, &name, false).unwrap();
        }
        assert!(fs.read_dir(dir.mft_ref).unwrap().is_empty());
        fs.remove(fs.root_mft(), "Notas", true).unwrap();
        assert!(fs.read_dir(fs.root_mft()).unwrap().is_empty());
        assert_eq!(fs.free_clusters().unwrap(), 76);
    }

    #[test]
    fn ntfs_format_mount_and_set_label() {
        let dev = MemDev {
            blocks: RefCell::new(vec![[0u8; 512]; 512]),
        };
        format_ntfs(&dev, "USB-NTFS").unwrap();
        let mut fs = Ntfs::mount(dev, false).unwrap();
        assert_eq!(fs.volume_label, "USB-NTFS");
        assert!(!fs.read_only);
        let f = fs.create(fs.root_mft(), "nota.txt", false).unwrap();
        fs.write_file(f.mft_ref, 0, b"ntfs format ok").unwrap();
        let got = fs.lookup(fs.root_mft(), "nota.txt").unwrap();
        let mut out = [0u8; 14];
        assert_eq!(fs.read_file(got.mft_ref, 0, &mut out).unwrap(), 14);
        assert_eq!(&out, b"ntfs format ok");
        fs.set_label("MaxNTFS2").unwrap();
        assert_eq!(fs.volume_label, "MaxNTFS2");
    }
}
