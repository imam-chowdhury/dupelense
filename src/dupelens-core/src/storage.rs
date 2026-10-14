//! Storage-type detection so concurrent reads stay gentle on spinning disks.
//! Contains the second (and last) small `unsafe` block of the engine: one IOCTL on an owned handle.

use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

fn drive_device(path: &Path) -> Option<Vec<u16>> {
    let first = path.components().next()?;
    if let Component::Prefix(p) = first {
        let s = p.as_os_str().to_string_lossy().to_string();
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
        if s.len() == 2 && s.ends_with(':') {
            let dev = format!(r"\\.\{s}");
            return Some(std::ffi::OsStr::new(&dev).encode_wide().chain(Some(0)).collect());
        }
    }
    None
}

/// Some(true) = the volume's disk reports a seek penalty (HDD); Some(false) = SSD/NVMe; None = unknown
/// (network share, virtual disk, or the query is not supported).
pub fn is_rotational(path: &Path) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING};
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceSeekPenaltyProperty, DEVICE_SEEK_PENALTY_DESCRIPTOR, IOCTL_STORAGE_QUERY_PROPERTY,
        STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    let dev = drive_device(path)?;
    // SAFETY: `dev` is a valid NUL-terminated wide string; access 0 only allows querying metadata.
    let h = unsafe { CreateFileW(dev.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut query: STORAGE_PROPERTY_QUERY = unsafe { std::mem::zeroed() };
    query.PropertyId = StorageDeviceSeekPenaltyProperty;
    query.QueryType = PropertyStandardQuery;
    let mut out: DEVICE_SEEK_PENALTY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let mut returned = 0u32;
    // SAFETY: pointers reference live locals with the sizes passed; the handle is valid until CloseHandle.
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const _ as *const _,
            std::mem::size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            &mut out as *mut _ as *mut _,
            std::mem::size_of::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    unsafe { CloseHandle(h) };
    if ok == 0 {
        None
    } else {
        Some(out.IncursSeekPenalty)
    }
}

/// Auto policy for concurrent file reads: 1 if any root is on a spinning disk, 2 if unknown, else 4.
pub fn recommended_io_threads(roots: &[PathBuf]) -> usize {
    let mut n = 4usize;
    for r in roots {
        let root = std::fs::canonicalize(r).unwrap_or_else(|_| r.clone());
        match is_rotational(&root) {
            Some(true) => return 1,
            Some(false) => {}
            None => n = n.min(2),
        }
    }
    n
}
