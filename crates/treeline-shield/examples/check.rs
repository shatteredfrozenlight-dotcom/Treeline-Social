//! Check files with Shield, exactly as the app would before sending.
//!
//!     cargo run --release -p treeline-shield --example check -- photo.jpg notes.txt clip.opus
//!
//! Clean files are written next to the original as `<name>.shield.<ext>` so
//! you can compare them. Nothing leaves your computer.

use std::path::Path;

use treeline_shield::{Shield, Verdict};

fn main() {
    let shield = Shield::new();
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: check <file>...");
        std::process::exit(2);
    }
    for p in paths {
        let path = Path::new(&p);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                println!("✗ {p}: can't read ({e})");
                continue;
            }
        };
        match shield.check_outgoing(name, &bytes) {
            Verdict::Clean(f) => {
                let out = path.with_file_name(format!(
                    "{}.shield.{}",
                    f.name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&f.name),
                    f.name.rsplit_once('.').map(|(_, e)| e).unwrap_or("bin")
                ));
                std::fs::write(&out, &f.bytes).expect("write cleaned file");
                println!("✓ {p}: clean {} ({} → {} bytes)", f.kind.label(), bytes.len(), f.bytes.len());
                for c in &f.changes {
                    println!("    · {c}");
                }
                println!("    saved {}", out.display());
            }
            Verdict::Blocked(r) => println!("✗ {p}: BLOCKED. {}", r.message()),
        }
    }
}
