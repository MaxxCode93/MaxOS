//! Pure-Rust, zero-dependency image decoders (`PNG`, `JPEG` baseline, `GIF`, `BMP`, `TGA`, `PPM`).
//!
//! Every decoder validates bounds against [`MAX_DIM`] and [`MAX_PIXELS`] so malformed or
//! hostile files return [`ImageError`] instead of panicking or exhausting memory. All decoded
//! pixels are returned in [`Surface`] premultiplied `0xAARRGGBB` format.

use alloc::vec;
use alloc::vec::Vec;

use crate::{Color, Surface, MAX_DIM};

/// Maximum pixel count allowed in a single decoded image (16 Mi pixels = 64 MiB).
pub const MAX_PIXELS: usize = 16 * 1024 * 1024;

/// Detected image container / codec format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    /// Portable Network Graphics (`.png`).
    Png,
    /// JPEG baseline DCT (`.jpg`, `.jpeg`).
    Jpeg,
    /// Graphics Interchange Format (`.gif`).
    Gif,
    /// Windows Bitmap (`.bmp`).
    Bmp,
    /// Truevision TGA (`.tga`).
    Tga,
    /// Netpbm PPM / PGM (`.ppm`, `.pgm`).
    Ppm,
}

impl ImageFormat {
    /// Short uppercase label for status bars (`"PNG"`, `"JPEG"`, …).
    pub const fn name(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Gif => "GIF",
            ImageFormat::Bmp => "BMP",
            ImageFormat::Tga => "TGA",
            ImageFormat::Ppm => "PPM",
        }
    }

    /// Detects the format from a file's magic bytes (or TGA footer/header heuristics).
    pub fn detect(data: &[u8]) -> Option<ImageFormat> {
        if data.len() >= 8 && &data[..8] == b"\x89PNG\r\n\x1a\n" {
            return Some(ImageFormat::Png);
        }
        if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
            return Some(ImageFormat::Jpeg);
        }
        if data.len() >= 6 && (&data[..6] == b"GIF87a" || &data[..6] == b"GIF89a") {
            return Some(ImageFormat::Gif);
        }
        if data.len() >= 2 && &data[..2] == b"BM" {
            return Some(ImageFormat::Bmp);
        }
        if data.len() >= 3 && (data.starts_with(b"P6") || data.starts_with(b"P5") || data.starts_with(b"P3")) {
            return Some(ImageFormat::Ppm);
        }
        if data.len() >= 18 {
            let img_type = data[2];
            let bpp = data[16];
            if matches!(img_type, 2 | 3 | 10 | 11) && matches!(bpp, 8 | 24 | 32) {
                return Some(ImageFormat::Tga);
            }
        }
        None
    }
}

/// Reason an image could not be decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// The file header does not match any supported format.
    UnsupportedFormat,
    /// The file ended before the image data was complete.
    Truncated,
    /// Dimensions are zero, exceed [`MAX_DIM`], or exceed [`MAX_PIXELS`].
    InvalidDimensions,
    /// A format-specific variant (e.g. progressive JPEG or 16-bit PNG) is not supported.
    UnsupportedVariant,
    /// Corrupted bitstream, Huffman table, or compressed payload.
    CorruptData,
}

/// A decoded image surface together with its detected [`ImageFormat`].
pub struct DecodedImage {
    /// Decoded pixels in premultiplied `0xAARRGGBB` format.
    pub surface: Surface<'static>,
    /// Detected source format.
    pub format: ImageFormat,
}

/// Decodes an image from raw file bytes, auto-detecting its format.
pub fn decode_image(data: &[u8]) -> Result<DecodedImage, ImageError> {
    let format = ImageFormat::detect(data).ok_or(ImageError::UnsupportedFormat)?;
    let surface = match format {
        ImageFormat::Png => decode_png(data)?,
        ImageFormat::Jpeg => decode_jpeg(data)?,
        ImageFormat::Gif => decode_gif(data)?,
        ImageFormat::Bmp => decode_bmp(data)?,
        ImageFormat::Tga => decode_tga(data)?,
        ImageFormat::Ppm => decode_ppm(data)?,
    };
    Ok(DecodedImage { surface, format })
}

