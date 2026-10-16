//! Image decoding (EXIF-orientation aware) and perceptual signatures.
//! Perceptual data is only ever used for *similar* matches, never to claim exact equality.

use crate::store::ImageInfo;
use crate::{Error, Result};
use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, Limits, RgbImage};
use std::io::BufReader;
use std::path::Path;

pub const SIG_SIDE: usize = 16;
/// Bump when the perceptual pipeline changes; the store then discards cached signatures.
pub const ANALYSIS_VERSION: &str = "2";
const MAX_ALLOC: u64 = 768 * 1024 * 1024;
const MAX_DIM: u32 = 40_000;
const BIG_PIXELS: u64 = 24_000_000;
static BIG_DECODE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn img_err(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::Image { path: path.to_path_buf(), message: e.to_string() }
}

pub fn is_decodable(path: &Path) -> bool {
    crate::heic::supports(path)
        || matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("jpg" | "jpeg" | "jpe" | "jfif" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp")
    )
}

/// Read only the header: (width, height) before EXIF orientation.
pub fn dimensions(path: &Path) -> Result<(u32, u32)> {
    if crate::heic::supports(path) {
        return crate::heic::dimensions(path).map_err(|e| img_err(path, e));
    }
    let r = ImageReader::open(path).map_err(|e| Error::io(path, e))?.with_guessed_format().map_err(|e| Error::io(path, e))?;
    r.into_dimensions().map_err(|e| img_err(path, e))
}

fn is_jpeg_ext(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("jpg" | "jpeg" | "jpe" | "jfif")
    )
}

/// Heuristic: a healthy JPEG has an end-of-image marker (FF D9) near its end. Some lenient decoders
/// return a partial picture for cut-off files; those must not silently join similarity results.
fn jpeg_looks_truncated(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = crate::identity::open_for_read(path) else { return false };
    let Ok(len) = f.seek(SeekFrom::End(0)) else { return false };
    let tail = len.min(64 * 1024);
    let mut buf = vec![0u8; tail as usize];
    if f.seek(SeekFrom::Start(len - tail)).is_err() || f.read_exact(&mut buf).is_err() {
        return false;
    }
    !buf.windows(2).any(|w| w == [0xFF, 0xD9])
}

struct Scaled {
    img: DynamicImage,
    orig_w: u32,
    orig_h: u32,
}

fn exif_orientation(path: &Path) -> image::metadata::Orientation {
    let Ok(f) = crate::identity::open_for_read(path) else { return image::metadata::Orientation::NoTransforms };
    let mut br = std::io::BufReader::with_capacity(64 * 1024, f);
    exif::Reader::new()
        .read_from_container(&mut br)
        .ok()
        .and_then(|e| e.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)))
        .and_then(|v| image::metadata::Orientation::from_exif(v as u8))
        .unwrap_or(image::metadata::Orientation::NoTransforms)
}

/// JPEG decoded straight to a reduced size (DCT-domain 1/2, 1/4 or 1/8 scaling), so a large photo is never
/// fully expanded in memory. The result is at least `min_side` on one axis. Returns Err for pixel formats
/// the scaled path does not handle (the caller falls back to the full decoder).
fn decode_jpeg_scaled(path: &Path, min_side: u16) -> Result<Scaled> {
    use image::metadata::Orientation as O;
    if jpeg_looks_truncated(path) {
        return Err(img_err(path, "the file looks cut off (no end marker); it may be damaged"));
    }
    let f = crate::identity::open_for_read(path).map_err(|e| Error::io(path, e))?;
    let mut d = jpeg_decoder::Decoder::new(std::io::BufReader::with_capacity(64 * 1024, f));
    d.read_info().map_err(|e| img_err(path, e))?;
    let full = d.info().ok_or_else(|| img_err(path, "no JPEG header"))?;
    if (full.width as u32) > MAX_DIM || (full.height as u32) > MAX_DIM {
        return Err(img_err(path, "image dimensions are too large"));
    }
    d.scale(min_side, min_side).map_err(|e| img_err(path, e))?;
    let px = d.decode().map_err(|e| img_err(path, e))?;
    let out = d.info().ok_or_else(|| img_err(path, "no JPEG header"))?;
    let (w, h) = (out.width as u32, out.height as u32);
    let mut img = match out.pixel_format {
        jpeg_decoder::PixelFormat::L8 => DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, px).ok_or_else(|| img_err(path, "bad pixel buffer"))?),
        jpeg_decoder::PixelFormat::RGB24 => DynamicImage::ImageRgb8(RgbImage::from_raw(w, h, px).ok_or_else(|| img_err(path, "bad pixel buffer"))?),
        _ => return Err(img_err(path, "pixel format needs the full decoder")),
    };
    let o = exif_orientation(path);
    img.apply_orientation(o);
    let swap = matches!(o, O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH);
    let (ow, oh) = (full.width as u32, full.height as u32);
    Ok(Scaled { img, orig_w: if swap { oh } else { ow }, orig_h: if swap { ow } else { oh } })
}

