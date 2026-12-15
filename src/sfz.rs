//! Reading and writing SFZ instruments.
//!
//! An SFZ file is a text file listing regions that point at audio files. On
//! import it becomes one instrument and one preset. On export every preset
//! becomes an `.sfz` file, all of them sharing one `samples` folder.

use std::collections::{BTreeMap, HashMap};

use crate::codec;
use crate::model::{
    Info, Instrument, Preset, Sample, SampleData, SampleKind, SoundFont, Zone, generator as g,
    parse_note,
};
use crate::resolve::{
    self, ATTENUATION_DB_PER_CB, Region, cents_to_hz, hz_to_cents, seconds_to_timecents,
    timecents_to_seconds,
};

// ----------------------------------------------------------------------------
// File access

/// Where the files an SFZ refers to come from.
pub trait FileSource {
    /// Read a file given its path relative to the SFZ file.
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}

fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// A set of files held in memory, e.g. from a zip archive or a drag and drop.
#[derive(Default)]
pub struct MemoryFiles {
    files: Vec<(String, Vec<u8>)>,
}

impl MemoryFiles {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, path: &str, data: Vec<u8>) {
        self.files.push((normalize(path), data));
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Paths of all the files with the given (lowercase) extension.
    pub fn with_extension(&self, extension: &str) -> Vec<String> {
        let suffix = format!(".{extension}");
        self.files
            .iter()
            .filter(|(path, _)| path.to_ascii_lowercase().ends_with(&suffix))
            .map(|(path, _)| path.clone())
            .collect()
    }

    pub fn get(&self, path: &str) -> Option<&[u8]> {
        let wanted = normalize(path).to_lowercase();
        let lower = |p: &String| p.to_lowercase();
        // Exact path, else the path somewhere deeper, else just the file name.
        let found = self
            .files
            .iter()
            .find(|(p, _)| lower(p) == wanted)
            .or_else(|| {
                let suffix = format!("/{wanted}");
                self.files.iter().find(|(p, _)| lower(p).ends_with(&suffix))
            })
            .or_else(|| {
                let name = wanted.rsplit('/').next().unwrap_or(&wanted);
                self.files
                    .iter()
                    .find(|(p, _)| lower(p).rsplit('/').next() == Some(name))
            });
        found.map(|(_, data)| data.as_slice())
    }

    /// A view of these files relative to the folder of `path`.
    pub fn relative_to<'a>(&'a self, path: &str) -> RelativeFiles<'a> {
        let base = match normalize(path).rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/"),
            None => String::new(),
        };
        RelativeFiles { files: self, base }
    }
}

impl FileSource for MemoryFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.get(path).map(<[u8]>::to_vec)
    }
}

pub struct RelativeFiles<'a> {
    files: &'a MemoryFiles,
    base: String,
}

impl FileSource for RelativeFiles<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files
            .get(&format!("{}{path}", self.base))
            .or_else(|| self.files.get(path))
            .map(<[u8]>::to_vec)
    }
}

/// Files in a folder on disk. Paths are matched case-insensitively if need
/// be, as many SFZ files were written on Windows.
#[cfg(not(target_arch = "wasm32"))]
pub struct DirFiles {
    pub base: std::path::PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileSource for DirFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let normalized = normalize(path);
        if let Ok(data) = std::fs::read(self.base.join(&normalized)) {
            return Some(data);
        }
        let mut current = self.base.clone();
        for part in normalized.split('/') {
            let direct = current.join(part);
            if direct.exists() {
                current = direct;
                continue;
            }
            let wanted = part.to_lowercase();
            let entry = std::fs::read_dir(&current).ok()?.flatten().find(|entry| {
                entry.file_name().to_string_lossy().to_lowercase() == wanted
            })?;
            current = entry.path();
        }
        std::fs::read(current).ok()
    }
}

// ----------------------------------------------------------------------------
// Parsing

type Opcodes = BTreeMap<String, String>;

#[derive(Default)]
struct Parsed {
    control: Opcodes,
    regions: Vec<Opcodes>,
}

#[derive(Default)]
struct Parser {
    defines: Vec<(String, String)>,
    global: Opcodes,
    master: Opcodes,
    group: Opcodes,
    /// Which header the opcodes currently go to.
    section: String,
    out: Parsed,
    warnings: Vec<String>,
}

