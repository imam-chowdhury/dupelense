//! The fast folder listing (one call per batch, with NTFS file numbers) says exactly what the ordinary listing says, and its file
//! numbers are the identities that opening each file would give.

use dupelens_core::identity::{filetime_to_unix_ns, list_dir_with_ids, list_dir_with_ids_as, query_identity};
use std::collections::BTreeMap;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

fn std_listing(dir: &Path) -> BTreeMap<String, (bool, u64, i64)> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            let m = e.metadata().unwrap();
            (e.file_name().to_string_lossy().to_string(), (m.is_dir(), m.len(), filetime_to_unix_ns(m.last_write_time())))
        })
        .collect()
}

fn fast_listing(dir: &Path) -> (BTreeMap<String, (bool, u64, i64)>, BTreeMap<String, u64>, Option<u32>) {
    let (entries, serial) = list_dir_with_ids(dir).unwrap();
    let mut meta = BTreeMap::new();
    let mut ids = BTreeMap::new();
    for e in entries {
        let name = e.name.to_string_lossy().to_string();
        meta.insert(name.clone(), (e.attrs & 0x10 != 0, if e.attrs & 0x10 != 0 { 0 } else { e.size }, filetime_to_unix_ns(e.mtime_ticks)));
        ids.insert(name, e.file_id);
    }
    (meta, ids, serial)
}

#[test]
fn the_fast_listing_matches_the_ordinary_one() {
    let td = tempfile::tempdir().unwrap();
    let d = td.path();
    std::fs::write(d.join("a.jpg"), vec![1u8; 1234]).unwrap();
    std::fs::write(d.join("empty.txt"), b"").unwrap();
    std::fs::write(d.join("ünïcödé ✓.pdf"), vec![2u8; 70_000]).unwrap();
    std::fs::create_dir(d.join("sub")).unwrap();
    std::fs::hard_link(d.join("a.jpg"), d.join("a hard link.jpg")).unwrap();
    for i in 0..600 {
        // more entries than one batch holds
        std::fs::write(d.join(format!("many-{i:04}-with-a-rather-long-name-to-fill-the-buffer.bin")), vec![i as u8; i]).unwrap();
    }
    let mut want = std_listing(d);
    for v in want.values_mut() {
        if v.0 {
            v.1 = 0;
        }
    }
    let (got, ids, serial) = fast_listing(d);
    assert_eq!(got, want);
    // the temp folder is on the system drive, which is NTFS on every supported Windows
    let serial = serial.expect("NTFS volume serial");
    for name in ["a.jpg", "ünïcödé ✓.pdf", "many-0007-with-a-rather-long-name-to-fill-the-buffer.bin"] {
        let ident = query_identity(&d.join(name)).unwrap();
        assert_eq!(ident.file_index, ids[name], "{name}");
        assert_eq!(ident.volume_serial, serial);
    }
    assert_eq!(ids["a.jpg"], ids["a hard link.jpg"], "hard links are one physical file");
    assert_ne!(ids["a.jpg"], ids["empty.txt"]);
}

#[test]
fn folders_deeper_than_260_characters_are_listed() {
    let td = tempfile::tempdir().unwrap();
    let mut deep = std::path::PathBuf::from(format!(r"\\?\{}", td.path().display()));
    while deep.as_os_str().len() < 300 {
        deep.push("a-folder-name-of-some-length");
    }
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("deep.txt"), b"deep").unwrap();
    // without the \\?\ prefix: the listing adds it itself
    let plain = std::path::PathBuf::from(deep.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    let (got, ids, _) = fast_listing(&plain);
    assert_eq!(got.get("deep.txt").map(|v| v.1), Some(4));
    assert!(ids["deep.txt"] != 0);
}

#[test]
fn the_older_listing_used_for_network_shares_says_the_same() {
    let td = tempfile::tempdir().unwrap();
    let d = td.path();
    for i in 0..300 {
        std::fs::write(d.join(format!("file {i:03} with a name.dat")), vec![i as u8; i * 3]).unwrap();
    }
    std::fs::create_dir(d.join("a folder")).unwrap();
    std::fs::hard_link(d.join("file 007 with a name.dat"), d.join("link.dat")).unwrap();
    let key = |e: &dupelens_core::identity::ListedEntry| (e.name.to_string_lossy().to_string(), e.attrs, e.size, e.mtime_ticks, e.file_id);
    let (mut newer, s1) = list_dir_with_ids_as(d, true).unwrap();
    let (mut older, s2) = list_dir_with_ids_as(d, false).unwrap();
    newer.sort_by_key(|e| e.name.clone());
    older.sort_by_key(|e| e.name.clone());
    assert_eq!(newer.iter().map(key).collect::<Vec<_>>(), older.iter().map(key).collect::<Vec<_>>());
    assert_eq!(s1, s2);
    assert_eq!(older.len(), 302);
}
