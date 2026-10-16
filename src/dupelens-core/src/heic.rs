//! HEIC/HEIF (iPhone photos) and AVIF pictures.
//!
//! Decoded by Windows' own imaging component (WIC) with Microsoft's "HEIF Image Extensions" + "HEVC Video Extensions" (AVIF: "AV1 Video
//! Extension"), which most Windows 10/11 PCs have; nothing is shipped with DupeLens. When Windows cannot decode a file, FFmpeg is tried
//! (if installed, see `video::ffmpeg`). Exact duplicates of these files are found either way: bytes do not need a decoder.
//!
//! Windows' HEIF decoder applies the picture's stored rotation and mirroring itself (checked: a picture written with orientation 6 is
//! read back 800 x 1240 from 1240 x 800, `examples/heicmake.rs`), as the HEIF standard asks; so nothing is rotated here again, or
//! phone pictures would come out sideways. The same holds for FFmpeg, which applies the rotation by default.

use std::path::Path;
use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

pub const EXT: &[&str] = &["heic", "heif", "hif", "avif"];

pub fn supports(path: &Path) -> bool {
    EXT.contains(&crate::kinds::ext_of(path).as_str())
}

/// A decoded picture, upright: width, height, RGBA bytes.
pub type Rgba = (u32, u32, Vec<u8>);

fn factory() -> windows::core::Result<IWICImagingFactory> {
    // SAFETY: COM initialisation of the calling thread; a thread that is already initialised (in any mode) just keeps it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
    }
}

/// Decodes with WIC (upright), scaled so that the longest side is at most `max_side`.
fn decode_wic(path: &Path, max_side: Option<u32>) -> windows::core::Result<Rgba> {
    let f = factory()?;
    // SAFETY: COM calls on interfaces owned in this scope; the pixel buffer is sized from the converter's own dimensions.
    unsafe {
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = dec.GetFrame(0)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h)?;
        let source: IWICBitmapSource = match max_side {
            Some(m) if w.max(h) > m && m > 0 => {
                let k = m as f64 / w.max(h) as f64;
                let (nw, nh) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
                let scaler = f.CreateBitmapScaler()?;
                scaler.Initialize(&frame, nw, nh, WICBitmapInterpolationModeFant)?;
                scaler.cast()?
            }
            _ => frame.cast()?,
        };
        let conv = f.CreateFormatConverter()?;
        conv.Initialize(&source, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut cw, mut ch) = (0u32, 0u32);
        conv.GetSize(&mut cw, &mut ch)?;
        let mut buf = vec![0u8; cw as usize * ch as usize * 4];
        conv.CopyPixels(std::ptr::null(), cw * 4, &mut buf)?;
        Ok((cw, ch, buf))
    }
}

/// FFmpeg as the second way (FFmpeg 7.1+ reads HEIF, including the tiled pictures phones make). FFmpeg turns the picture upright itself.
fn decode_ffmpeg(path: &Path, max_side: Option<u32>) -> Option<Rgba> {
    let ff = crate::video::ffmpeg()?;
    let side = max_side.unwrap_or(16384).max(16);
    crate::video::still_rgba(ff, path, side).ok()
}

/// Decodes an upright RGBA picture whose longest side is at most `max_side`.
pub fn decode(path: &Path, max_side: Option<u32>) -> Result<Rgba, String> {
    match decode_wic(path, max_side) {
        Ok(img) => Ok(img),
        Err(e) => decode_ffmpeg(path, max_side).ok_or_else(|| {
            format!(
                "this picture cannot be decoded here ({}); install Microsoft's free \"HEIF Image Extensions\" and \"HEVC Video Extensions\" (AVIF: \"AV1 Video Extension\") from the Microsoft Store, or FFmpeg",
                e.message()
            )
        }),
    }
}

/// Upright size, from the header (no full decode).
pub fn dimensions(path: &Path) -> Result<(u32, u32), String> {
    let f = factory().map_err(|e| e.message())?;
    // SAFETY: COM calls on interfaces owned in this scope.
    unsafe {
        let dec = f.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).map_err(|e| e.message())?;
        let frame = dec.GetFrame(0).map_err(|e| e.message())?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).map_err(|e| e.message())?;
        Ok((w, h))
    }
}

/// Writes `input` (any picture Windows can read) as a HEIC file with Windows' own HEIF encoder, with the given EXIF-style orientation
/// stored as the picture's rotation. For tests and test data; needs the same Microsoft extensions as reading.
#[doc(hidden)]
pub fn write_heic(input: &Path, output: &Path, orientation: u16) -> Result<(), String> {
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Graphics::Imaging::{GUID_ContainerFormatHeif, GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameEncode, WICBitmapEncoderNoCache};
    use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPVARIANT};
    let run = || -> windows::core::Result<()> {
        let f = factory()?;
        // SAFETY: COM calls on interfaces owned in this scope; every object is released before returning.
        unsafe {
            let dec = f.CreateDecoderFromFilename(&HSTRING::from(input.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frame = dec.GetFrame(0)?;
            let (mut w, mut h) = (0u32, 0u32);
            frame.GetSize(&mut w, &mut h)?;
            let stream = f.CreateStream()?;
            stream.InitializeFromFilename(&HSTRING::from(output.as_os_str()), GENERIC_WRITE.0)?;
            let enc = f.CreateEncoder(&GUID_ContainerFormatHeif, std::ptr::null())?;
            enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut fe: Option<IWICBitmapFrameEncode> = None;
            let mut props: Option<IPropertyBag2> = None;
            enc.CreateNewFrame(&mut fe, &mut props)?;
            let fe = fe.ok_or_else(|| windows::core::Error::from_hresult(windows::core::HRESULT(-1)))?;
            fe.Initialize(props.as_ref())?;
            fe.SetSize(w, h)?;
            let mut fmt = GUID_WICPixelFormat32bppBGRA;
            fe.SetPixelFormat(&mut fmt)?;
            if orientation != 1 {
                fe.GetMetadataQueryWriter()?.SetMetadataByName(&HSTRING::from("System.Photo.Orientation"), &PROPVARIANT::from(orientation))?;
            }
            let conv = f.CreateFormatConverter()?;
            conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            fe.WriteSource(&conv, std::ptr::null())?;
            fe.Commit()?;
            enc.Commit()?;
        }
        Ok(())
    };
    run().map_err(|e| e.message())
}
