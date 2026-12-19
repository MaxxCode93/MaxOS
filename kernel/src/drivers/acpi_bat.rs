//! Generic ACPI/AML battery (`PNP0C0A`) and AC adapter (`ACPI0003`) reader.
//!
//! Reads `acpi,rsdp` from `/chosen`, copies `DSDT` + `SSDT`s into kernel memory at boot,
//! indexes the AML namespace (`Device`, `Scope`, `Name`, `Method`, `OperationRegion`, `Field`),
//! discovers EC I/O ports (`ECDT` or `PNP0C09._CRS`, defaulting to `0x62`/`0x66`), and evaluates
//! `_STA`, `_BIF`/`_BIX`, `_BST`, and `_PSR` using a bounded AML interpreter.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::mm::addr::PhysAddr;
use crate::sync::SpinLock;
use crate::info;

const MAX_TABLE_LEN: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 16;
const MAX_STEPS: usize = 16_384;

#[derive(Clone, Debug)]
enum Val {
    Uninit,
    Int(u64),
    Str(String),
    Buf(Vec<u8>),
    Pkg(Vec<Val>),
}

impl Val {
    fn as_u64(&self) -> u64 {
        match self {
            Val::Int(v) => *v,
            Val::Buf(b) => {
                let mut v = 0u64;
                for (i, &byte) in b.iter().take(8).enumerate() {
                    v |= (byte as u64) << (i * 8);
                }
                v
            }
            _ => 0,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct OpRegion {
    space: u8,
    offset: u64,
    len: u64,
}

#[derive(Clone, Debug)]
struct FieldDef {
    region: String,
    index_reg: Option<(String, String)>,
    bit_off: u32,
    bit_len: u32,
    access_bits: u8,
}

#[derive(Clone, Copy, Debug)]
struct MethodDef {
    table: usize,
    start: usize,
    end: usize,
    args: u8,
}

#[derive(Clone, Debug)]
enum Obj {
    Const(Val),
    Region(OpRegion),
    Field(FieldDef),
    Method(MethodDef),
    Alias(String),
    Device,
}

struct AcpiState {
    tables: Vec<Vec<u8>>,
    ns: BTreeMap<String, Obj>,
    ec_data: u16,
    ec_cmd: u16,
    batteries: Vec<String>,
    ac_adapters: Vec<String>,
}

static STATE: SpinLock<Option<AcpiState>> = SpinLock::new(None);

fn le16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn le32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn le64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes([
        b[o],
        b[o + 1],
        b[o + 2],
        b[o + 3],
        b[o + 4],
        b[o + 5],
        b[o + 6],
        b[o + 7],
    ])
}

fn checksum_ok(b: &[u8]) -> bool {
    b.iter().fold(0u8, |a, &x| a.wrapping_add(x)) == 0
}

unsafe fn phys_slice<'a>(pa: u64, len: usize) -> &'a [u8] {
    let va = PhysAddr::new(pa as usize).to_virt().as_ptr::<u8>();
    // SAFETY: caller validated ACPI physical address and bounded length inside direct-mapped ACPI memory.
    unsafe { core::slice::from_raw_parts(va, len) }
}

fn copy_sdt(pa: u64) -> Option<Vec<u8>> {
    if pa == 0 {
        return None;
    }
    // SAFETY: ACPI SDT header is at least 36 bytes at firmware physical address `pa`.
    let hdr = unsafe { phys_slice(pa, 36) };
    let len = le32(hdr, 4) as usize;
    if len < 36 || len > MAX_TABLE_LEN {
        return None;
    }
    // SAFETY: `len` was read from the SDT header and bounded to `MAX_TABLE_LEN`.
    let full = unsafe { phys_slice(pa, len) };
    if !checksum_ok(full) {
        return None;
    }
    Some(full.to_vec())
}

fn eisa_id_str(id: u32) -> String {
    // ACPI compressed EISA ID (big-endian compressed 3-letter vendor + 4 hex digits).
    let b = id.to_le_bytes();
    let v0 = (((b[0] >> 2) & 0x1f) + b'@') as char;
    let v1 = ((((b[0] & 0x03) << 3) | ((b[1] >> 5) & 0x07)) + b'@') as char;
    let v2 = ((b[1] & 0x1f) + b'@') as char;
    let hex = |n: u8| -> char {
        let n = n & 0x0f;
        if n < 10 { (b'0' + n) as char } else { (b'A' + n - 10) as char }
    };
    let mut s = String::with_capacity(7);
    s.push(v0);
    s.push(v1);
    s.push(v2);
    s.push(hex(b[2] >> 4));
    s.push(hex(b[2]));
    s.push(hex(b[3] >> 4));
    s.push(hex(b[3]));
    s
}

fn aml_pkglen(d: &[u8], p: usize) -> Option<(usize, usize)> {
    let b0 = *d.get(p)? as usize;
    let n = b0 >> 6;
    if p + 1 + n > d.len() {
        return None;
    }
    if n == 0 {
        return Some((b0 & 0x3f, 1));
    }
    let mut len = b0 & 0x0f;
    for i in 0..n {
        len |= (*d.get(p + 1 + i)? as usize) << (4 + i * 8);
    }
    Some((len, 1 + n))
}

fn is_name_char(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'
}

fn read_nameseg(d: &[u8], p: &mut usize) -> Option<String> {
    if *p + 4 > d.len() {
        return None;
    }
    let seg = &d[*p..*p + 4];
    if !seg.iter().all(|&b| is_name_char(b)) {
        return None;
    }
    *p += 4;
    core::str::from_utf8(seg).ok().map(String::from)
}

#[derive(Clone, Debug)]
struct NamePath {
    rooted: bool,
    up: usize,
    segs: Vec<String>,
}

fn read_namestring(d: &[u8], p: &mut usize) -> Option<NamePath> {
    let mut rooted = false;
    let mut up = 0;
    while let Some(&b) = d.get(*p) {
        if b == b'\\' {
            rooted = true;
            *p += 1;
            break;
        } else if b == b'^' {
            up += 1;
            *p += 1;
        } else {
            break;
        }
    }
    let b = *d.get(*p)?;
    let mut segs = Vec::new();
    match b {
        0x00 => {
            *p += 1;
        }
        0x2E => {
            *p += 1;
            segs.push(read_nameseg(d, p)?);
            segs.push(read_nameseg(d, p)?);
        }
        0x2F => {
            *p += 1;
            let count = *d.get(*p)? as usize;
            *p += 1;
            for _ in 0..count {
                segs.push(read_nameseg(d, p)?);
            }
        }
        _ => {
            segs.push(read_nameseg(d, p)?);
        }
    }
    Some(NamePath { rooted, up, segs })
}

fn join_scope(scope: &str, name: &NamePath) -> String {
    let mut parts: Vec<&str> = if name.rooted || scope == "\\" {
        Vec::new()
    } else {
        scope.trim_start_matches('\\').split('.').filter(|s| !s.is_empty()).collect()
    };
    for _ in 0..name.up {
        parts.pop();
    }
    let mut out = String::from("\\");
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        out.push_str(part);
    }
    for seg in &name.segs {
        if out.len() > 1 {
            out.push('.');
        }
        out.push_str(seg);
    }
    out
}

fn parent_scope(path: &str) -> &str {
    if path == "\\" {
        return "\\";
    }
    match path.rfind('.') {
        Some(i) => &path[..i],
        None => "\\",
    }
}

fn resolve_name(ns: &BTreeMap<String, Obj>, scope: &str, name: &NamePath) -> Option<String> {
    if name.rooted || name.up > 0 || name.segs.len() > 1 {
        let full = join_scope(scope, name);
        return ns.contains_key(&full).then_some(full);
    }
    let Some(seg) = name.segs.first() else {
        return Some(String::from("\\"));
    };
    let mut cur = scope;
    loop {
        let cand = if cur == "\\" {
            alloc::format!("\\{seg}")
        } else {
            alloc::format!("{cur}.{seg}")
        };
        if ns.contains_key(&cand) {
            return Some(cand);
        }
        if cur == "\\" {
            break;
        }
        cur = parent_scope(cur);
    }
    None
}

fn parse_const_data(d: &[u8], p: &mut usize) -> Option<Val> {
    let op = *d.get(*p)?;
    *p += 1;
    match op {
        0x00 => Some(Val::Int(0)),
        0x01 => Some(Val::Int(1)),
        0xFF => Some(Val::Int(u64::MAX)),
        0x0A => {
            let v = *d.get(*p)? as u64;
            *p += 1;
            Some(Val::Int(v))
        }
        0x0B => {
            if *p + 2 > d.len() {
                return None;
            }
            let v = le16(d, *p) as u64;
            *p += 2;
            Some(Val::Int(v))
        }
        0x0C => {
            if *p + 4 > d.len() {
                return None;
            }
            let v = le32(d, *p) as u64;
            *p += 4;
            Some(Val::Int(v))
        }
        0x0E => {
            if *p + 8 > d.len() {
                return None;
            }
            let v = le64(d, *p);
            *p += 8;
            Some(Val::Int(v))
        }
        0x0D => {
            let start = *p;
            while *p < d.len() && d[*p] != 0 {
                *p += 1;
            }
            let s = core::str::from_utf8(&d[start..*p]).ok().map(String::from)?;
            if *p < d.len() {
                *p += 1;
            }
            Some(Val::Str(s))
        }
        0x11 => {
            // BufferOp: PkgLength + BufferSize + bytes
            let (plen, pb) = aml_pkglen(d, *p)?;
            let end = (*p + plen).min(d.len());
            let mut q = *p + pb;
            let sz = parse_const_data(d, &mut q).map(|v| v.as_u64() as usize).unwrap_or(0);
            let avail = end.saturating_sub(q);
            let mut buf = vec![0u8; sz.max(avail)];
            if avail > 0 {
                buf[..avail].copy_from_slice(&d[q..end]);
            }
            buf.truncate(sz.max(avail));
            *p = end;
            Some(Val::Buf(buf))
        }
        0x12 => {
            // PackageOp: PkgLength + NumElements + elements
            let (plen, pb) = aml_pkglen(d, *p)?;
            let end = (*p + plen).min(d.len());
            let mut q = *p + pb;
            let num = *d.get(q)? as usize;
            q += 1;
            let mut elems = Vec::with_capacity(num.min(64));
            for _ in 0..num {
                if q >= end {
                    break;
                }
                if let Some(v) = parse_const_data(d, &mut q) {
                    elems.push(v);
                } else {
                    break;
                }
            }
            *p = end;
            Some(Val::Pkg(elems))
        }
        _ => None,
    }
}

fn parse_field_list(
    d: &[u8],
    mut p: usize,
    end: usize,
    scope: &str,
    region: &str,
    index_reg: Option<&(String, String)>,
    flags: u8,
    ns: &mut BTreeMap<String, Obj>,
) {
    let access_bits = match flags & 0x0F {
        1 => 8,
        2 => 16,
        3 => 32,
        4 => 64,
        _ => 8,
    };
    let mut bit_off = 0u32;
    while p < end {
        let b = d[p];
        match b {
            0x00 => {
                // ReservedField
                p += 1;
                let Some((bits, pb)) = aml_pkglen(d, p) else { break };
                p += pb;
                bit_off = bit_off.saturating_add(bits as u32);
            }
            0x01 => {
                // AccessField
                p = (p + 3).min(end);
            }
            0x02 => {
                // ConnectField
                p += 1;
                if p < end && d[p] == 0x11 {
                    let _ = parse_const_data(d, &mut p);
                } else {
                    let _ = read_namestring(d, &mut p);
                }
            }
            0x03 => {
                // ExtendedAccessField
                p = (p + 4).min(end);
            }
            _ => {
                let Some(seg) = read_nameseg(d, &mut p) else { break };
                let Some((bits, pb)) = aml_pkglen(d, p) else { break };
                p += pb;
                let path = if scope == "\\" {
                    alloc::format!("\\{seg}")
                } else {
                    alloc::format!("{scope}.{seg}")
                };
                ns.insert(
                    path,
                    Obj::Field(FieldDef {
                        region: String::from(region),
                        index_reg: index_reg.cloned(),
                        bit_off,
                        bit_len: bits as u32,
                        access_bits,
                    }),
                );
                bit_off = bit_off.saturating_add(bits as u32);
            }
        }
    }
}

fn scan_aml(
    tables: &[Vec<u8>],
    tidx: usize,
    mut p: usize,
    end: usize,
    scope: &str,
    ns: &mut BTreeMap<String, Obj>,
) {
    let d = &tables[tidx];
    while p < end {
        let op = d[p];
        match op {
            0x10 => {
                // ScopeOp
                p += 1;
                let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                let block_end = (p + plen).min(end);
                let mut q = p + pb;
                if let Some(np) = read_namestring(d, &mut q) {
                    let new_scope = join_scope(scope, &np);
                    scan_aml(tables, tidx, q, block_end, &new_scope, ns);
                }
                p = block_end;
            }
            0x14 => {
                // MethodOp
                p += 1;
                let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                let block_end = (p + plen).min(end);
                let mut q = p + pb;
                if let Some(np) = read_namestring(d, &mut q)
                    && q < block_end
                {
                    let flags = d[q];
                    q += 1;
                    let path = join_scope(scope, &np);
                    ns.insert(
                        path,
                        Obj::Method(MethodDef {
                            table: tidx,
                            start: q,
                            end: block_end,
                            args: flags & 0x07,
                        }),
                    );
                }
                p = block_end;
            }
            0x08 => {
                // NameOp
                p += 1;
                let mut q = p;
                if let Some(np) = read_namestring(d, &mut q)
                    && let Some(val) = parse_const_data(d, &mut q)
                {
                    let path = join_scope(scope, &np);
                    ns.insert(path, Obj::Const(val));
                    p = q;
                }
            }
            0x06 => {
                // AliasOp
                p += 1;
                let mut q = p;
                if let Some(src) = read_namestring(d, &mut q)
                    && let Some(dst) = read_namestring(d, &mut q)
                {
                    let src_path = resolve_name(ns, scope, &src).unwrap_or_else(|| join_scope(scope, &src));
                    let dst_path = join_scope(scope, &dst);
                    ns.insert(dst_path, Obj::Alias(src_path));
                    p = q;
                }
            }
            0x5B if p + 1 < end => {
                let ext = d[p + 1];
                match ext {
                    0x82 | 0x83 | 0x85 => {
                        // DeviceOp / ProcessorOp / ThermalZoneOp
                        p += 2;
                        let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                        let block_end = (p + plen).min(end);
                        let mut q = p + pb;
                        if let Some(np) = read_namestring(d, &mut q) {
                            if ext == 0x83 {
                                q = (q + 6).min(block_end);
                            }
                            let dev_path = join_scope(scope, &np);
                            if ext == 0x82 {
                                ns.entry(dev_path.clone()).or_insert(Obj::Device);
                            }
                            scan_aml(tables, tidx, q, block_end, &dev_path, ns);
                        }
                        p = block_end;
                    }
                    0x80 => {
                        // OpRegionOp
                        p += 2;
                        let mut q = p;
                        if let Some(np) = read_namestring(d, &mut q)
                            && q < end
                        {
                            let space = d[q];
                            q += 1;
                            let off = parse_const_data(d, &mut q).map(|v| v.as_u64()).unwrap_or(0);
                            let len = parse_const_data(d, &mut q).map(|v| v.as_u64()).unwrap_or(0);
                            let path = join_scope(scope, &np);
                            ns.insert(path, Obj::Region(OpRegion { space, offset: off, len }));
                            p = q;
                        }
                    }
                    0x81 => {
                        // FieldOp
                        p += 2;
                        let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                        let block_end = (p + plen).min(end);
                        let mut q = p + pb;
                        if let Some(np) = read_namestring(d, &mut q)
                            && q < block_end
                        {
                            let flags = d[q];
                            q += 1;
                            let reg = resolve_name(ns, scope, &np).unwrap_or_else(|| join_scope(scope, &np));
                            parse_field_list(d, q, block_end, scope, &reg, None, flags, ns);
                        }
                        p = block_end;
                    }
                    0x86 => {
                        // IndexFieldOp
                        p += 2;
                        let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                        let block_end = (p + plen).min(end);
                        let mut q = p + pb;
                        if let Some(idx_np) = read_namestring(d, &mut q)
                            && let Some(dat_np) = read_namestring(d, &mut q)
                            && q < block_end
                        {
                            let flags = d[q];
                            q += 1;
                            let idx_path = resolve_name(ns, scope, &idx_np)
                                .unwrap_or_else(|| join_scope(scope, &idx_np));
                            let dat_path = resolve_name(ns, scope, &dat_np)
                                .unwrap_or_else(|| join_scope(scope, &dat_np));
                            parse_field_list(
                                d,
                                q,
                                block_end,
                                scope,
                                "",
                                Some(&(idx_path, dat_path)),
                                flags,
                                ns,
                            );
                        }
                        p = block_end;
                    }
                    _ => p += 2,
                }
            }
            _ => p += 1,
        }
    }
}

fn parse_crs_io_ports(buf: &[u8]) -> Option<(u16, u16)> {
    let mut ports = [0u16; 4];
    let mut count = 0usize;
    let mut i = 0usize;
    while i < buf.len() {
        let tag = buf[i];
        if tag & 0x80 == 0 {
            let len = (tag & 0x07) as usize;
            let name = (tag >> 3) & 0x0F;
            if name == 0x08 && len >= 7 && i + 1 + len <= buf.len() {
                // I/O Port Descriptor: min_base at +2..+4
                let port = le16(buf, i + 2);
                if count < ports.len() {
                    ports[count] = port;
                    count += 1;
                }
            } else if name == 0x0F {
                break; // End Tag
            }
            i += 1 + len;
        } else {
            if i + 3 > buf.len() {
                break;
            }
            let len = le16(buf, i + 1) as usize;
            i += 3 + len;
        }
    }
    if count >= 2 {
        Some((ports[0], ports[1]))
    } else {
        None
    }
}

fn hid_matches(val: &Val, target: &str) -> bool {
    match val {
        Val::Str(s) => s == target,
        Val::Int(v) => eisa_id_str(*v as u32) == target,
        _ => false,
    }
}

/// Validate only VirtualBox's documented battery IndexField, not arbitrary AML I/O.
/// The caller holds STATE's lock across the index/data pair.
fn vbox_battery_index(st: &AcpiState, f: &FieldDef) -> Option<u32> {
    if !st.tables.iter().any(|t| t.len() >= 16 && &t[..4] == b"DSDT" && &t[10..16] == b"VBOX  ") {
        return None;
    }
    let (idx, dat) = f.index_reg.as_ref()?;
    if !st.batteries.iter().any(|dev| {
        idx == &alloc::format!("{dev}.IDX0") && dat == &alloc::format!("{dev}.DAT0")
    }) || f.access_bits != 32 || f.bit_len != 32 || f.bit_off % 32 != 0 || f.bit_off > 14 * 32 {
        return None;
    }
    let (Some(Obj::Field(index)), Some(Obj::Field(data))) = (st.ns.get(idx), st.ns.get(dat)) else {
        return None;
    };
    if index.index_reg.is_some() || data.index_reg.is_some()
        || index.region != data.region || index.bit_off != 0 || data.bit_off != 32
        || index.bit_len != 32 || data.bit_len != 32
        || index.access_bits != 32 || data.access_bits != 32
    {
        return None;
    }
    let Some(Obj::Region(region)) = st.ns.get(&index.region) else { return None };
    if region.space != 1 || region.offset != 0x4040 || region.len != 8 {
        return None;
    }
    Some(f.bit_off / 8)
}

struct Eval<'a> {
    st: &'a AcpiState,
    steps: usize,
    locals: [Val; 8],
    args: [Val; 7],
    scope: String,
    depth: usize,
    /// Mutable scratch copies of `Name` objects (method-local or global packages/buffers).
    names: Vec<(String, Val)>,
}

