//! Empty-folder cleanup. A folder counts as empty when nothing at any depth below it is a file
//! (ignoring Windows junk files). Only the top-most empty folders are reported; scan roots are never offered.

use crate::identity::{path_key, ATTR_REPARSE_POINT};
use crate::walk::{is_under, normalize_roots};
use crate::{CancelToken, Error, Result};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const JUNK: [&str; 3] = ["thumbs.db", "desktop.ini", ".ds_store"];

fn is_junk(name: &str) -> bool {
    JUNK.contains(&name.to_lowercase().as_str())
}

/// Returns Ok(true) if `dir` holds no real files at any depth. Reparse points are never traversed
/// and make the folder non-empty (they may lead somewhere else).
fn is_empty_tree(dir: &Path, cancel: &CancelToken) -> Result<bool> {
    cancel.check()?;
    let rd = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return Ok(false),
    };
    for e in rd {
        let Ok(e) = e else { return Ok(false) };
        let Ok(meta) = e.metadata() else { return Ok(false) };
        if meta.file_attributes() & ATTR_REPARSE_POINT != 0 {
            return Ok(false);
        }
        if meta.is_dir() {
            if !is_empty_tree(&e.path(), cancel)? {
                return Ok(false);
            }
        } else if !is_junk(&e.file_name().to_string_lossy()) {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn find_empty_folders(roots: &[PathBuf], excluded: &[PathBuf], cancel: &CancelToken) -> Result<Vec<PathBuf>> {
    let (roots, _) = normalize_roots(roots);
    let excl: Vec<String> = excluded.iter().filter(|e| e.is_absolute()).map(|e| path_key(e)).collect();
    let mut out = vec![];
    for root in roots {
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            cancel.check()?;
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let Ok(meta) = e.metadata() else { continue };
                if !meta.is_dir() || meta.file_attributes() & ATTR_REPARSE_POINT != 0 {
                    continue;
                }
                let p = e.path();
                let k = path_key(&p);
                if e.file_name() == crate::holding::HOLDING_DIR || excl.iter().any(|x| is_under(&k, x)) {
                    continue;
                }
                if is_empty_tree(&p, cancel)? {
                    out.push(p);
                } else {
                    stack.push(p);
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

#[derive(Debug, Default)]
pub struct TidyReport {
    pub removed: Vec<PathBuf>,
    pub skipped: Vec<(PathBuf, String)>,
}

/// Remove folders, re-checking emptiness right before each one. `permanent=false` uses the Recycle Bin
/// and never falls back to permanent deletion.
pub fn remove_empty_folders(folders: &[PathBuf], permanent: bool, cancel: &CancelToken) -> TidyReport {
    let mut rep = TidyReport::default();
    for f in folders {
        if cancel.is_cancelled() {
            rep.skipped.push((f.clone(), "not attempted (stopped)".into()));
            continue;
        }
        match is_empty_tree(f, cancel) {
            Ok(true) => {}
            Ok(false) => {
                rep.skipped.push((f.clone(), "no longer empty".into()));
                continue;
            }
            Err(Error::Cancelled) => {
                rep.skipped.push((f.clone(), "not attempted (stopped)".into()));
                continue;
            }
            Err(e) => {
                rep.skipped.push((f.clone(), e.to_string()));
                continue;
            }
        }
        let res: std::result::Result<(), String> = if permanent {
            fs::remove_dir_all(f).map_err(|e| e.to_string())
        } else {
            trash::delete(f).map_err(|e| format!("Recycle Bin refused the folder: {e}"))
        };
        match res {
            Ok(()) => rep.removed.push(f.clone()),
            Err(e) => rep.skipped.push((f.clone(), e)),
        }
    }
    rep
}
