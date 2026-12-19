//! Pure `no_std` parser for Intel `iwlwifi` TLV firmware containers (`.ucode`).
//!
//! Layout: an 88-byte header (`zero`, magic `0x0a4c5749`, a 64-byte
//! human-readable version string, `ver`, `build`, 8 ignored bytes), then TLV
//! records of `type: u32, length: u32, data[length]` padded to a multiple of
//! 4. The loadable images (`SEC_RT`, `SEC_INIT`, `SEC_WOWLAN`) are sequences
//! of sections, each section TLV starting with the device-memory offset its
//! payload belongs at. This crate only parses and validates; loading the
//! sections into the chip is the kernel driver's job (W2).

#![cfg_attr(not(test), no_std)]

pub const MAGIC: u32 = 0x0a4c_5749;
const HEADER_LEN: usize = 88;

/// TLV types this driver cares about (the file may carry many more).
pub mod tlv {
    pub const PROBE_MAX_LEN: u32 = 6;
    pub const FLAGS: u32 = 18;
    pub const SEC_RT: u32 = 19;
    pub const SEC_INIT: u32 = 20;
    pub const SEC_WOWLAN: u32 = 21;
    pub const DEF_CALIB: u32 = 22;
    pub const PHY_SKU: u32 = 23;
    pub const NUM_OF_CPU: u32 = 27;
    pub const API_CHANGES_SET: u32 = 29;
    pub const ENABLED_CAPABILITIES: u32 = 30;
    pub const N_SCAN_CHANNELS: u32 = 31;
    pub const FW_VERSION: u32 = 36;
    pub const CMD_VERSIONS: u32 = 48;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than the fixed header.
    TooSmall,
    /// First word not zero or magic mismatch: not a TLV container.
    BadMagic,
    /// A TLV header or payload runs past the end of the file.
    Truncated,
    /// A section TLV too short to hold its offset word.
    BadSection,
}

fn le32(d: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([d[off], d[off + 1], d[off + 2], d[off + 3]])
}

/// One TLV record.
#[derive(Clone, Copy, Debug)]
pub struct Tlv<'a> {
    pub ty: u32,
    pub data: &'a [u8],
}

/// One loadable section of a `SEC_*` image: payload plus where it goes.
#[derive(Clone, Copy, Debug)]
pub struct Section<'a> {
    pub offset: u32,
    pub data: &'a [u8],
}

/// A parsed firmware container, borrowing the file bytes.
#[derive(Clone, Copy, Debug)]
pub struct Firmware<'a> {
    /// Human-readable version string from the header, NUL-trimmed.
    pub human: &'a str,
    pub ver: u32,
    pub build: u32,
    body: &'a [u8],
}

impl<'a> Firmware<'a> {
    /// Parse and validate the whole container: header, then every TLV's
    /// bounds, so later iteration cannot fail.
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        if data.len() < HEADER_LEN {
            return Err(Error::TooSmall);
        }
        if le32(data, 0) != 0 || le32(data, 4) != MAGIC {
            return Err(Error::BadMagic);
        }
        let raw = &data[8..72];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let human = core::str::from_utf8(&raw[..end]).unwrap_or("");
        let fw = Firmware {
            human,
            ver: le32(data, 72),
            build: le32(data, 76),
            body: &data[HEADER_LEN..],
        };
        // Validate every record once, up front.
        let mut rest = fw.body;
        while !rest.is_empty() {
            if rest.len() < 8 {
                return Err(Error::Truncated);
            }
            let len = le32(rest, 4) as usize;
            let padded = len.checked_add(3).map(|n| n & !3).ok_or(Error::Truncated)?;
            if rest.len() - 8 < padded {
                return Err(Error::Truncated);
            }
            rest = &rest[8 + padded..];
        }
        Ok(fw)
    }

    /// Every TLV record, in file order.
    pub fn tlvs(&self) -> Tlvs<'a> {
        Tlvs { rest: self.body }
    }

    /// Payload of the first TLV of `ty`, if present.
    pub fn find(&self, ty: u32) -> Option<&'a [u8]> {
        self.tlvs().find(|t| t.ty == ty).map(|t| t.data)
    }

    /// First TLV of `ty` read as a little-endian `u32`, if it holds one.
    pub fn find_u32(&self, ty: u32) -> Option<u32> {
        let d = self.find(ty)?;
        (d.len() >= 4).then(|| le32(d, 0))
    }

    /// Sections of one loadable image (`tlv::SEC_RT` / `SEC_INIT` /
    /// `SEC_WOWLAN`), in file order.
    pub fn sections(&self, image: u32) -> Sections<'a> {
        Sections {
            tlvs: self.tlvs(),
            image,
        }
    }

    /// `(count, total payload bytes)` of one loadable image.
    pub fn image_size(&self, image: u32) -> (usize, usize) {
        let mut count = 0;
        let mut bytes = 0;
        for s in self.sections(image) {
            count += 1;
            bytes += s.data.len();
        }
        (count, bytes)
    }
}

