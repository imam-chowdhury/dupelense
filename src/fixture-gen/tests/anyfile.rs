//! Duplicates of any file type: videos, audio, PDFs and the rest; protected program files; folders that are never
//! entered in "everything" mode; the look-alike stage must leave non-pictures alone.

use dupelens_core::kinds::{self, Category};
use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig, ScanOutcome, SimilarityConfig};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn bytes(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).wrapping_add(12345);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 8) as u8
        })
        .collect()
}

fn put(root: &Path, rel: &str, data: &[u8]) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// Same content in several places, for each kind; plus look-alikes that must NOT group (same size, one byte different).
fn layout() -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let r = td.path().join("storage");
    let video = bytes(1, 6 * 1024 * 1024);
    let mut video2 = video.clone();
    video2[3 * 1024 * 1024] ^= 1; // same size, differs in the middle
    put(&r, "Movies/holiday.mp4", &video);
    put(&r, "Backup/Movies/holiday copy.MP4", &video);
    put(&r, "Other/clip.mp4", &video2);
    let song = bytes(2, 3_000_000);
    put(&r, "Music/song.mp3", &song);
    put(&r, "Phone/song (1).mp3", &song);
    let pdf = bytes(3, 500_000);
    put(&r, "Docs/report.pdf", &pdf);
    put(&r, "Mail/attachment.pdf", &pdf);
    let notes = b"the same notes\n".repeat(100);
    put(&r, "a/notes.txt", &notes);
    put(&r, "b/notes-final.txt", &notes);
    put(&r, "b/README", &notes); // no extension: only "everything" mode takes it
    let blob = bytes(4, 200_000);
    put(&r, "x/data.xyz", &blob);
    put(&r, "y/data.xyz", &blob);
    // program files, never offered in "everything" mode
    let dll = bytes(5, 100_000);
    put(&r, "App1/lib.dll", &dll);
    put(&r, "App2/lib.dll", &dll);
    put(&r, "App1/tool.exe", &dll);
    // folders that are not entered in "everything" mode
    let shared = bytes(6, 50_000);
    put(&r, "proj1/.git/objects/ab/cdef", &shared);
    put(&r, "proj2/.git/objects/ab/cdef", &shared);
    put(&r, "proj1/node_modules/pkg/index.bin", &shared);
    put(&r, "proj2/node_modules/pkg/index.bin", &shared);
    // a picture duplicate and a broken "picture" (must not disturb the similar stage)
    put(&r, "Pics/a.jpg", &bytes(7, 40_000));
    put(&r, "Pics/b.jpg", &bytes(7, 40_000));
    (td, r)
}

fn cfg(root: &Path, kinds_on: &[Category], any_type: bool) -> ScanConfig {
    ScanConfig {
        roots: vec![root.to_path_buf()],
        excluded: vec![],
        extensions: kinds::extensions_for(kinds_on),
        any_type,
        io_threads: 3,
        cpu_threads: 3,
        ..Default::default()
    }
}

fn sets(out: &ScanOutcome, root: &Path) -> BTreeSet<BTreeSet<String>> {
    out.exact_groups
        .iter()
        .map(|g| {
            g.files
                .iter()
                .map(|f| {
                    let p = std::fs::canonicalize(&f.path).unwrap_or(f.path.clone());
                    let r = std::fs::canonicalize(root).unwrap();
                    p.strip_prefix(&r).unwrap().to_string_lossy().replace('\\', "/")
                })
                .collect()
        })
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn videos_audio_and_documents_are_found_by_kind() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&r, &[Category::Video, Category::Audio, Category::Document], false), &CancelToken::new(), None).unwrap();
    let got = sets(&out, &r);
    let want: BTreeSet<BTreeSet<String>> = [
        set(&["Movies/holiday.mp4", "Backup/Movies/holiday copy.MP4"]), // the one-byte-different clip is not in the group
        set(&["Music/song.mp3", "Phone/song (1).mp3"]),
        set(&["Docs/report.pdf", "Mail/attachment.pdf"]),
        set(&["a/notes.txt", "b/notes-final.txt"]),
    ]
    .into_iter()
    .collect();
    assert_eq!(got, want);
    assert!(out.exact_groups.iter().all(|g| g.verification == dupelens_core::Verification::ByteIdentical));
    assert_eq!(out.stats.files_seen, 3 + 2 + 2 + 2, "pictures, unknown types and README were not looked at");
}

#[test]
fn everything_mode_protects_programs_and_skips_risky_folders() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&r, &[Category::Picture, Category::Video, Category::Audio, Category::Document], true), &CancelToken::new(), None).unwrap();
    let got = sets(&out, &r);
    assert!(got.contains(&set(&["b/README", "a/notes.txt", "b/notes-final.txt"])), "a file without extension joins its copies: {got:?}");
    assert!(got.contains(&set(&["x/data.xyz", "y/data.xyz"])), "unknown extension is taken in everything mode");
    assert!(got.contains(&set(&["Pics/a.jpg", "Pics/b.jpg"])));
    for g in &got {
        for f in g {
            assert!(!f.contains(".dll") && !f.contains(".exe"), "program file offered: {f}");
            assert!(!f.contains(".git") && !f.contains("node_modules"), "risky folder entered: {f}");
        }
    }
    // an explicit extension overrides the protection (the user asked for it)
    let mut c = cfg(&r, &[], false);
    c.extensions = vec!["dll".into()];
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert_eq!(sets(&out, &r), [set(&["App1/lib.dll", "App2/lib.dll"])].into_iter().collect());
}