impl Parser {
    fn parse(&mut self, text: &str, files: &dyn FileSource, depth: usize) {
        for line in text.lines() {
            let line = match line.find("//") {
                Some(pos) => &line[..pos],
                None => line,
            };
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("#include") {
                let path = rest.trim().trim_matches('"');
                if depth >= 8 {
                    self.warnings.push("#include is nested too deeply.".to_owned());
                } else if let Some(data) = files.read(path) {
                    let included = String::from_utf8_lossy(&data).into_owned();
                    self.parse(&included, files, depth + 1);
                } else {
                    self.warnings.push(format!("Included file not found: {path}"));
                }
            } else if let Some(rest) = trimmed.strip_prefix("#define") {
                let mut parts = rest.split_whitespace();
                if let (Some(name), Some(value)) = (parts.next(), parts.next())
                    && name.starts_with('$')
                {
                    self.defines.retain(|(n, _)| n != name);
                    self.defines.push((name.to_owned(), value.to_owned()));
                    // Longer names first, so `$ab` is not mistaken for `$a`.
                    self.defines.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
                }
            } else {
                self.parse_line(trimmed);
            }
        }
    }

    fn parse_line(&mut self, line: &str) {
        let mut rest = line;
        loop {
            rest = rest.trim_start();
            if rest.is_empty() {
                break;
            }
            if let Some(after) = rest.strip_prefix('<') {
                let Some(end) = after.find('>') else {
                    break;
                };
                self.header(after[..end].trim());
                rest = &after[end + 1..];
                continue;
            }
            let Some(eq) = rest.find('=') else {
                break;
            };
            let key = rest[..eq]
                .split_whitespace()
                .next_back()
                .unwrap_or("")
                .to_ascii_lowercase();
            let after = &rest[eq + 1..];
            // The value runs until the next header or the next `opcode=`.
            // It may contain spaces (think file names).
            let mut end = after.find('<').unwrap_or(after.len());
            if let Some(next_eq) = after[..end].find('=')
                && let Some(space) = after[..next_eq].rfind(char::is_whitespace)
            {
                end = space + 1;
            }
            let mut value = after[..end].trim().to_owned();
            rest = &after[end..];

            if value.contains('$') {
                for (name, replacement) in &self.defines {
                    value = value.replace(name, replacement);
                }
            }
            if !key.is_empty() {
                self.opcode(key, value);
            }
        }
    }

    fn header(&mut self, name: &str) {
        self.section = name.to_ascii_lowercase();
        match self.section.as_str() {
            "global" => {
                self.global.clear();
                self.master.clear();
                self.group.clear();
            }
            "master" => {
                self.master.clear();
                self.group.clear();
            }
            "group" => self.group.clear(),
            "region" => {
                let mut region = self.global.clone();
                region.extend(self.master.clone());
                region.extend(self.group.clone());
                self.out.regions.push(region);
            }
            _ => {}
        }
    }

    fn opcode(&mut self, key: String, value: String) {
        let key = match key.as_str() {
            "loopmode" => "loop_mode".to_owned(),
            "loopstart" => "loop_start".to_owned(),
            "loopend" => "loop_end".to_owned(),
            "offby" => "off_by".to_owned(),
            "pitch" => "tune".to_owned(),
            "gain" => "volume".to_owned(),
            _ => key,
        };
        let target = match self.section.as_str() {
            "control" => &mut self.out.control,
            "global" => &mut self.global,
            "master" => &mut self.master,
            "group" => &mut self.group,
            "region" => match self.out.regions.last_mut() {
                Some(region) => region,
                None => return,
            },
            _ => return,
        };
        target.insert(key, value);
    }
}

