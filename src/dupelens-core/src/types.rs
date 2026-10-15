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
            Phase::Match => "Finding similar pictures",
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
