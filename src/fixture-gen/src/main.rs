//! Deterministic fixture generator. Deliberately shares NO code with dupelens-core: the ground truth is
//! derived by construction (which files were copied from which bytes), never by running detection.
//!
//! Usage:
//!   fixture-gen gen    <out_dir> [seed]
//!   fixture-gen mutate <out_dir>                (applies add/change/rename/remove, writes expected-after.json)
//!   fixture-gen bench  <out_dir> <files> <dup_ratio_percent> <similar_ratio_percent> [seed]

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageEncoder, RgbImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next() % (hi - lo).max(1) as u64) as u32
    }
}

fn synth(seed: u64, w: u32, h: u32) -> RgbImage {
    let mut r = Rng::new(seed);
    let c0 = [r.range(0, 256) as f32, r.range(0, 256) as f32, r.range(0, 256) as f32];
    let c1 = [r.range(0, 256) as f32, r.range(0, 256) as f32, r.range(0, 256) as f32];
    let angle = r.range(0, 4);
    let mut img = RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let t = match angle {
                0 => x as f32 / w as f32,
                1 => y as f32 / h as f32,
                2 => (x + y) as f32 / (w + h) as f32,
                _ => 1.0 - (x as f32 / w as f32 - y as f32 / h as f32).abs(),
            };
            let p = [0, 1, 2].map(|i| (c0[i] * (1.0 - t) + c1[i] * t) as u8);
            img.put_pixel(x, y, image::Rgb(p));
        }
    }
    for _ in 0..(10 + r.range(0, 8)) {
        let col = image::Rgb([r.range(0, 256) as u8, r.range(0, 256) as u8, r.range(0, 256) as u8]);
        let (cx, cy) = (r.range(0, w), r.range(0, h));
        let (sw, sh) = (r.range(w / 12, w / 3), r.range(h / 12, h / 3));
        let disc = r.range(0, 2) == 0;
        for y in cy.saturating_sub(sh / 2)..(cy + sh / 2).min(h) {
            for x in cx.saturating_sub(sw / 2)..(cx + sw / 2).min(w) {
                if disc {
                    let (dx, dy) = ((x as f32 - cx as f32) / (sw as f32 / 2.0), (y as f32 - cy as f32) / (sh as f32 / 2.0));
                    if dx * dx + dy * dy > 1.0 {
                        continue;
                    }
                }
                img.put_pixel(x, y, col);
            }
        }
    }
    // mild deterministic noise
    for (i, p) in img.pixels_mut().enumerate() {
        let n = (seed.wrapping_mul(31).wrapping_add(i as u64).wrapping_mul(0x9E3779B97F4A7C15) >> 59) as i16 - 16;
        for c in p.0.iter_mut() {
            *c = (*c as i16 + n / 3).clamp(0, 255) as u8;
        }
    }
    img
}

fn jpeg_bytes(img: &RgbImage, q: u8) -> Vec<u8> {
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, q).write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgb8).unwrap();
    out
}

fn png_bytes(img: &RgbImage) -> Vec<u8> {
    let mut out = vec![];
    image::codecs::png::PngEncoder::new(&mut out).write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgb8).unwrap();
    out
}

