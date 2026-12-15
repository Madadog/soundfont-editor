//! Converts between SF2, SF3 and SFZ on the command line.
//!
//! ```sh
//! cargo run --release --example convert -- input.sf2 output.sf3
//! cargo run --release --example convert -- input.sfz output.sf2
//! cargo run --release --example convert -- input.sf3 output-folder-for-sfz
//! ```

use std::path::PathBuf;
use std::time::Instant;

use soundfont_editor::import::{self, InputFile};
use soundfont_editor::sf2::{self, Format};
use soundfont_editor::sfz;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        eprintln!("usage: convert <input.sf2|sf3|sfz|zip> <output.sf2|output.sf3|folder>");
        std::process::exit(2);
    };
    let input = PathBuf::from(input);
    let output = PathBuf::from(output);

    let start = Instant::now();
    let loaded = import::load(vec![InputFile {
        name: input
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        bytes: std::fs::read(&input)?,
        path: Some(input),
    }])?;
    for warning in &loaded.warnings {
        eprintln!("warning: {warning}");
    }
    let font = loaded.font;
    println!(
        "{}: {} presets, {} instruments, {} samples (read in {:.2?})",
        loaded.name,
        font.presets.len(),
        font.instruments.len(),
        font.samples.len(),
        start.elapsed()
    );

    let start = Instant::now();
    let extension = output
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match extension.as_deref() {
        Some("sf2") => std::fs::write(&output, sf2::write(&font, Format::Sf2)?)?,
        Some("sf3") => std::fs::write(&output, sf2::write(&font, Format::Sf3 { quality: 0.5 })?)?,
        _ => {
            for (name, bytes) in sfz::write(&font) {
                let path = output.join(name);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(path, bytes)?;
            }
        }
    }
    println!("Wrote {} in {:.2?}", output.display(), start.elapsed());
    Ok(())
}
