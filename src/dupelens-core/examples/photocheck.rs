//! Prints card-thumbnail timing/source and the details panel data for the given photos.
use std::time::Instant;

fn main() {
    for a in std::env::args().skip(1) {
        let p = std::path::Path::new(&a);
        let t = Instant::now();
        let thumb = dupelens_core::photo::card_thumbnail(p, 200);
        let t_thumb = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let full = dupelens_core::imaging::thumbnail_rgba(p, 200).map(|(w, h, _)| (w, h));
        let t_full = t.elapsed().as_secs_f64() * 1000.0;
        let d = dupelens_core::photo::photo_details(p);
        println!("{a}");
        match thumb {
            Ok((w, h, _, emb)) => println!("  card thumbnail {w}x{h} in {t_thumb:.1} ms (embedded preview: {emb}); full scaled decode {t_full:.1} ms ({full:?})"),
            Err(e) => println!("  card thumbnail FAILED in {t_thumb:.1} ms: {e}"),
        }
        println!("  details: {d:?}");
    }
}
