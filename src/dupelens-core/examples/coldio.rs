//! Cold-disk read benchmark: how fast can the first 64 KB of many files be read when the OS file cache cannot help?
//! Reads use FILE_FLAG_NO_BUFFERING, so every pass really goes to the disk. Compares reader counts and, optionally,
//! visiting the files in their physical order on the volume.
//!
//! Usage: coldio <dir> [max_files]
//! Prints files/second for each combination. Read-only.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::Ioctl::{FSCTL_GET_RETRIEVAL_POINTERS, RETRIEVAL_POINTERS_BUFFER, STARTING_VCN_INPUT_BUFFER};
use windows_sys::Win32::System::IO::DeviceIoControl;

const READ: usize = 64 * 1024;

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn list(dir: &Path, out: &mut Vec<PathBuf>, max: usize) {
    if out.len() >= max {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => list(&p, out, max),
                Ok(t) if t.is_file() => out.push(p),
                _ => {}
            }
            if out.len() >= max {
                return;
            }
        }
    }
}

/// First physical cluster of the file (0 for files stored inside the MFT or when unknown).
fn first_lcn(path: &Path) -> i64 {
    let w = wide(path);
    unsafe {
        let h = CreateFileW(w.as_ptr(), FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return 0;
        }
        let input = STARTING_VCN_INPUT_BUFFER { StartingVcn: 0 };
        let mut out = vec![0u8; 4096];
        let mut ret = 0u32;
        let ok = DeviceIoControl(h, FSCTL_GET_RETRIEVAL_POINTERS, &input as *const _ as *const _, std::mem::size_of_val(&input) as u32, out.as_mut_ptr().cast(), out.len() as u32, &mut ret, std::ptr::null_mut());
        CloseHandle(h);
        // ERROR_MORE_DATA (234) still fills the first extent
        if ok == 0 && ret < 32 {
            return 0;
        }
        let b = &*(out.as_ptr() as *const RETRIEVAL_POINTERS_BUFFER);
        if b.ExtentCount == 0 {
            0
        } else {
            b.Extents[0].Lcn
        }
    }
}

/// NTFS file number (what a directory listing can return without opening the file).
fn file_number(path: &Path) -> u64 {
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION};
    let w = wide(path);
    unsafe {
        let h = CreateFileW(w.as_ptr(), FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        let ok = GetFileInformationByHandle(h, &mut info);
        CloseHandle(h);
        if ok == 0 { 0 } else { ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64 }
    }
}

/// Read up to 64 KB, bypassing the cache. Returns bytes read.
fn read_cold(path: &Path, buf: &mut [u8]) -> usize {
    let w = wide(path);
    unsafe {
        let h = CreateFileW(w.as_ptr(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN, std::ptr::null_mut());
        if h == INVALID_HANDLE_VALUE {
            return 0;
        }
        let mut n = 0u32;
        let ok = ReadFile(h, buf.as_mut_ptr().cast(), READ as u32, &mut n, std::ptr::null_mut());
        CloseHandle(h);
        if ok == 0 { 0 } else { n as usize }
    }
}

fn pass(files: &[PathBuf], threads: usize) -> (f64, u64) {
    let next = AtomicUsize::new(0);
    let total = AtomicUsize::new(0);
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                // 4096-aligned buffer
                let mut raw = vec![0u8; READ + 4096];
                let off = (4096 - (raw.as_ptr() as usize % 4096)) % 4096;
                let buf = &mut raw[off..off + READ];
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= files.len() {
                        break;
                    }
                    total.fetch_add(read_cold(&files[i], buf), Ordering::Relaxed);
                }
            });
        }
    });
    (t.elapsed().as_secs_f64(), total.load(Ordering::Relaxed) as u64)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[1]);
    let per: usize = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(1500);
    let rounds: usize = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(2);
    // conditions: (label, readers, physical order?)
    // order: 0 = walk (name) order, 1 = physical (first cluster), 2 = NTFS file number
    let mut conds: Vec<(String, usize, u8)> = vec![];
    // optional 4th argument: comma-separated reader counts; "nophys" as 5th skips the physical-order half
    let counts: Vec<usize> = a.get(4).map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_else(|| vec![1, 2, 4, 8, 16]);
    let nophys = a.get(5).map(|v| v == "nophys").unwrap_or(false);
    for order in [0u8, 1, 2] {
        if order > 0 && nophys {
            continue;
        }
        for t in counts.iter().copied() {
            let name = ["walk order       ", "physical order   ", "file-number order"][order as usize];
            conds.push((format!("{name} {:>2} reader(s)", t), t, order));
        }
    }
    let slices = conds.len() * rounds;
    let mut files = vec![];
    list(&dir, &mut files, slices * per);
    println!("{} files from {} in {} slices of {} (every condition reads its own, never-read slice; the drive cache cannot help)", files.len(), dir.display(), slices, per);
    let mut results: Vec<(String, f64)> = vec![];
    for r in 0..rounds {
        for (ci, (label, threads, order)) in conds.iter().enumerate() {
            // second round walks the conditions backwards over fresh slices, so position on the disk does not favour one condition
            let ci2 = if r % 2 == 0 { ci } else { conds.len() - 1 - ci };
            let chunk = &files[(r * conds.len() + ci2) * per..(r * conds.len() + ci2 + 1) * per];
            if chunk.is_empty() {
                continue;
            }
            // warm the metadata so that only the data reads are timed
            for f in chunk {
                let _ = std::fs::metadata(f);
            }
            let mut list: Vec<PathBuf> = chunk.to_vec();
            if *order == 1 {
                let mut keyed: Vec<(i64, PathBuf)> = list.iter().map(|f| (first_lcn(f), f.clone())).collect();
                keyed.sort_by_key(|(l, _)| *l);
                list = keyed.into_iter().map(|(_, p)| p).collect();
            } else if *order == 2 {
                let mut keyed: Vec<(u64, PathBuf)> = list.iter().map(|f| (file_number(f) & 0x0000_FFFF_FFFF_FFFF, f.clone())).collect();
                keyed.sort_by_key(|(l, _)| *l);
                list = keyed.into_iter().map(|(_, p)| p).collect();
            }
            let (s, _bytes) = pass(&list, *threads);
            println!("round {} slice {:>2}  {label}: {:>6.2} s  {:>6.0} files/s", r + 1, r * conds.len() + ci2, s, list.len() as f64 / s);
            results.push((label.clone(), list.len() as f64 / s));
        }
    }
    println!("--- average files/second over {} round(s) ---", rounds);
    for (label, _, _) in &conds {
        let v: Vec<f64> = results.iter().filter(|(l, _)| l == label).map(|(_, f)| *f).collect();
        println!("{label}: {:>6.0} files/s", v.iter().sum::<f64>() / v.len().max(1) as f64);
    }
}
