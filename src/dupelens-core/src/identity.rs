//! Physical file identity and cheap metadata on Windows.
//! `unsafe` here: `query_identity_ex` makes two FFI calls (GetFileInformationByHandle, and optionally one IOCTL that asks where
//! the file starts on the disk) on an owned, valid handle.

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
    query_identity_ex(path, false).map(|(i, _)| i)
}

/// First cluster of the file on its volume (0 = unknown: small files stored inside the MFT, non-NTFS, network shares).
/// Visiting files in this order turns random head movement on a hard disk into one sweep.
fn first_cluster(h: windows_sys::Win32::Foundation::HANDLE) -> i64 {
    use windows_sys::Win32::System::Ioctl::{FSCTL_GET_RETRIEVAL_POINTERS, STARTING_VCN_INPUT_BUFFER};
    use windows_sys::Win32::System::IO::DeviceIoControl;
    let input = STARTING_VCN_INPUT_BUFFER { StartingVcn: 0 };
    let mut out = [0u8; 256];
    let mut ret = 0u32;
    // SAFETY: `h` is a valid open handle for the duration of the call; the pointers reference live locals of the sizes passed.
    let ok = unsafe {
        DeviceIoControl(h, FSCTL_GET_RETRIEVAL_POINTERS, &input as *const _ as *const _, std::mem::size_of_val(&input) as u32, out.as_mut_ptr().cast(), out.len() as u32, &mut ret, std::ptr::null_mut())
    };
    // ERROR_MORE_DATA still fills the first extent. Layout: u32 count, 4 pad, i64 starting VCN, then {i64 next VCN, i64 LCN} per extent.
    if ok == 0 && ret < 32 || ret < 32 {
        return 0;
    }
    let count = u32::from_le_bytes(out[0..4].try_into().unwrap());
    if count == 0 {
        return 0;
    }
    i64::from_le_bytes(out[24..32].try_into().unwrap()).max(0)
}

/// Identity plus (when `want_lcn`) the file's first cluster, from one open handle.
pub fn query_identity_ex(path: &Path, want_lcn: bool) -> io::Result<(Identity, i64)> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let f = OpenOptions::new()
        .access_mode(if want_lcn { 0x80 } else { 0 }) // FILE_READ_ATTRIBUTES is needed to ask where the file lives
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `f` owns a valid open handle for the duration of the call and `info` is a valid out-pointer.
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let lcn = if want_lcn { first_cluster(f.as_raw_handle() as _) } else { 0 };
    Ok((
        Identity {
            volume_serial: info.dwVolumeSerialNumber,
            file_index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
            nlink: info.nNumberOfLinks,
        },
        lcn,
    ))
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
