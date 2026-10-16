//! Recursive folder enumeration with exclusions, overlap pruning and link policy.

use crate::identity::{self, ATTR_DIRECTORY, ATTR_REPARSE_POINT};
use crate::{kinds, CancelToken, Result, ScanConfig, ScanIssue};
use std::collections::HashSet;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct WalkedFile {
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    /// `kinds::Category` as a number.
    pub kind: u8,
    /// Physical identity from the folder listing (local NTFS only), so that the file need not be opened to learn it.
    pub file_key: Option<String>,
}

const ATTR_SYSTEM: u32 = 0x4;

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

/// Folders whose files must never be removed ("keep the copies here"). Matches by folder path, in the spelling the user typed and in
/// the canonical spelling that scans store (a network drive letter and its `\\?\UNC\...` form are the same place).
#[derive(Clone, Debug, Default)]
pub struct ProtectedFolders {
    keys: Vec<String>,
}

impl ProtectedFolders {
    pub fn new(paths: &[PathBuf]) -> Self {
        let mut keys = vec![];
        for p in paths {
            let k = identity::path_key(p);
            if !keys.contains(&k) {
                keys.push(k);
            }
            if let Ok(c) = fs::canonicalize(p) {
                let k = identity::path_key(&strip_verbatim(c));
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        Self { keys }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Is this file (or folder) inside a protected folder?
    pub fn contains(&self, path: &Path) -> bool {
        if self.keys.is_empty() {
            return false;
        }
        let k = identity::path_key(path);
        self.keys.iter().any(|p| is_under(&k, p))
    }

    /// Would removing things inside `dir` touch a protected folder: `dir` is inside one, is one, or holds one.
    pub fn touches_dir(&self, dir: &Path) -> bool {
        if self.keys.is_empty() {
            return false;
        }
        let k = identity::path_key(dir);
        self.keys.iter().any(|p| is_under(&k, p) || is_under(p, &k))
    }
}

/// What one folder contains, after the per-entry rules (links, extensions, protected files, cloud placeholders, minimum size).
/// Pure function of the folder and the configuration, so it can run on any thread.
#[derive(Default)]
struct DirScan {
    files: Vec<WalkedFile>,
    subdirs: Vec<PathBuf>,
    issues: Vec<ScanIssue>,
    skipped_links: u64,
    cloud_skipped: u64,
    excluded_dirs: u64,
}

fn scan_dir(dir: &Path, descend: bool, cfg: &ScanConfig, listed: &HashSet<&str>) -> DirScan {
    let mut out = DirScan::default();
    // NTFS volumes, local or shared (a NAS that presents NTFS): one call per batch of entries that also gives every file's identity, the
    // same number that opening the file would give (checked on a NAS: 2,000 of 2,000 files, `examples/idprobe.rs`). Anything else, or
    // any error: ordinary listing, and the files are identified one by one later.
    // DUPELENS_PLAIN_LISTING=1 turns the fast listing off (for comparison, and as an escape hatch should a file system misbehave)
    let fast = std::env::var_os("DUPELENS_PLAIN_LISTING").is_none()
        && matches!(
            crate::storage::location_kind(dir),
            crate::storage::Location::LocalFixed | crate::storage::Location::Removable | crate::storage::Location::Network
        );
    if fast {
        if let Ok((entries, mut serial)) = identity::list_dir_with_ids(dir) {
            // numbers that two names share although size or time differ are not identities (hard links share both): ignore this folder's
            let mut seen: std::collections::HashMap<u64, (u64, u64)> = std::collections::HashMap::new();
            for e in entries.iter().filter(|e| e.file_id != 0 && e.attrs & ATTR_DIRECTORY == 0) {
                if let Some(&(size, time)) = seen.get(&e.file_id) {
                    if size != e.size || time != e.mtime_ticks {
                        serial = None;
                        break;
                    }
                }
                seen.insert(e.file_id, (e.size, e.mtime_ticks));
            }
            for e in entries {
                let path = dir.join(&e.name);
                let reparse = e.attrs & ATTR_REPARSE_POINT != 0;
                // the same rule as `FileType::is_symlink`: a reparse point whose tag is a name surrogate (symbolic link, junction)
                let is_symlink = reparse && e.reparse_tag & 0x2000_0000 != 0;
                let key = serial.filter(|_| e.file_id != 0).map(|vs| identity::Identity { volume_serial: vs, file_index: e.file_id, nlink: 0 }.key());
                let entry = Entry { attrs: e.attrs, is_symlink, is_dir: e.attrs & ATTR_DIRECTORY != 0, size: e.size, mtime_ns: identity::filetime_to_unix_ns(e.mtime_ticks), key };
                consider(&mut out, path, entry, descend, cfg, listed);
            }
            return out;
        }
    }
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            out.issues.push(ScanIssue { path: dir.to_path_buf(), message: format!("Cannot open folder: {e}") });
            return out;
        }
    };
    for entry in rd {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                out.issues.push(ScanIssue { path: dir.to_path_buf(), message: format!("Cannot read folder entry: {e}") });
                continue;
            }
        };
        let path = entry.path();
        let ft = match entry.file_type() {
            Ok(ft) => ft,
            Err(e) => {
                out.issues.push(ScanIssue { path, message: format!("Cannot read type: {e}") });
                continue;
            }
        };
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                out.issues.push(ScanIssue { path, message: format!("Cannot read details: {e}") });
                continue;
            }
        };
        let e = Entry { attrs: meta.file_attributes(), is_symlink: ft.is_symlink(), is_dir: ft.is_dir(), size: meta.len(), mtime_ns: identity::filetime_to_unix_ns(meta.last_write_time()), key: None };
        consider(&mut out, path, e, descend, cfg, listed);
    }
    out
}