/// Returns a copy of `src` rotated 90° clockwise.
pub fn rotate_cw(src: &Surface<'_>) -> Surface<'static> {
    let (w, h) = (src.width(), src.height());
    let mut dst = Surface::new(h, w);
    let s_px = src.pixels();
    let s_stride = src.stride();
    let d_stride = dst.stride();
    let d_px = dst.pixels_mut();
    for y in 0..h {
        for x in 0..w {
            let p = s_px[y as usize * s_stride + x as usize];
            let dx = h - 1 - y;
            let dy = x;
            d_px[dy as usize * d_stride + dx as usize] = p;
        }
    }
    dst
}

/// Returns a copy of `src` rotated 90° counter-clockwise.
pub fn rotate_ccw(src: &Surface<'_>) -> Surface<'static> {
    let (w, h) = (src.width(), src.height());
    let mut dst = Surface::new(h, w);
    let s_px = src.pixels();
    let s_stride = src.stride();
    let d_stride = dst.stride();
    let d_px = dst.pixels_mut();
    for y in 0..h {
        for x in 0..w {
            let p = s_px[y as usize * s_stride + x as usize];
            let dx = y;
            let dy = w - 1 - x;
            d_px[dy as usize * d_stride + dx as usize] = p;
        }
    }
    dst
}

fn check_dims(w: u32, h: u32) -> Result<(i32, i32), ImageError> {
    if w == 0 || h == 0 || w > MAX_DIM as u32 || h > MAX_DIM as u32 {
        return Err(ImageError::InvalidDimensions);
    }
    let total = (w as usize).checked_mul(h as usize).ok_or(ImageError::InvalidDimensions)?;
    if total > MAX_PIXELS {
        return Err(ImageError::InvalidDimensions);
    }
    Ok((w as i32, h as i32))
}

#[inline]
fn u16_le(b: &[u8], off: usize) -> Result<u16, ImageError> {
    b.get(off..off + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or(ImageError::Truncated)
}

#[inline]
fn u32_le(b: &[u8], off: usize) -> Result<u32, ImageError> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(ImageError::Truncated)
}

#[inline]
fn u16_be(b: &[u8], off: usize) -> Result<u16, ImageError> {
    b.get(off..off + 2)
        .map(|s| u16::from_be_bytes([s[0], s[1]]))
        .ok_or(ImageError::Truncated)
}

#[inline]
fn u32_be(b: &[u8], off: usize) -> Result<u32, ImageError> {
    b.get(off..off + 4)
        .map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or(ImageError::Truncated)
}

// =============================================================================================
// BMP

fn decode_bmp(data: &[u8]) -> Result<Surface<'static>, ImageError> {
    if data.len() < 54 || &data[..2] != b"BM" {
        return Err(ImageError::Truncated);
    }
    let px_off = u32_le(data, 10)? as usize;
    let dib_sz = u32_le(data, 14)?;
    if dib_sz < 40 || data.len() < 14 + dib_sz as usize {
        return Err(ImageError::UnsupportedVariant);
    }
    let w_raw = u32_le(data, 18)? as i32;
    let h_raw = u32_le(data, 22)? as i32;
    if w_raw <= 0 || h_raw == 0 {
        return Err(ImageError::InvalidDimensions);
    }
    let top_down = h_raw < 0;
    let h_abs = h_raw.unsigned_abs();
    let (w, h) = check_dims(w_raw as u32, h_abs)?;
    let planes = u16_le(data, 26)?;
    let bpp = u16_le(data, 28)?;
    let comp = u32_le(data, 30)?;
    if planes != 1 || !matches!(bpp, 8 | 24 | 32) || !matches!(comp, 0 | 3) {
        return Err(ImageError::UnsupportedVariant);
    }

    let palette_off = 14 + dib_sz as usize;
    let mut palette = [0u32; 256];
    if bpp == 8 {
        let colors_used = u32_le(data, 46)?;
        let n = if colors_used == 0 { 256 } else { (colors_used as usize).min(256) };
        if palette_off + n * 4 > data.len() {
            return Err(ImageError::Truncated);
        }
        for i in 0..n {
            let p = palette_off + i * 4;
            palette[i] = Color::rgb(data[p + 2], data[p + 1], data[p]).0;
        }
    }

    let row_bytes = ((w as usize * bpp as usize + 31) / 32) * 4;
    let needed = px_off.checked_add(row_bytes * h as usize).ok_or(ImageError::Truncated)?;
    if needed > data.len() {
        return Err(ImageError::Truncated);
    }

    let mut surf = Surface::new(w, h);
    let stride = surf.stride();
    let dst = surf.pixels_mut();
    for row in 0..h as usize {
        let src_y = if top_down { row } else { h as usize - 1 - row };
        let src_row = &data[px_off + src_y * row_bytes..px_off + (src_y + 1) * row_bytes];
        let out_row = &mut dst[row * stride..row * stride + w as usize];
        match bpp {
            8 => {
                for x in 0..w as usize {
                    out_row[x] = palette[src_row[x] as usize];
                }
            }
            24 => {
                for x in 0..w as usize {
                    let b = src_row[x * 3];
                    let g = src_row[x * 3 + 1];
                    let r = src_row[x * 3 + 2];
                    out_row[x] = Color::rgb(r, g, b).0;
                }
            }
            32 => {
                for x in 0..w as usize {
                    let b = src_row[x * 4];
                    let g = src_row[x * 4 + 1];
                    let r = src_row[x * 4 + 2];
                    let a = src_row[x * 4 + 3];
                    out_row[x] = Color::rgba(r, g, b, if comp == 3 { a } else { 255 }).0;
                }
            }
            _ => unreachable!(),
        }
    }
    Ok(surf)
}

// =============================================================================================
// PPM / PGM (P3, P5, P6)

fn next_ppm_token<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    while *pos < data.len() {
        let b = data[*pos];
        if b == b'#' {
            while *pos < data.len() && data[*pos] != b'\n' {
                *pos += 1;
            }
        } else if b.is_ascii_whitespace() {
            *pos += 1;
        } else {
            break;
        }
    }
    let start = *pos;
    while *pos < data.len() && !data[*pos].is_ascii_whitespace() && data[*pos] != b'#' {
        *pos += 1;
    }
    if start == *pos { None } else { Some(&data[start..*pos]) }
}

fn parse_ppm_uint(tok: &[u8]) -> Result<u32, ImageError> {
    let mut v = 0u32;
    for &b in tok {
        if !b.is_ascii_digit() {
            return Err(ImageError::CorruptData);
        }
        v = v.checked_mul(10).and_then(|x| x.checked_add((b - b'0') as u32)).ok_or(ImageError::CorruptData)?;
    }
    Ok(v)
}

fn decode_ppm(data: &[u8]) -> Result<Surface<'static>, ImageError> {
    let mut pos = 0;
    let magic = next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?;
    let w_tok = next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?;
    let h_tok = next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?;
    let max_tok = next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?;
    let w_u = parse_ppm_uint(w_tok)?;
    let h_u = parse_ppm_uint(h_tok)?;
    let maxv = parse_ppm_uint(max_tok)?;
    if maxv == 0 || maxv > 255 {
        return Err(ImageError::UnsupportedVariant);
    }
    let (w, h) = check_dims(w_u, h_u)?;
    let mut surf = Surface::new(w, h);
    let stride = surf.stride();
    let dst = surf.pixels_mut();
    let scale = |v: u32| ((v * 255) / maxv) as u8;

    match magic {
        b"P6" | b"P5" => {
            if pos >= data.len() {
                return Err(ImageError::Truncated);
            }
            pos += 1; // single whitespace byte after maxval
            let bpp = if magic == b"P6" { 3 } else { 1 };
            let need = (w as usize) * (h as usize) * bpp;
            if pos + need > data.len() {
                return Err(ImageError::Truncated);
            }
            let src = &data[pos..pos + need];
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = (y * w as usize + x) * bpp;
                    let c = if bpp == 3 {
                        Color::rgb(scale(src[i] as u32), scale(src[i + 1] as u32), scale(src[i + 2] as u32))
                    } else {
                        let g = scale(src[i] as u32);
                        Color::rgb(g, g, g)
                    };
                    dst[y * stride + x] = c.0;
                }
            }
        }
        b"P3" => {
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let r = parse_ppm_uint(next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?)?;
                    let g = parse_ppm_uint(next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?)?;
                    let b = parse_ppm_uint(next_ppm_token(data, &mut pos).ok_or(ImageError::Truncated)?)?;
                    dst[y * stride + x] = Color::rgb(scale(r), scale(g), scale(b)).0;
                }
            }
        }
        _ => return Err(ImageError::UnsupportedFormat),
    }
    Ok(surf)
}

// =============================================================================================
// TGA (types 2, 3, 10, 11)

