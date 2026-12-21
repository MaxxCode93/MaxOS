//! PBKDF2-HMAC-SHA1 (RFC 8018) and IEEE 802.11i WPA2-PSK key derivation (PMK + PRF-512).

use crate::mac::hmac::HmacSha1;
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
}
