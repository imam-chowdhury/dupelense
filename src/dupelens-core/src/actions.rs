//! File actions: plan -> preview -> revalidate -> act -> report -> history.
//! Recycling never falls back to permanent deletion; permanent deletion is its own explicit action.

use crate::hashing::{files_identical, BUF_SIZE};
use crate::identity::{query_identity, stat};
use crate::select::groups_losing_all_copies;
use crate::store::Store;
use crate::{CancelToken, Error, GroupFile, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ActionKind {
    Recycle,
    Move { dest: PathBuf },
    DeletePermanently,
}

impl ActionKind {
    pub fn label(&self) -> &'static str {
        match self {
            ActionKind::Recycle => "Move to Recycle Bin",
            ActionKind::Move { .. } => "Move to folder",
            ActionKind::DeletePermanently => "Delete permanently",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PlanItem {
    pub file_id: i64,
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    pub exact: bool,
    pub group_id: u64,
    /// A file that stays, used to re-prove equality right before acting (exact groups only).
    pub keeper: Option<(PathBuf, u64, i64)>,
}

#[derive(Clone, Debug)]
pub struct ActionPlan {
    pub kind: ActionKind,
    pub items: Vec<PlanItem>,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemOutcome {
    Done,
    Skipped(String),
    Failed(String),
    NotAttempted,
}

#[derive(Clone, Debug)]
pub struct ItemReport {
    pub path: PathBuf,
    pub outcome: ItemOutcome,
}

#[derive(Clone, Debug, Default)]
pub struct ActionReport {
    pub items: Vec<ItemReport>,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub not_attempted: usize,
    pub cancelled: bool,
}

pub struct PlanGroup<'a> {
    pub id: u64,
    pub exact: bool,
    pub files: &'a [GroupFile],
}

/// Build a previewable plan. Refuses if any group would lose every copy.
pub fn build_plan(groups: &[PlanGroup], selected: &HashSet<i64>, kind: ActionKind) -> Result<ActionPlan> {
    let slices: Vec<&[GroupFile]> = groups.iter().map(|g| g.files).collect();
    let bad = groups_losing_all_copies(&slices, selected);
    if let Some(&i) = bad.first() {
        return Err(Error::Other(format!(
            "Group {} would lose every copy ({} group(s) in total). Keep at least one file in each group.",
            groups[i].id,
            bad.len()
        )));
    }
    let mut items = vec![];
    let mut total = 0u64;
    let mut seen_phys: HashSet<(u64, String)> = HashSet::new();
    for g in groups {
        let keeper = g.files.iter().find(|f| !selected.contains(&f.file_id));
        for f in g.files.iter().filter(|f| selected.contains(&f.file_id)) {
            // Only the first selected path of one physical file adds to "freed space".
            if seen_phys.insert((g.id, f.physical.clone())) {
                total += f.size;
            }
            items.push(PlanItem {
                file_id: f.file_id,
                path: f.path.clone(),
                size: f.size,
                mtime_ns: f.mtime_ns,
                exact: g.exact,
                group_id: g.id,
                keeper: if g.exact { keeper.map(|k| (k.path.clone(), k.size, k.mtime_ns)) } else { None },
            });
        }
    }
    Ok(ActionPlan { kind, items, total_bytes: total })
}

fn unique_destination(dest_dir: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut candidate = dest_dir.join(name);
    let p = Path::new(name);
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
    let mut n = 1;
    while candidate.exists() {
        candidate = dest_dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

fn move_verified(src: &Path, dest_dir: &Path, bufs: &mut (Vec<u8>, Vec<u8>), cancel: &CancelToken) -> std::result::Result<(), String> {
    std::fs::create_dir_all(dest_dir).map_err(|e| format!("cannot create destination: {e}"))?;
    let name = src.file_name().ok_or("no file name")?;
    let target = unique_destination(dest_dir, name);
    match std::fs::rename(src, &target) {
        Ok(()) => return Ok(()),
        Err(e) if e.raw_os_error() == Some(17) => {} // different volume -> copy, verify, then remove
        Err(e) => return Err(format!("cannot move: {e}")),
    }
    let part = target.with_extension("dupelens-part");
    std::fs::copy(src, &part).map_err(|e| format!("copy failed: {e}"))?;
    let verdict = files_identical(src, &part, &mut bufs.0, &mut bufs.1, cancel);
    match verdict {
        Ok((true, _)) => {}
        Ok((false, _)) => {
            let _ = std::fs::remove_file(&part);
            return Err("copy did not match the original; original left untouched".into());
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(format!("could not verify copy: {e}"));
        }
    }
    std::fs::rename(&part, &target).map_err(|e| format!("cannot finalise copy: {e}"))?;
    std::fs::remove_file(src).map_err(|e| format!("copied to {} but could not remove the original: {e}", target.display()))
}

/// Re-check one item immediately before acting. `Err(reason)` means skip it.
fn revalidate(item: &PlanItem, bufs: &mut (Vec<u8>, Vec<u8>), cancel: &CancelToken) -> std::result::Result<(), String> {
    let s = stat(&item.path).map_err(|e| format!("not available now ({e})"))?;
    if s.size != item.size || s.mtime_ns != item.mtime_ns {
        return Err("changed since the scan; rescan first".into());
    }
    if let Some((kp, ksize, kmtime)) = &item.keeper {
        let ks = stat(kp).map_err(|_| "the file to keep is no longer available".to_string())?;
        if ks.size != *ksize || ks.mtime_ns != *kmtime {
            return Err("the file to keep changed since the scan; rescan first".into());
        }
        if let (Ok(a), Ok(b)) = (query_identity(&item.path), query_identity(kp)) {
            if a.key() == b.key() {
                return Err("this path is the same physical file as the one being kept".into());
            }
        }
        match files_identical(&item.path, kp, &mut bufs.0, &mut bufs.1, cancel) {
            Ok((true, _)) => {}
            Ok((false, _)) => return Err("no longer identical to the file being kept".into()),
            Err(Error::Cancelled) => return Err("cancelled".into()),
            Err(e) => return Err(format!("could not compare with the kept file: {e}")),
        }
    }
    Ok(())
}

pub fn execute(plan: &ActionPlan, store: Option<&Store>, cancel: &CancelToken, mut progress: impl FnMut(usize, usize, &Path)) -> ActionReport {
    let mut rep = ActionReport::default();
    let mut bufs = (vec![0u8; BUF_SIZE], vec![0u8; BUF_SIZE]);
    let total = plan.items.len();
    for (i, item) in plan.items.iter().enumerate() {
        if cancel.is_cancelled() {
            rep.cancelled = true;
            rep.items.push(ItemReport { path: item.path.clone(), outcome: ItemOutcome::NotAttempted });
            rep.not_attempted += 1;
            continue;
        }
        progress(i, total, &item.path);
        let outcome = match revalidate(item, &mut bufs, cancel) {
            Err(why) => ItemOutcome::Skipped(why),
            Ok(()) => match &plan.kind {
                ActionKind::Recycle => match trash::delete(&item.path) {
                    Ok(()) => ItemOutcome::Done,
                    Err(e) => ItemOutcome::Failed(format!("Recycle Bin refused the file: {e}. Nothing was deleted.")),
                },
                ActionKind::Move { dest } => match move_verified(&item.path, dest, &mut bufs, cancel) {
                    Ok(()) => ItemOutcome::Done,
                    Err(e) => ItemOutcome::Failed(e),
                },
                ActionKind::DeletePermanently => match std::fs::remove_file(&item.path) {
                    Ok(()) => ItemOutcome::Done,
                    Err(e) => ItemOutcome::Failed(format!("cannot delete: {e}")),
                },
            },
        };
        match &outcome {
            ItemOutcome::Done => {
                rep.succeeded += 1;
                if let Some(s) = store {
                    let _ = s.remove_path(&item.path);
                }
            }
            ItemOutcome::Skipped(_) => rep.skipped += 1,
            ItemOutcome::Failed(_) => rep.failed += 1,
            ItemOutcome::NotAttempted => rep.not_attempted += 1,
        }
        rep.items.push(ItemReport { path: item.path.clone(), outcome });
    }
    if let Some(s) = store {
        let dest = if let ActionKind::Move { dest } = &plan.kind { Some(dest.to_string_lossy().to_string()) } else { None };
        let detail: Vec<String> = rep
            .items
            .iter()
            .filter(|r| !matches!(r.outcome, ItemOutcome::Done))
            .take(50)
            .map(|r| format!("{}: {:?}", r.path.display(), r.outcome))
            .collect();
        let _ = s.add_history(plan.kind.label(), total as i64, rep.succeeded as i64, (rep.failed + rep.skipped) as i64, dest.as_deref(), &detail.join("\n"));
    }
    rep
}
