//! Demo pictures for the starter tasks: copied from a pristine set shipped with the app into the user's
//! data folder, so rehearsing a clean-up never touches real pictures.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub fn pristine_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("DUPELENS_DEMO_SRC") {
        let p = PathBuf::from(p);
        if p.is_dir() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let mut dir = exe.parent()?.to_path_buf();
    for _ in 0..6 {
        let c = dir.join("demo-pristine");
        if c.is_dir() {
            return Some(c);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

pub fn working_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("demo")
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let name = e.file_name();
        let n = name.to_string_lossy();
        if n == "manifest.json" || n == "expected-after.json" {
            continue;
        }
        let meta = e.metadata()?;
        if meta.file_attributes() & 0x400 != 0 {
            continue; // never copy junctions/symlinks
        }
        let to = dst.join(&name);
        if meta.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            fs::copy(e.path(), &to)?;
        }
    }
    Ok(())
}

/// Replace the working demo folder with a fresh copy of the pristine one.
pub fn reset(data_dir: &Path) -> Result<PathBuf, String> {
    let src = pristine_dir().ok_or("The demo pictures were not found next to the program.")?;
    let dst = working_dir(data_dir);
    if dst.file_name().map(|n| n != "demo").unwrap_or(true) || dst.parent() != Some(data_dir) {
        return Err("Refusing to reset an unexpected folder.".into());
    }
    if dst.exists() {
        fs::remove_dir_all(&dst).map_err(|e| format!("Could not clear the old demo folder: {e}"))?;
    }
    copy_tree(&src, &dst).map_err(|e| format!("Could not copy the demo pictures: {e}"))?;
    // Re-create the hard link used to demonstrate that links are not counted twice.
    let (orig, link) = (dst.join("H").join("orig.jpg"), dst.join("H").join("link.jpg"));
    if orig.exists() && link.exists() {
        let _ = fs::remove_file(&link);
        let _ = fs::hard_link(&orig, &link);
    }
    Ok(dst)
}

pub fn ensure(data_dir: &Path) -> Result<PathBuf, String> {
    let dst = working_dir(data_dir);
    if dst.is_dir() {
        Ok(dst)
    } else {
        reset(data_dir)
    }
}

/// Simulate everyday folder changes: a new copy, an edited file, a rename and a deletion.
pub fn apply_changes(dir: &Path) -> Vec<String> {
    let mut done = vec![];
    let m = dir.join("M");
    if !dir.join("M/new_copy_of_01.jpg").exists() && dir.join("A/base_01.jpg").exists() {
        let _ = fs::create_dir_all(&m);
        if fs::copy(dir.join("A/base_01.jpg"), dir.join("M/new_copy_of_01.jpg")).is_ok() {
            done.push("a new copy of a picture was added".to_string());
        }
    }
    if dir.join("A/base_03.jpg").exists() && fs::rename(dir.join("A/base_03.jpg"), dir.join("A/renamed_03.jpg")).is_ok() {
        done.push("a picture was renamed".to_string());
    }
    if dir.join("C/y/other_name.jpeg").exists() && fs::remove_file(dir.join("C/y/other_name.jpeg")).is_ok() {
        done.push("a duplicate was deleted".to_string());
    }
    if let (Ok(other), true) = (fs::read(dir.join("A/base_09.jpg")), dir.join("B/holiday_001.jpg").exists()) {
        if fs::read(dir.join("B/holiday_001.jpg")).map(|c| c != other).unwrap_or(false) {
            std::thread::sleep(std::time::Duration::from_millis(30));
            if fs::write(dir.join("B/holiday_001.jpg"), other).is_ok() {
                done.push("a picture was replaced with different content".to_string());
            }
        }
    }
    done
}
