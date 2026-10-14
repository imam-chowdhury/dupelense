//! Tests for the folder tidy-up and catalog importers using synthetic data in temp folders.

use dupelens_core::import::{lightroom_folders, windows_photos_folders};
use dupelens_core::tidy::{find_empty_folders, remove_empty_folders};
use dupelens_core::CancelToken;
use rusqlite::Connection;
use std::fs;
use std::path::PathBuf;

fn canon(p: &std::path::Path) -> PathBuf {
    let c = fs::canonicalize(p).unwrap();
    let s = c.to_string_lossy().to_string();
    PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
}

#[test]
fn empty_folders_found_rechecked_and_removed() {
    let td = tempfile::tempdir().unwrap();
    let root = canon(td.path());
    fs::create_dir_all(root.join("a/b/c")).unwrap();
    fs::create_dir_all(root.join("keep")).unwrap();
    fs::write(root.join("keep/x.jpg"), b"x").unwrap();
    fs::create_dir_all(root.join("junk")).unwrap();
    fs::write(root.join("junk/Thumbs.db"), b"j").unwrap();
    fs::create_dir_all(root.join("e1")).unwrap();
    fs::create_dir_all(root.join("mixed/inner")).unwrap();
    fs::write(root.join("mixed/real.png"), b"p").unwrap();

    let found = find_empty_folders(&[root.clone()], &[], &CancelToken::new()).unwrap();
    println!("root={} found={:?}", root.display(), found);
    let rel: Vec<String> = found.iter().map(|p| p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/")).collect();
    assert_eq!(rel, vec!["a", "e1", "junk", "mixed/inner"], "top-most empty folders only; roots and non-empty folders are never offered");

    // a file appears after the scan: that folder must be skipped, the others removed
    fs::write(root.join("e1/new.jpg"), b"n").unwrap();
    let rep = remove_empty_folders(&found, true, &CancelToken::new());
    assert_eq!(rep.removed.len(), 3);
    assert_eq!(rep.skipped.len(), 1);
    assert!(rep.skipped[0].1.contains("no longer empty"));
    assert!(root.join("e1/new.jpg").exists());
    assert!(!root.join("a").exists() && !root.join("junk").exists() && !root.join("mixed/inner").exists());
    assert!(root.join("keep/x.jpg").exists() && root.join("mixed/real.png").exists());
}

#[test]
fn lightroom_import_reads_a_copy_and_leaves_the_catalog_untouched() {
    let td = tempfile::tempdir().unwrap();
    let pics = td.path().join("pics");
    fs::create_dir_all(&pics).unwrap();
    let cat = td.path().join("catalog.lrcat");
    {
        let c = Connection::open(&cat).unwrap();
        c.execute_batch("CREATE TABLE AgLibraryRootFolder(id_local INTEGER PRIMARY KEY, absolutePath TEXT);").unwrap();
        c.execute("INSERT INTO AgLibraryRootFolder(absolutePath) VALUES (?1)", [pics.to_string_lossy().to_string()]).unwrap();
        c.execute("INSERT INTO AgLibraryRootFolder(absolutePath) VALUES ('Z:\\definitely\\missing')", []).unwrap();
    }
    let before = fs::read(&cat).unwrap();
    let imp = lightroom_folders(&cat).unwrap();
    assert_eq!(imp.folders, vec![pics]);
    assert_eq!(imp.missing, 1);
    assert_eq!(fs::read(&cat).unwrap(), before, "catalog bytes must not change");
    assert!(lightroom_folders(&td.path().join("nope.lrcat")).is_err());
    // not a catalog
    let junk = td.path().join("junk.lrcat");
    fs::write(&junk, b"not sqlite").unwrap();
    assert!(lightroom_folders(&junk).is_err());
}

#[test]
fn windows_photos_import_handles_both_layouts_and_missing_db() {
    let td = tempfile::tempdir().unwrap();
    let pics = td.path().join("Pictures");
    fs::create_dir_all(&pics).unwrap();
    let ls = td.path().join("Packages").join("Microsoft.Windows.Photos_8wekyb3d8bbwe").join("LocalState");
    fs::create_dir_all(&ls).unwrap();
    std::env::set_var("LOCALAPPDATA", td.path());
    assert!(windows_photos_folders().is_err(), "no database yet -> clear error");
    {
        let c = Connection::open(ls.join("MediaDb.v1.sqlite")).unwrap();
        c.execute_batch("CREATE TABLE Folder(Folder_Id INTEGER PRIMARY KEY, Folder_Path TEXT); CREATE TABLE Item(Item_Id INTEGER PRIMARY KEY);").unwrap();
        c.execute("INSERT INTO Folder(Folder_Path) VALUES (?1)", [pics.to_string_lossy().to_string()]).unwrap();
    }
    let imp = windows_photos_folders().unwrap();
    assert_eq!(imp.folders, vec![pics.clone()]);
    fs::remove_file(ls.join("MediaDb.v1.sqlite")).unwrap();
    {
        let c = Connection::open(ls.join("shared.sqlite")).unwrap();
        c.execute_batch("CREATE TABLE mediaFolder(FolderId INTEGER PRIMARY KEY, Path TEXT, IsLibraryFolder INTEGER);").unwrap();
        c.execute("INSERT INTO mediaFolder(Path, IsLibraryFolder) VALUES (?1, 1)", [pics.to_string_lossy().to_string()]).unwrap();
    }
    assert_eq!(windows_photos_folders().unwrap().folders, vec![pics]);
}
