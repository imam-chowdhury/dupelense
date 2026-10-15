//! Duplicate folders: "this folder is a complete copy of that folder".
//!
//! A folder A is reported as a copy of B when every scanned file inside A (at any depth) is an exact duplicate (same group) of the
//! file at the same relative path inside B. B may hold more files than A (then A is "contained in" B); when it holds exactly the
//! same files the folders are "identical". Only exact duplicates count, so the claim is as strong as the exact groups themselves
//! (byte-compared in the scan that produced them).
//!
//! Removing a reported copy means marking its files; the files of B stay, so every group keeps a copy. A final pass makes sure that
//! no group could lose all its copies even when several reported folders overlap.

use crate::identity::path_key;
use crate::walk::{is_under, ProtectedFolders};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A file that belongs to an exact-duplicate group.
#[derive(Clone, Debug)]
pub struct GroupedFile {
    pub id: i64,
    pub path: PathBuf,
    pub size: u64,
    /// Index of its exact group.
    pub group: usize,
}

#[derive(Clone, Debug)]
pub struct FolderMatch {
    /// The folder that can go.
    pub copy: PathBuf,
    /// The folder that holds all of its files and stays.
    pub original: PathBuf,
    /// Files in `copy` (all of them are duplicates of files in `original`).
    pub files: usize,
    pub bytes: u64,
    /// `original` holds exactly the same files.
    pub identical: bool,
    /// Files in `original` that `copy` does not have (0 when identical).
    pub extra_in_original: u64,
    /// Other folders that also hold everything `copy` has.
    pub other_places: usize,
    /// The files of `copy`, to mark for removal.
    pub file_ids: Vec<i64>,
    /// The files of `original` that match them one for one (the other side of an identical pair, for "remove the other one instead").
    pub original_ids: Vec<i64>,
}

/// The folder above `key`; `None` for a drive root ("d:\") and for anything without a separator.
fn parent_key(key: &str) -> Option<&str> {
    let i = key.rfind('\\')?;
    if i == 0 {
        return None;
    }
    if key[..i].ends_with(':') {
        // "d:\folder" -> "d:\" ; the root "d:\" itself has no parent
        return if key.len() > i + 1 { Some(&key[..=i]) } else { None };
    }
    Some(&key[..i])
}

/// Rank of a folder as the one to keep: protected first, then the shorter path, then alphabetical.
fn rank(protected: &ProtectedFolders, dir: &Path, key: &str) -> (u8, usize, String) {
    (if protected.contains(dir) { 0 } else { 1 }, key.len(), key.to_string())
}

