// Generates the original DupeLens icon procedurally (no external art), compiles the Slint UI and
// embeds the icon + version info into the executable.
use image::{ImageBuffer, Rgba, RgbaImage};
use std::path::PathBuf;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn rounded_rect_alpha(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = (x - (x0 + x1) / 2.0).abs() - ((x1 - x0) / 2.0 - r);
    let cy = (y - (y0 + y1) / 2.0).abs() - ((y1 - y0) / 2.0 - r);
    let d = (cx.max(0.0).powi(2) + cy.max(0.0).powi(2)).sqrt() + cx.max(cy).min(0.0) - r;
    (0.5 - d).clamp(0.0, 1.0)
}

fn over(dst: &mut [f32; 4], src: [f32; 3], a: f32) {
    let out_a = a + dst[3] * (1.0 - a);
    if out_a > 0.0 {
        for i in 0..3 {
            dst[i] = (src[i] * a + dst[i] * dst[3] * (1.0 - a)) / out_a;
        }
    }
    dst[3] = out_a;
}

fn draw(size: u32) -> RgbaImage {
    let s = size as f32 / 256.0;
    let mut img: RgbaImage = ImageBuffer::new(size, size);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = ((px as f32 + 0.5) / s, (py as f32 + 0.5) / s);
            let mut c = [0.0f32, 0.0, 0.0, 0.0];
            let bg = rounded_rect_alpha(x, y, 8.0, 8.0, 248.0, 248.0, 52.0);
            if bg > 0.0 {
                let t = (x + y) / 512.0;
                over(&mut c, mix([0.07, 0.42, 0.52], [0.20, 0.16, 0.50], t), bg);
            }
            // back card
            let back = rounded_rect_alpha(x, y, 52.0, 44.0, 190.0, 160.0, 14.0);
            over(&mut c, [0.78, 0.90, 0.95], back * 0.55);
            // front card
            let front = rounded_rect_alpha(x, y, 74.0, 78.0, 214.0, 198.0, 14.0);
            over(&mut c, [0.97, 0.98, 1.0], front);
            if front > 0.0 {
                // sky tint
                let sky = rounded_rect_alpha(x, y, 82.0, 86.0, 206.0, 190.0, 8.0);
                over(&mut c, [0.55, 0.80, 0.92], sky * 0.55);
                // sun
                let sun = (7.0 - ((x - 178.0).powi(2) + (y - 112.0).powi(2)).sqrt()).clamp(0.0, 1.0);
                over(&mut c, [1.0, 0.82, 0.25], sun * sky);
                // mountains (two triangles clipped to the inner frame)
                let tri = |ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32| -> f32 {
                    let d = |px: f32, py: f32, qx: f32, qy: f32, rx: f32, ry: f32| (px - rx) * (qy - ry) - (qx - rx) * (py - ry);
                    let (d1, d2, d3) = (d(x, y, ax, ay, bx, by), d(x, y, bx, by, cx, cy), d(x, y, cx, cy, ax, ay));
                    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
                    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
                    if neg && pos { 0.0 } else { 1.0 }
                };
                let m1 = tri(82.0, 190.0, 126.0, 128.0, 170.0, 190.0) * sky;
                let m2 = tri(128.0, 190.0, 166.0, 140.0, 206.0, 190.0) * sky;
                over(&mut c, [0.18, 0.45, 0.50], m1);
                over(&mut c, [0.12, 0.30, 0.42], m2);
            }
            img.put_pixel(px, py, Rgba([(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8]));
        }
    }
    img
}

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let big = draw(256);
    big.save(out.join("icon-256.png")).unwrap();
    let assets = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    draw(96).save(assets.join("logo.png")).unwrap();
    let mut frames = vec![];
    for sz in [16u32, 24, 32, 48, 64, 128, 256] {
        let im = draw(sz);
        frames.push(image::codecs::ico::IcoFrame::as_png(im.as_raw(), sz, sz, image::ExtendedColorType::Rgba8).unwrap());
    }
    let ico_path = out.join("dupelens.ico");
    let f = std::fs::File::create(&ico_path).unwrap();
    image::codecs::ico::IcoEncoder::new(f).encode_images(&frames).unwrap();

    slint_build::compile_with_config("ui/app.slint", slint_build::CompilerConfiguration::new().with_style("fluent".into())).unwrap();

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("ProductName", "DupeLens");
        res.set("FileDescription", "DupeLens - find duplicate and similar pictures");
        res.set("CompanyName", "automatebd.xyz");
        res.set("LegalCopyright", "Copyright (c) 2026 Imam Chowdhury (automatebd.xyz). All rights reserved.");
        res.set("OriginalFilename", "dupelens.exe");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed icon/version resource: {e}");
        }
    }
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=build.rs");
}
