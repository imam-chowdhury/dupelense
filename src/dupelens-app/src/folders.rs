//! The folder tree on the Scan page. Each chosen folder can be opened to show the folders inside it (listed lazily,
//! on a worker thread, because network shares can be slow); unticking a folder skips it and everything below it.
//! Choices are stored in `AppSettings::skip` / `AppSettings::shallow` and become scan exclusions.

use crate::settings::AppSettings;
use dupelens_core::walk::Excluder;
use std::collections::{HashMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const ATTR_REPARSE_POINT: u32 = 0x400;

pub fn key(p: &str) -> String {
    let k = p.replace('/', "\\").to_lowercase();
    let t = k.trim_end_matches('\\');
    if t.len() < 3 { k } else { t.to_string() }
}

/// `child` is `parent` or below it (both already `key`ed).
pub fn under(child: &str, parent: &str) -> bool {
    child == parent || (child.starts_with(parent) && (parent.ends_with('\\') || child[parent.len()..].starts_with('\\')))
}

pub enum Children {
    Loading,
    Loaded(Vec<String>),
    Failed(String),
}

/// One visible line of the tree.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatRow {
    /// 0 chosen folder, 1 folder inside, 2 message ("Loading…", "No folders inside")
    pub kind: i32,
    pub root: usize,
    pub path: String,
    pub label: String,
    pub depth: i32,
    pub expandable: bool,
    pub expanded: bool,
    pub checked: bool,
    pub enabled: bool,
    pub note: String,
    pub subfolders: bool,
    /// Inside a protected folder, or protected itself.
    pub protected: bool,
    /// The protection can be switched here (it is not inherited from an outer protected folder).
    pub protect_enabled: bool,
}

#[derive(Default)]
pub struct FolderTree {
    children: HashMap<String, Children>,
    expanded: HashSet<String>,
    excl: Option<(Vec<String>, Excluder)>,
}

