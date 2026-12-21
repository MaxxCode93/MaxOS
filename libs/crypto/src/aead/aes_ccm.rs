//! AES-128-CCM (NIST SP 800-38C) with 13-byte nonce (`L = 2`) and 8-byte tag (`M = 8`),
//! as used by IEEE 802.11i CCMP (WPA2).

use crate::cipher::aes::Aes128;
use crate::ct::eq_bytes;
use crate::error::{Error, Result};
use crate::zeroize::Zeroize;

pub struct Aes128Ccm {
    aes: Aes128,
}

impl Aes128Ccm {
    pub fn new(key: &[u8; 16]) -> Self {
        Self {
            aes: Aes128::new(key),
        }
    }

    fn cbc_mac(&self, nonce: &[u8; 13], aad: &[u8], pt: &[u8]) -> [u8; 8] {
        // B_0: Flags = 0x40 (Adata) | ((M-2)/2 << 3) | (L-1) = 0x40 | (3 << 3) | 1 = 0x59
        //      (or 0x19 if aad is empty), followed by 13-byte nonce and 2-byte big-endian len(pt).
        let mut x = [0u8; 16];
        x[0] = if aad.is_empty() { 0x19 } else { 0x59 };
        x[1..14].copy_from_slice(nonce);
        x[14..16].copy_from_slice(&(pt.len() as u16).to_be_bytes());
        self.aes.encrypt_block(&mut x);

        if !aad.is_empty() {
            // Encode AAD length (2 bytes big-endian for len < 0xFF00) + AAD bytes, zero-padded.
            let mut blk = [0u8; 16];
            let alen = (aad.len() as u16).to_be_bytes();
            blk[0] = alen[0];
            blk[1] = alen[1];
            let first = aad.len().min(14);
            blk[2..2 + first].copy_from_slice(&aad[..first]);
            for i in 0..16 {
                x[i] ^= blk[i];
            }
            self.aes.encrypt_block(&mut x);
            let mut off = first;
            while off < aad.len() {
                let take = (aad.len() - off).min(16);
                blk = [0u8; 16];
                blk[..take].copy_from_slice(&aad[off..off + take]);
                for i in 0..16 {
                    x[i] ^= blk[i];
                }
                self.aes.encrypt_block(&mut x);
                off += take;
            }
        }

        for chunk in pt.chunks(16) {
            for (i, &b) in chunk.iter().enumerate() {
                x[i] ^= b;
            }
            self.aes.encrypt_block(&mut x);
        }

        let mut mac = [0u8; 8];
        mac.copy_from_slice(&x[..8]);
        x.zeroize();
        mac
    }

    fn ctr_xor(&self, nonce: &[u8; 13], counter_start: u16, buf: &mut [u8]) {
        let mut ctr = counter_start;
        for chunk in buf.chunks_mut(16) {
            let mut s = [0u8; 16];
            s[0] = 0x01; // L - 1 = 1
            s[1..14].copy_from_slice(nonce);
            s[14..16].copy_from_slice(&ctr.to_be_bytes());
            self.aes.encrypt_block(&mut s);
            for (b, &sb) in chunk.iter_mut().zip(s.iter()) {
                *b ^= sb;
            }
            s.zeroize();
            ctr = ctr.wrapping_add(1);
        }
    }

    /// Encrypts `buf` in place and returns the 8-byte MIC tag.
    pub fn seal_in_place(&self, nonce: &[u8; 13], aad: &[u8], buf: &mut [u8]) -> [u8; 8] {
        let mut tag = self.cbc_mac(nonce, aad, buf);
        self.ctr_xor(nonce, 1, buf);
        self.ctr_xor(nonce, 0, &mut tag);
        tag
    }

    /// Decrypts `buf` in place and verifies `tag` in constant time.
    /// On authentication failure, `buf` is zeroed and `Err(Error::AuthenticationFailed)` is returned.
    pub fn open_in_place(
        &self,
        nonce: &[u8; 13],
        aad: &[u8],
        buf: &mut [u8],
        tag: &[u8; 8],
    ) -> Result<()> {
        let mut expected_s0 = [0u8; 8];
        self.ctr_xor(nonce, 0, &mut expected_s0);
        let mut recv_mac = *tag;
        for i in 0..8 {
            recv_mac[i] ^= expected_s0[i];
        }
        expected_s0.zeroize();

        self.ctr_xor(nonce, 1, buf);
        let calc_mac = self.cbc_mac(nonce, aad, buf);
        if !eq_bytes(&calc_mac, &recv_mac).into_bool() {
            buf.zeroize();
            return Err(Error::AuthenticationFailed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tamper() {
        let key = [0x42u8; 16];
        let nonce = [0x11u8; 13];
        let aad = b"802.11-hdr";
        let orig = b"Hello WPA2 CCMP payload!";
        let mut buf = *orig;
        let ccm = Aes128Ccm::new(&key);
        let tag = ccm.seal_in_place(&nonce, aad, &mut buf);
        assert_ne!(&buf, orig);
        ccm.open_in_place(&nonce, aad, &mut buf, &tag).unwrap();
        assert_eq!(&buf, orig);

        // Tamper tag -> AuthenticationFailed and buffer zeroed.
        let mut bad_tag = tag;
        bad_tag[0] ^= 1;
        assert_eq!(
            ccm.open_in_place(&nonce, aad, &mut buf, &bad_tag),
            Err(Error::AuthenticationFailed)
        );
        assert_eq!(buf, [0u8; 24]);
    }
}
