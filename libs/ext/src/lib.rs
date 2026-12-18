//! Pure `no_std` ext2/ext3/ext4 read-only filesystem (superblock, block groups,
//! direct/indirect blocks, and ext4 extents).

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
    IsDir,
    NotDir,
    Unsupported,
}

pub trait BlockDevice {
    fn block_size(&self) -> usize;
    fn num_blocks(&self) -> u64;
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), Error>;
}

const EXT_MAGIC: u16 = 0xEF53;
const EXT4_EXTENTS_FL: u32 = 0x0008_0000;
const EXT4_EH_MAGIC: u16 = 0xF30A;
const INCOMPAT_64BIT: u32 = 0x0080;
const INCOMPAT_RECOVER: u32 = 0x0004;

pub const ROOT_INO: u32 = 2;

const S_IFMT: u16 = 0xF000;
const S_IFDIR: u16 = 0x4000;
const S_IFREG: u16 = 0x8000;

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

#[derive(Clone, Debug)]
pub struct Inode {
    pub ino: u32,
    pub mode: u16,
    pub size: u64,
    pub mtime: u64,
    pub flags: u32,
    pub blocks: [u8; 60],
}

impl Inode {
    pub fn is_dir(&self) -> bool {
        (self.mode & S_IFMT) == S_IFDIR
    }
    pub fn is_file(&self) -> bool {
        (self.mode & S_IFMT) == S_IFREG
    }
}

#[derive(Clone, Debug)]
pub struct DirEntry {
    pub ino: u32,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime: u64,
}

pub struct ExtFs<D: BlockDevice> {
    dev: D,
    pub block_size: usize,
    pub total_blocks: u64,
    pub free_blocks: u64,
    pub blocks_per_group: u32,
    pub inodes_per_group: u32,
    pub first_data_block: u32,
    pub inode_size: usize,
    pub desc_size: usize,
    pub feature_incompat: u32,
    pub volume_label: String,
    pub read_only: bool,
}

impl<D: BlockDevice> ExtFs<D> {
    pub fn mount(dev: D) -> Result<Self, Error> {
        if dev.block_size() != 512 || dev.num_blocks() < 4 {
            return Err(Error::Invalid);
        }
        // Superblock lives at byte offset 1024 (sectors 2 and 3).
        let mut sb = [0u8; 1024];
        dev.read_block(2, &mut sb[..512])?;
        dev.read_block(3, &mut sb[512..1024])?;
        if le16(&sb, 0x38) != EXT_MAGIC {
            return Err(Error::Invalid);
        }
        let log_bs = le32(&sb, 0x18);
        if log_bs > 6 {
            return Err(Error::Invalid);
        }
        let block_size = 1024usize << log_bs;
        let rev = le32(&sb, 0x4C);
        let inode_size = if rev == 0 {
            128
        } else {
            (le16(&sb, 0x58) as usize).max(128)
        };
        let feature_incompat = le32(&sb, 0x60);
        let is_64 = (feature_incompat & INCOMPAT_64BIT) != 0;
        let desc_size = if is_64 {
            (le16(&sb, 0xFE) as usize).max(64)
        } else {
            32
        };
        let mut total_blocks = le32(&sb, 0x04) as u64;
        let mut free_blocks = le32(&sb, 0x0C) as u64;
        if is_64 {
            total_blocks |= (le32(&sb, 0x150) as u64) << 32;
            free_blocks |= (le32(&sb, 0x158) as u64) << 32;
        }
        let blocks_per_group = le32(&sb, 0x20);
        let inodes_per_group = le32(&sb, 0x28);
        if blocks_per_group == 0 || inodes_per_group == 0 {
            return Err(Error::Invalid);
        }
        let first_data_block = le32(&sb, 0x14);
        let lbl_bytes = &sb[0x78..0x88];
        let lbl_len = lbl_bytes.iter().position(|&c| c == 0).unwrap_or(lbl_bytes.len());
        let volume_label = String::from(core::str::from_utf8(&lbl_bytes[..lbl_len]).unwrap_or(""));
        let _dirty = (feature_incompat & INCOMPAT_RECOVER) != 0;

        Ok(Self {
            dev,
            block_size,
            total_blocks,
            free_blocks,
            blocks_per_group,
            inodes_per_group,
            first_data_block,
            inode_size,
            desc_size,
            feature_incompat,
            volume_label,
            read_only: true,
        })
    }

