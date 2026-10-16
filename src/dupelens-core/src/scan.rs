//! Scan orchestration: enumerate -> reconcile -> identify -> partial hash -> full hash -> verify
//! (-> analyse -> match). All state lives in the SQLite index; stages stream bounded pages.

use crate::audio;
use crate::video;
use crate::docsim;
use crate::doctext;
use crate::hashing::{self, files_identical, hex, Hash32, BUF_SIZE};
use crate::identity::{self, query_identity_ex, stat};
use crate::imaging;
use crate::similar::{self, Item};
use crate::store::{Change, FileRow, Store};
use crate::walk::{self, WalkedFile};
use crate::*;
use crossbeam_channel::{bounded, TrySendError};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PAGE: usize = 2000;
const MAX_ISSUES: usize = 2000;

pub struct Scratch {
    pub a: Vec<u8>,
    pub b: Vec<u8>,
}

impl Scratch {
    fn new() -> Self {
        Scratch { a: vec![0; BUF_SIZE], b: vec![0; BUF_SIZE] }
    }
}

/// Bounded worker pool with back-pressure. `next` feeds tasks lazily; `work` runs on `threads` workers;
/// `on_result` runs on the calling thread (so it may use the non-Sync database connection).
fn run_pool<T: Send, R: Send>(
    threads: usize,
    cancel: &CancelToken,
    mut next: impl FnMut() -> Result<Option<T>>,
    work: impl Fn(T, &mut Scratch) -> R + Sync,
    mut on_result: impl FnMut(R) -> Result<()>,
) -> Result<()> {
    let threads = threads.max(1);
    let prof = std::env::var_os("DUPELENS_PROFILE").is_some();
    let (mut t_next, mut t_res, mut t_wait, mut n_tasks) = (Duration::ZERO, Duration::ZERO, Duration::ZERO, 0u64);
    let (task_tx, task_rx) = bounded::<T>(threads * 2);
    let (res_tx, res_rx) = bounded::<R>(threads * 4);
    std::thread::scope(|s| {
        for _ in 0..threads {
            let rx = task_rx.clone();
            let tx = res_tx.clone();
            let work = &work;
            s.spawn(move || {
                let mut sc = Scratch::new();
                while let Ok(t) = rx.recv() {
                    if tx.send(work(t, &mut sc)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(res_tx);
        drop(task_rx);
        let mut held: Option<T> = None;
        let mut exhausted = false;
        let mut in_flight = 0usize;
        let mut err: Option<Error> = None;
        loop {
            if err.is_some() || cancel.is_cancelled() {
                exhausted = true;
                held = None;
            }
            while !exhausted || held.is_some() {
                let t = match held.take() {
                    Some(t) => t,
                    None => match {
                        let t0 = Instant::now();
                        let r = next();
                        t_next += t0.elapsed();
                        r
                    } {
                        Ok(Some(t)) => t,
                        Ok(None) => {
                            exhausted = true;
                            break;
                        }
                        Err(e) => {
                            err = Some(e);
                            exhausted = true;
                            break;
                        }
                    },
                };
                match task_tx.try_send(t) {
                    Ok(()) => {
                        in_flight += 1;
                        n_tasks += 1;
                    }
                    Err(TrySendError::Full(t)) => {
                        held = Some(t);
                        break;
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        exhausted = true;
                        break;
                    }
                }
            }
            let mut got = false;
            while let Ok(r) = res_rx.try_recv() {
                in_flight -= 1;
                got = true;
                if err.is_none() {
                    let t0 = Instant::now();
                    if let Err(e) = on_result(r) {
                        err = Some(e);
                    }
                    t_res += t0.elapsed();
                }
            }
            if exhausted && held.is_none() && in_flight == 0 {
                break;
            }
            if !got {
                let t0 = Instant::now();
                let got_one = res_rx.recv_timeout(Duration::from_millis(5));
                t_wait += t0.elapsed();
                if let Ok(r) = got_one {
                    in_flight -= 1;
                    if err.is_none() {
                        let t1 = Instant::now();
                        if let Err(e) = on_result(r) {
                            err = Some(e);
                        }
                        t_res += t1.elapsed();
                    }
                }
            }
        }
        drop(task_tx);
        if prof {
            eprintln!("pool threads={threads} tasks={n_tasks} next={:.3}s on_result={:.3}s wait={:.3}s", t_next.as_secs_f64(), t_res.as_secs_f64(), t_wait.as_secs_f64());
        }
        match err {
            Some(e) => Err(e),
            None if cancel.is_cancelled() => Err(Error::Cancelled),
            None => Ok(()),
        }
    })
}

/// Like `paged`, but over a fixed list of ids that is already in the wanted order.
fn paged_ids<'a>(ids: Vec<i64>, fetch: impl Fn(&[i64]) -> Result<Vec<FileRow>> + 'a) -> impl FnMut() -> Result<Option<FileRow>> + 'a {
    let mut buf: VecDeque<FileRow> = VecDeque::new();
    let mut pos = 0usize;
    move || {
        while buf.is_empty() && pos < ids.len() {
            let end = (pos + PAGE).min(ids.len());
            buf.extend(fetch(&ids[pos..end])?);
            pos = end;
        }
        Ok(buf.pop_front())
    }
}

fn paged<'a>(fetch: impl Fn(i64, usize) -> Result<Vec<FileRow>> + 'a) -> impl FnMut() -> Result<Option<FileRow>> + 'a {
    let mut buf: VecDeque<FileRow> = VecDeque::new();
    let mut after = 0i64;
    let mut done = false;
    move || {
        if buf.is_empty() && !done {
            let rows = fetch(after, PAGE)?;
            match rows.last() {
                Some(l) => after = l.id,
                None => done = true,
            }
            buf.extend(rows);
        }
        Ok(buf.pop_front())
    }
}

struct Reporter {
    cb: Option<ProgressFn>,
    last: Instant,
    errors: u64,
}

impl Reporter {
    fn emit(&mut self, phase: Phase, done: u64, total: u64, bytes_done: u64, bytes_total: u64, current: Option<String>, force: bool) {
        if let Some(cb) = &self.cb {
            if force || self.last.elapsed() >= Duration::from_millis(80) {
                self.last = Instant::now();
                cb(&Progress { phase, done, total, bytes_done, bytes_total, current, errors: self.errors });
            }
        }
    }
}

fn gf(r: &FileRow, distance: Option<u32>) -> GroupFile {
    GroupFile {
        file_id: r.id,
        path: r.path.clone(),
        size: r.size,
        mtime_ns: r.mtime_ns,
        physical: r.physical(),
        width: r.width,
        height: r.height,
        distance,
    }
}

enum HashRes {
    Ok(Hash32, u64, bool),
    Unstable,
    Fail(String),
    Cancelled,
}

fn hash_one(row: &FileRow, sc: &mut Scratch, cancel: &CancelToken, full: bool) -> HashRes {
    if cancel.is_cancelled() {
        return HashRes::Cancelled;
    }
    let before = match stat(&row.path) {
        Ok(s) => s,
        Err(e) => return HashRes::Fail(format!("cannot read: {e}")),
    };
    if before.size != row.size || before.mtime_ns != row.mtime_ns {
        return HashRes::Unstable;
    }
    let res = if full {
        hashing::full_hash(&row.path, &mut sc.a, cancel).map(|(h, n)| (h, n, true))
    } else {
        hashing::quick_hash(&row.path, row.size, &mut sc.a, cancel)
    };
    match res {
        Ok((h, n, is_full)) => match stat(&row.path) {
            Ok(after) if after == before => HashRes::Ok(h, n, is_full),
            _ => HashRes::Unstable,
        },
        Err(Error::Cancelled) => HashRes::Cancelled,
        Err(e) => HashRes::Fail(e.to_string()),
    }
}

pub fn run_scan(store: &Store, cfg: &ScanConfig, cancel: &CancelToken, progress: Option<ProgressFn>) -> Result<ScanOutcome> {
    let gen = store.next_generation()?;
    let mut out = ScanOutcome { scan_generation: gen, ..Default::default() };
    let mut rep = Reporter { cb: progress, last: Instant::now() - Duration::from_secs(1), errors: 0 };
    let res = run_inner(store, cfg, cancel, gen, &mut out, &mut rep);
    store.rollback();
    match res {
        Ok(()) => Ok(out),
        Err(Error::Cancelled) => {
            out.cancelled = true;
            out.exact_groups.clear();
            out.similar_groups.clear();
            Ok(out)
        }
        Err(e) => Err(e),
    }
}

fn push_issue(out: &mut ScanOutcome, rep: &mut Reporter, path: PathBuf, message: String) {
    rep.errors += 1;
    if out.issues.len() < MAX_ISSUES {
        out.issues.push(ScanIssue { path, message });
    }
}

fn run_inner(store: &Store, cfg: &ScanConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    // ---- 1. enumerate ----
    store.begin()?;
    let mut stats = ScanStats::default();
    let mut issues_buf: Vec<ScanIssue> = vec![];
    let mut since_commit = 0u32;
    let ws = {
        let rep_ptr = &mut *rep;
        let walk_res = walk::walk(
            cfg,
            cancel,
            |f: WalkedFile| {
                match store.upsert_walked(&f, gen)? {
                    Change::Added => stats.files_added += 1,
                    Change::Changed => stats.files_changed += 1,
                    Change::Unchanged => stats.files_unchanged += 1,
                }
                since_commit += 1;
                if since_commit >= 5000 {
                    store.commit()?;
                    store.begin()?;
                    since_commit = 0;
                }
                Ok(())
            },
            |issue| issues_buf.push(issue),
            |n, dir| rep_ptr.emit(Phase::Enumerate, n, 0, 0, 0, Some(dir.to_string_lossy().to_string()), false),
        );
        match walk_res {
            Ok(s) => s,
            Err(e) => {
                let _ = store.commit();
                return Err(e);
            }
        }
    };
    store.flush_seen(gen)?;
    store.commit()?;
    stats.files_seen = ws.files;
    stats.cloud_skipped = ws.cloud_skipped;
    for i in issues_buf {
        push_issue(out, rep, i.path, i.message);
    }
    rep.emit(Phase::Enumerate, ws.files, ws.files, 0, 0, None, true);

    // ---- 2. reconcile with previous scan (only after a COMPLETE enumeration) ----
    rep.emit(Phase::Reconcile, 0, 0, 0, 0, None, true);
    store.begin()?;
    let rec = store.reconcile(gen, &ws.roots_used, |p| ws.scope.as_ref().map(|s| s.contains_file(p)).unwrap_or(true))?;
    if cfg.full_verify {
        store.clear_hashes(gen)?;
    }
    store.commit()?;
    stats.files_missing = rec.missing.len() as u64;
    stats.files_renamed = rec.renamed;
    out.stats = stats;

    // ---- 3. identify physical files among same-size candidates ----
    {
        let want_lcn = cfg.physical_order;
        let (total, _) = store.identity_workload(gen, want_lcn)?;
        let mut done = 0u64;
        store.begin()?;
        let r = run_pool(
            cfg.io_threads,
            cancel,
            paged_ids(store.identity_order(gen, want_lcn)?, |ids| store.rows_by_ids(ids)),
            |row: FileRow, _sc| {
                let r = query_identity_ex(&row.path, want_lcn).map(|(i, lcn)| (i.key(), i.nlink, lcn));
                (row, r)
            },
            |(row, r)| {
                match r {
                    Ok((key, nlink, lcn)) => {
                        store.set_identity(row.id, &key, nlink, lcn)?;
                    }
                    Err(e) => {
                        push_issue(out, rep, row.path.clone(), format!("Cannot identify file: {e}"));
                        out.stats.unreadable += 1;
                    }
                }
                done += 1;
                rep.emit(Phase::Identify, done, total, 0, 0, Some(row.path.to_string_lossy().to_string()), false);
                Ok(())
            },
        );
        store.commit()?;
        r?;
        rep.emit(Phase::Identify, total, total, 0, 0, None, true);
    }

    // ---- 4. quick hash, 5a. read same-size candidates side by side (hash and prove in one read), 5b. full hash of the rest ----
    for full in [false, true] {
        if full {
            lockstep_stage(store, cfg, cancel, gen, out, rep)?;
        }
        let (phase, (total, bytes_total)) = if full { (Phase::FullHash, store.full_workload(gen)?) } else { (Phase::PartialHash, store.quick_workload(gen)?) };
        let mut done = 0u64;
        let mut bytes_done = 0u64;
        // (size, time, identity): names of one physical file are hashed once; same identity with another size or time is read on its own
        let mut seen_phys: HashSet<(u64, i64, String)> = HashSet::new();
        let fetch_full = full;
        store.begin()?;
        let r = {
            // hard disks: visit the candidates in the order they lie on the disk (one sweep instead of a seek per file)
            let mut pager: Box<dyn FnMut() -> Result<Option<FileRow>> + '_> = if cfg.physical_order {
                let mut order = if fetch_full { store.full_order(gen)? } else { store.quick_order(gen)? };
                order.sort_unstable();
                Box::new(paged_ids(order.into_iter().map(|(_, id)| id).collect(), move |ids| store.rows_by_ids(ids)))
            } else {
                Box::new(paged(move |after, n| if fetch_full { store.rows_needing_full(gen, after, n) } else { store.rows_needing_quick(gen, after, n) }))
            };
            // hard disks: the quick fingerprints are small reads, which the disk serves faster with more requests waiting (it reorders
            // them by position): 16 at a time read 1.3x more files per second than 4 (bench/final/30-cold-io-order.txt). Whole-file
            // reads keep the normal count, so that the head does not jump between many large files.
            let readers = if !full && cfg.physical_order { cfg.io_threads.max(16) } else { cfg.io_threads };
            run_pool(
                readers,
                cancel,
                || loop {
                    match pager()? {
                        None => return Ok(None),
                        Some(r) => {
                            if let Some(k) = &r.file_key {
                                if !seen_phys.insert((r.size, r.mtime_ns, k.clone())) {
                                    continue;
                                }
                            }
                            return Ok(Some(r));
                        }
                    }
                },
                |row: FileRow, sc| {
                    let r = hash_one(&row, sc, cancel, full);
                    (row, r)
                },
                |(row, r)| {
                    done += 1;
                    match r {
                        HashRes::Ok(h, n, is_full) => {
                            if full {
                                store.set_full(&row, gen, &h)?;
                            } else {
                                store.set_quick(&row, gen, &h, is_full)?;
                            }
                            out.stats.hashed_fresh += 1;
                            out.stats.bytes_read += n;
                            bytes_done += row.size;
                        }
                        HashRes::Unstable => {
                            store.invalidate_hashes(row.id)?;
                            out.stats.unstable += 1;
                            push_issue(out, rep, row.path.clone(), "Changed while it was being read; skipped".into());
                        }
                        HashRes::Fail(m) => {
                            out.stats.unreadable += 1;
                            push_issue(out, rep, row.path.clone(), m);
                        }
                        HashRes::Cancelled => {}
                    }
                    rep.emit(phase, done, total, bytes_done, bytes_total, Some(row.path.to_string_lossy().to_string()), false);
                    Ok(())
                },
            )
        };
        store.commit()?;
        r?;
        rep.emit(phase, total, total, bytes_total, bytes_total, None, true);
    }

    // ---- 6. verify and build exact groups ----
    build_exact_groups(store, cfg, cancel, gen, out, rep)?;

    // ---- 7. optional similarity (kept separate from exact) ----
    if let Some(sim) = &cfg.similarity {
        similarity_stage(store, cfg, sim, cancel, gen, out, rep)?;
    }
    if let Some(dc) = &cfg.doc_similarity {
        document_stage(store, cfg, dc, cancel, gen, out, rep)?;
    }
    if let Some(ac) = &cfg.audio_similarity {
        audio_stage(store, cfg, ac, cancel, gen, out, rep)?;
    }
    if let Some(vc) = &cfg.video_similarity {
        match cfg.ffmpeg.as_deref().filter(|p| p.is_file()) {
            Some(ff) => video_stage(store, cfg, ff, vc, cancel, gen, out, rep)?,
            None => push_issue(out, rep, PathBuf::from("ffmpeg.exe"), "FFmpeg was not found, so videos were not compared by what they show".into()),
        }
    }
    rep.emit(Phase::Finalize, 1, 1, 0, 0, None, true);
    Ok(())
}

