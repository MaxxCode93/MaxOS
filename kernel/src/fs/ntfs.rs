//! Kernel VFS adapter for `maxos-ntfs` (NTFS, read/write; read-only if dirty or protected).

use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use maxos_abi::{Stat, StatFs, fs as vfs};
use maxos_ntfs::{BlockDevice as NtfsBlock, DirEntry as NtfsEntry, Error as NtfsError, Ntfs};

use core::sync::atomic::{AtomicU64, Ordering};
use super::fairlock::FairMutex;
use super::{DirEntry, FileSystem, Node, put_name};
use crate::drivers::block;
use crate::object::{Error, KResult};

struct NtfsDev(Arc<dyn block::BlockDevice>);

impl NtfsBlock for NtfsDev {
    fn block_size(&self) -> usize {
        self.0.block_size()
    }
    fn num_blocks(&self) -> u64 {
        self.0.num_blocks()
    }
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), NtfsError> {
        self.0.read_blocks(lba, buf).map_err(|_| NtfsError::Io)
    }
    fn write_block(&self, lba: u64, buf: &[u8]) -> Result<(), NtfsError> {
        self.0.write_blocks(lba, buf).map_err(|_| NtfsError::Io)
    }
    fn flush(&self) -> Result<(), NtfsError> {
        self.0.flush().map_err(|_| NtfsError::Io)
    }
}

pub fn map_err(e: NtfsError) -> Error {
    match e {
        NtfsError::Io => Error::IO,
        NtfsError::Invalid => Error::INVALID,
        NtfsError::NotFound => Error::NOT_FOUND,
        NtfsError::AlreadyExists => Error::ALREADY_EXISTS,
        NtfsError::IsDir => Error::IS_DIR,
        NtfsError::NotDir => Error::NOT_DIR,
        NtfsError::NotEmpty => Error::NOT_EMPTY,
        NtfsError::NoSpace => Error::NO_SPACE,
        NtfsError::ReadOnly => Error::READ_ONLY,
    }
}

pub struct NtfsFs {
    me: Weak<NtfsFs>,
    label: String,
    inner: FairMutex<Ntfs<NtfsDev>>,
    ro: bool,
    root_mft: u64,
}

impl NtfsFs {
    pub fn format(dev: Arc<dyn block::BlockDevice>, label: &str) -> KResult<()> {
        maxos_ntfs::format_ntfs(&NtfsDev(dev), label).map_err(map_err)
    }

    pub fn set_label(dev: Arc<dyn block::BlockDevice>, label: &str) -> KResult<()> {
        let mut ntfs = Ntfs::mount(NtfsDev(dev), false).map_err(map_err)?;
        ntfs.set_label(label).map_err(map_err)
    }

    pub fn mount(dev: Arc<dyn block::BlockDevice>, read_only: bool) -> Result<Arc<NtfsFs>, NtfsError> {
        let label = format!("ntfs {}", dev.name());
        let ro = read_only || dev.read_only();
        let ntfs = Ntfs::mount(NtfsDev(dev), ro)?;
        let ro = ntfs.read_only;
        let root_mft = ntfs.root_mft();
        Ok(Arc::new_cyclic(|me| NtfsFs {
            me: me.clone(),
            label,
            inner: FairMutex::new(ntfs),
            ro,
            root_mft,
        }))
    }

    fn arc(&self) -> Arc<NtfsFs> {
        self.me.upgrade().expect("NtfsFs alive")
    }
}

struct NtfsNode {
    fs: Arc<NtfsFs>,
    mft_ref: u64,
    is_dir: bool,
    size: AtomicU64,
}

impl NtfsNode {
    fn from_entry(fs: Arc<NtfsFs>, e: NtfsEntry) -> Self {
        Self {
            fs,
            mft_ref: e.mft_ref,
            is_dir: e.is_dir,
            size: AtomicU64::new(e.size),
        }
    }
}

