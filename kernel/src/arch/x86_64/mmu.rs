//! x86_64 paging: 4-level tables (PML4, 4 KiB granule, 48-bit VA), TLB maintenance, PCID.
//!
//! One address space = one PML4 in CR3. User tables hold the lower half (entries 0..256) and
//! share the kernel's upper half (entries 256..512): [`PageTable::seal_kernel_half`] fills
//! every upper PML4 slot of the kernel table with a PDPT once, and [`PageTable::new_user`]
//! copies those 256 entries, so later kernel mappings (ioremap, kernel stacks, vmap) show up
//! in every address space without touching user tables.
//!
//! [`PageTable`] is used both for the kernel (global mappings) and for user address spaces
//! (tagged with a PCID when the CPU has PCID + INVPCID). It only manages tables; whoever maps
//! frames owns them (unmap reports each removed physical address).
//!
//! In user tables every non-leaf entry also records how many valid entries the table it
//! points to holds, in software-available bits (11:9 and 58:52 = 10 bits), so unmapping frees
//! a table as soon as it becomes empty without scanning it.
//!
//! Cross-CPU TLB shootdown is done (A21-5, see the "TLB shootdown" section below): `flush_page`,
//! `flush_all` and `flush_tlb_asid` invalidate on the calling CPU and then broadcast the request
//! to every other online CPU, waiting for their acknowledgements (`flush_tlb_all` alone is
//! local). Known gap: a CPU that already runs on the final tables but is not yet `online` is
//! not targeted.

use core::arch::asm;
use core::fmt;
use core::ops::BitOr;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::cpu;
use crate::mm::addr::{PhysAddr, VirtAddr};
use crate::mm::kpage::{self, Use};

pub const PAGE_SIZE: usize = 4096;
pub const PAGE_SHIFT: usize = 12;
const ENTRIES: usize = 512;
const SIZE_2M: usize = 2 << 20;
const SIZE_1G: usize = 1 << 30;

const P: u64 = 1;
const RW: u64 = 1 << 1;
const US: u64 = 1 << 2;
const PWT: u64 = 1 << 3;
const PCD: u64 = 1 << 4;
const PS: u64 = 1 << 7;
const G: u64 = 1 << 8;
const NX: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;

/// Software count of live entries (see the module docs).
const COUNT_LO_SHIFT: u64 = 9;
const COUNT_LO_MASK: u64 = 0x7 << COUNT_LO_SHIFT;
const COUNT_HI_SHIFT: u64 = 52;
const COUNT_HI_MASK: u64 = 0x7f << COUNT_HI_SHIFT;

const TLB_FLUSH_ALL_THRESHOLD: usize = 32;

/// CR3 bit 63: do not flush the TLB entries of the new PCID.
const CR3_NOFLUSH: u64 = 1 << 63;
const PCID_MASK: u64 = 0xfff;

/// PCID + INVPCID usable (decided once by the boot CPU in [`init_boot`]).
static PCID_ON: AtomicBool = AtomicBool::new(false);
static INVPCID_ON: AtomicBool = AtomicBool::new(false);
static HUGE_1G: AtomicBool = AtomicBool::new(false);
/// PAT entry 1 (PWT only) was reprogrammed to write-combining: `UNCACHED` maps with it.
static PAT_WC: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Physical address of the kernel PML4 (upper half source for new user tables).
static KERNEL_ROOT: AtomicUsize = AtomicUsize::new(0);

/// Mapping attributes. Combine with `|`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MapFlags(u32);

impl MapFlags {
    pub const READ: Self = Self(1);
    pub const WRITE: Self = Self(2);
    pub const EXEC: Self = Self(4);
    /// Accessible from user mode (only meaningful in user address spaces).
    pub const USER: Self = Self(8);
    /// Device memory (MMIO): strongly uncacheable (PCD+PWT). Never executable.
    pub const DEVICE: Self = Self(16);
    /// Framebuffer memory: write-combining via PAT entry 1 (PWT only); plain UC- (PCD only)
    /// if the CPU has no PAT.
    pub const UNCACHED: Self = Self(32);