struct LockRes {
    rows: Vec<FileRow>,
    /// (representative row of each physical file, its hash) for the files read to the end without changing
    hashes: Vec<(FileRow, Hash32)>,
    /// sets of representative indexes that are byte-for-byte identical
    identical: Vec<Vec<usize>>,
    reps: Vec<FileRow>,
    problems: Vec<(PathBuf, String, bool)>,
    bytes: u64,
}

/// Large same-size files with equal quick fingerprints are read side by side: one read per file gives both its full hash and the
/// proof that it is byte-for-byte identical to the others (`hashing::lockstep`). Groups too large for that, and groups with a cached
/// hash, are left to the ordinary full-hash and verify steps.
fn lockstep_stage(store: &Store, cfg: &ScanConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    let mut groups = store.lockstep_groups(gen, hashing::LOCKSTEP_MAX)?;
    if groups.is_empty() {
        return Ok(());
    }
    if cfg.physical_order {
        groups.sort_unstable_by_key(|g| g.0);
    }
    let total = groups.len() as u64;
    let bytes_total: u64 = groups.iter().map(|g| g.1).sum();
    let (mut done, mut bytes_done) = (0u64, 0u64);
    let mut it = groups.into_iter();
    store.begin()?;
    let r = run_pool(
        cfg.io_threads,
        cancel,
        || -> Result<Option<Vec<FileRow>>> {
            match it.next() {
                None => Ok(None),
                Some((_, size, quick)) => Ok(Some(store.quick_group_rows(gen, size, &quick)?)),
            }
        },
        |rows: Vec<FileRow>, _sc| {
            let mut res = LockRes { rows: vec![], hashes: vec![], identical: vec![], reps: vec![], problems: vec![], bytes: 0 };
            let mut seen: HashSet<String> = HashSet::new();
            let mut befores = vec![];
            for r in &rows {
                if !seen.insert(format!("{}@{}", r.physical(), r.mtime_ns)) {
                    continue;
                }
                match stat(&r.path) {
                    Ok(s) if s.size == r.size && s.mtime_ns == r.mtime_ns => {
                        befores.push(s);
                        res.reps.push(r.clone());
                    }
                    Ok(_) => res.problems.push((r.path.clone(), "Changed since it was listed; skipped".into(), true)),
                    Err(e) => res.problems.push((r.path.clone(), format!("cannot read: {e}"), false)),
                }
            }
            res.rows = rows;
            if res.reps.len() < 2 || cancel.is_cancelled() {
                return res;
            }
            let paths: Vec<&std::path::Path> = res.reps.iter().map(|r| r.path.as_path()).collect();
            let size = res.reps[0].size;
            match hashing::lockstep(&paths, size, cancel) {
                Ok(ls) => {
                    res.bytes = ls.bytes;
                    let mut bad: HashSet<usize> = HashSet::new();
                    for (i, msg) in ls.failed {
                        bad.insert(i);
                        res.problems.push((res.reps[i].path.clone(), msg, false));
                    }
                    // a file that changed while it was read proves nothing
                    for (i, before) in befores.iter().enumerate() {
                        if !bad.contains(&i) && stat(&res.reps[i].path).ok().as_ref() != Some(before) {
                            bad.insert(i);
                            res.problems.push((res.reps[i].path.clone(), "Changed while it was being read; skipped".into(), true));
                        }
                    }
                    for (i, h) in ls.hashes.into_iter().enumerate() {
                        if let (Some(h), false) = (h, bad.contains(&i)) {
                            res.hashes.push((res.reps[i].clone(), h));
                        }
                    }
                    res.identical = ls.identical.into_iter().map(|set| set.into_iter().filter(|i| !bad.contains(i)).collect::<Vec<_>>()).filter(|s| s.len() > 1).collect();
                }
                Err(Error::Cancelled) => {}
                Err(e) => res.problems.push((res.reps[0].path.clone(), e.to_string(), false)),
            }
            res
        },
        |r: LockRes| {
            done += 1;
            bytes_done += r.reps.first().map(|x| x.size).unwrap_or(0);
            out.stats.bytes_read += r.bytes;
            for (row, h) in &r.hashes {
                store.set_full(row, gen, h)?;
                out.stats.hashed_fresh += 1;
            }
            for set in &r.identical {
                let physicals: HashSet<(String, i64)> = set.iter().map(|&i| (r.reps[i].physical(), r.reps[i].mtime_ns)).collect();
                let members: Vec<&FileRow> = r.rows.iter().filter(|x| physicals.contains(&(x.physical(), x.mtime_ns))).collect();
                let group = members.iter().map(|x| x.id).min().unwrap_or(0);
                for m in members {
                    store.set_proof(m.id, group, gen)?;
                }
            }
            for (p, m, unstable) in &r.problems {
                if *unstable {
                    out.stats.unstable += 1;
                } else {
                    out.stats.unreadable += 1;
                }
                push_issue(out, rep, p.clone(), m.clone());
            }
            rep.emit(Phase::FullHash, done, total, bytes_done, bytes_total, r.reps.first().map(|x| x.path.to_string_lossy().to_string()), false);
            Ok(())
        },
    );
    store.commit()?;
    r?;
    Ok(())
}

