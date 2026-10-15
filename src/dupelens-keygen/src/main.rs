//! Vendor-only tool: creates the signing key pair and issues DupeLens licence keys.
//!
//!   dupelens-keygen init                    create the key pair (once) and print the public key
//!   dupelens-keygen issue "Customer name"   create a licence key and log it
//!   dupelens-keygen check <key>             verify a key against the program's built-in public key
//!   dupelens-keygen list                    show the log of issued keys
//!
//! Files live in %USERPROFILE%\DupeLens-Keys (override with DUPELENS_KEYS_DIR): private.key (SECRET, back it up,
//! never put it in the repository or the installer), public.key, issued.csv. Whoever has private.key can make keys.

use dupelens_core::license;
use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use std::io::Write;
use std::path::PathBuf;

fn keys_dir() -> PathBuf {
    if let Ok(d) = std::env::var("DUPELENS_KEYS_DIR") {
        return PathBuf::from(d);
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("DupeLens-Keys")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn load_seed() -> Result<[u8; 32], String> {
    let p = keys_dir().join("private.key");
    let t = std::fs::read_to_string(&p).map_err(|e| format!("cannot read {} ({e}); run `init` first", p.display()))?;
    unhex(&t).and_then(|v| v.try_into().ok()).ok_or_else(|| format!("{} is damaged", p.display()))
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("init") => {
            let dir = keys_dir();
            let private = dir.join("private.key");
            if private.exists() {
                return Err(format!("{} already exists; refusing to overwrite (a new key would invalidate every key already issued)", private.display()));
            }
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let sk = SigningKey::generate(&mut OsRng);
            std::fs::write(&private, hex(&sk.to_bytes())).map_err(|e| e.to_string())?;
            let public = sk.verifying_key().to_bytes();
            std::fs::write(dir.join("public.key"), hex(&public)).map_err(|e| e.to_string())?;
            println!("Created {}", private.display());
            println!("BACK THIS FILE UP somewhere safe and private. If it is lost you cannot issue keys that this program accepts;");
            println!("if it leaks, anyone can make keys.\n");
            println!("Public key (put into dupelens-core/src/license.rs, then rebuild):");
            println!("pub const PUBLIC_KEY: [u8; 32] = [{}];", public.iter().map(|b| format!("0x{b:02x}")).collect::<Vec<_>>().join(", "));
            Ok(())
        }
        Some("issue") => {
            let name = args.get(1).map(String::as_str).unwrap_or("");
            let seed = load_seed()?;
            let mut id = [0u8; 8];
            OsRng.fill_bytes(&mut id);
            let key = license::issue(&seed, name, id, license::today_issued_days(), 1).map_err(|e| e.to_string())?;
            // prove the key works against the program's built-in public key before handing it out
            let lic = license::verify(&key).map_err(|e| format!("the new key does not verify against the built-in public key ({e}); was PUBLIC_KEY updated and the program rebuilt?"))?;
            // The key is shown first: a locked log file (for example issued.csv open in Excel) must never lose a key that exists.
            println!("{key}\n\nlicensed to: {}\nid: {}  issued: {}", lic.name, lic.id, lic.issued);
            let log = keys_dir().join("issued.csv");
            let new = !log.exists();
            let line = format!("{},{},\"{}\",{}\n", lic.id, lic.issued, lic.name.replace('"', "'"), key);
            let logged = std::fs::OpenOptions::new().create(true).append(true).open(&log).and_then(|mut f| {
                if new {
                    writeln!(f, "id,issued,name,key")?;
                }
                f.write_all(line.as_bytes())
            });
            match logged {
                Ok(()) => println!("(logged in {})", log.display()),
                Err(e) => {
                    let spare = keys_dir().join(format!("issued-{}.csv", lic.id));
                    let _ = std::fs::write(&spare, format!("id,issued,name,key\n{line}"));
                    eprintln!("WARNING: could not write {} ({e}); is it open in Excel? This key was saved to {} instead. Copy it into issued.csv after closing Excel.", log.display(), spare.display());
                }
            }
            Ok(())
        }
        Some("check") => {
            let key = args[1..].join(" ");
            match license::verify(&key) {
                Ok(l) => println!("VALID  licensed to \"{}\"  id {}  issued {}", l.name, l.id, l.issued),
                Err(e) => return Err(e.to_string()),
            }
            Ok(())
        }
        Some("list") => {
            let log = keys_dir().join("issued.csv");
            print!("{}", std::fs::read_to_string(&log).map_err(|e| format!("{}: {e}", log.display()))?);
            Ok(())
        }
        _ => Err("usage: dupelens-keygen init | issue \"Customer name\" | check <key> | list".into()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
