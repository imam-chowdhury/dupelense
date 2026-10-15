//! Headless engine benchmark.
//! Usage: bench <dir> [--similar] [--all] [--min-kb N] [--no-physical] [--walk N] [--io N] [--runs N] [--db <path>] [--phases]
//! --video[=N] also groups videos that are the same video (needs FFmpeg; N = minimum percent, default 75) and reads the Video kind;
//! --audio[=N] also groups tracks that are the same recording (N = minimum percent, default 75) and reads the Audio kind;
//! --docs[=N] also groups documents with the same text (N = minimum percent, default 75) and reads the Documents kind;
//! --helper <exe> runs PDF reading in that program (dupelens.exe).
//! --all scans every kind of file (pictures, videos, audio, documents, archives and all other types).
//! Prints one tab-separated line per run: label, seconds, files, groups, bytes_read, hashed_fresh.
//! With --phases, also prints how long each scan phase took.

use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, Phase, Progress, ProgressFn, ScanConfig, SimilarityConfig};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[1]);
    let similar = a.iter().any(|x| x == "--similar");
    let phases = a.iter().any(|x| x == "--phases");
    let all = a.iter().any(|x| x == "--all");
    let no_physical = a.iter().any(|x| x == "--no-physical");
    let docs: Option<u8> = a.iter().find_map(|x| if x == "--docs" { Some(75) } else { x.strip_prefix("--docs=").and_then(|v| v.parse().ok()) });
    let audio: Option<u8> = a.iter().find_map(|x| if x == "--audio" { Some(75) } else { x.strip_prefix("--audio=").and_then(|v| v.parse().ok()) });
    let video: Option<u8> = a.iter().find_map(|x| if x == "--video" { Some(75) } else { x.strip_prefix("--video=").and_then(|v| v.parse().ok()) });
    let helper: Option<PathBuf> = a.iter().position(|x| x == "--helper").and_then(|i| a.get(i + 1)).map(PathBuf::from);
    let walk: Option<usize> = a.iter().position(|x| x == "--walk").and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok());
    let min_kb: u64 = a.iter().position(|x| x == "--min-kb").and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(0);
    let io = a.iter().position(|x| x == "--io").and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok());
    let runs: usize = a.iter().position(|x| x == "--runs").and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(1);
    let db = a.iter().position(|x| x == "--db").and_then(|i| a.get(i + 1)).map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("dupelens-bench.db"));
    let auto_io = dupelens_core::storage::recommended_io_threads(&[dir.clone()]);
    let rot = dupelens_core::storage::is_rotational(&std::fs::canonicalize(&dir).unwrap_or(dir.clone()));
    println!("# dir={} similar={} io_threads={} (auto would be {}) rotational={:?}", dir.display(), similar, io.unwrap_or(auto_io), auto_io, rot);
    for run in 0..runs {
        for f in [db.clone(), PathBuf::from(format!("{}-wal", db.display())), PathBuf::from(format!("{}-shm", db.display()))] {
            let _ = std::fs::remove_file(f);
        }
        let store = Store::open(&db).unwrap();
        let cfg = ScanConfig {
            roots: vec![dir.clone()],
            excluded: vec![],
            doc_similarity: docs.map(|p| dupelens_core::DocSimilarityConfig { min_percent: p }),
            video_similarity: video.map(|p| dupelens_core::VideoSimilarityConfig { min_percent: p }),
            ffmpeg: dupelens_core::video::ffmpeg().map(|p| p.to_path_buf()),
            audio_similarity: audio.map(|p| dupelens_core::AudioSimilarityConfig { min_percent: p }),
            text_helper: helper.clone(),
            extensions: if video.is_some() && !all {
                dupelens_core::kinds::extensions_for(&[dupelens_core::kinds::Category::Video])
            } else if audio.is_some() && !all {
                dupelens_core::kinds::extensions_for(&[dupelens_core::kinds::Category::Audio])
            } else if docs.is_some() && !all { dupelens_core::kinds::extensions_for(&[dupelens_core::kinds::Category::Document]) } else if all { dupelens_core::kinds::extensions_for(&[dupelens_core::kinds::Category::Picture, dupelens_core::kinds::Category::Video, dupelens_core::kinds::Category::Audio, dupelens_core::kinds::Category::Document, dupelens_core::kinds::Category::Archive]) } else { dupelens_core::default_extensions() },
            any_type: all,
            min_size: (min_kb * 1024).max(1),
            physical_order: !no_physical && dupelens_core::storage::recommended_physical_order(&[dir.clone()]),
            walk_threads: walk.unwrap_or_else(|| dupelens_core::storage::recommended_walk_threads(&[dir.clone()])),
            io_threads: io.unwrap_or(auto_io),
            similarity: similar.then(|| SimilarityConfig { threshold: 6, rotation_invariant: true }),
            ..Default::default()
        };
        for label in ["first_scan", "cached_rescan"] {
            let marks: Arc<Mutex<Vec<(Phase, Instant)>>> = Arc::new(Mutex::new(vec![]));
            let m2 = marks.clone();
            let cb: ProgressFn = Arc::new(move |p: &Progress| {
                let mut m = m2.lock().unwrap();
                if m.last().map(|(ph, _)| *ph != p.phase).unwrap_or(true) {
                    m.push((p.phase, Instant::now()));
                }
            });
            let t = Instant::now();
            let out = run_scan(&store, &cfg, &CancelToken::new(), Some(cb)).unwrap();
            let end = Instant::now();
            let secs = t.elapsed().as_secs_f64();
            println!(
                "{label}\trun={}\t{secs:.3}s\tfiles={}\texact_groups={}\tsimilar_groups={}\tbytes_read={}\thashed_fresh={}\tunreadable={}\tdocs_read={}	audio_read={}	video_read={}",
                run + 1,
                out.stats.files_seen,
                out.exact_groups.len(),
                out.similar_groups.len(),
                out.stats.bytes_read,
                out.stats.hashed_fresh,
                out.stats.unreadable,
                out.stats.docs_read,
                out.stats.audio_read,
                out.stats.video_read
            );
            if phases {
                let m = marks.lock().unwrap();
                for (i, (ph, at)) in m.iter().enumerate() {
                    let next = m.get(i + 1).map(|x| x.1).unwrap_or(end);
                    println!("  phase {:?}\t{:.3}s", ph, next.duration_since(*at).as_secs_f64());
                }
            }
        }
    }
}
