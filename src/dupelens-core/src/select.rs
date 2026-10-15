//! Selection rules: a rule picks the file to KEEP in each group; every other physical file becomes
//! "selected" (proposed for action). Nothing here touches the disk.

use crate::GroupFile;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    KeepOldest,
    KeepNewest,
    KeepSmallest,
    KeepLargest,
    KeepLowestRes,
    KeepHighestRes,
    KeepShortestPath,
}

impl Rule {
    pub const ALL: [Rule; 7] = [
        Rule::KeepOldest,
        Rule::KeepNewest,
        Rule::KeepSmallest,
        Rule::KeepLargest,
        Rule::KeepLowestRes,
        Rule::KeepHighestRes,
        Rule::KeepShortestPath,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Rule::KeepOldest => "Keep the oldest file",
            Rule::KeepNewest => "Keep the newest file",
            Rule::KeepSmallest => "Keep the smallest file",
            Rule::KeepLargest => "Keep the largest file",
            Rule::KeepLowestRes => "Keep the lowest resolution",
            Rule::KeepHighestRes => "Keep the highest resolution",
            Rule::KeepShortestPath => "Keep the shortest path",
        }
    }
}

fn pixels(f: &GroupFile) -> u64 {
    f.width.unwrap_or(0) as u64 * f.height.unwrap_or(0) as u64
}

/// Index of the file to keep. Ties are broken by shorter path, then alphabetical order, so the result
/// is deterministic.
pub fn choose_keeper(files: &[GroupFile], rule: Rule) -> usize {
    use std::cmp::Ordering::*;
    let primary = |a: &GroupFile, b: &GroupFile| match rule {
        Rule::KeepOldest => a.mtime_ns.cmp(&b.mtime_ns),
        Rule::KeepNewest => b.mtime_ns.cmp(&a.mtime_ns),
        Rule::KeepSmallest => a.size.cmp(&b.size),
        Rule::KeepLargest => b.size.cmp(&a.size),
        Rule::KeepLowestRes => pixels(a).cmp(&pixels(b)),
        Rule::KeepHighestRes => pixels(b).cmp(&pixels(a)),
        Rule::KeepShortestPath => Equal,
    };
    let mut best = 0usize;
    for i in 1..files.len() {
        let (a, b) = (&files[i], &files[best]);
        let ord = primary(a, b)
            .then_with(|| a.path.as_os_str().len().cmp(&b.path.as_os_str().len()))
            .then_with(|| a.path.cmp(&b.path));
        if ord == Less {
            best = i;
        }
    }
    best
}

/// File ids to select for one group under `rule`. Paths that are hard links / repeats of the keeper's
/// physical file are never selected (removing them would not free space and they are the kept file).
pub fn select_for_group(files: &[GroupFile], rule: Rule) -> Vec<i64> {
    if files.len() < 2 {
        return vec![];
    }
    let keeper = &files[choose_keeper(files, rule)];
    files.iter().filter(|f| f.physical != keeper.physical).map(|f| f.file_id).collect()
}

/// Like [`select_for_group`], but files for which `is_protected` is true are never selected. A protected copy stays, so every
/// unprotected file (other than paths to the protected file itself) is selected; with no protected copy the rule decides.
pub fn select_for_group_protected(files: &[GroupFile], rule: Rule, is_protected: &dyn Fn(&GroupFile) -> bool) -> Vec<i64> {
    if files.len() < 2 {
        return vec![];
    }
    let prot: Vec<bool> = files.iter().map(|f| is_protected(f)).collect();
    if !prot.iter().any(|p| *p) {
        return select_for_group(files, rule);
    }
    let kept: HashSet<&str> = files.iter().zip(&prot).filter(|(_, p)| **p).map(|(f, _)| f.physical.as_str()).collect();
    files.iter().zip(&prot).filter(|(f, p)| !**p && !kept.contains(f.physical.as_str())).map(|(f, _)| f.file_id).collect()
}

/// Groups in which every distinct physical file is selected (an action would remove all copies).
pub fn groups_losing_all_copies(groups: &[&[GroupFile]], selected: &HashSet<i64>) -> Vec<usize> {
    groups
        .iter()
        .enumerate()
        .filter(|(_, files)| {
            let phys: HashSet<&str> = files.iter().map(|f| f.physical.as_str()).collect();
            let kept: HashSet<&str> = files.iter().filter(|f| !selected.contains(&f.file_id)).map(|f| f.physical.as_str()).collect();
            !phys.is_empty() && kept.is_empty()
        })
        .map(|(i, _)| i)
        .collect()
}