fn num(opcodes: &Opcodes, key: &str) -> Option<f64> {
    opcodes
        .get(key)?
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn key_num(opcodes: &Opcodes, key: &str) -> Option<i32> {
    opcodes
        .get(key)
        .and_then(|v| parse_note(v))
        .map(i32::from)
}

fn to_i16(value: f64) -> i16 {
    value.round().clamp(-32768.0, 32767.0) as i16
}

// ----------------------------------------------------------------------------
// Import

/// Build a SoundFont from the text of an SFZ file.
pub fn read(text: &str, name: &str, files: &dyn FileSource) -> (SoundFont, Vec<String>) {
    let mut parser = Parser::default();
    parser.parse(text, files, 0);
    let Parser {
        out: parsed,
        mut warnings,
        ..
    } = parser;

    let default_path = parsed.control.get("default_path").cloned().unwrap_or_default();
    let key_shift = num(&parsed.control, "note_offset").unwrap_or(0.0) as i32
        + 12 * num(&parsed.control, "octave_offset").unwrap_or(0.0) as i32;

    let mut font = SoundFont {
        info: Info {
            name: name.to_owned(),
            ..Info::default()
        },
        ..SoundFont::default()
    };
    let mut instrument = Instrument {
        name: name.to_owned(),
        ..Instrument::default()
    };
    // Path → sample indices (one per channel), or `None` if it failed to load.
    let mut loaded: HashMap<String, Option<Vec<usize>>> = HashMap::new();
    let mut ignored = 0usize;

    for region in &parsed.regions {
        let Some(sample_path) = region.get("sample") else {
            continue;
        };
        if sample_path.starts_with('*') {
            ignored += 1;
            continue;
        }
        let path = format!("{default_path}{sample_path}");

        // The root key: SFZ defaults to 60, whatever the audio file says.
        let center = match region.get("pitch_keycenter").map(String::as_str) {
            Some("sample") => None,
            Some(_) => key_num(region, "pitch_keycenter"),
            None => key_num(region, "key").or(Some(60)),
        };
        let region_loop = match (num(region, "loop_start"), num(region, "loop_end")) {
            (start, Some(end)) if end > start.unwrap_or(0.0) => {
                Some((start.unwrap_or(0.0) as u32, end as u32 + 1))
            }
            _ => None,
        };

        let indices = loaded.entry(path.clone()).or_insert_with(|| {
            let Some(bytes) = files.read(&path) else {
                warnings.push(format!("Sample not found: {path}"));
                return None;
            };
            let audio = match codec::decode(&bytes) {
                Ok(audio) => audio,
                Err(err) => {
                    warnings.push(format!("Could not read {path}: {err}"));
                    return None;
                }
            };
            let stem = normalize(sample_path);
            let stem = stem.rsplit('/').next().unwrap_or(&stem);
            let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
            let first = font.samples.len();
            let stereo = audio.channels.len() >= 2;
            for (channel, pcm) in audio.channels.iter().take(2).enumerate() {
                let mut sample = Sample::new(
                    if stereo {
                        format!("{stem} {}", if channel == 0 { "L" } else { "R" })
                    } else {
                        stem.to_owned()
                    },
                    SampleData::from_pcm(pcm.clone()),
                    audio.sample_rate,
                );
                sample.original_key = center
                    .map(|c| (c + key_shift).clamp(0, 127) as u8)
                    .or(audio.root_key)
                    .unwrap_or(60);
                if center.is_none() {
                    sample.pitch_correction = audio.fine_tune.unwrap_or(0);
                }
                if let Some((start, end)) = audio.loop_points.or(region_loop) {
                    sample.loop_start = start;
                    sample.loop_end = end.min(audio.frames() as u32);
                }
                if stereo {
                    sample.kind = if channel == 0 {
                        SampleKind::Left
                    } else {
                        SampleKind::Right
                    };
                    sample.link = Some(first + 1 - channel);
                }
                font.samples.push(sample);
            }
            Some((first..font.samples.len()).collect())
        });
        let Some(indices) = indices.clone() else {
            continue;
        };

        for (channel, index) in indices.iter().enumerate() {
            let mut zone = region_to_zone(region, &font.samples[*index], center, key_shift);
            zone.target = *index;
            if indices.len() == 2 {
                let pan = i32::from(zone.get(g::PAN).unwrap_or(0));
                let side = if channel == 0 { -500 } else { 500 };
                zone.set(g::PAN, Some((pan + side).clamp(-500, 500) as i16));
            }
            instrument.zones.push(zone);
        }
    }

    if ignored > 0 {
        warnings.push(format!(
            "{ignored} region(s) use built-in oscillators, which are not supported."
        ));
    }
    if instrument.zones.is_empty() {
        warnings.push("No usable regions were found.".to_owned());
    }

    font.instruments.push(instrument);
    font.presets.push(Preset {
        name: name.to_owned(),
        zones: vec![Zone::new(0)],
        ..Preset::default()
    });
    (font, warnings)
}

fn region_to_zone(region: &Opcodes, sample: &Sample, center: Option<i32>, key_shift: i32) -> Zone {
    let mut zone = Zone::default();
    let clamp_key = |k: i32| (k + key_shift).clamp(0, 127) as u8;

    let key = key_num(region, "key");
    let lo = key_num(region, "lokey").or(key).unwrap_or(0);
    let hi = key_num(region, "hikey").or(key).unwrap_or(127);
    let keys = (clamp_key(lo), clamp_key(hi.max(lo)));
    if keys != (0, 127) {
        zone.key_range = Some(keys);
    }
    let lovel = num(region, "lovel").unwrap_or(0.0).clamp(0.0, 127.0) as u8;
    let hivel = num(region, "hivel").unwrap_or(127.0).clamp(0.0, 127.0) as u8;
    if (lovel, hivel) != (0, 127) && lovel <= hivel {
        // SF2 velocity 0 never plays, so both mean "from the bottom".
        zone.vel_range = Some((lovel, hivel));
    }

    if let Some(center) = center {
        let root = clamp_key(center);
        if root != sample.original_key {
            zone.set(g::OVERRIDING_ROOT_KEY, Some(i16::from(root)));
        }
    }

    // Tuning: whole semitones go to the coarse generator.
    let cents = num(region, "tune").unwrap_or(0.0).round() as i32;
    let semitones = num(region, "transpose").unwrap_or(0.0).round() as i32 + cents / 100;
    let cents = cents % 100;
    if semitones != 0 {
        zone.set(g::COARSE_TUNE, Some(semitones.clamp(-120, 120) as i16));
    }
    if cents != 0 {
        zone.set(g::FINE_TUNE, Some(cents as i16));
    }
    if let Some(track) = num(region, "pitch_keytrack")
        && track.round() != 100.0
    {
        zone.set(g::SCALE_TUNING, Some(track.round().clamp(0.0, 1200.0) as i16));
    }

    if let Some(volume) = num(region, "volume") {
        let attenuation = (-volume / ATTENUATION_DB_PER_CB).round().clamp(0.0, 1440.0);
        if attenuation > 0.0 {
            zone.set(g::INITIAL_ATTENUATION, Some(attenuation as i16));
        }
    }
    if let Some(pan) = num(region, "pan")
        && pan != 0.0
    {
        zone.set(g::PAN, Some(to_i16((pan * 5.0).clamp(-500.0, 500.0))));
    }

    // Looping.
    let frames = sample.data.frames() as i64;
    let loop_start = num(region, "loop_start").map(|v| v as i64);
    let loop_end = num(region, "loop_end").map(|v| v as i64 + 1);
    let has_loop = sample.has_loop() || loop_end.is_some();
    let mode = match region.get("loop_mode").map(String::as_str) {
        Some("loop_continuous") => 1,
        Some("loop_sustain") => 3,
        Some("no_loop" | "one_shot") => 0,
        _ => i16::from(has_loop),
    };
    if mode != 0 {
        zone.set(g::SAMPLE_MODES, Some(mode));
        let mut offset = |value: Option<i64>, current: u32, fine: u16, coarse: u16| {
            if let Some(value) = value {
                let delta = value.clamp(0, frames) - i64::from(current);
                if delta != 0 {
                    set_offset(&mut zone, fine, coarse, delta);
                }
            }
        };
        offset(
            loop_start,
            sample.loop_start,
            g::STARTLOOP_ADDRS_OFFSET,
            g::STARTLOOP_ADDRS_COARSE_OFFSET,
        );
        offset(
            loop_end,
            sample.loop_end,
            g::ENDLOOP_ADDRS_OFFSET,
            g::ENDLOOP_ADDRS_COARSE_OFFSET,
        );
    }
    if region.get("loop_mode").map(String::as_str) == Some("one_shot")
        && !region.contains_key("ampeg_release")
    {
        // The closest thing to ignoring the note off.
        zone.set(g::RELEASE_VOL_ENV, Some(8000));
    }

    if let Some(offset) = num(region, "offset")
        && offset >= 1.0
    {
        set_offset(
            &mut zone,
            g::START_ADDRS_OFFSET,
            g::START_ADDRS_COARSE_OFFSET,
            (offset as i64).min(frames),
        );
    }
    if let Some(end) = num(region, "end")
        && end >= 1.0
        && (end as i64 + 1) < frames
    {
        set_offset(
            &mut zone,
            g::END_ADDRS_OFFSET,
            g::END_ADDRS_COARSE_OFFSET,
            end as i64 + 1 - frames,
        );
    }

    // Volume envelope.
    for (opcode, id) in [
        ("ampeg_delay", g::DELAY_VOL_ENV),
        ("ampeg_attack", g::ATTACK_VOL_ENV),
        ("ampeg_hold", g::HOLD_VOL_ENV),
        ("ampeg_decay", g::DECAY_VOL_ENV),
        ("ampeg_release", g::RELEASE_VOL_ENV),
        ("pitchlfo_delay", g::DELAY_VIB_LFO),
    ] {
        if let Some(seconds) = num(region, opcode) {
            let timecents = seconds_to_timecents(seconds);
            if timecents > -12000 {
                zone.set(id, Some(timecents.min(8000) as i16));
            }
        }
    }
    if let Some(percent) = num(region, "ampeg_sustain") {
        let attenuation = if percent <= 0.0 {
            1440.0
        } else {
            (-200.0 * (percent / 100.0).log10()).clamp(0.0, 1440.0)
        };
        if attenuation >= 0.5 {
            zone.set(g::SUSTAIN_VOL_ENV, Some(to_i16(attenuation)));
        }
    }

    // Filter (only low-pass filters translate).
    let lowpass = region.get("fil_type").is_none_or(|t| t.starts_with("lpf"));
    if lowpass && let Some(cutoff) = num(region, "cutoff") {
        let cents = hz_to_cents(cutoff).clamp(1500, 13500);
        if cents < 13500 {
            zone.set(g::INITIAL_FILTER_FC, Some(cents as i16));
        }
        if let Some(resonance) = num(region, "resonance")
            && resonance > 0.0
        {
            zone.set(g::INITIAL_FILTER_Q, Some(to_i16((resonance * 10.0).min(960.0))));
        }
    }

    // Vibrato.
    if let Some(depth) = num(region, "pitchlfo_depth")
        && depth != 0.0
    {
        zone.set(g::VIB_LFO_TO_PITCH, Some(to_i16(depth)));
        if let Some(freq) = num(region, "pitchlfo_freq") {
            zone.set(g::FREQ_VIB_LFO, Some(hz_to_cents(freq).clamp(-16000, 4500) as i16));
        }
    } else {
        zone.gens.remove(&g::DELAY_VIB_LFO);
    }

    // A group that silences itself is an exclusive class.
    if let (Some(group), Some(off_by)) = (num(region, "group"), num(region, "off_by"))
        && group == off_by
        && group >= 1.0
    {
        let class = (group as i64 - 1) % 127 + 1;
        zone.set(g::EXCLUSIVE_CLASS, Some(class as i16));
    }

    for (opcode, id) in [
        ("effect1", g::REVERB_EFFECTS_SEND),
        ("effect2", g::CHORUS_EFFECTS_SEND),
    ] {
        if let Some(percent) = num(region, opcode)
            && percent > 0.0
        {
            zone.set(id, Some(to_i16((percent * 10.0).min(1000.0))));
        }
    }

    zone
}

fn set_offset(zone: &mut Zone, fine: u16, coarse: u16, frames: i64) {
    // Both parts carry the sign (Rust division truncates towards zero).
    let fine_part = (frames % 32768) as i16;
    let coarse_part = (frames / 32768).clamp(-32768, 32767) as i16;
    zone.set(fine, (fine_part != 0).then_some(fine_part));
    zone.set(coarse, (coarse_part != 0).then_some(coarse_part));
}

// ----------------------------------------------------------------------------
// Export

fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|=$".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if cleaned.is_empty() {
        "unnamed".to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn unique(name: String, taken: &mut Vec<String>) -> String {
    let mut candidate = name.clone();
    let mut counter = 2;
    while taken.iter().any(|t| t.eq_ignore_ascii_case(&candidate)) {
        candidate = format!("{name} ({counter})");
        counter += 1;
    }
    taken.push(candidate.clone());
    candidate
}

/// Format a number without a pointless trailing `.0`.
fn fmt(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == rounded.trunc() {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

/// Export as SFZ. Returns `(relative path, contents)` for every file: one
/// `.sfz` per preset plus the WAV files in `samples/`.
pub fn write(font: &SoundFont) -> Vec<(String, Vec<u8>)> {
    // Without presets, export the instruments instead.
    let fallback;
    let font = if font.presets.is_empty() && !font.instruments.is_empty() {
        let mut with_presets = font.clone();
        with_presets.presets = font
            .instruments
            .iter()
            .enumerate()
            .map(|(i, inst)| Preset {
                name: inst.name.clone(),
                program: i as u16,
                zones: vec![Zone::new(i)],
                ..Preset::default()
            })
            .collect();
        fallback = with_presets;
        &fallback
    } else {
        font
    };

    let mut sample_files: Vec<Option<String>> = vec![None; font.samples.len()];
    let mut taken_samples = Vec::new();
    let mut taken_presets = Vec::new();
    let mut files = Vec::new();
    let many = font.presets.len() > 1;

    for (index, preset) in font.presets.iter().enumerate() {
        let mut text = String::new();
        text.push_str(&format!(
            "// {}\n// Exported from \"{}\" by SoundFont Editor\n\n<control>\ndefault_path=samples/\n\n",
            preset.name, font.info.name
        ));
        for region in resolve::preset_regions(font, index) {
            let sample = &font.samples[region.sample];
            if sample.data.frames() == 0 {
                continue;
            }
            let file = sample_files[region.sample]
                .get_or_insert_with(|| {
                    format!("{}.wav", unique(safe_file_name(&sample.name), &mut taken_samples))
                })
                .clone();
            text.push_str(&region_to_sfz(&region, sample, &file));
        }
        let name = safe_file_name(&preset.name);
        let name = if many {
            format!("{:03}-{:03} {name}", preset.bank, preset.program)
        } else {
            name
        };
        files.push((
            format!("{}.sfz", unique(name, &mut taken_presets)),
            text.into_bytes(),
        ));
    }

    for (sample, file) in font.samples.iter().zip(&sample_files) {
        if let Some(file) = file {
            let loop_points = sample.has_loop().then_some((sample.loop_start, sample.loop_end));
            let wav = codec::encode_wav(
                sample.data.pcm(),
                sample.sample_rate,
                sample.original_key,
                sample.pitch_correction,
                loop_points,
            );
            files.push((format!("samples/{file}"), wav));
        }
    }
    files
}

fn region_to_sfz(region: &Region<'_>, sample: &Sample, file: &str) -> String {
    let mut out = format!("<region> sample={file}");
    let mut put = |opcode: &str, value: String| {
        out.push(' ');
        out.push_str(opcode);
        out.push('=');
        out.push_str(&value);
    };

    put("lokey", region.key_range.0.to_string());
    put("hikey", region.key_range.1.to_string());
    if region.vel_range != (0, 127) {
        put("lovel", region.vel_range.0.to_string());
        put("hivel", region.vel_range.1.to_string());
    }

    let root = match region.value(g::OVERRIDING_ROOT_KEY) {
        -1 => i32::from(sample.original_key),
        root => root,
    };
    put("pitch_keycenter", root.to_string());
    let cents = region.value(g::FINE_TUNE) + i32::from(sample.pitch_correction);
    let semitones = region.value(g::COARSE_TUNE);
    if semitones != 0 {
        put("transpose", semitones.to_string());
    }
    if cents != 0 {
        put("tune", cents.to_string());
    }
    let tracking = region.value(g::SCALE_TUNING);
    if tracking != 100 {
        put("pitch_keytrack", tracking.to_string());
    }

    let attenuation = region.value(g::INITIAL_ATTENUATION);
    if attenuation != 0 {
        put("volume", fmt(-f64::from(attenuation) * ATTENUATION_DB_PER_CB));
    }
    let pan = region.value(g::PAN);
    if pan != 0 {
        put("pan", fmt(f64::from(pan) / 5.0));
    }

    // Sample start, end and loop.
    let frames = sample.data.frames() as i64;
    let start = region
        .offset(g::START_ADDRS_OFFSET, g::START_ADDRS_COARSE_OFFSET)
        .clamp(0, frames);
    let end = (frames + region.offset(g::END_ADDRS_OFFSET, g::END_ADDRS_COARSE_OFFSET))
        .clamp(start, frames);
    if start > 0 {
        put("offset", start.to_string());
    }
    if end < frames && end > 0 {
        put("end", (end - 1).to_string());
    }
    let loop_start = i64::from(sample.loop_start)
        + region.offset(g::STARTLOOP_ADDRS_OFFSET, g::STARTLOOP_ADDRS_COARSE_OFFSET);
    let loop_end = i64::from(sample.loop_end)
        + region.offset(g::ENDLOOP_ADDRS_OFFSET, g::ENDLOOP_ADDRS_COARSE_OFFSET);
    let mode = region.value(g::SAMPLE_MODES);
    if (mode == 1 || mode == 3) && loop_start >= 0 && loop_end > loop_start && loop_end <= frames {
        put(
            "loop_mode",
            if mode == 1 { "loop_continuous" } else { "loop_sustain" }.to_owned(),
        );
        put("loop_start", loop_start.to_string());
        put("loop_end", (loop_end - 1).to_string());
    } else {
        // Said explicitly, as the WAV file may carry loop points.
        put("loop_mode", "no_loop".to_owned());
    }

    for (opcode, id) in [
        ("ampeg_delay", g::DELAY_VOL_ENV),
        ("ampeg_attack", g::ATTACK_VOL_ENV),
        ("ampeg_hold", g::HOLD_VOL_ENV),
        ("ampeg_decay", g::DECAY_VOL_ENV),
        ("ampeg_release", g::RELEASE_VOL_ENV),
    ] {
        let seconds = timecents_to_seconds(region.value(id));
        if seconds > 0.0 {
            put(opcode, fmt(seconds));
        }
    }
    let sustain = region.value(g::SUSTAIN_VOL_ENV);
    if sustain > 0 {
        put("ampeg_sustain", fmt(100.0 * 10f64.powf(-f64::from(sustain) / 200.0)));
    }

    let cutoff = region.value(g::INITIAL_FILTER_FC);
    if cutoff < 13500 {
        put("fil_type", "lpf_2p".to_owned());
        put("cutoff", fmt(cents_to_hz(cutoff)));
        let resonance = region.value(g::INITIAL_FILTER_Q);
        if resonance > 0 {
            put("resonance", fmt(f64::from(resonance) / 10.0));
        }
    }

    let vibrato = region.value(g::VIB_LFO_TO_PITCH);
    if vibrato != 0 {
        put("pitchlfo_depth", vibrato.to_string());
        put("pitchlfo_freq", fmt(cents_to_hz(region.value(g::FREQ_VIB_LFO))));
        let delay = timecents_to_seconds(region.value(g::DELAY_VIB_LFO));
        if delay > 0.0 {
            put("pitchlfo_delay", fmt(delay));
        }
    }

    let class = region.value(g::EXCLUSIVE_CLASS);
    if class != 0 {
        put("group", class.to_string());
        put("off_by", class.to_string());
    }
    for (opcode, id) in [
        ("effect1", g::REVERB_EFFECTS_SEND),
        ("effect2", g::CHORUS_EFFECTS_SEND),
    ] {
        let send = region.value(id);
        if send > 0 {
            put(opcode, fmt(f64::from(send) / 10.0));
        }
    }

    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_data::Pcm;

    fn wav(frames: usize, loop_points: Option<(u32, u32)>) -> Vec<u8> {
        let data = (0..frames).map(|i| (i % 200) as i16 * 100).collect();
        codec::encode_wav(&Pcm::new(data), 44100, 60, 0, loop_points)
    }

    fn stereo_wav(frames: usize) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(b"WAVE");
        let mut fmt = Vec::new();
        for v in [1u16, 2] {
            fmt.extend_from_slice(&v.to_le_bytes());
        }
        fmt.extend_from_slice(&48000u32.to_le_bytes());
        fmt.extend_from_slice(&(48000u32 * 4).to_le_bytes());
        for v in [4u16, 16] {
            fmt.extend_from_slice(&v.to_le_bytes());
        }
        crate::riff::write_chunk(&mut body, b"fmt ", &fmt);
        let data: Vec<u8> = (0..frames)
            .flat_map(|i| {
                let l = (i as i16).to_le_bytes();
                let r = (-(i as i16)).to_le_bytes();
                [l[0], l[1], r[0], r[1]]
            })
            .collect();
        crate::riff::write_chunk(&mut body, b"data", &data);
        let mut out = Vec::new();
        crate::riff::write_chunk(&mut out, b"RIFF", &body);
        out
    }

    #[test]
    fn parses_a_typical_file() {
        let text = r#"
// A comment
#define $EXT wav
<control> default_path=Samples\ note_offset=0
<global> ampeg_release=0.5 // trailing comment
<group> lovel=1 hivel=80 volume=-6
<region> sample=Grand Piano C3.$EXT lokey=c2 hikey=d#3 pitch_keycenter=c3 tune=-10
<region>sample=loop.wav key=72 loop_mode=loop_continuous pan=50<region> sample=missing.wav
<group>
<region> sample=stereo.wav lokey=73 transpose=12 tune=150 cutoff=1000 resonance=3
  ampeg_attack=0.2 ampeg_sustain=50 group=3 off_by=3 offset=100 end=899
<region> sample=*sine
"#;
        let mut files = MemoryFiles::new();
        files.insert("samples/grand piano c3.wav", wav(1000, None));
        files.insert("samples/loop.wav", wav(2000, Some((500, 1500))));
        files.insert("samples/stereo.wav", stereo_wav(1200));

        let (font, warnings) = read(text, "Test", &files);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("missing.wav"));
        assert_eq!(font.samples.len(), 4);
        assert_eq!(font.presets.len(), 1);
        let zones = &font.instruments[0].zones;
        assert_eq!(zones.len(), 4);

        let piano = &zones[0];
        assert_eq!(font.samples[piano.target].name, "Grand Piano C3");
        assert_eq!(font.samples[piano.target].original_key, 48);
        assert_eq!(piano.key_range, Some((36, 51)));
        assert_eq!(piano.vel_range, Some((1, 80)));
        assert_eq!(piano.get(g::FINE_TUNE), Some(-10));
        assert_eq!(piano.get(g::INITIAL_ATTENUATION), Some(150));
        assert_eq!(piano.get(g::RELEASE_VOL_ENV), Some(-1200));
        assert_eq!(piano.get(g::OVERRIDING_ROOT_KEY), None);

        let looped = &zones[1];
        assert_eq!(looped.key_range, Some((72, 72)));
        assert_eq!(font.samples[looped.target].original_key, 72);
        assert_eq!(
            (font.samples[looped.target].loop_start, font.samples[looped.target].loop_end),
            (500, 1500)
        );
        assert_eq!(looped.get(g::SAMPLE_MODES), Some(1));
        assert_eq!(looped.get(g::PAN), Some(250));

        let (left, right) = (&zones[2], &zones[3]);
        assert_eq!(font.samples[left.target].kind, SampleKind::Left);
        assert_eq!(font.samples[right.target].kind, SampleKind::Right);
        assert_eq!(font.samples[left.target].link, Some(right.target));
        assert_eq!(font.samples[left.target].sample_rate, 48000);
        assert_eq!(left.get(g::PAN), Some(-500));
        assert_eq!(right.get(g::PAN), Some(500));
        assert_eq!(left.key_range, Some((73, 127)));
        assert_eq!(left.vel_range, None);
        assert_eq!(left.get(g::INITIAL_ATTENUATION), None);
        assert_eq!(left.get(g::COARSE_TUNE), Some(13));
        assert_eq!(left.get(g::FINE_TUNE), Some(50));
        assert_eq!(left.get(g::ATTACK_VOL_ENV), Some(seconds_to_timecents(0.2) as i16));
        assert_eq!(left.get(g::SUSTAIN_VOL_ENV), Some(60));
        assert_eq!(left.get(g::EXCLUSIVE_CLASS), Some(3));
        assert_eq!(left.get(g::START_ADDRS_OFFSET), Some(100));
        assert_eq!(left.get(g::END_ADDRS_OFFSET), Some(-300));
        assert_eq!(left.get(g::INITIAL_FILTER_Q), Some(30));
        let cutoff = cents_to_hz(i32::from(left.get(g::INITIAL_FILTER_FC).expect("set")));
        assert!((cutoff - 1000.0).abs() < 1.0);
    }

    #[test]
    fn export_then_import() {
        let font = crate::sf2::tests::test_font();
        let files = write(&font);
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "000-000 Grand Piano.sfz",
                "128-005 Pluck.sfz",
                "samples/Piano L.wav",
                "samples/Piano R.wav",
                "samples/Plück.wav"
            ]
        );

        let mut memory = MemoryFiles::new();
        for (name, data) in &files {
            memory.insert(name, data.clone());
        }
        let text = String::from_utf8(files[0].1.clone()).expect("utf-8");
        let (imported, warnings) = read(&text, "Grand Piano", &memory);
        assert!(warnings.is_empty(), "{warnings:?}");

        // The preset has the piano an octave down, plus the pluck.
        let zones = &imported.instruments[0].zones;
        assert_eq!(zones.len(), 3);
        assert_eq!(imported.samples.len(), 3);
        let left = &zones[0];
        let sample = &imported.samples[left.target];
        assert_eq!(sample.name, "Piano L");
        assert_eq!((sample.loop_start, sample.loop_end), (4000, 8000));
        assert_eq!(sample.original_key, 57);
        assert_eq!(sample.data.pcm(), font.samples[0].data.pcm());
        assert_eq!(left.key_range, Some((0, 72)));
        assert_eq!(left.get(g::PAN), Some(-500));
        assert_eq!(left.get(g::COARSE_TUNE), Some(-12));
        // The sample's pitch correction moves into the region.
        assert_eq!(left.get(g::FINE_TUNE), Some(-7));
        assert_eq!(left.get(g::SAMPLE_MODES), Some(1));
        assert_eq!(left.get(g::RELEASE_VOL_ENV), Some(-2000));
        assert_eq!(left.get(g::REVERB_EFFECTS_SEND), Some(200));
        assert_eq!(zones[1].vel_range, Some((1, 127)));
        assert_eq!(zones[2].get(g::SAMPLE_MODES), None);
        assert_eq!(imported.samples[zones[2].target].sample_rate, 22050);
    }

    #[test]
    fn includes_and_nested_paths() {
        let mut files = MemoryFiles::new();
        files.insert("pack/inst/main.sfz", b"#include \"regions.inc\"".to_vec());
        files.insert(
            "pack/inst/regions.inc",
            b"<region> sample=../audio/a.wav key=a4".to_vec(),
        );
        files.insert("pack/audio/a.wav", wav(100, None));
        let source = files.relative_to("pack/inst/main.sfz");
        let text = String::from_utf8(source.read("main.sfz").expect("found")).expect("utf-8");
        let (font, warnings) = read(&text, "Nested", &source);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(font.samples.len(), 1);
        assert_eq!(font.samples[0].original_key, 69);
    }
}
