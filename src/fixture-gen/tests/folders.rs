//! Duplicate folders and protected folders, end to end: real files, a real scan, the real index.

use dupelens_core::actions::{self, ActionKind, PlanGroup};
use dupelens_core::dupfolders::{find_duplicate_folders, FolderMatch, GroupedFile};
use dupelens_core::scan::run_scan;
use dupelens_core::select::{self, Rule};
use dupelens_core::store::Store;
use dupelens_core::walk::ProtectedFolders;
use dupelens_core::{CancelToken, ScanConfig, ScanOutcome};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn bytes(seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(99);
    (0..30_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        })
        .collect()
}

fn put(root: &Path, rel: &str, seed: u32) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes(seed)).unwrap();
}

/// Photos\2019 == Backup\2019 (with a sub folder); Backup\2020 is a part of Photos\2020; Odd\x holds a duplicate and a unique file.
fn layout() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let r = td.path().join("storage");
    for base in ["Photos", "Backup"] {
        put(&r, &format!("{base}/2019/a.jpg"), 1);
        put(&r, &format!("{base}/2019/b.jpg"), 2);
        put(&r, &format!("{base}/2019/sub/c.jpg"), 3);
        put(&r, &format!("{base}/2019/sub/d.jpg"), 4);
    }
    put(&r, "Photos/2020/e.jpg", 5);
    put(&r, "Photos/2020/f.jpg", 6);
    put(&r, "Photos/2020/g.jpg", 7);
    put(&r, "Backup/2020/e.jpg", 5);
    put(&r, "Backup/2020/f.jpg", 6);
    put(&r, "Odd/x/a.jpg", 1); // a copy of a.jpg ...
    put(&r, "Odd/x/unique.jpg", 99); // ... next to something that exists nowhere else
    put(&r, "Photos/readme.jpg", 50); // keeps the parents from being copies themselves
    put(&r, "Backup/readme.jpg", 51);
    (td, r)
}

fn scan(store: &Store, root: &Path) -> ScanOutcome {
    let cfg = ScanConfig { roots: vec![root.to_path_buf()], excluded: vec![], io_threads: 2, ..Default::default() };
    run_scan(store, &cfg, &CancelToken::new(), None).unwrap()
}

fn grouped(out: &ScanOutcome) -> Vec<GroupedFile> {
    out.exact_groups
        .iter()
        .enumerate()
        .flat_map(|(gi, g)| g.files.iter().map(move |f| GroupedFile { id: f.file_id, path: f.path.clone(), size: f.size, group: gi }))
        .collect()
}

fn rel(root: &Path, p: &Path) -> String {
    let r = std::fs::canonicalize(root).unwrap();
    let c = std::fs::canonicalize(p).unwrap_or(p.to_path_buf());
    c.strip_prefix(&r).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.to_string_lossy().to_string())
}

fn pairs(root: &Path, m: &[FolderMatch]) -> HashSet<(String, String, bool)> {
    m.iter().map(|m| (rel(root, &m.copy), rel(root, &m.original), m.identical)).collect()
}

fn find(store: &Store, out: &ScanOutcome, prot: &ProtectedFolders) -> Vec<FolderMatch> {
    find_duplicate_folders(&grouped(out), &|d: &Path| store.count_files_under(d).unwrap(), prot)
}

#[test]
fn copies_are_found_from_a_real_scan() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &r);
    let m = find(&store, &out, &ProtectedFolders::default());
    let got = pairs(&r, &m);
    // identical folders: one of the two is the copy (which one is a fixed rule); Backup\2020 is part of Photos\2020; Odd\x is not a
    // copy (a unique file lives there)
    assert!(
        got.contains(&("Backup/2019".into(), "Photos/2019".into(), true)) || got.contains(&("Photos/2019".into(), "Backup/2019".into(), true)),
        "{got:?}"
    );
    assert!(got.contains(&("Backup/2020".into(), "Photos/2020".into(), false)), "{got:?}");
    assert!(got.iter().all(|(c, _, _)| !c.starts_with("Odd")), "{got:?}");
    assert!(got.iter().all(|(c, _, _)| !c.ends_with("sub")), "inner folders are covered by their parent: {got:?}");
    assert_eq!(got.len(), 2, "{got:?}");
    let y19 = m.iter().find(|m| rel(&r, &m.copy).ends_with("2019")).unwrap();
    assert_eq!((y19.files, y19.extra_in_original), (4, 0));
    // the other side of the pair is available for "remove the other one instead", and is disjoint from the copy's files
    assert_eq!(y19.original_ids.len(), 4);
    assert!(y19.original_ids.iter().all(|id| !y19.file_ids.contains(id)));
    // marking the reported copies leaves a copy of every group
    let marked: HashSet<i64> = m.iter().flat_map(|m| m.file_ids.iter().copied()).collect();
    for g in &out.exact_groups {
        assert!(g.files.iter().any(|f| !marked.contains(&f.file_id)), "group {} lost every copy", g.id);
    }
}

