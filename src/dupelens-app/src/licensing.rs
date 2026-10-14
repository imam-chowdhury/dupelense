//! What the user may do: without a key the free version removes at most `FREE_REMOVALS_PER_DAY` photos per day
//! (remembered across restarts, see `dupelens_core::quota`); with a valid key removal is unlimited. Scanning, comparing,
//! restoring and every other feature are never limited.
//!
//! The key is kept in a file next to the other app data (`license.key`) and is deleted when DupeLens is uninstalled, so a
//! reinstall asks for the key again; the daily allowance lives in the registry and survives a reinstall.

use dupelens_core::license::{self, License, FREE_REMOVALS_PER_DAY};
use dupelens_core::quota::{Quota, Stored};

/// Address opened by "Buy now". Change here when the product page has its own address.
pub const BUY_URL: &str = "https://automatebd.xyz";

/// File (in the app data folder) that holds the key text. The uninstaller deletes it.
pub const KEY_FILE: &str = "license.key";

pub struct Entitlement {
    license: Option<License>,
    quota: Quota,
}

impl Entitlement {
    /// `stored_key` is the text of `license.key` (if any); a key that no longer verifies (damaged, withdrawn) is ignored.
    pub fn new(stored_key: Option<String>, stored_quota: Stored, today: u32) -> Self {
        Self {
            license: stored_key.and_then(|k| license::verify(&k).ok()),
            quota: Quota::for_today(stored_quota, today, FREE_REMOVALS_PER_DAY),
        }
    }

    pub fn is_licensed(&self) -> bool {
        self.license.is_some()
    }

    pub fn set_license(&mut self, l: Option<License>) {
        self.license = l;
    }

    pub fn quota(&self) -> Quota {
        self.quota
    }

    /// Call when the date may have changed (the program can stay open past midnight).
    pub fn roll(&mut self, today: u32) {
        self.quota = Quota::for_today(Stored::Value(self.quota), today, FREE_REMOVALS_PER_DAY);
    }

    /// Removals still allowed today; `None` means unlimited.
    pub fn remaining(&self) -> Option<u32> {
        if self.is_licensed() {
            None
        } else {
            Some(FREE_REMOVALS_PER_DAY.saturating_sub(self.quota.used))
        }
    }

    pub fn allows(&self, n: usize) -> bool {
        self.remaining().map(|r| n as u64 <= r as u64).unwrap_or(true)
    }

    /// Count photos that were really removed.
    pub fn record(&mut self, removed: usize) {
        self.quota.used = self.quota.used.saturating_add(removed.min(u32::MAX as usize) as u32);
    }

    pub fn banner(&self) -> String {
        match self.remaining() {
            None => String::new(),
            Some(r) => format!("Free version: {r} of {FREE_REMOVALS_PER_DAY} removals left today"),
        }
    }

    pub fn about_text(&self) -> String {
        match &self.license {
            Some(l) if l.name.is_empty() => format!("Licensed. Removal is unlimited. (Key issued {}, id {}.)", l.issued, l.id),
            Some(l) => format!("Licensed to {}. Removal is unlimited. (Key issued {}, id {}.)", l.name, l.issued, l.id),
            None => format!(
                "Free version: up to {FREE_REMOVALS_PER_DAY} photos can be removed per day ({} left today). Scanning, comparing and restoring are never limited. Enter a key to remove without limits.",
                self.remaining().unwrap_or(0)
            ),
        }
    }

    /// Why a removal of `n` photos is not allowed, or an empty string.
    pub fn block_reason(&self, n: usize) -> String {
        match self.remaining() {
            Some(r) if n as u64 > r as u64 => {
                if r == 0 {
                    format!("The free version has no removals left today ({FREE_REMOVALS_PER_DAY} per day; the allowance comes back tomorrow). Enter a licence key to remove without limits.")
                } else {
                    format!(
                        "You selected {n} photos but the free version can remove only {r} more today ({FREE_REMOVALS_PER_DAY} per day). Untick some photos, or enter a licence key to remove without limits."
                    )
                }
            }
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u32 = 740_000;

    fn fresh() -> Entitlement {
        Entitlement::new(None, Stored::Missing, DAY)
    }

    #[test]
    fn free_days_count_down_and_block() {
        let mut e = fresh();
        assert_eq!(e.remaining(), Some(15));
        assert!(e.allows(15) && !e.allows(16));
        assert_eq!(e.block_reason(15), "");
        assert!(e.block_reason(16).contains("only 15 more"));
        e.record(10);
        assert_eq!(e.remaining(), Some(5));
        assert_eq!(e.banner(), "Free version: 5 of 15 removals left today");
        assert!(!e.allows(6));
        e.record(5);
        assert_eq!(e.remaining(), Some(0));
        assert!(e.block_reason(1).contains("no removals left"));
        e.record(1000);
        assert_eq!(e.remaining(), Some(0), "never goes negative");
    }

    #[test]
    fn allowance_survives_a_restart_and_resets_the_next_day() {
        let mut e = fresh();
        e.record(15);
        // "restart" the program the same day with what was saved
        let again = Entitlement::new(None, Stored::Value(e.quota()), DAY);
        assert_eq!(again.remaining(), Some(0));
        // the next morning
        let tomorrow = Entitlement::new(None, Stored::Value(e.quota()), DAY + 1);
        assert_eq!(tomorrow.remaining(), Some(15));
        // left open past midnight
        e.roll(DAY + 1);
        assert_eq!(e.remaining(), Some(15));
        // an edited stored value does not give a fresh allowance
        assert_eq!(Entitlement::new(None, Stored::Tampered, DAY).remaining(), Some(0));
    }

    #[test]
    fn a_key_removes_every_limit() {
        let mut e = fresh();
        e.record(15);
        e.set_license(Some(License { id: "0011223344556677".into(), name: "Acme".into(), issued: "2026-10-14".into(), edition: 1 }));
        assert_eq!(e.remaining(), None);
        assert!(e.allows(1_000_000));
        assert_eq!(e.banner(), "");
        assert!(e.about_text().starts_with("Licensed to Acme."));
        e.set_license(None);
        assert_eq!(e.remaining(), Some(0), "removing the key puts the day's count back in force");
    }

    #[test]
    fn stored_garbage_key_is_ignored() {
        assert!(!Entitlement::new(Some("not a key".into()), Stored::Missing, DAY).is_licensed());
        assert!(!Entitlement::new(None, Stored::Missing, DAY).is_licensed());
    }
}
