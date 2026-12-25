//! GGUF v2 / v3 binary format parser (`no_std` + `alloc`).
//!
//! Parses the header, metadata key-value pairs, and tensor directory from a GGUF byte slice,
//! returning structured errors on malformed or truncated inputs without panicking.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::quant::GgmlType;

pub const GGUF_MAGIC: [u8; 4] = *b"GGUF";
pub const GGUF_DEFAULT_ALIGNMENT: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Truncated,
    Io,
    BadMagic,
    UnsupportedVersion(u32),
    InvalidUtf8,
    UnknownValueType(u32),
    UnknownTensorType(u32),
    InvalidDims(u32),
    OutOfBounds,
    MissingMetadata(&'static str),
    MissingTensor(String),
    UnsupportedArchitecture(String),
    UnsupportedTensorType(String, GgmlType),
}

/// GGUF metadata value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    F32(f32),
    Bool(bool),
    String(String),
    Array(Vec<Value>),
    U64(u64),
    I64(i64),
    F64(f64),
}

impl Value {
    pub fn as_u32(&self) -> Option<u32> {
        match *self {
            Value::U8(v) => Some(v as u32),
            Value::U16(v) => Some(v as u32),
            Value::U32(v) => Some(v),
            Value::U64(v) => u32::try_from(v).ok(),
            Value::I32(v) if v >= 0 => Some(v as u32),
            Value::I64(v) if v >= 0 => u32::try_from(v).ok(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Value::U8(v) => Some(v as u64),
            Value::U16(v) => Some(v as u64),
            Value::U32(v) => Some(v as u64),
            Value::U64(v) => Some(v),
            Value::I32(v) if v >= 0 => Some(v as u64),
            Value::I64(v) if v >= 0 => Some(v as u64),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match *self {
            Value::F32(v) => Some(v),
            Value::F64(v) => Some(v as f32),
            Value::U32(v) => Some(v as f32),
            Value::I32(v) => Some(v as f32),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a.as_slice()),
            _ => None,
        }
    }
}

/// Descriptor for one tensor inside the GGUF data section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TensorInfo {
    pub name: String,
    pub n_dims: u32,
    pub dims: [u64; 4],
    pub ggml_type: GgmlType,
    /// Offset relative to `GgufFile::data_offset`.
    pub offset: u64,
}

impl TensorInfo {
    pub fn n_elements(&self) -> Option<usize> {
        let mut total: u64 = 1;
        for i in 0..(self.n_dims as usize) {
            total = total.checked_mul(self.dims[i])?;
        }
        usize::try_from(total).ok()
    }

    pub fn byte_len(&self) -> Option<usize> {
        let ne = self.n_elements()?;
        // In GGML, quantization blocks run along dims[0] (the innermost dimension).
        let cols = usize::try_from(self.dims[0]).ok()?;
        let row_bytes = self.ggml_type.row_bytes(cols)?;
        let rows = ne / cols;
        rows.checked_mul(row_bytes)
    }
}

