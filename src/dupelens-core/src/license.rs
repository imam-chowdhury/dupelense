//! Licence keys. A key is a short signed token that anyone can check offline but only the holder of the private
//! signing key can create. The program contains only the public key.
//!
//! Layout of the signed payload (little endian):
//!   version u8 (=1) | id [u8; 8] | issued u16 (days since 2026-01-01) | edition u8 | name_len u8 | name (UTF-8)
//! followed by a 64-byte Ed25519 signature over `DOMAIN || payload`. The whole thing is written in Base32 with an
//! alphabet that has no look-alike characters, grouped for readability: `DL1-XXXXX-XXXXX-...`.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use std::fmt;

/// Removals allowed per run of the program without a key.
pub const FREE_REMOVALS_PER_SESSION: u32 = 15;

/// Public half of the signing key (the private half is never part of the program or the repository).
pub const PUBLIC_KEY: [u8; 32] = [0x27, 0x07, 0xa7, 0x2e, 0x80, 0xca, 0x09, 0x7c, 0x11, 0xe3, 0x01, 0x49, 0x3d, 0x7c, 0x69, 0x36, 0x6c, 0x78, 0x7c, 0x69, 0x74, 0xa5, 0x57, 0x07, 0x32, 0x24, 0x8e, 0x55, 0x36, 0xed, 0xe7, 0xea];

/// Hex ids of keys that must stop working (leaked or refunded). A new release carries the updated list.
const REVOKED: &[&str] = &[];

const DOMAIN: &[u8] = b"DupeLens licence v1\0";
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const HEADER_LEN: usize = 1 + 8 + 2 + 1 + 1;
const SIG_LEN: usize = 64;
pub const MAX_NAME_BYTES: usize = 48;
/// 2026-01-01 as days since 1970-01-01.
const EPOCH_2026: i64 = 20454;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct License {
    /// 16 hex characters, unique per key.
    pub id: String,
    pub name: String,
    /// YYYY-MM-DD
    pub issued: String,
    pub edition: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LicenseError {
    /// Not something that looks like a key at all.
    Malformed,
    /// Looks like a key but the signature does not match (mistyped, edited or forged).
    Invalid,
    /// A key made by a newer version of the format.
    Unsupported,
    Revoked,
    NameTooLong,
}

impl fmt::Display for LicenseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LicenseError::Malformed => "That does not look like a DupeLens key. Paste the whole key exactly as you received it.",
            LicenseError::Invalid => "This key is not valid. Check that every character was copied, or contact support.",
            LicenseError::Unsupported => "This key needs a newer version of DupeLens.",
            LicenseError::Revoked => "This key has been withdrawn. Please contact support.",
            LicenseError::NameTooLong => "The name is too long (48 bytes at most).",
        })
    }
}

impl std::error::Error for LicenseError {}

fn encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for &b in bytes {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.chars() {
        let v = ALPHABET.iter().position(|&a| a as char == c)? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    // leftover bits must be the zero padding written by `encode`
    if bits > 0 && (acc & ((1 << bits) - 1)) != 0 {
        return None;
    }
    Some(out)
}

/// Group as DL1-XXXXX-XXXXX-...
fn display(token: &str) -> String {
    let mut s = String::from("DL1");
    for (i, c) in token.chars().enumerate() {
        if i % 5 == 0 {
            s.push('-');
        }
        s.push(c);
    }
    s
}

/// Days since 1970-01-01 -> (year, month, day), proleptic Gregorian.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Today as the `issued` value of a new key.
pub fn today_issued_days() -> u16 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    ((secs / 86_400) as i64 - EPOCH_2026).clamp(0, u16::MAX as i64) as u16
}

/// Create a key. Only the vendor's tool calls this (it needs the private seed).
pub fn issue(seed: &[u8; 32], name: &str, id: [u8; 8], issued_days: u16, edition: u8) -> Result<String, LicenseError> {
    let name = name.trim();
    if name.len() > MAX_NAME_BYTES {
        return Err(LicenseError::NameTooLong);
    }
    let mut payload = Vec::with_capacity(HEADER_LEN + name.len());
    payload.push(1u8);
    payload.extend_from_slice(&id);
    payload.extend_from_slice(&issued_days.to_le_bytes());
    payload.push(edition);
    payload.push(name.len() as u8);
    payload.extend_from_slice(name.as_bytes());
    let key = SigningKey::from_bytes(seed);
    let mut signed = DOMAIN.to_vec();
    signed.extend_from_slice(&payload);
    let sig = key.sign(&signed);
    payload.extend_from_slice(&sig.to_bytes());
    Ok(display(&encode(&payload)))
}

/// Check a key typed or pasted by a user against the built-in public key.
pub fn verify(text: &str) -> Result<License, LicenseError> {
    verify_with(text, &PUBLIC_KEY, REVOKED)
}

