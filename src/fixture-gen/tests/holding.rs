//! Restorable removal ("holding area"): move, restore, purge, long paths, scan exclusion, history safety.

use dupelens_core::actions::{self, ActionKind, DoneHow, ItemOutcome, PlanGroup};
use dupelens_core::holding;
use dupelens_core::scan::run_scan;
use dupelens_core::select::{self, Rule};
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig, ScanOutcome};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn strip(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let root = td.path().join("fx");
    assert!(Command::new(env!("CARGO_BIN_EXE_fixture-gen")).args(["gen", root.to_str().unwrap(), "1"]).status().unwrap().success());
    let root = strip(std::fs::canonicalize(&root).unwrap());
    (td, root)
}

fn scan(store: &Store, root: &Path) -> ScanOutcome {
    let cfg = ScanConfig { roots: vec![root.to_path_buf()], excluded: vec![], io_threads: 2, ..Default::default() };
    run_scan(store, &cfg, &CancelToken::new(), None).unwrap()
}

fn groups(out: &ScanOutcome) -> Vec<PlanGroup<'_>> {
    out.exact_groups.iter().map(|g| PlanGroup { id: g.id, exact: true, verified_now: true, files: &g.files }).collect()
}

#[test]
fn hold_then_restore_puts_every_file_back_unchanged() {
    let (td, root) = fixture();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &root);
    let mut sel: HashSet<i64> = HashSet::new();
    for g in &out.exact_groups {
        sel.extend(select::select_for_group(&g.files, Rule::KeepShortestPath));
    }
    let mut plan = actions::build_plan(&groups(&out), &sel, ActionKind::Hold).unwrap();
    plan.batch_label = "test batch".into();
    let holding_dir = td.path().join("app").join("Removed files");
    plan.holding_preferred = Some(holding_dir.clone());
    let before: Vec<(PathBuf, Vec<u8>)> = plan.items.iter().map(|i| (i.path.clone(), std::fs::read(&i.path).unwrap())).collect();
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert_eq!(rep.failed + rep.skipped, 0, "{:?}", rep.items.iter().filter(|i| i.outcome != ItemOutcome::Done).collect::<Vec<_>>());
    assert_eq!(rep.held, plan.items.len());
    let batch = rep.batch.expect("batch recorded");
    for (p, _) in &before {
        assert!(!p.exists(), "held file must leave its folder: {}", p.display());
    }
    assert!(holding_dir.join("test batch").exists(), "files go to the preferred holding folder on the same volume");
    let (n, bytes) = store.held_summary(batch).unwrap();
    assert_eq!(n as usize, plan.items.len());
    assert!(bytes > 0);
    // a rescan must not see the held copies as duplicates again (holding folder inside the scanned tree)
    // history keeps the batch and survives "clear history"
    store.clear_history().unwrap();
    assert_eq!(store.list_history(10).unwrap().iter().filter(|h| h.batch == Some(batch)).count(), 1);

    let res = holding::restore(&store, batch).unwrap();
    assert_eq!(res.done, plan.items.len(), "{:?}", res.failed);
    for (p, bytes) in &before {
        assert_eq!(&std::fs::read(p).unwrap(), bytes, "restored byte for byte: {}", p.display());
    }
    assert!(!holding_dir.exists(), "empty holding folders are cleaned up");
    assert_eq!(store.held_summary(batch).unwrap().0, 0);
}

#[test]
fn purge_deletes_only_held_copies() {
    let (td, root) = fixture();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &root);
    let g = &out.exact_groups[0];
    let sel: HashSet<i64> = select::select_for_group(&g.files, Rule::KeepNewest).into_iter().collect();
    let keepers: Vec<PathBuf> = g.files.iter().filter(|f| !sel.contains(&f.file_id)).map(|f| f.path.clone()).collect();
    let mut plan = actions::build_plan(&groups(&out)[..1], &sel, ActionKind::Hold).unwrap();
    plan.holding_preferred = Some(td.path().join("hold"));
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    let batch = rep.batch.unwrap();
    let res = holding::purge(&store, batch).unwrap();
    assert_eq!(res.done, rep.held);
    assert!(keepers.iter().all(|k| k.exists()), "kept copies are never touched");
    assert_eq!(store.held_summary(batch).unwrap().0, 0);
}

#[test]
fn recycle_request_on_a_path_too_long_for_the_shell_is_held_not_deleted() {
    let (td, root) = fixture();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &root);
    let g = out.exact_groups.iter().find(|g| g.files.iter().any(|f| f.path.to_string_lossy().contains("long_path_copy"))).expect("long-path group");
    let long = g.files.iter().find(|f| f.path.to_string_lossy().contains("long_path_copy")).unwrap();
    assert!(long.path.as_os_str().len() > 260);
    let sel: HashSet<i64> = [long.file_id].into_iter().collect();
    let pg = vec![PlanGroup { id: g.id, exact: true, verified_now: true, files: &g.files }];
    let mut plan = actions::build_plan(&pg, &sel, ActionKind::Recycle).unwrap();
    plan.holding_preferred = Some(td.path().join("hold"));
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert_eq!(rep.succeeded, 1, "{:?}", rep.items);
    assert_eq!(rep.items[0].how, Some(DoneHow::HeldNoRecycleBin));
    assert!(!long.path.exists());
    let res = holding::restore(&store, rep.batch.unwrap()).unwrap();
    assert_eq!(res.done, 1);
    assert!(long.path.exists(), "long path restored");
}

