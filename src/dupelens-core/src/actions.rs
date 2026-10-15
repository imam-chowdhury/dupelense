//! File actions: plan -> preview -> revalidate -> act -> report -> history.
//!
//! Safety rules
//! * Nothing is ever deleted for good unless the user chose "Delete permanently".
//! * The default action ("Hold") renames the file into a holding folder on the same volume/share; it is instant,
//!   size-independent, works on network shares and long paths, and can be restored from History.
//! * "Recycle Bin" is used only where Windows really keeps a Recycle Bin (local fixed drives). Elsewhere - network
//!   shares, USB drives, paths too long for the shell - the file is held instead and the report says so.
//!   (On a network share Windows' "recycle" silently deletes for good; that is never allowed to happen.)
//! * Right before each file is touched it is re-checked. Its content is re-read against the kept copy when the
//!   group was not byte-verified in this session, and always before a permanent delete.

use crate::hashing::{files_identical, BUF_SIZE};
use crate::holding;
use crate::identity::{query_identity, stat};
use crate::select::groups_losing_all_copies;
use crate::storage::{recycle_bin_supported, shell_path};
use crate::store::Store;
use crate::{CancelToken, Error, GroupFile, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ActionKind {
    /// Move into "DupeLens Removed Files" on the same drive/share; restorable from History.
    Hold,
    Recycle,
    Move { dest: PathBuf },
    DeletePermanently,
}

impl ActionKind {
    pub fn label(&self) -> &'static str {
        match self {
            ActionKind::Hold => "Removed (restorable)",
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
    /// Re-read and compare the content even for restorable actions (group not byte-verified this session).
    pub recheck_content: bool,
}

#[derive(Clone, Debug)]
pub struct ActionPlan {
    pub kind: ActionKind,
    pub items: Vec<PlanItem>,
    pub total_bytes: u64,
    /// Folder name used for this batch inside the holding area, e.g. "2026-10-14 11.07 (batch 3)".
    pub batch_label: String,
    /// Holding folder to prefer for files on the same volume (the app's data folder), keeping drive roots clean.
    pub holding_preferred: Option<PathBuf>,
}

impl ActionPlan {
    /// Keep only the first `n` files of the plan (used when the free version allows fewer than were selected). Removing fewer
    /// files can never leave a group without a copy, so the "one copy always stays" guarantee holds. The byte total is the
    /// plain sum of the kept files (hard links to one file are counted per path here).
    pub fn keep_first(&mut self, n: usize) {
        self.items.truncate(n);
        self.total_bytes = self.items.iter().map(|i| i.size).sum();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemOutcome {
    Done,
    Skipped(String),
    Failed(String),
    NotAttempted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoneHow {
    Held,
    /// Recycle Bin was asked for, but this location has none, so the file was held.
    HeldNoRecycleBin,
    Recycled,
    Moved,
    Deleted,
}

#[derive(Clone, Debug)]
pub struct ItemReport {
    pub path: PathBuf,
    pub outcome: ItemOutcome,
    pub how: Option<DoneHow>,
}

#[derive(Clone, Debug, Default)]
pub struct ActionReport {
    pub items: Vec<ItemReport>,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub not_attempted: usize,
    pub cancelled: bool,
    pub held: usize,
    pub held_no_recycle_bin: usize,
    pub recycled: usize,
    /// Holding-area batch id (present when anything was held).
    pub batch: Option<i64>,
}

pub struct PlanGroup<'a> {
    pub id: u64,
    pub exact: bool,
    /// Byte-compared in the scan of this session (not restored from an earlier session).
    pub verified_now: bool,
    pub files: &'a [GroupFile],
}

/// Build a previewable plan. Refuses if any group would lose every copy.
pub fn build_plan(groups: &[PlanGroup], selected: &HashSet<i64>, kind: ActionKind) -> Result<ActionPlan> {
    build_plan_protected(groups, selected, kind, &|_| false)
}

/// Like [`build_plan`], and refuses to touch a file for which `is_protected` is true (files in protected folders).
pub fn build_plan_protected(groups: &[PlanGroup], selected: &HashSet<i64>, kind: ActionKind, is_protected: &dyn Fn(&Path) -> bool) -> Result<ActionPlan> {
    let protected_hits = groups.iter().flat_map(|g| g.files.iter()).filter(|f| selected.contains(&f.file_id) && is_protected(&f.path)).count();
    if protected_hits > 0 {
        return Err(Error::Other(format!(
            "{protected_hits} of the marked files are in protected folders and are never removed. Unmark them, or take the folder off the protected list, first."
        )));
    }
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
                recheck_content: !g.verified_now,
            });
        }
    }
    Ok(ActionPlan { kind, items, total_bytes: total, batch_label: String::new(), holding_preferred: None })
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
    match files_identical(src, &part, &mut bufs.0, &mut bufs.1, cancel) {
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
fn revalidate(item: &PlanItem, content: bool, bufs: &mut (Vec<u8>, Vec<u8>), cancel: &CancelToken) -> std::result::Result<(), String> {
    let s = stat(&item.path).map_err(|e| format!("not available now ({e})"))?;
    if s.size != item.size || s.mtime_ns != item.mtime_ns {
        return Err("changed since the scan; rescan first".into());
    }
    if let Some((kp, ksize, kmtime)) = &item.keeper {
        let ks = stat(kp).map_err(|_| "the copy that should stay is no longer available".to_string())?;
        if ks.size != *ksize || ks.mtime_ns != *kmtime {
            return Err("the copy that should stay changed since the scan; rescan first".into());
        }
        if let (Ok(a), Ok(b)) = (query_identity(&item.path), query_identity(kp)) {
            if a.key() == b.key() {
                return Err("this path is the same physical file as the one being kept".into());
            }
        }
        if content {
            match files_identical(&item.path, kp, &mut bufs.0, &mut bufs.1, cancel) {
                Ok((true, _)) => {}
                Ok((false, _)) => return Err("no longer identical to the copy that stays".into()),
                Err(Error::Cancelled) => return Err("cancelled".into()),
                Err(e) => return Err(format!("could not compare with the copy that stays: {e}")),
            }
        }
    }
    Ok(())
}

/// Windows shell paths are limited to 260 characters; longer ones cannot go to the Recycle Bin.
const SHELL_MAX_PATH: usize = 259;

fn recycle(path: &Path) -> std::result::Result<(), String> {
    let sp = shell_path(path);
    trash::delete(&sp).map_err(|e| format!("the Recycle Bin refused it ({e}); nothing was deleted"))?;
    if path.exists() {
        return Err("the Recycle Bin reported success but the file is still there".into());
    }
    Ok(())
}

pub fn execute(plan: &ActionPlan, store: Option<&Store>, cancel: &CancelToken, mut progress: impl FnMut(usize, usize, &Path)) -> ActionReport {
    let mut rep = ActionReport::default();
    let mut bufs = (vec![0u8; BUF_SIZE], vec![0u8; BUF_SIZE]);
    let total = plan.items.len();
    let permanent = matches!(plan.kind, ActionKind::DeletePermanently);
    let needs_batch = matches!(plan.kind, ActionKind::Hold | ActionKind::Recycle);
    let batch = if needs_batch { store.and_then(|s| s.new_batch().ok()).unwrap_or_else(|| std::process::id() as i64) } else { 0 };
    let label = if plan.batch_label.is_empty() { format!("batch {batch}") } else { plan.batch_label.clone() };
    let hold_it = |path: &Path, size: u64| holding::hold(store, batch, &label, path, size, plan.holding_preferred.as_deref());

    for (i, item) in plan.items.iter().enumerate() {
        if cancel.is_cancelled() {
            rep.cancelled = true;
            rep.items.push(ItemReport { path: item.path.clone(), outcome: ItemOutcome::NotAttempted, how: None });
            rep.not_attempted += 1;
            continue;
        }
        progress(i, total, &item.path);
        let content = permanent || item.recheck_content;
        let (outcome, how) = match revalidate(item, content, &mut bufs, cancel) {
            Err(why) => (ItemOutcome::Skipped(why), None),
            Ok(()) => match &plan.kind {
                ActionKind::Hold => match hold_it(&item.path, item.size) {
                    Ok(_) => (ItemOutcome::Done, Some(DoneHow::Held)),
                    Err(e) => (ItemOutcome::Failed(e), None),
                },
                ActionKind::Recycle => {
                    let shell_ok = recycle_bin_supported(&item.path) && shell_path(&item.path).as_os_str().len() <= SHELL_MAX_PATH;
                    if shell_ok {
                        match recycle(&item.path) {
                            Ok(()) => (ItemOutcome::Done, Some(DoneHow::Recycled)),
                            Err(e) => (ItemOutcome::Failed(e), None),
                        }
                    } else {
                        match hold_it(&item.path, item.size) {
                            Ok(_) => (ItemOutcome::Done, Some(DoneHow::HeldNoRecycleBin)),
                            Err(e) => (ItemOutcome::Failed(format!("no Recycle Bin here and it could not be held: {e}; nothing was deleted")), None),
                        }
                    }
                }
                ActionKind::Move { dest } => match move_verified(&item.path, dest, &mut bufs, cancel) {
                    Ok(()) => (ItemOutcome::Done, Some(DoneHow::Moved)),
                    Err(e) => (ItemOutcome::Failed(e), None),
                },
                ActionKind::DeletePermanently => match std::fs::remove_file(&item.path) {
                    Ok(()) => (ItemOutcome::Done, Some(DoneHow::Deleted)),
                    Err(e) => (ItemOutcome::Failed(format!("cannot delete: {e}")), None),
                },
            },
        };
        match &outcome {
            ItemOutcome::Done => {
                rep.succeeded += 1;
                match how {
                    Some(DoneHow::Held) => rep.held += 1,
                    Some(DoneHow::HeldNoRecycleBin) => rep.held_no_recycle_bin += 1,
                    Some(DoneHow::Recycled) => rep.recycled += 1,
                    _ => {}
                }
                if let Some(s) = store {
                    let _ = s.remove_path(&item.path);
                }
            }
            ItemOutcome::Skipped(_) => rep.skipped += 1,
            ItemOutcome::Failed(_) => rep.failed += 1,
            ItemOutcome::NotAttempted => rep.not_attempted += 1,
        }
        rep.items.push(ItemReport { path: item.path.clone(), outcome, how });
    }
    if rep.held + rep.held_no_recycle_bin > 0 {
        rep.batch = Some(batch);
    }
    if let Some(s) = store {
        let dest = if let ActionKind::Move { dest } = &plan.kind { Some(dest.to_string_lossy().to_string()) } else { None };
        let detail: Vec<String> = rep
            .items
            .iter()
            .filter(|r| !matches!(r.outcome, ItemOutcome::Done))
            .take(50)
            .map(|r| format!("{}: {:?}", shell_path(&r.path).display(), r.outcome))
            .collect();
        let _ = s.add_history_batch(plan.kind.label(), total as i64, rep.succeeded as i64, (rep.failed + rep.skipped) as i64, dest.as_deref(), &detail.join("\n"), rep.batch);
    }
    rep
}
