use dupelens_core::kinds::{self, Category};
use dupelens_core::{default_excluded, VideoSimilarityConfig, AudioSimilarityConfig, DocSimilarityConfig, ScanConfig, SimilarityConfig};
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
    /// Also group documents that have (almost) the same words.
    pub docs_similar_on: bool,
    /// 0 very close (90%+), 1 close (75%+), 2 loose (55%+)
    pub docs_strictness: i32,
    /// Also group tracks that are the same recording.
    pub audio_similar_on: bool,
    /// 0 very close (90%+), 1 close (75%+), 2 loose (50%+)
    pub audio_strictness: i32,
    /// Also group videos that are the same video (needs FFmpeg).
    pub video_similar_on: bool,
    /// 0 very close (90%+), 1 close (75%+), 2 loose (60%+)
    pub video_strictness: i32,
    /// Keep the results when DupeLens is closed and show them again at the next start (off: every start is clean).
    pub remember_results: bool,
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
            docs_similar_on: false,
            docs_strictness: 1,
            audio_similar_on: false,
            audio_strictness: 1,
            video_similar_on: false,
            video_strictness: 1,
            remember_results: false,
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
    /// "Start fresh": the folders to scan and the choices on the Scan page go back to their defaults. Protected folders, excluded
    /// folders and the options on the Settings page stay as they are.
    pub fn reset_scan_choices(&mut self) {
        let d = AppSettings::default();
        self.folders = d.folders;
        self.shallow = d.shallow;
        self.skip = d.skip;
        self.kind_pictures = d.kind_pictures;
        self.kind_videos = d.kind_videos;
        self.kind_audio = d.kind_audio;
        self.kind_documents = d.kind_documents;
        self.kind_archives = d.kind_archives;
        self.kind_other = d.kind_other;
        self.min_size_mode = d.min_size_mode;
        self.similar_on = d.similar_on;
        self.docs_similar_on = d.docs_similar_on;
        self.docs_strictness = d.docs_strictness;
        self.audio_similar_on = d.audio_similar_on;
        self.audio_strictness = d.audio_strictness;
        self.video_similar_on = d.video_similar_on;
        self.video_strictness = d.video_strictness;
        self.strictness = d.strictness;
        self.full_verify = d.full_verify;
    }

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
            doc_similarity: self.docs_similar_on.then(|| DocSimilarityConfig { min_percent: match self.docs_strictness { 0 => 90, 2 => 55, _ => 75 } }),
            audio_similarity: self.audio_similar_on.then(|| AudioSimilarityConfig { min_percent: match self.audio_strictness { 0 => 90, 2 => 50, _ => 75 } }),
            video_similarity: (self.video_similar_on && dupelens_core::video::ffmpeg().is_some()).then(|| VideoSimilarityConfig { min_percent: match self.video_strictness { 0 => 90, 2 => 60, _ => 75 } }),
            ffmpeg: dupelens_core::video::ffmpeg().map(|p| p.to_path_buf()),
            text_helper: std::env::current_exe().ok(),
            similarity: self.similar_on.then(|| SimilarityConfig { threshold: self.strictness, rotation_invariant: true }),
            ..Default::default()
        }
    }
}
