//! Kernel VFS adapter for `maxos-exfat` (exFAT).

use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use maxos_abi::{Stat, StatFs, fs as vfs};
use maxos_exfat::{BlockDevice as ExFatBlock, DirEntry as ExFatEntry, Error as ExFatError, ExFat};

use super::fairlock::FairMutex;
use super::{DirEntry, FileSystem, Node, put_name};
use crate::drivers::block;
use crate::object::{Error, KResult};
use crate::sync::Mutex;

struct ExFatDev(Arc<dyn block::BlockDevice>);

impl ExFatBlock for ExFatDev {
    fn block_size(&self) -> usize {
        self.0.block_size()
    }
    fn num_blocks(&self) -> u64 {
        self.0.num_blocks()
    }
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), ExFatError> {
        self.0.read_blocks(lba, buf).map_err(|_| ExFatError::Io)
    }
    fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), ExFatError> {
        self.0.write_blocks(lba, buf).map_err(|_| ExFatError::Io)
    }
    fn flush(&self) -> Result<(), ExFatError> {
        self.0.flush().map_err(|_| ExFatError::Io)
    }
}

pub fn map_err(e: ExFatError) -> Error {
    match e {
        ExFatError::Io => Error::IO,
        ExFatError::Invalid => Error::INVALID,
        ExFatError::NotFound => Error::NOT_FOUND,
        ExFatError::AlreadyExists => Error::ALREADY_EXISTS,
        ExFatError::IsDir => Error::IS_DIR,
        ExFatError::NotDir => Error::NOT_DIR,
        ExFatError::NotEmpty => Error::NOT_EMPTY,
        ExFatError::NoSpace => Error::NO_SPACE,
        ExFatError::ReadOnly => Error::READ_ONLY,
    }
}

pub struct ExFatFs {
    me: Weak<ExFatFs>,
    label: String,
    inner: FairMutex<ExFat<ExFatDev>>,
    ro: bool,
    root_cluster: u32,
}

impl ExFatFs {
    pub fn format(dev: Arc<dyn block::BlockDevice>, label: &str) -> KResult<()> {
        maxos_exfat::format_exfat(&ExFatDev(dev), label).map_err(map_err)
    }

    pub fn set_label(dev: Arc<dyn block::BlockDevice>, label: &str) -> KResult<()> {
        let mut exfat = ExFat::mount(ExFatDev(dev), false).map_err(map_err)?;
        exfat.set_label(label).map_err(map_err)
    }

    pub fn mount(dev: Arc<dyn block::BlockDevice>, read_only: bool) -> Result<Arc<ExFatFs>, ExFatError> {
        let label = format!("exfat {}", dev.name());
        let ro_req = read_only || dev.read_only();
        let exfat = ExFat::mount(ExFatDev(dev), ro_req)?;
        let ro = exfat.read_only;
        let root_cluster = exfat.root_cluster;
        Ok(Arc::new_cyclic(|me| ExFatFs {
            me: me.clone(),
            label,
            inner: FairMutex::new(exfat),
            ro,
            root_cluster,
        }))
    }

    fn arc(&self) -> Arc<ExFatFs> {
        self.me.upgrade().expect("ExFatFs alive")
    }
}

struct ExFatNode {
    fs: Arc<ExFatFs>,
    is_dir: bool,
    dir_cluster: u32,
    dir_no_fat: bool,
    entry: Mutex<Option<ExFatEntry>>,
}

impl ExFatNode {
    fn cluster_and_flag(&self) -> (u32, bool) {
        let g = self.entry.lock();
        match &*g {
            Some(e) => (e.first_cluster, e.no_fat_chain),
            None => (self.fs.root_cluster, false),
        }
    }
}

