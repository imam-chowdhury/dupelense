//! The free version's daily allowance, remembered across restarts (and across uninstall/reinstall) so that closing and
//! reopening the program does not hand out a fresh allowance. It is stored in the current user's registry with a
//! checksum, so editing the number by hand is detected. Like every locally stored value it can still be reset by
//! someone who knows how; it is a deterrent, not a vault.

use std::ptr::null_mut;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ};

/// Registry key (under HKEY_CURRENT_USER) and value that hold the allowance.
pub const REG_SUBKEY: &str = r"Software\automatebd.xyz\DupeLens";
const REG_VALUE: &str = "q";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quota {
    /// Local calendar day (days since 0001-01-01, as `chrono::NaiveDate::num_days_from_ce`).
    pub day: u32,
    /// Photos removed on that day.
    pub used: u32,
}

fn mac(day: u32, used: u32) -> String {
    let key = blake3::derive_key("DupeLens free allowance v1", b"automatebd.xyz");
    let h = blake3::keyed_hash(&key, format!("{day}:{used}").as_bytes());
    h.as_bytes()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

impl Quota {
    pub fn encode(&self) -> String {
        format!("{}:{}:{}", self.day, self.used, mac(self.day, self.used))
    }

    /// `None` when the text is not something this program wrote (damaged or edited).
    pub fn decode(s: &str) -> Option<Quota> {
        let mut it = s.trim().split(':');
        let day: u32 = it.next()?.parse().ok()?;
        let used: u32 = it.next()?.parse().ok()?;
        let m = it.next()?;
        if it.next().is_some() || m != mac(day, used) {
            return None;
        }
        Some(Quota { day, used })
    }

    /// The allowance in force on `today`, given what was stored.
    /// * nothing stored: a fresh day;
    /// * stored but altered: treated as used up for today (a deliberate penalty for tampering);
    /// * same day, or the clock was set back: the stored count stays (setting the clock back gains nothing);
    /// * a later day: the count starts again.
    pub fn for_today(stored: Stored, today: u32, limit: u32) -> Quota {
        match stored {
            Stored::Missing => Quota { day: today, used: 0 },
            Stored::Tampered => Quota { day: today, used: limit },
            Stored::Value(q) if q.day >= today => q,
            Stored::Value(_) => Quota { day: today, used: 0 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    Missing,
    Tampered,
    Value(Quota),
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_text(subkey: &str) -> Option<String> {
    let (sk, v) = (wide(subkey), wide(REG_VALUE));
    unsafe {
        let mut size = 0u32;
        if RegGetValueW(HKEY_CURRENT_USER, sk.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), &mut size) != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut size2 = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_CURRENT_USER, sk.as_ptr(), v.as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut size2) != ERROR_SUCCESS {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn write_text(subkey: &str, text: &str) -> bool {
    let (sk, v, data) = (wide(subkey), wide(REG_VALUE), wide(text));
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, sk.as_ptr(), v.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) == ERROR_SUCCESS }
}

/// Read the stored allowance from `subkey` (normally [`REG_SUBKEY`]).
pub fn load(subkey: &str) -> Stored {
    match read_text(subkey) {
        None => Stored::Missing,
        Some(t) => Quota::decode(&t).map(Stored::Value).unwrap_or(Stored::Tampered),
    }
}

/// Remember the allowance. Returns false when the registry could not be written (the program then still enforces the
/// allowance for the current run).
pub fn save(subkey: &str, q: &Quota) -> bool {
    write_text(subkey, &q.encode())
}

/// Remove a subkey tree (used by tests on their own throw-away key; never called on [`REG_SUBKEY`]).
pub fn delete_tree(subkey: &str) {
    let sk = wide(subkey);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, sk.as_ptr());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: u32 = 15;

    #[test]
    fn encode_decode_and_tamper_detection() {
        let q = Quota { day: 740_000, used: 7 };
        assert_eq!(Quota::decode(&q.encode()), Some(q));
        let s = q.encode();
        assert_eq!(Quota::decode(&s.replacen(":7:", ":0:", 1)), None, "lowering the count is detected");
        assert_eq!(Quota::decode(&s.replacen("740000", "740001", 1)), None);
        assert_eq!(Quota::decode("740000:7"), None);
        assert_eq!(Quota::decode("740000:7:0000000000000000"), None);
        assert_eq!(Quota::decode("garbage"), None);
        assert_eq!(Quota::decode(&format!("{s}:x")), None);
    }

    #[test]
    fn rollover_and_clock_rules() {
        let v = |day, used| Stored::Value(Quota { day, used });
        assert_eq!(Quota::for_today(Stored::Missing, 100, LIMIT), Quota { day: 100, used: 0 });
        assert_eq!(Quota::for_today(v(100, 9), 100, LIMIT).used, 9, "same day keeps the count");
        assert_eq!(Quota::for_today(v(100, 9), 101, LIMIT), Quota { day: 101, used: 0 }, "a new day starts again");
        assert_eq!(Quota::for_today(v(100, 9), 90, LIMIT), Quota { day: 100, used: 9 }, "clock set back gains nothing");
        assert_eq!(Quota::for_today(Stored::Tampered, 100, LIMIT).used, LIMIT, "edited value counts as used up");
    }

    #[test]
    fn registry_round_trip_on_a_throwaway_key() {
        let key = format!(r"Software\automatebd.xyz\DupeLensTest-{}", std::process::id());
        assert_eq!(load(&key), Stored::Missing);
        let q = Quota { day: 123_456, used: 11 };
        assert!(save(&key, &q));
        assert_eq!(load(&key), Stored::Value(q));
        assert!(write_text(&key, "123456:0:deadbeefdeadbeef"));
        assert_eq!(load(&key), Stored::Tampered);
        delete_tree(&key);
        assert_eq!(load(&key), Stored::Missing);
    }
}
