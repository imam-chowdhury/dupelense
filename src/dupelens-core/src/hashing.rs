//! Streaming content hashes and byte comparison using reusable bounded buffers.

use crate::identity::open_for_read;
use crate::{CancelToken, Error, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const BUF_SIZE: usize = 1 << 20;
const BLOCK: u64 = 64 * 1024;

pub type Hash32 = [u8; 32];

pub fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_full(f: &mut std::fs::File, buf: &mut [u8], path: &Path) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Error::io(path, e)),
        }
    }
    Ok(n)
}

/// Full-content BLAKE3. Returns (hash, bytes_read). Checks cancellation once per buffer.
pub fn full_hash(path: &Path, buf: &mut [u8], cancel: &CancelToken) -> Result<(Hash32, u64)> {
    let mut f = open_for_read(path).map_err(|e| Error::io(path, e))?;
    let mut h = blake3::Hasher::new();
    let mut total = 0u64;
    loop {
        cancel.check()?;
        let n = read_full(&mut f, buf, path)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
        if n < buf.len() {
            break;
        }
    }
    Ok((*h.finalize().as_bytes(), total))
}

/// Cheap candidate filter. Returns (hash, bytes_read, is_full_content_hash).
/// For files up to two blocks this IS the full hash; larger files hash the size plus the first,
/// middle and last 64 KiB. A partial hash can only REJECT equality, never prove it.
pub fn quick_hash(path: &Path, size: u64, buf: &mut [u8], cancel: &CancelToken) -> Result<(Hash32, u64, bool)> {
    if size <= 2 * BLOCK {
        let (h, n) = full_hash(path, buf, cancel)?;
        return Ok((h, n, true));
    }
    cancel.check()?;
    let mut f = open_for_read(path).map_err(|e| Error::io(path, e))?;
    let mut h = blake3::Hasher::new();
    h.update(&size.to_le_bytes());
    let mut read = 0u64;
    for off in [0, (size / 2).saturating_sub(BLOCK / 2), size - BLOCK] {
        f.seek(SeekFrom::Start(off)).map_err(|e| Error::io(path, e))?;
        let n = read_full(&mut f, &mut buf[..BLOCK as usize], path)?;
        h.update(&buf[..n]);
        read += n as u64;
    }
    Ok((*h.finalize().as_bytes(), read, false))
}

/// Byte-for-byte comparison, streaming. Returns (identical, bytes_read).
pub fn files_identical(a: &Path, b: &Path, ba: &mut [u8], bb: &mut [u8], cancel: &CancelToken) -> Result<(bool, u64)> {
    debug_assert_eq!(ba.len(), bb.len());
    let mut fa = open_for_read(a).map_err(|e| Error::io(a, e))?;
    let mut fb = open_for_read(b).map_err(|e| Error::io(b, e))?;
    let mut total = 0u64;
    loop {
        cancel.check()?;
        let na = read_full(&mut fa, ba, a)?;
        let nb = read_full(&mut fb, bb, b)?;
        total += (na + nb) as u64;
        if na != nb || ba[..na] != bb[..nb] {
            return Ok((false, total));
        }
        if na < ba.len() {
            return Ok((true, total));
        }
    }
}

/// Most files read together by `lockstep`.
pub const LOCKSTEP_MAX: usize = 16;
/// Memory for one `lockstep` run, shared by its files.
const LOCKSTEP_MEMORY: usize = 4 << 20;

/// What reading a group of same-size files together found.
pub struct Lockstep {
    /// Full-content hash of every file that could be read to the end (None: see `failed`).
    pub hashes: Vec<Option<Hash32>>,
    /// Sets (indexes into the input, at least two each) whose files are byte-for-byte identical.
    pub identical: Vec<Vec<usize>>,
    pub failed: Vec<(usize, String)>,
    pub bytes: u64,
}

/// Reads files of the same `size` side by side, chunk by chunk: every file is hashed and, at the same time, compared with the others,
/// so files that stay equal to the end are PROVEN identical with one read each (hashing first and comparing afterwards reads every
/// duplicate twice). A file that differs from all the others is still read to the end, so that its hash can be kept.
pub fn lockstep(paths: &[&Path], size: u64, cancel: &CancelToken) -> Result<Lockstep> {
    let n = paths.len();
    let chunk = (LOCKSTEP_MEMORY / n.max(1)).clamp(64 * 1024, BUF_SIZE);
    let mut failed: Vec<(usize, String)> = vec![];
    let mut files: Vec<Option<std::fs::File>> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| match open_for_read(p) {
            Ok(f) => Some(f),
            Err(e) => {
                failed.push((i, format!("cannot read: {e}")));
                None
            }
        })
        .collect();
    let mut hashers: Vec<blake3::Hasher> = (0..n).map(|_| blake3::Hasher::new()).collect();
    let mut bufs: Vec<Vec<u8>> = (0..n).map(|_| vec![0u8; chunk]).collect();
    let mut sets: Vec<Vec<usize>> = vec![(0..n).filter(|&i| files[i].is_some()).collect()];
    let (mut done, mut bytes) = (0u64, 0u64);
    while done < size {
        cancel.check()?;
        let want = chunk.min((size - done) as usize);
        for i in 0..n {
            let Some(f) = files[i].as_mut() else { continue };
            match read_full(f, &mut bufs[i][..want], paths[i]) {
                Ok(k) if k == want => {
                    hashers[i].update(&bufs[i][..want]);
                    bytes += k as u64;
                }
                Ok(_) => {
                    failed.push((i, "Changed while it was being read; skipped".into()));
                    files[i] = None;
                }
                Err(e) => {
                    failed.push((i, e.to_string()));
                    files[i] = None;
                }
            }
        }
        let mut next: Vec<Vec<usize>> = vec![];
        for set in sets {
            let set: Vec<usize> = set.into_iter().filter(|&i| files[i].is_some()).collect();
            if set.len() < 2 {
                continue;
            }
            let mut parts: Vec<Vec<usize>> = vec![];
            for i in set {
                match parts.iter_mut().find(|p| bufs[p[0]][..want] == bufs[i][..want]) {
                    Some(p) => p.push(i),
                    None => parts.push(vec![i]),
                }
            }
            next.extend(parts.into_iter().filter(|p| p.len() > 1));
        }
        sets = next;
        done += want as u64;
    }
    let hashes = (0..n).map(|i| files[i].is_some().then(|| *hashers[i].finalize().as_bytes())).collect();
    Ok(Lockstep { hashes, identical: sets, failed, bytes })
}
