use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Cooperative cancellation shared by every stage.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> crate::Result<()> {
        if self.is_cancelled() { Err(crate::Error::Cancelled) } else { Ok(()) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Enumerate,
    Reconcile,
    Identify,
    PartialHash,
    FullHash,
    Verify,
    Decode,
    Documents,
    Audio,
    Video,
    Match,
    Finalize,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Enumerate => "Finding files",
            Phase::Reconcile => "Comparing with the previous scan",
            Phase::Identify => "Checking which files are the same on disk",
            Phase::PartialHash => "Checking file starts and ends",
            Phase::FullHash => "Reading whole files",
            Phase::Verify => "Confirming identical content",
            Phase::Decode => "Analysing pictures",
            Phase::Documents => "Reading document text",
            Phase::Audio => "Listening to audio",
            Phase::Video => "Watching videos",
            Phase::Match => "Finding similar files",
            Phase::Finalize => "Finishing",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Progress {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current: Option<String>,
    pub errors: u64,
}

pub type ProgressFn = Arc<dyn Fn(&Progress) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimilarityConfig {
    /// Maximum Hamming distance (0..=64) between 64-bit difference hashes.
    pub threshold: u32,
    pub rotation_invariant: bool,
}

impl Default for SimilarityConfig {
    fn default() -> Self {
        Self { threshold: 6, rotation_invariant: true }
    }
}

/// How alike two documents must be (share of their text that is the same, in percent) to be grouped.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct DocSimilarityConfig {
    pub min_percent: u8,
}

impl Default for DocSimilarityConfig {
    fn default() -> Self {
        Self { min_percent: 75 }
    }
}

/// How much of the sound two tracks must share (percent of the shorter one) to count as the same recording.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct AudioSimilarityConfig {
    pub min_percent: u8,
}

impl Default for AudioSimilarityConfig {
    fn default() -> Self {
        Self { min_percent: 75 }
    }
}

/// How many of their sampled frames two videos must share (percent) to count as the same video.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct VideoSimilarityConfig {
    pub min_percent: u8,
}