#[derive(Clone)]
enum Target {
    None,
    Local(usize),
    Arg(usize),
    Field(String),
    /// Method-local `Name(...)` (key = its single segment) or a global package/buffer copied
    /// into the method's scratch space (key = full path), so `Store(x, Index(PKG, n))` works.
    Named(String),
    /// `Index(base, n)` used as a store target.
    Elem(alloc::boxed::Box<Target>, usize),
}

enum Flow {
    None,
    Return(Val),
    Break,
    Continue,
}

impl<'a> Eval<'a> {
    fn lookup(&self, np: &NamePath) -> Option<(String, &'a Obj)> {
        let mut path = resolve_name(&self.st.ns, &self.scope, np)?;
        for _ in 0..4 {
            match self.st.ns.get(&path)? {
                Obj::Alias(next) => path = next.clone(),
                obj => return Some((path, obj)),
            }
        }
        None
    }

    fn read_field(&self, f: &FieldDef) -> u64 {
        let byte_off = (f.bit_off / 8) as u64;
        let bit_shift = f.bit_off % 8;
        let byte_count = ((bit_shift + f.bit_len + 7) / 8).min(8) as usize;

        let mut raw = 0u64;
        if f.index_reg.is_some() {
            let Some(offset) = vbox_battery_index(self.st, f) else { return 0 };
            // VirtualBox detects byte-offset indexing when BAT0._STA's offset (52) is
            // selected. Select it first even when _BST is evaluated before _STA, then
            // use the requested byte offset. Both operations are serialized by STATE.
            crate::arch::cpu::outl(0x4040, 13 * 4);
            crate::arch::cpu::outl(0x4040, offset);
            return crate::arch::cpu::inl(0x4044) as u64;
        }
        let Some(Obj::Region(reg)) = self.st.ns.get(&f.region) else {
            return 0;
        };
        match reg.space {
            0x03 => {
                // EmbeddedControl
                let base = reg.offset + byte_off;
                for i in 0..byte_count {
                    let Some(b) = super::ec::ec_read_raw(self.st.ec_data, self.st.ec_cmd, (base + i as u64) as u8) else {
                        return 0;
                    };
                    raw |= (b as u64) << (i * 8);
                }
            }
            0x01 => {
                // SystemIO (read-only)
                #[cfg(target_arch = "x86_64")]
                {
                    let port = (reg.offset + byte_off) as u16;
                    for i in 0..byte_count {
                        let b = crate::arch::cpu::inb(port.wrapping_add(i as u16));
                        raw |= (b as u64) << (i * 8);
                    }
                }
            }
            0x00 => {
                // SystemMemory: only read if inside copied DSDT/SSDT range? No, avoid arbitrary MMIO.
                let _ = (reg.len, byte_off);
                return 0;
            }
            _ => return 0,
        }
        let shifted = raw >> bit_shift;
        if f.bit_len >= 64 {
            shifted
        } else {
            shifted & ((1u64 << f.bit_len) - 1)
        }
    }

