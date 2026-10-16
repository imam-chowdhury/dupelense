//! File kinds. Every scanned file belongs to one kind (decided by its extension). The kind chooses what the program
//! offers for the file (pictures also get thumbnails and look-alike matching; everything else is matched by exact
//! content), and which files an "everything else" scan may touch.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Category {
    Other = 0,
    Picture = 1,
    Video = 2,
    Audio = 3,
    Document = 4,
    Archive = 5,
}

pub const PICTURE_EXT: &[&str] = &["jpg", "jpeg", "jpe", "jfif", "png", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif", "hif", "avif"];
pub const VIDEO_EXT: &[&str] = &[
    "mp4", "m4v", "mov", "avi", "mkv", "wmv", "flv", "webm", "mpg", "mpeg", "mpe", "mts", "m2ts", "3gp", "3g2", "vob", "ogv", "divx", "asf", "rm", "rmvb",
];
pub const AUDIO_EXT: &[&str] = &[
    "mp3", "wav", "flac", "aac", "m4a", "ogg", "oga", "opus", "wma", "aiff", "aif", "ape", "alac", "mid", "midi", "amr", "mka", "dsf",
];
pub const DOCUMENT_EXT: &[&str] = &[
    "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf", "txt", "md", "csv", "epub", "mobi", "azw3", "djvu", "xps", "pages", "numbers",
    "key", "tex",
];
pub const ARCHIVE_EXT: &[&str] = &["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "iso", "cab", "dmg", "img"];

/// Programs and system files. "Everything else" scans never include these (removing one copy of a library or a
/// program file can break the software that uses it), unless the user lists the extension explicitly.
pub const PROTECTED_EXT: &[&str] = &[
    "exe", "dll", "sys", "msi", "msp", "msu", "lnk", "drv", "ocx", "cpl", "scr", "bat", "cmd", "ps1", "vbs", "vbe", "js", "jse", "wsf", "reg", "com", "inf", "cat",
    "mui", "manifest", "ini", "dat", "db", "sqlite", "lock", "pyc", "class", "jar", "so", "o", "obj", "lib", "pdb", "tmp", "bak",
];

/// Folders an "everything else" scan does not enter below the folders the user chose: version-control data, package
/// folders and per-user program data, where identical files are shared on purpose and removing one copy breaks things.
pub const RISKY_DIR_NAMES: &[&str] = &[".git", ".svn", ".hg", "node_modules", "appdata", "$recycle.bin", "system volume information", "windows.old"];

impl Category {
    pub const ALL: [Category; 6] = [Category::Picture, Category::Video, Category::Audio, Category::Document, Category::Archive, Category::Other];

    pub fn from_u8(v: u8) -> Category {
        match v {
            1 => Category::Picture,
            2 => Category::Video,
            3 => Category::Audio,
            4 => Category::Document,
            5 => Category::Archive,
            _ => Category::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Picture => "Picture",
            Category::Video => "Video",
            Category::Audio => "Audio",
            Category::Document => "Document",
            Category::Archive => "Archive",
            Category::Other => "File",
        }
    }

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Category::Picture => PICTURE_EXT,
            Category::Video => VIDEO_EXT,
            Category::Audio => AUDIO_EXT,
            Category::Document => DOCUMENT_EXT,
            Category::Archive => ARCHIVE_EXT,
            Category::Other => &[],
        }
    }

    /// Does the program show a picture preview for this kind? (Videos: a frame, when FFmpeg is installed.)
    pub fn has_preview(self) -> bool {
        self == Category::Picture || (self == Category::Video && crate::video::ffmpeg().is_some())
    }
}

/// Lower-case extension without the dot ("" when there is none).
pub fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default()
}

pub fn category_of_ext(ext: &str) -> Category {
    for c in [Category::Picture, Category::Video, Category::Audio, Category::Document, Category::Archive] {
        if c.extensions().contains(&ext) {
            return c;
        }
    }
    Category::Other
}

pub fn category_of(path: &Path) -> Category {
    category_of_ext(&ext_of(path))
}

pub fn is_protected_ext(ext: &str) -> bool {
    PROTECTED_EXT.contains(&ext)
}

pub fn is_risky_dir(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    RISKY_DIR_NAMES.contains(&n.as_str())
}

/// Extensions of the chosen kinds (never includes the catch-all "other").
pub fn extensions_for(kinds: &[Category]) -> Vec<String> {
    kinds.iter().flat_map(|c| c.extensions().iter().map(|e| e.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension() {
        assert_eq!(category_of(Path::new(r"D:\a\Holiday.MP4")), Category::Video);
        assert_eq!(category_of(Path::new("song.FLAC")), Category::Audio);
        assert_eq!(category_of(Path::new("report.pdf")), Category::Document);
        assert_eq!(category_of(Path::new("IMG_1.JPG")), Category::Picture);
        assert_eq!(category_of(Path::new("backup.7z")), Category::Archive);
        assert_eq!(category_of(Path::new("noextension")), Category::Other);
        assert_eq!(category_of(Path::new("x.unknownthing")), Category::Other);
        // no extension is claimed by two kinds
        let mut all: Vec<&str> = Category::ALL.iter().flat_map(|c| c.extensions().iter().copied()).collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
        // no protected extension is also a user-facing kind
        assert!(all.iter().all(|e| !is_protected_ext(e)));
    }

    #[test]
    fn protected_and_risky() {
        assert!(is_protected_ext("dll") && is_protected_ext("exe"));
        assert!(!is_protected_ext("mp4"));
        assert!(is_risky_dir("node_modules") && is_risky_dir(".GIT") && is_risky_dir("AppData"));
        assert!(!is_risky_dir("Photos"));
    }

    #[test]
    fn round_trip_u8() {
        for c in Category::ALL {
            assert_eq!(Category::from_u8(c as u8), c);
        }
        assert_eq!(Category::from_u8(200), Category::Other);
    }
}