impl Default for VideoSimilarityConfig {
    fn default() -> Self {
        Self { min_percent: 75 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanConfig {
    pub roots: Vec<PathBuf>,
    /// Roots (as listed in `roots`) whose subfolders are not scanned.
    #[serde(default)]
    pub shallow_roots: Vec<PathBuf>,
    pub excluded: Vec<PathBuf>,
    /// Lower-case extensions without the dot that are always scanned.
    pub extensions: Vec<String>,
    /// Also scan files with any other extension (program and system files stay protected, see `kinds`).
    #[serde(default)]
    pub any_type: bool,
    /// Read candidate files in the order they lie on the disk (hard disks only; costs one extra IOCTL per file).
    #[serde(default)]
    pub physical_order: bool,
    /// Also match documents by their words (None = off).
    #[serde(default)]
    pub doc_similarity: Option<DocSimilarityConfig>,
    /// Also match tracks that are the same recording (None = off).
    #[serde(default)]
    pub audio_similarity: Option<AudioSimilarityConfig>,
    /// Also match videos that are the same video (None = off). Needs `ffmpeg`.
    #[serde(default)]
    pub video_similarity: Option<VideoSimilarityConfig>,
    /// FFmpeg program used to look at videos.
    #[serde(default)]
    pub ffmpeg: Option<PathBuf>,
    /// Program that understands `--extract-text <file>`; PDFs are read by it with a time limit. None = read in this process.
    #[serde(default)]
    pub text_helper: Option<PathBuf>,
    /// Folders listed at the same time (1 = one after the other). Network shares are much faster with several.
    #[serde(default = "one")]
    pub walk_threads: usize,
    pub follow_links: bool,
    pub min_size: u64,
    pub io_threads: usize,
    pub cpu_threads: usize,
    /// Byte-compare candidates before calling them exact (default true).
    pub verify_bytes: bool,
    /// Ignore every cached hash and re-read all candidate files.
    pub full_verify: bool,
    pub similarity: Option<SimilarityConfig>,
}

fn one() -> usize {
    1
}

pub fn default_extensions() -> Vec<String> {
    ["jpg", "jpeg", "jpe", "jfif", "png", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

pub fn default_excluded() -> Vec<PathBuf> {
    [r"C:\Program Files", r"C:\Program Files (x86)", r"C:\Windows", "System Volume Information", "$RECYCLE.BIN"]
        .iter()
        .map(PathBuf::from)
        .collect()
}

impl Default for ScanConfig {
    fn default() -> Self {
        Self {
            roots: vec![],
            shallow_roots: vec![],
            excluded: default_excluded(),
            extensions: default_extensions(),
            any_type: false,
            physical_order: false,
            doc_similarity: None,
            audio_similarity: None,
            video_similarity: None,
            ffmpeg: None,
            text_helper: None,
            walk_threads: 1,
            follow_links: false,
            min_size: 1,
            io_threads: 4,
            cpu_threads: std::thread::available_parallelism().map(|n| (n.get() / 2).max(1)).unwrap_or(2),
            verify_bytes: true,
            full_verify: false,
            similarity: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verification {
    /// Every member was compared byte-for-byte against the group leader in this scan.
    ByteIdentical,
    /// Grouped by a full-content hash computed or cached earlier; contents were not re-compared.
    HashOnly,
    /// Proven byte-for-byte identical in an earlier scan and unchanged since (no member's size, time or identity changed, which would
    /// have cleared the proof). Not re-read by this scan; every file is re-read against the kept copy right before it is removed.
    VerifiedEarlier,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GroupFile {
    pub file_id: i64,
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    /// Identifier shared by hard links / repeated paths to the same physical file.
    pub physical: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Hamming distance to the group's reference file (similar groups only).
    pub distance: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExactGroup {
    pub id: u64,
    pub size: u64,
    pub hash_hex: String,
    pub verification: Verification,
    pub files: Vec<GroupFile>,
    /// (distinct physical files - 1) * size. Hard links to one physical file are not double counted.
    pub recoverable_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimilarGroup {
    pub id: u64,
    pub threshold: u32,
    pub max_distance: u32,
    pub files: Vec<GroupFile>,
    /// What the files were matched by.
    #[serde(default)]
    pub basis: SimilarBasis,
    /// Text groups: the weakest match inside the group, in percent.
    #[serde(default)]
    pub text_percent: Option<u8>,
    /// Audio groups: the weakest match inside the group, in percent of the sound.
    #[serde(default)]
    pub audio_percent: Option<u8>,
    /// Video groups: the weakest match inside the group, in percent of the sampled frames.
    #[serde(default)]
    pub video_percent: Option<u8>,
}

/// How a similar group was found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SimilarBasis {
    /// Pictures that look alike.
    #[default]
    Picture,
    /// Documents with (almost) the same words.
    Text,
    /// Tracks that are the same recording.
    Audio,
    /// Videos that are the same video.
    Video,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanStats {
    pub files_seen: u64,
    pub files_added: u64,
    pub files_changed: u64,
    pub files_unchanged: u64,
    pub files_renamed: u64,
    pub files_missing: u64,
    pub cloud_skipped: u64,
    pub hashed_fresh: u64,
    pub hashed_cached: u64,
    pub bytes_read: u64,
    pub unstable: u64,
    pub decode_failed: u64,
    pub unreadable: u64,
    /// Documents whose text was read and fingerprinted.
    pub docs_read: u64,
    /// Documents with too little text to be matched (including scanned pages without a text layer).
    pub docs_short: u64,
    /// Documents of a kind whose text cannot be read (old .doc/.xls/.ppt).
    pub docs_unsupported: u64,
    /// Documents that could not be opened or whose text could not be read.
    pub docs_failed: u64,
    /// Tracks that were decoded and fingerprinted.
    pub audio_read: u64,
    /// Tracks shorter than the minimum length.
    pub audio_short: u64,
    /// Tracks in a format that cannot be decoded (WMA, APE, Opus...).
    pub audio_unsupported: u64,
    /// Tracks that could not be read.
    pub audio_failed: u64,
    /// Exact groups that were proven identical in an earlier scan and did not have to be read again.
    pub groups_proven_earlier: u64,
    /// Videos that were fingerprinted.
    pub video_read: u64,
    /// Videos shorter than the minimum length.
    pub video_short: u64,
    /// Videos that could not be read.
    pub video_failed: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanIssue {
    pub path: PathBuf,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScanOutcome {
    pub scan_generation: i64,
    pub cancelled: bool,
    pub stats: ScanStats,
    pub issues: Vec<ScanIssue>,
    pub exact_groups: Vec<ExactGroup>,
    pub similar_groups: Vec<SimilarGroup>,
}

pub fn is_image_ext(path: &std::path::Path, exts: &[String]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            exts.iter().any(|x| *x == e)
        })
        .unwrap_or(false)
}