fn decode_tga(data: &[u8]) -> Result<Surface<'static>, ImageError> {
    if data.len() < 18 {
        return Err(ImageError::Truncated);
    }
    let id_len = data[0] as usize;
    let color_map_type = data[1];
    let img_type = data[2];
    let w_u = u16_le(data, 12)? as u32;
    let h_u = u16_le(data, 14)? as u32;
    let bpp = data[16];
    let desc = data[17];
    if color_map_type != 0 || !matches!(img_type, 2 | 3 | 10 | 11) || !matches!(bpp, 8 | 24 | 32) {
        return Err(ImageError::UnsupportedVariant);
    }
    let (w, h) = check_dims(w_u, h_u)?;
    let top_down = (desc & 0x20) != 0;
    let mut pos = 18 + id_len;
    if pos > data.len() {
        return Err(ImageError::Truncated);
    }
    let bytes_pp = (bpp / 8) as usize;
    let total = (w as usize) * (h as usize);
    let mut raw = Vec::with_capacity(total);
    let read_px = |p: &[u8]| -> Color {
        match bytes_pp {
            1 => Color::rgb(p[0], p[0], p[0]),
            3 => Color::rgb(p[2], p[1], p[0]),
            _ => Color::rgba(p[2], p[1], p[0], p[3]),
        }
    };

    if img_type == 2 || img_type == 3 {
        if pos + total * bytes_pp > data.len() {
            return Err(ImageError::Truncated);
        }
        for _ in 0..total {
            raw.push(read_px(&data[pos..pos + bytes_pp]).0);
            pos += bytes_pp;
        }
    } else {
        while raw.len() < total {
            if pos >= data.len() {
                return Err(ImageError::Truncated);
            }
            let hdr = data[pos];
            pos += 1;
            let count = (hdr & 0x7F) as usize + 1;
            if raw.len() + count > total {
                return Err(ImageError::CorruptData);
            }
            if (hdr & 0x80) != 0 {
                if pos + bytes_pp > data.len() {
                    return Err(ImageError::Truncated);
                }
                let px = read_px(&data[pos..pos + bytes_pp]).0;
                pos += bytes_pp;
                for _ in 0..count {
                    raw.push(px);
                }
            } else {
                if pos + count * bytes_pp > data.len() {
                    return Err(ImageError::Truncated);
                }
                for _ in 0..count {
                    raw.push(read_px(&data[pos..pos + bytes_pp]).0);
                    pos += bytes_pp;
                }
            }
        }
    }

    let mut surf = Surface::new(w, h);
    let stride = surf.stride();
    let dst = surf.pixels_mut();
    for y in 0..h as usize {
        let sy = if top_down { y } else { h as usize - 1 - y };
        dst[y * stride..y * stride + w as usize].copy_from_slice(&raw[sy * w as usize..(sy + 1) * w as usize]);
    }
    Ok(surf)
}

// =============================================================================================
// DEFLATE / zlib inflate (used by PNG)

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, buf: 0, bits: 0 }
    }

    fn ensure(&mut self, n: u8) -> Result<(), ImageError> {
        while self.bits < n {
            if self.pos >= self.data.len() {
                return Err(ImageError::Truncated);
            }
            self.buf |= (self.data[self.pos] as u32) << self.bits;
            self.pos += 1;
            self.bits += 8;
        }
        Ok(())
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, ImageError> {
        if n == 0 {
            return Ok(0);
        }
        self.ensure(n)?;
        let v = self.buf & ((1u32 << n) - 1);
        self.buf >>= n;
        self.bits -= n;
        Ok(v)
    }

    fn align_byte(&mut self) {
        let drop = self.bits & 7;
        self.buf >>= drop;
        self.bits -= drop;
    }

    fn read_u16_aligned(&mut self) -> Result<u16, ImageError> {
        self.align_byte();
        let lo = self.read_bits(8)? as u16;
        let hi = self.read_bits(8)? as u16;
        Ok(lo | (hi << 8))
    }
}

