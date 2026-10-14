//! Recursive folder enumeration with exclusions, overlap pruning and link policy.

use crate::identity::{self, ATTR_DIRECTORY, ATTR_REPARSE_POINT};
use crate::{is_image_ext, CancelToken, Result, ScanConfig, ScanIssue};
use std::collections::HashSet;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct WalkedFile {
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
}

#[derive(Default)]
pub struct WalkSummary {
    pub files: u64,
    pub cloud_skipped: u64,
    pub skipped_links: u64,
    pub excluded_dirs: u64,
    pub roots_used: Vec<PathBuf>,
    pub roots_pruned: Vec<PathBuf>,
    pub scope: Option<Scope>,
}

fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => p,
    }
}

pub fn is_under(child_key: &str, parent_key: &str) -> bool {
    child_key == parent_key
        || (child_key.starts_with(parent_key)
            && (parent_key.ends_with('\\') || child_key[parent_key.len()..].starts_with('\\')))
}

/// A scan root after normalisation. `recursive == false` means only the folder's own files are scanned.
#[derive(Clone, Debug)]
pub struct Root {
    pub path: PathBuf,
    pub recursive: bool,
}

/// Canonicalise roots, drop duplicates and roots nested inside another selected root.
/// Returns (kept, pruned).
pub fn normalize_roots(roots: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (kept, pruned) = normalize_scan_roots(roots, &[]);
    (kept.into_iter().map(|r| r.path).collect(), pruned)
}

/// Like [`normalize_roots`], but roots listed in `shallow` (matched as typed) do not include their subfolders.
/// A root is pruned only when a kept root that includes subfolders already covers it; a folder chosen both ways
/// includes subfolders.
pub fn normalize_scan_roots(roots: &[PathBuf], shallow: &[PathBuf]) -> (Vec<Root>, Vec<PathBuf>) {
    let shallow_keys: HashSet<String> = shallow.iter().map(|p| identity::path_key(p)).collect();
    let mut canon: Vec<(String, PathBuf, bool)> = vec![];
    for r in roots {
        let recursive = !shallow_keys.contains(&identity::path_key(r));
        let Ok(c) = fs::canonicalize(r) else { continue };
        let c = strip_verbatim(c);
        let k = identity::path_key(&c);
        match canon.iter_mut().find(|(kk, _, _)| *kk == k) {
            Some(e) => e.2 |= recursive,
            None => canon.push((k, c, recursive)),
        }
    }
    canon.sort_by_key(|(k, _, _)| k.len());
    let mut kept: Vec<(String, Root)> = vec![];
    let mut pruned = vec![];
    for (k, p, recursive) in canon {
        if kept.iter().any(|(kk, r)| r.recursive && is_under(&k, kk)) {
            pruned.push(p);
        } else {
            kept.push((k, Root { path: p, recursive }));
        }
    }
    (kept.into_iter().map(|(_, r)| r).collect(), pruned)
}

/// Folder exclusions: absolute paths (the folder and everything below it) and bare folder names (anywhere).
pub struct Excluder {
    full_keys: Vec<String>,
    names: Vec<String>,
}

impl Excluder {
    pub fn new(excluded: &[PathBuf]) -> Self {
        let mut full_keys = vec![];
        let mut names = vec![];
        for e in excluded {
            if e.is_absolute() {
                full_keys.push(identity::path_key(e));
                // Roots are walked in canonical form (a network share or mapped drive becomes \\?\UNC\...), so the
                // canonical spelling of an exclusion must match too.
                if let Ok(c) = fs::canonicalize(e) {
                    let k = identity::path_key(&strip_verbatim(c));
                    if !full_keys.contains(&k) {
                        full_keys.push(k);
                    }
                }
            } else {
                names.push(e.to_string_lossy().to_lowercase());
            }
        }
        Self { full_keys, names }
    }
    pub fn is_excluded(&self, dir: &Path, key: &str) -> bool {
        // DupeLens's own holding area is never scanned (its files are removed duplicates, kept for restore).
        if dir.file_name().map(|n| n == crate::holding::HOLDING_DIR).unwrap_or(false) {
            return true;
        }
        if self.full_keys.iter().any(|k| is_under(key, k)) {
            return true;
        }
        dir.file_name().map(|n| self.names.contains(&n.to_string_lossy().to_lowercase())).unwrap_or(false)
    }
    pub fn excludes(&self, dir: &Path) -> bool {
        self.is_excluded(dir, &identity::path_key(dir))
    }
}

