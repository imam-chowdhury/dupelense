//! Development only: time the folder listing alone (no index), with the fast NTFS listing and with the ordinary one
//! (environment variable DUPELENS_PLAIN_LISTING=1).
//! Usage: walkbench <dir> [runs]
use dupelens_core::{walk, CancelToken, ScanConfig};
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[1]);
    let runs: usize = a.get(2).and_then(|v| v.parse().ok()).unwrap_or(3);
    let cfg = ScanConfig { roots: vec![dir.clone()], excluded: vec![], any_type: true, extensions: vec![], ..Default::default() };
    for r in 0..runs {
        let t = Instant::now();
        let (mut n, mut keyed) = (0u64, 0u64);
        walk::walk(
            &cfg,
            &CancelToken::new(),
            |f| {
                n += 1;
                if f.file_key.is_some() {
                    keyed += 1;
                }
                Ok(())
            },
            |_| {},
            |_, _| {},
        )
        .unwrap();
        println!("run {} plain={} files={n} with identity={keyed} {:.3} s", r + 1, std::env::var_os("DUPELENS_PLAIN_LISTING").is_some(), t.elapsed().as_secs_f64());
    }
}