struct HuffTree {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffTree {
    fn from_lengths(lengths: &[u8]) -> Result<Self, ImageError> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l as usize >= 16 {
                return Err(ImageError::CorruptData);
            }
            if l > 0 {
                counts[l as usize] += 1;
            }
        }
        let mut offs = [0u16; 16];
        let mut sum = 0u16;
        for bits in 1..16 {
            offs[bits] = sum;
            sum = sum.checked_add(counts[bits]).ok_or(ImageError::CorruptData)?;
        }
        let mut symbols = vec![0u16; sum as usize];
        for (sym, &l) in lengths.iter().enumerate() {
            if l > 0 {
                let idx = offs[l as usize] as usize;
                offs[l as usize] += 1;
                symbols[idx] = sym as u16;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Result<u16, ImageError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=15 {
            code |= br.read_bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - count < first {
                return self.symbols.get((index + (code - first)) as usize).copied().ok_or(ImageError::CorruptData);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(ImageError::CorruptData)
    }
}

fn inflate_zlib(data: &[u8]) -> Result<Vec<u8>, ImageError> {
    if data.len() < 6 {
        return Err(ImageError::Truncated);
    }
    let cmf = data[0];
    let flg = data[1];
    if (cmf & 0x0F) != 8 || (((cmf as u16) << 8) | flg as u16) % 31 != 0 || (flg & 0x20) != 0 {
        return Err(ImageError::CorruptData);
    }
    let mut br = BitReader::new(&data[2..data.len() - 4]);
    let mut out = Vec::new();
    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        if btype == 0 {
            let len = br.read_u16_aligned()? as usize;
            let nlen = br.read_u16_aligned()?;
            if len as u16 != !nlen {
                return Err(ImageError::CorruptData);
            }
            for _ in 0..len {
                out.push(br.read_bits(8)? as u8);
            }
        } else if btype == 1 || btype == 2 {
            let (lit_tree, dist_tree) = if btype == 1 {
                let mut ll = [0u8; 288];
                ll[..144].fill(8);
                ll[144..256].fill(9);
                ll[256..280].fill(7);
                ll[280..288].fill(8);
                let dl = [5u8; 32];
                (HuffTree::from_lengths(&ll)?, HuffTree::from_lengths(&dl)?)
            } else {
                let hlit = br.read_bits(5)? as usize + 257;
                let hdist = br.read_bits(5)? as usize + 1;
                let hclen = br.read_bits(4)? as usize + 4;
                let mut cl_lens = [0u8; 19];
                for i in 0..hclen {
                    cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                }
                let cl_tree = HuffTree::from_lengths(&cl_lens)?;
                let mut lens = Vec::with_capacity(hlit + hdist);
                while lens.len() < hlit + hdist {
                    let sym = cl_tree.decode(&mut br)? as usize;
                    match sym {
                        0..=15 => lens.push(sym as u8),
                        16 => {
                            let rep = br.read_bits(2)? as usize + 3;
                            let prev = *lens.last().ok_or(ImageError::CorruptData)?;
                            for _ in 0..rep {
                                lens.push(prev);
                            }
                        }
                        17 => {
                            let rep = br.read_bits(3)? as usize + 3;
                            for _ in 0..rep {
                                lens.push(0);
                            }
                        }
                        18 => {
                            let rep = br.read_bits(7)? as usize + 11;
                            for _ in 0..rep {
                                lens.push(0);
                            }
                        }
                        _ => return Err(ImageError::CorruptData),
                    }
                }
                if lens.len() != hlit + hdist {
                    return Err(ImageError::CorruptData);
                }
                (HuffTree::from_lengths(&lens[..hlit])?, HuffTree::from_lengths(&lens[hlit..])?)
            };

            loop {
                let sym = lit_tree.decode(&mut br)? as usize;
                if sym < 256 {
                    out.push(sym as u8);
                } else if sym == 256 {
                    break;
                } else {
                    let li = sym - 257;
                    if li >= LEN_BASE.len() {
                        return Err(ImageError::CorruptData);
                    }
                    let len = LEN_BASE[li] as usize + br.read_bits(LEN_EXTRA[li])? as usize;
                    let di = dist_tree.decode(&mut br)? as usize;
                    if di >= DIST_BASE.len() {
                        return Err(ImageError::CorruptData);
                    }
                    let dist = DIST_BASE[di] as usize + br.read_bits(DIST_EXTRA[di])? as usize;
                    if dist == 0 || dist > out.len() {
                        return Err(ImageError::CorruptData);
                    }
                    for _ in 0..len {
                        let b = out[out.len() - dist];
                        out.push(b);
                    }
                }
            }
        } else {
            return Err(ImageError::CorruptData);
        }
        if bfinal == 1 {
            break;
        }
    }
    Ok(out)
}

// =============================================================================================
// PNG

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (a as i32, b as i32, c as i32);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

fn unfilter_scanlines(raw: &[u8], w: usize, h: usize, bpp: usize) -> Result<Vec<u8>, ImageError> {
    let stride = w * bpp;
    let expected = h * (1 + stride);
    if raw.len() < expected {
        return Err(ImageError::Truncated);
    }
    let mut out = vec![0u8; h * stride];
    for y in 0..h {
        let f = raw[y * (1 + stride)];
        let src = &raw[y * (1 + stride) + 1..y * (1 + stride) + 1 + stride];
        let row_off = y * stride;
        for x in 0..stride {
            let a = if x >= bpp { out[row_off + x - bpp] } else { 0 };
            let b = if y > 0 { out[row_off - stride + x] } else { 0 };
            let c = if y > 0 && x >= bpp { out[row_off - stride + x - bpp] } else { 0 };
            out[row_off + x] = match f {
                0 => src[x],
                1 => src[x].wrapping_add(a),
                2 => src[x].wrapping_add(b),
                3 => src[x].wrapping_add(((a as u16 + b as u16) >> 1) as u8),
                4 => src[x].wrapping_add(paeth(a, b, c)),
                _ => return Err(ImageError::CorruptData),
            };
        }
    }
    Ok(out)
}

fn decode_png(data: &[u8]) -> Result<Surface<'static>, ImageError> {
    if data.len() < 33 || &data[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(ImageError::Truncated);
    }
    let mut pos = 8;
    let mut w_u = 0u32;
    let mut h_u = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut have_ihdr = false;
    let mut plte: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();

    while pos + 12 <= data.len() {
        let len = u32_be(data, pos)? as usize;
        let ctype = &data[pos + 4..pos + 8];
        pos += 8;
        if pos + len + 4 > data.len() {
            return Err(ImageError::Truncated);
        }
        let payload = &data[pos..pos + len];
        pos += len + 4; // skip CRC
        match ctype {
            b"IHDR" => {
                if len < 13 {
                    return Err(ImageError::CorruptData);
                }
                w_u = u32_be(payload, 0)?;
                h_u = u32_be(payload, 4)?;
                bit_depth = payload[8];
                color_type = payload[9];
                interlace = payload[12];
                if payload[10] != 0 || payload[11] != 0 || interlace > 1 {
                    return Err(ImageError::UnsupportedVariant);
                }
                have_ihdr = true;
            }
            b"PLTE" => {
                for ch in payload.chunks_exact(3) {
                    plte.push([ch[0], ch[1], ch[2]]);
                }
            }
            b"tRNS" => {
                trns.extend_from_slice(payload);
            }
            b"IDAT" => idat.extend_from_slice(payload),
            b"IEND" => break,
            _ => {}
        }
    }
    if !have_ihdr || bit_depth != 8 {
        return Err(ImageError::UnsupportedVariant);
    }
    let (w, h) = check_dims(w_u, h_u)?;
    let channels: usize = match color_type {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return Err(ImageError::UnsupportedVariant),
    };
    let raw = inflate_zlib(&idat)?;
    let mut surf = Surface::new(w, h);
    let stride = surf.stride();
    let dst = surf.pixels_mut();

    let to_pixel = |px: &[u8]| -> u32 {
        match color_type {
            0 => Color::rgb(px[0], px[0], px[0]).0,
            2 => Color::rgb(px[0], px[1], px[2]).0,
            3 => {
                let idx = px[0] as usize;
                let rgb = plte.get(idx).copied().unwrap_or([0, 0, 0]);
                let a = trns.get(idx).copied().unwrap_or(255);
                Color::rgba(rgb[0], rgb[1], rgb[2], a).0
            }
            4 => Color::rgba(px[0], px[0], px[0], px[1]).0,
            6 => Color::rgba(px[0], px[1], px[2], px[3]).0,
            _ => 0,
        }
    };

    if interlace == 0 {
        let pixels = unfilter_scanlines(&raw, w as usize, h as usize, channels)?;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let off = (y * w as usize + x) * channels;
                dst[y * stride + x] = to_pixel(&pixels[off..off + channels]);
            }
        }
    } else {
        const X0: [usize; 7] = [0, 4, 0, 2, 0, 1, 0];
        const Y0: [usize; 7] = [0, 0, 4, 0, 2, 0, 1];
        const DX: [usize; 7] = [8, 8, 4, 4, 2, 2, 1];
        const DY: [usize; 7] = [8, 8, 8, 4, 4, 2, 2];
        let mut roff = 0;
        for pass in 0..7 {
            let pw = if w as usize > X0[pass] { (w as usize - X0[pass] + DX[pass] - 1) / DX[pass] } else { 0 };
            let ph = if h as usize > Y0[pass] { (h as usize - Y0[pass] + DY[pass] - 1) / DY[pass] } else { 0 };
            if pw == 0 || ph == 0 {
                continue;
            }
            let pass_bytes = ph * (1 + pw * channels);
            if roff + pass_bytes > raw.len() {
                return Err(ImageError::Truncated);
            }
            let pixels = unfilter_scanlines(&raw[roff..roff + pass_bytes], pw, ph, channels)?;
            roff += pass_bytes;
            for py in 0..ph {
                let y = Y0[pass] + py * DY[pass];
                for px in 0..pw {
                    let x = X0[pass] + px * DX[pass];
                    let off = (py * pw + px) * channels;
                    dst[y * stride + x] = to_pixel(&pixels[off..off + channels]);
                }
            }
        }
    }
    Ok(surf)
}

