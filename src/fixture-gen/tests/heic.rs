//! HEIC (iPhone) pictures: decoded upright by Windows' own decoder, shown, matched with the same photo as JPG, and exact copies found.
//! The HEIC files are written while the test runs with Windows' own HEIF encoder; on a PC without Microsoft's HEIF/HEVC extensions the
//! tests have nothing to work with and return early.

use dupelens_core::kinds::{self, Category};
use dupelens_core::scan::run_scan;
use dupelens_core::store::Store;
use dupelens_core::{heic, imaging, CancelToken, ScanConfig, SimilarityConfig};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A picture with structure in every part (so rotations and different pictures are easy to tell apart).
fn picture(seed: u32, w: u32, h: u32) -> image::RgbImage {
    image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
        let s = seed as f32;
        let r = (128.0 + 100.0 * ((fx * (3.0 + s)).sin() * (fy * 2.0).cos())) as u8;
        let g = (128.0 + 100.0 * ((fy * (5.0 + s * 0.7)).sin())) as u8;
        let b = if (x / (60 + seed * 10) + y / 90) % 2 == 0 { 220 } else { 30 };
        image::Rgb([r, g, b])
    })
}

fn gray(img: &image::DynamicImage) -> Vec<u8> {
    imaging::gray32(img).into_raw()
}

/// (folder, source PNG, whether HEIC can be written here)
fn world() -> Option<(tempfile::TempDir, PathBuf)> {
    let td = tempfile::tempdir().unwrap();
    let r = td.path().join("photos");
    std::fs::create_dir_all(r.join("iPhone")).unwrap();
    let src = td.path().join("source.png");
    picture(1, 1200, 800).save(&src).unwrap();
    if let Err(e) = heic::write_heic(&src, &r.join("iPhone").join("IMG_0001.HEIC"), 1) {
        eprintln!("HEIC cannot be written on this PC ({e}): test skipped");
        return None;
    }
    heic::write_heic(&src, &r.join("iPhone").join("IMG_0002.HEIC"), 6).unwrap();
    std::fs::copy(r.join("iPhone").join("IMG_0001.HEIC"), r.join("IMG_0001 copy.HEIC")).unwrap();
    // the same photo exported as JPG, and an unrelated photo
    image::DynamicImage::ImageRgb8(picture(1, 1200, 800)).save(r.join("IMG_0001.jpg")).unwrap();
    let other = td.path().join("other.png");
    picture(7, 1200, 800).save(&other).unwrap();
    heic::write_heic(&other, &r.join("iPhone").join("IMG_0099.HEIC"), 1).unwrap();
    Some((td, r))
}

#[test]
fn heic_pictures_are_decoded_upright() {
    let Some((_td, r)) = world() else { return };
    let (w, h, px) = heic::decode(&r.join("iPhone").join("IMG_0001.HEIC"), None).unwrap();
    assert_eq!((w, h), (1200, 800));
    assert_eq!(px.len(), 1200 * 800 * 4);
    // stored with orientation 6 ("turn 90 degrees clockwise to view"): read back portrait, and turned the right way
    let (w6, h6, px6) = heic::decode(&r.join("iPhone").join("IMG_0002.HEIC"), None).unwrap();
    assert_eq!((w6, h6), (800, 1200));
    assert_eq!(heic::dimensions(&r.join("iPhone").join("IMG_0002.HEIC")).unwrap(), (800, 1200));
    let decoded = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w6, h6, px6).unwrap());
    let original = image::DynamicImage::ImageRgb8(picture(1, 1200, 800));
    let (cw, ccw) = (imaging::correlation(&gray(&decoded), &gray(&original.rotate90())), imaging::correlation(&gray(&decoded), &gray(&original.rotate270())));
    assert!(cw > 0.95 && cw > ccw + 0.2, "clockwise {cw}, counter-clockwise {ccw}");
    // thumbnails and the details size go through the same decoder
    let (tw, th, _) = imaging::thumbnail_rgba(&r.join("iPhone").join("IMG_0002.HEIC"), 300).unwrap();
    assert_eq!((tw, th), (200, 300));
    assert_eq!(dupelens_core::photo::photo_details(&r.join("iPhone").join("IMG_0002.HEIC")).unwrap().width, Some(800));
}

#[test]
fn heic_copies_and_the_same_photo_as_jpg_are_found() {
    let Some((_td, r)) = world() else { return };
    let cfg = ScanConfig {
        roots: vec![r.clone()],
        excluded: vec![],
        extensions: kinds::extensions_for(&[Category::Picture]),
        similarity: Some(SimilarityConfig { threshold: 6, rotation_invariant: true }),
        io_threads: 2,
        cpu_threads: 2,
        ..Default::default()
    };
    let out = run_scan(&Store::open_in_memory().unwrap(), &cfg, &CancelToken::new(), None).unwrap();
    let name = |p: &Path| p.file_name().unwrap().to_string_lossy().to_string();
    let exact: BTreeSet<BTreeSet<String>> = out.exact_groups.iter().map(|g| g.files.iter().map(|f| name(&f.path)).collect()).collect();
    assert_eq!(exact, [["IMG_0001 copy.HEIC", "IMG_0001.HEIC"].iter().map(|s| s.to_string()).collect()].into_iter().collect());
    assert_eq!(out.stats.decode_failed, 0, "{:?}", out.issues);
    let similar: Vec<BTreeSet<String>> = out.similar_groups.iter().map(|g| g.files.iter().map(|f| name(&f.path)).collect()).collect();
    eprintln!("similar: {similar:?}");
    let g = similar.iter().find(|g| g.contains("IMG_0001.jpg")).expect("the JPG and its HEIC are grouped");
    assert!(g.contains("IMG_0001.HEIC") || g.contains("IMG_0001 copy.HEIC"), "{g:?}");
    assert!(g.contains("IMG_0002.HEIC"), "the turned HEIC of the same photo: {g:?}");
    assert!(similar.iter().all(|g| !g.contains("IMG_0099.HEIC")), "an unrelated photo: {similar:?}");
}

#[test]
fn the_ffmpeg_way_also_turns_upright_and_damaged_files_are_reported() {
    let Some((td, r)) = world() else { return };
    if let Some(ff) = dupelens_core::video::locate_ffmpeg() {
        let (w, h, _) = dupelens_core::video::still_rgba(&ff, &r.join("iPhone").join("IMG_0002.HEIC"), 2000).unwrap();
        assert_eq!((w, h), (800, 1200), "FFmpeg applies the stored rotation too");
        let (w, h, _) = dupelens_core::video::still_rgba(&ff, &r.join("iPhone").join("IMG_0001.HEIC"), 300).unwrap();
        assert_eq!((w, h), (300, 200));
    }
    let bad = td.path().join("broken.heic");
    std::fs::write(&bad, vec![0x42u8; 5000]).unwrap();
    let e = heic::decode(&bad, Some(100)).unwrap_err();
    assert!(e.contains("cannot be decoded"), "{e}");
    assert!(imaging::analyze(&bad).is_err());
}
