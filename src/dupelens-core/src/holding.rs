//! Restorable removal that works everywhere: local drives, network shares, USB drives and very long paths.
//!
//! A removed file is *renamed* into `DupeLens Removed Files\<batch>\<original relative path>` on the same
//! volume or share. A rename on one volume moves no data, so it is instant even for very large photos and it
//! never depends on the Windows Recycle Bin (which does not exist on network shares: there Windows deletes
//! for good). Every move is recorded so the batch can be restored or permanently deleted later.

use crate::store::{HeldRow, Store};
use crate::Result;
use std::fs;
use std::path::{Path, PathBuf};

pub const HOLDING_DIR: &str = "DupeLens Removed Files";
const README: &str = "README - DupeLens.txt";
const README_TEXT: &str = "This folder was created by DupeLens.\r\n\r\nIt holds duplicate photos you removed, so you can put them back.\r\nOpen DupeLens > History to restore a batch, or to delete it for good.\r\nThe original folder structure is kept inside each batch folder.\r\n";

/// Root of the volume or share (`C:\`, `\\?\UNC\server\share\`).
fn volume_root(path: &Path) -> PathBuf {
    path.ancestors().last().map(Path::to_path_buf).unwrap_or_default()
}

fn same_volume(a: &Path, b: &Path) -> bool {
    let ka = crate::identity::path_key(&crate::storage::shell_path(&volume_root(a)));
    let kb = crate::identity::path_key(&crate::storage::shell_path(&volume_root(b)));
    !ka.is_empty() && ka == kb
}

/// Where a holding folder may live, best first: the app's own folder when it is on the same volume (keeps drive
/// roots clean), then the volume/share root, then each folder on the way down to the file.
fn candidates(path: &Path, preferred: Option<&Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = path.ancestors().skip(1).map(|a| a.join(HOLDING_DIR)).collect();
    v.reverse();
    if let Some(p) = preferred {
        if same_volume(path, p) {
            v.insert(0, p.to_path_buf());
        }
    }
    v
}

fn unique(mut p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
    let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut n = 1;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    p
}

/// Move one file into the holding area of its own volume. Returns the new location.
pub fn hold(store: Option<&Store>, batch: i64, batch_label: &str, path: &Path, size: u64, preferred: Option<&Path>) -> std::result::Result<PathBuf, String> {
    let root = volume_root(path);
    let rel = path.strip_prefix(&root).map(Path::to_path_buf).unwrap_or_else(|_| PathBuf::from(path.file_name().unwrap_or_default()));
    let mut last_err = String::from("no writable place was found on this drive");
    for base in candidates(path, preferred) {
        let batch_dir = base.join(batch_label);
        let dest = batch_dir.join(&rel);
        let Some(parent) = dest.parent().map(Path::to_path_buf) else { continue };
        let parent = parent.as_path();
        if let Err(e) = fs::create_dir_all(parent) {
            last_err = format!("cannot create {}: {e}", base.display());
            continue;
        }
        let readme = base.join(README);
        if !readme.exists() {
            let _ = fs::write(&readme, README_TEXT);
        }
        let dest = unique(dest);
        match fs::rename(path, &dest) {
            Ok(()) => {
                if let Some(s) = store {
                    if let Err(e) = s.add_held(batch, path, &dest, size) {
                        // keep the file where it is now, but never lose track of it
                        return Err(format!("moved to {} but could not record it: {e}", dest.display()));
                    }
                }
                return Ok(dest);
            }
            Err(e) => {
                last_err = format!("cannot move into {}: {e}", base.display());
                remove_empty_up_to(parent, &base);
                // ERROR_NOT_SAME_DEVICE (17): a mount point lies in between; try a folder closer to the file.
                continue;
            }
        }
    }
    Err(last_err)
}

/// Remove empty folders from `dir` up to and including `stop` (only if they are empty / hold just the readme).
fn remove_empty_up_to(dir: &Path, stop: &Path) {
    let mut cur = Some(dir.to_path_buf());
    while let Some(d) = cur {
        if !d.starts_with(stop) {
            break;
        }
        if d == stop {
            let only_readme = fs::read_dir(&d).map(|rd| rd.flatten().all(|e| e.file_name() == README)).unwrap_or(false);
            if only_readme {
                let _ = fs::remove_file(d.join(README));
                let _ = fs::remove_dir(&d);
            }
            break;
        }
        if fs::remove_dir(&d).is_err() {
            break;
        }
        cur = d.parent().map(Path::to_path_buf);
    }
}

/// The holding folder a held file lives in: the nearest ancestor that contains our readme.
fn holding_base_of(held: &Path) -> Option<PathBuf> {
    held.ancestors().skip(1).find(|a| a.join(README).exists() || a.file_name().map(|n| n == HOLDING_DIR).unwrap_or(false)).map(Path::to_path_buf)
}

#[derive(Debug, Default)]
pub struct BatchResult {
    pub done: usize,
    pub failed: Vec<(PathBuf, String)>,
}

/// Put every held file of a batch back. If something now exists at the original path the file comes back
/// as "name (restored).ext" next to it; nothing is overwritten.
pub fn restore(store: &Store, batch: i64) -> Result<BatchResult> {
    let mut res = BatchResult::default();
    for row in store.held_rows(batch)? {
        match restore_one(&row) {
            Ok(()) => {
                store.set_held_state(row.id, "restored")?;
                res.done += 1;
            }
            Err(e) => res.failed.push((row.original.clone(), e)),
        }
    }
    Ok(res)
}

fn restore_one(row: &HeldRow) -> std::result::Result<(), String> {
    if !row.held.exists() {
        return Err("the held copy is no longer there".into());
    }
    let mut target = row.original.clone();
    if target.exists() {
        let stem = target.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = target.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
        target = unique(target.with_file_name(format!("{stem} (restored){ext}")));
    }
    if let Some(p) = target.parent() {
        fs::create_dir_all(p).map_err(|e| format!("cannot recreate the folder: {e}"))?;
    }
    fs::rename(&row.held, &target).map_err(|e| format!("cannot move it back: {e}"))?;
    if let (Some(parent), Some(base)) = (row.held.parent(), holding_base_of(&row.held)) {
        remove_empty_up_to(parent, &base);
    }
    Ok(())
}

/// Permanently delete the held files of a batch.
pub fn purge(store: &Store, batch: i64) -> Result<BatchResult> {
    let mut res = BatchResult::default();
    for row in store.held_rows(batch)? {
        let r = if row.held.exists() { fs::remove_file(&row.held).map_err(|e| e.to_string()) } else { Ok(()) };
        match r {
            Ok(()) => {
                store.set_held_state(row.id, "purged")?;
                if let (Some(parent), Some(base)) = (row.held.parent(), holding_base_of(&row.held)) {
                    remove_empty_up_to(parent, &base);
                }
                res.done += 1;
            }
            Err(e) => res.failed.push((row.held.clone(), e)),
        }
    }
    Ok(res)
}