#[test]
fn protection_decides_which_folder_may_go() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &r);
    let canon = std::fs::canonicalize(&r).unwrap();
    let strip = |p: PathBuf| PathBuf::from(p.to_string_lossy().trim_start_matches(r"\\?\").to_string());
    let backup = ProtectedFolders::new(&[strip(canon.join("Backup"))]);
    let m = find(&store, &out, &backup);
    let got = pairs(&r, &m);
    assert!(got.contains(&("Photos/2019".into(), "Backup/2019".into(), true)), "the protected Backup wins: {got:?}");
    assert!(m.iter().all(|m| !backup.contains(&m.copy)));
    // nothing marked by the folder report, nor by a rule, is ever in a protected folder
    for g in &out.exact_groups {
        let sel = select::select_for_group_protected(&g.files, Rule::KeepOldest, &|f| backup.contains(&f.path));
        for id in sel {
            let f = g.files.iter().find(|f| f.file_id == id).unwrap();
            assert!(!backup.contains(&f.path), "{} is protected", f.path.display());
        }
    }
    // a group with a protected copy: every unprotected copy is selected, the protected one stays
    let g = out.exact_groups.iter().find(|g| g.files.iter().any(|f| backup.contains(&f.path)) && g.files.iter().any(|f| !backup.contains(&f.path))).unwrap();
    let sel: HashSet<i64> = select::select_for_group_protected(&g.files, Rule::KeepNewest, &|f| backup.contains(&f.path)).into_iter().collect();
    assert_eq!(sel.len(), g.files.iter().filter(|f| !backup.contains(&f.path)).count());
    // a group with only protected copies: nothing is selected
    let all = ProtectedFolders::new(&[strip(canon.clone())]);
    assert!(select::select_for_group_protected(&g.files, Rule::KeepOldest, &|f| all.contains(&f.path)).is_empty());
}

#[test]
fn a_plan_never_contains_a_protected_file() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &r);
    let canon = std::fs::canonicalize(&r).unwrap();
    let prot = ProtectedFolders::new(&[PathBuf::from(canon.join("Backup").to_string_lossy().trim_start_matches(r"\\?\").to_string())]);
    let groups: Vec<PlanGroup> = out.exact_groups.iter().map(|g| PlanGroup { id: g.id, exact: true, verified_now: true, files: &g.files }).collect();
    // mark every Backup file by hand
    let mut sel: HashSet<i64> = HashSet::new();
    for g in &out.exact_groups {
        for f in &g.files {
            if prot.contains(&f.path) && g.files.iter().any(|x| !prot.contains(&x.path)) {
                sel.insert(f.file_id);
            }
        }
    }
    assert!(!sel.is_empty());
    let err = actions::build_plan_protected(&groups, &sel, ActionKind::Hold, &|p| prot.contains(p)).unwrap_err().to_string();
    assert!(err.contains("protected"), "{err}");
    // the same selection without protection is accepted: only the protected check stops it
    assert!(actions::build_plan(&groups, &sel, ActionKind::Hold).is_ok());
}

#[test]
fn protection_matches_a_folder_typed_as_a_network_path() {
    let (_td, r) = layout();
    let local = std::fs::canonicalize(&r).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let Some(rest) = local.strip_prefix(r"C:\") else { return };
    let unc = PathBuf::from(format!(r"\\localhost\C$\{rest}"));
    if std::fs::metadata(&unc).is_err() {
        eprintln!("administrative share not reachable; skipped");
        return;
    }
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &unc); // files are stored as \\?\UNC\localhost\C$\...
    let backup = ProtectedFolders::new(&[unc.join("Backup")]); // the user typed the share path
    let some = out.exact_groups.iter().flat_map(|g| g.files.iter()).find(|f| f.path.to_string_lossy().contains("Backup")).expect("a file in Backup");
    assert!(backup.contains(&some.path), "stored path {} not recognised as protected", some.path.display());
    let m = find(&store, &out, &backup);
    assert!(m.iter().all(|m| !backup.contains(&m.copy)));
    assert!(m.iter().any(|m| m.files == 4), "the 2019 folder is still reported (as the copy of the protected one)");
}