impl Node for NtfsNode {
    fn kind(&self) -> u32 {
        if self.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE }
    }

    fn size(&self) -> u64 {
        if self.is_dir {
            let ntfs = self.fs.inner.lock();
            ntfs.read_dir(self.mft_ref).map_or(0, |v| v.len() as u64)
        } else {
            self.size.load(Ordering::Relaxed)
        }
    }

    fn ino(&self) -> u64 {
        self.mft_ref
    }

    fn stat(&self) -> KResult<Stat> {
        Ok(Stat {
            ino: self.mft_ref,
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
        let ntfs = self.fs.inner.lock();
        let e = ntfs.lookup(self.mft_ref, name).map_err(map_err)?;
        Ok(Arc::new(NtfsNode::from_entry(self.fs.arc(), e)))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        let ntfs = self.fs.inner.lock();
        ntfs.read_file(self.mft_ref, offset, buf).map_err(map_err)
    }

    fn write_at(&self, offset: u64, buf: &[u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        if self.fs.ro {
            return Err(Error::READ_ONLY);
        }
        let mut ntfs = self.fs.inner.lock();
        let n = ntfs.write_file(self.mft_ref, offset, buf).map_err(map_err)?;
        let end = offset + n as u64;
        let cur = self.size.load(Ordering::Relaxed);
        if end > cur {
            self.size.store(end, Ordering::Relaxed);
        }
        Ok(n)
    }

    fn append(&self, buf: &[u8]) -> KResult<(usize, u64)> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        if self.fs.ro {
            return Err(Error::READ_ONLY);
        }
        let mut ntfs = self.fs.inner.lock();
        let off = self.size.load(Ordering::Relaxed);
        let n = ntfs.write_file(self.mft_ref, off, buf).map_err(map_err)?;
        let new_sz = off + n as u64;
        self.size.store(new_sz, Ordering::Relaxed);
        Ok((n, new_sz))
    }

    fn truncate(&self, size: u64) -> KResult<()> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        if self.fs.ro {
            return Err(Error::READ_ONLY);
        }
        let mut ntfs = self.fs.inner.lock();
        ntfs.truncate(self.mft_ref, size).map_err(map_err)?;
        self.size.store(size, Ordering::Relaxed);
        Ok(())
    }

    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        if !self.is_dir {
            return Err(Error::NOT_DIR);
        }
        let ntfs = self.fs.inner.lock();
        let list = ntfs.read_dir(self.mft_ref).map_err(map_err)?;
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

impl FileSystem for NtfsFs {
    fn root(&self) -> Arc<dyn Node> {
        Arc::new(NtfsNode {
            fs: self.arc(),
            mft_ref: self.root_mft,
            is_dir: true,
            size: AtomicU64::new(0),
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
        let dir_mft = dir.ino();
        let mut ntfs = self.inner.lock();
        if let Ok(existing) = ntfs.lookup(dir_mft, name) {
            if excl {
                return Err(Error::ALREADY_EXISTS);
            }
            return Ok(Arc::new(NtfsNode::from_entry(self.arc(), existing)));
        }
        let created = ntfs.create(dir_mft, name, is_dir).map_err(map_err)?;
        Ok(Arc::new(NtfsNode::from_entry(self.arc(), created)))
    }

    fn unlink(&self, dir: &dyn Node, name: &str) -> KResult<()> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let mut ntfs = self.inner.lock();
        ntfs.remove(dir.ino(), name, false).map_err(map_err)
    }

    fn rmdir(&self, dir: &dyn Node, name: &str) -> KResult<()> {
        if self.ro {
            return Err(Error::READ_ONLY);
        }
        let mut ntfs = self.inner.lock();
        ntfs.remove(dir.ino(), name, true).map_err(map_err)
    }

    fn sync(&self) -> KResult<()> {
        self.inner.lock().sync().map_err(map_err)
    }

    fn statfs(&self) -> KResult<StatFs> {
        let ntfs = self.inner.lock();
        let free = ntfs.free_clusters().unwrap_or(0);
        let mut s = StatFs {
            block_size: ntfs.cluster_bytes as u32,
            total_blocks: ntfs.total_clusters,
            free_blocks: free,
            avail_blocks: free,
            flags: if self.ro { vfs::FLAG_READ_ONLY } else { 0 },
            ..StatFs::default()
        };
        put_name(&mut s.name, &self.label);
        Ok(s)
    }
}
