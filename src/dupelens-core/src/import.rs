//! Optional importers that read folder lists from other programs' catalogs.
//! Databases are never opened in place: they are copied to a temp file first and opened read-only.

use crate::{Error, Result};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

fn open_copy(src: &Path) -> Result<(Connection, PathBuf)> {
    let tmp = std::env::temp_dir().join(format!("dupelens-import-{}-{}.sqlite", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    std::fs::copy(src, &tmp).map_err(|e| Error::io(src, e))?;
    // A WAL sidecar holds recent writes; copy it too when present so the snapshot is current.
    let wal = PathBuf::from(format!("{}-wal", src.display()));
    if wal.exists() {
        let _ = std::fs::copy(&wal, PathBuf::from(format!("{}-wal", tmp.display())));
    }
    let conn = Connection::open_with_flags(&tmp, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    Ok((conn, tmp))
}

fn cleanup(tmp: &Path) {
    let _ = std::fs::remove_file(tmp);
    let _ = std::fs::remove_file(PathBuf::from(format!("{}-wal", tmp.display())));
    let _ = std::fs::remove_file(PathBuf::from(format!("{}-shm", tmp.display())));
}

fn existing_dirs(paths: Vec<String>) -> (Vec<PathBuf>, usize) {
    let mut ok: Vec<PathBuf> = vec![];
    let mut missing = 0;
    for p in paths {
        let pb = PathBuf::from(p.trim());
        if pb.is_dir() {
            if !ok.iter().any(|x| x == &pb) {
                ok.push(pb);
            }
        } else {
            missing += 1;
        }
    }
    (ok, missing)
}

#[derive(Debug, Default)]
pub struct Imported {
    pub folders: Vec<PathBuf>,
    pub missing: usize,
    pub source: String,
}

/// Root folders of an Adobe Lightroom Classic catalog (.lrcat).
pub fn lightroom_folders(catalog: &Path) -> Result<Imported> {
    let (conn, tmp) = open_copy(catalog)?;
    let res = (|| -> Result<Vec<String>> {
        let mut st = conn.prepare("SELECT absolutePath FROM AgLibraryRootFolder WHERE absolutePath IS NOT NULL")?;
        let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    })();
    drop(conn);
    cleanup(&tmp);
    let (folders, missing) = existing_dirs(res.map_err(|e| Error::Other(format!("This does not look like a Lightroom catalog: {e}")))?);
    Ok(Imported { folders, missing, source: "Lightroom catalog".into() })
}

fn photos_paths() -> Vec<(PathBuf, &'static str)> {
    let base = std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    let ls = base.join("Packages").join("Microsoft.Windows.Photos_8wekyb3d8bbwe").join("LocalState");
    vec![(ls.join("MediaDb.v1.sqlite"), "SELECT DISTINCT Folder_Path FROM Folder WHERE Folder_Path IS NOT NULL AND Folder_Path != ''"), (ls.join("shared.sqlite"), "SELECT Path FROM mediaFolder WHERE IsLibraryFolder = 1 AND Path IS NOT NULL")]
}

/// Library folders known to the Windows Photos app (older and newer database layouts).
pub fn windows_photos_folders() -> Result<Imported> {
    let mut last_err = String::from("The Windows Photos library database was not found on this PC.");
    for (db, sql) in photos_paths() {
        if !db.exists() {
            continue;
        }
        let (conn, tmp) = match open_copy(&db) {
            Ok(x) => x,
            Err(e) => {
                last_err = e.to_string();
                continue;
            }
        };
        let res = (|| -> std::result::Result<Vec<String>, rusqlite::Error> {
            let mut st = conn.prepare(sql)?;
            let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(v)
        })();
        drop(conn);
        cleanup(&tmp);
        match res {
            Ok(paths) if !paths.is_empty() => {
                let (folders, missing) = existing_dirs(paths);
                return Ok(Imported { folders, missing, source: "Windows Photos".into() });
            }
            Ok(_) => last_err = "The Windows Photos library lists no folders.".into(),
            Err(e) => last_err = format!("The Windows Photos database has an unexpected layout: {e}"),
        }
    }
    Err(Error::Other(last_err))
}