/// Names of the folders directly inside `dir`, sorted, without links and without DupeLens's holding folder.
pub fn list_subfolders(dir: &Path) -> Result<Vec<String>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut out = vec![];
    for e in rd.flatten() {
        let Ok(m) = e.metadata() else { continue };
        if !m.is_dir() || m.file_attributes() & ATTR_REPARSE_POINT != 0 {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name == dupelens_core::holding::HOLDING_DIR {
            continue;
        }
        out.push(name);
    }
    out.sort_by_key(|n| n.to_lowercase());
    Ok(out)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl AppSettings {
    pub fn is_shallow(&self, folder: &str) -> bool {
        let k = key(folder);
        self.shallow.iter().any(|s| key(s) == k)
    }
    fn skipped_below(&self, folder: &str) -> usize {
        let k = key(folder);
        self.skip.iter().filter(|s| {
            let sk = key(s);
            sk != k && under(&sk, &k)
        }).count()
    }
    /// Tick (`include == true`) or untick a folder inside a chosen folder.
    pub fn set_included(&mut self, path: &str, include: bool) {
        let k = key(path);
        if include {
            self.skip.retain(|s| key(s) != k);
        } else {
            self.skip.retain(|s| !under(&key(s), &k));
            self.skip.push(path.to_string());
        }
    }
    pub fn set_subfolders(&mut self, folder: &str, on: bool) {
        let k = key(folder);
        self.shallow.retain(|s| key(s) != k);
        if !on {
            self.shallow.push(folder.to_string());
        }
    }
    /// Is this folder protected, itself or through an outer folder?
    pub fn is_protected(&self, path: &str) -> bool {
        let k = key(path);
        self.protected.iter().any(|p| under(&k, &key(p)))
    }
    /// Protected only because an outer folder is.
    pub fn protected_by_parent(&self, path: &str) -> bool {
        let k = key(path);
        self.protected.iter().any(|p| {
            let pk = key(p);
            pk != k && under(&k, &pk)
        })
    }
    /// Protect a folder (its inner entries become redundant) or take the protection off.
    pub fn set_protected(&mut self, path: &str, on: bool) {
        let k = key(path);
        if on {
            self.protected.retain(|p| !under(&key(p), &k));
            self.protected.push(path.to_string());
        } else {
            self.protected.retain(|p| key(p) != k);
        }
    }
    /// Remove a chosen folder together with its own subfolder choices.
    pub fn remove_folder(&mut self, i: usize) {
        if i >= self.folders.len() {
            return;
        }
        let gone = key(&self.folders.remove(i));
        self.shallow.retain(|s| key(s) != gone);
        let remaining: Vec<String> = self.folders.iter().map(|f| key(f)).collect();
        self.skip.retain(|s| {
            let sk = key(s);
            !under(&sk, &gone) || remaining.iter().any(|r| under(&sk, r))
        });
    }
}

impl FolderTree {
    pub fn has_children(&self, path: &str) -> bool {
        matches!(self.children.get(&key(path)), Some(Children::Loaded(_)))
    }
    pub fn set_expanded(&mut self, path: &str, on: bool) {
        if on {
            self.expanded.insert(key(path));
        } else {
            self.expanded.remove(&key(path));
        }
    }
    pub fn set_loading(&mut self, path: &str) {
        self.children.insert(key(path), Children::Loading);
    }
    pub fn set_children(&mut self, path: &str, res: Result<Vec<String>, String>) {
        self.children.insert(key(path), match res {
            Ok(v) => Children::Loaded(v),
            Err(e) => Children::Failed(e),
        });
    }
    /// Close a folder and everything open inside it, forgetting what was listed so the next open lists it again
    /// (a listing that is still running is kept; its result simply replaces nothing visible).
    pub fn collapse(&mut self, path: &str) {
        let k = key(path);
        self.expanded.retain(|e| !under(e, &k));
        self.children.retain(|c, v| matches!(v, Children::Loading) || !under(c, &k));
    }

    fn excluder(&mut self, s: &AppSettings) -> &Excluder {
        if self.excl.as_ref().map(|(v, _)| *v != s.excluded).unwrap_or(true) {
            let paths: Vec<PathBuf> = s.excluded.iter().map(PathBuf::from).collect();
            self.excl = Some((s.excluded.clone(), Excluder::new(&paths)));
        }
        &self.excl.as_ref().unwrap().1
    }

    pub fn flatten(&mut self, s: &AppSettings) -> Vec<FlatRow> {
        self.excluder(s);
        let excl = &self.excl.as_ref().unwrap().1;
        let mut out = vec![];
        for (ri, folder) in s.folders.iter().enumerate() {
            let shallow = s.is_shallow(folder);
            let below = s.skipped_below(folder);
            let note = if shallow {
                "Only the pictures directly in this folder".to_string()
            } else if below > 0 {
                format!("With its subfolders, except {} you skipped", plural(below, "folder", "folders"))
            } else {
                "With all its subfolders".to_string()
            };
            let expanded = !shallow && self.expanded.contains(&key(folder));
            out.push(FlatRow {
                kind: 0,
                root: ri,
                path: folder.clone(),
                label: folder.clone(),
                depth: 0,
                expandable: !shallow,
                expanded,
                checked: true,
                enabled: true,
                note,
                subfolders: !shallow,
                protected: s.is_protected(folder),
                protect_enabled: !s.protected_by_parent(folder),
            });
            if expanded {
                self.push_children(s, excl, &mut out, ri, folder, 1, false);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_children(&self, s: &AppSettings, excl: &Excluder, out: &mut Vec<FlatRow>, ri: usize, dir: &str, depth: i32, blocked: bool) {
        let msg = |label: &str| FlatRow {
            kind: 2,
            root: ri,
            path: String::new(),
            label: label.to_string(),
            depth,
            expandable: false,
            expanded: false,
            checked: false,
            enabled: false,
            note: String::new(),
            subfolders: false,
            protected: false,
            protect_enabled: false,
        };
        let names = match self.children.get(&key(dir)) {
            None | Some(Children::Loading) => {
                out.push(msg("Looking for folders…"));
                return;
            }
            Some(Children::Failed(e)) => {
                out.push(msg(&format!("Can't open this folder: {e}")));
                return;
            }
            Some(Children::Loaded(v)) if v.is_empty() => {
                out.push(msg("No folders inside"));
                return;
            }
            Some(Children::Loaded(v)) => v,
        };
        for name in names {
            let path = Path::new(dir).join(name).to_string_lossy().to_string();
            let k = key(&path);
            let own_skip = s.skip.iter().any(|x| key(x) == k);
            let global = excl.excludes(Path::new(&path));
            let note = if global {
                "Never scanned (Settings)".to_string()
            } else if blocked {
                String::new()
            } else if own_skip {
                "Skipped".to_string()
            } else {
                match s.skipped_below(&path) {
                    0 => String::new(),
                    n => format!("{} inside skipped", plural(n, "folder", "folders")),
                }
            };
            let expanded = self.expanded.contains(&k);
            out.push(FlatRow {
                kind: 1,
                root: ri,
                path: path.clone(),
                label: name.clone(),
                depth,
                expandable: !matches!(self.children.get(&k), Some(Children::Loaded(v)) if v.is_empty()),
                expanded,
                checked: !own_skip && !global && !blocked,
                enabled: !global && !blocked,
                note,
                subfolders: false,
                protected: s.is_protected(&path),
                protect_enabled: !s.protected_by_parent(&path),
            });
            if expanded {
                self.push_children(s, excl, out, ri, &path, depth + 1, blocked || own_skip || global);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(folders: &[&str]) -> AppSettings {
        AppSettings { folders: folders.iter().map(|s| s.to_string()).collect(), excluded: vec![], ..Default::default() }
    }

    #[test]
    fn untick_and_tick_again() {
        let mut s = settings(&[r"D:\Photos"]);
        s.set_included(r"D:\Photos\2019\Trip", false);
        s.set_included(r"D:\Photos\2019", false); // covers the earlier entry
        assert_eq!(s.skip, vec![r"D:\Photos\2019".to_string()]);
        s.set_included(r"d:\photos\2019\", true);
        assert!(s.skip.is_empty());
    }

    #[test]
    fn protection_is_inherited_and_can_be_switched() {
        let mut s = settings(&[r"D:\Photos"]);
        s.set_protected(r"D:\Photos\Keep\Inner", true);
        s.set_protected(r"D:\Photos\Keep", true); // the outer folder makes the inner entry redundant
        assert_eq!(s.protected, vec![r"D:\Photos\Keep".to_string()]);
        assert!(s.is_protected(r"d:\photos\keep\inner\deep") && s.is_protected(r"D:\Photos\Keep"));
        assert!(!s.is_protected(r"D:\Photos\Other") && !s.is_protected(r"D:\Photos"));
        assert!(s.protected_by_parent(r"D:\Photos\Keep\Inner") && !s.protected_by_parent(r"D:\Photos\Keep"));
        s.set_protected(r"D:\Photos\Keep", false);
        assert!(s.protected.is_empty());
    }

    #[test]
    fn removing_a_folder_drops_only_its_choices() {
        let mut s = settings(&[r"D:\Photos", r"D:\Photos\Phone", r"E:\Backup"]);
        s.set_included(r"D:\Photos\Phone\Old", false);
        s.set_included(r"E:\Backup\Tmp", false);
        s.set_subfolders(r"E:\Backup", false);
        s.remove_folder(1); // D:\Photos still covers D:\Photos\Phone\Old
        assert_eq!(s.skip.len(), 2);
        s.remove_folder(1); // E:\Backup
        assert_eq!(s.skip, vec![r"D:\Photos\Phone\Old".to_string()]);
        assert!(s.shallow.is_empty());
    }

    #[test]
    fn tree_rows() {
        let dir = std::env::temp_dir().join(format!("dupelens-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["b", "a/x", "c", "$RECYCLE.BIN", dupelens_core::holding::HOLDING_DIR] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let root = dir.to_string_lossy().to_string();
        let mut s = settings(&[&root]);
        s.excluded = vec!["$RECYCLE.BIN".into()];
        s.set_included(&dir.join("a").to_string_lossy(), false);
        let mut t = FolderTree::default();
        t.set_expanded(&root, true);
        assert_eq!(t.flatten(&s)[1].label, "Looking for folders…");
        t.set_children(&root, list_subfolders(&dir));
        let a = dir.join("a").to_string_lossy().to_string();
        t.set_expanded(&a, true);
        t.set_children(&a, list_subfolders(&dir.join("a")));
        let rows = t.flatten(&s);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, vec![root.as_str(), "$RECYCLE.BIN", "a", "x", "b", "c"]);
        assert!(rows[0].note.contains("except 1 folder"));
        assert!(!rows[1].enabled && !rows[1].checked); // excluded in Settings
        assert!(rows[2].enabled && !rows[2].checked); // skipped by the user
        assert!(!rows[3].enabled && !rows[3].checked); // inside a skipped folder
        assert!(rows[4].checked && rows[4].enabled);
        s.set_subfolders(&root, false);
        let rows = t.flatten(&s);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].subfolders);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