struct VerifyRes {
    size: u64,
    hash: Hash32,
    /// Byte-identical classes, and whether a class relies on a proof from an earlier scan.
    classes: Vec<(Vec<FileRow>, bool)>,
    /// (row, proof number, scan that proved it) to store.
    proofs: Vec<(i64, i64, i64)>,
    dropped: Vec<(PathBuf, String)>,
    bytes: u64,
    error: Option<String>,
    all_fresh: bool,
}

fn build_exact_groups(store: &Store, cfg: &ScanConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    let classes = store.exact_classes(gen)?;
    let total = classes.len() as u64;
    let bytes_total: u64 = classes.iter().map(|(s, _)| *s).sum();
    let mut it = classes.into_iter();
    let mut done = 0u64;
    let mut bytes_done = 0u64;
    let mut results: Vec<VerifyRes> = vec![];
    store.begin()?;
    let verified = run_pool(
        cfg.io_threads,
        cancel,
        || -> Result<Option<(u64, Hash32, Vec<FileRow>, bool)>> {
            match it.next() {
                None => Ok(None),
                Some((size, hash)) => {
                    let rows = store.class_rows(gen, size, &hash)?;
                    let fresh = store.class_all_fresh(gen, size, &hash)?;
                    Ok(Some((size, hash, rows, fresh)))
                }
            }
        },
        |(size, hash, rows, fresh): (u64, Hash32, Vec<FileRow>, bool), sc: &mut Scratch| {
            let mut res = VerifyRes { size, hash, classes: vec![], proofs: vec![], dropped: vec![], bytes: 0, error: None, all_fresh: fresh };
            if cancel.is_cancelled() {
                return res;
            }
            let mut by_phys: BTreeMap<String, Vec<FileRow>> = BTreeMap::new();
            for r in rows {
                match stat(&r.path) {
                    Ok(s) if s.size == r.size && s.mtime_ns == r.mtime_ns => by_phys.entry(r.physical()).or_default().push(r),
                    Ok(_) => res.dropped.push((r.path.clone(), "Changed since it was listed; left out of the group".into())),
                    Err(e) => res.dropped.push((r.path.clone(), format!("No longer readable: {e}"))),
                }
            }
            let physicals: Vec<Vec<FileRow>> = by_phys.into_values().collect();
            if !cfg.verify_bytes {
                if physicals.len() > 1 {
                    res.classes.push((physicals.into_iter().flatten().collect(), false));
                }
                return res;
            }
            // Files proven identical to each other in an earlier scan, and unchanged since (a change clears the proof), start as one
            // class and are not read again. Everything else is compared with one member of a class, so a new copy of a known group
            // costs one comparison, not one per member.
            let mut proven: BTreeMap<i64, Vec<Vec<FileRow>>> = BTreeMap::new();
            let mut rest: Vec<Vec<FileRow>> = vec![];
            for p in physicals {
                match p.iter().find_map(|r| r.vfy_group) {
                    Some(g) => proven.entry(g).or_default().push(p),
                    None => rest.push(p),
                }
            }
            // (members, relies on an earlier proof, ids of the rows that were part of that earlier proof)
            let mut pending: Vec<(Vec<Vec<FileRow>>, bool)> = proven
                .into_values()
                .map(|m| {
                    // proven in this very scan (side-by-side reading) counts as a comparison now, not as an earlier proof
                    let earlier = m.len() > 1 && m.iter().flatten().any(|r| r.vfy_gen != Some(gen));
                    (m, earlier)
                })
                .collect();
            pending.extend(rest.into_iter().map(|p| (vec![p], false)));
            let mut classes: Vec<(Vec<Vec<FileRow>>, bool, HashSet<i64>)> = vec![];
            'outer: for (members, earlier) in pending {
                let carried: HashSet<i64> = if earlier { members.iter().flatten().map(|r| r.id).collect() } else { HashSet::new() };
                for c in classes.iter_mut() {
                    match files_identical(&c.0[0][0].path, &members[0][0].path, &mut sc.a, &mut sc.b, cancel) {
                        Ok((true, n)) => {
                            res.bytes += n;
                            c.0.extend(members);
                            c.1 |= earlier;
                            c.2.extend(carried);
                            continue 'outer;
                        }
                        Ok((false, n)) => res.bytes += n,
                        Err(Error::Cancelled) => return res,
                        Err(e) => {
                            res.error = Some(e.to_string());
                            continue 'outer;
                        }
                    }
                }
                classes.push((members, earlier, carried));
            }
            for (members, earlier, carried) in classes.into_iter().filter(|c| c.0.len() > 1) {
                let rows: Vec<FileRow> = members.into_iter().flatten().collect();
                let group = rows.iter().map(|r| r.id).min().unwrap_or(0);
                for r in &rows {
                    // rows inside an earlier proof keep the scan that proved them; the others were compared just now
                    let proved = if carried.contains(&r.id) { r.vfy_gen.unwrap_or(gen) } else { gen };
                    if r.vfy_group != Some(group) || r.vfy_gen != Some(proved) {
                        res.proofs.push((r.id, group, proved));
                    }
                }
                res.classes.push((rows, earlier));
            }
            res
        },
        |r: VerifyRes| {
            done += 1;
            bytes_done += r.size;
            for &(id, group, proved) in &r.proofs {
                store.set_proof(id, group, proved)?;
            }
            out.stats.bytes_read += r.bytes;
            for (p, m) in &r.dropped {
                out.stats.unstable += 1;
                push_issue(out, rep, p.clone(), m.clone());
            }
            if let Some(e) = &r.error {
                push_issue(out, rep, PathBuf::new(), format!("Could not confirm a group: {e}"));
            }
            results.push(r);
            rep.emit(Phase::Verify, done, total, bytes_done, bytes_total, None, false);
            Ok(())
        },
    );
    store.commit()?;
    verified?;
    rep.emit(Phase::Verify, total, total, bytes_total, bytes_total, None, true);

    let mut groups = vec![];
    for r in results {
        for (rows, earlier) in r.classes {
            let phys: HashSet<String> = rows.iter().map(|x| x.physical()).collect();
            if phys.len() < 2 {
                continue;
            }
            let verification = match (cfg.verify_bytes, earlier) {
                (false, _) => Verification::HashOnly,
                (true, true) => {
                    out.stats.groups_proven_earlier += 1;
                    Verification::VerifiedEarlier
                }
                (true, false) => Verification::ByteIdentical,
            };
            if !r.all_fresh {
                out.stats.hashed_cached += rows.len() as u64;
            }
            groups.push(ExactGroup {
                id: 0,
                size: r.size,
                hash_hex: hex(&r.hash),
                verification,
                recoverable_bytes: (phys.len() as u64 - 1) * r.size,
                files: rows.iter().map(|x| gf(x, None)).collect(),
            });
        }
    }
    groups.sort_by(|a, b| b.recoverable_bytes.cmp(&a.recoverable_bytes).then_with(|| a.files[0].path.cmp(&b.files[0].path)));
    for (i, g) in groups.iter_mut().enumerate() {
        g.id = i as u64 + 1;
    }
    out.exact_groups = groups;
    Ok(())
}

