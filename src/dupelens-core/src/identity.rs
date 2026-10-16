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

/// One entry of a folder listing.
#[derive(Clone, Debug)]
pub struct ListedEntry {
    pub name: std::ffi::OsString,
    pub attrs: u32,
    pub size: u64,
    /// Last write time, FILETIME ticks.
    pub mtime_ticks: u64,
    /// NTFS file number (the same number `query_identity` returns); 0 when the file system gave none.
    pub file_id: u64,
    pub reparse_tag: u32,
}

/// `\\?\` form for long paths, so the folder can be opened however deep it is.
fn wide_long(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let s = path.as_os_str().to_string_lossy();
    let w = if s.len() < 240 || s.starts_with(r"\\?\") {
        s.to_string()
    } else if let Some(unc) = s.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{}", unc.replace('/', "\\"))
    } else {
        format!(r"\\?\{}", s.replace('/', "\\"))
    };
    std::ffi::OsStr::new(&w).encode_wide().chain(Some(0)).collect()
}

/// Lists a folder with one handle and large batches (FileIdExtdDirectoryInfo). Besides names, sizes, times and attributes this
/// returns every file's NTFS file number, so the files need not be opened one by one to learn which are the same physical file.
/// The second value is the volume serial number, given only when the folder is on NTFS (where file numbers are stable identities);
/// the caller decides whether the drive is local. Errors (old Windows, file systems or servers that do not support the call) let
/// the caller fall back to an ordinary listing.
pub fn list_dir_with_ids(dir: &Path) -> io::Result<(Vec<ListedEntry>, Option<u32>)> {
    match list_dir_with_ids_as(dir, true) {
        // servers and file systems without the newer call (many NAS boxes answer "the parameter is incorrect") usually have the older
        // FileIdBothDirectoryInfo, which carries the same file numbers
        Err(e) if matches!(e.raw_os_error(), Some(1) | Some(50) | Some(87) | Some(124)) => list_dir_with_ids_as(dir, false),
        r => r,
    }
}

/// `extd`: FileIdExtdDirectoryInfo (Windows 8+, reparse tag in its own field, 128-bit ids); otherwise FileIdBothDirectoryInfo (older,
/// supported by SMB servers in general; for reparse points the EA-size field carries the tag).
pub fn list_dir_with_ids_as(dir: &Path, extd: bool) -> io::Result<(Vec<ListedEntry>, Option<u32>)> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, GetFileInformationByHandleEx, GetVolumeInformationByHandleW, OPEN_EXISTING};
    const FILE_LIST_DIRECTORY: u32 = 1;
    const FILE_ID_EXTD_DIRECTORY_INFO: i32 = 19;
    const FILE_ID_EXTD_DIRECTORY_RESTART_INFO: i32 = 20;
    const FILE_ID_BOTH_DIRECTORY_INFO: i32 = 10;
    const FILE_ID_BOTH_DIRECTORY_RESTART_INFO: i32 = 11;
    // header size, offset of the 64-bit file id, offset of the name
    let (head, id_at, name_at) = if extd { (88usize, 72usize, 88usize) } else { (104, 96, 104) };
    const ERROR_NO_MORE_FILES: u32 = 18;
    let w = wide_long(dir);
    // SAFETY: `w` is a NUL-terminated wide string that lives for the call.
    let h = unsafe { CreateFileW(w.as_ptr(), FILE_LIST_DIRECTORY, SHARE_ALL, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    struct Guard(windows_sys::Win32::Foundation::HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the handle was opened above and is closed exactly once.
            unsafe { CloseHandle(self.0) };
        }
    }
    let _g = Guard(h);
    let mut serial = 0u32;
    let mut fs_name = [0u16; 32];
    // SAFETY: `h` is valid; the out-pointers reference live locals of the sizes passed.
    let vol_ok = unsafe { GetVolumeInformationByHandleW(h, std::ptr::null_mut(), 0, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), fs_name.as_mut_ptr(), fs_name.len() as u32) } != 0;
    let fs = String::from_utf16_lossy(&fs_name[..fs_name.iter().position(|&c| c == 0).unwrap_or(0)]);
    let ntfs_serial = (vol_ok && fs.eq_ignore_ascii_case("NTFS")).then_some(serial);
    // u64 elements keep the buffer 8-byte aligned, as the call requires
    let mut buf = vec![0u64; 64 * 1024 / 8];
    let mut out = vec![];
    let mut class = if extd { FILE_ID_EXTD_DIRECTORY_RESTART_INFO } else { FILE_ID_BOTH_DIRECTORY_RESTART_INFO };
    loop {
        // SAFETY: `h` is valid and `buf` is a live, aligned buffer of the byte length passed.
        let ok = unsafe { GetFileInformationByHandleEx(h, class, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32) };
        if ok == 0 {
            // SAFETY: plain thread-local error query.
            let err = unsafe { GetLastError() };
            if err == ERROR_NO_MORE_FILES {
                break;
            }
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        class = if extd { FILE_ID_EXTD_DIRECTORY_INFO } else { FILE_ID_BOTH_DIRECTORY_INFO };
        let bytes: &[u8] = {
            // SAFETY: viewing the initialised u64 buffer as bytes.
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), buf.len() * 8) }
        };
        let mut off = 0usize;
        loop {
            // both layouts: next u32, index u32, 4 x time i64, end-of-file i64, allocation i64, attributes u32, name length u32, EA size u32;
            // FILE_ID_EXTD_DIR_INFO then: reparse tag u32, file id 16 bytes, name;
            // FILE_ID_BOTH_DIR_INFO then: short-name length u8, (pad), short name 12 x u16, (pad to 8), file id i64, name
            if off + head > bytes.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "folder listing out of range"));
            }
            let e = &bytes[off..];
            let u32_at = |o: usize| u32::from_le_bytes(e[o..o + 4].try_into().unwrap());
            let u64_at = |o: usize| u64::from_le_bytes(e[o..o + 8].try_into().unwrap());
            let next = u32_at(0) as usize;
            let name_len = u32_at(60) as usize;
            if off + name_at + name_len > bytes.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "folder listing out of range"));
            }
            let name: Vec<u16> = e[name_at..name_at + name_len].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            let id_lo = u64_at(id_at);
            let id_hi = if extd { u64_at(80) } else { 0 };
            let attrs = u32_at(56);
            if !(name == [b'.' as u16] || name == [b'.' as u16, b'.' as u16]) {
                use std::os::windows::ffi::OsStringExt;
                out.push(ListedEntry {
                    name: std::ffi::OsString::from_wide(&name),
                    attrs: u32_at(56),
                    size: u64_at(40),
                    mtime_ticks: u64_at(24),
                    // a number that does not fit 64 bits (ReFS) cannot stand for the identity used everywhere else
                    file_id: if id_hi == 0 { id_lo } else { 0 },
                    reparse_tag: if extd { u32_at(68) } else if attrs & ATTR_REPARSE_POINT != 0 { u32_at(64) } else { 0 },
                });
            }
            if next == 0 {
                break;
            }
            off += next;
        }
    }
    Ok((out, ntfs_serial))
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
