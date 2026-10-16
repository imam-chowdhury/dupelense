//! Video: recognising the same video in different files (re-encoded, another resolution or bitrate, another container).
//!
//! FFmpeg is used as a separate program (`ffmpeg.exe`, found next to DupeLens, in its `ffmpeg` folder, in the usual install folders or on
//! the PATH); DupeLens does not contain or redistribute it. For every video twelve frames at fixed fractions of its length (8 % ... 92 %)
//! are decoded in one FFmpeg run and shrunk to a 16 x 16 grey thumbnail (256 numbers). Two thumbnails are "the same picture" when their
//! correlation (which ignores brightness and contrast changes) is very high: re-encodes, resizes and watermarks stay above the
//! limit, while unrelated frames, even smooth ones, are far below. Videos that hardly change (a slide, a talking head in front of a wall)
//! are held to a stricter limit, because two different recordings of the same room really do look alike.
//!
//! Videos whose lengths differ by more than a couple of percent are not matched (a cut or extended version is not "the same video").
//! Candidate pairs are every length-compatible pair for libraries up to a few million pairs, a bucket index of frame hashes above that.

use crate::audio::Dsu;
use crate::{CancelToken, Result};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Version of the fingerprinting; stored fingerprints of another version are recomputed.
pub const ANALYSIS_VERSION: &str = "vid3";
/// Frames fingerprinted per video.
pub const FRAMES: usize = 12;
/// Videos shorter than this are not matched (clips, animated stickers).
pub const MIN_SECONDS: f64 = 4.0;
/// Longest time FFmpeg may spend on one video.
const RUN_BUDGET: Duration = Duration::from_secs(120);
/// Side of the grey thumbnail kept for each frame.
pub const SIDE: usize = 16;
const CELLS: usize = SIDE * SIDE;
/// Two frames "look the same" when the correlation of their thumbnails is at least this.
const FRAME_NCC: f32 = 0.93;
/// ... and at least this for videos that hardly change from one sample to the next.
const FRAME_NCC_STATIC: f32 = 0.985;
/// A video is "static" when at most this many of its informative frames differ from its first informative frame.
const STATIC_DISTINCT: usize = 2;
/// A video "moves" when its pattern of motion (each frame minus the average frame) varies by at least this many grey levels;
/// below it, what is left is mostly compression noise.
const MOTION_MIN: f32 = 2.0;
/// Two moving videos are the same only if they also move the same way (correlation of their motion patterns). Measured on real
/// footage: re-encoded copies 0.90-1.00, different moments of one scene (same room, same person) at most 0.31.
const MOTION_CORR: f32 = 0.7;
/// Videos that hardly move can only be told apart by their length: copies of one still video must agree to this many milliseconds.
const STILL_LENGTH_MS: u32 = 300;
/// Frames with a correlation above this count as the same picture when judging whether a video is static.
const SAME_PICTURE: f32 = 0.97;
/// A pair needs at least this many frames with content (not black/white/flat) on both sides to be compared at all.
const MIN_INFORMATIVE: usize = 6;
/// Frames whose grey values vary less than this (standard deviation, 0-255) carry no information.
const FLAT_STDDEV: f64 = 6.0;
const BUCKET_CAP: usize = 300;
const ALL_PAIRS_LIMIT: usize = 3_000_000;

pub use crate::kinds::VIDEO_EXT;

pub fn supports(path: &Path) -> bool {
    VIDEO_EXT.contains(&crate::kinds::ext_of(path).as_str())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoPrint {
    /// Length in milliseconds.
    pub duration_ms: u32,
    /// The sampled frames' 16 x 16 grey thumbnails, one after the other (`FRAMES * 256` numbers); a thumbnail of only zeros is a
    /// flat frame without information.
    pub frames: Vec<u8>,
}

#[derive(Debug)]
pub enum VideoError {
    /// Less than `MIN_SECONDS` of video, or no video picture at all.
    TooShort,
    Unreadable(String),
}

impl std::fmt::Display for VideoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VideoError::TooShort => f.write_str("too short to be matched"),
            VideoError::Unreadable(m) => write!(f, "video could not be read: {m}"),
        }
    }
}