// =============================================================================================
// GIF (87a / 89a)

fn lzw_decode(data: &[u8], min_code_size: u8, expected: usize) -> Result<Vec<u8>, ImageError> {
    if min_code_size < 2 || min_code_size > 8 {
        return Err(ImageError::CorruptData);
    }
    let clear = 1usize << min_code_size;
    let eoi = clear + 1;
    let mut code_size = min_code_size + 1;
    let mut next_code = eoi + 1;
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut stack = [0u8; 4096];
    for i in 0..clear {
        suffix[i] = i as u8;
    }

    let mut out = Vec::with_capacity(expected);
    let mut br = BitReader::new(data);
    let mut prev: Option<usize> = None;
    let mut first_char = 0u8;

    loop {
        let code = br.read_bits(code_size)? as usize;
        if code == clear {
            code_size = min_code_size + 1;
            next_code = eoi + 1;
            prev = None;
            continue;
        }
        if code == eoi {
            break;
        }
        let mut sp = 0usize;
        let mut c = code;
        if c == next_code {
            let p = prev.ok_or(ImageError::CorruptData)?;
            stack[sp] = first_char;
            sp += 1;
            c = p;
        } else if c > next_code {
            return Err(ImageError::CorruptData);
        }
        while c >= clear {
            if sp >= 4096 {
                return Err(ImageError::CorruptData);
            }
            stack[sp] = suffix[c];
            sp += 1;
            c = prefix[c] as usize;
        }
        first_char = suffix[c];
        stack[sp] = first_char;
        sp += 1;
        while sp > 0 && out.len() < expected {
            sp -= 1;
            out.push(stack[sp]);
        }
        if let Some(p) = prev
            && next_code < 4096
        {
            prefix[next_code] = p as u16;
            suffix[next_code] = first_char;
            next_code += 1;
            if next_code == (1 << code_size) && code_size < 12 {
                code_size += 1;
            }
        }
        prev = Some(code);
        if out.len() >= expected {
            break;
        }
    }
    Ok(out)
}

fn read_gif_subblocks(data: &[u8], pos: &mut usize) -> Result<Vec<u8>, ImageError> {
    let mut out = Vec::new();
    loop {
        if *pos >= data.len() {
            return Err(ImageError::Truncated);
        }
        let sz = data[*pos] as usize;
        *pos += 1;
        if sz == 0 {
            break;
        }
        if *pos + sz > data.len() {
            return Err(ImageError::Truncated);
        }
        out.extend_from_slice(&data[*pos..*pos + sz]);
        *pos += sz;
    }
    Ok(out)
}

fn decode_gif(data: &[u8]) -> Result<Surface<'static>, ImageError> {
    if data.len() < 13 || (&data[..6] != b"GIF87a" && &data[..6] != b"GIF89a") {
        return Err(ImageError::UnsupportedFormat);
    }
    let sw = u16_le(data, 6)? as u32;
    let sh = u16_le(data, 8)? as u32;
    let (w, h) = check_dims(sw, sh)?;
    let flags = data[10];
    let mut pos = 13usize;
    let mut gct: Vec<[u8; 3]> = Vec::new();
    if (flags & 0x80) != 0 {
        let count = 1usize << ((flags & 0x07) + 1);
        if pos + count * 3 > data.len() {
            return Err(ImageError::Truncated);
        }
        for _ in 0..count {
            gct.push([data[pos], data[pos + 1], data[pos + 2]]);
            pos += 3;
        }
    }

    let mut transp: Option<u8> = None;
    while pos < data.len() {
        let block = data[pos];
        pos += 1;
        match block {
            0x21 => {
                if pos >= data.len() {
                    return Err(ImageError::Truncated);
                }
                let ext = data[pos];
                pos += 1;
                let sub = read_gif_subblocks(data, &mut pos)?;
                if ext == 0xF9 && sub.len() >= 4 && (sub[0] & 0x01) != 0 {
                    transp = Some(sub[3]);
                }
            }
            0x2C => {
                if pos + 9 > data.len() {
                    return Err(ImageError::Truncated);
                }
                let ix = u16_le(data, pos)? as usize;
                let iy = u16_le(data, pos + 2)? as usize;
                let iw = u16_le(data, pos + 4)? as usize;
                let ih = u16_le(data, pos + 6)? as usize;
                let iflags = data[pos + 8];
                pos += 9;
                let mut lct: Vec<[u8; 3]> = Vec::new();
                if (iflags & 0x80) != 0 {
                    let count = 1usize << ((iflags & 0x07) + 1);
                    if pos + count * 3 > data.len() {
                        return Err(ImageError::Truncated);
                    }
                    for _ in 0..count {
                        lct.push([data[pos], data[pos + 1], data[pos + 2]]);
                        pos += 3;
                    }
                }
                let pal = if !lct.is_empty() { &lct } else { &gct };
                if pos >= data.len() {
                    return Err(ImageError::Truncated);
                }
                let min_cs = data[pos];
                pos += 1;
                let compressed = read_gif_subblocks(data, &mut pos)?;
                let indices = lzw_decode(&compressed, min_cs, iw * ih)?;
                let mut surf = Surface::new(w, h);
                let stride = surf.stride();
                let dst = surf.pixels_mut();
                let interlaced = (iflags & 0x40) != 0;
                let mut row_order = Vec::with_capacity(ih);
                if interlaced {
                    for (start, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
                        let mut y = start;
                        while y < ih {
                            row_order.push(y);
                            y += step;
                        }
                    }
                } else {
                    row_order.extend(0..ih);
                }
                for (src_row, &dy_local) in row_order.iter().enumerate() {
                    let y = iy + dy_local;
                    if y >= h as usize {
                        continue;
                    }
                    for dx_local in 0..iw {
                        let x = ix + dx_local;
                        if x >= w as usize {
                            continue;
                        }
                        let idx = indices.get(src_row * iw + dx_local).copied().unwrap_or(0);
                        if transp == Some(idx) {
                            continue;
                        }
                        let rgb = pal.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                        dst[y * stride + x] = Color::rgb(rgb[0], rgb[1], rgb[2]).0;
                    }
                }
                return Ok(surf);
            }
            0x3B => break,
            _ => return Err(ImageError::CorruptData),
        }
    }
    Err(ImageError::CorruptData)
}