    fn store(&mut self, t: Target, v: Val) {
        match t {
            Target::None | Target::Field(_) => {}
            Target::Local(i) if i < 8 => self.locals[i] = v,
            Target::Arg(i) if i < 7 => self.args[i] = v,
            Target::Named(n) => {
                if let Some(slot) = self.names.iter_mut().find(|(k, _)| *k == n) {
                    slot.1 = v;
                }
            }
            Target::Elem(base, idx) => {
                if let Some(slot) = self.target_slot(&base) {
                    match slot {
                        Val::Pkg(pk) => {
                            if let Some(e) = pk.get_mut(idx) {
                                *e = v;
                            }
                        }
                        Val::Buf(b) => {
                            if let Some(e) = b.get_mut(idx) {
                                *e = v.as_u64() as u8;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn target_slot(&mut self, t: &Target) -> Option<&mut Val> {
        match t {
            Target::Local(i) if *i < 8 => Some(&mut self.locals[*i]),
            Target::Arg(i) if *i < 7 => Some(&mut self.args[*i]),
            Target::Named(n) => self.names.iter_mut().find(|(k, _)| k == n).map(|(_, v)| v),
            _ => None,
        }
    }

    /// A package/buffer operand of `Index` as a store base.
    fn eval_ref(&mut self, d: &[u8], p: &mut usize) -> Target {
        let Some(&b) = d.get(*p) else { return Target::None };
        match b {
            0x60..=0x67 => {
                *p += 1;
                Target::Local((b - 0x60) as usize)
            }
            0x68..=0x6E => {
                *p += 1;
                Target::Arg((b - 0x68) as usize)
            }
            _ => {
                let Some(np) = read_namestring(d, p) else { return Target::None };
                if np.segs.len() == 1 && !np.rooted && np.up == 0 {
                    let seg = &np.segs[0];
                    if self.names.iter().any(|(k, _)| k == seg) {
                        return Target::Named(seg.clone());
                    }
                }
                if let Some((path, Obj::Const(v))) = self.lookup(&np)
                    && matches!(v, Val::Pkg(_) | Val::Buf(_))
                {
                    if !self.names.iter().any(|(k, _)| *k == path) {
                        self.names.push((path.clone(), v.clone()));
                    }
                    return Target::Named(path);
                }
                Target::None
            }
        }
    }

    fn eval_target(&mut self, d: &[u8], p: &mut usize) -> Target {
        let Some(&b) = d.get(*p) else { return Target::None };
        match b {
            0x00 => {
                *p += 1;
                Target::None
            }
            0x60..=0x67 => {
                *p += 1;
                Target::Local((b - 0x60) as usize)
            }
            0x68..=0x6E => {
                *p += 1;
                Target::Arg((b - 0x68) as usize)
            }
            0x88 => {
                // Index(base, n, result) used as a target: store into the element.
                *p += 1;
                let base = self.eval_ref(d, p);
                let idx = self.eval_expr(d, p, d.len()).as_u64() as usize;
                let _ = self.eval_target(d, p);
                match base {
                    Target::None => Target::None,
                    b => Target::Elem(alloc::boxed::Box::new(b), idx),
                }
            }
            _ => {
                if let Some(np) = read_namestring(d, p) {
                    if np.segs.len() == 1 && !np.rooted && np.up == 0 {
                        let seg = &np.segs[0];
                        if self.names.iter().any(|(k, _)| k == seg) {
                            return Target::Named(seg.clone());
                        }
                    }
                    if let Some((path, Obj::Field(_))) = self.lookup(&np) {
                        return Target::Field(path);
                    }
                }
                Target::None
            }
        }
    }

    fn eval_expr(&mut self, d: &[u8], p: &mut usize, end: usize) -> Val {
        if self.steps >= MAX_STEPS || *p >= end {
            return Val::Uninit;
        }
        self.steps += 1;
        let op = d[*p];
        *p += 1;
        match op {
            0x00 => Val::Int(0),
            0x01 => Val::Int(1),
            0xFF => Val::Int(u64::MAX),
            0x0A => {
                let v = d.get(*p).copied().unwrap_or(0) as u64;
                *p = (*p + 1).min(end);
                Val::Int(v)
            }
            0x0B => {
                let v = if *p + 2 <= end { le16(d, *p) as u64 } else { 0 };
                *p = (*p + 2).min(end);
                Val::Int(v)
            }
            0x0C => {
                let v = if *p + 4 <= end { le32(d, *p) as u64 } else { 0 };
                *p = (*p + 4).min(end);
                Val::Int(v)
            }
            0x0E => {
                let v = if *p + 8 <= end { le64(d, *p) } else { 0 };
                *p = (*p + 8).min(end);
                Val::Int(v)
            }
            0x0D => {
                let start = *p;
                while *p < end && d[*p] != 0 {
                    *p += 1;
                }
                let s = core::str::from_utf8(&d[start..*p]).unwrap_or("");
                if *p < end {
                    *p += 1;
                }
                Val::Str(String::from(s))
            }
            0x11 => {
                let Some((plen, pb)) = aml_pkglen(d, *p) else { return Val::Uninit };
                let bend = (*p + plen).min(end);
                *p += pb;
                let sz = self.eval_expr(d, p, bend).as_u64() as usize;
                let avail = bend.saturating_sub(*p);
                let mut buf = vec![0u8; sz.max(avail)];
                if avail > 0 {
                    buf[..avail].copy_from_slice(&d[*p..bend]);
                }
                buf.truncate(sz.max(avail));
                *p = bend;
                Val::Buf(buf)
            }
            0x12 | 0x13 => {
                let Some((plen, pb)) = aml_pkglen(d, *p) else { return Val::Uninit };
                let pend = (*p + plen).min(end);
                *p += pb;
                let num = if op == 0x12 {
                    d.get(*p).copied().unwrap_or(0) as usize
                } else {
                    self.eval_expr(d, p, pend).as_u64() as usize
                };
                if op == 0x12 && *p < pend {
                    *p += 1;
                }
                let mut elems = Vec::with_capacity(num.min(64));
                for _ in 0..num {
                    if *p >= pend {
                        break;
                    }
                    elems.push(self.eval_expr(d, p, pend));
                }
                *p = pend;
                Val::Pkg(elems)
            }
            0x60..=0x67 => self.locals[(op - 0x60) as usize].clone(),
            0x68..=0x6E => self.args[(op - 0x68) as usize].clone(),
            0x70 => {
                // Store
                let v = self.eval_expr(d, p, end);
                let t = self.eval_target(d, p);
                self.store(t, v.clone());
                v
            }
            0x72 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a.wrapping_add(b));
                self.store(t, r.clone());
                r
            }
            0x74 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a.wrapping_sub(b));
                self.store(t, r.clone());
                r
            }
            0x75 => {
                let t = self.eval_target(d, p);
                let cur = match &t {
                    Target::Local(i) => self.locals[*i].as_u64(),
                    Target::Arg(i) => self.args[*i].as_u64(),
                    _ => 0,
                };
                let r = Val::Int(cur.wrapping_add(1));
                self.store(t, r.clone());
                r
            }
            0x76 => {
                let t = self.eval_target(d, p);
                let cur = match &t {
                    Target::Local(i) => self.locals[*i].as_u64(),
                    Target::Arg(i) => self.args[*i].as_u64(),
                    _ => 0,
                };
                let r = Val::Int(cur.wrapping_sub(1));
                self.store(t, r.clone());
                r
            }
            0x77 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a.wrapping_mul(b));
                self.store(t, r.clone());
                r
            }
            0x78 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let rem_t = self.eval_target(d, p);
                let quo_t = self.eval_target(d, p);
                let (q, rem) = if b == 0 { (0, 0) } else { (a / b, a % b) };
                self.store(rem_t, Val::Int(rem));
                let r = Val::Int(q);
                self.store(quo_t, r.clone());
                r
            }
            0x79 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a.wrapping_shl(b as u32));
                self.store(t, r.clone());
                r
            }
            0x7A => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a.wrapping_shr(b as u32));
                self.store(t, r.clone());
                r
            }
            0x7B => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a & b);
                self.store(t, r.clone());
                r
            }
            0x7C => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(!(a & b));
                self.store(t, r.clone());
                r
            }
            0x7D => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a | b);
                self.store(t, r.clone());
                r
            }
            0x7E => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(!(a | b));
                self.store(t, r.clone());
                r
            }
            0x7F => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(a ^ b);
                self.store(t, r.clone());
                r
            }
            0x80 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let t = self.eval_target(d, p);
                let r = Val::Int(!a);
                self.store(t, r.clone());
                r
            }
            0x87 => {
                // SizeOf
                let v = self.eval_expr(d, p, end);
                Val::Int(match v {
                    Val::Buf(b) => b.len() as u64,
                    Val::Str(s) => s.len() as u64,
                    Val::Pkg(pk) => pk.len() as u64,
                    _ => 0,
                })
            }
            0x83 => {
                // DerefOf: values are copied, so the element already is the value.
                self.eval_expr(d, p, end)
            }
            0x88 => {
                // Index
                let obj = self.eval_expr(d, p, end);
                let idx = self.eval_expr(d, p, end).as_u64() as usize;
                let t = self.eval_target(d, p);
                let r = match obj {
                    Val::Pkg(pk) => pk.get(idx).cloned().unwrap_or(Val::Uninit),
                    Val::Buf(b) => Val::Int(b.get(idx).copied().unwrap_or(0) as u64),
                    _ => Val::Uninit,
                };
                self.store(t, r.clone());
                r
            }
            0x90 => {
                let a = self.eval_expr(d, p, end).as_u64() != 0;
                let b = self.eval_expr(d, p, end).as_u64() != 0;
                Val::Int(u64::from(a && b))
            }
            0x91 => {
                let a = self.eval_expr(d, p, end).as_u64() != 0;
                let b = self.eval_expr(d, p, end).as_u64() != 0;
                Val::Int(u64::from(a || b))
            }
            0x92 => {
                let a = self.eval_expr(d, p, end).as_u64() == 0;
                Val::Int(u64::from(a))
            }
            0x93 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                Val::Int(u64::from(a == b))
            }
            0x94 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                Val::Int(u64::from(a > b))
            }
            0x95 => {
                let a = self.eval_expr(d, p, end).as_u64();
                let b = self.eval_expr(d, p, end).as_u64();
                Val::Int(u64::from(a < b))
            }
            0x99 => {
                // ToInteger
                let v = self.eval_expr(d, p, end);
                let t = self.eval_target(d, p);
                let r = Val::Int(v.as_u64());
                self.store(t, r.clone());
                r
            }
            0x5B if *p < end => {
                let ext = d[*p];
                *p += 1;
                match ext {
                    0x12 => {
                        // CondRefOf
                        let np_ok = read_namestring(d, p).and_then(|np| self.lookup(&np)).is_some();
                        let _ = self.eval_target(d, p);
                        Val::Int(u64::from(np_ok))
                    }
                    0x23 => {
                        // Acquire(Mutex, Timeout) -> 0 (acquired)
                        let _ = read_namestring(d, p);
                        *p = (*p + 2).min(end);
                        Val::Int(0)
                    }
                    _ => Val::Uninit,
                }
            }
            _ => {
                // Might be a NameString (reference to Const, Field, or Method call)
                *p -= 1;
                let np = read_namestring(d, p);
                if let Some(np) = &np
                    && np.segs.len() == 1
                    && !np.rooted
                    && np.up == 0
                    && let Some((_, v)) = self.names.iter().find(|(k, _)| *k == np.segs[0])
                {
                    return v.clone();
                }
                if let Some(np) = &np
                    && let Some((path, obj)) = self.lookup(np)
                {
                    if let Some((_, v)) = self.names.iter().find(|(k, _)| *k == path) {
                        return v.clone();
                    }
                    match obj {
                        Obj::Const(v) => v.clone(),
                        Obj::Field(f) => Val::Int(self.read_field(f)),
                        Obj::Method(m) => {
                            let mut call_args = [const { Val::Uninit }; 7];
                            for a in call_args.iter_mut().take(m.args as usize) {
                                *a = self.eval_expr(d, p, end);
                            }
                            eval_method(self.st, &path, *m, call_args, self.depth + 1)
                                .unwrap_or(Val::Uninit)
                        }
                        _ => Val::Uninit,
                    }
                } else {
                    *p = end;
                    Val::Uninit
                }
            }
        }
    }

    fn exec_block(&mut self, d: &[u8], mut p: usize, end: usize) -> Flow {
        while p < end && self.steps < MAX_STEPS {
            let op = d[p];
            match op {
                0xA3 => p += 1, // Noop
                0x08 => {
                    // Method-local Name(NAME, value)
                    p += 1;
                    let Some(np) = read_namestring(d, &mut p) else { break };
                    let v = self.eval_expr(d, &mut p, end);
                    if np.segs.len() == 1 {
                        let seg = np.segs[0].clone();
                        if let Some(slot) = self.names.iter_mut().find(|(k, _)| *k == seg) {
                            slot.1 = v;
                        } else {
                            self.names.push((seg, v));
                        }
                    }
                }
                0xA5 => return Flow::Break,
                0x9F => return Flow::Continue,
                0xA4 => {
                    // ReturnOp
                    p += 1;
                    let v = self.eval_expr(d, &mut p, end);
                    return Flow::Return(v);
                }
                0xA0 => {
                    // IfOp
                    p += 1;
                    let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                    let if_end = (p + plen).min(end);
                    p += pb;
                    let cond = self.eval_expr(d, &mut p, if_end).as_u64() != 0;
                    let mut flow = Flow::None;
                    if cond {
                        flow = self.exec_block(d, p, if_end);
                    }
                    p = if_end;
                    if p < end && d[p] == 0xA1 {
                        p += 1;
                        let Some((elen, eb)) = aml_pkglen(d, p) else { break };
                        let else_end = (p + elen).min(end);
                        if !cond {
                            flow = self.exec_block(d, p + eb, else_end);
                        }
                        p = else_end;
                    }
                    if !matches!(flow, Flow::None) {
                        return flow;
                    }
                }
                0xA2 => {
                    // WhileOp
                    p += 1;
                    let Some((plen, pb)) = aml_pkglen(d, p) else { break };
                    let wend = (p + plen).min(end);
                    let cond_start = p + pb;
                    for _ in 0..256 {
                        if self.steps >= MAX_STEPS {
                            break;
                        }
                        let mut cp = cond_start;
                        if self.eval_expr(d, &mut cp, wend).as_u64() == 0 {
                            break;
                        }
                        match self.exec_block(d, cp, wend) {
                            Flow::Return(v) => return Flow::Return(v),
                            Flow::Break => break,
                            Flow::Continue | Flow::None => {}
                        }
                    }
                    p = wend;
                }
                0x5B if p + 1 < end => {
                    let ext = d[p + 1];
                    match ext {
                        0x21 | 0x22 => {
                            // Stall / Sleep
                            p += 2;
                            let _ = self.eval_expr(d, &mut p, end);
                        }
                        0x27 => {
                            // Release(Mutex)
                            p += 2;
                            let _ = read_namestring(d, &mut p);
                        }
                        _ => {
                            let _ = self.eval_expr(d, &mut p, end);
                        }
                    }
                }
                0x86 => {
                    // Notify(Object, Value)
                    p += 1;
                    let _ = read_namestring(d, &mut p);
                    let _ = self.eval_expr(d, &mut p, end);
                }
                _ => {
                    let _ = self.eval_expr(d, &mut p, end);
                }
            }
        }
        Flow::None
    }
}