enum ImgRes {
    Ok(crate::store::ImageInfo),
    Fail(String),
    Unstable,
    Cancelled,
}

enum DocRes {
    Ok(docsim::DocPrint),
    Short,
    Unsupported,
    Fail(String),
    Unstable,
    Cancelled,
}

/// Read the text of the scan's documents, fingerprint it, and group documents that say (nearly) the same.
fn document_stage(store: &Store, cfg: &ScanConfig, dc: &DocSimilarityConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    let (total, bytes_total) = store.doc_workload(gen)?;
    let helper = cfg.text_helper.clone();
    let (mut done, mut bytes_done) = (0u64, 0u64);
    store.begin()?;
    let r = run_pool(
        cfg.cpu_threads,
        cancel,
        paged(|after, n| store.rows_needing_doc(gen, after, n)),
        |row: FileRow, _sc| {
            if cancel.is_cancelled() {
                return (row, DocRes::Cancelled);
            }
            if !doctext::supports(&row.path) {
                return (row, DocRes::Unsupported);
            }
            let before = stat(&row.path).ok();
            let res = match doctext::extract_text_isolated(&row.path, helper.as_deref()) {
                Ok(text) => match (before, stat(&row.path)) {
                    (Some(b), Ok(a)) if b == a && b.size == row.size && b.mtime_ns == row.mtime_ns => match docsim::fingerprint(&text) {
                        Some(p) => DocRes::Ok(p),
                        None => DocRes::Short,
                    },
                    _ => DocRes::Unstable,
                },
                Err(e) => DocRes::Fail(e.to_string()),
            };
            (row, res)
        },
        |(row, res)| {
            done += 1;
            bytes_done += row.size;
            match res {
                DocRes::Ok(p) => {
                    store.set_doc(row.id, 1, Some(&p))?;
                    out.stats.docs_read += 1;
                }
                DocRes::Short => {
                    store.set_doc(row.id, 2, None)?;
                    out.stats.docs_short += 1;
                }
                DocRes::Unsupported => {
                    store.set_doc(row.id, 3, None)?;
                    out.stats.docs_unsupported += 1;
                }
                DocRes::Fail(m) => {
                    store.set_doc(row.id, 4, None)?;
                    out.stats.docs_failed += 1;
                    push_issue(out, rep, row.path.clone(), m);
                }
                DocRes::Unstable => {
                    out.stats.unstable += 1;
                    push_issue(out, rep, row.path.clone(), "Changed while it was being read; skipped".into());
                }
                DocRes::Cancelled => {}
            }
            rep.emit(Phase::Documents, done, total, bytes_done, bytes_total, Some(row.path.to_string_lossy().to_string()), false);
            Ok(())
        },
    );
    store.commit()?;
    r?;
    rep.emit(Phase::Documents, total, total, bytes_total, bytes_total, None, true);

    let items: Vec<docsim::DocItem> = store.doc_inputs(gen)?.into_iter().map(|(id, print)| docsim::DocItem { id, print }).collect();
    let groups = docsim::find_groups(&items, dc.min_percent, cancel)?;
    rep.emit(Phase::Match, items.len() as u64, items.len() as u64, 0, 0, None, true);
    for g in groups {
        let mut files = vec![];
        for &m in &g.members {
            if let Some(row) = store.file_by_id(items[m].id)? {
                files.push(gf(&row, None));
            }
        }
        if files.len() > 1 {
            out.similar_groups.push(SimilarGroup { id: 0, threshold: dc.min_percent as u32, max_distance: 0, files, basis: SimilarBasis::Text, text_percent: Some(g.min_percent), audio_percent: None, video_percent: None });
        }
    }
    for (i, g) in out.similar_groups.iter_mut().enumerate() {
        g.id = i as u64 + 1;
    }
    Ok(())
}

