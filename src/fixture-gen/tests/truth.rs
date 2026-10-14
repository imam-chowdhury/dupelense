//! Engine results compared against ground truth that fixture-gen derived by construction.

use dupelens_core::actions::{self, ActionKind, ItemOutcome, PlanGroup};
use dupelens_core::scan::run_scan;
use dupelens_core::select::{self, Rule};
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig, ScanOutcome, SimilarityConfig, Verification};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Deserialize, Clone)]
struct FileEntry {
    path: String,
    sha256: String,
    #[allow(dead_code)]
    kind: String,
}
#[derive(Deserialize, Clone)]
struct ExactTruth {
    paths: Vec<String>,
    recoverable_bytes: u64,
}
#[derive(Deserialize, Clone)]
struct SimilarTruth {
    base: u32,
    paths: Vec<String>,
}
#[derive(Deserialize)]
struct Manifest {
    files: Vec<FileEntry>,
    exact_groups: Vec<ExactTruth>,
    similar_groups: Vec<SimilarTruth>,
}
#[derive(Deserialize)]
struct After {
    exact_groups: Vec<ExactTruth>,
    expected_added: u64,
    expected_changed: u64,
    expected_renamed: u64,
    expected_missing: u64,
}

fn fixture_gen(args: &[&str]) {
    let st = Command::new(env!("CARGO_BIN_EXE_fixture-gen")).args(args).status().unwrap();
    assert!(st.success(), "fixture-gen {args:?} failed");
}

fn make_fixture() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let root = td.path().join("fx");
    fixture_gen(&["gen", root.to_str().unwrap(), "1"]);
    let root = std::fs::canonicalize(&root).unwrap();
    (td, strip(root))
}

fn strip(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn rel(root: &Path, p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let r = root.to_string_lossy().replace('\\', "/");
    s.strip_prefix(&format!("{r}/")).unwrap_or(&s).to_lowercase()
}

fn manifest(root: &Path) -> Manifest {
    serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap()
}

fn cfg(root: &Path) -> ScanConfig {
    ScanConfig { roots: vec![root.to_path_buf()], excluded: vec![], io_threads: 3, cpu_threads: 3, ..Default::default() }
}

fn exact_sets(root: &Path, out: &ScanOutcome) -> BTreeSet<BTreeSet<String>> {
    out.exact_groups.iter().map(|g| g.files.iter().map(|f| rel(root, &f.path)).collect()).collect()
}

fn truth_sets(g: &[ExactTruth]) -> BTreeSet<BTreeSet<String>> {
    g.iter().map(|t| t.paths.iter().map(|p| p.to_lowercase()).collect()).collect()
}

#[test]
fn exact_groups_match_ground_truth() {
    let (_td, root) = make_fixture();
    let m = manifest(&root);
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    assert!(!out.cancelled);
    assert_eq!(exact_sets(&root, &out), truth_sets(&m.exact_groups), "exact group membership");
    let truth_rec: u64 = m.exact_groups.iter().map(|g| g.recoverable_bytes).sum();
    let got_rec: u64 = out.exact_groups.iter().map(|g| g.recoverable_bytes).sum();
    assert_eq!(got_rec, truth_rec, "recoverable bytes (hard links must not inflate it)");
    assert!(out.exact_groups.iter().all(|g| g.verification == Verification::ByteIdentical));
    // junction loop must not double count anything
    assert!(out.exact_groups.iter().flat_map(|g| &g.files).all(|f| !rel(&root, &f.path).starts_with("j/")));
}

fn class_of(m: &Manifest) -> HashMap<String, String> {
    m.files.iter().map(|f| (f.path.to_lowercase(), f.sha256.clone())).collect()
}

#[test]
fn similar_groups_precision_recall_and_exact_separation() {
    let (_td, root) = make_fixture();
    let m = manifest(&root);
    let mut c = cfg(&root);
    c.similarity = Some(SimilarityConfig { threshold: 8, rotation_invariant: true });
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    let cls = class_of(&m);

    // Exact-duplicate results are unchanged by turning similarity on (never mixed).
    assert_eq!(exact_sets(&root, &out), truth_sets(&m.exact_groups));

    // Truth pairs at content-class level.
    let mut truth_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for fam in &m.similar_groups {
        let classes: BTreeSet<String> = fam.paths.iter().map(|p| cls[&p.to_lowercase()].clone()).collect();
        let v: Vec<_> = classes.into_iter().collect();
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                truth_pairs.insert((v[i].clone(), v[j].clone()));
            }
        }
    }
    let mut got_pairs: BTreeSet<(String, String)> = BTreeSet::new();
    for g in &out.similar_groups {
        let classes: BTreeSet<String> = g.files.iter().map(|f| cls[&rel(&root, &f.path)].clone()).collect();
        let v: Vec<_> = classes.into_iter().collect();
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                got_pairs.insert((v[i].clone(), v[j].clone()));
            }
        }
    }
    let tp = got_pairs.intersection(&truth_pairs).count() as f64;
    let precision = if got_pairs.is_empty() { 1.0 } else { tp / got_pairs.len() as f64 };
    let recall = if truth_pairs.is_empty() { 1.0 } else { tp / truth_pairs.len() as f64 };
    println!("SIMILAR precision={precision:.3} recall={recall:.3} truth_pairs={} got_pairs={}", truth_pairs.len(), got_pairs.len());
    assert!(precision >= 0.95, "precision {precision}");
    assert!(recall >= 0.90, "recall {recall}");
    // Different content sharing a file name must not be grouped
    let same_name: HashSet<_> = ["d/three/same.jpg", "d/four/same.jpg"].into_iter().collect();
    for g in &out.similar_groups {
        let n = g.files.iter().filter(|f| same_name.contains(rel(&root, &f.path).as_str())).count();
        assert!(n < 2, "unrelated same-name files were grouped");
    }
    // No broken files in any group
    for g in out.exact_groups.iter().map(|g| &g.files).chain(out.similar_groups.iter().map(|g| &g.files)) {
        assert!(g.iter().all(|f| !rel(&root, &f.path).starts_with("e/")));
    }
    println!("decode_failed={} unreadable={} issues={:?}", out.stats.decode_failed, out.stats.unreadable, out.issues.iter().map(|i| i.message.clone()).collect::<Vec<_>>());
    assert!(out.stats.decode_failed >= 2, "truncated/garbage images are reported, not crashed on (got {})", out.stats.decode_failed);
}

