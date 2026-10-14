use dupelens_core::{default_excluded, default_extensions, ScanConfig, SimilarityConfig};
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
    pub extensions: Vec<String>,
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
            excluded: default_excluded().iter().map(|p| p.to_string_lossy().to_string()).collect(),
            extensions: default_extensions(),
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
        ScanConfig {
            roots: self.folders.iter().map(PathBuf::from).collect(),
            shallow_roots: self.shallow.iter().map(PathBuf::from).collect(),
            excluded: self.excluded.iter().chain(&self.skip).map(PathBuf::from).collect(),
            extensions: self.extensions.clone(),
            follow_links: self.follow_links,
            io_threads: io,
            verify_bytes: self.verify_bytes,
            full_verify: self.full_verify,
            similarity: self.similar_on.then(|| SimilarityConfig { threshold: self.strictness, rotation_invariant: true }),
            ..Default::default()
        }
    }
}