/// Find folders that are complete copies of other folders.
///
/// `scanned_under(dir)` = how many files the last scan stored below `dir` (any kind of result); a folder qualifies only when all of
/// them are grouped duplicates, so nothing the scan saw there is unique.
pub fn find_duplicate_folders(files: &[GroupedFile], scanned_under: &dyn Fn(&Path) -> u64, protected: &ProtectedFolders) -> Vec<FolderMatch> {
    if files.len() < 2 {
        return vec![];
    }
    let keys: Vec<String> = files.iter().map(|f| path_key(&f.path)).collect();
    let mut by_key: HashMap<&str, usize> = HashMap::with_capacity(files.len());
    for (i, k) in keys.iter().enumerate() {
        by_key.insert(k.as_str(), i);
    }
    let mut sorted: Vec<usize> = (0..files.len()).collect();
    sorted.sort_by(|a, b| keys[*a].cmp(&keys[*b]));
    let ngroups = files.iter().map(|f| f.group).max().map(|g| g + 1).unwrap_or(0);
    let mut members: Vec<Vec<usize>> = vec![vec![]; ngroups];
    for (i, f) in files.iter().enumerate() {
        members[f.group].push(i);
    }

    // every folder above a grouped file, with the number of grouped files below it
    let mut dirs: HashMap<String, (PathBuf, usize)> = HashMap::new();
    for f in files {
        for anc in f.path.ancestors().skip(1) {
            let k = path_key(anc);
            if parent_key(&k).is_none() {
                break;
            }
            dirs.entry(k).or_insert_with(|| (anc.to_path_buf(), 0)).1 += 1;
        }
    }
    // qualified: everything the scan saw below the folder is a grouped duplicate (and there are at least two files)
    let mut qualified: Vec<(String, PathBuf, usize)> =
        dirs.into_iter().filter(|(_, (p, n))| *n >= 2 && scanned_under(p) == *n as u64).map(|(k, (p, n))| (k, p, n)).collect();
    qualified.sort_by(|a, b| a.0.matches('\\').count().cmp(&b.0.matches('\\').count()).then_with(|| a.0.cmp(&b.0)));

    let mut covered: HashSet<String> = HashSet::new();
    let mut out: Vec<FolderMatch> = vec![];
    let mut marked_in_group = vec![0usize; ngroups];

    for (a_key, a_path, _) in qualified {
        // an outer folder already covers this one
        let mut k: &str = &a_key;
        let mut inside_covered = false;
        while let Some(p) = parent_key(k) {
            if covered.contains(p) {
                inside_covered = true;
                break;
            }
            k = p;
        }
        if inside_covered || protected.touches_dir(&a_path) {
            continue;
        }
        // A's files, by path relative to A
        let prefix = format!("{a_key}\\");
        let start = sorted.partition_point(|&i| keys[i].as_str() < prefix.as_str());
        let mut a_files: Vec<(&str, usize)> = vec![]; // (relative key, file index)
        for &i in &sorted[start..] {
            if !keys[i].starts_with(&prefix) {
                break;
            }
            a_files.push((&keys[i][prefix.len()..], i));
        }
        if a_files.len() < 2 {
            continue;
        }
        let (rel0, f0) = a_files[0];
        let depth0 = rel0.matches('\\').count() + 1; // components to strip to get from a file to its folder
        let suffix = format!("\\{rel0}");
        // candidate originals: folders that hold the first file's content at the same relative place
        let mut cands: Vec<(String, PathBuf)> = vec![];
        for &m in &members[files[f0].group] {
            if m == f0 {
                continue;
            }
            let Some(b_key) = keys[m].strip_suffix(suffix.as_str()) else { continue };
            if b_key.is_empty() || b_key == a_key || is_under(b_key, &a_key) || is_under(&a_key, b_key) {
                continue;
            }
            if cands.iter().any(|(k, _)| k == b_key) {
                continue;
            }
            let Some(b_path) = files[m].path.ancestors().nth(depth0) else { continue };
            cands.push((b_key.to_string(), b_path.to_path_buf()));
        }
        // keep those that hold ALL of A's files
        let mut valid: Vec<(String, PathBuf, u64)> = vec![];
        for (b_key, b_path) in cands {
            let ok = a_files.iter().all(|(rel, i)| by_key.get(format!("{b_key}\\{rel}").as_str()).map(|&j| files[j].group == files[*i].group).unwrap_or(false));
            if ok {
                let extra = scanned_under(&b_path).saturating_sub(a_files.len() as u64);
                valid.push((b_key, b_path, extra));
            }
        }
        if valid.is_empty() {
            continue;
        }
        let a_rank = rank(protected, &a_path, &a_key);
        let identical: Vec<&(String, PathBuf, u64)> = valid.iter().filter(|v| v.2 == 0).collect();
        let (b_key, b_path, extra, ident) = if !identical.is_empty() {
            let best = identical.iter().min_by_key(|v| rank(protected, &v.1, &v.0)).unwrap();
            if a_rank <= rank(protected, &best.1, &best.0) {
                continue; // A is the folder to keep among identical ones; the others report themselves as its copies
            }
            (best.0.clone(), best.1.clone(), 0, true)
        } else {
            let best = valid.iter().min_by_key(|v| (v.2, rank(protected, &v.1, &v.0))).unwrap();
            (best.0.clone(), best.1.clone(), best.2, false)
        };
        // never let overlapping reports take the last copy of any group
        let mut per_group: HashMap<usize, usize> = HashMap::new();
        for (_, i) in &a_files {
            *per_group.entry(files[*i].group).or_insert(0) += 1;
        }
        if per_group.iter().any(|(g, n)| marked_in_group[*g] + n >= members[*g].len()) {
            continue;
        }
        for (g, n) in per_group {
            marked_in_group[g] += n;
        }
        covered.insert(a_key.clone());
        out.push(FolderMatch {
            copy: a_path,
            original: b_path,
            files: a_files.len(),
            bytes: a_files.iter().map(|(_, i)| files[*i].size).sum(),
            identical: ident,
            extra_in_original: extra,
            other_places: valid.len() - 1,
            file_ids: a_files.iter().map(|(_, i)| files[*i].id).collect(),
            original_ids: a_files.iter().filter_map(|(rel, _)| by_key.get(format!("{b_key}\\{rel}").as_str()).map(|&j| files[j].id)).collect(),
        });
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.copy.cmp(&b.copy)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gf(id: i64, path: &str, group: usize) -> GroupedFile {
        GroupedFile { id, path: PathBuf::from(path), size: 100, group }
    }

    /// Two identical folders (each with a sub folder of two files) and a third that holds only some of the same files.
    fn sample() -> Vec<GroupedFile> {
        vec![
            gf(1, r"D:\Photos\2019\a.jpg", 0),
            gf(2, r"D:\Photos\2019\b.jpg", 1),
            gf(3, r"D:\Photos\2019\sub\c.jpg", 2),
            gf(4, r"D:\Photos\2019\sub\d.jpg", 3),
            gf(5, r"E:\Backup\2019\a.jpg", 0),
            gf(6, r"E:\Backup\2019\b.jpg", 1),
            gf(7, r"E:\Backup\2019\sub\c.jpg", 2),
            gf(8, r"E:\Backup\2019\sub\d.jpg", 3),
            gf(9, r"F:\Half\a.jpg", 0),
            gf(10, r"F:\Half\sub\c.jpg", 2),
            gf(11, r"F:\Half\sub\d.jpg", 3),
        ]
    }

    fn counts(files: &[GroupedFile]) -> impl Fn(&Path) -> u64 + '_ {
        counts_with(files, &[])
    }

    /// Scanned-file counts per folder; `extra` lists folders that also hold one file that is a duplicate of nothing.
    fn counts_with<'a>(files: &'a [GroupedFile], extra: &'a [&'a str]) -> impl Fn(&Path) -> u64 + 'a {
        move |dir: &Path| {
            let key = path_key(dir);
            let k = format!("{key}\\");
            files.iter().filter(|f| path_key(&f.path).starts_with(&k)).count() as u64 + extra.iter().filter(|e| **e == key).count() as u64
        }
    }

    /// The parents of the sample's folders hold one more, unique file, so only the year folders can be copies.
    const PARENTS: &[&str] = &[r"d:\photos", r"e:\backup"];

    fn no_group_lost(files: &[GroupedFile], m: &[FolderMatch]) {
        let marked: HashSet<i64> = m.iter().flat_map(|m| m.file_ids.iter().copied()).collect();
        let groups: HashSet<usize> = files.iter().map(|f| f.group).collect();
        for g in groups {
            assert!(files.iter().any(|f| f.group == g && !marked.contains(&f.id)), "group {g} lost every copy");
        }
    }

    #[test]
    fn identical_folders_report_one_as_the_copy() {
        let files = sample();
        let m = find_duplicate_folders(&files, &counts_with(&files, PARENTS), &ProtectedFolders::default());
        let big = m.iter().find(|m| m.files == 4).expect("a 4-file copy");
        assert_eq!(big.copy, PathBuf::from(r"E:\Backup\2019")); // same length as the other path; the later key is the copy
        assert_eq!(big.original, PathBuf::from(r"D:\Photos\2019"));
        assert!(big.identical);
        assert_eq!(big.file_ids, vec![5, 6, 7, 8]);
        assert_eq!(big.bytes, 400);
        no_group_lost(&files, &m);
    }

    #[test]
    fn a_folder_that_is_part_of_another_is_reported_as_contained() {
        let files = sample();
        let m = find_duplicate_folders(&files, &counts_with(&files, PARENTS), &ProtectedFolders::default());
        let half = m.iter().find(|m| m.copy == PathBuf::from(r"F:\Half")).expect("Half is a copy");
        assert!(!half.identical);
        assert_eq!(half.extra_in_original, 1);
        assert_eq!(half.files, 3);
        assert_eq!(half.other_places, 1, "it is contained in both the Photos and the Backup folder");
        no_group_lost(&files, &m);
    }

    #[test]
    fn nested_folders_are_not_reported_twice_and_never_take_the_last_copy() {
        let files = sample();
        let m = find_duplicate_folders(&files, &counts_with(&files, PARENTS), &ProtectedFolders::default());
        assert!(m.iter().all(|m| !m.copy.ends_with("sub")), "the sub folders are covered by their outer folders: {m:?}");
        no_group_lost(&files, &m);
    }

    #[test]
    fn a_folder_with_a_unique_or_unscanned_file_is_never_a_copy() {
        let files = sample();
        // the scan saw one more file in Backup\2019 that is not a duplicate of anything
        let base = counts_with(&files, PARENTS);
        let extra = |d: &Path| base(d) + if path_key(d) == r"e:\backup\2019" { 1 } else { 0 };
        let m = find_duplicate_folders(&files, &extra, &ProtectedFolders::default());
        assert!(m.iter().all(|m| m.copy != PathBuf::from(r"E:\Backup\2019")));
        let photos = m.iter().find(|m| m.copy == PathBuf::from(r"D:\Photos\2019")).expect("Photos\\2019 is now the contained one");
        assert!(!photos.identical);
        assert_eq!(photos.extra_in_original, 1);
        no_group_lost(&files, &m);
    }

    #[test]
    fn different_relative_names_do_not_match() {
        let files = vec![gf(1, r"D:\A\one.jpg", 0), gf(2, r"D:\A\two.jpg", 1), gf(3, r"D:\B\uno.jpg", 0), gf(4, r"D:\B\dos.jpg", 1)];
        assert!(find_duplicate_folders(&files, &counts(&files), &ProtectedFolders::default()).is_empty());
    }

    #[test]
    fn three_identical_copies_leave_exactly_one_keeper() {
        let mut files = vec![];
        for (n, d) in [r"D:\X\p", r"D:\Y\p", r"D:\Z\p"].iter().enumerate() {
            files.push(gf(n as i64 * 2, &format!(r"{d}\a.jpg"), 0));
            files.push(gf(n as i64 * 2 + 1, &format!(r"{d}\b.jpg"), 1));
        }
        let m = find_duplicate_folders(&files, &counts_with(&files, &[r"d:\x", r"d:\y", r"d:\z"]), &ProtectedFolders::default());
        assert_eq!(m.len(), 2);
        assert!(m.iter().all(|m| m.original == PathBuf::from(r"D:\X\p") && m.identical));
        no_group_lost(&files, &m);
    }

    #[test]
    fn protected_folders_are_never_copies_and_win_as_original() {
        let files = sample();
        let c = counts_with(&files, PARENTS);
        // Backup is protected: Photos\2019 becomes the copy
        let prot = ProtectedFolders::new(&[PathBuf::from(r"E:\Backup")]);
        let m = find_duplicate_folders(&files, &c, &prot);
        let big = m.iter().find(|m| m.files == 4).expect("a 4-file copy");
        assert_eq!((big.copy.clone(), big.original.clone()), (PathBuf::from(r"D:\Photos\2019"), PathBuf::from(r"E:\Backup\2019")));
        assert!(m.iter().all(|m| !prot.contains(&m.copy)));
        no_group_lost(&files, &m);
        // both protected: only the unprotected Half folder may be a copy
        let both = ProtectedFolders::new(&[PathBuf::from(r"E:\Backup"), PathBuf::from(r"D:\Photos")]);
        let m = find_duplicate_folders(&files, &c, &both);
        assert!(m.iter().all(|m| m.copy == PathBuf::from(r"F:\Half")));
        // a protected folder inside a candidate keeps the whole candidate out
        let inner = ProtectedFolders::new(&[PathBuf::from(r"D:\Photos\2019\sub")]);
        let m = find_duplicate_folders(&files, &c, &inner);
        assert!(m.iter().all(|m| m.copy != PathBuf::from(r"D:\Photos\2019")));
        // everything protected: nothing at all
        let all = ProtectedFolders::new(&[PathBuf::from(r"D:\"), PathBuf::from(r"E:\"), PathBuf::from(r"F:\")]);
        assert!(find_duplicate_folders(&files, &c, &all).is_empty());
    }

    #[test]
    fn unrelated_or_tiny_inputs_give_nothing() {
        assert!(find_duplicate_folders(&[], &|_| 0, &ProtectedFolders::default()).is_empty());
        let one = vec![gf(1, r"D:\A\x.jpg", 0)];
        assert!(find_duplicate_folders(&one, &|_| 1, &ProtectedFolders::default()).is_empty());
    }
}
