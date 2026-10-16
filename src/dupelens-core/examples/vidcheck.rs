//! Development only: fingerprints the families made by tools/gen-video-bench.py and prints how alike the members are.
use dupelens_core::video;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("folder"));
    let ff = video::ffmpeg().expect("ffmpeg").to_path_buf();
    let mut bad = 0;
    let mut copy_min = 1.0f32;
    let mut copy_frames: Vec<f32> = vec![];
    for k in 0..60 {
        let sub = dir.join(format!("family{:02}", k / 20));
        let names = [format!("f{k:04}_720p.mp4"), format!("f{k:04}_480p.mp4"), format!("f{k:04}_360p.avi")];
        let prints: Vec<_> = names.iter().map(|n| video::fingerprint_file(&ff, &sub.join(n))).collect();
        let Ok(a) = &prints[0] else { println!("family {k}: 720p failed {:?}", prints[0].as_ref().err()); continue };
        let flat = a.frames.chunks(256).filter(|f| f.iter().all(|&v| v == 0)).count();
        let pcts: Vec<String> = prints.iter().map(|p| match p { Ok(p) => format!("{}%({})", video::similarity_percent(a, p), p.duration_ms), Err(e) => format!("ERR {e}") }).collect();
        for p in prints.iter().skip(1).filter_map(|p| p.as_ref().ok()) {
            for c in video::frame_correlations(a, p) {
                if c > 0.0 {
                    copy_min = copy_min.min(c);
                    copy_frames.push(c);
                }
            }
        }
        let worst = prints.iter().filter_map(|p| p.as_ref().ok()).map(|p| video::similarity_percent(a, p)).min().unwrap_or(0);
        if worst < 75 || flat > 0 {
            bad += 1;
            let d: Vec<String> = match &prints[2] { Ok(p) => video::frame_correlations(a, p).iter().map(|c| format!("{c:.2}")).collect(), _ => vec![] };
            println!("family {k}: flat={flat} {pcts:?} corr720-vs-avi={d:?}");
        }
    }
    println!("families with a problem: {bad}");
    // different videos that look alike
    let mut all = vec![];
    for k in 0..60 {
        let sub = dir.join(format!("family{:02}", k / 20));
        if let Ok(p) = video::fingerprint_file(&ff, &sub.join(format!("f{k:04}_720p.mp4"))) {
            all.push((format!("fam{k}"), p));
        }
    }
    for k in 0..40 {
        let sub = dir.join(format!("single{:02}", k / 50));
        if let Ok(p) = video::fingerprint_file(&ff, &sub.join(format!("s{k:04}.mp4"))) {
            all.push((format!("single{k}"), p));
        }
    }
    let mut hits = 0;
    let mut unrelated_max = -1.0f32;
    let mut unrelated_frames: Vec<f32> = vec![];
    for i in 0..all.len() {
        for j in i + 1..all.len() {
            for c in video::frame_correlations(&all[i].1, &all[j].1) {
                unrelated_max = unrelated_max.max(c);
                unrelated_frames.push(c);
            }
            let pct = video::similarity_percent(&all[i].1, &all[j].1);
            if pct >= 50 {
                hits += 1;
                let d: Vec<String> = video::frame_correlations(&all[i].1, &all[j].1).iter().map(|c| format!("{c:.2}")).collect();
                println!("{} ~ {} : {pct}% corr={d:?}", all[i].0, all[j].0);
            }
        }
    }
    println!("unrelated pairs at 50%+: {hits} of {}", all.len() * (all.len() - 1) / 2);
    let pct = |v: &mut Vec<f32>, q: f32| -> f32 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() - 1) as f32 * q) as usize]
    };
    println!(
        "frame correlation, copies: lowest {copy_min:.4}, 1st percentile {:.4} (n={}); unrelated: highest {unrelated_max:.4}, 99.9th percentile {:.4} (n={})",
        pct(&mut copy_frames, 0.01),
        copy_frames.len(),
        pct(&mut unrelated_frames, 0.999),
        unrelated_frames.len()
    );
}

#[allow(dead_code)]
fn unused() {}
