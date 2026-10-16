//! Compact local index (SQLite). Schema version is tracked in `PRAGMA user_version`.
//!
//! Cache validity rules (see docs/architecture.md):
//! * a stored hash/analysis is kept only while (path, size, mtime_ns) are unchanged AND, once known,
//!   the physical file identity is unchanged;
//! * size + mtime do not PROVE unchanged content, so a "full verify" scan clears every cached hash;
//! * exact groups are byte-compared in the scan that reports them, or labelled `HashOnly`.

use crate::hashing::Hash32;
use crate::identity::path_key;
use crate::walk::WalkedFile;
use crate::{Error, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};

/// v1: initial. v2: composite indexes replace idx_files_seen (SQLite picked the unselective single-column
/// index and scanned the whole table per lookup; measured 5.5 s of the 10k-file partial-hash phase).
pub const SCHEMA_VERSION: i64 = 9;

#[derive(Clone, Debug)]
pub struct FileRow {
    pub id: i64,
    pub path: PathBuf,
    pub size: u64,
    pub mtime_ns: i64,
    pub file_key: Option<String>,
    pub nlink: Option<u32>,
    pub quick_hash: Option<Hash32>,
    pub quick_is_full: bool,
    pub full_hash: Option<Hash32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub selected: bool,
    /// First cluster on the volume (0 = unknown); only filled in when the scan reads in physical order.
    pub lcn: i64,
    /// Files with the same proof number were compared byte for byte and found identical (cleared whenever the file changes).
    pub vfy_group: Option<i64>,
    /// The scan in which this file was last compared byte for byte.
    pub vfy_gen: Option<i64>,
}