/// Decode with limits and apply the EXIF orientation so pixels are upright.
pub fn decode_oriented(path: &Path) -> Result<DynamicImage> {
    if crate::heic::supports(path) {
        return heic_image(path, None);
    }
    if !is_decodable(path) {
        return Err(img_err(path, "this format cannot be decoded by this build"));
    }
    if is_jpeg_ext(path) && jpeg_looks_truncated(path) {
        return Err(img_err(path, "the file looks cut off (no end marker); it may be damaged"));
    }
    let mut reader = ImageReader::open(path).map_err(|e| Error::io(path, e))?.with_guessed_format().map_err(|e| Error::io(path, e))?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_ALLOC);
    limits.max_image_width = Some(MAX_DIM);
    limits.max_image_height = Some(MAX_DIM);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| img_err(path, e))?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    // A full decode of a very large picture (e.g. a 40 MB TIFF/PNG, 50+ megapixels) needs hundreds of MB.
    // Only one such decode runs at a time, so several workers cannot exhaust a small PC's memory.
    let (w, h) = decoder.dimensions();
    let _gate = if (w as u64) * (h as u64) > BIG_PIXELS { Some(BIG_DECODE.lock().unwrap_or_else(|e| e.into_inner())) } else { None };
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| img_err(path, e))?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// Box (area) resample of a square-or-rect gray buffer.
fn box_resample(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    let mut out = vec![0u8; dw * dh];
    for y in 0..dh {
        let y0 = y * sh / dh;
        let y1 = (((y + 1) * sh).div_ceil(dh)).max(y0 + 1).min(sh);
        for x in 0..dw {
            let x0 = x * sw / dw;
            let x1 = (((x + 1) * sw).div_ceil(dw)).max(x0 + 1).min(sw);
            let mut sum = 0u32;
            let mut n = 0u32;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    sum += src[yy * sw + xx] as u32;
                    n += 1;
                }
            }
            out[y * dw + x] = (sum / n.max(1)) as u8;
        }
    }
    out
}

/// Rotate a square gray buffer by 90 degrees clockwise `times` times.
pub fn rotate_square(src: &[u8], side: usize, times: usize) -> Vec<u8> {
    let mut cur = src.to_vec();
    for _ in 0..(times % 4) {
        let mut next = vec![0u8; side * side];
        for y in 0..side {
            for x in 0..side {
                next[x * side + (side - 1 - y)] = cur[y * side + x];
            }
        }
        cur = next;
    }
    cur
}

fn dhash_of(gray32: &[u8]) -> u64 {
    // 9 columns x 8 rows; bit = left pixel brighter than right neighbour.
    let g = box_resample(gray32, 32, 32, 9, 8);
    let mut h = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            h <<= 1;
            if g[y * 9 + x] > g[y * 9 + x + 1] {
                h |= 1;
            }
        }
    }
    h
}

fn ahash_of(gray32: &[u8]) -> u64 {
    let g = box_resample(gray32, 32, 32, 8, 8);
    let mean = g.iter().map(|&v| v as u32).sum::<u32>() / 64;
    g.iter().fold(0u64, |h, &v| (h << 1) | (v as u32 > mean) as u64)
}

/// (dHash, aHash) of a 32 x 32 grey picture, upright only (video frames are never rotated).
pub fn frame_hashes(gray32: &[u8]) -> (u64, u64) {
    (dhash_of(gray32), ahash_of(gray32))
}

