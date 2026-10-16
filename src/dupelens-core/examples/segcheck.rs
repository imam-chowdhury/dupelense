//! Development only: accuracy on the real-footage segments made by tools/gen-video-segments.py. Prints how alike the copies of each
//! segment are, how alike different segments are (the hardest negatives: same scene, other moment), and the frame-correlation margin.
use dupelens_core::video;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("folder"));
    let ff = video::ffmpeg().expect("ffmpeg").to_path_buf();
    let mut by_seg: BTreeMap<String, Vec<(String, video::VideoPrint)>> = BTreeMap::new();
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let seg = name.split('_').next().unwrap_or("").to_string();
        match video::fingerprint_file(&ff, &e.path()) {
            Ok(p) => by_seg.entry(seg).or_default().push((name, p)),
            Err(err) => println!("{name}: {err}"),
        }
    }
    let (mut copy_frames, mut other_frames) = (vec![], vec![]);
    let (mut copies_ok, mut copies_total, mut copy_worst) = (0, 0, 100u8);
    let (mut copy_motion, mut other_motion): (Vec<f32>, Vec<f32>) = (vec![], vec![]);
    for (seg, forms) in &by_seg {
        let orig = forms.iter().find(|(n, _)| n.contains("_orig")).map(|(_, p)| p.clone()).unwrap_or_else(|| forms[0].1.clone());
        for (name, p) in forms.iter().filter(|(n, _)| !n.contains("_orig")) {
            let pct = video::similarity_percent(&orig, p);
            copies_total += 1;
            copy_worst = copy_worst.min(pct);
            if pct >= 75 {
                copies_ok += 1;
            } else {
                println!("missed copy {name} of {seg}: {pct}% corr {:?}", video::frame_correlations(&orig, p));
            }
            copy_frames.extend(video::frame_correlations(&orig, p).into_iter().filter(|c| *c > 0.0));
            let (m, ma, mb) = video::motion_match(&orig, p);
            copy_motion.push(m);
            println!("copy {name}: motion corr {m:.3} (motion {ma:.1} / {mb:.1})");
        }
    }
    let origs: Vec<(&String, &video::VideoPrint)> = by_seg.iter().filter_map(|(s, f)| f.iter().find(|(n, _)| n.contains("_orig")).map(|(_, p)| (s, p))).collect();
    let (mut false_pairs, mut pairs, mut other_worst) = (0, 0, 0u8);
    for i in 0..origs.len() {
        for j in i + 1..origs.len() {
            pairs += 1;
            let pct = video::similarity_percent(origs[i].1, origs[j].1);
            let (m, ma, mb) = video::motion_match(origs[i].1, origs[j].1);
            other_motion.push(m);
            if pct >= 50 { println!("  {} ~ {}: motion corr {m:.3} (motion {ma:.1} / {mb:.1})", origs[i].0, origs[j].0); }
            other_worst = other_worst.max(pct);
            if pct >= 50 {
                false_pairs += 1;
                println!("different segments {} ~ {}: {pct}%", origs[i].0, origs[j].0);
            }
            other_frames.extend(video::frame_correlations(origs[i].1, origs[j].1).into_iter().filter(|c| *c != 0.0));
        }
    }
    let q = |v: &mut Vec<f32>, q: f32| -> f32 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() - 1) as f32 * q) as usize]
    };
    copy_motion.sort_by(|a, b| a.partial_cmp(b).unwrap());
    other_motion.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!("motion corr, copies: lowest {:.3}; different segments: highest {:.3}", copy_motion[0], other_motion[other_motion.len() - 1]);
    println!("copies found at 75%: {copies_ok} of {copies_total} (lowest score {copy_worst}%)");
    println!("different segments at 50%+: {false_pairs} of {pairs} (highest score {other_worst}%)");
    println!(
        "frame correlation, copies: lowest {:.4}, 1st percentile {:.4} (n={}); different segments: highest {:.4}, 99th percentile {:.4} (n={})",
        q(&mut copy_frames, 0.0),
        q(&mut copy_frames, 0.01),
        copy_frames.len(),
        q(&mut other_frames, 1.0),
        q(&mut other_frames, 0.99),
        other_frames.len()
    );
}