enum AudRes {
    Ok(audio::AudioPrint),
    Short,
    Unsupported,
    Fail(String),
    Unstable,
    Cancelled,
}

/// Decode and fingerprint the scan's audio files, then group tracks that are the same recording.
fn audio_stage(store: &Store, cfg: &ScanConfig, ac: &AudioSimilarityConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    let (total, bytes_total) = store.audio_workload(gen)?;
    let (mut done, mut bytes_done) = (0u64, 0u64);
    store.begin()?;
    let r = run_pool(
        cfg.cpu_threads,
        cancel,
        paged(|after, n| store.rows_needing_audio(gen, after, n)),
        |row: FileRow, _sc| {
            if cancel.is_cancelled() {
                return (row, AudRes::Cancelled);
            }
            let before = stat(&row.path).ok();
            let res = match audio::fingerprint_file(&row.path) {
                Ok(p) => match (before, stat(&row.path)) {
                    (Some(b), Ok(a)) if b == a && b.size == row.size && b.mtime_ns == row.mtime_ns => AudRes::Ok(p),
                    _ => AudRes::Unstable,
                },
                Err(audio::AudioError::TooShort) => AudRes::Short,
                Err(audio::AudioError::Unsupported) => AudRes::Unsupported,
                Err(e) => AudRes::Fail(e.to_string()),
            };
            (row, res)
        },
        |(row, res)| {
            done += 1;
            bytes_done += row.size;
            match res {
                AudRes::Ok(p) => {
                    store.set_audio(row.id, 1, Some(&p))?;
                    out.stats.audio_read += 1;
                }
                AudRes::Short => {
                    store.set_audio(row.id, 2, None)?;
                    out.stats.audio_short += 1;
                }
                AudRes::Unsupported => {
                    store.set_audio(row.id, 3, None)?;
                    out.stats.audio_unsupported += 1;
                }
                AudRes::Fail(m) => {
                    store.set_audio(row.id, 4, None)?;
                    out.stats.audio_failed += 1;
                    push_issue(out, rep, row.path.clone(), m);
                }
                AudRes::Unstable => {
                    out.stats.unstable += 1;
                    push_issue(out, rep, row.path.clone(), "Changed while it was being read; skipped".into());
                }
                AudRes::Cancelled => {}
            }
            rep.emit(Phase::Audio, done, total, bytes_done, bytes_total, Some(row.path.to_string_lossy().to_string()), false);
            Ok(())
        },
    );
    store.commit()?;
    r?;
    rep.emit(Phase::Audio, total, total, bytes_total, bytes_total, None, true);

    let items: Vec<audio::AudioItem> = store.audio_inputs(gen)?.into_iter().map(|(id, print)| audio::AudioItem { id, print }).collect();
    let groups = audio::find_groups(&items, ac.min_percent, cancel)?;
    rep.emit(Phase::Match, items.len() as u64, items.len() as u64, 0, 0, None, true);
    for g in groups {
        let mut files = vec![];
        for &m in &g.members {
            if let Some(row) = store.file_by_id(items[m].id)? {
                files.push(gf(&row, None));
            }
        }
        if files.len() > 1 {
            out.similar_groups.push(SimilarGroup { id: 0, threshold: ac.min_percent as u32, max_distance: 0, files, basis: SimilarBasis::Audio, text_percent: None, audio_percent: Some(g.min_percent), video_percent: None });
        }
    }
    for (i, g) in out.similar_groups.iter_mut().enumerate() {
        g.id = i as u64 + 1;
    }
    Ok(())
}

