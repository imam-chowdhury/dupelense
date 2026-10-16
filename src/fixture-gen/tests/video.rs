//! The same video in real codecs (H.264 at two sizes and qualities, HEVC, VP9, MPEG-4, a brightness change, a logo in a corner, a
//! container change) is recognised; other videos of the same length are not. The videos are made on the fly with FFmpeg's test sources,
//! so the tests are skipped when FFmpeg is not installed.

use dupelens_core::kinds::{self, Category};
use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{video, CancelToken, ScanConfig, ScanOutcome, SimilarBasis, VideoSimilarityConfig};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A moving gradient with a box that crosses the picture; `seed` and `color` make a different video. Every parameter is given, so the
/// picture is the same on every run (FFmpeg's gradient source is random where a parameter is left out). The two gradient colours are
/// one dark and one bright, so the frames have the contrast of real footage.
fn source(seed: u32, color: &str, seconds: u32) -> String {
    format!(
        "gradients=s=640x360:d={seconds}:r=25:seed={seed}:speed=0.04:nb_colors=2:x0={x0}:y0={y0}:x1={x1}:y1={y1}:c0=0x{c0:06X}:c1=0x{c1:06X},drawbox=x='mod(t*{vx},560)':y='{y}+40*sin(t+{seed})':w=80:h=80:color={color}@0.9:t=fill",
        x0 = 40 + seed * 17 % 200,
        y0 = 20 + seed * 29 % 120,
        x1 = 400 + seed * 31 % 230,
        y1 = 200 + seed * 23 % 150,
        c0 = seed.wrapping_mul(0x2F_1B53) & 0x7F_7F7F,
        c1 = 0x80_8080 | (seed.wrapping_mul(0x5A_3C21) & 0x7F_7F7F),
        vx = 30 + seed * 7,
        y = 60 + seed * 13 % 150
    )
}

/// `src` is an FFmpeg test source ("gradients=...") or the path of an existing file.
fn ffmpeg_make(ff: &Path, out: &Path, src: &str, extra_vf: &str, codec_args: &[&str]) {
    let mut vf = String::new();
    if !extra_vf.is_empty() {
        vf = format!("{extra_vf},");
    }
    vf.push_str("format=yuv420p");
    let mut cmd = Command::new(ff);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"]);
    if Path::new(src).is_file() {
        cmd.args(["-i", src]);
    } else {
        cmd.args(["-f", "lavfi", "-i", src]);
    }
    cmd.args(["-vf", &vf]).args(codec_args).arg(out);
    let r = cmd.output().unwrap();
    assert!(r.status.success(), "ffmpeg failed for {}: {}", out.display(), String::from_utf8_lossy(&r.stderr));
}

fn world(ff: &Path) -> (tempfile::TempDir, PathBuf) {
    let td = tempfile::tempdir().unwrap();
    let root = td.path().join("videos");
    std::fs::create_dir_all(root.join("Phone")).unwrap();
    // FFmpeg's gradient source is not repeatable, so the "original" is rendered once (lossless) and every copy is made from that file
    let master = td.path().join("master.mkv");
    ffmpeg_make(ff, &master, &source(5, "red", 20), "", &["-c:v", "libx264", "-qp", "0", "-preset", "ultrafast"]);
    let a = master.to_string_lossy().to_string();
    let h264 = ["-c:v", "libx264", "-preset", "veryfast"];
    ffmpeg_make(ff, &root.join("holiday.mp4"), &a, "", &[&h264[..], &["-crf", "20"]].concat());
    ffmpeg_make(ff, &root.join("holiday_720p.mp4"), &a, "scale=1280:720", &[&h264[..], &["-crf", "28"]].concat());
    ffmpeg_make(ff, &root.join("Phone").join("holiday_small.mp4"), &a, "scale=320:180", &[&h264[..], &["-crf", "36"]].concat());
    ffmpeg_make(ff, &root.join("holiday_hevc.mkv"), &a, "", &["-c:v", "libx265", "-preset", "ultrafast", "-crf", "30", "-x265-params", "log-level=error"]);
    ffmpeg_make(ff, &root.join("holiday_vp9.webm"), &a, "", &["-c:v", "libvpx-vp9", "-crf", "36", "-b:v", "0", "-deadline", "realtime", "-cpu-used", "8"]);
    ffmpeg_make(ff, &root.join("holiday_old.avi"), &a, "", &["-c:v", "mpeg4", "-q:v", "6"]);
    ffmpeg_make(ff, &root.join("holiday_bright.mp4"), &a, "eq=brightness=0.08:contrast=1.1", &[&h264[..], &["-crf", "23"]].concat());
    ffmpeg_make(ff, &root.join("holiday_logo.mp4"), &a, "drawbox=x=560:y=10:w=60:h=30:color=white@0.45:t=fill", &[&h264[..], &["-crf", "23"]].concat());
    // other videos of exactly the same length and look-alike content
    ffmpeg_make(ff, &root.join("concert.mp4"), &source(9, "blue", 20), "", &[&h264[..], &["-crf", "23"]].concat());
    ffmpeg_make(ff, &root.join("lecture.mp4"), &source(14, "green", 20), "", &[&h264[..], &["-crf", "23"]].concat());
    // a clip that is too short, and a damaged file
    ffmpeg_make(ff, &root.join("sticker.mp4"), &source(5, "red", 2), "", &[&h264[..], &["-crf", "23"]].concat());
    std::fs::write(root.join("broken.mp4"), vec![0x42u8; 30_000]).unwrap();
    (td, root)
}