// =============================================================================================
// JPEG baseline (SOF0)

const ZIGZAG: [usize; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10,
    17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Default)]
struct JpegHuff {
    counts: [u8; 16],
    syms: Vec<u8>,
}

impl JpegHuff {
    fn decode(&self, jr: &mut JpegBits<'_>) -> Result<u8, ImageError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut idx = 0i32;
        for len in 0..16 {
            code |= jr.read_bit()? as i32;
            let cnt = self.counts[len] as i32;
            if code - cnt < first {
                return self.syms.get((idx + (code - first)) as usize).copied().ok_or(ImageError::CorruptData);
            }
            idx += cnt;
            first += cnt;
            first <<= 1;
            code <<= 1;
        }
        Err(ImageError::CorruptData)
    }
}

struct JpegBits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    bits: u8,
}

impl<'a> JpegBits<'a> {
    fn new(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos, buf: 0, bits: 0 }
    }

    fn next_byte(&mut self) -> Result<u8, ImageError> {
        if self.pos >= self.data.len() {
            return Err(ImageError::Truncated);
        }
        let b = self.data[self.pos];
        self.pos += 1;
        if b == 0xFF {
            if self.pos >= self.data.len() {
                return Err(ImageError::Truncated);
            }
            let n = self.data[self.pos];
            if n == 0x00 {
                self.pos += 1;
            } else {
                // Hit a marker; back up so caller can inspect it.
                self.pos -= 1;
                return Ok(0);
            }
        }
        Ok(b)
    }

    fn read_bit(&mut self) -> Result<u32, ImageError> {
        if self.bits == 0 {
            let b = self.next_byte()?;
            self.buf = b as u32;
            self.bits = 8;
        }
        self.bits -= 1;
        Ok((self.buf >> self.bits) & 1)
    }

    fn read_bits(&mut self, n: u8) -> Result<i32, ImageError> {
        let mut v = 0i32;
        for _ in 0..n {
            v = (v << 1) | self.read_bit()? as i32;
        }
        Ok(v)
    }

    fn extend(v: i32, n: u8) -> i32 {
        if n == 0 {
            return 0;
        }
        if v < (1 << (n - 1)) {
            v - ((1 << n) - 1)
        } else {
            v
        }
    }

    fn reset_restart(&mut self) -> Result<(), ImageError> {
        self.buf = 0;
        self.bits = 0;
        if self.pos + 2 <= self.data.len() && self.data[self.pos] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.pos + 1]) {
            self.pos += 2;
        }
        Ok(())
    }
}

fn idct_8x8(block: &mut [i32; 64]) {
    const W1: i32 = 2841;
    const W2: i32 = 2676;
    const W3: i32 = 2408;
    const W5: i32 = 1609;
    const W6: i32 = 1108;
    const W7: i32 = 565;

    for r in 0..8 {
        let b = &mut block[r * 8..r * 8 + 8];
        if b[1] == 0 && b[2] == 0 && b[3] == 0 && b[4] == 0 && b[5] == 0 && b[6] == 0 && b[7] == 0 {
            let dc = b[0] << 3;
            b.fill(dc);
            continue;
        }
        let mut x0 = (b[0] << 11) + 128;
        let mut x1 = b[4] << 11;
        let mut x2 = b[6];
        let mut x3 = b[2];
        let mut x4 = b[1];
        let mut x5 = b[7];
        let mut x6 = b[5];
        let mut x7 = b[3];

        let mut x8 = W7 * (x4 + x5);
        x4 = x8 + (W1 - W7) * x4;
        x5 = x8 - (W1 + W7) * x5;
        x8 = W3 * (x6 + x7);
        x6 = x8 - (W3 - W5) * x6;
        x7 = x8 - (W3 + W5) * x7;

        x8 = x0 + x1;
        x0 -= x1;
        x1 = W6 * (x3 + x2);
        x2 = x1 - (W2 + W6) * x2;
        x3 = x1 + (W2 - W6) * x3;
        x1 = x4 + x6;
        x4 -= x6;
        x6 = x5 + x7;
        x5 -= x7;

        x7 = x8 + x3;
        x8 -= x3;
        x3 = x0 + x2;
        x0 -= x2;
        x2 = (181 * (x4 + x5) + 128) >> 8;
        x4 = (181 * (x4 - x5) + 128) >> 8;

        b[0] = (x7 + x1) >> 8;
        b[1] = (x3 + x2) >> 8;
        b[2] = (x0 + x4) >> 8;
        b[3] = (x8 + x6) >> 8;
        b[4] = (x8 - x6) >> 8;
        b[5] = (x0 - x4) >> 8;
        b[6] = (x3 - x2) >> 8;
        b[7] = (x7 - x1) >> 8;
    }

    for c in 0..8 {
        let mut x0 = (block[c] << 8) + 8192;
        let mut x1 = block[32 + c] << 8;
        let mut x2 = block[48 + c];
        let mut x3 = block[16 + c];
        let mut x4 = block[8 + c];
        let mut x5 = block[56 + c];
        let mut x6 = block[40 + c];
        let mut x7 = block[24 + c];

        let mut x8 = W7 * (x4 + x5) + 4;
        x4 = (x8 + (W1 - W7) * x4) >> 3;
        x5 = (x8 - (W1 + W7) * x5) >> 3;
        x8 = W3 * (x6 + x7) + 4;
        x6 = (x8 - (W3 - W5) * x6) >> 3;
        x7 = (x8 - (W3 + W5) * x7) >> 3;

        x8 = x0 + x1;
        x0 -= x1;
        x1 = W6 * (x3 + x2) + 4;
        x2 = (x1 - (W2 + W6) * x2) >> 3;
        x3 = (x1 + (W2 - W6) * x3) >> 3;
        x1 = x4 + x6;
        x4 -= x6;
        x6 = x5 + x7;
        x5 -= x7;

        x7 = x8 + x3;
        x8 -= x3;
        x3 = x0 + x2;
        x0 -= x2;
        x2 = (181 * (x4 + x5) + 128) >> 8;
        x4 = (181 * (x4 - x5) + 128) >> 8;

        let clamp = |v: i32| (v + 128).clamp(0, 255);
        block[c] = clamp((x7 + x1) >> 14);
        block[8 + c] = clamp((x3 + x2) >> 14);
        block[16 + c] = clamp((x0 + x4) >> 14);
        block[24 + c] = clamp((x8 + x6) >> 14);
        block[32 + c] = clamp((x8 - x6) >> 14);
        block[40 + c] = clamp((x0 - x4) >> 14);
        block[48 + c] = clamp((x3 - x2) >> 14);
        block[56 + c] = clamp((x7 - x1) >> 14);
    }
}

