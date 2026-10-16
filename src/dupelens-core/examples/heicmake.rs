//! Development only: writes a HEIC file from any picture with Windows' own HEIF encoder (needs Microsoft's HEIF + HEVC extensions) and
//! reads it back, to make test pictures and to check how Windows' decoder handles their rotation.
//! Usage: heicmake <in> <out.heic> [orientation 1-8]
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let orientation: u16 = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(1);
    match dupelens_core::heic::write_heic(Path::new(&a[1]), Path::new(&a[2]), orientation) {
        Ok(()) => println!("wrote {} (orientation {orientation}); read back upright: {:?}", a[2], dupelens_core::heic::decode(Path::new(&a[2]), None).map(|(w, h, _)| (w, h))),
        Err(e) => println!("could not write: {e}"),
    }
}