//! Fast card thumbnails and human-readable photo details for the results view.
//!
//! Card thumbnails prefer the small JPEG preview that cameras embed in the EXIF block: it lives in the first
//! few tens of KiB, so a 3-5 MB photo on a network share needs only a short read instead of a full decode.
//! The embedded preview is used only when its aspect ratio matches the photo (some cameras pad it with bars).

use crate::identity::{filetime_to_unix_ns, open_for_read};
use crate::imaging;
use crate::{Error, Result};
use image::{DynamicImage, ImageDecoder, ImageReader};
use std::io::{BufReader, Read};
use std::os::windows::fs::MetadataExt;
use std::path::Path;

fn is_jpeg(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("jpg" | "jpeg" | "jpe" | "jfif")
    )
}

fn read_exif(path: &Path) -> Option<exif::Exif> {
    let f = open_for_read(path).ok()?;
    let mut br = BufReader::with_capacity(64 * 1024, f);
    exif::Reader::new().read_from_container(&mut br).ok()
}

fn uint(e: &exif::Exif, tag: exif::Tag, ifd: exif::In) -> Option<u32> {
    e.get_field(tag, ifd).and_then(|f| f.value.get_uint(0))
}

fn ascii(e: &exif::Exif, tag: exif::Tag) -> Option<String> {
    match &e.get_field(tag, exif::In::PRIMARY)?.value {
        exif::Value::Ascii(v) => v.first().map(|s| String::from_utf8_lossy(s).trim().trim_end_matches('\0').to_string()).filter(|s| !s.is_empty()),
        _ => None,
    }
}

fn rational(e: &exif::Exif, tag: exif::Tag) -> Option<f64> {
    match &e.get_field(tag, exif::In::PRIMARY)?.value {
        exif::Value::Rational(v) => v.first().map(|r| r.to_f64()),
        _ => None,
    }
}

fn orientation_of(code: Option<u32>) -> image::metadata::Orientation {
    code.and_then(|v| image::metadata::Orientation::from_exif(v as u8)).unwrap_or(image::metadata::Orientation::NoTransforms)
}

/// The camera's embedded preview, upright, if present and shaped like the photo.
fn embedded_preview(path: &Path, e: &exif::Exif) -> Option<DynamicImage> {
    let off = uint(e, exif::Tag::JPEGInterchangeFormat, exif::In::THUMBNAIL)? as usize;
    let len = uint(e, exif::Tag::JPEGInterchangeFormatLength, exif::In::THUMBNAIL)? as usize;
    let buf = e.buf();
    let bytes = buf.get(off..off.checked_add(len)?)?;
    let mut img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg).ok()?;
    // compare aspect with the main picture when the photo records its size
    if let (Some(w), Some(h)) = (uint(e, exif::Tag::PixelXDimension, exif::In::PRIMARY), uint(e, exif::Tag::PixelYDimension, exif::In::PRIMARY)) {
        if w > 0 && h > 0 {
            let a = w as f64 / h as f64;
            let b = img.width() as f64 / img.height().max(1) as f64;
            if (a - b).abs() / a > 0.03 {
                return None;
            }
        }
    }
    let _ = path;
    img.apply_orientation(orientation_of(uint(e, exif::Tag::Orientation, exif::In::PRIMARY)));
    Some(img)
}

/// RGBA thumbnail whose longest side is at most `max_side`. Returns (w, h, rgba, from_embedded_preview).
pub fn card_thumbnail(path: &Path, max_side: u32) -> Result<(u32, u32, Vec<u8>, bool)> {
    if is_jpeg(path) {
        if let Some(e) = read_exif(path) {
            if let Some(img) = embedded_preview(path, &e) {
                if img.width().max(img.height()) * 4 >= max_side * 3 {
                    let t = img.thumbnail(max_side, max_side).to_rgba8();
                    return Ok((t.width(), t.height(), t.into_raw(), true));
                }
            }
        }
    }
    let (w, h, d) = imaging::thumbnail_rgba(path, max_side)?;
    Ok((w, h, d, false))
}

