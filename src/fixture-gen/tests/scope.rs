//! Scan scope: skipped subfolders, "only this folder" roots, and that a narrower scan does not treat the files it
//! left out as gone (their cached data must survive). Also exclusions on a network path (\\localhost\C$).

use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig, ScanOutcome};
use std::path::{Path, PathBuf};

fn layout() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let root = td.path().join("pics");
    let bytes: Vec<u8> = (0..20_000u32).map(|i| (i * 7 % 251) as u8).collect();
    for f in ["a.jpg", "sub/b.jpg", "sub/deep/c.jpg", "skip/d.jpg"] {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, &bytes).unwrap();
    }
    (td, root)
}

fn scan(store: &Store, root: &Path, shallow: bool, excluded: Vec<PathBuf>) -> ScanOutcome {
    let cfg = ScanConfig {
        roots: vec![root.to_path_buf()],
        shallow_roots: if shallow { vec![root.to_path_buf()] } else { vec![] },
        excluded,
        io_threads: 2,
        ..Default::default()
    };
    run_scan(store, &cfg, &CancelToken::new(), None).unwrap()
}

fn group_size(out: &ScanOutcome) -> usize {
    assert!(out.exact_groups.len() <= 1);
    out.exact_groups.first().map(|g| g.files.len()).unwrap_or(0)
}

#[test]
fn skipped_folders_and_only_this_folder() {
    let (_td, root) = layout();
    let store = Store::open_in_memory().unwrap();
    assert_eq!(group_size(&scan(&store, &root, false, vec![])), 4);

    let out = scan(&store, &root, false, vec![root.join("skip")]);
    assert_eq!(group_size(&out), 3, "the skipped folder is left out");
    assert_eq!(out.stats.files_missing, 0, "left-out files are not reported as gone");

    let out = scan(&store, &root, false, vec![root.join("sub")]);
    assert_eq!(group_size(&out), 2, "skipping a folder skips everything below it");

    let out = scan(&store, &root, true, vec![]);
    assert_eq!(out.stats.files_seen, 1, "only the folder's own files");
    assert_eq!(group_size(&out), 0);
    assert_eq!(out.stats.files_missing, 0);

    let out = scan(&store, &root, false, vec![]);
    assert_eq!(group_size(&out), 4);
    assert_eq!(out.stats.files_unchanged, 4, "cached data of left-out files survived the narrower scans");
    assert_eq!(out.stats.files_missing, 0);
}

#[test]
fn folder_chosen_twice_with_and_without_subfolders_includes_them() {
    let (_td, root) = layout();
    let store = Store::open_in_memory().unwrap();
    let cfg = ScanConfig {
        roots: vec![root.clone(), root.join("sub"), root.join("skip")],
        shallow_roots: vec![root.clone()],
        excluded: vec![],
        io_threads: 2,
        ..Default::default()
    };
    // root: own files only; sub and skip are separate roots with subfolders -> every file once
    let out = run_scan(&store, &cfg, &CancelToken::new(), None).unwrap();
    assert_eq!(out.stats.files_seen, 4);
    assert_eq!(group_size(&out), 4);
}

#[test]
fn exclusion_on_a_network_path() {
    let (_td, root) = layout();
    let local = std::fs::canonicalize(&root).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let Some(rest) = local.strip_prefix(r"C:\") else { return }; // needs the temp folder on C:
    let unc = PathBuf::from(format!(r"\\localhost\C$\{rest}"));
    if std::fs::metadata(&unc).is_err() {
        eprintln!("administrative share not reachable; skipped");
        return;
    }
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &unc, false, vec![unc.join("skip")]);
    assert_eq!(out.stats.files_seen, 3, "a folder skipped on a share is left out");
    assert_eq!(group_size(&out), 3);
}