fn cfg(root: &Path, ff: &Path, percent: u8) -> ScanConfig {
    ScanConfig {
        roots: vec![root.to_path_buf()],
        excluded: vec![],
        extensions: kinds::extensions_for(&[Category::Video]),
        video_similarity: Some(VideoSimilarityConfig { min_percent: percent }),
        ffmpeg: Some(ff.to_path_buf()),
        io_threads: 2,
        cpu_threads: 4,
        ..Default::default()
    }
}

fn names(out: &ScanOutcome) -> BTreeSet<BTreeSet<String>> {
    out.similar_groups.iter().map(|g| g.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect()).collect()
}

#[test]
fn one_video_in_many_codecs_forms_one_group() {
    let Some(ff) = video::locate_ffmpeg() else {
        eprintln!("FFmpeg not installed: test skipped");
        return;
    };
    let (_td, root) = world(&ff);
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root, &ff, 75), &CancelToken::new(), None).unwrap();
    let got = names(&out);
    eprintln!("groups: {got:?}");
    eprintln!("stats: {:?}", out.stats);
    assert_eq!(out.similar_groups.len(), 1, "{got:?}");
    let g = &out.similar_groups[0];
    assert_eq!(g.basis, SimilarBasis::Video);
    let members: BTreeSet<String> = g.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string()).collect();
    for must in ["holiday.mp4", "holiday_720p.mp4", "holiday_small.mp4", "holiday_hevc.mkv", "holiday_vp9.webm", "holiday_old.avi", "holiday_bright.mp4", "holiday_logo.mp4"] {
        assert!(members.contains(must), "{must} missing from {members:?}");
    }
    for other in ["concert.mp4", "lecture.mp4", "sticker.mp4", "broken.mp4"] {
        assert!(!members.contains(other), "{other} wrongly grouped");
    }
    eprintln!("weakest link {}%", g.video_percent.unwrap());
    assert!(g.video_percent.unwrap() >= 75);
    assert_eq!(out.stats.video_read, 10, "{:?}", out.stats);
    assert_eq!(out.stats.video_short, 1, "{:?}", out.stats);
    assert_eq!(out.stats.video_failed, 1, "{:?}", out.stats);
}

#[test]
fn rescans_are_free_and_missing_ffmpeg_is_reported() {
    let Some(ff) = video::locate_ffmpeg() else {
        return;
    };
    let (_td, root) = world(&ff);
    let store = Store::open_in_memory().unwrap();
    let first = run_scan(&store, &cfg(&root, &ff, 75), &CancelToken::new(), None).unwrap();
    let again = run_scan(&store, &cfg(&root, &ff, 75), &CancelToken::new(), None).unwrap();
    assert_eq!(again.stats.video_read, 0, "nothing is decoded again");
    assert_eq!(names(&again), names(&first));
    // FFmpeg missing: no groups, one clear message, exact duplicates still work
    let mut c = cfg(&root, &ff, 75);
    c.ffmpeg = Some(root.join("no-such-ffmpeg.exe"));
    let off = run_scan(&Store::open_in_memory().unwrap(), &c, &CancelToken::new(), None).unwrap();
    assert!(off.similar_groups.is_empty());
    assert!(off.issues.iter().any(|i| i.message.contains("FFmpeg was not found")));
    // off unless asked for
    c = cfg(&root, &ff, 75);
    c.video_similarity = None;
    let none = run_scan(&Store::open_in_memory().unwrap(), &c, &CancelToken::new(), None).unwrap();
    assert!(none.similar_groups.is_empty() && none.issues.is_empty());
}

