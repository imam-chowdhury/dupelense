//! Single-thread cost breakdown of the similarity analysis path, to guide optimisation.
use dupelens_core::imaging;
use image::imageops::FilterType;
use std::path::PathBuf;
use std::time::Instant;

fn list(dir: &std::path::Path, out: &mut Vec<PathBuf>, max: usize) {
    if out.len() >= max {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                list(&p, out, max);
            } else if p.extension().map(|x| x == "jpg").unwrap_or(false) && out.len() < max {
                out.push(p);
            }
        }
    }
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap());
    let n: usize = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(300);
    let mut files = vec![];
    list(&dir, &mut files, n);
    let n = files.len();
    // warm the file cache so we measure CPU, not disk
    let bytes: Vec<Vec<u8>> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();

    let t = Instant::now();
    let imgs: Vec<_> = bytes.iter().map(|b| image::load_from_memory(b).unwrap()).collect();
    let t_decode = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let mut s = 0u32;
    for im in &imgs {
        s += im.resize_exact(32, 32, FilterType::Triangle).to_luma8().as_raw()[0] as u32;
    }
    let t_resize_tri = t.elapsed().as_secs_f64();

    let t = Instant::now();
    for im in &imgs {
        s += im.thumbnail_exact(32, 32).to_luma8().as_raw()[0] as u32;
    }
    let t_thumb_exact = t.elapsed().as_secs_f64();

    let t = Instant::now();
    let gray: Vec<Vec<u8>> = imgs.iter().map(|im| imaging::gray32(im).into_raw()).collect();
    let t_gray = t.elapsed().as_secs_f64();
    let t = Instant::now();
    for g in &gray {
        s += imaging::signature_from_gray(g).1 as u32;
    }
    let t_sig = t.elapsed().as_secs_f64();

    // scaled JPEG decode via the same decoder family, then a tiny resize
    let t = Instant::now();
    for b in &bytes {
        let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(b));
        d.read_info().unwrap();
        let _ = d.scale(64, 64).unwrap();
        let px = d.decode().unwrap();
        s += px[0] as u32;
    }
    let t_scaled = Instant::now().duration_since(t).as_secs_f64();

    println!("images={n}, avg {:.0} KiB, {}x{} (first)", bytes.iter().map(|b| b.len()).sum::<usize>() as f64 / n as f64 / 1024.0, imgs[0].width(), imgs[0].height());
    println!("full decode (image crate)      : {:.2} ms/img", t_decode * 1000.0 / n as f64);
    println!("resize_exact 32x32 Triangle    : {:.2} ms/img", t_resize_tri * 1000.0 / n as f64);
    println!("thumbnail_exact 32x32          : {:.2} ms/img", t_thumb_exact * 1000.0 / n as f64);
    println!("gray32 (current path)          : {:.2} ms/img", t_gray * 1000.0 / n as f64);
    println!("signature_from_gray (4 rot)    : {:.3} ms/img", t_sig * 1000.0 / n as f64);
    println!("jpeg-decoder scaled (>=64px)   : {:.2} ms/img (decode only)", t_scaled * 1000.0 / n as f64);
    let t = Instant::now();
    for f in &files {
        s += imaging::thumbnail_rgba(f, 112).map(|(w, _, _)| w).unwrap_or(0);
    }
    let t_th112 = t.elapsed().as_secs_f64();
    let t = Instant::now();
    for f in &files {
        s += imaging::thumbnail_rgba(f, 480).map(|(w, _, _)| w).unwrap_or(0);
    }
    let t_th480 = t.elapsed().as_secs_f64();
    println!("thumbnail_rgba 112 px (UI row)  : {:.2} ms/img (scaled JPEG decode, file read included)", t_th112 * 1000.0 / n as f64);
    println!("thumbnail_rgba 480 px (preview) : {:.2} ms/img", t_th480 * 1000.0 / n as f64);
    println!("(sink {s})");
}
