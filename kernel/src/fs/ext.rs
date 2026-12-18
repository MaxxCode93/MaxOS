//! Kernel VFS adapter for `maxos-ext` (`ext2` / `ext3` / `ext4`, read-only).

use alloc::format;
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use maxos_abi::{Stat, StatFs, fs as vfs};
use maxos_ext::{BlockDevice as ExtBlock, DirEntry as ExtEntry, Error as ExtError, ExtFs as InnerExt, ROOT_INO};

use super::fairlock::FairMutex;
use super::{DirEntry, FileSystem, Node, put_name};
use crate::drivers::block;
use crate::object::{Error, KResult};

struct ExtDev(Arc<dyn block::BlockDevice>);

impl ExtBlock for ExtDev {
    fn block_size(&self) -> usize {
        self.0.block_size()
    }
    fn num_blocks(&self) -> u64 {
        self.0.num_blocks()
    }
    fn read_block(&self, lba: u64, buf: &mut [u8]) -> Result<(), ExtError> {
        self.0.read_blocks(lba, buf).map_err(|_| ExtError::Io)
    }
}

pub fn map_err(e: ExtError) -> Error {
    match e {
        ExtError::Io => Error::IO,
        ExtError::Invalid => Error::INVALID,
        ExtError::NotFound => Error::NOT_FOUND,
        ExtError::IsDir => Error::IS_DIR,
        ExtError::NotDir => Error::NOT_DIR,
        ExtError::Unsupported => Error::UNSUPPORTED,
    }
}

pub struct ExtFs {
    me: Weak<ExtFs>,
    label: String,
    inner: FairMutex<InnerExt<ExtDev>>,
}

impl ExtFs {
    pub fn mount(dev: Arc<dyn block::BlockDevice>) -> Result<Arc<ExtFs>, ExtError> {
        let label = format!("ext {}", dev.name());
        let ext = InnerExt::mount(ExtDev(dev))?;
        Ok(Arc::new_cyclic(|me| ExtFs {
            me: me.clone(),
            label,
            inner: FairMutex::new(ext),
        }))
    }

    fn arc(&self) -> Arc<ExtFs> {
        self.me.upgrade().expect("ExtFs alive")
    }
}

struct ExtNode {
    fs: Arc<ExtFs>,
    ino: u32,
    is_dir: bool,
    size: u64,
    mtime: u64,
}

impl ExtNode {
    fn from_entry(fs: Arc<ExtFs>, e: ExtEntry) -> Self {
        Self {
            fs,
            ino: e.ino,
            is_dir: e.is_dir,
            size: e.size,
            mtime: e.mtime,
        }
    }
}

impl Node for ExtNode {
    fn kind(&self) -> u32 {
        if self.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE }
    }

    fn size(&self) -> u64 {
        if self.is_dir {
            let ext = self.fs.inner.lock();
            ext.read_dir(self.ino).map_or(0, |v| v.len() as u64)
        } else {
            self.size
        }
    }

    fn ino(&self) -> u64 {
        self.ino as u64
    }

    fn stat(&self) -> KResult<Stat> {
        Ok(Stat {
            ino: self.ino as u64,
            size: self.size(),
            kind: self.kind(),
            mode: if self.is_dir { 0o555 } else { 0o444 },
            nlink: 1,
            mtime: self.mtime.saturating_mul(1_000_000_000),
            ..Stat::default()
        })
    }

    fn lookup(&self, name: &str) -> KResult<Arc<dyn Node>> {
        if !self.is_dir {
            return Err(Error::NOT_DIR);
        }
        let ext = self.fs.inner.lock();
        let e = ext.lookup(self.ino, name).map_err(map_err)?;
        Ok(Arc::new(ExtNode::from_entry(self.fs.arc(), e)))
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> KResult<usize> {
        if self.is_dir {
            return Err(Error::IS_DIR);
        }
        let ext = self.fs.inner.lock();
        ext.read_file(self.ino, offset, buf).map_err(map_err)
    }

    fn write_at(&self, _offset: u64, _buf: &[u8]) -> KResult<usize> {
        Err(Error::READ_ONLY)
    }

    fn append(&self, _buf: &[u8]) -> KResult<(usize, u64)> {
        Err(Error::READ_ONLY)
    }

    fn truncate(&self, _size: u64) -> KResult<()> {
        Err(Error::READ_ONLY)
    }

    fn readdir(&self, cookie: u64, out: &mut [DirEntry]) -> KResult<(usize, u64)> {
        if !self.is_dir {
            return Err(Error::NOT_DIR);
        }
        let ext = self.fs.inner.lock();
        let entries = ext.read_dir(self.ino).map_err(map_err)?;
        let start = cookie as usize;
        if start >= entries.len() {
            return Ok((0, cookie));
        }
        let mut count = 0;
        for e in entries.iter().skip(start).take(out.len()) {
            let mut ent = DirEntry::empty();
            ent.kind = if e.is_dir { vfs::KIND_DIR } else { vfs::KIND_FILE };
            ent.size = e.size;
            ent.mtime = e.mtime;
            let bytes = e.name.as_bytes();
            let len = bytes.len().min(ent.name.len() - 1);
            ent.name[..len].copy_from_slice(&bytes[..len]);
            ent.name_len = len as u32;
            out[count] = ent;
            count += 1;
        }
        Ok((count, (start + count) as u64))
    }
}

impl FileSystem for ExtFs {
    fn root(&self) -> Arc<dyn Node> {
        let mtime = self
            .inner
            .lock()
            .read_inode(ROOT_INO)
            .map_or(0, |i| i.mtime);
        Arc::new(ExtNode {
            fs: self.arc(),
            ino: ROOT_INO,
            is_dir: true,
            size: 0,
            mtime,
        })
    }

    fn name(&self) -> &str {
        &self.label
    }

    fn read_only(&self) -> bool {
        true
    }

    fn create(&self, _dir: &dyn Node, _name: &str, _kind: u32, _excl: bool) -> KResult<Arc<dyn Node>> {
        Err(Error::READ_ONLY)
    }

    fn unlink(&self, _dir: &dyn Node, _name: &str) -> KResult<()> {
        Err(Error::READ_ONLY)
    }

    fn rmdir(&self, _dir: &dyn Node, _name: &str) -> KResult<()> {
        Err(Error::READ_ONLY)
    }

    fn sync(&self) -> KResult<()> {
        Ok(())
    }

    fn statfs(&self) -> KResult<StatFs> {
        let ext = self.inner.lock();
        let mut s = StatFs {
            block_size: ext.block_size as u32,
            total_blocks: ext.total_blocks,
            free_blocks: ext.free_blocks,
            avail_blocks: ext.free_blocks,
            flags: vfs::FLAG_READ_ONLY,
            ..StatFs::default()
        };
        put_name(&mut s.name, &self.label);
        Ok(s)
    }
}