fn eval_method(
    st: &AcpiState,
    path: &str,
    m: MethodDef,
    args: [Val; 7],
    depth: usize,
) -> Option<Val> {
    if depth >= MAX_DEPTH {
        return None;
    }
    let mut ev = Eval {
        st,
        steps: 0,
        locals: [const { Val::Uninit }; 8],
        args,
        scope: String::from(parent_scope(path)),
        depth,
        names: Vec::new(),
    };
    let d = &st.tables[m.table];
    match ev.exec_block(d, m.start, m.end) {
        Flow::Return(v) => Some(v),
        _ => None,
    }
}

fn eval_device_method(st: &AcpiState, dev: &str, name: &str) -> Option<Val> {
    let path = alloc::format!("{dev}.{name}");
    match st.ns.get(&path)? {
        Obj::Const(v) => Some(v.clone()),
        Obj::Method(m) => eval_method(st, &path, *m, [const { Val::Uninit }; 7], 0),
        _ => None,
    }
}

pub fn init() {
    let Some(rsdp_pa) = crate::dtb::get().chosen().and_then(|c| c.prop_u64("acpi,rsdp")) else {
        info!("acpi: no acpi,rsdp in /chosen (battery via ACPI unavailable)");
        return;
    };
    // SAFETY: RSDP is a 36-byte firmware structure at `rsdp_pa` passed by the EFI loader.
    let rsdp = unsafe { phys_slice(rsdp_pa, 36) };
    if &rsdp[..8] != b"RSD PTR " || !checksum_ok(&rsdp[..20]) {
        info!("acpi: bad RSDP at {:#x}", rsdp_pa);
        return;
    }
    let xsdt_pa = if rsdp[15] >= 2 && checksum_ok(rsdp) {
        le64(rsdp, 24)
    } else {
        le32(rsdp, 16) as u64
    };
    let Some(xsdt) = copy_sdt(xsdt_pa) else {
        info!("acpi: cannot read the XSDT/RSDT at {:#x}", xsdt_pa);
        return;
    };
    let is_xsdt = &xsdt[..4] == b"XSDT";
    let step = if is_xsdt { 8 } else { 4 };

    let mut dsdt_pa = 0u64;
    let mut ec_ports: Option<(u16, u16)> = None;
    let mut tables = Vec::new();

    let mut off = 36;
    while off + step <= xsdt.len() {
        let pa = if is_xsdt { le64(&xsdt, off) } else { le32(&xsdt, off) as u64 };
        off += step;
        let Some(t) = copy_sdt(pa) else { continue };
        if &t[..4] == b"FACP" {
            if t.len() >= 148 {
                dsdt_pa = le64(&t, 140);
            }
            if dsdt_pa == 0 && t.len() >= 44 {
                dsdt_pa = le32(&t, 40) as u64;
            }
        } else if &t[..4] == b"ECDT" && t.len() >= 65 {
            // ECDT: EC_CONTROL GAS at 36..48 (addr at 40), EC_DATA GAS at 48..60 (addr at 52)
            let cmd = le64(&t, 40) as u16;
            let data = le64(&t, 52) as u16;
            if cmd != 0 && data != 0 {
                ec_ports = Some((data, cmd));
            }
        } else if &t[..4] == b"SSDT" {
            tables.push(t);
        }
    }
    if let Some(dsdt) = copy_sdt(dsdt_pa) {
        tables.insert(0, dsdt);
    }
    if tables.is_empty() {
        info!("acpi: no DSDT/SSDT found");
        return;
    }

    let mut ns = BTreeMap::new();
    for i in 0..tables.len() {
        let end = tables[i].len();
        scan_aml(&tables, i, 36, end, "\\", &mut ns);
    }

    let mut batteries = Vec::new();
    let mut ac_adapters = Vec::new();
    let mut ec_devs = Vec::new();
    for (path, obj) in &ns {
        if let Some(dev) = path.strip_suffix("._HID")
            && let Obj::Const(v) = obj
        {
            if hid_matches(v, "PNP0C0A") {
                batteries.push(String::from(dev));
            } else if hid_matches(v, "ACPI0003") {
                ac_adapters.push(String::from(dev));
            } else if hid_matches(v, "PNP0C09") {
                ec_devs.push(String::from(dev));
            }
        }
    }

    if ec_ports.is_none() {
        for dev in &ec_devs {
            let crs_path = alloc::format!("{dev}._CRS");
            if let Some(Obj::Const(Val::Buf(b))) = ns.get(&crs_path)
                && let Some(p) = parse_crs_io_ports(b)
            {
                ec_ports = Some(p);
                break;
            }
        }
    }
    let (ec_data, ec_cmd) = ec_ports.unwrap_or((0x62, 0x66));
    info!(
        "acpi: {} table(s), {} ns object(s), {} battery device(s), {} AC, EC ports {:#x}/{:#x}",
        tables.len(),
        ns.len(),
        batteries.len(),
        ac_adapters.len(),
        ec_data,
        ec_cmd
    );
    for dev in &batteries {
        info!("acpi: battery device {}", dev);
    }

    *STATE.lock() = Some(AcpiState {
        tables,
        ns,
        ec_data,
        ec_cmd,
        batteries,
        ac_adapters,
    });
}