#[test]
fn a_video_replaced_by_another_video_is_looked_at_again() {
    let Some(ff) = video::locate_ffmpeg() else {
        return;
    };
    let (td, root) = world(&ff);
    let store = Store::open_in_memory().unwrap();
    let first = run_scan(&store, &cfg(&root, &ff, 75), &CancelToken::new(), None).unwrap();
    assert!(names(&first).iter().any(|g| g.contains("holiday_logo.mp4")));
    // the file keeps its name but now holds a re-encode of the concert (other bytes, other length of file)
    let other = td.path().join("concert_again.mp4");
    ffmpeg_make(&ff, &other, &root.join("concert.mp4").to_string_lossy(), "", &["-c:v", "libx264", "-preset", "veryfast", "-crf", "30"]);
    std::fs::copy(&other, root.join("holiday_logo.mp4")).unwrap();
    let again = run_scan(&store, &cfg(&root, &ff, 75), &CancelToken::new(), None).unwrap();
    let got = names(&again);
    let (pa, pb) = (video::fingerprint_file(&ff, &root.join("concert.mp4")).unwrap(), video::fingerprint_file(&ff, &root.join("holiday_logo.mp4")).unwrap());
    eprintln!("concert vs replaced: {}% dur {} {} corr {:?}", video::similarity_percent(&pa, &pb), pa.duration_ms, pb.duration_ms, video::frame_correlations(&pa, &pb));
    eprintln!("contrast concert {:?} replaced {:?}", video::frame_contrast(&pa), video::frame_contrast(&pb));
    assert_eq!(again.stats.video_read, 1, "only the replaced file is looked at again: {:?}", again.stats);
    let holiday = got.iter().find(|g| g.contains("holiday.mp4")).expect("holiday group");
    assert!(!holiday.contains("holiday_logo.mp4"), "the old fingerprint was used: {got:?}");
    assert!(got.iter().any(|g| g.contains("holiday_logo.mp4") && g.contains("concert.mp4")), "{got:?}");
}

/// Real footage: re-encodes of the files in the folder named by DUPELENS_REAL_VIDEOS are compared with their originals and with the
/// other originals (prints the distances; development only).
#[test]
#[ignore]
fn real_footage_dump() {
    let Some(ff) = video::locate_ffmpeg() else { return };
    let Some(dir) = std::env::var_os("DUPELENS_REAL_VIDEOS").map(PathBuf::from) else { return };
    let td = tempfile::tempdir().unwrap();
    let mut originals = vec![];
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        if let Ok(p) = video::fingerprint_file(&ff, &e.path()) {
            originals.push((e.path(), p));
        }
    }
    let h264 = ["-c:v", "libx264", "-preset", "veryfast"];
    for (i, (path, orig)) in originals.iter().enumerate() {
        let src = path.to_string_lossy().to_string();
        let variants: Vec<(&str, PathBuf)> = vec![("360p crf35", td.path().join(format!("{i}a.mp4"))), ("hevc crf32", td.path().join(format!("{i}b.mkv"))), ("vp9 480p", td.path().join(format!("{i}c.webm")))];
        ffmpeg_make(&ff, &variants[0].1, &src, "scale=-2:360", &[&h264[..], &["-crf", "35", "-an"]].concat());
        ffmpeg_make(&ff, &variants[1].1, &src, "", &["-c:v", "libx265", "-preset", "ultrafast", "-crf", "32", "-an", "-x265-params", "log-level=error"]);
        ffmpeg_make(&ff, &variants[2].1, &src, "scale=-2:480", &["-c:v", "libvpx-vp9", "-crf", "40", "-b:v", "0", "-deadline", "realtime", "-cpu-used", "8", "-an"]);
        for (label, v) in variants {
            let p = video::fingerprint_file(&ff, &v).unwrap();
            let d: Vec<String> = video::frame_correlations(orig, &p).iter().map(|c| format!("{c:.3}")).collect();
            eprintln!("{:30} {label:11} pct={} dur {}->{} corr={d:?}", path.file_name().unwrap().to_string_lossy(), video::similarity_percent(orig, &p), orig.duration_ms, p.duration_ms);
        }
        for (j, (opath, o2)) in originals.iter().enumerate() {
            if j > i {
                eprintln!("  vs {:30} pct={}", opath.file_name().unwrap().to_string_lossy(), video::similarity_percent(orig, o2));
            }
        }
    }
}
