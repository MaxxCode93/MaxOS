//! Kernel VFS adapter for `maxos-fat` (FAT12/FAT16/FAT32).

use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use maxos_abi::{Stat, StatFs, fs as vfs};
use maxos_fat::{BlockDevice as FatBlock, DirEntry as FatEntry, Error as FatError, Fat32, FatKind};

use super::fairlock::FairMutex;
use super::{DirEntry, FileSystem, Node, put_name};
use crate::drivers::block;
use crate::object::{Error, KResult};
use crate::sync::Mutex;

struct FatDev(Arc<dyn block::BlockDevice>);

impl FatBlock for FatDev {
    fn block_size(&self) -> usize {
        self.0.block_size()
    }
    fn num_blocks(&self) -> u64 {
        self.0.num_blocks()
    }
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), FatError> {
        self.0.read_blocks(lba, buf).map_err(|_| FatError::Io)
    }
    fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), FatError> {
        self.0.write_blocks(lba, buf).map_err(|_| FatError::Io)
    }
    fn flush(&self) -> Result<(), FatError> {
        self.0.flush().map_err(|_| FatError::Io)
    }
}

pub fn map_err(e: FatError) -> Error {
    match e {
        FatError::Io => Error::IO,
        FatError::Invalid => Error::INVALID,
        FatError::NotFound => Error::NOT_FOUND,
        FatError::AlreadyExists => Error::ALREADY_EXISTS,
        FatError::IsDir => Error::IS_DIR,
        FatError::NotDir => Error::NOT_DIR,
        FatError::NotEmpty => Error::NOT_EMPTY,
        FatError::NoSpace => Error::NO_SPACE,
        FatError::ReadOnly => Error::READ_ONLY,
    }
}

pub struct FatFs {
    me: Weak<FatFs>,
    label: String,
    inner: FairMutex<Fat32<FatDev>>,
    ro: bool,
    root_cluster: u32,
}

impl FatFs {
    pub fn format(dev: Arc<dyn block::BlockDevice>, label: &str) -> KResult<()> {
        maxos_fat::format_fat32(&FatDev(dev), label).map_err(map_err)
    }

    pub fn set_label(dev: Arc<dyn block::BlockDevice>, label: &str) -> KResult<()> {
        let fat = Fat32::mount(FatDev(dev), false).map_err(map_err)?;
        fat.set_label(label).map_err(map_err)
    }

    pub fn mount(dev: Arc<dyn block::BlockDevice>, read_only: bool) -> Result<Arc<FatFs>, FatError> {
        let dev_name = String::from(dev.name());
        let ro = read_only || dev.read_only();
        let fat = Fat32::mount(FatDev(dev), ro)?;
        let kind_str = match fat.kind {
            FatKind::Fat12 => "fat12",
            FatKind::Fat16 => "fat16",
            FatKind::Fat32 => "fat32",
        };
        let label = format!("{} {}", kind_str, dev_name);
        let root_cluster = fat.root_cluster;
        Ok(Arc::new_cyclic(|me| FatFs {
            me: me.clone(),
            label,
            inner: FairMutex::new(fat),
            ro,
            root_cluster,
        }))
    }

    fn arc(&self) -> Arc<FatFs> {
        self.me.upgrade().expect("FatFs alive")
    }
}

struct FatNode {
    fs: Arc<FatFs>,
    is_dir: bool,
    entry: Mutex<Option<FatEntry>>,
}

impl FatNode {
    fn cluster(&self) -> u32 {
        let g = self.entry.lock();
        match &*g {
            Some(e) => e.first_cluster,
            None => self.fs.root_cluster,
        }
    }
}

