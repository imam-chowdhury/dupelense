//! Physical file identity and cheap metadata on Windows.
//! The only `unsafe` in the engine lives in `query_identity`: one FFI call on an owned, valid handle.

use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE_POINT: u32 = 0x400;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x40000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x400000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
const EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;

/// 100-ns FILETIME ticks (since 1601) to nanoseconds since the Unix epoch.
pub fn filetime_to_unix_ns(ticks: u64) -> i64 {
    ((ticks as i128 - EPOCH_DIFF_100NS as i128) * 100) as i64
}

pub fn is_cloud_placeholder(attrs: u32) -> bool {
    attrs & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub volume_serial: u32,
    pub file_index: u64,
    pub nlink: u32,
}

impl Identity {
    pub fn key(&self) -> String {
        format!("{:08x}:{:016x}", self.volume_serial, self.file_index)
    }
}

pub fn query_identity(path: &Path) -> io::Result<Identity> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let f = OpenOptions::new()
        .access_mode(0)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `f` owns a valid open handle for the duration of the call and `info` is a valid out-pointer.
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Identity {
        volume_serial: info.dwVolumeSerialNumber,
        file_index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        nlink: info.nNumberOfLinks,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub size: u64,
    pub mtime_ns: i64,
    pub attrs: u32,
}

pub fn stat(path: &Path) -> io::Result<Stat> {
    let m = std::fs::metadata(path)?;
    Ok(Stat { size: m.len(), mtime_ns: filetime_to_unix_ns(m.last_write_time()), attrs: m.file_attributes() })
}

pub fn open_for_read(path: &Path) -> io::Result<std::fs::File> {
    // FILE_FLAG_SEQUENTIAL_SCAN; share with everyone so we never block (or get blocked by) other programs.
    OpenOptions::new().read(true).share_mode(SHARE_ALL).custom_flags(0x0800_0000).open(path)
}

/// Normalise to a comparison key: strip `\\?\`, forward slashes to back, lower-case, no trailing separator.
pub fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let mut k = s.replace('/', "\\").to_lowercase();
    while k.len() > 3 && k.ends_with('\\') {
        k.pop();
    }
    k
}
