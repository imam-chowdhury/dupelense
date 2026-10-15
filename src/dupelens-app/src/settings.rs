use dupelens_core::kinds::{self, Category};
use dupelens_core::{default_excluded, ScanConfig, SimilarityConfig};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub folders: Vec<String>,
    /// Chosen folders whose subfolders are not scanned.
    pub shallow: Vec<String>,
    /// Folders inside chosen folders that the user unticked on the Scan page.
    pub skip: Vec<String>,
    pub excluded: Vec<String>,
    /// Folders whose files are never removed ("keep the copies here"); duplicates elsewhere can be.
    pub protected: Vec<String>,
    /// Kinds of files to look at (see `dupelens_core::kinds`).
    pub kind_pictures: bool,
    pub kind_videos: bool,
    pub kind_audio: bool,
    pub kind_documents: bool,
    pub kind_archives: bool,
    /// Every other file type (programs and system files stay protected).
    pub kind_other: bool,
    /// Extra extensions to scan on top of the kinds above (lower case, no dot).
    pub extra_types: Vec<String>,
    /// 0 no minimum, 1 ignore files under 10 KB, 2 under 100 KB, 3 under 1 MB
    pub min_size_mode: i32,
    pub similar_on: bool,
    pub strictness: u32,
    pub full_verify: bool,
    pub follow_links: bool,
    pub verify_bytes: bool,
    /// 0 automatic, 1 one file at a time, 2 up to 4, 3 up to 8
    pub io_mode: i32,
    pub rule_index: i32,
    pub last_move_dest: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            folders: vec![],
            shallow: vec![],
            skip: vec![],
            protected: vec![],
            excluded: default_excluded().iter().map(|p| p.to_string_lossy().to_string()).collect(),
            kind_pictures: true,
            kind_videos: true,
            kind_audio: true,
            kind_documents: true,
            kind_archives: true,
            kind_other: false,
            extra_types: vec![],
            min_size_mode: 0,
            similar_on: false,
            strictness: 6,
            full_verify: false,
            follow_links: false,
            verify_bytes: true,
            io_mode: 0,
            rule_index: 0,
            last_move_dest: String::new(),
        }
    }
}

impl AppSettings {
    pub fn to_config(&self, auto_io: usize) -> ScanConfig {
        let io = match self.io_mode {
            1 => 1,
            2 => 4,
            3 => 8,
            _ => auto_io,
        };
        let mut chosen = vec![];
        for (on, c) in [
            (self.kind_pictures, Category::Picture),
            (self.kind_videos, Category::Video),
            (self.kind_audio, Category::Audio),
            (self.kind_documents, Category::Document),
            (self.kind_archives, Category::Archive),
        ] {
            if on {
                chosen.push(c);
            }
        }
        let mut extensions = kinds::extensions_for(&chosen);
        extensions.extend(self.extra_types.iter().cloned());
        let min_size = match self.min_size_mode {
            1 => 10 * 1024,
            2 => 100 * 1024,
            3 => 1024 * 1024,
            _ => 1,
        };
        ScanConfig {
            roots: self.folders.iter().map(PathBuf::from).collect(),
            shallow_roots: self.shallow.iter().map(PathBuf::from).collect(),
            excluded: self.excluded.iter().chain(&self.skip).map(PathBuf::from).collect(),
            extensions,
            any_type: self.kind_other,
            min_size,
            follow_links: self.follow_links,
            io_threads: io,
            verify_bytes: self.verify_bytes,
            full_verify: self.full_verify,
            similarity: self.similar_on.then(|| SimilarityConfig { threshold: self.strictness, rotation_invariant: true }),
            ..Default::default()
        }
    }
}