enum VidRes {
    Ok(video::VideoPrint),
    Short,
    Fail(String),
    Unstable,
    Cancelled,
}

/// Look at the scan's videos with FFmpeg and group the ones that are the same video.
#[allow(clippy::too_many_arguments)]
fn video_stage(store: &Store, cfg: &ScanConfig, ffmpeg: &std::path::Path, vc: &VideoSimilarityConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    let (total, bytes_total) = store.video_workload(gen)?;
    let (mut done, mut bytes_done) = (0u64, 0u64);
    store.begin()?;
    let r = run_pool(
        cfg.cpu_threads,
        cancel,
        paged(|after, n| store.rows_needing_video(gen, after, n)),
        |row: FileRow, _sc| {
            if cancel.is_cancelled() {
                return (row, VidRes::Cancelled);
            }
            let before = stat(&row.path).ok();
            let res = match video::fingerprint_file(ffmpeg, &row.path) {
                Ok(p) => match (before, stat(&row.path)) {
                    (Some(b), Ok(a)) if b == a && b.size == row.size && b.mtime_ns == row.mtime_ns => VidRes::Ok(p),
                    _ => VidRes::Unstable,
                },
                Err(video::VideoError::TooShort) => VidRes::Short,
                Err(e) => VidRes::Fail(e.to_string()),
            };
            (row, res)
        },
        |(row, res)| {
            done += 1;
            bytes_done += row.size;
            match res {
                VidRes::Ok(p) => {
                    store.set_video(row.id, 1, Some(&p))?;
                    out.stats.video_read += 1;
                }
                VidRes::Short => {
                    store.set_video(row.id, 2, None)?;
                    out.stats.video_short += 1;
                }
                VidRes::Fail(m) => {
                    store.set_video(row.id, 4, None)?;
                    out.stats.video_failed += 1;
                    push_issue(out, rep, row.path.clone(), m);
                }
                VidRes::Unstable => {
                    out.stats.unstable += 1;
                    push_issue(out, rep, row.path.clone(), "Changed while it was being read; skipped".into());
                }
                VidRes::Cancelled => {}
            }
            rep.emit(Phase::Video, done, total, bytes_done, bytes_total, Some(row.path.to_string_lossy().to_string()), false);
            Ok(())
        },
    );
    store.commit()?;
    r?;
    rep.emit(Phase::Video, total, total, bytes_total, bytes_total, None, true);

    let items: Vec<video::VideoItem> = store.video_inputs(gen)?.into_iter().map(|(id, print)| video::VideoItem { id, print }).collect();
    let groups = video::find_groups(&items, vc.min_percent, cancel)?;
    rep.emit(Phase::Match, items.len() as u64, items.len() as u64, 0, 0, None, true);
    for g in groups {
        let mut files = vec![];
        for &m in &g.members {
            if let Some(row) = store.file_by_id(items[m].id)? {
                files.push(gf(&row, None));
            }
        }
        if files.len() > 1 {
            out.similar_groups.push(SimilarGroup { id: 0, threshold: vc.min_percent as u32, max_distance: 0, files, basis: SimilarBasis::Video, text_percent: None, audio_percent: None, video_percent: Some(g.min_percent) });
        }
    }
    for (i, g) in out.similar_groups.iter_mut().enumerate() {
        g.id = i as u64 + 1;
    }
    Ok(())
}