impl FileRow {
    pub fn physical(&self) -> String {
        self.file_key.clone().unwrap_or_else(|| format!("path:{}", path_key(&self.path)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Changed,
    Unchanged,
}

#[derive(Debug, Default)]
pub struct Reconcile {
    pub missing: Vec<PathBuf>,
    pub renamed: u64,
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub id: i64,
    pub ts: i64,
    pub action: String,
    pub requested: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub destination: Option<String>,
    pub detail: String,
    pub batch: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct HeldRow {
    pub id: i64,
    pub original: PathBuf,
    pub held: PathBuf,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub dhash: [u64; 4],
    pub ahash: u64,
    pub sig: Vec<u8>,
}

pub struct Store {
    conn: Connection,
    /// Unchanged files seen by the running enumeration; marked in one statement by `flush_seen` (one UPDATE per file rewrote three
    /// indexes for every file of every rescan).
    pending_seen: std::cell::RefCell<Vec<i64>>,
}

const SELECT_ROW: &str = "id, path, size, mtime_ns, file_key, nlink, quick_hash, quick_is_full, full_hash, width, height, selected, lcn, vfy_group, vfy_gen";

fn blob32(v: Option<Vec<u8>>) -> Option<Hash32> {
    v.and_then(|b| b.try_into().ok())
}

fn map_row(r: &Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        size: r.get::<_, i64>(2)? as u64,
        mtime_ns: r.get(3)?,
        file_key: r.get(4)?,
        nlink: r.get::<_, Option<i64>>(5)?.map(|n| n as u32),
        quick_hash: blob32(r.get(6)?),
        quick_is_full: r.get::<_, i64>(7)? != 0,
        full_hash: blob32(r.get(8)?),
        width: r.get::<_, Option<i64>>(9)?.map(|n| n as u32),
        height: r.get::<_, Option<i64>>(10)?.map(|n| n as u32),
        selected: r.get::<_, i64>(11)? != 0,
        lcn: r.get(12)?,
        vfy_group: r.get(13)?,
        vfy_gen: r.get(14)?,
    })
}

const PHYS: &str = "COALESCE(file_key, 'path:' || path_key)";

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-8192; PRAGMA mmap_size=0; PRAGMA foreign_keys=ON;",
        )?;
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            return Err(Error::Other(format!("index schema {v} is newer than this app understands ({SCHEMA_VERSION})")));
        }
        if v < 1 {
            conn.execute_batch(
                "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE files(
                   id INTEGER PRIMARY KEY,
                   path TEXT NOT NULL,
                   path_key TEXT NOT NULL UNIQUE,
                   size INTEGER NOT NULL,
                   mtime_ns INTEGER NOT NULL,
                   file_key TEXT,
                   nlink INTEGER,
                   first_gen INTEGER NOT NULL,
                   seen_gen INTEGER NOT NULL,
                   quick_hash BLOB,
                   quick_is_full INTEGER NOT NULL DEFAULT 0,
                   full_hash BLOB,
                   hash_gen INTEGER,
                   width INTEGER, height INTEGER,
                   dhash BLOB, ahash BLOB, sig BLOB,
                   decode_error TEXT,
                   selected INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE INDEX idx_files_size ON files(size);
                 CREATE INDEX idx_files_full ON files(full_hash);
                 CREATE INDEX idx_files_seen ON files(seen_gen);
                 CREATE TABLE history(
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   ts INTEGER NOT NULL, action TEXT NOT NULL,
                   requested INTEGER NOT NULL, succeeded INTEGER NOT NULL, failed INTEGER NOT NULL,
                   destination TEXT, detail TEXT NOT NULL
                 );
                 CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE tasks(name TEXT PRIMARY KEY, config_json TEXT NOT NULL, updated_at INTEGER NOT NULL);
                 PRAGMA user_version=1;",
            )?;
        }
        if v < 2 {
            conn.execute_batch(
                "DROP INDEX IF EXISTS idx_files_seen;
                 DROP INDEX IF EXISTS idx_files_size;
                 DROP INDEX IF EXISTS idx_files_full;
                 CREATE INDEX idx_files_size_gen ON files(size, seen_gen);
                 CREATE INDEX idx_files_full_gen ON files(full_hash, size, seen_gen);
                 CREATE INDEX idx_files_key_size ON files(file_key, size);
                 PRAGMA user_version=2;",
            )?;
        }
        if v < 3 {
            // v3: restorable removals ("holding area") and the link from a history row to its batch.
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS held(
                   id INTEGER PRIMARY KEY,
                   batch INTEGER NOT NULL,
                   original TEXT NOT NULL,
                   held TEXT NOT NULL,
                   size INTEGER NOT NULL,
                   ts INTEGER NOT NULL,
                   state TEXT NOT NULL DEFAULT 'held'
                 );
                 CREATE INDEX IF NOT EXISTS idx_held_batch ON held(batch, state);
                 ALTER TABLE history ADD COLUMN batch INTEGER;
                 PRAGMA user_version=3;",
            )?;
        }
        if v < 4 {
            // v4: file kind (see `kinds`). Every row written before this version was a picture.
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN kind INTEGER NOT NULL DEFAULT 1;
                 PRAGMA user_version=4;",
            )?;
        }
        if v < 5 {
            // v5: where the file starts on the disk, used to read hard disks in one sweep.
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN lcn INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version=5;",
            )?;
        }
        if v < 6 {
            // v6: document text fingerprints (state 0 = not read yet, 1 = fingerprint stored, 2 = too little text,
            // 3 = kind not supported, 4 = could not be read)
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN doc_state INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE files ADD COLUMN doc_words INTEGER;
                 ALTER TABLE files ADD COLUMN doc_sig BLOB;
                 ALTER TABLE files ADD COLUMN doc_hash BLOB;
                 PRAGMA user_version=6;",
            )?;
        }
        if v < 7 {
            // v7: audio fingerprints (state 0 = not read yet, 1 = fingerprint stored, 2 = too short, 3 = format not supported,
            // 4 = could not be read)
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN aud_state INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE files ADD COLUMN aud_dur INTEGER;
                 ALTER TABLE files ADD COLUMN aud_fp BLOB;
                 PRAGMA user_version=7;",
            )?;
        }
        if v < 8 {
            // v8: video fingerprints (state 0 = not read yet, 1 = fingerprint stored, 2 = too short, 4 = could not be read)
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN vid_state INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE files ADD COLUMN vid_dur INTEGER;
                 ALTER TABLE files ADD COLUMN vid_fp BLOB;
                 PRAGMA user_version=8;",
            )?;
        }
        if v < 9 {
            // v9: proofs of byte-for-byte identity, so that a rescan does not read unchanged duplicates again
            conn.execute_batch(
                "ALTER TABLE files ADD COLUMN vfy_group INTEGER;
                 ALTER TABLE files ADD COLUMN vfy_gen INTEGER;
                 PRAGMA user_version=9;",
            )?;
        }
        let st = Store { conn, pending_seen: Default::default() };
        let have_vid: Option<String> = st.conn.query_row("SELECT value FROM meta WHERE key='vid_analysis_version'", [], |r| r.get(0)).optional()?;
        if have_vid.as_deref() != Some(crate::video::ANALYSIS_VERSION) {
            st.conn.execute("UPDATE files SET vid_state=0,vid_dur=NULL,vid_fp=NULL", [])?;
            st.conn.execute(
                "INSERT INTO meta(key,value) VALUES('vid_analysis_version',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![crate::video::ANALYSIS_VERSION],
            )?;
        }
        let have_aud: Option<String> = st.conn.query_row("SELECT value FROM meta WHERE key='aud_analysis_version'", [], |r| r.get(0)).optional()?;
        if have_aud.as_deref() != Some(crate::audio::ANALYSIS_VERSION) {
            st.conn.execute("UPDATE files SET aud_state=0,aud_dur=NULL,aud_fp=NULL", [])?;
            st.conn.execute(
                "INSERT INTO meta(key,value) VALUES('aud_analysis_version',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![crate::audio::ANALYSIS_VERSION],
            )?;
        }
        let have_doc: Option<String> = st.conn.query_row("SELECT value FROM meta WHERE key='doc_analysis_version'", [], |r| r.get(0)).optional()?;
        if have_doc.as_deref() != Some(crate::docsim::ANALYSIS_VERSION) {
            st.conn.execute("UPDATE files SET doc_state=0,doc_words=NULL,doc_sig=NULL,doc_hash=NULL", [])?;
            st.conn.execute(
                "INSERT INTO meta(key,value) VALUES('doc_analysis_version',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![crate::docsim::ANALYSIS_VERSION],
            )?;
        }
        // Perceptual signatures are only comparable within one version of the analysis pipeline.
        let have: Option<String> = st.conn.query_row("SELECT value FROM meta WHERE key='analysis_version'", [], |r| r.get(0)).optional()?;
        if have.as_deref() != Some(crate::imaging::ANALYSIS_VERSION) {
            st.conn.execute("UPDATE files SET width=NULL,height=NULL,dhash=NULL,ahash=NULL,sig=NULL,decode_error=NULL", [])?;
            st.conn.execute(
                "INSERT INTO meta(key,value) VALUES('analysis_version',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![crate::imaging::ANALYSIS_VERSION],
            )?;
        }
        Ok(st)
    }

    pub fn begin(&self) -> Result<()> {
        self.conn.execute_batch("BEGIN")?;
        Ok(())
    }
    pub fn commit(&self) -> Result<()> {
        self.conn.execute_batch("COMMIT")?;
        Ok(())
    }
    pub fn rollback(&self) {
        let _ = self.conn.execute_batch("ROLLBACK");
    }

    pub fn next_generation(&self) -> Result<i64> {
        let cur: Option<String> = self.conn.query_row("SELECT value FROM meta WHERE key='gen'", [], |r| r.get(0)).optional()?;
        let next = cur.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0) + 1;
        self.conn.execute("INSERT INTO meta(key,value) VALUES('gen',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![next.to_string()])?;
        Ok(next)
    }

    pub fn current_generation(&self) -> Result<i64> {
        let cur: Option<String> = self.conn.query_row("SELECT value FROM meta WHERE key='gen'", [], |r| r.get(0)).optional()?;
        Ok(cur.and_then(|s| s.parse().ok()).unwrap_or(0))
    }

    pub fn upsert_walked(&self, f: &WalkedFile, gen: i64) -> Result<Change> {
        let key = path_key(&f.path);
        let path = f.path.to_string_lossy().to_string();
        let existing: Option<(i64, i64, i64, Option<String>, String, i64)> = self
            .conn
            .prepare_cached("SELECT id,size,mtime_ns,file_key,path,kind FROM files WHERE path_key=?1")?
            .query_row(params![key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
            .optional()?;
        // the listing tells which physical file is behind the name: another one there (same size and time, copied in place) is a change
        let replaced = |old: &Option<String>| matches!((old, &f.file_key), (Some(o), Some(n)) if o != n);
        match existing {
            None => {
                self.conn
                    .prepare_cached("INSERT INTO files(path,path_key,size,mtime_ns,first_gen,seen_gen,kind,file_key) VALUES(?1,?2,?3,?4,?5,?5,?6,?7)")?
                    .execute(params![path, key, f.size as i64, f.mtime_ns, gen, f.kind as i64, f.file_key])?;
                Ok(Change::Added)
            }
            Some((id, size, mtime, old_key, old_path, old_kind)) if size == f.size as i64 && mtime == f.mtime_ns && !replaced(&old_key) => {
                // file_key is indexed: writing it (even unchanged) would update the index for every file of every rescan
                if old_path == path && old_kind == f.kind as i64 && !(old_key.is_none() && f.file_key.is_some()) {
                    self.pending_seen.borrow_mut().push(id);
                } else if old_key.is_none() && f.file_key.is_some() {
                    self.conn
                        .prepare_cached("UPDATE files SET path=?1, seen_gen=?2, kind=?4, file_key=?5 WHERE id=?3")?
                        .execute(params![path, gen, id, f.kind as i64, f.file_key])?;
                } else {
                    self.conn.prepare_cached("UPDATE files SET path=?1, seen_gen=?2, kind=?4 WHERE id=?3")?.execute(params![path, gen, id, f.kind as i64])?;
                }
                Ok(Change::Unchanged)
            }
            Some((id, ..)) => {
                self.conn
                    .prepare_cached(
                        "UPDATE files SET path=?1,size=?2,mtime_ns=?3,seen_gen=?4,file_key=?7,nlink=NULL,quick_hash=NULL,quick_is_full=0,
                         full_hash=NULL,hash_gen=NULL,width=NULL,height=NULL,dhash=NULL,ahash=NULL,sig=NULL,decode_error=NULL,kind=?6,lcn=0,doc_state=0,doc_words=NULL,doc_sig=NULL,doc_hash=NULL,aud_state=0,aud_dur=NULL,aud_fp=NULL,vid_state=0,vid_dur=NULL,vid_fp=NULL,vfy_group=NULL,vfy_gen=NULL WHERE id=?5",
                    )?
                    .execute(params![path, f.size as i64, f.mtime_ns, gen, id, f.kind as i64, f.file_key])?;
                Ok(Change::Changed)
            }
        }
    }

    /// Marks the unchanged files of this enumeration as seen, all at once.
    pub fn flush_seen(&self, gen: i64) -> Result<()> {
        let ids = std::mem::take(&mut *self.pending_seen.borrow_mut());
        if ids.is_empty() {
            return Ok(());
        }
        self.conn.execute_batch("CREATE TEMP TABLE IF NOT EXISTS seen_ids(id INTEGER PRIMARY KEY); DELETE FROM seen_ids;")?;
        {
            let mut st = self.conn.prepare_cached("INSERT OR IGNORE INTO seen_ids(id) VALUES(?1)")?;
            for id in &ids {
                st.execute(params![id])?;
            }
        }
        self.conn.execute("UPDATE files SET seen_gen=?1 WHERE id IN (SELECT id FROM seen_ids)", params![gen])?;
        self.conn.execute_batch("DELETE FROM seen_ids;")?;
        Ok(())
    }

    /// After a COMPLETE enumeration: transfer cache across proven renames, drop rows no longer present
    /// under the scanned roots. Rows under roots that were not scanned are never touched.
    /// Files under `roots` not seen in scan `gen` are gone, unless `in_scope` says the scan did not look at them
    /// (skipped folder, subfolders turned off): those keep their cached data.
    pub fn reconcile(&self, gen: i64, roots: &[PathBuf], in_scope: impl Fn(&std::path::Path) -> bool) -> Result<Reconcile> {
        let mut missing: Vec<FileRow> = vec![];
        for r in roots {
            let k = path_key(r);
            let lo = format!("{}\\", k.trim_end_matches('\\'));
            let hi = format!("{}]", k.trim_end_matches('\\'));
            let mut st = self.conn.prepare(&format!(
                "SELECT {SELECT_ROW} FROM files WHERE seen_gen < ?1 AND path_key >= ?2 AND path_key < ?3"
            ))?;
            let rows = st.query_map(params![gen, lo, hi], map_row)?;
            for row in rows {
                let row = row?;
                if in_scope(&row.path) {
                    missing.push(row);
                }
            }
        }
        let mut rec = Reconcile::default();
        if !missing.is_empty() {
            let mut by_sig: std::collections::HashMap<(u64, i64), Vec<usize>> = Default::default();
            for (i, m) in missing.iter().enumerate() {
                if m.file_key.is_some() {
                    by_sig.entry((m.size, m.mtime_ns)).or_default().push(i);
                }
            }
            let mut st = self.conn.prepare(&format!("SELECT {SELECT_ROW} FROM files WHERE first_gen = ?1"))?;
            let added: Vec<FileRow> = st.query_map(params![gen], map_row)?.collect::<std::result::Result<_, _>>()?;
            let mut used = vec![false; missing.len()];
            for a in added {
                if let Some(cands) = by_sig.get(&(a.size, a.mtime_ns)) {
                    let ident = match &a.file_key {
                        Some(k) => Ok((k.clone(), None)),
                        None => crate::identity::query_identity(&a.path).map(|i| (i.key(), Some(i.nlink))),
                    };
                    if let Ok((key, nlink)) = ident {
                        if let Some(&mi) = cands.iter().find(|&&i| !used[i] && missing[i].file_key.as_deref() == Some(&key)) {
                            used[mi] = true;
                            let m = &missing[mi];
                            self.conn.execute(
                                "UPDATE files SET file_key=?1,nlink=?2,
                                   quick_hash=(SELECT quick_hash FROM files WHERE id=?3), quick_is_full=(SELECT quick_is_full FROM files WHERE id=?3),
                                   full_hash=(SELECT full_hash FROM files WHERE id=?3), hash_gen=(SELECT hash_gen FROM files WHERE id=?3),
                                   width=(SELECT width FROM files WHERE id=?3), height=(SELECT height FROM files WHERE id=?3),
                                   dhash=(SELECT dhash FROM files WHERE id=?3), ahash=(SELECT ahash FROM files WHERE id=?3), sig=(SELECT sig FROM files WHERE id=?3),
                                   decode_error=(SELECT decode_error FROM files WHERE id=?3),
                                   doc_state=(SELECT doc_state FROM files WHERE id=?3), doc_words=(SELECT doc_words FROM files WHERE id=?3),
                                   doc_sig=(SELECT doc_sig FROM files WHERE id=?3), doc_hash=(SELECT doc_hash FROM files WHERE id=?3),
                                   aud_state=(SELECT aud_state FROM files WHERE id=?3), aud_dur=(SELECT aud_dur FROM files WHERE id=?3), aud_fp=(SELECT aud_fp FROM files WHERE id=?3),
                                   vid_state=(SELECT vid_state FROM files WHERE id=?3), vid_dur=(SELECT vid_dur FROM files WHERE id=?3), vid_fp=(SELECT vid_fp FROM files WHERE id=?3),
                                   vfy_group=(SELECT vfy_group FROM files WHERE id=?3), vfy_gen=(SELECT vfy_gen FROM files WHERE id=?3)
                                 WHERE id=?4",
                                params![key, nlink, m.id, a.id],
                            )?;
                            rec.renamed += 1;
                        }
                    }
                }
            }
        }
        for m in &missing {
            self.conn.execute("DELETE FROM files WHERE id=?1", params![m.id])?;
            rec.missing.push(m.path.clone());
        }
        Ok(rec)
    }

    pub fn clear_hashes(&self, gen: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET quick_hash=NULL,quick_is_full=0,full_hash=NULL,hash_gen=NULL,file_key=NULL,nlink=NULL,
             width=NULL,height=NULL,dhash=NULL,ahash=NULL,sig=NULL,decode_error=NULL,doc_state=0,doc_words=NULL,doc_sig=NULL,doc_hash=NULL,aud_state=0,aud_dur=NULL,aud_fp=NULL,vid_state=0,vid_dur=NULL,vid_fp=NULL,vfy_group=NULL,vfy_gen=NULL WHERE seen_gen=?1",
            params![gen],
        )?;
        Ok(())
    }

    fn rows(&self, sql: &str, p: impl rusqlite::Params) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare(sql)?;
        let v = st.query_map(p, map_row)?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn count_seen(&self, gen: i64) -> Result<u64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM files WHERE seen_gen=?1", params![gen], |r| r.get::<_, i64>(0))? as u64)
    }

    /// Rows whose size is shared with at least one other path and whose identity is unknown.
    /// Same-size candidates whose identity is unknown, or (`want_lcn`) whose place on the disk is unknown, in NTFS file-number order:
    /// the file records then come off the disk in the order they are stored in the master file table, not at random.
    pub fn identity_order(&self, gen: i64, want_lcn: bool) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(
            "SELECT id FROM files WHERE seen_gen=?1 AND (file_key IS NULL OR (?2 AND lcn=0)) AND size IN
             (SELECT size FROM files WHERE seen_gen=?1 GROUP BY size HAVING COUNT(*)>1) ORDER BY file_key, id",
        )?;
        let v = st.query_map(params![gen, want_lcn], |r| r.get::<_, i64>(0))?.filter_map(|x| x.ok()).collect();
        Ok(v)
    }

    /// Record identity; if a previously known identity differs the file was replaced -> drop cached hashes.
    pub fn set_identity(&self, id: i64, key: &str, nlink: u32, lcn: i64) -> Result<bool> {
        let old: Option<String> = self.conn.query_row("SELECT file_key FROM files WHERE id=?1", params![id], |r| r.get(0))?;
        let replaced = old.as_deref().map(|o| o != key).unwrap_or(false);
        if replaced {
            self.conn.execute(
                "UPDATE files SET quick_hash=NULL,quick_is_full=0,full_hash=NULL,hash_gen=NULL,width=NULL,height=NULL,dhash=NULL,ahash=NULL,sig=NULL,vfy_group=NULL,vfy_gen=NULL WHERE id=?1",
                params![id],
            )?;
        }
        self.conn.execute("UPDATE files SET file_key=?1,nlink=?2,lcn=?4 WHERE id=?3", params![key, nlink, id, if lcn == 0 { -1 } else { lcn }])?;
        Ok(replaced)
    }

    pub fn identity_workload(&self, gen: i64, want_lcn: bool) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), SUM(size) FROM files WHERE seen_gen=?1 AND (file_key IS NULL OR (?2 AND lcn=0)) AND size IN
             (SELECT size FROM files WHERE seen_gen=?1 GROUP BY size HAVING COUNT(*)>1)",
            params![gen, want_lcn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    pub fn rows_needing_quick(&self, gen: i64, after: i64, limit: usize) -> Result<Vec<FileRow>> {
        self.rows(
            &format!(
                "SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND id>?2 AND quick_hash IS NULL AND size IN
                 (SELECT size FROM files WHERE seen_gen=?1 GROUP BY size HAVING COUNT(DISTINCT {PHYS})>1) ORDER BY id LIMIT ?3"
            ),
            params![gen, after, limit as i64],
        )
    }

    /// (first cluster, id) of every candidate row still needing a quick hash, for reading in physical order.
    pub fn quick_order(&self, gen: i64) -> Result<Vec<(i64, i64)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT lcn, id FROM files WHERE seen_gen=?1 AND quick_hash IS NULL AND size IN
             (SELECT size FROM files WHERE seen_gen=?1 GROUP BY size HAVING COUNT(DISTINCT {PHYS})>1)"
        ))?;
        let v = st.query_map(params![gen], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Same for rows that need a full hash.
    pub fn full_order(&self, gen: i64) -> Result<Vec<(i64, i64)>> {
        let mut st = self.conn.prepare(
            "SELECT f.lcn, f.id FROM files f WHERE seen_gen=?1 AND full_hash IS NULL AND quick_hash IS NOT NULL AND EXISTS
             (SELECT 1 FROM files g WHERE g.seen_gen=?1 AND g.size=f.size AND g.quick_hash=f.quick_hash
              AND COALESCE(g.file_key,'path:'||g.path_key) <> COALESCE(f.file_key,'path:'||f.path_key))",
        )?;
        let v = st.query_map(params![gen], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Rows for the given ids, in the order of `ids`.
    pub fn rows_by_ids(&self, ids: &[i64]) -> Result<Vec<FileRow>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let marks = vec!["?"; ids.len()].join(",");
        let mut st = self.conn.prepare(&format!("SELECT {SELECT_ROW} FROM files WHERE id IN ({marks})"))?;
        let mut by_id: std::collections::HashMap<i64, FileRow> =
            st.query_map(rusqlite::params_from_iter(ids.iter()), map_row)?.collect::<std::result::Result<Vec<_>, _>>()?.into_iter().map(|r| (r.id, r)).collect();
        Ok(ids.iter().filter_map(|i| by_id.remove(i)).collect())
    }

    /// Count of candidate rows still needing a quick hash (progress totals) and their byte total.
    pub fn quick_workload(&self, gen: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            &format!(
                "SELECT COUNT(*), SUM(size) FROM files WHERE seen_gen=?1 AND quick_hash IS NULL AND size IN
                 (SELECT size FROM files WHERE seen_gen=?1 GROUP BY size HAVING COUNT(DISTINCT {PHYS})>1)"
            ),
            params![gen],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    /// Store a quick hash for a physical file: every path (hard link) sharing the identity gets it.
    pub fn set_quick(&self, row: &FileRow, gen: i64, hash: &Hash32, is_full: bool) -> Result<()> {
        let fh: Option<&[u8]> = if is_full { Some(&hash[..]) } else { None };
        if let Some(k) = &row.file_key {
            self.conn
                .prepare_cached(
                    "UPDATE files SET quick_hash=?1, quick_is_full=?2, full_hash=COALESCE(?3, full_hash), hash_gen=?4 WHERE file_key=?5 AND size=?6 AND mtime_ns=?7 AND seen_gen=?4",
                )?
                .execute(params![&hash[..], is_full as i64, fh, gen, k, row.size as i64, row.mtime_ns])?;
        } else {
            self.conn
                .prepare_cached("UPDATE files SET quick_hash=?1, quick_is_full=?2, full_hash=COALESCE(?3, full_hash), hash_gen=?4 WHERE id=?5 AND seen_gen=?4")?
                .execute(params![&hash[..], is_full as i64, fh, gen, row.id])?;
        }
        Ok(())
    }

    pub fn rows_needing_full(&self, gen: i64, after: i64, limit: usize) -> Result<Vec<FileRow>> {
        self.rows(
            &format!(
                "SELECT {SELECT_ROW} FROM files f WHERE seen_gen=?1 AND id>?2 AND full_hash IS NULL AND quick_hash IS NOT NULL AND EXISTS
                 (SELECT 1 FROM files g WHERE g.seen_gen=?1 AND g.size=f.size AND g.quick_hash=f.quick_hash
                  AND COALESCE(g.file_key,'path:'||g.path_key) <> COALESCE(f.file_key,'path:'||f.path_key)) ORDER BY id LIMIT ?3"
            ),
            params![gen, after, limit as i64],
        )
    }

    pub fn full_workload(&self, gen: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), SUM(size) FROM files f WHERE seen_gen=?1 AND full_hash IS NULL AND quick_hash IS NOT NULL AND EXISTS
             (SELECT 1 FROM files g WHERE g.seen_gen=?1 AND g.size=f.size AND g.quick_hash=f.quick_hash
              AND COALESCE(g.file_key,'path:'||g.path_key) <> COALESCE(f.file_key,'path:'||f.path_key))",
            params![gen],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    pub fn set_full(&self, row: &FileRow, gen: i64, hash: &Hash32) -> Result<()> {
        if let Some(k) = &row.file_key {
            self.conn
                .prepare_cached("UPDATE files SET full_hash=?1, hash_gen=?2 WHERE file_key=?3 AND size=?4 AND mtime_ns=?5 AND seen_gen=?2")?
                .execute(params![&hash[..], gen, k, row.size as i64, row.mtime_ns])?;
        } else {
            self.conn.prepare_cached("UPDATE files SET full_hash=?1, hash_gen=?2 WHERE id=?3")?.execute(params![&hash[..], gen, row.id])?;
        }
        Ok(())
    }

    pub fn invalidate_hashes(&self, id: i64) -> Result<()> {
        self.conn.execute("UPDATE files SET quick_hash=NULL,quick_is_full=0,full_hash=NULL,hash_gen=NULL,vfy_group=NULL,vfy_gen=NULL WHERE id=?1", params![id])?;
        Ok(())
    }

    /// Groups of large same-size files with the same quick fingerprint, none of them fully hashed yet, small enough to be read side
    /// by side: (lowest disk position, size, quick fingerprint).
    pub fn lockstep_groups(&self, gen: i64, max: usize) -> Result<Vec<(i64, u64, Hash32)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT MIN(lcn), size, quick_hash FROM files WHERE seen_gen=?1 AND quick_hash IS NOT NULL AND quick_is_full=0
             GROUP BY size, quick_hash HAVING COUNT(DISTINCT {PHYS}) BETWEEN 2 AND ?2 AND COUNT(full_hash)=0"
        ))?;
        let v = st
            .query_map(params![gen, max as i64], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u64, blob32(r.get(2)?))))?
            .filter_map(|x| x.ok().and_then(|(l, s, h)| h.map(|h| (l, s, h))))
            .collect();
        Ok(v)
    }

    pub fn quick_group_rows(&self, gen: i64, size: u64, quick: &Hash32) -> Result<Vec<FileRow>> {
        self.rows(
            &format!("SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND size=?2 AND quick_hash=?3 ORDER BY id"),
            params![gen, size as i64, &quick[..]],
        )
    }

    /// Record that this file was found byte-for-byte identical to the other files with the same proof number.
    pub fn set_proof(&self, id: i64, group: i64, gen: i64) -> Result<()> {
        self.conn.prepare_cached("UPDATE files SET vfy_group=?2, vfy_gen=?3 WHERE id=?1")?.execute(params![id, group, gen])?;
        Ok(())
    }

    /// (size, full_hash) classes with at least two DISTINCT physical files.
    pub fn exact_classes(&self, gen: i64) -> Result<Vec<(u64, Hash32)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT size, full_hash FROM files WHERE seen_gen=?1 AND full_hash IS NOT NULL
             GROUP BY size, full_hash HAVING COUNT(DISTINCT {PHYS})>1 ORDER BY size DESC"
        ))?;
        let v = st
            .query_map(params![gen], |r| Ok((r.get::<_, i64>(0)? as u64, blob32(r.get(1)?))))?
            .filter_map(|x| x.ok().and_then(|(s, h)| h.map(|h| (s, h))))
            .collect();
        Ok(v)
    }

    pub fn class_rows(&self, gen: i64, size: u64, hash: &Hash32) -> Result<Vec<FileRow>> {
        self.rows(
            &format!("SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND size=?2 AND full_hash=?3 ORDER BY path_key"),
            params![gen, size as i64, &hash[..]],
        )
    }

    /// Was this class's hash computed from file contents in this very generation (vs. carried from cache)?
    pub fn class_all_fresh(&self, gen: i64, size: u64, hash: &Hash32) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE seen_gen=?1 AND size=?2 AND full_hash=?3 AND COALESCE(hash_gen,-1)<>?1",
            params![gen, size as i64, &hash[..]],
            |r| r.get(0),
        )?;
        Ok(n == 0)
    }

    // ---------- image analysis ----------
    pub fn rows_needing_image(&self, gen: i64, after: i64, limit: usize) -> Result<Vec<FileRow>> {
        self.rows(
            &format!("SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND id>?2 AND kind=1 AND dhash IS NULL AND decode_error IS NULL ORDER BY id LIMIT ?3"),
            params![gen, after, limit as i64],
        )
    }

    /// Number of stored files whose first disk cluster is known.
    pub fn files_with_lcn(&self) -> Result<u64> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM files WHERE lcn>0", [], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// Documents (kind 4) of this scan whose text has not been read yet.
    pub fn rows_needing_doc(&self, gen: i64, after: i64, limit: usize) -> Result<Vec<FileRow>> {
        self.rows(
            &format!("SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND id>?2 AND kind=4 AND doc_state=0 ORDER BY id LIMIT ?3"),
            params![gen, after, limit as i64],
        )
    }

    pub fn doc_workload(&self, gen: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), SUM(size) FROM files WHERE seen_gen=?1 AND kind=4 AND doc_state=0",
            params![gen],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    /// Record the outcome for a document: 1 = fingerprint (given), 2 = too little text, 3 = kind not supported, 4 = unreadable.
    pub fn set_doc(&self, id: i64, state: i64, print: Option<&crate::docsim::DocPrint>) -> Result<()> {
        match print {
            Some(p) => {
                let sig: Vec<u8> = p.sig.iter().flat_map(|v| v.to_le_bytes()).collect();
                self.conn.execute(
                    "UPDATE files SET doc_state=?2,doc_words=?3,doc_sig=?4,doc_hash=?5 WHERE id=?1",
                    params![id, state, p.words as i64, sig, &p.text_hash[..]],
                )?;
            }
            None => {
                self.conn.execute("UPDATE files SET doc_state=?2,doc_words=NULL,doc_sig=NULL,doc_hash=NULL WHERE id=?1", params![id, state])?;
            }
        }
        Ok(())
    }

    /// Fingerprints of this scan's documents, one per distinct content (copies that are byte-identical are on the exact page).
    pub fn doc_inputs(&self, gen: i64) -> Result<Vec<(i64, crate::docsim::DocPrint)>> {
        let mut st = self.conn.prepare(
            "SELECT id, doc_words, doc_sig, doc_hash FROM files WHERE seen_gen=?1 AND doc_state=1 AND
             (full_hash IS NULL OR id IN (SELECT MIN(id) FROM files WHERE seen_gen=?1 AND full_hash IS NOT NULL GROUP BY full_hash))",
        )?;
        let v = st
            .query_map(params![gen], |r| {
                let sig: Vec<u8> = r.get(2)?;
                let hash: Vec<u8> = r.get(3)?;
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32, sig, hash))
            })?
            .filter_map(|x| x.ok())
            .filter_map(|(id, words, sig, hash)| {
                let sig: Vec<u32> = sig.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                let text_hash: [u8; 16] = hash.try_into().ok()?;
                (sig.len() == crate::docsim::SIG_LEN).then_some((id, crate::docsim::DocPrint { words, sig, text_hash }))
            })
            .collect();
        Ok(v)
    }

    /// Audio files (kind 3) of this scan whose sound has not been fingerprinted yet.
    pub fn rows_needing_audio(&self, gen: i64, after: i64, limit: usize) -> Result<Vec<FileRow>> {
        self.rows(
            &format!("SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND id>?2 AND kind=3 AND aud_state=0 ORDER BY id LIMIT ?3"),
            params![gen, after, limit as i64],
        )
    }

    pub fn audio_workload(&self, gen: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), SUM(size) FROM files WHERE seen_gen=?1 AND kind=3 AND aud_state=0",
            params![gen],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    /// Record the outcome for a track: 1 = fingerprint (given), 2 = too short, 3 = format not supported, 4 = unreadable.
    pub fn set_audio(&self, id: i64, state: i64, print: Option<&crate::audio::AudioPrint>) -> Result<()> {
        match print {
            Some(p) => {
                let fp: Vec<u8> = p.fp.iter().flat_map(|v| v.to_le_bytes()).collect();
                self.conn.execute("UPDATE files SET aud_state=?2,aud_dur=?3,aud_fp=?4 WHERE id=?1", params![id, state, p.duration_ms as i64, fp])?;
            }
            None => {
                self.conn.execute("UPDATE files SET aud_state=?2,aud_dur=NULL,aud_fp=NULL WHERE id=?1", params![id, state])?;
            }
        }
        Ok(())
    }

    /// Fingerprints of this scan's tracks, one per distinct content (byte-identical copies are on the exact page).
    pub fn audio_inputs(&self, gen: i64) -> Result<Vec<(i64, crate::audio::AudioPrint)>> {
        let mut st = self.conn.prepare(
            "SELECT id, aud_dur, aud_fp FROM files WHERE seen_gen=?1 AND aud_state=1 AND
             (full_hash IS NULL OR id IN (SELECT MIN(id) FROM files WHERE seen_gen=?1 AND full_hash IS NOT NULL GROUP BY full_hash))",
        )?;
        let v = st
            .query_map(params![gen], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32, r.get::<_, Vec<u8>>(2)?)))?
            .filter_map(|x| x.ok())
            .map(|(id, dur, fp)| {
                let fp: Vec<u32> = fp.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
                (id, crate::audio::AudioPrint { duration_ms: dur, fp })
            })
            .collect();
        Ok(v)
    }

    /// Videos (kind 2) of this scan whose frames have not been fingerprinted yet.
    pub fn rows_needing_video(&self, gen: i64, after: i64, limit: usize) -> Result<Vec<FileRow>> {
        self.rows(
            &format!("SELECT {SELECT_ROW} FROM files WHERE seen_gen=?1 AND id>?2 AND kind=2 AND vid_state=0 ORDER BY id LIMIT ?3"),
            params![gen, after, limit as i64],
        )
    }

    pub fn video_workload(&self, gen: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), SUM(size) FROM files WHERE seen_gen=?1 AND kind=2 AND vid_state=0",
            params![gen],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    /// Record the outcome for a video: 1 = fingerprint (given), 2 = too short, 4 = unreadable.
    pub fn set_video(&self, id: i64, state: i64, print: Option<&crate::video::VideoPrint>) -> Result<()> {
        match print {
            Some(p) => {
                let fp: &[u8] = &p.frames;
                self.conn.execute("UPDATE files SET vid_state=?2,vid_dur=?3,vid_fp=?4 WHERE id=?1", params![id, state, p.duration_ms as i64, fp])?;
            }
            None => {
                self.conn.execute("UPDATE files SET vid_state=?2,vid_dur=NULL,vid_fp=NULL WHERE id=?1", params![id, state])?;
            }
        }
        Ok(())
    }

    /// Fingerprints of this scan's videos, one per distinct content (byte-identical copies are on the exact page).
    pub fn video_inputs(&self, gen: i64) -> Result<Vec<(i64, crate::video::VideoPrint)>> {
        let mut st = self.conn.prepare(
            "SELECT id, vid_dur, vid_fp FROM files WHERE seen_gen=?1 AND vid_state=1 AND
             (full_hash IS NULL OR id IN (SELECT MIN(id) FROM files WHERE seen_gen=?1 AND full_hash IS NOT NULL GROUP BY full_hash))",
        )?;
        let v = st
            .query_map(params![gen], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u32, r.get::<_, Vec<u8>>(2)?)))?
            .filter_map(|x| x.ok())
            .filter(|(_, _, fp)| fp.len() == crate::video::FRAMES * crate::video::SIDE * crate::video::SIDE)
            .map(|(id, dur, fp)| (id, crate::video::VideoPrint { duration_ms: dur, frames: fp }))
            .collect();
        Ok(v)
    }

    /// How many files the last scan stored below `dir` (any depth).
    pub fn count_files_under(&self, dir: &Path) -> Result<u64> {
        let gen = self.current_generation()?;
        let k = path_key(dir);
        let k = k.trim_end_matches('\\');
        let (lo, hi) = (format!("{k}\\"), format!("{k}]"));
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM files WHERE seen_gen=?1 AND path_key>=?2 AND path_key<?3", params![gen, lo, hi], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// Number of stored files of one kind (see `kinds`).
    pub fn count_by_kind(&self, kind: u8) -> Result<u64> {
        let n: i64 = self.conn.query_row("SELECT COUNT(*) FROM files WHERE kind=?1", params![kind as i64], |r| r.get(0))?;
        Ok(n as u64)
    }

    pub fn image_workload(&self, gen: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) = self.conn.query_row(
            "SELECT COUNT(*), SUM(size) FROM files WHERE seen_gen=?1 AND kind=1 AND dhash IS NULL AND decode_error IS NULL",
            params![gen],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }

    pub fn set_image_info(&self, id: i64, info: &ImageInfo) -> Result<()> {
        let mut dh = Vec::with_capacity(32);
        for h in info.dhash {
            dh.extend_from_slice(&h.to_le_bytes());
        }
        self.conn.execute(
            "UPDATE files SET width=?1,height=?2,dhash=?3,ahash=?4,sig=?5,decode_error=NULL WHERE id=?6",
            params![info.width, info.height, dh, info.ahash.to_le_bytes().to_vec(), info.sig, id],
        )?;
        Ok(())
    }

    pub fn set_decode_error(&self, id: i64, msg: &str) -> Result<()> {
        self.conn.execute("UPDATE files SET decode_error=?1 WHERE id=?2", params![msg, id])?;
        Ok(())
    }

    /// Hashes for similarity: one representative per exact-content class, all others skipped.
    pub fn similarity_inputs(&self, gen: i64) -> Result<Vec<(i64, [u64; 4], Vec<u8>)>> {
        let mut st = self.conn.prepare(
            "SELECT id, dhash, sig FROM files WHERE seen_gen=?1 AND dhash IS NOT NULL AND
             (full_hash IS NULL OR id IN (SELECT MIN(id) FROM files WHERE seen_gen=?1 AND full_hash IS NOT NULL GROUP BY full_hash))",
        )?;
        let v = st
            .query_map(params![gen], |r| {
                let b: Vec<u8> = r.get(1)?;
                let mut h = [0u64; 4];
                for (i, c) in b.chunks_exact(8).take(4).enumerate() {
                    h[i] = u64::from_le_bytes(c.try_into().unwrap());
                }
                Ok((r.get(0)?, h, r.get(2)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn file_by_id(&self, id: i64) -> Result<Option<FileRow>> {
        let v = self.rows(&format!("SELECT {SELECT_ROW} FROM files WHERE id=?1"), params![id])?;
        Ok(v.into_iter().next())
    }

    pub fn remove_path(&self, path: &Path) -> Result<()> {
        self.conn.execute("DELETE FROM files WHERE path_key=?1", params![path_key(path)])?;
        Ok(())
    }

    pub fn set_selected(&self, ids: &[i64], selected: bool) -> Result<()> {
        let mut st = self.conn.prepare_cached("UPDATE files SET selected=?1 WHERE id=?2")?;
        for id in ids {
            st.execute(params![selected as i64, id])?;
        }
        Ok(())
    }

    pub fn clear_selection(&self) -> Result<()> {
        self.conn.execute("UPDATE files SET selected=0 WHERE selected<>0", [])?;
        Ok(())
    }

    // ---------- settings, tasks, history ----------
    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM settings WHERE key=?1", params![key], |r| r.get(0)).optional()?)
    }
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key, value])?;
        Ok(())
    }

    pub fn save_task(&self, name: &str, json: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tasks(name,config_json,updated_at) VALUES(?1,?2,strftime('%s','now')) ON CONFLICT(name) DO UPDATE SET config_json=excluded.config_json, updated_at=excluded.updated_at",
            params![name, json],
        )?;
        Ok(())
    }
    pub fn list_tasks(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare("SELECT name, config_json FROM tasks ORDER BY name")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }
    pub fn delete_task(&self, name: &str) -> Result<()> {
        self.conn.execute("DELETE FROM tasks WHERE name=?1", params![name])?;
        Ok(())
    }

    pub fn add_history(&self, action: &str, requested: i64, succeeded: i64, failed: i64, destination: Option<&str>, detail: &str) -> Result<()> {
        self.add_history_batch(action, requested, succeeded, failed, destination, detail, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_history_batch(&self, action: &str, requested: i64, succeeded: i64, failed: i64, destination: Option<&str>, detail: &str, batch: Option<i64>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO history(ts,action,requested,succeeded,failed,destination,detail,batch) VALUES(strftime('%s','now'),?1,?2,?3,?4,?5,?6,?7)",
            params![action, requested, succeeded, failed, destination, detail, batch],
        )?;
        // keep the newest 1,000 rows, but never drop a row whose files can still be restored
        self.conn.execute(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT 1000)
             AND (batch IS NULL OR batch NOT IN (SELECT batch FROM held WHERE state='held'))",
            [],
        )?;
        Ok(())
    }

    // ---------- holding area ----------
    pub fn new_batch(&self) -> Result<i64> {
        let cur: Option<String> = self.conn.query_row("SELECT value FROM meta WHERE key='batch'", [], |r| r.get(0)).optional()?;
        let next = cur.and_then(|s| s.parse::<i64>().ok()).unwrap_or(0) + 1;
        self.conn.execute("INSERT INTO meta(key,value) VALUES('batch',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![next.to_string()])?;
        Ok(next)
    }
    pub fn add_held(&self, batch: i64, original: &Path, held: &Path, size: u64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO held(batch,original,held,size,ts,state) VALUES(?1,?2,?3,?4,strftime('%s','now'),'held')",
            params![batch, original.to_string_lossy(), held.to_string_lossy(), size as i64],
        )?;
        Ok(())
    }
    /// Files of a batch that are still in the holding area.
    pub fn held_rows(&self, batch: i64) -> Result<Vec<HeldRow>> {
        let mut st = self.conn.prepare("SELECT id, original, held, size FROM held WHERE batch=?1 AND state='held' ORDER BY id")?;
        let v = st
            .query_map(params![batch], |r| {
                Ok(HeldRow { id: r.get(0)?, original: PathBuf::from(r.get::<_, String>(1)?), held: PathBuf::from(r.get::<_, String>(2)?), size: r.get::<_, i64>(3)? as u64 })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }
    pub fn set_held_state(&self, id: i64, state: &str) -> Result<()> {
        self.conn.execute("UPDATE held SET state=?1 WHERE id=?2", params![state, id])?;
        Ok(())
    }
    /// (files still held, their bytes) for a batch.
    pub fn held_summary(&self, batch: i64) -> Result<(u64, u64)> {
        let (n, b): (i64, Option<i64>) =
            self.conn.query_row("SELECT COUNT(*), SUM(size) FROM held WHERE batch=?1 AND state='held'", params![batch], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((n as u64, b.unwrap_or(0) as u64))
    }
    pub fn list_history(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        let mut st = self.conn.prepare("SELECT id,ts,action,requested,succeeded,failed,destination,detail,batch FROM history ORDER BY id DESC LIMIT ?1")?;
        let v = st
            .query_map(params![limit as i64], |r| {
                Ok(HistoryEntry {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    action: r.get(2)?,
                    requested: r.get(3)?,
                    succeeded: r.get(4)?,
                    failed: r.get(5)?,
                    destination: r.get(6)?,
                    detail: r.get(7)?,
                    batch: r.get(8)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }
    pub fn delete_history(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM history WHERE id=?1", params![id])?;
        Ok(())
    }
    /// Clears history except rows whose removed files can still be restored (their batch must stay reachable).
    pub fn clear_history(&self) -> Result<()> {
        self.conn.execute("DELETE FROM history WHERE batch IS NULL OR batch NOT IN (SELECT batch FROM held WHERE state='held')", [])?;
        Ok(())
    }

    pub fn file_count(&self) -> Result<u64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, i64>(0))? as u64)
    }
}