pub struct Tlvs<'a> {
    rest: &'a [u8],
}

impl<'a> Iterator for Tlvs<'a> {
    type Item = Tlv<'a>;

    fn next(&mut self) -> Option<Tlv<'a>> {
        if self.rest.len() < 8 {
            return None;
        }
        let ty = le32(self.rest, 0);
        let len = le32(self.rest, 4) as usize;
        let data = &self.rest[8..8 + len];
        self.rest = &self.rest[8 + ((len + 3) & !3)..];
        Some(Tlv { ty, data })
    }
}

pub struct Sections<'a> {
    tlvs: Tlvs<'a>,
    image: u32,
}

impl<'a> Iterator for Sections<'a> {
    type Item = Section<'a>;

    fn next(&mut self) -> Option<Section<'a>> {
        for t in self.tlvs.by_ref() {
            if t.ty != self.image {
                continue;
            }
            if t.data.len() < 4 {
                // `parse` cannot know section shapes; skip a malformed
                // section rather than inventing an offset for it. The real
                // files never do this, and the tests pin that down.
                continue;
            }
            return Some(Section {
                offset: le32(t.data, 0),
                data: &t.data[4..],
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container(tlvs: &[(u32, &[u8])]) -> Vec<u8> {
        let mut d = vec![0u8; HEADER_LEN];
        d[4..8].copy_from_slice(&MAGIC.to_le_bytes());
        d[8..8 + 9].copy_from_slice(b"TestFW-1\0");
        d[72..76].copy_from_slice(&29u32.to_le_bytes());
        for (ty, data) in tlvs {
            d.extend_from_slice(&ty.to_le_bytes());
            d.extend_from_slice(&(data.len() as u32).to_le_bytes());
            d.extend_from_slice(data);
            while d.len() % 4 != 0 {
                d.push(0);
            }
        }
        d
    }

    #[test]
    fn parses_header_and_tlvs() {
        let d = container(&[
            (tlv::PROBE_MAX_LEN, &0x200u32.to_le_bytes()),
            (tlv::FLAGS, &[1, 2, 3]),
        ]);
        let fw = Firmware::parse(&d).unwrap();
        assert_eq!(fw.human, "TestFW-1");
        assert_eq!(fw.ver, 29);
        assert_eq!(fw.find_u32(tlv::PROBE_MAX_LEN), Some(0x200));
        assert_eq!(fw.find(tlv::FLAGS), Some(&[1, 2, 3][..]));
        assert_eq!(fw.tlvs().count(), 2);
    }

    #[test]
    fn sections_carry_offsets() {
        let mut sec = 0x8000u32.to_le_bytes().to_vec();
        sec.extend_from_slice(&[0xaa; 16]);
        let d = container(&[(tlv::SEC_INIT, &sec), (tlv::SEC_RT, &sec)]);
        let fw = Firmware::parse(&d).unwrap();
        let init: Vec<_> = fw.sections(tlv::SEC_INIT).collect();
        assert_eq!(init.len(), 1);
        assert_eq!(init[0].offset, 0x8000);
        assert_eq!(init[0].data, &[0xaa; 16][..]);
        assert_eq!(fw.image_size(tlv::SEC_RT), (1, 16));
    }

    #[test]
    fn rejects_bad_containers() {
        assert_eq!(Firmware::parse(&[0u8; 10]).unwrap_err(), Error::TooSmall);
        let mut d = container(&[]);
        d[4] = 0xff;
        assert_eq!(Firmware::parse(&d).unwrap_err(), Error::BadMagic);
        let mut d = container(&[(tlv::FLAGS, &[1, 2, 3, 4])]);
        d.truncate(d.len() - 2);
        assert_eq!(Firmware::parse(&d).unwrap_err(), Error::Truncated);
    }

    /// The real embedded image: shape pinned so a wrong or corrupt blob
    /// fails here, on the host, instead of on the laptop.
    #[test]
    fn embedded_7265d_image() {
        let data = include_bytes!("../../../kernel/firmware/iwlwifi-7265D-29.ucode");
        assert_eq!(data.len(), 1_036_312);
        let fw = Firmware::parse(data).unwrap();
        assert_eq!(fw.ver, 29);
        assert!(fw.human.starts_with("CoreCycle"), "{}", fw.human);
        assert_eq!(fw.find_u32(tlv::PROBE_MAX_LEN), Some(0x200));
        for image in [tlv::SEC_RT, tlv::SEC_INIT, tlv::SEC_WOWLAN] {
            let (count, bytes) = fw.image_size(image);
            assert_eq!(count, 4, "image {image}");
            assert!(bytes > 300_000, "image {image}: {bytes}");
            for s in fw.sections(image) {
                assert!(!s.data.is_empty());
            }
        }
    }
}