#[test]
fn rescan_reconciles_added_changed_renamed_missing() {
    let (_td, root) = make_fixture();
    let store = Store::open_in_memory().unwrap();
    let first = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    assert!(first.stats.hashed_fresh > 0);
    fixture_gen(&["mutate", root.to_str().unwrap()]);
    let after: After = serde_json::from_slice(&std::fs::read(root.join("expected-after.json")).unwrap()).unwrap();
    let second = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    assert_eq!(second.stats.files_added, after.expected_added, "added");
    assert_eq!(second.stats.files_changed, after.expected_changed, "changed");
    assert_eq!(second.stats.files_renamed, after.expected_renamed, "renamed");
    assert_eq!(second.stats.files_missing, after.expected_missing, "missing");
    assert_eq!(exact_sets(&root, &second), truth_sets(&after.exact_groups));
    // Cached rescan must not re-read unchanged candidate files.
    let third = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    assert_eq!(third.stats.files_added + third.stats.files_changed + third.stats.files_missing, 0);
    assert_eq!(third.stats.hashed_fresh, 0, "nothing changed -> no hashing needed");
    assert_eq!(exact_sets(&root, &third), truth_sets(&after.exact_groups));
    // Full verification path re-reads everything.
    let mut full = cfg(&root);
    full.full_verify = true;
    let fourth = run_scan(&store, &full, &CancelToken::new(), None).unwrap();
    assert!(fourth.stats.hashed_fresh > 0);
    assert_eq!(exact_sets(&root, &fourth), truth_sets(&after.exact_groups));
}

#[test]
fn overlapping_roots_are_pruned_and_not_double_counted() {
    let (_td, root) = make_fixture();
    let m = manifest(&root);
    let mut c = cfg(&root);
    c.roots = vec![root.join("A"), root.join("A").join("nested"), root.clone()];
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert_eq!(exact_sets(&root, &out), truth_sets(&m.exact_groups));
}

#[test]
fn cancellation_stops_and_a_new_scan_completes() {
    let td = tempfile::tempdir().unwrap();
    let bench = td.path().join("bench");
    fixture_gen(&["bench", bench.to_str().unwrap(), "600", "20", "10", "3"]);
    let bench = strip(std::fs::canonicalize(&bench).unwrap());
    let store = Store::open_in_memory().unwrap();
    let cancel = CancelToken::new();
    let c2 = cancel.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(40));
        c2.cancel();
    });
    let out = run_scan(&store, &cfg(&bench), &cancel, None).unwrap();
    t.join().unwrap();
    assert!(out.cancelled);
    let again = run_scan(&store, &cfg(&bench), &CancelToken::new(), None).unwrap();
    assert!(!again.cancelled);
    assert!(!again.exact_groups.is_empty());
}

fn groups_for_actions(out: &ScanOutcome) -> Vec<PlanGroup<'_>> {
    out.exact_groups.iter().map(|g| PlanGroup { id: g.id, exact: true, verified_now: true, files: &g.files }).collect()
}