/// Parsed GGUF file index (header, metadata, tensor directory).
#[derive(Clone, Debug)]
pub struct GgufFile {
    pub version: u32,
    pub alignment: usize,
    pub data_offset: usize,
    pub metadata: BTreeMap<String, Value>,
    pub tensors: BTreeMap<String, TensorInfo>,
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::OutOfBounds)?;
        if end > self.buf.len() {
            return Err(Error::Truncated);
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, Error> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn i16(&mut self) -> Result<i16, Error> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Result<u32, Error> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self) -> Result<i32, Error> {
        let b = self.take(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self) -> Result<f32, Error> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, Error> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn i64(&mut self) -> Result<i64, Error> {
        let b = self.take(8)?;
        Ok(i64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn f64(&mut self) -> Result<f64, Error> {
        let b = self.take(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn string(&mut self) -> Result<String, Error> {
        let len = usize::try_from(self.u64()?).map_err(|_| Error::OutOfBounds)?;
        let bytes = self.take(len)?;
        let s = core::str::from_utf8(bytes).map_err(|_| Error::InvalidUtf8)?;
        Ok(String::from(s))
    }

    fn value(&mut self, ty: u32, depth: usize) -> Result<Value, Error> {
        if depth > 4 {
            return Err(Error::OutOfBounds);
        }
        match ty {
            0 => Ok(Value::U8(self.u8()?)),
            1 => Ok(Value::I8(self.u8()? as i8)),
            2 => Ok(Value::U16(self.u16()?)),
            3 => Ok(Value::I16(self.i16()?)),
            4 => Ok(Value::U32(self.u32()?)),
            5 => Ok(Value::I32(self.i32()?)),
            6 => Ok(Value::F32(self.f32()?)),
            7 => Ok(Value::Bool(self.u8()? != 0)),
            8 => Ok(Value::String(self.string()?)),
            9 => {
                let elem_ty = self.u32()?;
                let count = usize::try_from(self.u64()?).map_err(|_| Error::OutOfBounds)?;
                // Guard against absurd counts on corrupt files
                if count > self.buf.len().saturating_sub(self.pos) {
                    return Err(Error::Truncated);
                }
                let mut arr = Vec::with_capacity(count);
                for _ in 0..count {
                    arr.push(self.value(elem_ty, depth + 1)?);
                }
                Ok(Value::Array(arr))
            }
            10 => Ok(Value::U64(self.u64()?)),
            11 => Ok(Value::I64(self.i64()?)),
            12 => Ok(Value::F64(self.f64()?)),
            other => Err(Error::UnknownValueType(other)),
        }
    }
}

/// Random-access reader for streaming GGUF headers and tensors without loading the
/// entire file into a single contiguous buffer (`1x` peak RAM instead of `2x`).
pub trait GgufReader {
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), Error>;
}

impl GgufReader for [u8] {
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), Error> {
        let start = usize::try_from(offset).map_err(|_| Error::OutOfBounds)?;
        let end = start.checked_add(dst.len()).ok_or(Error::OutOfBounds)?;
        if end > self.len() {
            return Err(Error::Truncated);
        }
        dst.copy_from_slice(&self[start..end]);
        Ok(())
    }
}

impl GgufFile {
    /// Parses a GGUF v2 or v3 file from an in-memory byte slice.
    pub fn parse(buf: &[u8]) -> Result<Self, Error> {
        let mut c = Cursor::new(buf);
        let magic = c.take(4)?;
        if magic != GGUF_MAGIC {
            return Err(Error::BadMagic);
        }
        let version = c.u32()?;
        if version != 2 && version != 3 {
            return Err(Error::UnsupportedVersion(version));
        }

        let tensor_count = usize::try_from(c.u64()?).map_err(|_| Error::OutOfBounds)?;
        let kv_count = usize::try_from(c.u64()?).map_err(|_| Error::OutOfBounds)?;

        let mut metadata = BTreeMap::new();
        for _ in 0..kv_count {
            let key = c.string()?;
            let ty = c.u32()?;
            let val = c.value(ty, 0)?;
            metadata.insert(key, val);
        }

        let mut tensors = BTreeMap::new();
        for _ in 0..tensor_count {
            let name = c.string()?;
            let n_dims = c.u32()?;
            if n_dims == 0 || n_dims > 4 {
                return Err(Error::InvalidDims(n_dims));
            }
            let mut dims = [1u64; 4];
            for d in dims.iter_mut().take(n_dims as usize) {
                *d = c.u64()?;
            }
            let raw_ty = c.u32()?;
            let ggml_type = GgmlType::from_u32(raw_ty).ok_or(Error::UnknownTensorType(raw_ty))?;
            let offset = c.u64()?;
            tensors.insert(
                name.clone(),
                TensorInfo {
                    name,
                    n_dims,
                    dims,
                    ggml_type,
                    offset,
                },
            );
        }

        let alignment = metadata
            .get("general.alignment")
            .and_then(|v| v.as_u32())
            .map(|a| a as usize)
            .filter(|&a| a.is_power_of_two())
            .unwrap_or(GGUF_DEFAULT_ALIGNMENT);

        let rem = c.pos % alignment;
        let data_offset = if rem == 0 {
            c.pos
        } else {
            c.pos.checked_add(alignment - rem).ok_or(Error::OutOfBounds)?
        };

        Ok(Self {
            version,
            alignment,
            data_offset,
            metadata,
            tensors,
        })
    }

    pub fn meta_str(&self, key: &str) -> Option<&str> {
        self.metadata.get(key).and_then(|v| v.as_str())
    }

    pub fn meta_u32(&self, key: &str) -> Option<u32> {
        self.metadata.get(key).and_then(|v| v.as_u32())
    }

    pub fn meta_f32(&self, key: &str) -> Option<f32> {
        self.metadata.get(key).and_then(|v| v.as_f32())
    }

    pub fn tensor(&self, name: &str) -> Result<&TensorInfo, Error> {
        self.tensors
            .get(name)
            .ok_or_else(|| Error::MissingTensor(String::from(name)))
    }

    /// Returns the byte slice for `info` inside `file_bytes`.
    pub fn tensor_bytes<'a>(&self, file_bytes: &'a [u8], info: &TensorInfo) -> Result<&'a [u8], Error> {
        let rel = usize::try_from(info.offset).map_err(|_| Error::OutOfBounds)?;
        let start = self.data_offset.checked_add(rel).ok_or(Error::OutOfBounds)?;
        let len = info.byte_len().ok_or(Error::OutOfBounds)?;
        let end = start.checked_add(len).ok_or(Error::OutOfBounds)?;
        if end > file_bytes.len() {
            return Err(Error::Truncated);
        }
        Ok(&file_bytes[start..end])
    }

    /// Reads the GGUF header, metadata, and tensor directory from a random-access reader.
    /// Reads in progressive chunks until the full header is parsed.
    pub fn parse_reader<R: GgufReader + ?Sized>(r: &mut R, file_len: u64) -> Result<Self, Error> {
        // Most GGUF headers + metadata + tensor tables (even 151k-vocab Qwen2) fit within 8–16 MiB.
        let mut cap = (8usize << 20).min(file_len as usize);
        loop {
            let mut buf = alloc::vec![0u8; cap];
            r.read_at(0, &mut buf)?;
            match Self::parse(&buf) {
                Ok(g) => return Ok(g),
                Err(Error::Truncated) if (cap as u64) < file_len && cap < (128 << 20) => {
                    cap = (cap * 2).min(file_len as usize).min(128 << 20);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Reads one tensor's raw bytes directly into a newly allocated `Vec<u8>`.
    pub fn read_tensor_vec<R: GgufReader + ?Sized>(
        &self,
        r: &mut R,
        info: &TensorInfo,
    ) -> Result<Vec<u8>, Error> {
        let rel = usize::try_from(info.offset).map_err(|_| Error::OutOfBounds)?;
        let start = self.data_offset.checked_add(rel).ok_or(Error::OutOfBounds)?;
        let len = info.byte_len().ok_or(Error::OutOfBounds)?;
        let mut out = alloc::vec![0u8; len];
        r.read_at(start as u64, &mut out)?;
        Ok(out)
    }
}
