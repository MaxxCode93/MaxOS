//! PBKDF2-HMAC-SHA1 (RFC 8018) and IEEE 802.11i WPA2-PSK key derivation (PMK + PRF-512).

use crate::mac::hmac::{HmacSha1, HmacSha256};
use crate::zeroize::Zeroize;

/// PBKDF2-HMAC-SHA1: derives `out.len()` bytes from `password`, `salt` and `iterations`.
pub fn pbkdf2_hmac_sha1(password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) {
    if iterations == 0 || out.is_empty() {
        return;
    }
    let prf = HmacSha1::new(password);
    for (block_idx, chunk) in out.chunks_mut(20).enumerate() {
        let ctr = ((block_idx + 1) as u32).to_be_bytes();
        let mut h = prf.clone();
        h.update(salt);
        h.update(&ctr);
        let mut u: [u8; 20] = h.finalize().into_bytes();
        let mut t = u;
        for _ in 1..iterations {
            let mut h = prf.clone();
            h.update(&u);
            u = h.finalize().into_bytes();
            for (tb, &ub) in t.iter_mut().zip(u.iter()) {
                *tb ^= ub;
            }
        }
        chunk.copy_from_slice(&t[..chunk.len()]);
        u.zeroize();
        t.zeroize();
    }
}

/// Derives the 32-byte WPA2-PSK Pairwise Master Key (PMK) using 4096 iterations of PBKDF2-HMAC-SHA1.
pub fn wpa2_pmk(passphrase: &[u8], ssid: &[u8]) -> [u8; 32] {
    let mut pmk = [0u8; 32];
    pbkdf2_hmac_sha1(passphrase, ssid, 4096, &mut pmk);
    pmk
}

/// IEEE 802.11i PRF-512: derives the 64-byte PTK (`KCK[0..16] || KEK[16..32] || TK[32..48] || ...`).
pub fn wpa2_prf512(
    pmk: &[u8; 32],
    aa: &[u8; 6],
    spa: &[u8; 6],
    anonce: &[u8; 32],
    snonce: &[u8; 32],
) -> [u8; 64] {
    let (mac_lo, mac_hi) = if aa < spa { (aa, spa) } else { (spa, aa) };
    let (n_lo, n_hi) = if anonce < snonce { (anonce, snonce) } else { (snonce, anonce) };

    let prf = HmacSha1::new(pmk);
    let mut out = [0u8; 64];
    for (i, chunk) in out.chunks_mut(20).enumerate() {
        let mut h = prf.clone();
        h.update(b"Pairwise key expansion\0");
        h.update(mac_lo);
        h.update(mac_hi);
        h.update(n_lo);
        h.update(n_hi);
        h.update(&[i as u8]);
        let d: [u8; 20] = h.finalize().into_bytes();
        chunk.copy_from_slice(&d[..chunk.len()]);
    }
    out
}

/// PBKDF2-HMAC-SHA256: derives `out.len()` bytes from `password`, `salt` and `iterations`.
pub fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32, out: &mut [u8]) {
    if iterations == 0 || out.is_empty() {
        return;
    }
    let prf = HmacSha256::new(password);
    for (block_idx, chunk) in out.chunks_mut(32).enumerate() {
        let ctr = ((block_idx + 1) as u32).to_be_bytes();
        let mut h = prf.clone();
        h.update(salt);
        h.update(&ctr);
        let mut u: [u8; 32] = h.finalize().into_bytes();
        let mut t = u;
        for _ in 1..iterations {
            let mut h = prf.clone();
            h.update(&u);
            u = h.finalize().into_bytes();
            for (tb, &ub) in t.iter_mut().zip(u.iter()) {
                *tb ^= ub;
            }
        }
        chunk.copy_from_slice(&t[..chunk.len()]);
        u.zeroize();
        t.zeroize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6070_vector() {
        let mut dk = [0u8; 20];
        pbkdf2_hmac_sha1(b"password", b"salt", 4096, &mut dk);
        assert_eq!(
            dk,
            [
                0x4b, 0x00, 0x79, 0x01, 0xb7, 0x65, 0x48, 0x9a, 0xbe, 0xad,
                0x49, 0xd9, 0x26, 0xf7, 0x21, 0xd0, 0x65, 0xa4, 0x29, 0xc1,
            ]
        );
    }

    #[test]
    fn ieee80211i_psk_vector() {
        // IEEE 802.11-2012 Appendix J.4.1: "password" / "IEEE" -> f42c6fc52df0ebef9ebb4b90b38a5f90...
        let pmk = wpa2_pmk(b"password", b"IEEE");
        assert_eq!(
            &pmk[..16],
            &[
                0xf4, 0x2c, 0x6f, 0xc5, 0x2d, 0xf0, 0xeb, 0xef,
                0x9e, 0xbb, 0x4b, 0x90, 0xb3, 0x8a, 0x5f, 0x90,
            ]
        );
    }

    #[test]
    fn rfc7914_test_vector_1() {
        let mut out = [0u8; 32];
        pbkdf2_hmac_sha256(b"password", b"salt", 1, &mut out);
        assert_eq!(
            out,
            [
                0x12, 0x0f, 0xb6, 0xcf, 0xfc, 0xf8, 0xb3, 0x2c,
                0x43, 0xe7, 0x22, 0x52, 0x56, 0xc4, 0xf8, 0x37,
                0xa8, 0x65, 0x48, 0xc9, 0x2c, 0xcc, 0x35, 0x48,
                0x08, 0x05, 0x98, 0x7c, 0xb7, 0x0b, 0xe1, 0x7b,
            ]
        );
    }

    #[test]
    fn rfc7914_test_vector_2() {
        let mut out = [0u8; 32];
        pbkdf2_hmac_sha256(b"password", b"salt", 2, &mut out);
        assert_eq!(
            out,
            [
                0xae, 0x4d, 0x0c, 0x95, 0xaf, 0x6b, 0x46, 0xd3,
                0x2d, 0x0a, 0xdf, 0xf9, 0x28, 0xf0, 0x6d, 0xd0,
                0x2a, 0x30, 0x3f, 0x8e, 0xf3, 0xc2, 0x51, 0xdf,
                0xd6, 0xe2, 0xd8, 0x5a, 0x95, 0x47, 0x4c, 0x43,
            ]
        );
    }

    #[test]
    fn rfc7914_test_vector_4096() {
        let mut out = [0u8; 32];
        pbkdf2_hmac_sha256(b"password", b"salt", 4096, &mut out);
        assert_eq!(
            out,
            [
                0xc5, 0xe4, 0x78, 0xd5, 0x92, 0x88, 0xc8, 0x41,
                0xaa, 0x53, 0x0d, 0xb6, 0x84, 0x5c, 0x4c, 0x8d,
                0x96, 0x28, 0x93, 0xa0, 0x01, 0xce, 0x4e, 0x11,
                0xa4, 0x96, 0x38, 0x73, 0xaa, 0x98, 0x13, 0x4a,
            ]
        );
    }
}