#[derive(Clone, Debug, Default)]
pub struct PhotoDetails {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bit_depth: Option<u16>,
    pub dpi: Option<f64>,
    pub orientation: Option<String>,
    pub camera: Option<String>,
    pub date_taken: Option<String>,
    pub created_ns: Option<i64>,
    pub modified_ns: Option<i64>,
    pub format: String,
}

fn orientation_text(v: u32) -> &'static str {
    match v {
        1 => "Top-left (normal)",
        2 => "Top-right (mirrored)",
        3 => "Bottom-right (rotated 180°)",
        4 => "Bottom-left (mirrored)",
        5 => "Left-top (mirrored, rotated)",
        6 => "Right-top (rotated 90°)",
        7 => "Right-bottom (mirrored, rotated)",
        8 => "Left-bottom (rotated 270°)",
        _ => "Unknown",
    }
}

/// JFIF APP0 density (dots per inch) when there is no EXIF resolution.
fn jfif_dpi(path: &Path) -> Option<f64> {
    let mut f = open_for_read(path).ok()?;
    let mut head = [0u8; 20];
    f.read_exact(&mut head).ok()?;
    if head[0..2] != [0xFF, 0xD8] || head[2..4] != [0xFF, 0xE0] || &head[6..11] != b"JFIF\0" {
        return None;
    }
    let units = head[13];
    let x = u16::from_be_bytes([head[14], head[15]]) as f64;
    match units {
        1 if x > 1.0 => Some(x),
        2 if x > 1.0 => Some(x * 2.54),
        _ => None,
    }
}

fn format_exif_date(s: &str) -> String {
    // "2019:08:25 06:34:12" -> "2019-08-25 06:34"
    let s = s.trim();
    if s.len() >= 16 && s.as_bytes()[4] == b':' && s.as_bytes()[7] == b':' {
        format!("{}-{}-{} {}", &s[0..4], &s[5..7], &s[8..10], &s[11..16])
    } else {
        s.to_string()
    }
}

/// Details for files that are not pictures: only what the file system knows.
pub fn basic_details(path: &Path) -> Result<PhotoDetails> {
    let meta = std::fs::metadata(path).map_err(|e| Error::io(path, e))?;
    Ok(PhotoDetails {
        created_ns: Some(filetime_to_unix_ns(meta.creation_time())),
        modified_ns: Some(filetime_to_unix_ns(meta.last_write_time())),
        format: path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default(),
        ..Default::default()
    })
}