/// What a listing says about one entry.
struct Entry {
    attrs: u32,
    is_symlink: bool,
    is_dir: bool,
    size: u64,
    mtime_ns: i64,
    key: Option<String>,
}

/// The per-entry rules (links, risky folders, extensions, protected files, cloud placeholders, minimum size).
fn consider(out: &mut DirScan, path: PathBuf, e: Entry, descend: bool, cfg: &ScanConfig, listed: &HashSet<&str>) {
    let attrs = e.attrs;
    let is_link = e.is_symlink || (attrs & ATTR_REPARSE_POINT != 0 && attrs & ATTR_DIRECTORY != 0);
    if is_link && !cfg.follow_links {
        out.skipped_links += 1;
        return;
    }
    let is_dir = if is_link { fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false) } else { e.is_dir };
    if is_dir {
        if descend {
            // "everything else" scans stay out of version-control, package and per-user program folders
            // below the chosen folders (the chosen folders themselves are always entered)
            if cfg.any_type && path.file_name().map(|n| kinds::is_risky_dir(&n.to_string_lossy())).unwrap_or(false) {
                out.excluded_dirs += 1;
            } else {
                out.subdirs.push(path);
            }
        }
        return;
    }
    let ext = kinds::ext_of(&path);
    if !listed.contains(ext.as_str()) && (!cfg.any_type || kinds::is_protected_ext(&ext) || attrs & ATTR_SYSTEM != 0) {
        return;
    }
    if identity::is_cloud_placeholder(attrs) {
        out.cloud_skipped += 1;
        return;
    }
    // a followed link: size and time of what it points to, and no identity from the listing (that would be the link's own)
    let (size, mtime_ns, key) = if is_link {
        match fs::metadata(&path) {
            Ok(m) => (m.len(), identity::filetime_to_unix_ns(m.last_write_time()), None),
            Err(_) => (e.size, e.mtime_ns, None),
        }
    } else {
        (e.size, e.mtime_ns, e.key)
    };
    if size < cfg.min_size {
        return;
    }
    let kind = kinds::category_of_ext(&ext) as u8;
    out.files.push(WalkedFile { path, size, mtime_ns, kind, file_key: key });
}

