//! What the user may do: without a key the free version removes at most `FREE_REMOVALS_PER_SESSION` photos per run
//! of the program; with a valid key removal is unlimited. Scanning, comparing, restoring and every other feature are
//! never limited.

use dupelens_core::license::{self, License, FREE_REMOVALS_PER_SESSION};

/// Address opened by "Buy now". Change here when the product page has its own address.
pub const BUY_URL: &str = "https://automatebd.xyz";

/// Where the key is kept (the same settings table as every other preference).
pub const SETTING_KEY: &str = "license_key";

#[derive(Default)]
pub struct Entitlement {
    license: Option<License>,
    used: u32,
}

impl Entitlement {
    /// `stored` is the key text saved by a previous run; a key that no longer verifies (damaged, withdrawn) is ignored.
    pub fn from_stored(stored: Option<String>) -> Self {
        let license = stored.and_then(|k| license::verify(&k).ok());
        Self { license, used: 0 }
    }

    pub fn is_licensed(&self) -> bool {
        self.license.is_some()
    }

    pub fn set_license(&mut self, l: Option<License>) {
        self.license = l;
    }

    /// Removals still allowed this session; `None` means unlimited.
    pub fn remaining(&self) -> Option<u32> {
        if self.is_licensed() {
            None
        } else {
            Some(FREE_REMOVALS_PER_SESSION.saturating_sub(self.used))
        }
    }

    pub fn allows(&self, n: usize) -> bool {
        self.remaining().map(|r| n as u64 <= r as u64).unwrap_or(true)
    }

    /// Count photos that were really removed.
    pub fn record(&mut self, removed: usize) {
        self.used = self.used.saturating_add(removed.min(u32::MAX as usize) as u32);
    }

    pub fn banner(&self) -> String {
        match self.remaining() {
            None => String::new(),
            Some(r) => format!("Free version: {r} of {FREE_REMOVALS_PER_SESSION} removals left this session"),
        }
    }

    pub fn about_text(&self) -> String {
        match &self.license {
            Some(l) if l.name.is_empty() => format!("Licensed. Removal is unlimited. (Key issued {}, id {}.)", l.issued, l.id),
            Some(l) => format!("Licensed to {}. Removal is unlimited. (Key issued {}, id {}.)", l.name, l.issued, l.id),
            None => format!(
                "Free version: up to {FREE_REMOVALS_PER_SESSION} photos can be removed per session ({} left). Scanning, comparing and restoring are never limited. Enter a key to remove without limits.",
                self.remaining().unwrap_or(0)
            ),
        }
    }

    /// Why a removal of `n` photos is not allowed, or an empty string.
    pub fn block_reason(&self, n: usize) -> String {
        match self.remaining() {
            Some(r) if n as u64 > r as u64 => {
                if r == 0 {
                    format!("The free version has no removals left this session ({FREE_REMOVALS_PER_SESSION} per session). Enter a licence key to remove without limits.")
                } else {
                    format!(
                        "You selected {n} photos but the free version can remove only {r} more this session ({FREE_REMOVALS_PER_SESSION} per session). Untick some photos, or enter a licence key to remove without limits."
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

    #[test]
    fn free_sessions_count_down_and_block() {
        let mut e = Entitlement::default();
        assert_eq!(e.remaining(), Some(15));
        assert!(e.allows(15) && !e.allows(16));
        assert_eq!(e.block_reason(15), "");
        assert!(e.block_reason(16).contains("only 15 more"));
        e.record(10);
        assert_eq!(e.remaining(), Some(5));
        assert_eq!(e.banner(), "Free version: 5 of 15 removals left this session");
        assert!(!e.allows(6));
        e.record(5);
        assert_eq!(e.remaining(), Some(0));
        assert!(e.block_reason(1).contains("no removals left"));
        e.record(1000);
        assert_eq!(e.remaining(), Some(0), "never goes negative");
    }

    #[test]
    fn a_key_removes_every_limit() {
        let mut e = Entitlement::default();
        e.record(15);
        e.set_license(Some(License { id: "0011223344556677".into(), name: "Acme".into(), issued: "2026-10-14".into(), edition: 1 }));
        assert_eq!(e.remaining(), None);
        assert!(e.allows(1_000_000));
        assert_eq!(e.banner(), "");
        assert!(e.about_text().starts_with("Licensed to Acme."));
        e.set_license(None);
        assert_eq!(e.remaining(), Some(0), "removing the key puts the session count back in force");
    }

    #[test]
    fn stored_garbage_is_ignored() {
        assert!(!Entitlement::from_stored(Some("not a key".into())).is_licensed());
        assert!(!Entitlement::from_stored(None).is_licensed());
    }
}