    fn read_fs_block(&self, blk: u64) -> Result<Vec<u8>, Error> {
        let spb = (self.block_size / 512) as u64;
        let mut out = vec![0u8; self.block_size];
        for s in 0..spb {
            let off = (s as usize) * 512;
            self.dev.read_block(blk * spb + s, &mut out[off..off + 512])?;
        }
        Ok(out)
    }

    fn group_inode_table(&self, group: u32) -> Result<u64, Error> {
        let gdt_start = (self.first_data_block as u64) + 1;
        let byte_off = (group as usize) * self.desc_size;
        let blk = gdt_start + (byte_off / self.block_size) as u64;
        let off = byte_off % self.block_size;
        let data = self.read_fs_block(blk)?;
        let lo = le32(&data, off + 8) as u64;
        let hi = if self.desc_size >= 64 && (self.feature_incompat & INCOMPAT_64BIT) != 0 {
            le32(&data, off + 40) as u64
        } else {
            0
        };
        Ok(lo | (hi << 32))
    }

    pub fn read_inode(&self, ino: u32) -> Result<Inode, Error> {
        if ino == 0 {
            return Err(Error::Invalid);
        }
        let idx = ino - 1;
        let group = idx / self.inodes_per_group;
        let local = idx % self.inodes_per_group;
        let table_blk = self.group_inode_table(group)?;
        let byte_off = (local as usize) * self.inode_size;
        let blk = table_blk + (byte_off / self.block_size) as u64;
        let off = byte_off % self.block_size;
        let data = self.read_fs_block(blk)?;
        let raw = &data[off..off + self.inode_size];
        let mode = le16(raw, 0x00);
        let size_lo = le32(raw, 0x04) as u64;
        let mtime = le32(raw, 0x10) as u64;
        let flags = le32(raw, 0x20);
        let mut blocks = [0u8; 60];
        blocks.copy_from_slice(&raw[0x28..0x64]);
        let size = if (mode & S_IFMT) == S_IFREG {
            size_lo | ((le32(raw, 0x6C) as u64) << 32)
        } else {
            size_lo
        };
        Ok(Inode {
            ino,
            mode,
            size,
            mtime,
            flags,
            blocks,
        })
    }

    fn extent_lookup(&self, node: &[u8], logical: u32) -> Result<Option<u64>, Error> {
        if node.len() < 12 || le16(node, 0) != EXT4_EH_MAGIC {
            return Err(Error::Invalid);
        }
        let entries = le16(node, 2) as usize;
        let depth = le16(node, 6);
        if depth == 0 {
            for i in 0..entries {
                let off = 12 + i * 12;
                if off + 12 > node.len() {
                    break;
                }
                let ee_block = le32(node, off);
                let ee_len = (le16(node, off + 4) & 0x7FFF) as u32;
                let ee_start = (le32(node, off + 8) as u64) | ((le16(node, off + 6) as u64) << 32);
                if logical >= ee_block && logical < ee_block + ee_len {
                    return Ok(Some(ee_start + (logical - ee_block) as u64));
                }
            }
            return Ok(None);
        }
        let mut chosen: Option<u64> = None;
        for i in 0..entries {
            let off = 12 + i * 12;
            if off + 12 > node.len() {
                break;
            }
            let ei_block = le32(node, off);
            if ei_block <= logical {
                let leaf = (le32(node, off + 4) as u64) | ((le16(node, off + 8) as u64) << 32);
                chosen = Some(leaf);
            } else {
                break;
            }
        }
        match chosen {
            Some(blk) => {
                let next = self.read_fs_block(blk)?;
                self.extent_lookup(&next, logical)
            }
            None => Ok(None),
        }
    }