impl Node for FatNode {
    fn kind(&self) -> u32 {
        if self.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE }
    }

    fn size(&self) -> u64 {
        if self.is_dir {
            let c = self.cluster();
            let fat = self.fs.inner.lock();
            fat.read_dir(c).map_or(0, |v| v.len() as u64)
        } else {
            self.entry.lock().as_ref().map_or(0, |e| e.size as u64)
        }
    }

    fn ino(&self) -> u64 {
        let g = self.entry.lock();
        match &*g {
            Some(e) if self.is_dir => e.first_cluster as u64,
            Some(e) => (e.entry_sector << 12) | (e.entry_off as u64),
            None => self.fs.root_cluster as u64,
        }
    }

    fn stat(&self) -> KResult<Stat> {
        Ok(Stat {
            ino: self.ino(),
            size: self.size(),
            kind: self.kind(),
            mode: if self.is_dir {
                if self.fs.ro { 0o555 } else { 0o755 }
            } else if self.fs.ro {
                0o444
            } else {
                0o644
            },
            nlink: 1,
            ..Stat::default()
        })
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Node>> {
        if !self.is_dir {
            return Err(Error::NOT_DIR);
        }
        let c = self.cluster();
        let fat = self.fs.inner.lock();
        let e = fat.lookup(c, name).map_err(map_err)?;
        Ok(Arc::new(FatNode {
            fs: self.fs.arc(),
            is_dir: e.is_dir,
            entry: Mutex::new(Some(e)),
        }))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        let (fc, sz) = {
            let g = self.entry.lock();
            let e = g.as_ref().ok_or(Error::INVALID)?;
            (e.first_cluster, e.size)
        };
        let fat = self.fs.inner.lock();
        fat.read_file(fc, sz, offset, buf).map_err(map_err)
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        if self.fs.ro {
            return Err(Error::READ_ONLY);
        }
        let mut g = self.entry.lock();
        let e = g.as_mut().ok_or(Error::INVALID)?;
        let mut fat = self.fs.inner.lock();
        fat.write_file(e, offset, buf).map_err(map_err)
    }

    fn append(&self, buf: &[u8]) -> KResult<(usize, u64)> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        if self.fs.ro {
            return Err(Error::READ_ONLY);
        }
        let mut g = self.entry.lock();
        let e = g.as_mut().ok_or(Error::INVALID)?;
        let off = e.size as u64;
        let mut fat = self.fs.inner.lock();
        let n = fat.write_file(e, off, buf).map_err(map_err)?;
        Ok((n, e.size as u64))
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        if self.fs.ro {
            return Err(Error::READ_ONLY);
        }
        let mut g = self.entry.lock();
        let e = g.as_mut().ok_or(Error::INVALID)?;
        let mut fat = self.fs.inner.lock();
        fat.truncate(e, size).map_err(map_err)
    }

    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        if !self.is_dir {
            return Err(Error::NOT_DIR);
        }
        let c = self.cluster();
        let fat = self.fs.inner.lock();
        let list = fat.read_dir(c).map_err(map_err)?;
        let start = cookie as usize;
        if start >= list.len() {
            return Ok((0, cookie));
        }
        let mut n = 0;
        for e in list.iter().skip(start).take(out.len()) {
            let mut ent = DirEntry::empty();
            ent.kind = if e.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE };
            ent.size = e.size as u64;
            ent.mtime = e.mtime;
            let bytes = e.name.as_bytes();
            let len = bytes.len().min(ent.name.len() - 1);
            ent.name[..len].copy_from_slice(&bytes[..len]);
            ent.name_len = len as u32;
            out[n] = ent;
            n += 1;
        }
        Ok((n, (start + n) as u64))
    }
}

impl FileSystem for FatFs {
    fn root(&self) -> Arc<dyn Node> {
        Arc::new(FatNode {
            fs: self.arc(),
            is_dir: true,
            entry: Mutex::new(None),
        })
    }

    fn name(&self) -> &str {
        &self.label
    }

    fn read_only(&self) -> bool {
        self.ro
    }

    fn create(&self, dir: &dyn Node, name: &str, kind: u32, excl: bool) -> KResult<Arc<dyn Node>> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let is_dir = kind == vfs::KIND_DIR;
        let dir_cluster = dir.ino() as u32;
        let mut fat = self.inner.lock();
        if let Ok(existing) = fat.lookup(dir_cluster, name) {
            if excl {
                return Err(Error::ALREADY_EXISTS);
            }
            return Ok(Arc::new(FatNode {
                fs: self.arc(),
                is_dir: existing.is_dir,
                entry: Mutex::new(Some(existing)),
            }));
        }
        let created = fat.create(dir_cluster, name, is_dir).map_err(map_err)?;
        Ok(Arc::new(FatNode {
            fs: self.arc(),
            is_dir: created.is_dir,
            entry: Mutex::new(Some(created)),
        }))
    }

    fn unlink(&self, dir: &dyn Node, name: &str) -> KResult<()> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let dir_cluster = dir.ino() as u32;
        let mut fat = self.inner.lock();
        fat.remove(dir_cluster, name, false).map_err(map_err)
    }

    fn rmdir(&self, dir: &dyn Node, name: &str) -> KResult<()> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let dir_cluster = dir.ino() as u32;
        let mut fat = self.inner.lock();
        fat.remove(dir_cluster, name, true).map_err(map_err)
    }

    fn sync(&self) -> KResult<()> {
        self.inner.lock().sync().map_err(map_err)
    }

    fn statfs(&self) -> KResult<StatFs> {
        let fat = self.inner.lock();
        let cb = fat.cluster_bytes() as u64;
        let free = fat.free_clusters().unwrap_or(0) as u64;
        let mut s = StatFs {
            block_size: cb as u32,
            total_blocks: fat.total_clusters as u64,
            free_blocks: free,
            avail_blocks: free,
            flags: if self.ro { vfs::FLAG_READ_ONLY } else { 0 },
            ..StatFs::default()
        };
        put_name(&mut s.name, &self.label);
        Ok(s)
    }
}
