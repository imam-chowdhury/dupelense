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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    /// A fixed drive of this PC: Windows keeps a Recycle Bin here.
    LocalFixed,
    /// USB stick / memory card: usually no Recycle Bin.
    Removable,
    /// Network share or mapped network drive: Windows deletes immediately, there is no Recycle Bin.
    Network,
    Other,
}

/// Path as the Windows shell expects it (`\\?\UNC\srv\share\x` -> `\\srv\share\x`, `\\?\C:\x` -> `C:\x`).
pub fn shell_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p.to_path_buf()
    }
}

pub fn location_kind(path: &Path) -> Location {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let s = shell_path(path).to_string_lossy().to_string();
    if s.starts_with(r"\\") {
        return Location::Network;
    }
    let b = s.as_bytes();
    if b.len() < 2 || b[1] != b':' {
        return Location::Other;
    }
    let root: Vec<u16> = std::ffi::OsStr::new(&format!("{}:\\", &s[..1])).encode_wide().chain(Some(0)).collect();
    // SAFETY: `root` is a valid NUL-terminated wide string; the call only reads it.
    match unsafe { GetDriveTypeW(root.as_ptr()) } {
        2 => Location::Removable,
        3 => Location::LocalFixed,
        4 => Location::Network,
        _ => Location::Other,
    }
}

/// True only where the Windows Recycle Bin really keeps deleted files.
pub fn recycle_bin_supported(path: &Path) -> bool {
    location_kind(path) == Location::LocalFixed
}

/// Number of concurrent file readers for a mix of storage kinds. Measured on this project's test PC (bench/final/13-14):
/// * network share: 16 readers read the start of small files 23x faster than one (15 -> 352 files/s); beyond 16 the gain is small;
/// * hard disk: 4 readers add about a third on top of reading in physical order, and 1.4x-1.7x over one reader in walk order;
/// * a local disk of unknown type keeps the conservative 2; SSD/NVMe 4.
pub fn io_policy(has_hdd: bool, has_unknown_local: bool, has_network: bool) -> usize {
    if has_hdd {
        4
    } else if has_unknown_local {
        2
    } else if has_network {
        16
    } else {
        4
    }
}

fn classify(roots: &[PathBuf]) -> (bool, bool, bool) {
    let (mut hdd, mut unknown, mut network) = (false, false, false);
    for r in roots {
        let root = std::fs::canonicalize(r).unwrap_or_else(|_| r.clone());
        if location_kind(&root) == Location::Network {
            network = true;
            continue;
        }
        match is_rotational(&root) {
            Some(true) => hdd = true,
            Some(false) => {}
            None => unknown = true,
        }
    }
    (hdd, unknown, network)
}

/// Auto policy for concurrent file reads (see [`io_policy`]).
pub fn recommended_io_threads(roots: &[PathBuf]) -> usize {
    let (hdd, unknown, network) = classify(roots);
    io_policy(hdd, unknown, network)
}

/// Folders to list at the same time: network shares answer each listing slowly, so several at once keep the connection busy.
/// Local disks list fast enough from one thread.
pub fn recommended_walk_threads(roots: &[PathBuf]) -> usize {
    if classify(roots).2 {
        16
    } else {
        1
    }
}

/// True when any chosen folder is on a local spinning disk: reading candidates in disk order then pays off.
pub fn recommended_physical_order(roots: &[PathBuf]) -> bool {
    classify(roots).0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_policy() {
        assert_eq!(io_policy(false, false, false), 4, "SSD");
        assert_eq!(io_policy(true, false, false), 4, "hard disk");
        assert_eq!(io_policy(false, false, true), 16, "network share");
        assert_eq!(io_policy(true, false, true), 4, "a hard disk in the mix keeps the gentler count");
        assert_eq!(io_policy(false, true, true), 2, "an unknown local disk in the mix stays conservative");
    }
}
