//! Pure `no_std` NTFS filesystem (read-only: BPB, MFT, USA fixups, $INDEX_ROOT/$INDEX_ALLOCATION, resident & data-run $DATA).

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
    IsDir,
    NotDir,
    ReadOnly,
}

pub trait BlockDevice {
    fn block_size(&self) -> usize;
    fn num_blocks(&self) -> u64;
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error>;
}

const ATTR_FILE_NAME: u32 = 0x30;
const ATTR_VOLUME_NAME: u32 = 0x60;
const ATTR_VOLUME_INFO: u32 = 0x70;
const ATTR_DATA: u32 = 0x80;
const ATTR_INDEX_ROOT: u32 = 0x90;
const ATTR_INDEX_ALLOCATION: u32 = 0xA0;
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
    pub fn mount(dev: D) -> Result<Self, Error> {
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
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemDev {
        blocks: Vec<[u8; 512]>,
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
            self.blocks.len() as u64
        }
        fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error> {
            buf.copy_from_slice(&self.blocks[lba as usize]);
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

        let fs = Ntfs::mount(MemDev { blocks }).unwrap();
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
}
