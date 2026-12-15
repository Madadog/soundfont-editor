//! Turning whatever files the user opened or dropped into a SoundFont.

use std::io::{Cursor, Read as _, Write as _};
use std::path::PathBuf;

use crate::codec;
use crate::model::SoundFont;
use crate::sf2::{self, Format};
use crate::sfz::{self, FileSource, MemoryFiles};

/// A file handed to the editor.
pub struct InputFile {
    pub name: String,
    /// Where the file lives on disk, if that is known (never on the web).
    pub path: Option<PathBuf>,
    pub bytes: Vec<u8>,
}

/// File extensions that can be opened.
pub const FONT_EXTENSIONS: &[&str] = &["sf2", "sf3", "sfz", "zip"];

pub struct Loaded {
    pub font: SoundFont,
    pub warnings: Vec<String>,
    /// A name for the document, without extension.
    pub name: String,
    /// False if only loose audio files were loaded.
    pub is_font: bool,
    /// Set if this is exactly one SF2 or SF3 file, which "Save" can overwrite.
    pub origin: Option<(PathBuf, Format)>,
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

fn stem(name: &str) -> &str {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// Sources tried in order.
struct Chain<'a>(Vec<&'a dyn FileSource>);

impl FileSource for Chain<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.0.iter().find_map(|source| source.read(path))
    }
}

/// Split a `"BBB-PPP Name"` file name, as the SFZ export writes them, into
/// bank, program and name.
fn slot_from_name(name: &str) -> Option<(u16, u16, &str)> {
    let (slot, rest) = name.split_once(' ')?;
    let (bank, program) = slot.split_once('-')?;
    if bank.len() != 3 || program.len() != 3 || rest.trim().is_empty() {
        return None;
    }
    let bank: u16 = bank.parse().ok()?;
    let program: u16 = program.parse().ok()?;
    (bank <= 128 && program <= 127).then_some((bank, program, rest.trim()))
}

/// Read one SFZ file as a SoundFont with a single preset.
fn read_sfz(text: &str, name: &str, files: &dyn FileSource) -> (SoundFont, Vec<String>) {
    match slot_from_name(name) {
        Some((bank, program, name)) => {
            let (mut font, warnings) = sfz::read(text, name, files);
            for preset in &mut font.presets {
                preset.bank = bank;
                preset.program = program;
            }
            (font, warnings)
        }
        None => sfz::read(text, name, files),
    }
}

/// Guess the root key from a file name ending in a note, like `Piano_F#3`.
pub fn key_from_name(name: &str) -> Option<u8> {
    let token = name
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
        .find(|t| !t.is_empty())?;
    // A bare number could mean anything, so a letter is required.
    if token.chars().next()?.is_ascii_digit() {
        return None;
    }
    crate::model::parse_note(token)
}

/// Load a batch of files.
///
/// SoundFonts and SFZ instruments (loose or inside zip archives) are merged
/// into one SoundFont. Audio files next to an SFZ are taken to be its
/// samples; without any SFZ or SoundFont, every audio file becomes a sample.
/// Sort opened files into what belongs together: every SF2, SF3 and zip
/// file is a SoundFont of its own, while loose SFZ and audio files are the
/// parts of one.
pub fn split(files: Vec<InputFile>) -> Vec<Vec<InputFile>> {
    let mut groups = Vec::new();
    let mut loose = Vec::new();
    for file in files {
        match extension(&file.name).as_str() {
            "sf2" | "sf3" | "zip" => groups.push(vec![file]),
            _ => loose.push(file),
        }
    }
    if !loose.is_empty() {
        groups.push(loose);
    }
    groups
}