/// Diagnostic lines (raw `_STA`/`_BST`/`_BIF`/`_BIX`) are printed for the first few polls only.
static DIAG_LEFT: AtomicU32 = AtomicU32::new(4);

/// 0xFFFF_FFFF means "unknown" in `_BST`/`_BIF`/`_BIX`.
fn cap_u64(v: &Val) -> u64 {
    let n = v.as_u64();
    if n == 0xFFFF_FFFF { 0 } else { n }
}

fn sat16(v: u64) -> u16 {
    v.min(u16::MAX as u64) as u16
}

/// Reads one battery device; `None` unless the numbers are plausible (so a half-working AML
/// evaluation falls through to the direct EC reader instead of showing garbage).
fn read_dev(st: &AcpiState, dev: &str, diag: bool) -> Option<super::ec::Battery> {
    let bst_v = eval_device_method(st, dev, "_BST");
    let bif_v = eval_device_method(st, dev, "_BIF");
    let bix_v = eval_device_method(st, dev, "_BIX");
    if diag {
        info!(
            "acpi: {} _STA {:?} _BST {:?} _BIF {:?} _BIX {:?}",
            dev,
            eval_device_method(st, dev, "_STA"),
            bst_v,
            bif_v,
            bix_v
        );
    }

    let Some(Val::Pkg(bst)) = bst_v else {
        return None;
    };
    if bst.len() < 4 {
        return None;
    }
    let state = bst[0].as_u64() as u8 & 0x07;
    let rate_raw = bst[1].as_u64();
    let remaining_raw = bst[2].as_u64();
    let voltage_raw = bst[3].as_u64();
    if remaining_raw == 0xFFFF_FFFF {
        return None;
    }

    let (mut design_raw, mut full_raw) = (0u64, 0u64);
    if let Some(Val::Pkg(bif)) = &bif_v
        && bif.len() >= 3
    {
        design_raw = cap_u64(&bif[1]);
        full_raw = cap_u64(&bif[2]);
    }
    if design_raw == 0 && full_raw == 0
        && let Some(Val::Pkg(bix)) = &bix_v
        && bix.len() >= 4
    {
        design_raw = cap_u64(&bix[2]);
        full_raw = cap_u64(&bix[3]);
    }

    let denom = if full_raw > 0 { full_raw } else { design_raw };
    if denom == 0 || remaining_raw > denom.saturating_add(denom / 4) {
        return None;
    }
    let percent = ((remaining_raw * 100) / denom).min(100) as u32;
    let charging = state & 0x02 != 0;
    let ac = st
        .ac_adapters
        .first()
        .and_then(|ac_dev| eval_device_method(st, ac_dev, "_PSR"))
        .map_or(charging, |v| v.as_u64() != 0);

    Some(super::ec::Battery {
        present: true,
        ac,
        percent,
        charging,
        state,
        rate: sat16(if rate_raw == 0xFFFF_FFFF { 0 } else { rate_raw }),
        remaining: sat16(remaining_raw),
        full: sat16(full_raw),
        design: sat16(design_raw),
        voltage: sat16(if voltage_raw == 0xFFFF_FFFF { 0 } else { voltage_raw }),
        rel_percent: percent as u8,
    })
}

