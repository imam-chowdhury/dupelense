//! Similarity precision/recall on a labelled benchmark dataset.
//! Ground truth comes only from `bench-manifest.tsv` (written by fixture-gen at generation time), never from the
//! detector. Usage: quality <bench dir> [--threshold N] [--no-rotation]

use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig, SimilarityConfig};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[1]);
    let thr: u32 = a.iter().position(|x| x == "--threshold").and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(6);
    let rot = !a.iter().any(|x| x == "--no-rotation");
    let manifest = std::fs::read_to_string(dir.join("bench-manifest.tsv")).unwrap();
    // class id: unique file and its exact copies share the class "b<base>"; each similar variant is its own class "v<path>"
    let mut class_of: HashMap<String, String> = HashMap::new();
    let mut family_of_class: HashMap<String, i64> = HashMap::new();
    for line in manifest.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 4 {
            continue;
        }
        let base: i64 = f[3].trim_start_matches("base=").parse().unwrap_or(-1);
        let rel = f[1].replace('/', "\\").to_lowercase();
        let class = match f[0] {
            "similar-variant" => format!("v{rel}"),
            _ if base >= 0 => format!("b{base}"),
            _ => format!("u{rel}"),
        };
        if base >= 0 {
            family_of_class.insert(class.clone(), base);
        }
        class_of.insert(rel, class);
    }
    let db = std::env::temp_dir().join("dupelens-quality.db");
    for s in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{s}", db.display()));
    }
    let store = Store::open(&db).unwrap();
    let cfg = ScanConfig {
        roots: vec![dir.clone()],
        excluded: vec![],
        similarity: Some(SimilarityConfig { threshold: thr, rotation_invariant: rot }),
        ..Default::default()
    };
    let out = run_scan(&store, &cfg, &CancelToken::new(), None).unwrap();
    let root = std::fs::canonicalize(&dir).unwrap().to_string_lossy().replace(r"\\?\", "").to_lowercase();
    let root = format!("{}\\", root.trim_end_matches('\\'));

    // truth pairs: classes of the same base family
    let mut by_family: HashMap<i64, BTreeSet<String>> = HashMap::new();
    for (c, f) in &family_of_class {
        by_family.entry(*f).or_default().insert(c.clone());
    }
    let mut truth: BTreeSet<(String, String)> = BTreeSet::new();
    for set in by_family.values() {
        let v: Vec<_> = set.iter().cloned().collect();
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                truth.insert((v[i].clone(), v[j].clone()));
            }
        }
    }
    let mut got: BTreeSet<(String, String)> = BTreeSet::new();
    for g in &out.similar_groups {
        let classes: BTreeSet<String> = g.files.iter().filter_map(|f| class_of.get(f.path.to_string_lossy().to_lowercase().strip_prefix(&root).unwrap_or(""))).cloned().collect();
        let v: Vec<_> = classes.into_iter().collect();
        for i in 0..v.len() {
            for j in i + 1..v.len() {
                got.insert((v[i].clone(), v[j].clone()));
            }
        }
    }
    let tp = got.intersection(&truth).count() as f64;
    let precision = if got.is_empty() { 1.0 } else { tp / got.len() as f64 };
    let recall = if truth.is_empty() { 1.0 } else { tp / truth.len() as f64 };
    println!("threshold={thr} rotation_invariant={rot} files={} similar_groups={} truth_pairs={} found_pairs={} true_positive={}", out.stats.files_seen, out.similar_groups.len(), truth.len(), got.len(), tp);
    println!("precision={precision:.4} recall={recall:.4}");
}