#[derive(Clone, Copy, Default)]
struct JpegComp {
    id: u8,
    hs: u8,
    vs: u8,
    qt: u8,
    dc_t: u8,
    ac_t: u8,
}

fn decode_jpeg(data: &[u8]) -> Result<Surface<'static>, ImageError> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(ImageError::UnsupportedFormat);
    }
    let mut pos = 2usize;
    let mut qtabs = [[0i32; 64]; 4];
    let mut dc_tabs: [JpegHuff; 4] = Default::default();
    let mut ac_tabs: [JpegHuff; 4] = Default::default();
    let mut comps = [JpegComp::default(); 4];
    let mut ncomp = 0usize;
    let mut w = 0i32;
    let mut h = 0i32;
    let mut restart_interval = 0u16;

    while pos + 1 < data.len() {
        if data[pos] != 0xFF {
            pos += 1;
            continue;
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            return Err(ImageError::Truncated);
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xD9 {
            return Err(ImageError::CorruptData);
        }
        if marker == 0x00 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        let seg_len = u16_be(data, pos)? as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            return Err(ImageError::Truncated);
        }
        let seg = &data[pos + 2..pos + seg_len];
        pos += seg_len;

        match marker {
            0xDB => {
                let mut p = 0;
                while p < seg.len() {
                    let info = seg[p];
                    p += 1;
                    let prec = info >> 4;
                    let id = (info & 0x0F) as usize;
                    if prec != 0 || id >= 4 || p + 64 > seg.len() {
                        return Err(ImageError::UnsupportedVariant);
                    }
                    for i in 0..64 {
                        qtabs[id][ZIGZAG[i]] = seg[p + i] as i32;
                    }
                    p += 64;
                }
            }
            0xC0 => {
                if seg.len() < 6 || seg[0] != 8 {
                    return Err(ImageError::UnsupportedVariant);
                }
                let sh = u16_be(seg, 1)? as u32;
                let sw = u16_be(seg, 3)? as u32;
                let (iw, ih) = check_dims(sw, sh)?;
                w = iw;
                h = ih;
                ncomp = seg[5] as usize;
                if !matches!(ncomp, 1 | 3) || seg.len() < 6 + ncomp * 3 {
                    return Err(ImageError::UnsupportedVariant);
                }
                for i in 0..ncomp {
                    let o = 6 + i * 3;
                    comps[i].id = seg[o];
                    comps[i].hs = (seg[o + 1] >> 4).clamp(1, 2);
                    comps[i].vs = (seg[o + 1] & 0x0F).clamp(1, 2);
                    comps[i].qt = seg[o + 2].min(3);
                }
            }
            0xC2 => return Err(ImageError::UnsupportedVariant), // progressive
            0xC4 => {
                let mut p = 0;
                while p < seg.len() {
                    if p + 17 > seg.len() {
                        return Err(ImageError::Truncated);
                    }
                    let info = seg[p];
                    let tc = info >> 4;
                    let th = (info & 0x0F) as usize;
                    if th >= 4 || tc > 1 {
                        return Err(ImageError::CorruptData);
                    }
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&seg[p + 1..p + 17]);
                    p += 17;
                    let total: usize = counts.iter().map(|&c| c as usize).sum();
                    if p + total > seg.len() {
                        return Err(ImageError::Truncated);
                    }
                    let syms = seg[p..p + total].to_vec();
                    p += total;
                    let tab = JpegHuff { counts, syms };
                    if tc == 0 { dc_tabs[th] = tab; } else { ac_tabs[th] = tab; }
                }
            }
            0xDD => {
                if seg.len() >= 2 {
                    restart_interval = u16_be(seg, 0)?;
                }
            }
            0xDA => {
                if w == 0 || h == 0 || seg.is_empty() {
                    return Err(ImageError::CorruptData);
                }
                let ns = seg[0] as usize;
                if ns != ncomp || seg.len() < 1 + ns * 2 {
                    return Err(ImageError::UnsupportedVariant);
                }
                for i in 0..ns {
                    let cid = seg[1 + i * 2];
                    let tbl = seg[2 + i * 2];
                    for c in &mut comps[..ncomp] {
                        if c.id == cid {
                            c.dc_t = (tbl >> 4).min(3);
                            c.ac_t = (tbl & 0x0F).min(3);
                        }
                    }
                }
                let max_h = comps[..ncomp].iter().map(|c| c.hs).max().unwrap_or(1) as usize;
                let max_v = comps[..ncomp].iter().map(|c| c.vs).max().unwrap_or(1) as usize;
                let mcu_w = max_h * 8;
                let mcu_h = max_v * 8;
                let mcus_x = (w as usize + mcu_w - 1) / mcu_w;
                let mcus_y = (h as usize + mcu_h - 1) / mcu_h;

                let mut surf = Surface::new(w, h);
                let stride = surf.stride();
                let dst = surf.pixels_mut();
                let mut jr = JpegBits::new(data, pos);
                let mut dc_pred = [0i32; 4];
                let mut mcu_count = 0usize;

                let mut y_buf = vec![0i32; mcu_w * mcu_h];
                let mut cb_buf = vec![128i32; mcu_w * mcu_h];
                let mut cr_buf = vec![128i32; mcu_w * mcu_h];

                for my in 0..mcus_y {
                    for mx in 0..mcus_x {
                        if restart_interval > 0 && mcu_count > 0 && mcu_count % restart_interval as usize == 0 {
                            dc_pred = [0; 4];
                            jr.reset_restart()?;
                        }
                        mcu_count += 1;

                        for ci in 0..ncomp {
                            let c = comps[ci];
                            let q = &qtabs[c.qt as usize];
                            let dc_h = &dc_tabs[c.dc_t as usize];
                            let ac_h = &ac_tabs[c.ac_t as usize];
                            let hs = c.hs as usize;
                            let vs = c.vs as usize;
                            for by in 0..vs {
                                for bx in 0..hs {
                                    let mut blk = [0i32; 64];
                                    let cat = dc_h.decode(&mut jr)?;
                                    let diff = JpegBits::extend(jr.read_bits(cat)?, cat);
                                    dc_pred[ci] += diff;
                                    blk[0] = dc_pred[ci] * q[0];
                                    let mut k = 1usize;
                                    while k < 64 {
                                        let rs = ac_h.decode(&mut jr)?;
                                        if rs == 0 {
                                            break;
                                        }
                                        let run = (rs >> 4) as usize;
                                        let sz = rs & 0x0F;
                                        k += run;
                                        if k >= 64 {
                                            return Err(ImageError::CorruptData);
                                        }
                                        blk[ZIGZAG[k]] = JpegBits::extend(jr.read_bits(sz)?, sz) * q[ZIGZAG[k]];
                                        k += 1;
                                    }
                                    idct_8x8(&mut blk);
                                    let sx = max_h / hs;
                                    let sy = max_v / vs;
                                    let target = match ci {
                                        0 => &mut y_buf,
                                        1 => &mut cb_buf,
                                        _ => &mut cr_buf,
                                    };
                                    for py in 0..8 {
                                        for px in 0..8 {
                                            let val = blk[py * 8 + px];
                                            for oy in 0..sy {
                                                for ox in 0..sx {
                                                    let xx = (bx * 8 + px) * sx + ox;
                                                    let yy = (by * 8 + py) * sy + oy;
                                                    target[yy * mcu_w + xx] = val;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }

                        for yy in 0..mcu_h {
                            let py = my * mcu_h + yy;
                            if py >= h as usize {
                                break;
                            }
                            for xx in 0..mcu_w {
                                let px = mx * mcu_w + xx;
                                if px >= w as usize {
                                    break;
                                }
                                let idx = yy * mcu_w + xx;
                                let yv = y_buf[idx];
                                let col = if ncomp == 1 {
                                    let g = yv as u8;
                                    Color::rgb(g, g, g)
                                } else {
                                    let cb = cb_buf[idx] - 128;
                                    let cr = cr_buf[idx] - 128;
                                    let r = (yv + ((359 * cr) >> 8)).clamp(0, 255) as u8;
                                    let g = (yv - ((88 * cb + 183 * cr) >> 8)).clamp(0, 255) as u8;
                                    let b = (yv + ((454 * cb) >> 8)).clamp(0, 255) as u8;
                                    Color::rgb(r, g, b)
                                };
                                dst[py * stride + px] = col.0;
                            }
                        }
                    }
                }
                return Ok(surf);
            }
            _ => {}
        }
    }
    Err(ImageError::CorruptData)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ppm_and_bmp_and_tga_round_trip() {
        let ppm = b"P6\n2 1\n255\n\xFF\x00\x00\x00\xFF\x00";
        let d = decode_image(ppm).unwrap();
        assert_eq!(d.format, ImageFormat::Ppm);
        assert_eq!(d.surface.size(), crate::Size::new(2, 1));
        assert_eq!(d.surface.pixel(0, 0), Some(Color::rgb(255, 0, 0).0));
        assert_eq!(d.surface.pixel(1, 0), Some(Color::rgb(0, 255, 0).0));

        // 2x1 24-bit BMP (red, blue), row padded to 8 bytes.
        let mut bmp = vec![0u8; 54 + 8];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&2u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1u32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
        bmp[54..60].copy_from_slice(&[0, 0, 255, 255, 0, 0]);
        let d = decode_image(&bmp).unwrap();
        assert_eq!(d.format, ImageFormat::Bmp);
        assert_eq!(d.surface.pixel(0, 0), Some(Color::rgb(255, 0, 0).0));
        assert_eq!(d.surface.pixel(1, 0), Some(Color::rgb(0, 0, 255).0));

        // 2x1 24-bit top-down TGA.
        let mut tga = vec![0u8; 18 + 6];
        tga[2] = 2;
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&1u16.to_le_bytes());
        tga[16] = 24;
        tga[17] = 0x20;
        tga[18..24].copy_from_slice(&[0, 255, 0, 255, 255, 255]);
        let d = decode_image(&tga).unwrap();
        assert_eq!(d.format, ImageFormat::Tga);
        assert_eq!(d.surface.pixel(0, 0), Some(Color::rgb(0, 255, 0).0));
        assert_eq!(d.surface.pixel(1, 0), Some(Color::rgb(255, 255, 255).0));
    }

    #[test]
    fn rotate_90_cw_and_ccw_preserves_pixels() {
        let mut s = Surface::new(2, 1);
        s.canvas().set_pixel(0, 0, Color::rgb(255, 0, 0));
        s.canvas().set_pixel(1, 0, Color::rgb(0, 0, 255));
        let cw = rotate_cw(&s);
        assert_eq!(cw.size(), crate::Size::new(1, 2));
        assert_eq!(cw.pixel(0, 0), Some(Color::rgb(255, 0, 0).0));
        assert_eq!(cw.pixel(0, 1), Some(Color::rgb(0, 0, 255).0));
        let ccw = rotate_ccw(&cw);
        assert_eq!(ccw.size(), crate::Size::new(2, 1));
        assert_eq!(ccw.pixel(0, 0), Some(Color::rgb(255, 0, 0).0));
        assert_eq!(ccw.pixel(1, 0), Some(Color::rgb(0, 0, 255).0));
    }

    #[test]
    fn bundled_sample_images_decode_cleanly() {
        let png = decode_image(include_bytes!("../../../assets/samples/maxos_aurora.png")).unwrap();
        assert_eq!(png.format, ImageFormat::Png);
        assert_eq!(png.surface.size(), crate::Size::new(320, 200));

        let bmp = decode_image(include_bytes!("../../../assets/samples/prisma_palette.bmp")).unwrap();
        assert_eq!(bmp.format, ImageFormat::Bmp);
        assert_eq!(bmp.surface.size(), crate::Size::new(240, 160));

        let gif = decode_image(include_bytes!("../../../assets/samples/wave_grid.gif")).unwrap();
        assert_eq!(gif.format, ImageFormat::Gif);
        assert_eq!(gif.surface.size(), crate::Size::new(200, 150));

        let jpg = decode_image(include_bytes!("../../../assets/samples/sunset_horizon.jpg")).unwrap();
        assert_eq!(jpg.format, ImageFormat::Jpeg);
        assert_eq!(jpg.surface.size(), crate::Size::new(256, 160));
    }
}
