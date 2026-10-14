//! Micro-benchmark of per-file filesystem costs, used to decide where scan time goes.
use rayon::prelude::*;
use std::io::Read;
use std::path::PathBuf;
use std::time::Instant;

fn list(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                list(&p, out);
            } else if p.extension().map(|x| x == "jpg").unwrap_or(false) {
                out.push(p);
            }
        }
    }
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap());
    let mut files = vec![];
    let t = Instant::now();
    list(&dir, &mut files);
    println!("list {} files: {:.3}s", files.len(), t.elapsed().as_secs_f64());
    files.truncate(5000);

    let t = Instant::now();
    let mut n = 0u64;
    for f in &files {
        n += std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
    }
    println!("metadata x{} (1 thread): {:.3}s ({} bytes)", files.len(), t.elapsed().as_secs_f64(), n);

    for threads in [1usize, 4, 8] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        let t = Instant::now();
        let total: u64 = pool.install(|| {
            files
                .par_iter()
                .map(|f| {
                    let mut buf = vec![0u8; 1 << 20];
                    let mut fh = std::fs::File::open(f).unwrap();
                    let mut sum = 0u64;
                    loop {
                        let k = fh.read(&mut buf).unwrap();
                        if k == 0 {
                            break;
                        }
                        sum += k as u64;
                    }
                    sum
                })
                .sum()
        });
        println!("open+read all x{} ({} thread(s)): {:.3}s ({:.0} MB/s)", files.len(), threads, t.elapsed().as_secs_f64(), total as f64 / 1e6 / t.elapsed().as_secs_f64());
    }
    // hashing cost alone on an in-memory buffer
    let buf = vec![7u8; 56 * 1024];
    let t = Instant::now();
    let mut x = 0u8;
    for _ in 0..5000 {
        x ^= blake3::hash(&buf).as_bytes()[0];
    }
    println!("blake3 of 56 KiB x5000: {:.3}s (x={x})", t.elapsed().as_secs_f64());

    // allocation of a 1 MiB zeroed scratch buffer per file (what a naive worker would do)
    let t = Instant::now();
    let mut s = 0usize;
    for _ in 0..5000 {
        let b = vec![0u8; 1 << 20];
        s += b.len() & 1;
    }
    println!("vec![0;1MiB] x5000: {:.3}s ({s})", t.elapsed().as_secs_f64());
}
