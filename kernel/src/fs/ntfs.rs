//! Kernel VFS adapter for `maxos-ntfs` (NTFS, read-only).

use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use maxos_abi::{Stat, StatFs, fs as vfs};
use maxos_ntfs::{BlockDevice as NtfsBlock, DirEntry as NtfsEntry, Error as NtfsError, Ntfs};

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
}

pub fn map_err(e: NtfsError) -> Error {
    match e {
        NtfsError::Io => Error::IO,
        NtfsError::Invalid => Error::INVALID,
        NtfsError::NotFound => Error::NOT_FOUND,
        NtfsError::IsDir => Error::IS_DIR,
        NtfsError::NotDir => Error::NOT_DIR,
        NtfsError::ReadOnly => Error::READ_ONLY,
    }
}

pub struct NtfsFs {
    me: Weak<NtfsFs>,
    label: String,
    inner: FairMutex<Ntfs<NtfsDev>>,
    root_mft: u64,
}

impl NtfsFs {
    pub fn mount(dev: Arc<dyn block::BlockDevice>) -> Result<Arc<NtfsFs>, NtfsError> {
        let label = format!("ntfs {}", dev.name());
        let ntfs = Ntfs::mount(NtfsDev(dev))?;
        let root_mft = ntfs.root_mft();
        Ok(Arc::new_cyclic(|me| NtfsFs {
            me: me.clone(),
            label,
            inner: FairMutex::new(ntfs),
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
    size: u64,
}

impl NtfsNode {
    fn from_entry(fs: Arc<NtfsFs>, e: NtfsEntry) -> Self {
        Self {
            fs,
            mft_ref: e.mft_ref,
            is_dir: e.is_dir,
            size: e.size,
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
            self.size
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
            mode: if self.is_dir { 0o555 } else { 0o444 },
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
            size: 0,
        })
    }

    fn name(&self) -> &str {
        &self.label
    }

    fn read_only(&self) -> bool {
        true
    }

    fn statfs(&self) -> KResult<StatFs> {
        let ntfs = self.inner.lock();
        let mut s = StatFs {
            block_size: ntfs.cluster_bytes as u32,
            total_blocks: ntfs.total_clusters,
            free_blocks: 0,
            avail_blocks: 0,
            flags: vfs::FLAG_READ_ONLY,
            ..StatFs::default()
        };
        put_name(&mut s.name, &self.label);
        Ok(s)
    }
}
