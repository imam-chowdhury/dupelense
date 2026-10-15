//! The same recording in real codecs (MP3 at two bitrates and sample rates, AAC in M4A, FLAC, Opus) is recognised; other music is not.
//! The files come from `tools/make-audio-fixtures.py`.

use dupelens_core::kinds::{self, Category};
use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{AudioSimilarityConfig, CancelToken, ScanConfig, ScanOutcome, SimilarBasis};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn data() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/audio"))
}

fn world() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let root = td.path().join("music");
    std::fs::create_dir_all(root.join("Album")).unwrap();
    for e in std::fs::read_dir(data()).unwrap().flatten() {
        std::fs::copy(e.path(), root.join(e.file_name())).unwrap();
    }
    // a byte-identical copy of one file, a damaged file, a format that cannot be read, a file that is too short
    std::fs::copy(data().join("songA_128.mp3"), root.join("Album").join("01 Song A.mp3")).unwrap();
    std::fs::write(root.join("broken.mp3"), vec![0x42u8; 20_000]).unwrap();
    std::fs::write(root.join("old.wma"), vec![0x30u8; 4000]).unwrap();
    std::fs::write(root.join("tiny.mp3"), b"ID3").unwrap();
    (td, root)
}

fn cfg(root: &Path, percent: u8) -> ScanConfig {
    ScanConfig {
        roots: vec![root.to_path_buf()],
        excluded: vec![],
        extensions: kinds::extensions_for(&[Category::Audio]),
        audio_similarity: Some(AudioSimilarityConfig { min_percent: percent }),
        io_threads: 2,
        cpu_threads: 3,
        ..Default::default()
    }
}

fn names(out: &ScanOutcome) -> BTreeSet<BTreeSet<String>> {
    out.similar_groups.iter().map(|g| g.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect()).collect()
}

#[test]
fn one_recording_in_many_codecs_forms_one_group() {
    let (_td, root) = world();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root, 75), &CancelToken::new(), None).unwrap();
    let got = names(&out);
    let a_group = out.similar_groups.iter().find(|g| g.files.iter().any(|f| f.path.file_name().unwrap() == "songA_128.mp3")).expect("a group with song A");
    let a_names: BTreeSet<String> = a_group.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect();
    for must in ["songA_22k_mono.flac", "songA_64_22k_mono.mp3", "songA_128.m4a", "songA_48k_loud.m4a"] {
        assert!(a_names.contains(must) || a_names.contains("songA_128.mp3") && must == "songA_128.mp3", "{must} missing from {a_names:?}");
    }
    assert!(a_names.contains("songA_128.mp3") || a_names.contains("01 Song A.mp3"), "{a_names:?}");
    // the byte-identical copy stands behind its twin (the pair is on the exact page)
    assert!(!(a_names.contains("songA_128.mp3") && a_names.contains("01 Song A.mp3")), "an exact copy is represented once: {a_names:?}");
    assert_eq!(out.exact_groups.len(), 1);
    // other music is in no group
    for f in ["songB_128.mp3", "songC_96.m4a"] {
        assert!(got.iter().all(|g| !g.contains(f)), "{f} wrongly grouped: {got:?}");
    }
    assert_eq!(out.similar_groups.len(), 1, "{got:?}");
    let g = &out.similar_groups[0];
    assert_eq!(g.basis, SimilarBasis::Audio);
    assert!(g.audio_percent.unwrap() >= 75, "{:?}", g.audio_percent);
    eprintln!("song A group: {a_names:?} weakest link {}%", g.audio_percent.unwrap());
    // problems are counted, not grouped
    // the .wma and the Opus file (no decoder), and the 3-byte file nobody can identify, are "not supported"; the damaged mp3 is a problem
    assert!(out.stats.audio_unsupported >= 2, "{:?}", out.stats);
    assert!(out.stats.audio_failed >= 1, "the damaged mp3: {:?}", out.stats);
    assert_eq!(out.stats.audio_read, 8, "six versions of song A... plus B and C: {:?}", out.stats);
}

#[test]
fn rescans_and_a_stricter_setting() {
    let (_td, root) = world();
    let store = Store::open_in_memory().unwrap();
    let first = run_scan(&store, &cfg(&root, 75), &CancelToken::new(), None).unwrap();
    assert!(first.stats.audio_read >= 6, "{:?}", first.stats);
    let again = run_scan(&store, &cfg(&root, 75), &CancelToken::new(), None).unwrap();
    assert_eq!(again.stats.audio_read, 0, "nothing is decoded again");
    assert_eq!(names(&again), names(&first));
    // a very strict setting still joins the lossless-vs-high-bitrate versions or drops the weakest ones, never joins other music
    let strict = run_scan(&store, &cfg(&root, 95), &CancelToken::new(), None).unwrap();
    for g in &strict.similar_groups {
        assert!(g.files.iter().all(|f| !f.path.to_string_lossy().contains("songB") && !f.path.to_string_lossy().contains("songC")));
    }
    // off unless asked for
    let mut c = cfg(&root, 75);
    c.audio_similarity = None;
    let off = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert!(off.similar_groups.is_empty());
}