fn read_batteries(st: &AcpiState, ec_status: u8, diag: bool) -> Option<super::ec::Battery> {
    if diag {
        info!("acpi: EC status port {:#x} = {:#04x}; evaluating battery AML", st.ec_cmd, ec_status);
    }
    // Neither an absent EC nor a wrong `_STA` means ACPI battery methods cannot work.
    // EmbeddedControl field reads still check the EC in ec_read_raw; other AML sources,
    // including virtual hardware, can be evaluated without it.
    st.batteries.iter().find_map(|dev| read_dev(st, dev, diag))
}

pub fn battery() -> Option<super::ec::Battery> {
    let guard = STATE.lock();
    let st = guard.as_ref()?;
    if st.batteries.is_empty() {
        return None;
    }
    // Serialized by `STATE`'s lock, so the load/sub pair cannot race.
    let diag = DIAG_LEFT.load(Ordering::Relaxed) > 0 && {
        DIAG_LEFT.fetch_sub(1, Ordering::Relaxed);
        true
    };
    // Diagnostic only: 0xff must not prevent evaluation of a battery that does not use EC.
    let ec_status = if diag { crate::arch::cpu::inb(st.ec_cmd) } else { 0 };
    read_batteries(st, ec_status, diag)
}

#[cfg(feature = "selftest")]
mod battery_tests {
    use super::*;