/// Where FFmpeg is: next to the program (also in an `ffmpeg` or `ffmpeg\bin` folder), then the usual install folders, then the PATH.
pub fn locate_ffmpeg() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DUPELENS_FFMPEG").map(PathBuf::from) {
        if p.is_file() {
            return Some(p);
        }
    }
    let mut dirs: Vec<PathBuf> = vec![];
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        dirs.push(d.clone());
        dirs.push(d.join("ffmpeg"));
        dirs.push(d.join("ffmpeg").join("bin"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join("Microsoft").join("WinGet").join("Links"));
    }
    for v in ["ProgramFiles", "ProgramFiles(x86)", "SystemDrive"] {
        if let Some(root) = std::env::var_os(v).map(PathBuf::from) {
            let root = if v == "SystemDrive" { PathBuf::from(format!("{}\\", root.display())) } else { root };
            dirs.push(root.join("ffmpeg").join("bin"));
            dirs.push(root.join("FFmpeg").join("bin"));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter().map(|d| d.join("ffmpeg.exe")).find(|p| p.is_file())
}

static FFMPEG: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// FFmpeg as found when first asked (the program must be restarted to notice a new installation).
pub fn ffmpeg() -> Option<&'static Path> {
    FFMPEG.get_or_init(locate_ffmpeg).as_deref()
}

struct Run {
    stdout: Vec<u8>,
    stderr: String,
    ok: bool,
}

/// Runs FFmpeg without a window, collects its output and stops it after `budget`.
fn run(ffmpeg: &Path, args: &[String], budget: Duration) -> std::result::Result<Run, VideoError> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-filter_threads", "1", "-filter_complex_threads", "1"]).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| VideoError::Unreadable(format!("FFmpeg could not be started: {e}")))?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let t_out = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = out.read_to_end(&mut v);
        v
    });
    let t_err = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = err.read_to_end(&mut v);
        v
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if start.elapsed() > budget => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(VideoError::Unreadable(e.to_string())),
        }
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).to_string();
    match status {
        Some(s) => Ok(Run { stdout, stderr, ok: s.success() }),
        None => Err(VideoError::Unreadable("FFmpeg took too long".into())),
    }
}

/// What the file's header says.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub seconds: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub codec: Option<String>,
    pub fps: Option<f64>,
}

impl VideoInfo {
    /// "1:45 · 1920 x 1080 · h264 · 30 fps"
    pub fn describe(&self) -> String {
        let mut parts = vec![];
        if let Some(s) = self.seconds {
            let t = s.round() as u64;
            parts.push(if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) });
        }
        if let (Some(w), Some(h)) = (self.width, self.height) {
            parts.push(format!("{w} x {h}"));
        }
        if let Some(c) = &self.codec {
            parts.push(c.clone());
        }
        if let Some(f) = self.fps {
            parts.push(format!("{} fps", (f * 10.0).round() / 10.0));
        }
        parts.join(" · ")
    }
}

/// Parses the text FFmpeg prints about an input ("Duration: 00:01:45.20 ..." and the "Video:" stream line).
pub fn parse_info(text: &str) -> VideoInfo {
    let mut info = VideoInfo { seconds: None, width: None, height: None, codec: None, fps: None };
    for line in text.lines() {
        let l = line.trim();
        if info.seconds.is_none() {
            if let Some(rest) = l.strip_prefix("Duration:") {
                let t = rest.trim().split(',').next().unwrap_or("").trim();
                let p: Vec<&str> = t.split(':').collect();
                if p.len() == 3 {
                    if let (Ok(h), Ok(m), Ok(s)) = (p[0].parse::<f64>(), p[1].parse::<f64>(), p[2].parse::<f64>()) {
                        info.seconds = Some(h * 3600.0 + m * 60.0 + s);
                    }
                }
            }
        }
        if info.codec.is_none() && l.contains("Video:") && l.starts_with("Stream") && !l.contains("attached pic") {
            let after = l.split("Video:").nth(1).unwrap_or("").trim();
            info.codec = after.split(|c: char| c == ' ' || c == ',').next().map(|s| s.to_string()).filter(|s| !s.is_empty());
            for tok in after.split(',') {
                let t = tok.trim();
                let dim = t.split(|c: char| c == ' ' || c == '[').next().unwrap_or("");
                if let Some((w, h)) = dim.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>()) {
                        if info.width.is_none() && w >= 16 && h >= 16 {
                            info.width = Some(w);
                            info.height = Some(h);
                        }
                    }
                }
                if let Some(n) = t.strip_suffix(" fps") {
                    info.fps = info.fps.or(n.trim().parse::<f64>().ok());
                }
            }
        }
    }
    info
}

