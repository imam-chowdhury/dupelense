//! Locked and permission-denied inputs must be reported per file/folder and never abort or poison a scan.

use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{CancelToken, ScanConfig};
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn canon(p: &Path) -> PathBuf {
    let c = fs::canonicalize(p).unwrap();
    let s = c.to_string_lossy().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

fn cfg(root: &Path) -> ScanConfig {
    ScanConfig { roots: vec![root.to_path_buf()], excluded: vec![], io_threads: 2, ..Default::default() }
}

fn sample_bytes(seed: u8) -> Vec<u8> {
    (0..300_000u32).map(|i| (i as u8).wrapping_mul(seed).wrapping_add(seed)).collect()
}

#[test]
fn exclusively_locked_file_is_reported_and_the_rest_still_groups() {
    let td = tempfile::tempdir().unwrap();
    let root = canon(td.path());
    let data = sample_bytes(7);
    for n in ["a.jpg", "b.jpg", "c_locked.jpg"] {
        fs::write(root.join(n), &data).unwrap();
    }
    // hold c_locked.jpg open with share mode 0 (no other process may read it)
    let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(root.join("c_locked.jpg")).unwrap();
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    assert!(!out.cancelled);
    let names: Vec<String> = out.exact_groups.iter().flat_map(|g| g.files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().to_string())).collect();
    assert!(names.contains(&"a.jpg".to_string()) && names.contains(&"b.jpg".to_string()));
    assert!(!names.contains(&"c_locked.jpg".to_string()), "a file that cannot be read must not be claimed as identical");
    assert!(out.stats.unreadable >= 1, "locked file counted: {:?}", out.stats);
    assert!(out.issues.iter().any(|i| i.path.ends_with("c_locked.jpg")), "issues: {:?}", out.issues);
}

struct AclGuard(PathBuf, String);
impl Drop for AclGuard {
    fn drop(&mut self) {
        let _ = Command::new("icacls").arg(&self.0).args(["/remove:d", &self.1]).output();
    }
}

#[test]
fn permission_denied_folder_is_reported_and_other_folders_are_scanned() {
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let td = tempfile::tempdir().unwrap();
    let root = canon(td.path());
    let data = sample_bytes(11);
    fs::create_dir_all(root.join("ok")).unwrap();
    fs::create_dir_all(root.join("denied")).unwrap();
    fs::write(root.join("ok/a.jpg"), &data).unwrap();
    fs::write(root.join("ok/b.jpg"), &data).unwrap();
    fs::write(root.join("denied/hidden.jpg"), &data).unwrap();
    let denied = root.join("denied");
    let status = Command::new("icacls").arg(&denied).args(["/deny", &format!("{user}:(OI)(CI)(RX)")]).output().unwrap();
    if !status.status.success() {
        eprintln!("icacls unavailable here, skipping: {}", String::from_utf8_lossy(&status.stderr));
        return;
    }
    let _guard = AclGuard(denied.clone(), user.clone());
    let store = Store::open_in_memory().unwrap();
    let out = run_scan(&store, &cfg(&root), &CancelToken::new(), None).unwrap();
    assert!(!out.cancelled);
    assert_eq!(out.exact_groups.len(), 1, "the readable folder still produces its group");
    assert!(out.issues.iter().any(|i| i.path.ends_with("denied")), "issues: {:?}", out.issues);
}