    crate::ktest!(
        fn acpi_vbox_battery_index_validation() {
            let mut dsdt = alloc::vec![0; 36];
            dsdt[..4].copy_from_slice(b"DSDT");
            dsdt[10..16].copy_from_slice(b"VBOX  ");
            let dev = String::from("\\_SB_.PCI0.BAT0");
            let idx = alloc::format!("{dev}.IDX0");
            let dat = alloc::format!("{dev}.DAT0");
            let region = alloc::format!("{dev}.CBAT");
            let mut ns = BTreeMap::new();
            ns.insert(region.clone(), Obj::Region(OpRegion { space: 1, offset: 0x4040, len: 8 }));
            ns.insert(idx.clone(), Obj::Field(FieldDef {
                region: region.clone(), index_reg: None, bit_off: 0, bit_len: 32, access_bits: 32,
            }));
            ns.insert(dat.clone(), Obj::Field(FieldDef {
                region, index_reg: None, bit_off: 32, bit_len: 32, access_bits: 32,
            }));
            let mut st = AcpiState {
                tables: alloc::vec![dsdt], ns, ec_data: 0x62, ec_cmd: 0x66,
                batteries: alloc::vec![dev], ac_adapters: Vec::new(),
            };
            let mut field = FieldDef {
                region: String::new(), index_reg: Some((idx, dat)),
                bit_off: 13 * 32, bit_len: 32, access_bits: 32,
            };
            assert_eq!(vbox_battery_index(&st, &field), Some(52));
            field.bit_off = 6 * 32;
            assert_eq!(vbox_battery_index(&st, &field), Some(24));
            field.bit_off = 15 * 32;
            assert_eq!(vbox_battery_index(&st, &field), None);
            field.bit_off = 1;
            assert_eq!(vbox_battery_index(&st, &field), None);
            field.bit_off = 0;
            field.bit_len = 8;
            assert_eq!(vbox_battery_index(&st, &field), None);
            field.bit_len = 32;
            st.tables[0][10] = b'X';
            assert_eq!(vbox_battery_index(&st, &field), None);
        }
    );