/// Everything the details panel shows. Reads the header/EXIF only (no full decode).
pub fn photo_details(path: &Path) -> Result<PhotoDetails> {
    let meta = std::fs::metadata(path).map_err(|e| Error::io(path, e))?;
    let mut d = PhotoDetails {
        created_ns: Some(filetime_to_unix_ns(meta.creation_time())),
        modified_ns: Some(filetime_to_unix_ns(meta.last_write_time())),
        format: path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default(),
        ..Default::default()
    };
    if is_jpeg(path) {
        if let Ok(f) = open_for_read(path) {
            let mut dec = jpeg_decoder::Decoder::new(BufReader::with_capacity(64 * 1024, f));
            if dec.read_info().is_ok() {
                if let Some(info) = dec.info() {
                    d.width = Some(info.width as u32);
                    d.height = Some(info.height as u32);
                    d.bit_depth = Some(match info.pixel_format {
                        jpeg_decoder::PixelFormat::L8 => 8,
                        jpeg_decoder::PixelFormat::L16 => 16,
                        jpeg_decoder::PixelFormat::RGB24 => 24,
                        jpeg_decoder::PixelFormat::CMYK32 => 32,
                    });
                }
            }
        }
    } else if crate::heic::supports(path) {
        if let Ok((w, h)) = crate::heic::dimensions(path) {
            d.width = Some(w);
            d.height = Some(h);
        }
    } else if let Ok(r) = ImageReader::open(path).and_then(|r| r.with_guessed_format()) {
        if let Ok(dec) = r.into_decoder() {
            let (w, h) = dec.dimensions();
            d.width = Some(w);
            d.height = Some(h);
            d.bit_depth = Some(dec.color_type().bits_per_pixel());
        }
    }
    if let Some(e) = read_exif(path) {
        if let Some(o) = uint(&e, exif::Tag::Orientation, exif::In::PRIMARY) {
            d.orientation = Some(orientation_text(o).to_string());
        }
        let make = ascii(&e, exif::Tag::Make);
        let model = ascii(&e, exif::Tag::Model);
        d.camera = match (make, model) {
            (Some(mk), Some(md)) if md.to_lowercase().starts_with(&mk.to_lowercase()) => Some(md),
            (Some(mk), Some(md)) => Some(format!("{mk} {md}")),
            (a, b) => a.or(b),
        };
        d.date_taken = ascii(&e, exif::Tag::DateTimeOriginal).or_else(|| ascii(&e, exif::Tag::DateTime)).map(|s| format_exif_date(&s));
        if let Some(x) = rational(&e, exif::Tag::XResolution) {
            let unit = uint(&e, exif::Tag::ResolutionUnit, exif::In::PRIMARY).unwrap_or(2);
            d.dpi = Some(if unit == 3 { x * 2.54 } else { x });
        }
    }
    if d.dpi.is_none() && is_jpeg(path) {
        d.dpi = jfif_dpi(path);
    }
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    use image::{codecs::jpeg::JpegEncoder, ImageEncoder, RgbImage};

    fn jpeg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let img = RgbImage::from_pixel(w, h, image::Rgb(rgb));
        let mut out = vec![];
        JpegEncoder::new_with_quality(&mut out, 90).write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgb8).unwrap();
        out
    }

    /// Little-endian TIFF/EXIF block like a camera writes: IFD0 (make, model, orientation, resolution),
    /// Exif IFD (date taken, pixel size) and IFD1 pointing at an embedded JPEG preview.
    fn exif_block(orientation: u16, px: (u32, u32), thumb: &[u8]) -> Vec<u8> {
        struct E(u16, u16, u32, Vec<u8>);
        fn ifd(entries: &[E], start: usize, next: u32, data: &mut Vec<u8>) -> Vec<u8> {
            // data area follows the IFD: 2 + 12n + 4 bytes
            let base = start + 2 + 12 * entries.len() + 4;
            let mut out = (entries.len() as u16).to_le_bytes().to_vec();
            for e in entries {
                out.extend_from_slice(&e.0.to_le_bytes());
                out.extend_from_slice(&e.1.to_le_bytes());
                out.extend_from_slice(&e.2.to_le_bytes());
                if e.3.len() <= 4 {
                    let mut v = e.3.clone();
                    v.resize(4, 0);
                    out.extend_from_slice(&v);
                } else {
                    out.extend_from_slice(&((base + data.len()) as u32).to_le_bytes());
                    data.extend_from_slice(&e.3);
                    if data.len() % 2 == 1 {
                        data.push(0);
                    }
                }
            }
            out.extend_from_slice(&next.to_le_bytes());
            out
        }
        let ascii = |s: &str| {
            let mut v = s.as_bytes().to_vec();
            v.push(0);
            v
        };
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&8u32.to_le_bytes());
        // fixed layout: IFD0 at 8 (+data), Exif IFD, IFD1, thumbnail
        let ifd0_entries = |exif_off: u32| {
            vec![
                E(0x010F, 2, 6, ascii("Canon")),
                E(0x0110, 2, 13, ascii("Canon EOS 5D")),
                E(0x0112, 3, 1, orientation.to_le_bytes().to_vec()),
                E(0x011A, 5, 1, [300u32.to_le_bytes(), 1u32.to_le_bytes()].concat()),
                E(0x0128, 3, 1, 2u16.to_le_bytes().to_vec()),
                E(0x8769, 4, 1, exif_off.to_le_bytes().to_vec()),
            ]
        };
        // two passes to learn sizes
        let mut d0 = vec![];
        let probe = ifd(&ifd0_entries(0), 8, 0, &mut d0);
        let exif_off = (8 + probe.len() + d0.len()) as u32;
        let exif_entries = vec![
            E(0x9003, 2, 20, ascii("2019:08:25 06:34:12")),
            E(0xA002, 4, 1, px.0.to_le_bytes().to_vec()),
            E(0xA003, 4, 1, px.1.to_le_bytes().to_vec()),
        ];
        let mut d1 = vec![];
        let probe1 = ifd(&exif_entries, exif_off as usize, 0, &mut d1);
        let ifd1_off = exif_off as usize + probe1.len() + d1.len();
        let thumb_off = ifd1_off + 2 + 12 * 2 + 4;
        let mut d0 = vec![];
        let i0 = ifd(&ifd0_entries(exif_off), 8, ifd1_off as u32, &mut d0);
        let mut d1 = vec![];
        let i1 = ifd(&exif_entries, exif_off as usize, 0, &mut d1);
        let mut d2 = vec![];
        let i2 = ifd(&[E(0x0201, 4, 1, (thumb_off as u32).to_le_bytes().to_vec()), E(0x0202, 4, 1, (thumb.len() as u32).to_le_bytes().to_vec())], ifd1_off, 0, &mut d2);
        t.extend(i0);
        t.extend(d0);
        t.extend(i1);
        t.extend(d1);
        t.extend(i2);
        t.extend_from_slice(thumb);
        t
    }

    fn camera_jpeg(dir: &Path, name: &str, orientation: u16, thumb_size: (u32, u32)) -> std::path::PathBuf {
        let main = jpeg(400, 300, [200, 30, 30]);
        let thumb = jpeg(thumb_size.0, thumb_size.1, [30, 200, 30]);
        let tiff = exif_block(orientation, (400, 300), &thumb);
        let mut app1 = vec![0xFF, 0xE1];
        app1.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        let mut file = vec![0xFF, 0xD8];
        file.extend(app1);
        file.extend_from_slice(&main[2..]);
        let p = dir.join(name);
        std::fs::write(&p, file).unwrap();
        p
    }

    #[test]
    fn embedded_preview_is_used_and_details_are_read() {
        let td = tempfile::tempdir().unwrap();
        let p = camera_jpeg(td.path(), "cam.jpg", 1, (160, 120));
        let (w, h, rgba, embedded) = card_thumbnail(&p, 200).unwrap();
        assert!(embedded, "the camera preview should be used");
        assert!(w.max(h) <= 200 && w > h);
        assert!(rgba[1] > 150 && rgba[0] < 100, "green preview pixels expected, got {:?}", &rgba[..4]);
        let d = photo_details(&p).unwrap();
        assert_eq!(d.camera.as_deref(), Some("Canon EOS 5D"));
        assert_eq!(d.date_taken.as_deref(), Some("2019-08-25 06:34"));
        assert_eq!((d.width, d.height), (Some(400), Some(300)));
        assert_eq!(d.bit_depth, Some(24));
        assert_eq!(d.dpi.map(|v| v.round() as i64), Some(300));
        assert!(d.orientation.unwrap().starts_with("Top-left"));
    }

    #[test]
    fn preview_follows_orientation_and_mismatched_previews_are_ignored() {
        let td = tempfile::tempdir().unwrap();
        let rotated = camera_jpeg(td.path(), "rot.jpg", 6, (160, 120));
        let (w, h, _, embedded) = card_thumbnail(&rotated, 200).unwrap();
        assert!(embedded && h > w, "orientation 6 must give a portrait thumbnail, got {w}x{h}");
        let padded = camera_jpeg(td.path(), "pad.jpg", 1, (160, 160));
        let (_, _, rgba, embedded) = card_thumbnail(&padded, 200).unwrap();
        assert!(!embedded, "a preview with a different shape is not trusted");
        assert!(rgba[0] > 150, "falls back to the real (red) picture");
    }

    #[test]
    fn exif_date_is_reformatted() {
        assert_eq!(format_exif_date("2019:08:25 06:34:12"), "2019-08-25 06:34");
        assert_eq!(format_exif_date("garbage"), "garbage");
    }
}