pub fn info(ffmpeg: &Path, path: &Path) -> std::result::Result<VideoInfo, VideoError> {
    // "ffmpeg -i file" with no output prints the header and ends with an error status; that is expected
    let r = run(ffmpeg, &["-i".into(), path.to_string_lossy().to_string()], Duration::from_secs(30))?;
    let i = parse_info(&r.stderr);
    if i.codec.is_none() {
        let msg = r.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no video stream").trim().to_string();
        return Err(VideoError::Unreadable(msg));
    }
    Ok(i)
}

fn positions(seconds: f64) -> Vec<f64> {
    (0..FRAMES).map(|i| ((0.08 + 0.84 * i as f64 / (FRAMES - 1) as f64) * seconds * 1000.0).round() / 1000.0).collect()
}

fn std_dev(g: &[u8]) -> f64 {
    let n = g.len() as f64;
    let mean = g.iter().map(|&v| v as f64).sum::<f64>() / n;
    (g.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n).sqrt()
}

/// Decodes the sample frames of a video and fingerprints them.
pub fn fingerprint_file(ffmpeg: &Path, path: &Path) -> std::result::Result<VideoPrint, VideoError> {
    let info = info(ffmpeg, path)?;
    let seconds = info.seconds.filter(|s| s.is_finite() && *s > 0.0).ok_or_else(|| VideoError::Unreadable("the file does not say how long it is".into()))?;
    if seconds < MIN_SECONDS {
        return Err(VideoError::TooShort);
    }
    let file = path.to_string_lossy().to_string();
    let mut args: Vec<String> = vec!["-loglevel".into(), "error".into()];
    let mut chains = String::new();
    for (i, t) in positions(seconds).iter().enumerate() {
        args.extend(["-threads".into(), "1".into(), "-skip_frame".into(), "noref".into(), "-ss".into(), format!("{t}"), "-i".into(), file.clone()]);
        chains.push_str(&format!("[{i}:v:0]trim=end_frame=1,scale={SIDE}:{SIDE}:flags=area,format=gray,setpts=PTS-STARTPTS[a{i}];"));
    }
    for i in 0..FRAMES {
        chains.push_str(&format!("[a{i}]"));
    }
    chains.push_str(&format!("concat=n={FRAMES}:v=1:a=0[o]"));
    args.extend(["-filter_complex".into(), chains, "-map".into(), "[o]".into(), "-fps_mode".into(), "passthrough".into(), "-f".into(), "rawvideo".into(), "-pix_fmt".into(), "gray".into(), "-".into()]);
    let r = run(ffmpeg, &args, RUN_BUDGET)?;
    if !r.ok || r.stdout.len() != FRAMES * CELLS {
        let why = r.stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("frames could not be decoded").trim().to_string();
        return Err(VideoError::Unreadable(why));
    }
    let mut frames = r.stdout;
    for g in frames.chunks_exact_mut(CELLS) {
        if std_dev(g) < FLAT_STDDEV {
            g.fill(0);
        }
    }
    Ok(VideoPrint { duration_ms: (seconds * 1000.0).round().min(u32::MAX as f64) as u32, frames })
}