    fn map_block(&self, inode: &Inode, logical: u32) -> Result<Option<u64>, Error> {
        if (inode.flags & EXT4_EXTENTS_FL) != 0 {
            return self.extent_lookup(&inode.blocks, logical);
        }
        let ptrs_per_blk = (self.block_size / 4) as u32;
        if logical < 12 {
            let b = le32(&inode.blocks, (logical as usize) * 4);
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        let mut l = logical - 12;
        if l < ptrs_per_blk {
            let ind = le32(&inode.blocks, 12 * 4);
            if ind == 0 {
                return Ok(None);
            }
            let data = self.read_fs_block(ind as u64)?;
            let b = le32(&data, (l as usize) * 4);
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        l -= ptrs_per_blk;
        let dind_cap = ptrs_per_blk * ptrs_per_blk;
        if l < dind_cap {
            let dind = le32(&inode.blocks, 13 * 4);
            if dind == 0 {
                return Ok(None);
            }
            let ddata = self.read_fs_block(dind as u64)?;
            let ind = le32(&ddata, ((l / ptrs_per_blk) as usize) * 4);
            if ind == 0 {
                return Ok(None);
            }
            let idata = self.read_fs_block(ind as u64)?;
            let b = le32(&idata, ((l % ptrs_per_blk) as usize) * 4);
            return Ok(if b == 0 { None } else { Some(b as u64) });
        }
        Ok(None)
    }

    pub fn read_file(&self, ino: u32, offset: u64, out: &mut [u8]) -> Result<usize, Error> {
        let inode = self.read_inode(ino)?;
        if inode.is_dir() {
            return Err(Error::IsDir);
        }
        if offset >= inode.size || out.is_empty() {
            return Ok(0);
        }
        let avail = (inode.size - offset).min(out.len() as u64) as usize;
        let mut done = 0usize;
        while done < avail {
            let pos = offset + done as u64;
            let lblk = (pos / self.block_size as u64) as u32;
            let boff = (pos % self.block_size as u64) as usize;
            let chunk = (self.block_size - boff).min(avail - done);
            match self.map_block(&inode, lblk)? {
                Some(pblk) => {
                    let data = self.read_fs_block(pblk)?;
                    out[done..done + chunk].copy_from_slice(&data[boff..boff + chunk]);
                }
                None => out[done..done + chunk].fill(0),
            }
            done += chunk;
        }
        Ok(done)
    }

    pub fn read_dir(&self, dir_ino: u32) -> Result<Vec<DirEntry>, Error> {
        let inode = self.read_inode(dir_ino)?;
        if !inode.is_dir() {
            return Err(Error::NotDir);
        }
        let nblks = inode.size.div_ceil(self.block_size as u64) as u32;
        let mut entries = Vec::new();
        for lblk in 0..nblks {
            let Some(pblk) = self.map_block(&inode, lblk)? else {
                continue;
            };
            let data = self.read_fs_block(pblk)?;
            let mut off = 0usize;
            while off + 8 <= self.block_size {
                let ino = le32(&data, off);
                let rec_len = le16(&data, off + 4) as usize;
                let name_len = data[off + 6] as usize;
                if rec_len < 8 || off + rec_len > self.block_size {
                    break;
                }
                if ino != 0 && name_len > 0 && off + 8 + name_len <= off + rec_len {
                    if let Ok(name) = core::str::from_utf8(&data[off + 8..off + 8 + name_len])
                        && name != "."
                        && name != ".."
                    {
                        if let Ok(child) = self.read_inode(ino) {
                            entries.push(DirEntry {
                                ino,
                                name: String::from(name),
                                is_dir: child.is_dir(),
                                size: child.size,
                                mtime: child.mtime,
                            });
                        }
                    }
                }
                off += rec_len;
            }
        }
        Ok(entries)
    }

    pub fn lookup(&self, dir_ino: u32, name: &str) -> Result<DirEntry, Error> {
        for e in self.read_dir(dir_ino)? {
            if e.name == name {
                return Ok(e);
            }
        }
        Err(Error::NotFound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemDev {
        blocks: Vec<[u8; 512]>,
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

    fn put16(b: &mut [u8], o: usize, v: u16) {
        b[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }
    fn put32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn ext2_and_ext4_extent_read_dir_and_file() {
        // 1024-byte blocks (log_bs = 0), 64 blocks = 128 sectors
        let mut blocks = vec![[0u8; 512]; 128];
        // Superblock at byte 1024 (sectors 2..4)
        let mut sb = [0u8; 1024];
        put32(&mut sb, 0x00, 16); // inodes_count
        put32(&mut sb, 0x04, 64); // blocks_count
        put32(&mut sb, 0x0C, 40); // free_blocks
        put32(&mut sb, 0x14, 1); // first_data_block
        put32(&mut sb, 0x18, 0); // 1024-byte blocks
        put32(&mut sb, 0x20, 64); // blocks_per_group
        put32(&mut sb, 0x28, 16); // inodes_per_group
        put16(&mut sb, 0x38, EXT_MAGIC);
        put32(&mut sb, 0x4C, 1); // rev 1
        put16(&mut sb, 0x58, 128); // inode_size
        sb[0x78..0x80].copy_from_slice(b"MaxLinux");
        blocks[2].copy_from_slice(&sb[..512]);
        blocks[3].copy_from_slice(&sb[512..1024]);

        // GDT at block 2 (sectors 4..6): inode table at block 5
        put32(&mut blocks[4], 8, 5);

        // Inode table at block 5 (sectors 10..12):
        // Inode 2 (root dir, index 1 -> offset 128): direct block 10
        put16(&mut blocks[10], 128 + 0x00, S_IFDIR | 0o755);
        put32(&mut blocks[10], 128 + 0x04, 1024);
        put32(&mut blocks[10], 128 + 0x28, 10);

        // Inode 3 (file "hola.txt" using ext4 extent -> physical block 11)
        let i3 = 2 * 128;
        put16(&mut blocks[10], i3 + 0x00, S_IFREG | 0o644);
        put32(&mut blocks[10], i3 + 0x04, 15);
        put32(&mut blocks[10], i3 + 0x20, EXT4_EXTENTS_FL);
        put16(&mut blocks[10], i3 + 0x28, EXT4_EH_MAGIC);
        put16(&mut blocks[10], i3 + 0x28 + 2, 1); // 1 entry
        put16(&mut blocks[10], i3 + 0x28 + 4, 4); // max
        put16(&mut blocks[10], i3 + 0x28 + 6, 0); // depth 0
        put32(&mut blocks[10], i3 + 0x28 + 12, 0); // ee_block = 0
        put16(&mut blocks[10], i3 + 0x28 + 16, 1); // ee_len = 1
        put32(&mut blocks[10], i3 + 0x28 + 20, 11); // ee_start_lo = 11

        // Root dir data at block 10 (sector 20)
        put32(&mut blocks[20], 0, 3); // inode 3
        put16(&mut blocks[20], 4, 1024); // rec_len
        blocks[20][6] = 8; // name_len
        blocks[20][7] = 1; // regular file
        blocks[20][8..16].copy_from_slice(b"hola.txt");

        // File data at block 11 (sector 22)
        blocks[22][..15].copy_from_slice(b"Hola ext4 MaxOS");

        let fs = ExtFs::mount(MemDev { blocks }).unwrap();
        assert_eq!(fs.volume_label, "MaxLinux");
        let ents = fs.read_dir(ROOT_INO).unwrap();
        assert_eq!(ents.len(), 1);
        assert_eq!(ents[0].name, "hola.txt");
        let mut out = [0u8; 15];
        assert_eq!(fs.read_file(3, 0, &mut out).unwrap(), 15);
        assert_eq!(&out, b"Hola ext4 MaxOS");
    }
}