pub fn verify_with(text: &str, public: &[u8; 32], revoked: &[&str]) -> Result<License, LicenseError> {
    let mut t: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    if let Some(rest) = t.strip_prefix("DL1") {
        t = rest.to_string();
    }
    t.retain(|c| c != '-');
    let bytes = decode(&t).ok_or(LicenseError::Malformed)?;
    if bytes.len() < HEADER_LEN + SIG_LEN {
        return Err(LicenseError::Malformed);
    }
    if bytes[0] != 1 {
        return Err(LicenseError::Unsupported);
    }
    let name_len = bytes[HEADER_LEN - 1] as usize;
    if bytes.len() != HEADER_LEN + name_len + SIG_LEN {
        return Err(LicenseError::Malformed);
    }
    let (payload, sig) = bytes.split_at(HEADER_LEN + name_len);
    let vk = VerifyingKey::from_bytes(public).map_err(|_| LicenseError::Invalid)?;
    let sig = Signature::from_slice(sig).map_err(|_| LicenseError::Malformed)?;
    let mut signed = DOMAIN.to_vec();
    signed.extend_from_slice(payload);
    vk.verify(&signed, &sig).map_err(|_| LicenseError::Invalid)?;
    let id: String = payload[1..9].iter().map(|b| format!("{b:02x}")).collect();
    if revoked.iter().any(|r| r.eq_ignore_ascii_case(&id)) {
        return Err(LicenseError::Revoked);
    }
    let days = u16::from_le_bytes([payload[9], payload[10]]) as i64;
    let (y, m, d) = civil_from_days(EPOCH_2026 + days);
    let name = std::str::from_utf8(&payload[HEADER_LEN..]).map_err(|_| LicenseError::Malformed)?.to_string();
    Ok(License { id, name, issued: format!("{y:04}-{m:02}-{d:02}"), edition: payload[HEADER_LEN - 2] })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [7; 32];
    const OTHER: [u8; 32] = [9; 32];

    fn public(seed: &[u8; 32]) -> [u8; 32] {
        SigningKey::from_bytes(seed).verifying_key().to_bytes()
    }

    #[test]
    fn issued_key_verifies_and_reports_its_details() {
        let key = issue(&SEED, "Imam Chowdhury", [1, 2, 3, 4, 5, 6, 7, 8], 286, 1).unwrap();
        assert!(key.starts_with("DL1-"));
        let lic = verify_with(&key, &public(&SEED), &[]).unwrap();
        assert_eq!(lic.name, "Imam Chowdhury");
        assert_eq!(lic.id, "0102030405060708");
        assert_eq!(lic.issued, "2026-10-14"); // 2026-01-01 + 286 days
        assert_eq!(lic.edition, 1);
    }

    #[test]
    fn unicode_and_empty_names_work() {
        for name in ["", "ইমাম চৌধুরী", "Ünïcödé Ltd"] {
            let key = issue(&SEED, name, [9; 8], 0, 1).unwrap();
            assert_eq!(verify_with(&key, &public(&SEED), &[]).unwrap().name, name);
        }
        assert_eq!(issue(&SEED, &"x".repeat(49), [0; 8], 0, 1), Err(LicenseError::NameTooLong));
    }

    #[test]
    fn typing_tolerances() {
        let key = issue(&SEED, "A B", [3; 8], 5, 1).unwrap();
        let p = public(&SEED);
        let mangled = format!("  {}\r\n", key.to_lowercase().replace('-', " - "));
        assert!(verify_with(&mangled, &p, &[]).is_ok());
        assert!(verify_with(&key.replace('-', ""), &p, &[]).is_ok());
        assert!(verify_with(&key[4..], &p, &[]).is_ok(), "the DL1 prefix is optional");
    }

    #[test]
    fn every_single_character_change_is_rejected() {
        let key = issue(&SEED, "Customer", [5; 8], 100, 1).unwrap();
        let p = public(&SEED);
        let chars: Vec<char> = key.chars().collect();
        let mut checked = 0;
        for i in 4..chars.len() {
            if chars[i] == '-' {
                continue;
            }
            let mut c = chars.clone();
            c[i] = if c[i] == 'A' { 'B' } else { 'A' };
            let s: String = c.into_iter().collect();
            assert!(verify_with(&s, &p, &[]).is_err(), "change at {i} was accepted");
            checked += 1;
        }
        assert!(checked > 100);
    }

    #[test]
    fn wrong_key_garbage_and_truncation_are_rejected() {
        let key = issue(&SEED, "Customer", [5; 8], 100, 1).unwrap();
        assert_eq!(verify_with(&key, &public(&OTHER), &[]), Err(LicenseError::Invalid));
        assert_eq!(verify_with("hello world", &public(&SEED), &[]), Err(LicenseError::Malformed));
        assert_eq!(verify_with("", &public(&SEED), &[]), Err(LicenseError::Malformed));
        assert!(verify_with(&key[..key.len() - 10], &public(&SEED), &[]).is_err());
        assert!(verify_with(&format!("{key}AAAA"), &public(&SEED), &[]).is_err());
        // a key signed by anyone but the vendor never validates against the built-in public key
        assert!(verify(&key).is_err());
    }

    #[test]
    fn revoked_ids_stop_working() {
        let key = issue(&SEED, "Customer", [0xab; 8], 1, 1).unwrap();
        assert_eq!(verify_with(&key, &public(&SEED), &["ABABABABABABABAB"]), Err(LicenseError::Revoked));
        assert!(verify_with(&key, &public(&SEED), &["0000000000000000"]).is_ok());
    }

    #[test]
    fn calendar_conversion() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(EPOCH_2026), (2026, 1, 1));
        assert_eq!(civil_from_days(EPOCH_2026 + 59), (2026, 3, 1));
        assert_eq!(civil_from_days(EPOCH_2026 + 365 + 59 + 1), (2027, 3, 2));
        assert_eq!(civil_from_days(EPOCH_2026 + 365 * 2 + 59 + 1), (2028, 3, 1)); // 2028 is a leap year: Feb 29 exists
    }
}
