//! Rescans do not read unchanged duplicates again: a group proven byte-for-byte identical stays proven while none of its files
//! changes, and is labelled `VerifiedEarlier`; anything that changes is compared again.

use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig, ScanOutcome, Verification};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// a.bin x2 (300 KB), b.bin x3 (90 KB, small enough to be hashed whole), c.bin x2 (1.5 MB), plus files that are unique.
fn world() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let r = td.path().join("data");
    for d in ["one", "two", "three"] {
        std::fs::create_dir_all(r.join(d)).unwrap();
    }
    let (a, b, c) = (bytes(1, 300_000), bytes(2, 90_000), bytes(3, 1_500_000));
    std::fs::write(r.join("one/a.bin"), &a).unwrap();
    std::fs::write(r.join("two/a copy.bin"), &a).unwrap();
    for d in ["one", "two", "three"] {
        std::fs::write(r.join(d).join("b.bin"), &b).unwrap();
    }
    std::fs::write(r.join("one/c.bin"), &c).unwrap();
    std::fs::write(r.join("three/c.bin"), &c).unwrap();
    // same size as c and different only outside the three 64 KB windows of the quick fingerprint: only the full hash can tell
    let mut c2 = c.clone();
    c2[700_000] ^= 0xFF;
    std::fs::write(r.join("two/c-edited.bin"), &c2).unwrap();
    for i in 0..5 {
        std::fs::write(r.join("three").join(format!("unique{i}.bin")), bytes(100 + i, 50_000 + i as usize)).unwrap();
    }
    (td, r)
}

fn cfg(root: &Path) -> ScanConfig {
    ScanConfig { roots: vec![root.to_path_buf()], excluded: vec![], extensions: vec!["bin".into()], io_threads: 2, ..Default::default() }
}

/// group (by its first file name) -> verification
fn verdicts(out: &ScanOutcome) -> BTreeMap<String, (usize, Verification)> {
    out.exact_groups
        .iter()
        .map(|g| {
            let mut names: Vec<String> = g.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect();
            names.sort();
            (names[0].clone(), (g.files.len(), g.verification.clone()))
        })
        .collect()
}

#[test]
fn an_unchanged_rescan_reads_no_duplicate_again() {
    let (_td, r) = world();
    let store = Store::open_in_memory().unwrap();
    let first = run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    let v = verdicts(&first);
    assert_eq!(v.len(), 3, "{v:?}");
    assert!(v.values().all(|(_, ver)| *ver == Verification::ByteIdentical), "{v:?}");
    assert!(first.stats.bytes_read > 0);

    let again = run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    let v2 = verdicts(&again);
    assert_eq!(v2.len(), 3);
    assert!(v2.values().all(|(_, ver)| *ver == Verification::VerifiedEarlier), "{v2:?}");
    assert_eq!(again.stats.bytes_read, 0, "nothing at all is read when nothing changed");
    assert_eq!(again.stats.groups_proven_earlier, 3);
}

#[test]
fn a_touched_or_new_file_is_compared_again() {
    let (_td, r) = world();
    let store = Store::open_in_memory().unwrap();
    run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    // one of the three b.bin is rewritten with the same content (new time): it must be compared again; the other two stay proven
    std::thread::sleep(std::time::Duration::from_millis(30));
    let b = std::fs::read(r.join("one/b.bin")).unwrap();
    std::fs::write(r.join("three/b.bin"), &b).unwrap();
    // a new copy of a.bin appears
    std::fs::copy(r.join("one/a.bin"), r.join("three/a again.bin")).unwrap();
    let out = run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    let v = verdicts(&out);
    assert_eq!(v["b.bin"].0, 3);
    assert_eq!(v["a again.bin"].0, 3, "{v:?}");
    // both groups contain a fresh comparison on top of an earlier proof
    assert_eq!(v["b.bin"].1, Verification::VerifiedEarlier);
    assert_eq!(v["a again.bin"].1, Verification::VerifiedEarlier);
    assert_eq!(v["c.bin"].1, Verification::VerifiedEarlier, "{v:?}");
    // only the two new/rewritten files and one member each were read: a few hundred KB, not the whole duplicate set
    assert!(out.stats.bytes_read < 1_600_000, "{}", out.stats.bytes_read);
    // a third scan: everything is proven again, nothing read
    let third = run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    assert_eq!(third.stats.bytes_read, 0);
}