#[test]
fn held_files_inside_a_scanned_folder_are_not_rescanned() {
    let (_td, root) = fixture();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &root);
    let mut sel: HashSet<i64> = HashSet::new();
    for g in &out.exact_groups {
        sel.extend(select::select_for_group(&g.files, Rule::KeepShortestPath));
    }
    let mut plan = actions::build_plan(&groups(&out), &sel, ActionKind::Hold).unwrap();
    plan.holding_preferred = Some(root.join(holding::HOLDING_DIR));
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert!(rep.held > 0);
    let again = scan(&store, &root);
    assert!(again.exact_groups.is_empty(), "the holding folder must be skipped: {:?}", again.exact_groups.iter().map(|g| &g.files[0].path).collect::<Vec<_>>());
}

/// Network share behaviour, using this PC's own admin share as a UNC path (\\localhost\C$). Windows has no
/// Recycle Bin on network paths, so a Recycle request must end up held (restorable), never deleted.
#[test]
fn network_share_recycle_request_is_held_and_restorable() {
    let (td, root) = fixture();
    let local = root.to_string_lossy().to_string();
    if local.len() < 3 || &local[1..3] != ":\\" {
        return;
    }
    let unc_root = PathBuf::from(format!(r"\\localhost\{}$\{}", &local[..1], &local[3..]));
    if !unc_root.exists() {
        eprintln!("admin share not reachable here; skipping");
        return;
    }
    assert_eq!(dupelens_core::storage::location_kind(&unc_root), dupelens_core::storage::Location::Network);
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &unc_root);
    assert!(!out.exact_groups.is_empty(), "scanning through the share works");
    let g = &out.exact_groups[0];
    let sel: HashSet<i64> = select::select_for_group(&g.files, Rule::KeepShortestPath).into_iter().collect();
    let pg = vec![PlanGroup { id: g.id, exact: true, verified_now: true, files: &g.files }];
    let mut plan = actions::build_plan(&pg, &sel, ActionKind::Recycle).unwrap();
    // keep the test's holding folder inside its temp dir, addressed through the same share
    let tl = strip(std::fs::canonicalize(td.path()).unwrap()).to_string_lossy().to_string();
    plan.holding_preferred = Some(PathBuf::from(format!(r"\\localhost\{}$\{}\hold", &tl[..1], &tl[3..])));
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert_eq!(rep.failed + rep.skipped, 0, "{:?}", rep.items);
    assert_eq!(rep.recycled, 0, "nothing may go to a Recycle Bin that does not exist");
    assert_eq!(rep.held_no_recycle_bin, plan.items.len());
    for i in &plan.items {
        assert!(!i.path.exists());
    }
    let res = holding::restore(&store, rep.batch.unwrap()).unwrap();
    assert_eq!(res.done, plan.items.len(), "{:?}", res.failed);
    for i in &plan.items {
        assert!(i.path.exists(), "restored over the share: {}", i.path.display());
    }
}

#[test]
fn restore_never_overwrites_a_new_file_at_the_original_path() {
    let (td, root) = fixture();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &root);
    let g = &out.exact_groups[0];
    let sel: HashSet<i64> = select::select_for_group(&g.files, Rule::KeepShortestPath).into_iter().collect();
    let mut plan = actions::build_plan(&groups(&out)[..1], &sel, ActionKind::Hold).unwrap();
    plan.holding_preferred = Some(td.path().join("hold"));
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    let victim = plan.items[0].path.clone();
    std::fs::write(&victim, b"a new file with the same name").unwrap();
    let res = holding::restore(&store, rep.batch.unwrap()).unwrap();
    assert_eq!(res.done, rep.held);
    assert_eq!(std::fs::read(&victim).unwrap(), b"a new file with the same name");
    let stem = victim.file_stem().unwrap().to_string_lossy().to_string();
    let restored = std::fs::read_dir(victim.parent().unwrap()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&format!("{stem} (restored)")));
    assert!(restored, "restored next to it with a (restored) suffix");
}

#[test]
fn a_trimmed_plan_still_leaves_every_group_a_copy_and_acts_on_exactly_n_files() {
    let (_td, root) = fixture();
    let store = Store::open_in_memory().unwrap();
    let out = scan(&store, &root);
    let mut sel: HashSet<i64> = HashSet::new();
    for g in &out.exact_groups {
        sel.extend(select::select_for_group(&g.files, Rule::KeepShortestPath));
    }
    let mut plan = actions::build_plan(&groups(&out), &sel, ActionKind::Hold).unwrap();
    let all = plan.items.len();
    assert!(all > 5);
    plan.keep_first(5);
    assert_eq!(plan.items.len(), 5);
    assert_eq!(plan.total_bytes, plan.items.iter().map(|i| i.size).sum::<u64>());
    plan.batch_label = "trim test".into();
    plan.holding_preferred = Some(root.parent().unwrap().join("held"));
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert_eq!((rep.succeeded, rep.failed, rep.skipped), (5, 0, 0));
    let gone: HashSet<&Path> = plan.items.iter().map(|i| i.path.as_path()).collect();
    for g in &out.exact_groups {
        assert!(g.files.iter().any(|f| !gone.contains(f.path.as_path())), "group {} lost every copy", g.id);
    }
}