#[test]
fn plan_refuses_to_remove_every_copy_and_rules_keep_one() {
    let (_td, root) = make_fixture();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    let g = &out.exact_groups[0];
    let all: HashSet<i64> = g.files.iter().map(|f| f.file_id).collect();
    let err = actions::build_plan(&groups_for_actions(&out), &all, ActionKind::Recycle);
    assert!(err.is_err(), "selecting every copy must be refused");
    for rule in Rule::ALL {
        for g in &out.exact_groups {
            let sel: HashSet<i64> = select::select_for_group(&g.files, rule).into_iter().collect();
            let kept: HashSet<&str> = g.files.iter().filter(|f| !sel.contains(&f.file_id)).map(|f| f.physical.as_str()).collect();
            assert!(!kept.is_empty(), "rule {rule:?} left nothing in group {}", g.id);
        }
    }
}

#[test]
fn move_action_revalidates_and_reports_partial_failure() {
    let (_td, root) = make_fixture();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    let mut selected: HashSet<i64> = HashSet::new();
    for g in &out.exact_groups {
        selected.extend(select::select_for_group(&g.files, Rule::KeepShortestPath));
    }
    let dest = root.parent().unwrap().join("moved");
    let plan = actions::build_plan(&groups_for_actions(&out), &selected, ActionKind::Move { dest: dest.clone() }).unwrap();
    assert!(!plan.items.is_empty());
    // Sabotage one planned item after the scan: it must be skipped, others proceed.
    let victim = plan.items[0].path.clone();
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(&victim, b"edited after scan").unwrap();
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert_eq!(rep.skipped, 1, "edited file must be skipped, not moved");
    assert_eq!(rep.failed, 0);
    assert_eq!(rep.succeeded, plan.items.len() - 1);
    assert!(victim.exists(), "skipped file must remain in place");
    let moved: usize = std::fs::read_dir(&dest).unwrap().count();
    assert_eq!(moved, rep.succeeded);
    // A group member for every group is still present on disk (at least one verified copy).
    for g in &out.exact_groups {
        assert!(g.files.iter().any(|f| f.path.exists()));
    }
    let hist = store.list_history(5).unwrap();
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].succeeded as usize, rep.succeeded);
    assert!(matches!(rep.items.iter().find(|i| i.path == victim).unwrap().outcome, ItemOutcome::Skipped(_)));
    let _ = BTreeMap::<u8, u8>::new();
}


#[test]
fn exclusions_by_absolute_path_and_by_folder_name_are_honoured() {
    let (_td, root) = make_fixture();
    let m = manifest(&root);
    let mut c = cfg(&root);
    c.excluded = vec![root.join("D"), PathBuf::from("V")];
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    let all: Vec<String> = out.exact_groups.iter().flat_map(|g| g.files.iter().map(|f| rel(&root, &f.path))).collect();
    assert!(all.iter().all(|p| !p.starts_with("d/") && !p.starts_with("v/")), "excluded folders must not appear: {all:?}");
    // groups that do not involve D/ or V/ are unchanged
    let truth: BTreeSet<BTreeSet<String>> = m
        .exact_groups
        .iter()
        .map(|g| g.paths.iter().map(|p| p.to_lowercase()).filter(|p| !p.starts_with("d/") && !p.starts_with("v/")).collect::<BTreeSet<_>>())
        .filter(|g| g.len() > 1)
        .collect();
    assert_eq!(exact_sets(&root, &out), truth);
}

#[test]
fn permanent_delete_is_explicit_revalidated_and_keeps_one_copy() {
    let (_td, root) = make_fixture();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    let mut selected: HashSet<i64> = HashSet::new();
    for g in &out.exact_groups {
        selected.extend(select::select_for_group(&g.files, Rule::KeepNewest));
    }
    let plan = actions::build_plan(&groups_for_actions(&out), &selected, ActionKind::DeletePermanently).unwrap();
    let victim = plan.items[0].path.clone();
    std::thread::sleep(std::time::Duration::from_millis(30));
    std::fs::write(&victim, b"changed after the scan").unwrap();
    let rep = actions::execute(&plan, Some(&store), &CancelToken::new(), |_, _, _| {});
    assert_eq!(rep.skipped, 1);
    assert_eq!(rep.failed, 0);
    assert!(victim.exists(), "changed file must survive");
    for g in &out.exact_groups {
        assert!(g.files.iter().any(|f| f.path.exists()), "every group keeps at least one file on disk");
    }
    let gone = plan.items.iter().filter(|i| !i.path.exists()).count();
    assert_eq!(gone, rep.succeeded);
}