#[test]
fn re_read_everything_forgets_the_proofs() {
    let (_td, r) = world();
    let store = Store::open_in_memory().unwrap();
    run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    let mut c = cfg(&r);
    c.full_verify = true;
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert!(verdicts(&out).values().all(|(_, ver)| *ver == Verification::ByteIdentical));
    assert!(out.stats.bytes_read > 1_500_000 * 2);
}

#[test]
fn a_changed_copy_leaves_its_proven_group() {
    let (_td, r) = world();
    let store = Store::open_in_memory().unwrap();
    run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    // same size, different content, and the old modification time put back: only the content tells
    let path = r.join("two").join("a copy.bin");
    let t = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut a = std::fs::read(&path).unwrap();
    a[0] ^= 1;
    std::fs::write(&path, &a).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(t).unwrap();
    // a scan cannot know (same size and time); the honest promise is that removal re-reads such a group, which `VerifiedEarlier` says
    let out = run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    let v = verdicts(&out);
    if let Some((_, ver)) = v.get("a copy.bin") {
        assert_eq!(*ver, Verification::VerifiedEarlier, "a group carried from an earlier proof must say so, so that removal re-reads it");
    }
    // "re-read every file" finds the truth
    let mut c = cfg(&r);
    c.full_verify = true;
    let full = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert!(!verdicts(&full).contains_key("a copy.bin"), "{:?}", verdicts(&full));
}

#[test]
fn reading_side_by_side_hashes_and_proves_in_one_pass() {
    use dupelens_core::hashing::{full_hash, lockstep, BUF_SIZE};
    let td = tempfile::tempdir().unwrap();
    let base = bytes(9, 2_500_000);
    let mut late = base.clone();
    *late.last_mut().unwrap() ^= 1; // differs in the very last byte
    let mut early = base.clone();
    early[10] ^= 1;
    let names = ["a", "b", "late", "c", "early"];
    for (n, d) in names.iter().zip([&base, &base, &late, &base, &early]) {
        std::fs::write(td.path().join(n), d).unwrap();
    }
    let paths: Vec<std::path::PathBuf> = names.iter().map(|n| td.path().join(n)).chain([td.path().join("missing")]).collect();
    let refs: Vec<&Path> = paths.iter().map(|p| p.as_path()).collect();
    let ls = lockstep(&refs, base.len() as u64, &CancelToken::new()).unwrap();
    assert_eq!(ls.identical, vec![vec![0, 1, 3]]);
    assert_eq!(ls.failed.len(), 1, "the missing file");
    let mut buf = vec![0u8; BUF_SIZE];
    for i in 0..5 {
        let (h, _) = full_hash(&paths[i], &mut buf, &CancelToken::new()).unwrap();
        assert_eq!(ls.hashes[i], Some(h), "{}", names[i]);
    }
    assert!(ls.hashes[5].is_none());
    assert_eq!(ls.bytes, 5 * base.len() as u64, "every readable file read once, to the end");
}

#[test]
fn a_first_scan_reads_each_large_duplicate_once() {
    let (_td, r) = world();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&r), &CancelToken::new(), None).unwrap();
    assert!(verdicts(&out).values().all(|(_, ver)| *ver == Verification::ByteIdentical));
    // quick fingerprints (192 KB per large file) + one read of every large candidate (2 x 300 KB, 3 x 1.5 MB) + the small b.bin files
    // read whole and compared: about 6.7 MB. Hashing first and comparing afterwards read about 13 MB.
    assert!(out.stats.bytes_read < 8_000_000, "{}", out.stats.bytes_read);
}