    crate::ktest!(
        fn acpi_battery_without_ec() {
            let mut ns = BTreeMap::new();
            ns.insert(String::from("\\BAT0._BST"), Obj::Const(Val::Pkg(alloc::vec![
                Val::Int(2), Val::Int(20), Val::Int(75), Val::Int(11000),
            ])));
            ns.insert(String::from("\\BAT0._BIF"), Obj::Const(Val::Pkg(alloc::vec![
                Val::Int(0), Val::Int(120), Val::Int(100),
            ])));
            let mut st = AcpiState {
                tables: Vec::new(), ns, ec_data: 0x62, ec_cmd: 0x66,
                batteries: alloc::vec![String::from("\\BAT0")], ac_adapters: Vec::new(),
            };
            // No port I/O: these AML objects are constants, and 0xff represents an absent EC.
            let battery = read_batteries(&st, 0xff, false).expect("ACPI battery without EC");
            assert_eq!(battery.percent, 75);
            assert!(battery.present && battery.charging);
            st.ns.insert(String::from("\\BAT0._BIF"), Obj::Const(Val::Pkg(alloc::vec![
                Val::Int(0), Val::Int(0), Val::Int(0),
            ])));
            assert!(read_batteries(&st, 0xff, false).is_none());
        }
    );
}