/// Enumerate the chosen folders. With `cfg.walk_threads > 1` several folders are listed at the same time, which is what
/// makes network shares fast (each listing waits on the network, so one at a time leaves the connection idle); files are
/// still handed to `on_file` one at a time on the calling thread, in whatever order the listings finish.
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
    let listed: HashSet<&str> = cfg.extensions.iter().map(|s| s.as_str()).collect();
    let walkers = cfg.walk_threads.clamp(1, 64);

    // Should this folder be listed at all? (exclusions, and loops when links are followed)
    let mut admit = |dir: &Path, sum: &mut WalkSummary| -> bool {
        let key = identity::path_key(dir);
        if excl.is_excluded(dir, &key) {
            sum.excluded_dirs += 1;
            return false;
        }
        if cfg.follow_links {
            let canon = fs::canonicalize(dir).map(|p| identity::path_key(&p)).unwrap_or(key);
            if !visited_dirs.insert(canon) {
                return false;
            }
        }
        true
    };

    // Apply one folder's listing: counters, problems, then the files.
    let mut consume = |dir: &Path, scan: &mut DirScan, sum: &mut WalkSummary| -> Result<()> {
        sum.skipped_links += scan.skipped_links;
        sum.cloud_skipped += scan.cloud_skipped;
        sum.excluded_dirs += scan.excluded_dirs;
        for i in scan.issues.drain(..) {
            on_issue(i);
        }
        for f in scan.files.drain(..) {
            sum.files += 1;
            if sum.files % 256 == 0 {
                cancel.check()?;
                on_tick(sum.files, dir);
            }
            on_file(f)?;
        }
        Ok(())
    };

    if walkers == 1 {
        for root in roots {
            // (folder, scan its subfolders?)
            let mut stack = vec![(root.path, root.recursive)];
            while let Some((dir, descend)) = stack.pop() {
                cancel.check()?;
                if !admit(&dir, &mut sum) {
                    continue;
                }
                let mut scan = scan_dir(&dir, descend, cfg, &listed);
                let subdirs = std::mem::take(&mut scan.subdirs);
                consume(&dir, &mut scan, &mut sum)?;
                stack.extend(subdirs.into_iter().map(|p| (p, true)));
            }
        }
    } else {
        use crossbeam_channel::{bounded, unbounded};
        let (job_tx, job_rx) = unbounded::<(PathBuf, bool)>();
        let (res_tx, res_rx) = bounded::<(PathBuf, DirScan)>(walkers * 2);
        let outcome: Result<()> = std::thread::scope(|s| {
            for _ in 0..walkers {
                let rx = job_rx.clone();
                let tx = res_tx.clone();
                let (listed, cfg) = (&listed, cfg);
                s.spawn(move || {
                    while let Ok((dir, descend)) = rx.recv() {
                        let scan = scan_dir(&dir, descend, cfg, listed);
                        if tx.send((dir, scan)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(res_tx);
            drop(job_rx);
            let mut in_flight = 0usize;
            for root in roots {
                if admit(&root.path, &mut sum) {
                    in_flight += 1;
                    let _ = job_tx.send((root.path, root.recursive));
                }
            }
            let mut result: Result<()> = Ok(());
            while in_flight > 0 {
                if let Err(e) = cancel.check() {
                    result = Err(e);
                    break;
                }
                let Ok((dir, mut scan)) = res_rx.recv() else { break };
                in_flight -= 1;
                let subdirs = std::mem::take(&mut scan.subdirs);
                if let Err(e) = consume(&dir, &mut scan, &mut sum) {
                    result = Err(e);
                    break;
                }
                for sub in subdirs {
                    if admit(&sub, &mut sum) {
                        in_flight += 1;
                        let _ = job_tx.send((sub, true));
                    }
                }
            }
            // end of work (or stop): closing both ends releases every worker, so the scope can join them
            drop(job_tx);
            drop(res_rx);
            result
        });
        outcome?;
    }
    on_tick(sum.files, Path::new(""));
    Ok(sum)
}