#[test]
fn a_chosen_folder_inside_a_risky_name_is_still_scanned() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let c = cfg(&r.join("proj1").join("node_modules"), &[], true);
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert_eq!(out.stats.files_seen, 1, "the user chose this folder on purpose");
}

#[test]
fn look_alike_stage_leaves_non_pictures_alone() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let mut c = cfg(&r, &[Category::Picture, Category::Video, Category::Audio, Category::Document], true);
    c.similarity = Some(SimilarityConfig { threshold: 6, rotation_invariant: true });
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    // the random "jpg" files are not decodable; only those two may be reported, never a video/audio/pdf
    for i in &out.issues {
        let ext = kinds::ext_of(&i.path);
        assert!(kinds::PICTURE_EXT.contains(&ext.as_str()), "non-picture reached the picture analysis: {}", i.path.display());
    }
}

#[test]
fn kind_is_stored_and_old_rows_default_to_pictures() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    run_scan(&store, &cfg(&r, &[Category::Video], false), &CancelToken::new(), None).unwrap();
    assert_eq!(store.count_by_kind(Category::Video as u8).unwrap(), 3);
    assert_eq!(store.count_by_kind(Category::Picture as u8).unwrap(), 0);
}

#[test]
fn reading_in_physical_order_gives_the_same_groups_and_records_disk_positions() {
    let (_td, r) = layout();
    let kinds_on = [Category::Picture, Category::Video, Category::Audio, Category::Document];
    let plain = {
        let store = Store::open_in_memory().unwrap();
        sets(&run_scan(&store, &cfg(&r, &kinds_on, true), &CancelToken::new(), None).unwrap(), &r)
    };
    let store = Store::open_in_memory().unwrap();
    let mut c = cfg(&r, &kinds_on, true);
    c.physical_order = true;
    let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert_eq!(sets(&out, &r), plain);
    assert!(out.exact_groups.iter().all(|g| g.verification == dupelens_core::Verification::ByteIdentical));
    // not every volume can say where a file lies (some filter drivers answer "not supported"); then the order stays as it was
    let supported = dupelens_core::identity::query_identity_ex(&r.join("Movies/holiday.mp4"), true).map(|(_, l)| l > 0).unwrap_or(false);
    if supported {
        assert!(store.files_with_lcn().unwrap() > 5, "disk positions were recorded for the candidate files");
    } else {
        eprintln!("this volume does not report file positions; physical order falls back to walk order");
    }
    // a rescan reuses everything
    let again = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
    assert_eq!(again.stats.hashed_fresh, 0);
    assert_eq!(sets(&again, &r), plain);
}

#[test]
fn listing_folders_in_parallel_finds_exactly_the_same_files() {
    let (_td, r) = layout();
    let kinds_on = [Category::Picture, Category::Video, Category::Audio, Category::Document];
    let variants: Vec<(&str, ScanConfig)> = vec![
        ("plain", cfg(&r, &kinds_on, false)),
        ("everything", cfg(&r, &kinds_on, true)),
        ("with a skipped folder", ScanConfig { excluded: vec![r.join("Movies"), r.join("proj1")], ..cfg(&r, &kinds_on, true) }),
        ("only this folder", ScanConfig { shallow_roots: vec![r.clone()], ..cfg(&r, &kinds_on, true) }),
        ("two roots, one inside the other", ScanConfig { roots: vec![r.clone(), r.join("Music")], ..cfg(&r, &kinds_on, true) }),
    ];
    for (name, base) in variants {
        let one = {
            let store = Store::open_in_memory().unwrap();
            let c = ScanConfig { walk_threads: 1, ..base.clone() };
            let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
            (sets(&out, &r), out.stats.files_seen)
        };
        for threads in [2usize, 8, 32] {
            let store = Store::open_in_memory().unwrap();
            let c = ScanConfig { walk_threads: threads, ..base.clone() };
            let out = run_scan(&store, &c, &CancelToken::new(), None).unwrap();
            assert_eq!((sets(&out, &r), out.stats.files_seen), one, "{name}: {threads} walkers differ from one");
        }
    }
}

#[test]
fn parallel_listing_can_be_cancelled_without_hanging() {
    let (_td, r) = layout();
    let store = Store::open_in_memory().unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let c = ScanConfig { walk_threads: 8, ..cfg(&r, &[Category::Video], false) };
    let out = run_scan(&store, &c, &cancel, None).unwrap();
    assert!(out.cancelled);
}
