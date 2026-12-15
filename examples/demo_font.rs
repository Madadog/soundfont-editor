//! Writes the built-in demo SoundFont as SF2, SF3 and SFZ.
//!
//! ```sh
//! cargo run --example demo_font -- some/folder
//! ```

use soundfont_editor::sf2::{self, Format};
use soundfont_editor::{demo, sfz};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let folder =
        std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".to_owned()));
    let font = demo::font();
    std::fs::create_dir_all(&folder)?;
    std::fs::write(folder.join("demo.sf2"), sf2::write(&font, Format::Sf2)?)?;
    std::fs::write(
        folder.join("demo.sf3"),
        sf2::write(&font, Format::Sf3 { quality: 0.5 })?,
    )?;
    for (name, bytes) in sfz::write(&font) {
        let path = folder.join("demo-sfz").join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, bytes)?;
    }
    println!("Wrote the demo SoundFont to {}", folder.display());
    Ok(())
}