pub fn load(files: Vec<InputFile>) -> Result<Loaded, String> {
    let mut fonts: Vec<InputFile> = Vec::new();
    let mut sfz_on_disk: Vec<InputFile> = Vec::new();
    let mut pool = MemoryFiles::new();
    let mut errors = Vec::new();
    let mut archive_name: Option<String> = None;

    for file in files {
        match extension(&file.name).as_str() {
            "sf2" | "sf3" => fonts.push(file),
            "sfz" if file.path.is_some() => sfz_on_disk.push(file),
            "zip" => {
                archive_name.get_or_insert_with(|| stem(&file.name).to_owned());
                if let Err(err) = unzip(&file, &mut pool, &mut fonts) {
                    errors.push(format!("{}: {err}", file.name));
                }
            }
            _ => pool.insert(&file.name, file.bytes),
        }
    }

    let mut font = SoundFont::default();
    let mut warnings = Vec::new();
    let mut name = None;
    let mut loaded = 0usize;
    let mut origin = None;

    let mut merge = |part: SoundFont, part_name: &str, font: &mut SoundFont| {
        if loaded == 0 {
            font.info = part.info.clone();
            name = Some(part_name.to_owned());
        }
        loaded += 1;
        font.merge(part);
    };

    for file in &fonts {
        match sf2::read(&file.bytes) {
            Ok((part, mut part_warnings)) => {
                let format = if part.samples.iter().any(|s| s.data.source_ogg().is_some()) {
                    Format::Sf3 { quality: 0.5 }
                } else {
                    Format::Sf2
                };
                origin = file.path.clone().map(|path| (path, format));
                warnings.append(&mut part_warnings);
                merge(part, stem(&file.name), &mut font);
            }
            Err(err) => errors.push(format!("{}: {err}", file.name)),
        }
    }

    for file in &sfz_on_disk {
        let text = String::from_utf8_lossy(&file.bytes);
        #[cfg(not(target_arch = "wasm32"))]
        let dir = sfz::DirFiles {
            base: file
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .map(PathBuf::from)
                .unwrap_or_default(),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let source = Chain(vec![&dir, &pool]);
        #[cfg(target_arch = "wasm32")]
        let source = Chain(vec![&pool]);
        let (part, mut part_warnings) = read_sfz(&text, stem(&file.name), &source);
        warnings.append(&mut part_warnings);
        let part_name = part.info.name.clone();
        merge(part, &part_name, &mut font);
    }

    for path in pool.with_extension("sfz") {
        let Some(bytes) = pool.get(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(bytes);
        let (part, mut part_warnings) = read_sfz(&text, stem(&path), &pool.relative_to(&path));
        warnings.append(&mut part_warnings);
        let part_name = part.info.name.clone();
        merge(part, &part_name, &mut font);
    }

    let is_font = loaded > 0;
    if !is_font {
        // Just audio files, then: each becomes a sample.
        for extension in codec::AUDIO_EXTENSIONS {
            for path in pool.with_extension(extension) {
                let Some(bytes) = pool.get(&path) else {
                    continue;
                };
                match codec::decode(bytes) {
                    Ok(mut audio) => {
                        if audio.root_key.is_none() {
                            audio.root_key = key_from_name(stem(&path));
                        }
                        let first = font.samples.len();
                        font.samples
                            .extend(codec::samples_from_audio(stem(&path), &audio, first));
                    }
                    Err(err) => errors.push(format!("{path}: {err}")),
                }
            }
        }
    }

    if font.is_empty() {
        return Err(if errors.is_empty() {
            "No SoundFont, SFZ or audio files were found.".to_owned()
        } else {
            errors.join("\n")
        });
    }
    warnings.extend(errors);
    if loaded != 1 {
        origin = None;
        // SFZ files that share sample files each brought their own copies.
        font.merge_identical_samples();
        if let Some(archive) = archive_name
            && loaded > 1
        {
            font.info.name.clone_from(&archive);
            name = Some(archive);
        }
    }

    Ok(Loaded {
        font,
        warnings,
        name: name.unwrap_or_else(|| "Untitled".to_owned()),
        is_font,
        origin,
    })
}

fn unzip(
    file: &InputFile,
    pool: &mut MemoryFiles,
    fonts: &mut Vec<InputFile>,
) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(&file.bytes)).map_err(|e| e.to_string())?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        if name.contains("__MACOSX/") {
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if matches!(extension(&name).as_str(), "sf2" | "sf3") {
            fonts.push(InputFile {
                name,
                path: None,
                bytes,
            });
        } else {
            pool.insert(&name, bytes);
        }
    }
    Ok(())
}

