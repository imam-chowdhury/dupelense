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