fn similarity_stage(store: &Store, cfg: &ScanConfig, sim: &SimilarityConfig, cancel: &CancelToken, gen: i64, out: &mut ScanOutcome, rep: &mut Reporter) -> Result<()> {
    let (total, bytes_total) = store.image_workload(gen)?;
    let mut done = 0u64;
    let mut bytes_done = 0u64;
    store.begin()?;
    let r = run_pool(
        cfg.cpu_threads,
        cancel,
        paged(|after, n| store.rows_needing_image(gen, after, n)),
        |row: FileRow, _sc| {
            if cancel.is_cancelled() {
                return (row, ImgRes::Cancelled);
            }
            let before = stat(&row.path).ok();
            let res = match imaging::analyze(&row.path) {
                Ok(info) => match (before, stat(&row.path)) {
                    (Some(b), Ok(a)) if b == a && b.size == row.size && b.mtime_ns == row.mtime_ns => ImgRes::Ok(info),
                    _ => ImgRes::Unstable,
                },
                Err(e) => ImgRes::Fail(e.to_string()),
            };
            (row, res)
        },
        |(row, res)| {
            done += 1;
            bytes_done += row.size;
            match res {
                ImgRes::Ok(info) => store.set_image_info(row.id, &info)?,
                ImgRes::Fail(m) => {
                    store.set_decode_error(row.id, &m)?;
                    out.stats.decode_failed += 1;
                }
                ImgRes::Unstable => {
                    out.stats.unstable += 1;
                    push_issue(out, rep, row.path.clone(), "Changed while it was being read; skipped".into());
                }
                ImgRes::Cancelled => {}
            }
            rep.emit(Phase::Decode, done, total, bytes_done, bytes_total, Some(row.path.to_string_lossy().to_string()), false);
            Ok(())
        },
    );
    store.commit()?;
    r?;
    rep.emit(Phase::Decode, total, total, bytes_total, bytes_total, None, true);

    let inputs = store.similarity_inputs(gen)?;
    let items: Vec<Item> = inputs.into_iter().map(|(id, dhash, sig)| Item { id, dhash, sig }).collect();
    let pool = rayon::ThreadPoolBuilder::new().num_threads(cfg.cpu_threads.max(1)).build().map_err(|e| Error::Other(e.to_string()))?;
    let groups = pool.install(|| similar::find_groups(&items, sim, cancel, |d, t| rep.emit(Phase::Match, d, t, 0, 0, None, false)))?;
    rep.emit(Phase::Match, items.len() as u64, items.len() as u64, 0, 0, None, true);

    let mut sg = vec![];
    for g in groups {
        let mut files = vec![];
        for (k, &m) in g.members.iter().enumerate() {
            if let Some(row) = store.file_by_id(items[m as usize].id)? {
                files.push(gf(&row, Some(g.distance_to_leader[k])));
            }
        }
        if files.len() > 1 {
            sg.push(SimilarGroup { id: 0, threshold: sim.threshold, max_distance: g.max_distance, files, basis: SimilarBasis::Picture, text_percent: None, audio_percent: None, video_percent: None });
        }
    }
    for (i, g) in sg.iter_mut().enumerate() {
        g.id = i as u64 + 1;
    }
    out.similar_groups = sg;
    let _ = identity::ATTR_DIRECTORY;
    let _ = Arc::new(0);
    Ok(())
}