/// Pack files into a zip archive. Nothing is compressed, since audio barely
/// shrinks and this keeps it fast.
pub fn zip_files(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let capacity = files.iter().map(|(n, d)| n.len() + d.len() + 128).sum();
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::with_capacity(capacity)));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in files {
        writer
            .start_file(name.as_str(), options)
            .map_err(|e| e.to_string())?;
        writer.write_all(data).map_err(|e| e.to_string())?;
    }
    Ok(writer.finish().map_err(|e| e.to_string())?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_data::Pcm;

    fn wav(root: u8) -> Vec<u8> {
        let data = (0..500).map(|i| i as i16 * 10).collect();
        codec::encode_wav(&Pcm::new(data), 44100, root, 0, None)
    }

    fn input(name: &str, bytes: Vec<u8>) -> InputFile {
        InputFile {
            name: name.to_owned(),
            path: None,
            bytes,
        }
    }

    #[test]
    fn guesses_keys_from_names() {
        assert_eq!(key_from_name("Piano_F#3"), Some(54));
        assert_eq!(key_from_name("Piano C4"), Some(60));
        assert_eq!(key_from_name("strings-a2"), Some(45));
        assert_eq!(key_from_name("Snare 01"), None);
        assert_eq!(key_from_name("Kick"), None);
    }

    #[test]
    fn loose_audio_becomes_samples() {
        let loaded = load(vec![
            input("b.wav", wav(64)),
            input("a.wav", wav(62)),
            input("notes.txt", b"hello".to_vec()),
        ])
        .expect("loads");
        assert!(!loaded.is_font);
        assert_eq!(loaded.font.samples.len(), 2);
        assert_eq!(loaded.font.samples[0].name, "b");
        assert_eq!(loaded.font.samples[0].original_key, 64);
    }

    #[test]
    fn sfz_with_its_samples_and_zip_roundtrip() {
        let font = crate::sf2::tests::test_font();
        let files = sfz::write(&font);
        let zipped = zip_files(&files).expect("zips");

        // The exported zip opens again as one font with both presets.
        let loaded = load(vec![input("export.zip", zipped)]).expect("loads");
        assert!(loaded.is_font);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.font.presets.len(), 2);
        assert_eq!(loaded.font.instruments.len(), 2);
        assert_eq!(loaded.name, "export");
        // Bank and program come back from the file names.
        for preset in &font.presets {
            assert!(
                loaded.font.presets.iter().any(|p| p.bank == preset.bank
                    && p.program == preset.program
                    && p.name == preset.name),
                "{} is missing",
                preset.name
            );
        }

        // Samples shared between SFZ files are only kept once.
        let demo = crate::demo::font();
        let zipped = zip_files(&sfz::write(&demo)).expect("zips");
        let loaded = load(vec![input("demo.zip", zipped)]).expect("loads");
        assert_eq!(loaded.font.presets.len(), demo.presets.len());
        assert_eq!(loaded.font.samples.len(), demo.samples.len());
        for instrument in &loaded.font.instruments {
            for zone in &instrument.zones {
                assert!(zone.target < loaded.font.samples.len());
            }
        }

        // Loose files, as dropped onto the web version.
        let loose: Vec<InputFile> = files
            .iter()
            .filter(|(name, _)| !name.starts_with("128"))
            .map(|(name, data)| input(name.rsplit('/').next().expect("name"), data.clone()))
            .collect();
        let loaded = load(loose).expect("loads");
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.name, "Grand Piano");
        assert_eq!(loaded.font.instruments[0].zones.len(), 3);
    }

    #[test]
    fn sf2_inside_zip_and_errors() {
        let bytes = sf2::write(&crate::sf2::tests::test_font(), Format::Sf2).expect("writes");
        let zipped = zip_files(&[("fonts/test.sf2".to_owned(), bytes)]).expect("zips");
        let loaded = load(vec![input("pack.zip", zipped)]).expect("loads");
        assert_eq!(loaded.name, "test");
        assert_eq!(loaded.font.presets.len(), 2);
        assert!(loaded.origin.is_none());

        assert!(load(vec![input("broken.sf2", b"nope".to_vec())]).is_err());
        assert!(load(Vec::new()).is_err());
    }

    #[test]
    fn whole_fonts_are_split_from_loose_files() {
        let names = [
            "a.sf2",
            "kick.wav",
            "b.SF3",
            "kit.sfz",
            "pack.zip",
            "snare.flac",
        ];
        let groups = split(names.iter().map(|n| input(n, Vec::new())).collect());
        let groups: Vec<Vec<&str>> = groups
            .iter()
            .map(|group| group.iter().map(|f| f.name.as_str()).collect())
            .collect();
        assert_eq!(
            groups,
            [
                vec!["a.sf2"],
                vec!["b.SF3"],
                vec!["pack.zip"],
                vec!["kick.wav", "kit.sfz", "snare.flac"]
            ]
        );
        assert!(split(Vec::new()).is_empty());
    }
}