/// Insert a JPEG COM segment right after SOI: bytes change, pixels do not.
fn jpeg_with_comment(src: &[u8], text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xFE];
    out.extend_from_slice(&((text.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(&src[2..]);
    out
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct FileEntry {
    path: String,
    kind: String,
    base: Option<u32>,
    size: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize, Default, Debug)]
struct Manifest {
    version: u32,
    seed: u64,
    files: Vec<FileEntry>,
    /// Groups of paths whose bytes are identical by construction.
    exact_groups: Vec<ExactTruth>,
    /// Groups of distinct-content images derived from the same base picture.
    similar_groups: Vec<SimilarTruth>,
    /// Files that must be reported as unreadable/undecodable, never grouped.
    broken: Vec<String>,
    notes: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct ExactTruth {
    paths: Vec<String>,
    physical_files: u32,
    size: u64,
    recoverable_bytes: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct SimilarTruth {
    base: u32,
    paths: Vec<String>,
}

struct Writer {
    root: PathBuf,
    m: Manifest,
}

impl Writer {
    fn put(&mut self, rel: &str, bytes: &[u8], kind: &str, base: Option<u32>) {
        let p = self.root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        self.m.files.push(FileEntry { path: rel.replace('\\', "/"), kind: kind.into(), base, size: bytes.len() as u64, sha256: format!("{:x}", Sha256::digest(bytes)) });
    }
}

fn sha_of(path: &Path) -> String {
    format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
}

fn gen(out: &Path, seed: u64) {
    if out.exists() {
        fs::remove_dir_all(out).unwrap();
    }
    fs::create_dir_all(out).unwrap();
    let mut w = Writer { root: out.to_path_buf(), m: Manifest { version: 1, seed, ..Default::default() } };
    let n_base = 24u32;
    let mut base_jpeg: Vec<Vec<u8>> = vec![];
    let mut base_img: Vec<RgbImage> = vec![];
    for b in 0..n_base {
        let img = synth(seed * 1000 + b as u64, 480 + (b % 3) * 40, 360 + (b % 4) * 20);
        let j = jpeg_bytes(&img, 92);
        w.put(&format!("A/base_{b:02}.jpg"), &j, "base", Some(b));
        base_jpeg.push(j);
        base_img.push(img);
    }
    let mut exact: Vec<(Vec<String>, u32, u64)> = vec![];
    let mut similar: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for b in 0..n_base {
        similar.entry(b).or_default().push(format!("A/base_{b:02}.jpg"));
    }

    // Byte-identical copies with different names / folders.
    let copies: &[(u32, &[&str])] = &[
        (0, &["B/holiday_001.jpg", "A/nested/deeper/IMG_0000_copy.jpg"]),
        (1, &["B/beach.jpg"]),
        (2, &["B/IMG_2.JPG", "C/x/IMG_2 (1).jpg", "C/y/other_name.jpeg"]),
        (3, &["A/nested/b3.jpg"]),
    ];
    for (b, names) in copies {
        let mut paths = vec![format!("A/base_{b:02}.jpg")];
        for n in names.iter() {
            w.put(n, &base_jpeg[*b as usize], "exact-copy", Some(*b));
            paths.push(n.to_string());
        }
        let size = base_jpeg[*b as usize].len() as u64;
        exact.push((paths.clone(), paths.len() as u32, size));
    }

    // Same filename, different content, different folders.
    w.put("D/one/photo.jpg", &base_jpeg[10], "same-name-different", Some(10));
    w.put("D/two/photo.jpg", &base_jpeg[11], "same-name-different", Some(11));
    similar.get_mut(&10).unwrap().push("D/one/photo.jpg".into());
    similar.get_mut(&11).unwrap().push("D/two/photo.jpg".into());
    // (those two are byte-identical to A/base_10 / A/base_11 -> they are exact copies as well)
    exact.push((vec!["A/base_10.jpg".into(), "D/one/photo.jpg".into()], 2, base_jpeg[10].len() as u64));
    exact.push((vec!["A/base_11.jpg".into(), "D/two/photo.jpg".into()], 2, base_jpeg[11].len() as u64));
    // genuinely different content that shares a file name:
    let diff_a = jpeg_bytes(&synth(seed * 77 + 1, 400, 300), 90);
    let diff_b = jpeg_bytes(&synth(seed * 77 + 2, 400, 300), 90);
    w.put("D/three/same.jpg", &diff_a, "same-name-different", Some(100));
    w.put("D/four/same.jpg", &diff_b, "same-name-different", Some(101));
    similar.insert(100, vec!["D/three/same.jpg".into()]);
    similar.insert(101, vec!["D/four/same.jpg".into()]);

    // Variants: similar, never exact.
    let b = 5usize;
    let reenc = {
        let d = image::load_from_memory(&base_jpeg[b]).unwrap().to_rgb8();
        jpeg_bytes(&d, 55)
    };
    w.put("V/base05_reenc_q55.jpg", &reenc, "variant-reencode", Some(5));
    let resized = jpeg_bytes(&DynamicImage::ImageRgb8(base_img[b].clone()).resize_exact(base_img[b].width() / 2, base_img[b].height() / 2, FilterType::Lanczos3).to_rgb8(), 85);
    w.put("V/base05_half.jpg", &resized, "variant-resize", Some(5));
    let rot = jpeg_bytes(&DynamicImage::ImageRgb8(base_img[b].clone()).rotate90().to_rgb8(), 85);
    w.put("V/base05_rot90.jpg", &rot, "variant-rotate", Some(5));
    w.put("V/base05_meta.jpg", &jpeg_with_comment(&base_jpeg[b], "edited metadata only"), "variant-metadata", Some(5));
    w.put("V/base05.png", &png_bytes(&base_img[b]), "variant-png", Some(5));
    for (name, fmt, kind) in [
        ("V/base05.bmp", image::ImageFormat::Bmp, "variant-bmp"),
        ("V/base05.tif", image::ImageFormat::Tiff, "variant-tiff"),
        ("V/base05.gif", image::ImageFormat::Gif, "variant-gif"),
        ("V/base05.webp", image::ImageFormat::WebP, "variant-webp"),
    ] {
        let mut buf = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(DynamicImage::ImageRgb8(base_img[b].clone()).to_rgba8()).write_to(&mut buf, fmt).unwrap();
        w.put(name, &buf.into_inner(), kind, Some(5));
    }
    let bright = {
        let mut im = base_img[b].clone();
        for p in im.pixels_mut() {
            for c in p.0.iter_mut() {
                *c = ((*c as f32) * 1.08 + 6.0).min(255.0) as u8;
            }
        }
        jpeg_bytes(&im, 90)
    };
    w.put("V/base05_bright.jpg", &bright, "variant-brightness", Some(5));
    for p in ["V/base05_reenc_q55.jpg", "V/base05_half.jpg", "V/base05_rot90.jpg", "V/base05_meta.jpg", "V/base05.png", "V/base05_bright.jpg", "V/base05.bmp", "V/base05.tif", "V/base05.gif", "V/base05.webp"] {
        similar.get_mut(&5).unwrap().push(p.into());
    }
    // a second family: reencode + 270 rotation of base 7
    let b7 = 7usize;
    w.put("V/base07_reenc_q60.jpg", &jpeg_bytes(&image::load_from_memory(&base_jpeg[b7]).unwrap().to_rgb8(), 60), "variant-reencode", Some(7));
    w.put("V/base07_rot270.jpg", &jpeg_bytes(&DynamicImage::ImageRgb8(base_img[b7].clone()).rotate270().to_rgb8(), 85), "variant-rotate", Some(7));
    similar.get_mut(&7).unwrap().extend(["V/base07_reenc_q60.jpg".to_string(), "V/base07_rot270.jpg".to_string()]);

    // Unicode and long paths.
    let uni = "U/ünïcödé_фото_写真/ファイル.jpg";
    w.put(uni, &base_jpeg[12], "exact-copy", Some(12));
    exact.push((vec!["A/base_12.jpg".into(), uni.into()], 2, base_jpeg[12].len() as u64));
    let long_dir: String = (0..9).map(|i| format!("segment_{i}_{}", "x".repeat(24))).collect::<Vec<_>>().join("/");
    let long_rel = format!("L/{long_dir}/long_path_copy.jpg");
    w.put(&long_rel, &base_jpeg[13], "exact-copy", Some(13));
    exact.push((vec!["A/base_13.jpg".into(), long_rel.clone()], 2, base_jpeg[13].len() as u64));
    w.m.notes.push(format!("long path length (relative) = {}", long_rel.len()));

    // Broken inputs.
    w.put("E/truncated.jpg", &base_jpeg[14][..base_jpeg[14].len() / 3], "broken", None);
    w.put("E/empty.jpg", &[], "broken-empty", None);
    let mut garbage = vec![0u8; 4096];
    let mut r = Rng::new(seed ^ 0xBAD);
    for g in garbage.iter_mut() {
        *g = r.next() as u8;
    }
    w.put("E/garbage.jpg", &garbage, "broken", None);
    w.m.broken.extend(["E/truncated.jpg".to_string(), "E/garbage.jpg".to_string()]);
    w.m.notes.push("E/empty.jpg has size 0: skipped by min_size, never grouped".into());

    // Hard links (+ an independent exact copy) and a junction loop.
    w.put("H/orig.jpg", &base_jpeg[15], "hardlink-origin", Some(15));
    fs::hard_link(out.join("H/orig.jpg"), out.join("H/link.jpg")).unwrap();
    let sz = base_jpeg[15].len() as u64;
    w.m.files.push(FileEntry { path: "H/link.jpg".into(), kind: "hardlink".into(), base: Some(15), size: sz, sha256: sha_of(&out.join("H/link.jpg")) });
    w.put("H/independent_copy.jpg", &base_jpeg[15], "exact-copy", Some(15));
    exact.push((vec!["A/base_15.jpg".into(), "H/orig.jpg".into(), "H/link.jpg".into(), "H/independent_copy.jpg".into()], 3, sz));
    let junction = out.join("J/loop");
    fs::create_dir_all(out.join("J")).unwrap();
    let st = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(out.join("A")).output();
    match st {
        Ok(o) if o.status.success() => w.m.notes.push("J/loop is a directory junction to A (must not cause double counting when links are not followed)".into()),
        _ => w.m.notes.push("junction creation failed on this host".into()),
    }

    for (paths, physical, size) in exact {
        let mut paths = paths;
        paths.sort();
        paths.dedup();
        w.m.exact_groups.push(ExactTruth { paths, physical_files: physical, size, recoverable_bytes: (physical as u64 - 1) * size });
    }
    for (base, mut paths) in similar {
        paths.sort();
        paths.dedup();
        w.m.similar_groups.push(SimilarTruth { base, paths });
    }
    let json = serde_json::to_string_pretty(&w.m).unwrap();
    fs::write(out.join("manifest.json"), json).unwrap();
    println!("fixture written: {} files, {} exact groups", w.m.files.len(), w.m.exact_groups.len());
}

fn mutate(out: &Path) {
    let mf: Manifest = serde_json::from_slice(&fs::read(out.join("manifest.json")).unwrap()).unwrap();
    let find = |p: &str| mf.files.iter().find(|f| f.path == p).cloned().unwrap();
    let mut exact = mf.exact_groups.clone();
    // 1. add a new copy of base_01 (joins an existing exact group)
    fs::create_dir_all(out.join("M")).unwrap();
    fs::copy(out.join("A/base_01.jpg"), out.join("M/new_copy_of_01.jpg")).unwrap();
    // 2. change B/holiday_001.jpg so it leaves base_00's group
    let other = fs::read(out.join("A/base_09.jpg")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(out.join("B/holiday_001.jpg"), &other).unwrap();
    // 3. rename A/base_03.jpg (keeps content+mtime)
    fs::rename(out.join("A/base_03.jpg"), out.join("A/renamed_03.jpg")).unwrap();
    // 4. remove C/y/other_name.jpeg
    fs::remove_file(out.join("C/y/other_name.jpeg")).unwrap();
    let _ = find("A/base_00.jpg");

    for g in exact.iter_mut() {
        g.paths.retain(|p| p != "B/holiday_001.jpg" && p != "C/y/other_name.jpeg");
        for p in g.paths.iter_mut() {
            if p == "A/base_03.jpg" {
                *p = "A/renamed_03.jpg".into();
            }
            // physical_files bookkeeping is recomputed below
        }
    }
    for g in exact.iter_mut() {
        if g.paths.contains(&"A/base_01.jpg".to_string()) {
            g.paths.push("M/new_copy_of_01.jpg".into());
        }
    }
    // B/holiday_001.jpg now equals A/base_09.jpg
    for g in exact.iter_mut() {
        if g.paths.contains(&"A/base_09.jpg".to_string()) {
            g.paths.push("B/holiday_001.jpg".into());
        }
    }
    let mut groups: Vec<ExactTruth> = vec![];
    for mut g in exact {
        g.paths.sort();
        g.paths.dedup();
        let hard = g.paths.iter().filter(|p| p.starts_with("H/orig") || p.starts_with("H/link")).count();
        let physical = (g.paths.len() - if hard == 2 { 1 } else { 0 }) as u32;
        if physical >= 2 {
            g.physical_files = physical;
            g.recoverable_bytes = (physical as u64 - 1) * g.size;
            groups.push(g);
        }
    }
    // base_09 had no copies before; ensure a group exists for it
    if !groups.iter().any(|g| g.paths.contains(&"A/base_09.jpg".to_string())) {
        groups.push(ExactTruth { paths: vec!["A/base_09.jpg".into(), "B/holiday_001.jpg".into()], physical_files: 2, size: other.len() as u64, recoverable_bytes: other.len() as u64 });
    }
    #[derive(Serialize)]
    struct After {
        exact_groups: Vec<ExactTruth>,
        expected_added: u32,
        expected_changed: u32,
        expected_renamed: u32,
        expected_missing: u32,
    }
    let after = After { exact_groups: groups, expected_added: 2, expected_changed: 1, expected_renamed: 1, expected_missing: 2 };
    // Added = M/new_copy_of_01.jpg and A/renamed_03.jpg (as a path). Missing = A/base_03.jpg (renamed away) and C/y/other_name.jpeg.
    fs::write(out.join("expected-after.json"), serde_json::to_string_pretty(&after).unwrap()).unwrap();
    println!("mutations applied");
}

fn bench(out: &Path, files: usize, dup_pct: usize, sim_pct: usize, seed: u64) {
    fs::create_dir_all(out).unwrap();
    let mut r = Rng::new(seed);
    let unique = files * (100 - dup_pct - sim_pct) / 100;
    let mut bases: Vec<Vec<u8>> = vec![];
    let mut total_bytes = 0u64;
    let mut n = 0usize;
    let mut manifest_lines: Vec<String> = vec![];
    for i in 0..unique {
        let img = synth(seed * 7919 + i as u64, 800, 600);
        let j = jpeg_bytes(&img, 85);
        let dir = out.join(format!("d{:03}", i / 200));
        fs::create_dir_all(&dir).unwrap();
        let rel = format!("d{:03}/img_{:06}.jpg", i / 200, i);
        fs::write(out.join(&rel), &j).unwrap();
        total_bytes += j.len() as u64;
        n += 1;
        manifest_lines.push(format!("unique\t{rel}\t{}\tbase={}", j.len(), if i < 2000 { i as i64 } else { -1 }));
        if bases.len() < 2000 {
            bases.push(j);
        }
    }
    for k in 0..(files * dup_pct / 100) {
        let bi = (r.next() as usize) % bases.len();
        let src = &bases[bi];
        let rel = format!("dup/{:03}/copy_{:06}.jpg", k / 200, k);
        fs::create_dir_all(out.join(&rel).parent().unwrap()).unwrap();
        fs::write(out.join(&rel), src).unwrap();
        total_bytes += src.len() as u64;
        n += 1;
        manifest_lines.push(format!("exact-copy\t{rel}\t{}\tbase={}", src.len(), bi));
    }
    for k in 0..(files * sim_pct / 100) {
        let bi = (r.next() as usize) % bases.len();
        let src = &bases[bi];
        let img = image::load_from_memory(src).unwrap().to_rgb8();
        let v = jpeg_bytes(&img, 55 + (k % 20) as u8);
        let rel = format!("sim/{:03}/variant_{:06}.jpg", k / 200, k);
        fs::create_dir_all(out.join(&rel).parent().unwrap()).unwrap();
        fs::write(out.join(&rel), &v).unwrap();
        total_bytes += v.len() as u64;
        n += 1;
        manifest_lines.push(format!("similar-variant\t{rel}\t{}\tbase={}", v.len(), bi));
    }
    fs::write(out.join("bench-manifest.tsv"), manifest_lines.join("\n")).unwrap();
    println!("bench dataset: {n} files, {total_bytes} bytes, dup {dup_pct}%, similar {sim_pct}%, seed {seed}");
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("gen") => gen(Path::new(&a[2]), a.get(3).and_then(|s| s.parse().ok()).unwrap_or(1)),
        Some("mutate") => mutate(Path::new(&a[2])),
        Some("bench") => bench(Path::new(&a[2]), a[3].parse().unwrap(), a[4].parse().unwrap(), a[5].parse().unwrap(), a.get(6).and_then(|s| s.parse().ok()).unwrap_or(1)),
        _ => eprintln!("usage: fixture-gen gen|mutate|bench ..."),
    }
}