/// What a scan covers. Used after the walk so files that were only left out (skipped folder, subfolders turned
/// off) are not mistaken for files that disappeared.
pub struct Scope {
    roots: Vec<(String, bool)>,
    excl: Excluder,
}

impl Scope {
    pub fn new(roots: &[Root], excluded: &[PathBuf]) -> Self {
        Self { roots: roots.iter().map(|r| (identity::path_key(&r.path), r.recursive)).collect(), excl: Excluder::new(excluded) }
    }
    /// Would a scan with this scope look at `file`?
    pub fn contains_file(&self, file: &Path) -> bool {
        let fk = identity::path_key(file);
        let Some(parent) = file.parent() else { return false };
        let Some((rk, recursive)) = self.roots.iter().filter(|(k, _)| fk != *k && is_under(&fk, k)).max_by_key(|(k, _)| k.len()) else {
            return false;
        };
        if !recursive && identity::path_key(parent) != *rk {
            return false;
        }
        let mut d = Some(parent);
        while let Some(dir) = d {
            let k = identity::path_key(dir);
            if self.excl.is_excluded(dir, &k) {
                return false;
            }
            if k == *rk {
                break;
            }
            d = dir.parent();
        }
        true
    }
}

pub fn walk(
    cfg: &ScanConfig,
    cancel: &CancelToken,
    mut on_file: impl FnMut(WalkedFile) -> Result<()>,
    mut on_issue: impl FnMut(ScanIssue),
    mut on_tick: impl FnMut(u64, &Path),
) -> Result<WalkSummary> {
    let (roots, pruned) = normalize_scan_roots(&cfg.roots, &cfg.shallow_roots);
    let mut sum = WalkSummary {
        roots_used: roots.iter().map(|r| r.path.clone()).collect(),
        roots_pruned: pruned,
        scope: Some(Scope::new(&roots, &cfg.excluded)),
        ..Default::default()
    };
    let excl = Excluder::new(&cfg.excluded);
    let mut visited_dirs: HashSet<String> = HashSet::new();

    for root in roots {
        // (folder, scan its subfolders?)
        let mut stack = vec![(root.path, root.recursive)];
        while let Some((dir, descend)) = stack.pop() {
            cancel.check()?;
            let key = identity::path_key(&dir);
            if excl.is_excluded(&dir, &key) {
                sum.excluded_dirs += 1;
                continue;
            }
            if cfg.follow_links {
                let canon = fs::canonicalize(&dir).map(|p| identity::path_key(&p)).unwrap_or(key);
                if !visited_dirs.insert(canon) {
                    continue;
                }
            }
            let rd = match fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) => {
                    on_issue(ScanIssue { path: dir.clone(), message: format!("Cannot open folder: {e}") });
                    continue;
                }
            };
            for entry in rd {
                let entry = match entry {
                    Ok(e) => e,
                    Err(e) => {
                        on_issue(ScanIssue { path: dir.clone(), message: format!("Cannot read folder entry: {e}") });
                        continue;
                    }
                };
                let path = entry.path();
                let ft = match entry.file_type() {
                    Ok(ft) => ft,
                    Err(e) => {
                        on_issue(ScanIssue { path, message: format!("Cannot read type: {e}") });
                        continue;
                    }
                };
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(e) => {
                        on_issue(ScanIssue { path, message: format!("Cannot read details: {e}") });
                        continue;
                    }
                };
                let attrs = meta.file_attributes();
                let is_link = ft.is_symlink() || (attrs & ATTR_REPARSE_POINT != 0 && attrs & ATTR_DIRECTORY != 0);
                if is_link && !cfg.follow_links {
                    sum.skipped_links += 1;
                    continue;
                }
                let is_dir = if is_link { fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) } else { ft.is_dir() };
                if is_dir {
                    if descend {
                        stack.push((path, true));
                    }
                    continue;
                }
                if !is_image_ext(&path, &cfg.extensions) {
                    continue;
                }
                if identity::is_cloud_placeholder(attrs) {
                    sum.cloud_skipped += 1;
                    continue;
                }
                let md = if is_link { fs::metadata(&path).unwrap_or(meta) } else { meta };
                if md.len() < cfg.min_size {
                    continue;
                }
                sum.files += 1;
                if sum.files % 256 == 0 {
                    cancel.check()?;
                    on_tick(sum.files, &dir);
                }
                on_file(WalkedFile { path, size: md.len(), mtime_ns: identity::filetime_to_unix_ns(md.last_write_time()) })?;
            }
        }
    }
    on_tick(sum.files, Path::new(""));
    Ok(sum)
}