impl Node for ExFatNode {
    fn kind(&self) -> u32 {
        if self.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE }
    }

    fn size(&self) -> u64 {
        if self.is_dir {
            let (c, nfc) = self.cluster_and_flag();
            if c < 2 {
                return 0;
            }
            let exfat = self.fs.inner.lock();
            exfat.read_dir_ext(c, nfc).map_or(0, |v| v.len() as u64)
        } else {
            self.entry.lock().as_ref().map_or(0, |e| e.size)
        }
    }

    fn ino(&self) -> u64 {
        let g = self.entry.lock();
        match &*g {
            Some(e) if self.is_dir && e.first_cluster >= 2 => e.first_cluster as u64,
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
        let (c, nfc) = self.cluster_and_flag();
        let exfat = self.fs.inner.lock();
        let e = exfat.lookup(c, nfc, name).map_err(map_err)?;
        Ok(Arc::new(ExFatNode {
            fs: self.fs.arc(),
            is_dir: e.is_dir,
            dir_cluster: c,
            dir_no_fat: nfc,
            entry: Mutex::new(Some(e)),
        }))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        let g = self.entry.lock();
        let e = g.as_ref().ok_or(Error::INVALID)?;
        let exfat = self.fs.inner.lock();
        exfat.read_file(e, offset, buf).map_err(map_err)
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
        let exfat = self.fs.inner.lock();
        exfat.write_file(self.dir_cluster, self.dir_no_fat, e, offset, buf).map_err(map_err)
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
        let off = e.size;
        let exfat = self.fs.inner.lock();
        let n = exfat.write_file(self.dir_cluster, self.dir_no_fat, e, off, buf).map_err(map_err)?;
        Ok((n, e.size))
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
        let exfat = self.fs.inner.lock();
        exfat.truncate(self.dir_cluster, self.dir_no_fat, e, size).map_err(map_err)
    }

    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        if !self.is_dir {
            return Err(Error::NOT_DIR);
        }
        let (c, nfc) = self.cluster_and_flag();
        let exfat = self.fs.inner.lock();
        let list = exfat.read_dir_ext(c, nfc).map_err(map_err)?;
        let start = cookie as usize;
        if start >= list.len() {
            return Ok((0, cookie));
        }
        let mut n = 0;
        for e in list.iter().skip(start).take(out.len()) {
            let mut ent = DirEntry::empty();
            ent.kind = if e.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE };
            ent.size = e.size;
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

impl FileSystem for ExFatFs {
    fn root(&self) -> Arc<dyn Node> {
        Arc::new(ExFatNode {
            fs: self.arc(),
            is_dir: true,
            dir_cluster: self.root_cluster,
            dir_no_fat: false,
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
        let exfat = self.inner.lock();
        if let Ok(existing) = exfat.lookup(dir_cluster, false, name) {
            if excl {
                return Err(Error::ALREADY_EXISTS);
            }
            return Ok(Arc::new(ExFatNode {
                fs: self.arc(),
                is_dir: existing.is_dir,
                dir_cluster,
                dir_no_fat: false,
                entry: Mutex::new(Some(existing)),
            }));
        }
        let created = exfat.create(dir_cluster, false, name, is_dir).map_err(map_err)?;
        Ok(Arc::new(ExFatNode {
            fs: self.arc(),
            is_dir: created.is_dir,
            dir_cluster,
            dir_no_fat: false,
            entry: Mutex::new(Some(created)),
        }))
    }

    fn unlink(&self, dir: &dyn Node, name: &str) -> KResult<()> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let dir_cluster = dir.ino() as u32;
        let exfat = self.inner.lock();
        exfat.remove(dir_cluster, false, name, false).map_err(map_err)
    }

    fn rmdir(&self, dir: &dyn Node, name: &str) -> KResult<()> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let dir_cluster = dir.ino() as u32;
        let exfat = self.inner.lock();
        exfat.remove(dir_cluster, false, name, true).map_err(map_err)
    }

    fn sync(&self) -> KResult<()> {
        self.inner.lock().sync().map_err(map_err)
    }

    fn statfs(&self) -> KResult<StatFs> {
        let exfat = self.inner.lock();
        let cb = exfat.cluster_bytes() as u64;
        let free = exfat.free_clusters().unwrap_or(0) as u64;
        let mut s = StatFs {
            block_size: cb as u32,
            total_blocks: exfat.cluster_count as u64,
            free_blocks: free,
            avail_blocks: free,
            flags: if self.ro { vfs::FLAG_READ_ONLY } else { 0 },
            ..StatFs::default()
        };
        put_name(&mut s.name, &self.label);
        Ok(s)
    }
}