/// A still picture that FFmpeg can read (HEIC, AVIF...) as RGBA, upright, longest side at most `max_side`.
pub fn still_rgba(ffmpeg: &Path, path: &Path, max_side: u32) -> std::result::Result<(u32, u32, Vec<u8>), VideoError> {
    let args: Vec<String> = [
        "-loglevel",
        "error",
        "-i",
        &path.to_string_lossy(),
        "-frames:v",
        "1",
        "-vf",
        &format!("scale=w='min({max_side},iw)':h='min({max_side},ih)':force_original_aspect_ratio=decrease:flags=area"),
        "-f",
        "image2pipe",
        "-vcodec",
        "png",
        "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let r = run(ffmpeg, &args, Duration::from_secs(30))?;
    let img = image::load_from_memory_with_format(&r.stdout, image::ImageFormat::Png).map_err(|e| VideoError::Unreadable(format!("no picture: {e}")))?;
    let rgba = img.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// A frame of the video (about a tenth into it) as an RGBA picture whose longest side is at most `max_side`.
pub fn thumbnail_rgba(ffmpeg: &Path, path: &Path, max_side: u32) -> std::result::Result<(u32, u32, Vec<u8>), VideoError> {
    let i = info(ffmpeg, path)?;
    let (w0, h0) = (i.width.unwrap_or(16).max(1), i.height.unwrap_or(9).max(1));
    let k = (max_side as f64 / w0.max(h0) as f64).min(1.0);
    let (w, h) = (((w0 as f64 * k).round() as u32).max(2), ((h0 as f64 * k).round() as u32).max(2));
    let t = i.seconds.map(|s| (s * 0.1).min(s - 0.5).max(0.0)).unwrap_or(0.0);
    let args: Vec<String> = [
        "-loglevel", "error", "-ss", &format!("{t}"), "-i", &path.to_string_lossy(), "-frames:v", "1", "-vf", &format!("scale={w}:{h}:flags=area"), "-f", "rawvideo", "-pix_fmt", "rgba", "-",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let r = run(ffmpeg, &args, Duration::from_secs(30))?;
    if r.stdout.len() != (w * h * 4) as usize {
        return Err(VideoError::Unreadable("no picture could be taken from the video".into()));
    }
    Ok((w, h, r.stdout))
}

fn is_flat(frame: &[u8]) -> bool {
    frame.iter().all(|&v| v == 0)
}

/// Pearson correlation of two thumbnails (1 = same picture up to brightness and contrast).
fn ncc(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len() as f32;
    let (ma, mb) = (a.iter().map(|&v| v as f32).sum::<f32>() / n, b.iter().map(|&v| v as f32).sum::<f32>() / n);
    let (mut sab, mut saa, mut sbb) = (0f32, 0f32, 0f32);
    for (&x, &y) in a.iter().zip(b) {
        let (dx, dy) = (x as f32 - ma, y as f32 - mb);
        sab += dx * dy;
        saa += dx * dx;
        sbb += dy * dy;
    }
    if saa < 1e-3 || sbb < 1e-3 {
        return 0.0;
    }
    sab / (saa.sqrt() * sbb.sqrt())
}

impl VideoPrint {
    fn frame(&self, i: usize) -> &[u8] {
        &self.frames[i * CELLS..(i + 1) * CELLS]
    }

    fn frame_count(&self) -> usize {
        (self.frames.len() / CELLS).min(FRAMES)
    }

    /// True when the video shows (nearly) the same picture at every sample.
    fn is_static(&self) -> bool {
        let first = (0..self.frame_count()).find(|&i| !is_flat(self.frame(i)));
        let Some(first) = first else { return true };
        let distinct = (first + 1..self.frame_count()).filter(|&i| !is_flat(self.frame(i)) && ncc(self.frame(first), self.frame(i)) < SAME_PICTURE).count();
        distinct <= STATIC_DISTINCT
    }

    /// A 64-bit summary of one frame (above/below the average of 8 x 8 blocks), used to find candidate pairs in huge libraries.
    fn key(&self, i: usize) -> u64 {
        let f = self.frame(i);
        let mut blocks = [0u32; 64];
        for y in 0..SIDE {
            for x in 0..SIDE {
                blocks[(y / 2) * 8 + x / 2] += f[y * SIDE + x] as u32;
            }
        }
        let mean = blocks.iter().sum::<u32>() / 64;
        blocks.iter().fold(0u64, |h, &v| (h << 1) | (v > mean) as u64)
    }
}

/// Share (percent) of the informative frames that look the same in both videos; 0 when there are too few to judge, or when the
/// videos look alike but are not the same video:
/// * two videos that move must also move the same way (`motion_match`): a talking head recorded twice in the same room looks the same
///   in every frame, but the head is somewhere else at every sample;
/// * when one of them hardly moves, the pictures alone cannot prove anything, so every frame must be practically identical and the
///   lengths must agree to `STILL_LENGTH_MS` (a still picture with a different song is another video).
pub fn similarity_percent(a: &VideoPrint, b: &VideoPrint) -> u8 {
    let score = |limit: f32| -> Option<u8> {
        let (mut informative, mut matched) = (0usize, 0usize);
        for i in 0..a.frame_count().min(b.frame_count()) {
            let (fa, fb) = (a.frame(i), b.frame(i));
            if is_flat(fa) || is_flat(fb) {
                continue;
            }
            informative += 1;
            if ncc(fa, fb) >= limit {
                matched += 1;
            }
        }
        (informative >= MIN_INFORMATIVE).then(|| ((matched * 100) as f64 / informative as f64).round() as u8)
    };
    let strict = a.is_static() || b.is_static();
    let Some(pct) = score(if strict { FRAME_NCC_STATIC } else { FRAME_NCC }) else { return 0 };
    if pct == 0 {
        return 0;
    }
    let (motion, ma, mb) = motion_match(a, b);
    if ma >= MOTION_MIN && mb >= MOTION_MIN {
        return if motion >= MOTION_CORR { pct } else { 0 };
    }
    let same_length = a.duration_ms.abs_diff(b.duration_ms) <= STILL_LENGTH_MS;
    match score(FRAME_NCC_STATIC) {
        Some(100) if same_length => 100,
        _ => 0,
    }
}

pub fn lengths_compatible(a_ms: u32, b_ms: u32) -> bool {
    let (lo, hi) = (a_ms.min(b_ms) as f64, a_ms.max(b_ms) as f64);
    hi - lo <= (lo * 0.02).max(1500.0)
}

pub struct VideoItem {
    pub id: i64,
    pub print: VideoPrint,
}

#[derive(Debug)]
pub struct VideoGroup {
    /// Indexes into the input slice.
    pub members: Vec<usize>,
    /// The weakest link inside the group, in percent.
    pub min_percent: u8,
}

fn length_pairs(items: &[VideoItem], limit: usize) -> Option<Vec<(usize, usize)>> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| items[i].print.duration_ms);
    let mut pairs = vec![];
    for (oi, &a) in order.iter().enumerate() {
        let da = items[a].print.duration_ms;
        for &b in &order[oi + 1..] {
            if !lengths_compatible(da, items[b].print.duration_ms) {
                break;
            }
            if pairs.len() >= limit {
                return None;
            }
            pairs.push((a, b));
        }
    }
    Some(pairs)
}

/// Candidate pairs for a big library: videos that share a 16-bit part of a frame's summary at the same frame position.
fn bucket_pairs(items: &[VideoItem], cancel: &CancelToken) -> Result<Vec<(usize, usize)>> {
    let mut seen: HashSet<u64> = HashSet::new();
    let mut pairs = vec![];
    for frame in 0..FRAMES {
        for part in 0..4 {
            cancel.check()?;
            let mut buckets: HashMap<u16, Vec<usize>> = HashMap::new();
            for (i, it) in items.iter().enumerate() {
                if frame < it.print.frame_count() && !is_flat(it.print.frame(frame)) {
                    buckets.entry((it.print.key(frame) >> (16 * part)) as u16).or_default().push(i);
                }
            }
            for (_, b) in buckets {
                for chunk in b.chunks(BUCKET_CAP) {
                    for x in 0..chunk.len() {
                        for y in x + 1..chunk.len() {
                            let (a, c) = (chunk[x], chunk[y]);
                            if lengths_compatible(items[a].print.duration_ms, items[c].print.duration_ms) && seen.insert((a.min(c) as u64) << 32 | a.max(c) as u64) {
                                pairs.push((a, c));
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(pairs)
}

/// Groups of videos that are the same video (at least `min_percent` of their informative frames look the same).
pub fn find_groups(items: &[VideoItem], min_percent: u8, cancel: &CancelToken) -> Result<Vec<VideoGroup>> {
    find_groups_limit(items, min_percent, cancel, ALL_PAIRS_LIMIT)
}

fn find_groups_limit(items: &[VideoItem], min_percent: u8, cancel: &CancelToken, all_pairs_limit: usize) -> Result<Vec<VideoGroup>> {
    let n = items.len();
    cancel.check()?;
    let pairs = match length_pairs(items, all_pairs_limit) {
        Some(p) => p,
        None => bucket_pairs(items, cancel)?,
    };
    use rayon::prelude::*;
    let results: Vec<Option<(usize, usize, u8)>> = pairs
        .par_iter()
        .map(|&(a, b)| {
            if cancel.is_cancelled() {
                return None;
            }
            let p = similarity_percent(&items[a].print, &items[b].print);
            (p >= min_percent).then_some((a, b, p))
        })
        .collect();
    cancel.check()?;
    let mut dsu = Dsu::new(n);
    let mut edges = vec![];
    for (a, b, p) in results.into_iter().flatten() {
        dsu.union(a, b);
        edges.push((a, p));
    }
    let mut comps: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = dsu.find(i);
        comps.entry(r).or_default().push(i);
    }
    let mut weakest: HashMap<usize, u8> = HashMap::new();
    for (a, p) in edges {
        let r = dsu.find(a);
        let w = weakest.entry(r).or_insert(100);
        *w = (*w).min(p);
    }
    let mut out: Vec<VideoGroup> = comps
        .into_iter()
        .filter(|(_, m)| m.len() > 1)
        .map(|(r, mut m)| {
            m.sort_unstable();
            VideoGroup { members: m, min_percent: weakest.get(&r).copied().unwrap_or(100) }
        })
        .collect();
    out.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then_with(|| a.members[0].cmp(&b.members[0])));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rnd(seed: u64) -> impl FnMut() -> u64 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        }
    }

    /// A video of `FRAMES` random-looking pictures (every frame different).
    fn video(seed: u64, ms: u32) -> VideoPrint {
        let mut r = rnd(seed);
        VideoPrint { duration_ms: ms, frames: (0..FRAMES * CELLS).map(|_| (r() % 200 + 20) as u8).collect() }
    }

    /// A video that shows the same picture all the time, plus a different small detail per video.
    fn static_video(seed: u64, detail: u8, ms: u32) -> VideoPrint {
        let mut r = rnd(seed);
        let base: Vec<u8> = (0..CELLS).map(|_| (r() % 200 + 20) as u8).collect();
        let mut frames = vec![];
        for _ in 0..FRAMES {
            let mut f = base.clone();
            for v in f.iter_mut().take(24) {
                *v = v.saturating_add(detail);
            }
            frames.extend(f);
        }
        VideoPrint { duration_ms: ms, frames }
    }

    /// The same video after a re-encode: every thumbnail gets some noise, a different brightness and a little contrast change.
    fn reencoded(v: &VideoPrint, seed: u64, noise: u64) -> VideoPrint {
        let mut r = rnd(seed);
        let mut f = v.clone();
        for g in f.frames.chunks_exact_mut(CELLS) {
            if is_flat(g) {
                continue;
            }
            for p in g.iter_mut() {
                let n = (r() % (2 * noise + 1)) as i32 - noise as i32;
                *p = ((*p as f32 * 0.9 + 12.0) as i32 + n).clamp(1, 255) as u8;
            }
        }
        f.duration_ms += 40;
        f
    }

    #[test]
    fn re_encodes_match_and_other_videos_do_not() {
        let a = video(1, 60_000);
        assert_eq!(similarity_percent(&a, &a), 100);
        assert_eq!(similarity_percent(&a, &reencoded(&a, 9, 6)), 100);
        let b = video(2, 60_000);
        assert!(similarity_percent(&a, &b) <= 10, "{}", similarity_percent(&a, &b));
    }

    #[test]
    fn flat_frames_carry_no_weight_and_too_few_informative_frames_never_match() {
        let mut a = video(3, 30_000);
        let mut b = video(4, 30_000);
        a.frames[..6 * CELLS].fill(0);
        b.frames[..6 * CELLS].fill(0);
        // six identical flat frames on both sides must not make two different videos look alike
        assert!(similarity_percent(&a, &b) < 50);
        a.frames.fill(0);
        b.frames.fill(0);
        assert_eq!(similarity_percent(&a, &b), 0, "all-black videos are not 'the same'");
        let mut c = video(5, 30_000);
        let mut d = c.clone();
        c.frames[..8 * CELLS].fill(0);
        d.frames[..8 * CELLS].fill(0);
        assert_eq!(similarity_percent(&c, &d), 0, "four informative frames are too few");
    }

    #[test]
    fn videos_that_hardly_change_are_judged_strictly() {
        // the same room recorded twice with a different small detail: not the same video
        let a = static_video(1, 0, 60_000);
        let b = static_video(1, 60, 60_000);
        assert!(a.is_static() && b.is_static());
        assert!(similarity_percent(&a, &b) < 50, "{}", similarity_percent(&a, &b));
        // while a re-encode of one of them still matches
        assert_eq!(similarity_percent(&a, &reencoded(&a, 4, 1)), 100);
        assert!(!video(3, 1000).is_static());
    }

    /// A fixed room (a textured background) with a person (a bright blob) who is somewhere else at every sample: `moments` picks
    /// where. Two recordings of the room look alike in every frame; only the person's movements tell them apart.
    fn talking_head(moments: u64, ms: u32) -> VideoPrint {
        let mut room = rnd(77);
        let background: Vec<u8> = (0..CELLS).map(|_| (room() % 120 + 60) as u8).collect();
        let mut place = rnd(moments);
        let mut frames = vec![];
        for _ in 0..FRAMES {
            let mut f = background.clone();
            let (cx, cy) = (4 + (place() % 8) as usize, 4 + (place() % 8) as usize);
            for y in cy - 1..cy + 2 {
                for x in cx - 1..cx + 2 {
                    f[y * SIDE + x] = f[y * SIDE + x].saturating_add(25);
                }
            }
            frames.extend(f);
        }
        VideoPrint { duration_ms: ms, frames }
    }

    #[test]
    fn two_moments_of_one_scene_are_not_the_same_video() {
        let a = talking_head(1, 30_000);
        let b = talking_head(2, 30_000);
        // the pictures alone would say "the same": every frame correlates highly
        let alike = frame_correlations(&a, &b).iter().filter(|&&c| c >= FRAME_NCC).count();
        assert!(alike >= FRAMES * 3 / 4, "the test scene must look alike frame by frame ({alike} of {FRAMES})");
        assert_eq!(similarity_percent(&a, &b), 0, "different moments of one scene");
        // while a re-encode of one recording moves the same way and matches
        assert_eq!(similarity_percent(&a, &reencoded(&a, 3, 4)), 100);
        let (m, ma, mb) = motion_match(&a, &b);
        assert!(m < MOTION_CORR && ma >= MOTION_MIN && mb >= MOTION_MIN, "{m} {ma} {mb}");
    }

    #[test]
    fn a_still_picture_with_another_length_is_another_video() {
        // the same cover picture for two songs: a still video of 3:10 and one of 3:12, and a copy of the first
        let a = static_video(9, 0, 190_000);
        let longer = VideoPrint { duration_ms: 192_500, ..a.clone() };
        assert!(lengths_compatible(a.duration_ms, longer.duration_ms));
        assert_eq!(similarity_percent(&a, &longer), 0);
        assert_eq!(similarity_percent(&a, &reencoded(&a, 2, 1)), 100);
    }

    #[test]
    fn groups_need_compatible_lengths() {
        let a = video(10, 120_000);
        let items = vec![
            VideoItem { id: 1, print: a.clone() },
            VideoItem { id: 2, print: reencoded(&a, 3, 3) },
            VideoItem { id: 3, print: VideoPrint { duration_ms: 180_000, ..a.clone() } },
            VideoItem { id: 4, print: video(11, 120_000) },
        ];
        let g = find_groups(&items, 75, &CancelToken::new()).unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, vec![0, 1]);
        assert!(lengths_compatible(100_000, 101_900) && !lengths_compatible(100_000, 103_000));
        assert!(lengths_compatible(4_000, 5_400) && !lengths_compatible(4_000, 5_600));
    }

    #[test]
    fn the_bucket_path_for_huge_libraries_finds_the_same_groups() {
        let mut items = vec![];
        for k in 0..40u64 {
            let v = video(100 + k, 60_000 + (k as u32 % 3) * 200);
            items.push(VideoItem { id: items.len() as i64, print: reencoded(&v, k + 7, 4) });
            items.push(VideoItem { id: items.len() as i64, print: v });
        }
        let sets = |g: &[VideoGroup]| -> Vec<Vec<usize>> { g.iter().map(|g| g.members.clone()).collect() };
        let all = find_groups_limit(&items, 75, &CancelToken::new(), usize::MAX).unwrap();
        let bucket = find_groups_limit(&items, 75, &CancelToken::new(), 0).unwrap();
        assert_eq!(sets(&all).len(), 40);
        assert_eq!(sets(&all), sets(&bucket));
    }

    #[test]
    fn ffmpeg_header_text_is_understood() {
        let t = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'brag.mp4':\n  Duration: 00:01:22.50, start: 0.000000, bitrate: 697 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 492 kb/s, 29.97 fps, 30 tbr, 15360 tbn (default)\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo, fltp, 195 kb/s (default)\n";
        let i = parse_info(t);
        assert_eq!(i.seconds, Some(82.5));
        assert_eq!((i.width, i.height), (Some(1920), Some(1080)));
        assert_eq!(i.codec.as_deref(), Some("h264"));
        assert_eq!(i.fps, Some(29.97));
        assert_eq!(i.describe(), "1:23 · 1920 x 1080 · h264 · 30 fps");
        assert_eq!(parse_info("nothing here").codec, None);
    }
}

/// Correlation of every pair of sampled frames (0 where a frame is flat); for diagnostics and calibration.
pub fn frame_correlations(a: &VideoPrint, b: &VideoPrint) -> Vec<f32> {
    (0..a.frame_count().min(b.frame_count())).map(|i| if is_flat(a.frame(i)) || is_flat(b.frame(i)) { 0.0 } else { ncc(a.frame(i), b.frame(i)) }).collect()
}

/// Standard deviation of every sampled frame's thumbnail (0 where it is flat); for diagnostics and calibration.
pub fn frame_contrast(a: &VideoPrint) -> Vec<f32> {
    (0..a.frame_count()).map(|i| std_dev(a.frame(i)) as f32).collect()
}

/// What moves in a video: every informative frame minus the average of the frames that are informative in both videos.
/// Returns (correlation of the two motion patterns, motion of a, motion of b); motion is the standard deviation of the pattern in grey
/// levels (0 = nothing moves). Copies of one video move the same way; two moments of one scene do not.
pub fn motion_match(a: &VideoPrint, b: &VideoPrint) -> (f32, f32, f32) {
    let n = a.frame_count().min(b.frame_count());
    let both: Vec<usize> = (0..n).filter(|&i| !is_flat(a.frame(i)) && !is_flat(b.frame(i))).collect();
    if both.len() < MIN_INFORMATIVE {
        return (0.0, 0.0, 0.0);
    }
    let residual = |v: &VideoPrint| -> Vec<f32> {
        let mut mean = vec![0f32; CELLS];
        for &i in &both {
            for (m, &x) in mean.iter_mut().zip(v.frame(i)) {
                *m += x as f32;
            }
        }
        for m in mean.iter_mut() {
            *m /= both.len() as f32;
        }
        let mut r = Vec::with_capacity(both.len() * CELLS);
        for &i in &both {
            // each frame is normalised first, so a brighter or contrastier copy moves the same way
            let f = v.frame(i);
            let mf = f.iter().map(|&x| x as f32).sum::<f32>() / CELLS as f32;
            let mm = mean.iter().sum::<f32>() / CELLS as f32;
            for (k, &x) in f.iter().enumerate() {
                r.push((x as f32 - mf) - (mean[k] - mm));
            }
        }
        r
    };
    let (ra, rb) = (residual(a), residual(b));
    let sd = |r: &[f32]| (r.iter().map(|x| x * x).sum::<f32>() / r.len() as f32).sqrt();
    let (sa, sb) = (sd(&ra), sd(&rb));
    if sa < 1e-3 || sb < 1e-3 {
        return (0.0, sa, sb);
    }
    let dot: f32 = ra.iter().zip(&rb).map(|(x, y)| x * y).sum::<f32>() / ra.len() as f32;
    (dot / (sa * sb), sa, sb)
}