    pub const RW: Self = Self(1 | 2);
    pub const RX: Self = Self(1 | 4);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl BitOr for MapFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl fmt::Debug for MapFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [
            (Self::READ, 'r'),
            (Self::WRITE, 'w'),
            (Self::EXEC, 'x'),
            (Self::USER, 'u'),
            (Self::DEVICE, 'd'),
            (Self::UNCACHED, 'n'),
        ];
        for (flag, c) in names {
            if self.contains(flag) {
                write!(f, "{c}")?;
            } else {
                f.write_str("-")?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    NoMemory,
    AlreadyMapped,
    NotMapped,
    Misaligned,
    /// The range partially overlaps a block (huge) mapping.
    BlockConflict,
}


/// A 4-level translation table tree.
pub struct PageTable {
    root: PhysAddr,
    asid: u16,
    kernel: bool,
}

#[inline]
fn index(va: usize, level: usize) -> usize {
    (va >> (39 - 9 * level)) & (ENTRIES - 1)
}

#[inline]
fn table_ptr(pa: u64) -> *mut u64 {
    PhysAddr::new((pa & ADDR_MASK) as usize)
        .to_virt()
        .as_mut_ptr::<u64>()
}

#[inline]
fn read_entry(table: u64, idx: usize) -> u64 {
    // SAFETY: `table` is a live page-table page reachable through the direct map and
    // `idx < 512`.
    unsafe { table_ptr(table).add(idx).read_volatile() }
}

#[inline]
fn write_entry(table: u64, idx: usize, val: u64) {
    // SAFETY: as in `read_entry`; a single aligned 64-bit store is atomic for the walker.
    unsafe { table_ptr(table).add(idx).write_volatile(val) }
}

#[inline]
fn get_count(d: u64) -> u64 {
    ((d & COUNT_LO_MASK) >> COUNT_LO_SHIFT) | (((d & COUNT_HI_MASK) >> COUNT_HI_SHIFT) << 3)
}

#[inline]
fn with_count(d: u64, c: u64) -> u64 {
    (d & !(COUNT_LO_MASK | COUNT_HI_MASK))
        | ((c & 7) << COUNT_LO_SHIFT)
        | (((c >> 3) & 0x7f) << COUNT_HI_SHIFT)
}

/// Adds `delta` to the live-entry count stored in the non-leaf entry `parent[idx]`; returns
/// the new count. Only software bits change, so no TLB maintenance.
#[inline]
fn adjust_count(parent: u64, idx: usize, delta: i64) -> u64 {
    let d = read_entry(parent, idx);
    let c = (get_count(d) as i64 + delta) as u64;
    debug_assert!(c <= ENTRIES as u64, "page-table entry count out of range");
    write_entry(parent, idx, with_count(d, c));
    c
}

impl PageTable {
    /// Kernel table: global mappings, never PCID-tagged. Its upper half is shared with every
    /// user table after [`seal_kernel_half`](Self::seal_kernel_half).
    pub fn new_kernel() -> Result<Self, MapError> {
        let root = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
        Ok(Self {
            root,
            asid: 0,
            kernel: true,
        })
    }

    /// User table with the given address-space id (PCID); the kernel half is shared.
    pub fn new_user(asid: u16) -> Result<Self, MapError> {
        let root = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
        let kroot = KERNEL_ROOT.load(Ordering::Acquire) as u64;
        debug_assert!(kroot != 0, "kernel half not sealed before the first user table");
        if kroot != 0 {
            for i in ENTRIES / 2..ENTRIES {
                write_entry(root.as_usize() as u64, i, read_entry(kroot, i));
            }
        }
        Ok(Self {
            root,
            asid,
            kernel: false,
        })
    }

    /// Gives every upper-half PML4 slot of this (kernel) table a PDPT and publishes it as the
    /// template for user tables. Call once, after the first kernel mappings and before the
    /// first [`new_user`](Self::new_user).
    pub fn seal_kernel_half(&mut self) -> Result<(), MapError> {
        debug_assert!(self.kernel);
        let root = self.root.as_usize() as u64;
        for i in ENTRIES / 2..ENTRIES {
            if read_entry(root, i) & P == 0 {
                let t = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
                write_entry(root, i, t.as_usize() as u64 | P | RW);
            }
        }
        KERNEL_ROOT.store(self.root.as_usize(), Ordering::Release);
        Ok(())
    }

    pub fn root(&self) -> PhysAddr {
        self.root
    }

    pub fn asid(&self) -> u16 {
        self.asid
    }

    /// CR3 value for this table (PCID in bits 11:0 when PCID is in use).
    pub fn cr3(&self) -> u64 {
        let pcid = if PCID_ON.load(Ordering::Relaxed) {
            self.asid as u64 & PCID_MASK
        } else {
            0
        };
        self.root.as_usize() as u64 | pcid
    }

    fn leaf_attrs(&self, flags: MapFlags) -> u64 {
        let mut d = P;
        if flags.contains(MapFlags::DEVICE) {
            d |= PCD | PWT;
        } else if flags.contains(MapFlags::UNCACHED) {
            d |= if PAT_WC.load(core::sync::atomic::Ordering::Relaxed) { PWT } else { PCD };
        }
        if flags.contains(MapFlags::WRITE) {
            d |= RW;
        }
        let exec = flags.contains(MapFlags::EXEC) && !flags.contains(MapFlags::DEVICE);
        if !exec {
            d |= NX;
        }
        if flags.contains(MapFlags::USER) && !self.kernel {
            d |= US;
        }
        if self.kernel {
            d |= G;
        }
        d
    }

    fn decode_flags(e: u64) -> MapFlags {
        let mut f = MapFlags::READ;
        if e & RW != 0 {
            f = f | MapFlags::WRITE;
        }
        if e & NX == 0 {
            f = f | MapFlags::EXEC;
        }
        if e & US != 0 {
            f = f | MapFlags::USER;
        }
        if e & PCD != 0 {
            f = f | if e & PWT != 0 {
                MapFlags::DEVICE
            } else {
                MapFlags::UNCACHED
            };
        } else if e & PWT != 0 {
            f = f | MapFlags::UNCACHED;
        }
        f
    }

    /// Flags of the intermediate entries: permissive, the leaf decides.
    fn table_flags(&self) -> u64 {
        if self.kernel { P | RW } else { P | RW | US }
    }

    /// Walks to the table at `level` covering `va`, allocating intermediate tables. Returns it
    /// and the entry pointing to it (parent table, index), if it is not the root.
    fn walk_create(
        &mut self,
        va: usize,
        level: usize,
    ) -> Result<(u64, Option<(u64, usize)>), MapError> {
        let mut table = self.root.as_usize() as u64;
        let mut parent = None;
        for l in 0..level {
            let idx = index(va, l);
            let e = read_entry(table, idx);
            let next = if e & P == 0 {
                let new = kpage::alloc_zeroed(Use::PageTable).ok_or(MapError::NoMemory)?;
                core::sync::atomic::fence(Ordering::Release);
                write_entry(table, idx, new.as_usize() as u64 | self.table_flags());
                if !self.kernel
                    && let Some((p, pi)) = parent
                {
                    adjust_count(p, pi, 1);
                }
                new.as_usize() as u64
            } else if e & PS != 0 {
                return Err(MapError::BlockConflict);
            } else {
                e & ADDR_MASK
            };
            parent = Some((table, idx));
            table = next;
        }
        Ok((table, parent))
    }

    /// After the leaf of `va` at `level` was cleared: drops the count of its table and frees
    /// every table on the path that became empty (unlinked now, pushed on `freed`, an
    /// intrusive list through entry 0 — page-aligned values, so never a valid entry; the
    /// frames are released once the TLB no longer caches walks through them).
    fn release_path(&mut self, va: usize, level: usize, freed: &mut u64) {
        let mut tables = [0u64; 4];
        tables[0] = self.root.as_usize() as u64;
        for l in 0..level {
            tables[l + 1] = read_entry(tables[l], index(va, l)) & ADDR_MASK;
        }
        for l in (1..=level).rev() {
            let (p, pi) = (tables[l - 1], index(va, l - 1));
            if adjust_count(p, pi, -1) != 0 {
                return;
            }
            write_entry(p, pi, 0);
            write_entry(tables[l], 0, *freed);
            *freed = tables[l];
        }
    }

    /// Finds the leaf entry for `va`: (table, index, level). None if unmapped.
    fn walk(&self, va: usize) -> Option<(u64, usize, usize)> {
        self.walk_or_hole(va).ok()
    }

    /// Like [`walk`](Self::walk), but on a miss returns the size of the unmapped span that
    /// starts at the aligned-down `va` (a missing table covers 2 MiB / 1 GiB / 512 GiB), so
    /// range operations skip empty subtrees instead of probing every page.
    fn walk_or_hole(&self, va: usize) -> Result<(u64, usize, usize), usize> {
        let mut table = self.root.as_usize() as u64;
        for l in 0..4 {
            let idx = index(va, l);
            let e = read_entry(table, idx);
            if e & P == 0 {
                return Err(PAGE_SIZE << (9 * (3 - l)));
            }
            if l == 3 || e & PS != 0 {
                return Ok((table, idx, l));
            }
            table = e & ADDR_MASK;
        }
        Err(PAGE_SIZE)
    }

    fn map_one(&mut self, va: usize, pa: usize, level: usize, attrs: u64) -> Result<(), MapError> {
        let (table, parent) = self.walk_create(va, level)?;
        let idx = index(va, level);
        let e = read_entry(table, idx);
        if e & P != 0 {
            return Err(if level < 3 && e & PS == 0 {
                MapError::BlockConflict
            } else {
                MapError::AlreadyMapped
            });
        }
        let kind = if level == 3 { 0 } else { PS };
        write_entry(table, idx, (pa as u64 & ADDR_MASK) | attrs | kind);
        if !self.kernel
            && let Some((p, pi)) = parent
        {
            adjust_count(p, pi, 1);
        }
        Ok(())
    }

    /// Maps `[va, va+len)` to `[pa, pa+len)` with 4 KiB pages. Fails (and rolls back) if any
    /// page is already mapped. No TLB maintenance is needed for not-present -> present changes.
    pub fn map(
        &mut self,
        va: VirtAddr,
        pa: PhysAddr,
        len: usize,
        flags: MapFlags,
    ) -> Result<(), MapError> {
        self.map_inner(va.as_usize(), pa.as_usize(), len, flags, false)
    }

    /// Like [`map`](Self::map) but uses 2 MiB (and, where the CPU has them, 1 GiB) block
    /// mappings where alignment allows. Block mappings can only be unmapped/protected whole.
    pub fn map_huge(
        &mut self,
        va: VirtAddr,
        pa: PhysAddr,
        len: usize,
        flags: MapFlags,
    ) -> Result<(), MapError> {
        self.map_inner(va.as_usize(), pa.as_usize(), len, flags, true)
    }

    fn map_inner(
        &mut self,
        va: usize,
        pa: usize,
        len: usize,
        flags: MapFlags,
        huge: bool,
    ) -> Result<(), MapError> {
        if (va | pa | len) & (PAGE_SIZE - 1) != 0 {
            return Err(MapError::Misaligned);
        }
        let attrs = self.leaf_attrs(flags);
        let gb = HUGE_1G.load(Ordering::Relaxed);
        let mut off = 0;
        while off < len {
            let (v, p, rem) = (va + off, pa + off, len - off);
            let (level, size) = if huge && gb && (v | p) & (SIZE_1G - 1) == 0 && rem >= SIZE_1G {
                (1, SIZE_1G)
            } else if huge && (v | p) & (SIZE_2M - 1) == 0 && rem >= SIZE_2M {
                (2, SIZE_2M)
            } else {
                (3, PAGE_SIZE)
            };
            if let Err(e) = self.map_one(v, p, level, attrs) {
                if off > 0 {
                    let _ = self.unmap(VirtAddr::new(va), off, |_, _| {});
                }
                return Err(e);
            }
            off += size;
        }
        core::sync::atomic::fence(Ordering::Release);
        Ok(())
    }

    /// Unmaps every mapped page in `[va, va+len)`, calling `f(va, pa)` for each removed leaf
    /// (block leaves report their base). Unmapped holes are skipped. Flushes the TLB. In user
    /// tables, tables left empty are freed (after the TLB flush).
    pub fn unmap(
        &mut self,
        va: VirtAddr,
        len: usize,
        mut f: impl FnMut(VirtAddr, PhysAddr),
    ) -> Result<(), MapError> {
        let (start, end) = (va.as_usize(), va.as_usize() + len);
        if (start | len) & (PAGE_SIZE - 1) != 0 {
            return Err(MapError::Misaligned);
        }
        let npages = len / PAGE_SIZE;
        let mut v = start;
        let mut freed = 0u64;
        let mut result = Ok(());
        // A21-6a: up to UNMAP_BATCH (va, entry) pairs, on the stack (no heap: the heap may map
        // pages while the kernel_space lock is held). Callbacks run only after the batch was
        // flushed on every CPU, because callers free the frame inside the callback.
        let mut batch = [(0usize, 0u64); UNMAP_BATCH];
        let mut nb = 0usize;
        while v < end {
            match self.walk_or_hole(v) {
                Err(span) => v = (v & !(span - 1)).saturating_add(span),
                Ok((table, idx, level)) => {
                    let size = PAGE_SIZE << (9 * (3 - level));
                    if v & (size - 1) != 0 || v + size > end {
                        result = Err(MapError::BlockConflict);
                        break;
                    }
                    let e = read_entry(table, idx);
                    write_entry(table, idx, 0);
                    if !self.kernel {
                        self.release_path(v, level, &mut freed);
                    }
                    if npages <= TLB_FLUSH_ALL_THRESHOLD {
                        // Small range: every leaf is a 4 KiB page (a block would not fit).
                        batch[nb] = (v, e);
                        nb += 1;
                        if nb == UNMAP_BATCH {
                            self.drain_unmap_batch(&batch[..nb], &mut f);
                            nb = 0;
                        }
                    } else {
                        f(VirtAddr::new(v), PhysAddr::new((e & ADDR_MASK) as usize));
                    }
                    v += size;
                }
            }
        }
        if npages > TLB_FLUSH_ALL_THRESHOLD {
            self.flush_all();
        } else {
            self.drain_unmap_batch(&batch[..nb], &mut f);
        }
        // No CPU can walk through the unlinked tables any more.
        while freed != 0 {
            let next = read_entry(freed, 0);
            kpage::free(PhysAddr::new(freed as usize), Use::PageTable);
            freed = next;
        }
        result
    }

    /// Changes the attributes of every mapped page in `[va, va+len)`.
    pub fn protect(&mut self, va: VirtAddr, len: usize, flags: MapFlags) -> Result<(), MapError> {
        let (start, end) = (va.as_usize(), va.as_usize() + len);
        if (start | len) & (PAGE_SIZE - 1) != 0 {
            return Err(MapError::Misaligned);
        }
        let attrs = self.leaf_attrs(flags);
        let npages = len / PAGE_SIZE;
        let mut v = start;
        while v < end {
            match self.walk(v) {
                None => return Err(MapError::NotMapped),
                Some((table, idx, level)) => {
                    let size = PAGE_SIZE << (9 * (3 - level));
                    if v & (size - 1) != 0 || v + size > end {
                        return Err(MapError::BlockConflict);
                    }
                    let e = read_entry(table, idx);
                    let keep = ADDR_MASK | PS;
                    write_entry(table, idx, (e & keep) | attrs);
                    if npages <= TLB_FLUSH_ALL_THRESHOLD {
                        self.flush_page(v);
                    }
                    v += size;
                }
            }
        }
        if npages > TLB_FLUSH_ALL_THRESHOLD {
            self.flush_all();
        }
        Ok(())
    }

    /// Number of 4 KiB pages mapped in `[va, va+len)` (empty subtrees skipped whole).
    pub fn count_mapped(&self, va: VirtAddr, len: usize) -> usize {
        let (mut v, end) = (va.as_usize(), va.as_usize() + len);
        let mut n = 0;
        while v < end {
            match self.walk_or_hole(v) {
                Err(span) => v = (v & !(span - 1)).saturating_add(span),
                Ok((_, _, level)) => {
                    let size = PAGE_SIZE << (9 * (3 - level));
                    let next = ((v & !(size - 1)) + size).min(end);
                    n += (next - v) / PAGE_SIZE;
                    v = next;
                }
            }
        }
        n
    }

    /// Physical address and attributes `va` maps to.
    pub fn translate(&self, va: VirtAddr) -> Option<(PhysAddr, MapFlags)> {
        let v = va.as_usize();
        let (table, idx, level) = self.walk(v)?;
        let e = read_entry(table, idx);
        let size = PAGE_SIZE << (9 * (3 - level));
        let pa = (e & ADDR_MASK) as usize & !(size - 1);
        Some((PhysAddr::new(pa + (v & (size - 1))), Self::decode_flags(e)))
    }

    /// Flushes one page on this CPU only.
    fn flush_page_local(&self, va: usize) {
        let current = cpu::read_cr3() & ADDR_MASK == self.root.as_usize() as u64;
        if self.kernel || current || !PCID_ON.load(Ordering::Relaxed) {
            // SAFETY: TLB maintenance only. Also right for a user table that is not loaded:
            // without PCID a CR3 switch already dropped its entries.
            unsafe { asm!("invlpg [{0}]", in(reg) va, options(nostack, preserves_flags)) };
        } else {
            invpcid(0, self.asid as u64 & PCID_MASK, va as u64);
        }
    }

    fn flush_page(&self, va: usize) {
        self.flush_page_local(va);
        // A21-5: the other CPUs may cache this translation too.
        sh_broadcast(SH_PAGE, self.asid, self.kernel, va);
    }

    /// Flushes `n` consecutive pages from `va`: locally one by one, on the other CPUs with a
    /// single broadcast (A21-6a).
    fn flush_range(&self, va: usize, n: usize) {
        for i in 0..n {
            self.flush_page_local(va + i * PAGE_SIZE);
        }
        sh_broadcast_n(SH_PAGE, self.asid, self.kernel, va, n);
    }

    /// Flushes the pages of an unmap batch (ascending VAs, at most one small range) on every
    /// CPU and only then reports them to the callback.
    fn drain_unmap_batch(&self, batch: &[(usize, u64)], f: &mut impl FnMut(VirtAddr, PhysAddr)) {
        let (Some(first), Some(last)) = (batch.first(), batch.last()) else {
            return;
        };
        self.flush_range(first.0, (last.0 - first.0) / PAGE_SIZE + 1);
        for &(v, e) in batch {
            f(VirtAddr::new(v), PhysAddr::new((e & ADDR_MASK) as usize));
        }
    }

    fn flush_all(&self) {
        if self.kernel {
            flush_tlb_all();
            sh_broadcast(SH_ALL, 0, true, 0);
        } else {
            flush_tlb_asid(self.asid);
        }
    }

    fn free_tables(table: u64, level: usize, user_only: bool) {
        if level < 3 {
            let n = if level == 0 && user_only { ENTRIES / 2 } else { ENTRIES };
            for i in 0..n {
                let e = read_entry(table, i);
                if e & P != 0 && e & PS == 0 {
                    Self::free_tables(e & ADDR_MASK, level + 1, user_only);
                }
            }
        }
        kpage::free(PhysAddr::new((table & ADDR_MASK) as usize), Use::PageTable);
    }
}

impl Drop for PageTable {
    /// Frees the translation tables (not the mapped frames). The table must not be live in
    /// any CR3 and its PCID must have been flushed. The shared kernel half is left alone.
    fn drop(&mut self) {
        Self::free_tables(self.root.as_usize() as u64, 0, !self.kernel);
    }
}

fn invpcid(kind: u64, pcid: u64, addr: u64) {
    let desc: [u64; 2] = [pcid, addr];
    // SAFETY: INVPCID is only used once `INVPCID_ON` was established (PCID_ON implies it, and
    // the no-PCID paths never call it with kinds 0/1); the descriptor is a valid 16-byte block.
    unsafe {
        asm!("invpcid {0}, [{1}]", in(reg) kind, in(reg) desc.as_ptr(), options(nostack, preserves_flags))
    };
}

/// Invalidates all TLB entries (including global ones) on this CPU.
pub fn flush_tlb_all() {
    if INVPCID_ON.load(Ordering::Relaxed) {
        invpcid(2, 0, 0);
        return;
    }
    let cr4 = cpu::read_cr4();
    // SAFETY: toggling CR4.PGE flushes the whole TLB including global entries; writing CR3
    // with its own value flushes the non-global ones when PGE is off.
    unsafe {
        if cr4 & cpu::CR4_PGE != 0 {
            cpu::write_cr4(cr4 & !cpu::CR4_PGE);
            cpu::write_cr4(cr4);
        } else {
            cpu::write_cr3(cpu::read_cr3());
        }
    }
}

/// Invalidates all non-global TLB entries tagged with `asid` on this CPU.
pub fn flush_tlb_asid_local(asid: u16) {
    if PCID_ON.load(Ordering::Relaxed) {
        invpcid(1, asid as u64 & PCID_MASK, 0);
    } else {
        // SAFETY: reloading CR3 flushes every non-global entry.
        unsafe { cpu::write_cr3(cpu::read_cr3()) };
    }
}

/// Switches to the address space whose CR3 value is `cr3` (a [`PageTable::cr3`] value). The
/// kernel half is identical in every table, so the running code stays mapped.
pub fn set_user_root(cr3: u64) {
    let v = if PCID_ON.load(Ordering::Relaxed) {
        cr3 | CR3_NOFLUSH
    } else {
        cr3 & !PCID_MASK
    };
    // SAFETY: the caller hands the CR3 value of a live table that shares the kernel half.
    unsafe { cpu::write_cr3(v) };
}

/// CR3 of the address space currently loaded (PCID included, never the no-flush bit).
pub fn user_root() -> u64 {
    cpu::read_cr3()
}

/// Loads the final kernel table (flushing the whole TLB, global entries too).
///
/// # Safety
/// The new table must map the running kernel image, stack and per-CPU data at the same
/// virtual addresses as the current one, and must have been sealed.
pub unsafe fn set_kernel_root(cr3: u64) {
    // SAFETY: guaranteed by the caller.
    unsafe { cpu::write_cr3(cr3 & !CR3_NOFLUSH) };
}

/// Number of address-space id bits (PCID is 12 bits). The id allocator needs them even on CPUs
/// without PCID, where they only name an address space.
pub fn asid_bits() -> u32 {
    12
}

/// Decides, on the boot CPU, which paging features to use. Call before the first
/// [`init_cpu`].
pub fn init_boot() {
    let c1 = cpu::cpuid(1, 0);
    let (pcid, invpcid_ok) = if cpu::cpuid_max(0) >= 7 {
        (c1.ecx & (1 << 17) != 0, cpu::cpuid(7, 0).ebx & (1 << 10) != 0)
    } else {
        (false, false)
    };
    INVPCID_ON.store(invpcid_ok, Ordering::Relaxed);
    PCID_ON.store(pcid && invpcid_ok, Ordering::Relaxed);
    let ext = cpu::cpuid_max(0x8000_0000);
    HUGE_1G.store(
        ext >= 0x8000_0001 && cpu::cpuid(0x8000_0001, 0).edx & (1 << 26) != 0,
        Ordering::Relaxed,
    );
}

/// Per-CPU paging setup: global pages and, if used, PCID.
pub fn init_cpu() {
    init_pat();
    // SAFETY: PGE/PCIDE only change TLB tagging; CR3[11:0] is 0 here (boot tables), which
    // PCIDE requires when it is set.
    unsafe {
        let mut cr4 = cpu::read_cr4() | cpu::CR4_PGE;
        if PCID_ON.load(Ordering::Relaxed) {
            cr4 |= cpu::CR4_PCIDE;
        }
        cpu::write_cr4(cr4);
    }
}

pub fn pcid_enabled() -> bool {
    PCID_ON.load(Ordering::Relaxed)
}

/// Reprograms PAT entry 1 (PWT only, otherwise unused) from write-through to write-combining.
/// Runs on every CPU; a no-op without PAT (CPUID.1:EDX bit 16).
fn init_pat() {
    use crate::arch::cpu::{has_feature_edx1, rdmsr, wrmsr};
    const IA32_PAT: u32 = 0x277;
    if !has_feature_edx1(16) {
        return;
    }
    let pat = (rdmsr(IA32_PAT) & !0xff00) | 0x0100;
    // SAFETY: IA32_PAT exists when CPUID reports PAT; entry 1 is not used by any mapping
    // (the kernel maps with PCD, PCD|PWT or neither), so changing it is harmless.
    unsafe { wrmsr(IA32_PAT, pat) };
    PAT_WC.store(true, core::sync::atomic::Ordering::Relaxed);
}


// ---- TLB shootdown (A21-5) ----------------------------------------------------------------
// One request at a time (SH_BUSY). The initiator flushes locally, publishes the request, sends
// `Ipi::TlbShootdown` to every other online CPU and waits until each cleared its bit in
// SH_PENDING. Whoever waits (for SH_BUSY or for the acks) keeps servicing its own pending bit
// (`sh_poll`), and so does every `SpinLock` spin loop, so two CPUs that shoot at each other with
// IRQs masked cannot deadlock. Known gap: a CPU that already runs on the final tables but is not
// yet `online` is not targeted (it only caches what it touched in that window).
use core::sync::atomic::{AtomicU32 as ShU32, AtomicU64 as ShU64};

const SH_PAGE: u32 = 1;
const SH_ASID: u32 = 2;
const SH_ALL: u32 = 3;
static SH_BUSY: AtomicBool = AtomicBool::new(false);
static SH_PENDING: ShU32 = ShU32::new(0);
static SH_KIND: ShU32 = ShU32::new(0);
static SH_ASID_V: ShU32 = ShU32::new(0);
static SH_GLOBAL: ShU32 = ShU32::new(0);
static SH_VA: ShU64 = ShU64::new(0);
/// Pages in an `SH_PAGE` request (A21-6a); 1 for a single page.
static SH_LEN: ShU32 = ShU32::new(1);
/// Pages per `unmap` batch: one shootdown round trip per this many pages.
const UNMAP_BATCH: usize = 16;

/// Local TLB maintenance for the published request, if this CPU still owes an ack.
fn sh_service() {
    let bit = 1u32 << crate::percpu::id();
    if SH_PENDING.load(Ordering::Acquire) & bit == 0 {
        return;
    }
    match SH_KIND.load(Ordering::Acquire) {
        SH_PAGE => {
            let base = SH_VA.load(Ordering::Relaxed) as usize;
            let len = SH_LEN.load(Ordering::Relaxed).max(1) as usize;
            let pcid = PCID_ON.load(Ordering::Relaxed) && SH_GLOBAL.load(Ordering::Relaxed) == 0;
            let asid = SH_ASID_V.load(Ordering::Relaxed) as u64 & PCID_MASK;
            for i in 0..len {
                let va = base + i * PAGE_SIZE;
                // SAFETY: TLB maintenance only.
                unsafe { asm!("invlpg [{0}]", in(reg) va, options(nostack, preserves_flags)) };
                if pcid {
                    invpcid(0, asid, va as u64);
                }
            }
        }
        SH_ASID => flush_tlb_asid_local(SH_ASID_V.load(Ordering::Relaxed) as u16),
        _ => flush_tlb_all(),
    }
    SH_PENDING.fetch_and(!bit, Ordering::Release);
}

/// Cheap check used by spin loops: serve a pending shootdown request, if any.
#[inline]
pub fn poll_shootdown() {
    if SH_PENDING.load(Ordering::Relaxed) != 0 {
        sh_service();
    }
}

/// `Ipi::TlbShootdown` handler (IRQ context).
pub fn shootdown_ipi() {
    sh_service();
}

fn sh_broadcast(kind: u32, asid: u16, global: bool, va: usize) {
    sh_broadcast_n(kind, asid, global, va, 1);
}

fn sh_broadcast_n(kind: u32, asid: u16, global: bool, va: usize, len: usize) {
    if crate::percpu::online_count() <= 1 {
        return;
    }
    let _irq = crate::sync::irq::IrqGuard::new();
    while SH_BUSY
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        poll_shootdown();
        core::hint::spin_loop();
    }
    let me = crate::percpu::id();
    let mut mask = 0u32;
    for c in crate::percpu::online_cpus() {
        if c.id() != me {
            mask |= 1 << c.id();
        }
    }
    SH_KIND.store(kind, Ordering::Relaxed);
    SH_ASID_V.store(asid as u32, Ordering::Relaxed);
    SH_GLOBAL.store(global as u32, Ordering::Relaxed);
    SH_VA.store(va as u64, Ordering::Relaxed);
    SH_LEN.store(len as u32, Ordering::Relaxed);
    SH_PENDING.store(mask, Ordering::SeqCst);
    for c in crate::percpu::online_cpus() {
        if c.id() != me {
            crate::irq::send_ipi(c.id(), crate::irq::Ipi::TlbShootdown);
        }
    }
    let t0 = crate::time::now_ns();
    while SH_PENDING.load(Ordering::Acquire) != 0 {
        poll_shootdown();
        core::hint::spin_loop();
        if crate::time::now_ns() - t0 > 5_000_000_000 {
            panic!(
                "tlb shootdown: CPU mask {:#x} did not acknowledge within 5 s",
                SH_PENDING.load(Ordering::Relaxed)
            );
        }
    }
    SH_BUSY.store(false, Ordering::Release);
}

/// Invalidates all non-global TLB entries tagged with `asid` on every online CPU.
pub fn flush_tlb_asid(asid: u16) {
    flush_tlb_asid_local(asid);
    sh_broadcast(SH_ASID, asid, false, 0);
}