pub fn signature_from_gray(gray32: &[u8]) -> ([u64; 4], u64, Vec<u8>) {
    let mut dh = [0u64; 4];
    for (r, slot) in dh.iter_mut().enumerate() {
        *slot = dhash_of(&rotate_square(gray32, 32, r));
    }
    (dh, ahash_of(gray32), box_resample(gray32, 32, 32, SIG_SIDE, SIG_SIDE))
}

pub fn gray32(img: &DynamicImage) -> GrayImage {
    // thumbnail_exact box-averages first, which measured 3.7x cheaper than a Triangle resize at equal match quality.
    img.thumbnail_exact(32, 32).to_luma8()
}

/// A HEIC/HEIF/AVIF picture, upright, longest side at most `max_side`.
fn heic_image(path: &Path, max_side: Option<u32>) -> Result<DynamicImage> {
    let (w, h, px) = crate::heic::decode(path, max_side).map_err(|e| img_err(path, e))?;
    image::RgbaImage::from_raw(w, h, px).map(DynamicImage::ImageRgba8).ok_or_else(|| img_err(path, "the decoded picture has the wrong size"))
}

pub fn analyze(path: &Path) -> Result<ImageInfo> {
    if crate::heic::supports(path) {
        // decoded small (the signature needs 32 x 32), the size of the picture itself from the header
        let img = heic_image(path, Some(256))?;
        let (w, h) = crate::heic::dimensions(path).map_err(|e| img_err(path, e))?;
        let g = gray32(&img);
        let (dhash, ahash, sig) = signature_from_gray(g.as_raw());
        return Ok(ImageInfo { width: w, height: h, dhash, ahash, sig });
    }
    if is_jpeg_ext(path) {
        if let Ok(s) = decode_jpeg_scaled(path, 64) {
            let g = gray32(&s.img);
            let (dhash, ahash, sig) = signature_from_gray(g.as_raw());
            return Ok(ImageInfo { width: s.orig_w, height: s.orig_h, dhash, ahash, sig });
        }
    }
    let img = decode_oriented(path)?;
    let (w, h) = (img.width(), img.height());
    let g = gray32(&img);
    let (dhash, ahash, sig) = signature_from_gray(g.as_raw());
    Ok(ImageInfo { width: w, height: h, dhash, ahash, sig })
}

/// Pearson correlation of two equal-length signatures; 1.0 = same structure, insensitive to brightness/contrast.
pub fn correlation(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len().min(b.len()) as f32;
    if n == 0.0 {
        return 0.0;
    }
    let ma = a.iter().map(|&v| v as f32).sum::<f32>() / n;
    let mb = b.iter().map(|&v| v as f32).sum::<f32>() / n;
    let (mut sab, mut saa, mut sbb) = (0f32, 0f32, 0f32);
    for (&x, &y) in a.iter().zip(b) {
        let (dx, dy) = (x as f32 - ma, y as f32 - mb);
        sab += dx * dy;
        saa += dx * dx;
        sbb += dy * dy;
    }
    if saa < 1e-3 || sbb < 1e-3 {
        // flat images: equal only if both flat with close means
        return if saa < 1e-3 && sbb < 1e-3 && (ma - mb).abs() < 8.0 { 1.0 } else { 0.0 };
    }
    sab / (saa.sqrt() * sbb.sqrt())
}

/// Scaled, oriented RGBA thumbnail whose longest side is at most `max_side`.
pub fn thumbnail_rgba(path: &Path, max_side: u32) -> Result<(u32, u32, Vec<u8>)> {
    if crate::heic::supports(path) {
        return crate::heic::decode(path, Some(max_side)).map_err(|e| img_err(path, e));
    }
    if is_jpeg_ext(path) {
        if let Ok(s) = decode_jpeg_scaled(path, max_side.min(u16::MAX as u32) as u16) {
            let t = s.img.thumbnail(max_side, max_side).to_rgba8();
            return Ok((t.width(), t.height(), t.into_raw()));
        }
    }
    let img = decode_oriented(path)?;
    let t = img.thumbnail(max_side, max_side).to_rgba8();
    Ok((t.width(), t.height(), t.into_raw()))
}

#[allow(dead_code)]
fn _unused(_: BufReader<std::fs::File>) {}
