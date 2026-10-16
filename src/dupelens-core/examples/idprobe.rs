//! Development only, READ-ONLY: does a folder listing give the same file numbers as opening each file (no data is read)?
//! Lists up to <max> files below <dir>, then opens up to <sample> of them for their identity and compares. Also reports duplicate
//! numbers among different names, which would mean the numbers cannot be trusted as identities.
//! Usage: idprobe <dir> [max] [sample]
use dupelens_core::identity::{list_dir_with_ids, query_identity};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let root = PathBuf::from(&a[1]);
    let max: usize = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(3000);
    let sample: usize = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(300);
    let t = Instant::now();
    let mut stack = vec![root.clone()];
    let mut files: Vec<(PathBuf, u64, u64, u64)> = vec![]; // path, id, size, mtime
    let mut serials = HashMap::new();
    let mut dirs = 0;
    while let Some(d) = stack.pop() {
        if files.len() >= max {
            break;
        }
        match list_dir_with_ids(&d) {
            Ok((entries, serial)) => {
                dirs += 1;
                *serials.entry(format!("{serial:?}")).or_insert(0) += 1;
                for e in entries {
                    let p = d.join(&e.name);
                    if e.attrs & 0x10 != 0 {
                        stack.push(p);
                    } else if files.len() < max {
                        files.push((p, e.file_id, e.size, e.mtime_ticks));
                    }
                }
            }
            Err(err) => println!("listing failed for {}: {err}", d.display()),
        }
    }
    let list_s = t.elapsed().as_secs_f64();
    println!("listed {} files in {dirs} folders in {list_s:.2} s; volume serial (None = not NTFS): {serials:?}", files.len());
    let zero = files.iter().filter(|f| f.1 == 0).count();
    let mut by_id: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        if f.1 != 0 {
            by_id.entry(f.1).or_default().push(i);
        }
    }
    let shared: Vec<&Vec<usize>> = by_id.values().filter(|v| v.len() > 1).collect();
    let shared_differing = shared.iter().filter(|v| v.iter().any(|&i| files[i].2 != files[v[0]].2 || files[i].3 != files[v[0]].3)).count();
    println!("files without a number: {zero}; numbers shared by several names: {} (of which with different size or time: {shared_differing})", shared.len());
    let step = (files.len() / sample.max(1)).max(1);
    let (mut same, mut differ, mut failed) = (0, 0, 0);
    let t2 = Instant::now();
    for f in files.iter().step_by(step).take(sample) {
        match query_identity(&f.0) {
            Ok(i) if i.file_index == f.1 => same += 1,
            Ok(i) => {
                differ += 1;
                if differ <= 5 {
                    println!("  differs: {} listing {:x} open {:x}", f.0.display(), f.1, i.file_index);
                }
            }
            Err(_) => failed += 1,
        }
    }
    let n = same + differ + failed;
    println!("opened {n} files for their identity in {:.2} s ({:.1} ms each): same number {same}, different {differ}, failed {failed}", t2.elapsed().as_secs_f64(), t2.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64);
}
