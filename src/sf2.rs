//! Reading and writing SF2 and SF3 files.
//!
//! SF3 is SF2 with each sample stored as an Ogg Vorbis stream: the sample type
//! has bit 4 set, `start`/`end` are byte offsets into the `smpl` chunk, and the
//! loop points are relative to the start of the sample.

use crate::model::{
    Info, Instrument, Modulator, Preset, Sample, SampleData, SampleKind, SoundFont, Zone, generator,
};
use crate::riff::{self, u16_at, u32_at};
use crate::sample_data::Pcm;

const TYPE_MONO: u16 = 1;
const TYPE_RIGHT: u16 = 2;
const TYPE_LEFT: u16 = 4;
const TYPE_LINKED: u16 = 8;
const TYPE_VORBIS: u16 = 0x10;
const TYPE_ROM: u16 = 0x8000;

/// SF2 wants this many zero frames after each sample.
const SAMPLE_PADDING: usize = 46;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Sf2,
    /// Ogg Vorbis compressed, with a quality from 0.0 to 1.0.
    Sf3 {
        quality: f32,
    },
}

// ----------------------------------------------------------------------------
// Reading

#[derive(Default)]
struct Hydra<'a> {
    phdr: &'a [u8],
    pbag: &'a [u8],
    pmod: &'a [u8],
    pgen: &'a [u8],
    inst: &'a [u8],
    ibag: &'a [u8],
    imod: &'a [u8],
    igen: &'a [u8],
    shdr: &'a [u8],
}

/// Parse an SF2 or SF3 file. Problems that do not prevent loading are
/// returned as warnings.
pub fn read(bytes: &[u8]) -> Result<(SoundFont, Vec<String>), String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"sfbk" {
        return Err("not a SoundFont file".to_owned());
    }

    let mut info = Info {
        name: String::new(),
        sound_engine: String::new(),
        ..Info::default()
    };
    let mut smpl: &[u8] = &[];
    let mut sm24: &[u8] = &[];
    let mut hydra = Hydra::default();
    let mut warnings = Vec::new();

    for chunk in riff::chunks(&bytes[12..]) {
        let Some((kind, children)) = chunk.list() else {
            continue;
        };
        if &chunk.id != b"LIST" {
            continue;
        }
        for child in children {
            let d = child.data;
            match (&kind, &child.id) {
                (b"INFO", b"isng") => info.sound_engine = read_str(d),
                (b"INFO", b"INAM") => info.name = read_str(d),
                (b"INFO", b"irom") => info.rom_name = read_str(d),
                (b"INFO", b"iver") if d.len() >= 4 => {
                    info.rom_version = Some((u16_at(d, 0), u16_at(d, 2)));
                }
                (b"INFO", b"ICRD") => info.creation_date = read_str(d),
                (b"INFO", b"IENG") => info.engineers = read_str(d),
                (b"INFO", b"IPRD") => info.product = read_str(d),
                (b"INFO", b"ICOP") => info.copyright = read_str(d),
                (b"INFO", b"ICMT") => info.comment = read_str(d),
                (b"INFO", b"ISFT") => info.software = read_str(d),
                (b"sdta", b"smpl") => smpl = d,
                (b"sdta", b"sm24") => sm24 = d,
                (b"pdta", b"phdr") => hydra.phdr = d,
                (b"pdta", b"pbag") => hydra.pbag = d,
                (b"pdta", b"pmod") => hydra.pmod = d,
                (b"pdta", b"pgen") => hydra.pgen = d,
                (b"pdta", b"inst") => hydra.inst = d,
                (b"pdta", b"ibag") => hydra.ibag = d,
                (b"pdta", b"imod") => hydra.imod = d,
                (b"pdta", b"igen") => hydra.igen = d,
                (b"pdta", b"shdr") => hydra.shdr = d,
                _ => {}
            }
        }
    }

    if hydra.phdr.is_empty() && hydra.inst.is_empty() && hydra.shdr.is_empty() {
        return Err("the file contains no preset data".to_owned());
    }

    // The last record of each of these is a terminator.
    let sample_count = (hydra.shdr.len() / 46).saturating_sub(1);
    let inst_count = (hydra.inst.len() / 22).saturating_sub(1);
    let preset_count = (hydra.phdr.len() / 38).saturating_sub(1);

    let samples = (0..sample_count)
        .map(|i| {
            read_sample(
                &hydra.shdr[i * 46..i * 46 + 46],
                smpl,
                sm24,
                sample_count,
                &mut warnings,
            )
        })
        .collect();

    let ibags = read_pairs(hydra.ibag);
    let igens = read_pairs(hydra.igen);
    let imods = read_mods(hydra.imod);
    let instruments = (0..inst_count)
        .map(|i| {
            let rec = &hydra.inst[i * 22..];
            let bags = usize::from(u16_at(rec, 20))..usize::from(u16_at(rec, 22 + 20));
            let (global, zones) = read_zones(
                bags,
                &ibags,
                &igens,
                &imods,
                generator::SAMPLE_ID,
                sample_count,
            );
            Instrument {
                name: read_str(&rec[..20]),
                global,
                zones,
            }
        })
        .collect();

    let pbags = read_pairs(hydra.pbag);
    let pgens = read_pairs(hydra.pgen);
    let pmods = read_mods(hydra.pmod);
    let presets = (0..preset_count)
        .map(|i| {
            let rec = &hydra.phdr[i * 38..];
            let bags = usize::from(u16_at(rec, 24))..usize::from(u16_at(rec, 38 + 24));
            let (global, zones) = read_zones(
                bags,
                &pbags,
                &pgens,
                &pmods,
                generator::INSTRUMENT,
                inst_count,
            );
            Preset {
                name: read_str(&rec[..20]),
                program: u16_at(rec, 20),
                bank: u16_at(rec, 22),
                library: u32_at(rec, 26),
                genre: u32_at(rec, 30),
                morphology: u32_at(rec, 34),
                global,
                zones,
            }
        })
        .collect();

    let font = SoundFont {
        info,
        samples,
        instruments,
        presets,
    };
    Ok((font, warnings))
}

fn read_str(data: &[u8]) -> String {
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    let data = &data[..end];
    match std::str::from_utf8(data) {
        Ok(s) => s.trim_end().to_owned(),
        // Not UTF-8, so most likely Latin-1.
        Err(_) => data
            .iter()
            .map(|b| char::from(*b))
            .collect::<String>()
            .trim_end()
            .to_owned(),
    }
}

fn read_pairs(data: &[u8]) -> Vec<(u16, u16)> {
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|b| {
            (
                u16::from_le_bytes([b[0], b[1]]),
                u16::from_le_bytes([b[2], b[3]]),
            )
        })
        .collect()
}

fn read_mods(data: &[u8]) -> Vec<Modulator> {
    data.as_chunks::<10>()
        .0
        .iter()
        .map(|b| Modulator {
            src: u16_at(b, 0),
            dest: u16_at(b, 2),
            amount: u16_at(b, 4) as i16,
            amount_src: u16_at(b, 6),
            transform: u16_at(b, 8),
        })
        .collect()
}

fn read_sample(
    rec: &[u8],
    smpl: &[u8],
    sm24: &[u8],
    sample_count: usize,
    warnings: &mut Vec<String>,
) -> Sample {
    let name = read_str(&rec[..20]);
    let start = u32_at(rec, 20) as usize;
    let end = u32_at(rec, 24) as usize;
    let loop_start = u32_at(rec, 28);
    let loop_end = u32_at(rec, 32);
    let sample_rate = u32_at(rec, 36);
    let link = usize::from(u16_at(rec, 42));
    let kind_bits = u16_at(rec, 44);

    let kind = match kind_bits & 0xf {
        TYPE_RIGHT => SampleKind::Right,
        TYPE_LEFT => SampleKind::Left,
        TYPE_LINKED => SampleKind::Linked,
        _ => SampleKind::Mono,
    };

    let (data, loop_start, loop_end) = if kind_bits & TYPE_ROM != 0 {
        warnings.push(format!(
            "Sample \"{name}\" lives in a ROM and has no audio."
        ));
        (SampleData::empty(), 0, 0)
    } else if kind_bits & TYPE_VORBIS != 0 {
        let data = match smpl.get(start..end.max(start)) {
            Some(ogg) if !ogg.is_empty() => SampleData::from_ogg(ogg.to_vec()),
            _ => Err("its data is out of bounds".to_owned()),
        };
        let data = data.unwrap_or_else(|err| {
            warnings.push(format!("Sample \"{name}\" could not be read: {err}."));
            SampleData::empty()
        });
        (data, loop_start, loop_end)
    } else {
        let frames_available = smpl.len() / 2;
        let end = end.min(frames_available);
        let start = start.min(end);
        let data = smpl[start * 2..end * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b))
            .collect();
        let lsb = (sm24.len() >= frames_available && frames_available > 0)
            .then(|| sm24[start..end].to_vec())
            .filter(|lsb| lsb.iter().any(|b| *b != 0));
        (
            SampleData::from_pcm(Pcm { data, lsb }),
            loop_start.saturating_sub(start as u32),
            loop_end.saturating_sub(start as u32),
        )
    };

    Sample {
        name,
        data,
        sample_rate,
        loop_start,
        loop_end,
        original_key: if rec[40] <= 127 { rec[40] } else { 60 },
        pitch_correction: rec[41] as i8,
        kind,
        link: (kind != SampleKind::Mono && link < sample_count).then_some(link),
    }
}

fn read_zones(
    bag_range: std::ops::Range<usize>,
    bags: &[(u16, u16)],
    gens: &[(u16, u16)],
    mods: &[Modulator],
    link_generator: u16,
    target_count: usize,
) -> (Zone, Vec<Zone>) {
    let mut global = Zone::default();
    let mut zones = Vec::new();

    for bag in bag_range.clone() {
        let (Some(this), Some(next)) = (bags.get(bag), bags.get(bag + 1)) else {
            break;
        };
        let mut zone = Zone::default();
        let mut target = None;

        let gen_range = usize::from(this.0)..usize::from(next.0).min(gens.len());
        for (op, amount) in gens.get(gen_range).unwrap_or(&[]) {
            let [lo, hi] = amount.to_le_bytes();
            match *op {
                generator::KEY_RANGE => zone.key_range = Some((lo.min(127), hi.min(127))),
                generator::VEL_RANGE => zone.vel_range = Some((lo.min(127), hi.min(127))),
                op if op == link_generator => {
                    target = Some(usize::from(*amount));
                    // Generators after the link are to be ignored.
                    break;
                }
                generator::INSTRUMENT | generator::SAMPLE_ID => {}
                op => {
                    zone.gens.insert(op, *amount as i16);
                }
            }
        }
        let mod_range = usize::from(this.1)..usize::from(next.1).min(mods.len());
        zone.mods = mods.get(mod_range).unwrap_or(&[]).to_vec();

        match target {
            Some(target) if target < target_count => {
                zone.target = target;
                zones.push(zone);
            }
            // A zone that links to nothing that exists is dropped.
            Some(_) => {}
            // Only the first zone may be a global zone.
            None if bag == bag_range.start => global = zone,
            None => {}
        }
    }
    (global, zones)
}

// ----------------------------------------------------------------------------
// Writing

/// Whether every sample is ready to be written in `format` without any
/// decoding or encoding work.
pub fn is_ready(font: &SoundFont, format: Format) -> bool {
    font.samples.iter().all(|s| sample_is_ready(s, format))
}

pub fn sample_is_ready(sample: &Sample, format: Format) -> bool {
    match format {
        Format::Sf2 => sample.data.is_decoded(),
        Format::Sf3 { quality } => sample.data.frames() == 0 || sample.data.has_ogg(quality),
    }
}

/// Do the decoding or encoding needed to write `sample` in `format`.
/// The result is cached inside the sample data.
pub fn prepare_sample(sample: &Sample, format: Format) {
    match format {
        Format::Sf2 => {
            sample.data.pcm();
        }
        Format::Sf3 { quality } => {
            if sample.data.frames() > 0
                && let Err(err) = sample.data.ogg(sample.sample_rate, quality)
            {
                log::warn!("Could not compress sample \"{}\": {err}", sample.name);
            }
        }
    }
}

/// Serialize the SoundFont as SF2 or SF3.
pub fn write(font: &SoundFont, format: Format) -> Result<Vec<u8>, String> {
    let compress = matches!(format, Format::Sf3 { .. });
    let has_24bit = !compress && font.samples.iter().any(|s| s.data.pcm().lsb.is_some());

    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF\0\0\0\0sfbk");

    // ---- INFO
    let mut body = Vec::new();
    let version: (u16, u16) = if compress {
        (3, 1)
    } else if has_24bit {
        (2, 4)
    } else {
        (2, 1)
    };
    let mut ifil = Vec::new();
    ifil.extend_from_slice(&version.0.to_le_bytes());
    ifil.extend_from_slice(&version.1.to_le_bytes());
    riff::write_chunk(&mut body, b"ifil", &ifil);
    let info = &font.info;
    let engine = if info.sound_engine.is_empty() {
        "EMU8000"
    } else {
        &info.sound_engine
    };
    write_info_str(&mut body, b"isng", engine, true);
    let name = if info.name.is_empty() {
        "Untitled"
    } else {
        &info.name
    };
    write_info_str(&mut body, b"INAM", name, true);
    write_info_str(&mut body, b"irom", &info.rom_name, false);
    if let Some((major, minor)) = info.rom_version {
        let mut iver = Vec::new();
        iver.extend_from_slice(&major.to_le_bytes());
        iver.extend_from_slice(&minor.to_le_bytes());
        riff::write_chunk(&mut body, b"iver", &iver);
    }
    write_info_str(&mut body, b"ICRD", &info.creation_date, false);
    write_info_str(&mut body, b"IENG", &info.engineers, false);
    write_info_str(&mut body, b"IPRD", &info.product, false);
    write_info_str(&mut body, b"ICOP", &info.copyright, false);
    write_info_str(&mut body, b"ICMT", &info.comment, false);
    write_info_str(&mut body, b"ISFT", &info.software, false);
    riff::write_list(&mut out, b"INFO", &body);

    // ---- sdta, written in place to avoid copying all the audio twice.
    let sdta = begin_chunk(&mut out, b"LIST");
    out.extend_from_slice(b"sdta");
    let smpl = begin_chunk(&mut out, b"smpl");
    let smpl_start = out.len();

    // (start, end, loop start, loop end, type bits) for each sample.
    let mut placed = Vec::with_capacity(font.samples.len());
    for sample in &font.samples {
        let kind = match sample.kind {
            SampleKind::Mono => TYPE_MONO,
            SampleKind::Right => TYPE_RIGHT,
            SampleKind::Left => TYPE_LEFT,
            SampleKind::Linked => TYPE_LINKED,
        };
        let ogg = match format {
            Format::Sf3 { quality } if sample.data.frames() > 0 => {
                match sample.data.ogg(sample.sample_rate, quality) {
                    Ok(ogg) => Some(ogg),
                    Err(err) => {
                        // Readers handle mixed files, so store it uncompressed.
                        log::warn!("Storing \"{}\" uncompressed: {err}", sample.name);
                        None
                    }
                }
            }
            _ => None,
        };
        if let Some(ogg) = ogg {
            let start = out.len() - smpl_start;
            out.extend_from_slice(&ogg);
            let end = out.len() - smpl_start;
            placed.push((
                start,
                end,
                sample.loop_start,
                sample.loop_end,
                kind | TYPE_VORBIS,
            ));
        } else {
            if (out.len() - smpl_start) % 2 == 1 {
                out.push(0);
            }
            let start = (out.len() - smpl_start) / 2;
            write_i16s(&mut out, &sample.data.pcm().data);
            let end = (out.len() - smpl_start) / 2;
            out.resize(out.len() + SAMPLE_PADDING * 2, 0);
            let offset = to_u32(start)?;
            placed.push((
                start,
                end,
                sample.loop_start.saturating_add(offset),
                sample.loop_end.saturating_add(offset),
                kind,
            ));
        }
    }
    if out.len() - smpl_start > u32::MAX as usize - (1 << 20) {
        return Err("the samples exceed the 4 GB limit of the SoundFont format".to_owned());
    }
    end_chunk(&mut out, smpl);

    if has_24bit {
        let sm24 = begin_chunk(&mut out, b"sm24");
        for sample in &font.samples {
            let pcm = sample.data.pcm();
            match &pcm.lsb {
                Some(lsb) => out.extend_from_slice(lsb),
                None => out.resize(out.len() + pcm.data.len(), 0),
            }
            out.resize(out.len() + SAMPLE_PADDING, 0);
        }
        end_chunk(&mut out, sm24);
    }
    end_chunk(&mut out, sdta);

    // ---- pdta
    let mut phdr = Vec::new();
    let mut inst = Vec::new();
    let mut shdr = Vec::new();
    let mut pzones = ZoneWriter::new(generator::INSTRUMENT);
    let mut izones = ZoneWriter::new(generator::SAMPLE_ID);

    for preset in &font.presets {
        write_name(&mut phdr, &preset.name);
        phdr.extend_from_slice(&preset.program.to_le_bytes());
        phdr.extend_from_slice(&preset.bank.to_le_bytes());
        phdr.extend_from_slice(&pzones.bag_index()?.to_le_bytes());
        phdr.extend_from_slice(&preset.library.to_le_bytes());
        phdr.extend_from_slice(&preset.genre.to_le_bytes());
        phdr.extend_from_slice(&preset.morphology.to_le_bytes());
        pzones.write(&preset.global, &preset.zones)?;
    }
    write_name(&mut phdr, "EOP");
    phdr.extend_from_slice(&[0; 4]);
    phdr.extend_from_slice(&pzones.bag_index()?.to_le_bytes());
    phdr.extend_from_slice(&[0; 12]);

    for instrument in &font.instruments {
        write_name(&mut inst, &instrument.name);
        inst.extend_from_slice(&izones.bag_index()?.to_le_bytes());
        izones.write(&instrument.global, &instrument.zones)?;
    }
    write_name(&mut inst, "EOI");
    inst.extend_from_slice(&izones.bag_index()?.to_le_bytes());

    if font.samples.len() > usize::from(u16::MAX) {
        return Err("too many samples for the SoundFont format".to_owned());
    }
    for (sample, (start, end, loop_start, loop_end, kind)) in font.samples.iter().zip(&placed) {
        write_name(&mut shdr, &sample.name);
        shdr.extend_from_slice(&to_u32(*start)?.to_le_bytes());
        shdr.extend_from_slice(&to_u32(*end)?.to_le_bytes());
        shdr.extend_from_slice(&loop_start.to_le_bytes());
        shdr.extend_from_slice(&loop_end.to_le_bytes());
        shdr.extend_from_slice(&sample.sample_rate.to_le_bytes());
        shdr.push(sample.original_key.min(127));
        shdr.push(sample.pitch_correction as u8);
        let link = sample.link.filter(|l| *l < font.samples.len()).unwrap_or(0);
        shdr.extend_from_slice(&(link as u16).to_le_bytes());
        shdr.extend_from_slice(&kind.to_le_bytes());
    }
    write_name(&mut shdr, "EOS");
    shdr.extend_from_slice(&[0; 26]);

    let [pbag, pmod, pgen] = pzones.finish()?;
    let [ibag, imod, igen] = izones.finish()?;

    let mut body = Vec::new();
    riff::write_chunk(&mut body, b"phdr", &phdr);
    riff::write_chunk(&mut body, b"pbag", &pbag);
    riff::write_chunk(&mut body, b"pmod", &pmod);
    riff::write_chunk(&mut body, b"pgen", &pgen);
    riff::write_chunk(&mut body, b"inst", &inst);
    riff::write_chunk(&mut body, b"ibag", &ibag);
    riff::write_chunk(&mut body, b"imod", &imod);
    riff::write_chunk(&mut body, b"igen", &igen);
    riff::write_chunk(&mut body, b"shdr", &shdr);
    riff::write_list(&mut out, b"pdta", &body);

    let total = to_u32(out.len() - 8)
        .map_err(|_| "the file exceeds the 4 GB limit of the SoundFont format".to_owned())?;
    out[4..8].copy_from_slice(&total.to_le_bytes());
    Ok(out)
}

fn to_u32(value: usize) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| "the file is too large for the SoundFont format".to_owned())
}

/// Start a chunk whose size is not known yet. Returns the position to pass to
/// [`end_chunk`].
fn begin_chunk(out: &mut Vec<u8>, id: &[u8; 4]) -> usize {
    out.extend_from_slice(id);
    out.extend_from_slice(&[0; 4]);
    out.len()
}

fn end_chunk(out: &mut Vec<u8>, body_start: usize) {
    let size = (out.len() - body_start) as u32;
    out[body_start - 4..body_start].copy_from_slice(&size.to_le_bytes());
    if size % 2 == 1 {
        out.push(0);
    }
}

fn write_i16s(out: &mut Vec<u8>, samples: &[i16]) {
    out.reserve(samples.len() * 2);
    let mut buffer = [0u8; 8192];
    for chunk in samples.chunks(buffer.len() / 2) {
        for (bytes, sample) in buffer.as_chunks_mut::<2>().0.iter_mut().zip(chunk) {
            *bytes = sample.to_le_bytes();
        }
        out.extend_from_slice(&buffer[..chunk.len() * 2]);
    }
}

/// Write a 20 byte, zero padded name.
fn write_name(out: &mut Vec<u8>, name: &str) {
    let mut end = name.len().min(20);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    out.extend_from_slice(&name.as_bytes()[..end]);
    out.resize(out.len() + 20 - end, 0);
}

fn write_info_str(out: &mut Vec<u8>, id: &[u8; 4], text: &str, required: bool) {
    if text.is_empty() && !required {
        return;
    }
    let limit = if id == b"ICMT" { 65534 } else { 254 };
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut data = text.as_bytes()[..end].to_vec();
    // Zero terminated, and an even number of bytes in total.
    data.push(0);
    if data.len() % 2 == 1 {
        data.push(0);
    }
    riff::write_chunk(out, id, &data);
}

struct ZoneWriter {
    link_generator: u16,
    bag: Vec<u8>,
    mods: Vec<u8>,
    gens: Vec<u8>,
}

impl ZoneWriter {
    fn new(link_generator: u16) -> Self {
        Self {
            link_generator,
            bag: Vec::new(),
            mods: Vec::new(),
            gens: Vec::new(),
        }
    }

    fn index(len: usize, record: usize) -> Result<u16, String> {
        u16::try_from(len / record).map_err(|_| {
            "too many zones or generators for the SoundFont format (the limit is 65535)".to_owned()
        })
    }

    fn bag_index(&self) -> Result<u16, String> {
        Self::index(self.bag.len(), 4)
    }

    fn begin_bag(&mut self) -> Result<(), String> {
        let gen_index = Self::index(self.gens.len(), 4)?;
        let mod_index = Self::index(self.mods.len(), 10)?;
        self.bag.extend_from_slice(&gen_index.to_le_bytes());
        self.bag.extend_from_slice(&mod_index.to_le_bytes());
        Ok(())
    }

    fn push_gen(&mut self, op: u16, amount: u16) {
        self.gens.extend_from_slice(&op.to_le_bytes());
        self.gens.extend_from_slice(&amount.to_le_bytes());
    }

    fn write_zone(&mut self, zone: &Zone, link: Option<usize>) -> Result<(), String> {
        self.begin_bag()?;
        // The order matters: key range, velocity range, …, link.
        if let Some((lo, hi)) = zone.key_range {
            self.push_gen(generator::KEY_RANGE, u16::from_le_bytes([lo, hi]));
        }
        if let Some((lo, hi)) = zone.vel_range {
            self.push_gen(generator::VEL_RANGE, u16::from_le_bytes([lo, hi]));
        }
        for (op, amount) in &zone.gens {
            if !matches!(
                *op,
                generator::KEY_RANGE
                    | generator::VEL_RANGE
                    | generator::INSTRUMENT
                    | generator::SAMPLE_ID
            ) {
                self.push_gen(*op, *amount as u16);
            }
        }
        if let Some(link) = link {
            let link = u16::try_from(link).map_err(|_| "link out of range".to_owned())?;
            self.push_gen(self.link_generator, link);
        }
        for m in &zone.mods {
            self.mods.extend_from_slice(&m.src.to_le_bytes());
            self.mods.extend_from_slice(&m.dest.to_le_bytes());
            self.mods.extend_from_slice(&m.amount.to_le_bytes());
            self.mods.extend_from_slice(&m.amount_src.to_le_bytes());
            self.mods.extend_from_slice(&m.transform.to_le_bytes());
        }
        Ok(())
    }

    fn write(&mut self, global: &Zone, zones: &[Zone]) -> Result<(), String> {
        if !global.is_empty() {
            self.write_zone(global, None)?;
        }
        for zone in zones {
            self.write_zone(zone, Some(zone.target))?;
        }
        Ok(())
    }

    /// Add the terminal records and return `[bags, mods, gens]`.
    fn finish(mut self) -> Result<[Vec<u8>; 3], String> {
        self.begin_bag()?;
        self.gens.extend_from_slice(&[0; 4]);
        self.mods.extend_from_slice(&[0; 10]);
        Ok([self.bag, self.mods, self.gens])
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn test_font() -> SoundFont {
        let wave = |frames: usize, freq: f64| -> Vec<i16> {
            (0..frames)
                .map(|i| {
                    ((i as f64 * freq / 44100.0 * std::f64::consts::TAU).sin() * 16000.0) as i16
                })
                .collect()
        };
        let mut left = Sample::new("Piano L", SampleData::from_i16(wave(9000, 220.0)), 44100);
        left.loop_start = 4000;
        left.loop_end = 8000;
        left.original_key = 57;
        left.pitch_correction = -7;
        left.kind = SampleKind::Left;
        left.link = Some(1);
        let mut right = left.clone();
        right.name = "Piano R".to_owned();
        right.data = SampleData::from_i16(wave(9000, 221.0));
        right.kind = SampleKind::Right;
        right.link = Some(0);
        let pluck = Sample::new("Plück", SampleData::from_i16(wave(3001, 880.0)), 22050);

        let mut global = Zone::default();
        global.set(generator::RELEASE_VOL_ENV, Some(-2000));
        global.mods.push(Modulator {
            src: 0x0502,
            dest: 48,
            amount: 960,
            amount_src: 0,
            transform: 0,
        });
        let mut zl = Zone::new(0);
        zl.key_range = Some((0, 72));
        zl.set(generator::PAN, Some(-500));
        zl.set(generator::SAMPLE_MODES, Some(1));
        let mut zr = Zone::new(1);
        zr.key_range = Some((0, 72));
        zr.vel_range = Some((1, 127));
        zr.set(generator::PAN, Some(500));
        zr.set(generator::SAMPLE_MODES, Some(1));
        let piano = Instrument {
            name: "Piano".to_owned(),
            global,
            zones: vec![zl, zr],
        };
        let pluck_inst = Instrument {
            name: "Pluck".to_owned(),
            global: Zone::default(),
            zones: vec![Zone::new(2)],
        };

        let mut pz = Zone::new(0);
        pz.set(generator::COARSE_TUNE, Some(-12));
        let mut preset_global = Zone::default();
        preset_global.set(generator::REVERB_EFFECTS_SEND, Some(200));
        let presets = vec![
            Preset {
                name: "Grand Piano".to_owned(),
                bank: 0,
                program: 0,
                global: preset_global,
                zones: vec![pz, Zone::new(1)],
                ..Preset::default()
            },
            Preset {
                name: "Pluck".to_owned(),
                bank: 128,
                program: 5,
                zones: vec![Zone::new(1)],
                ..Preset::default()
            },
        ];

        SoundFont {
            info: Info {
                name: "Test Font".to_owned(),
                comment: "A comment".to_owned(),
                copyright: "Nobody".to_owned(),
                ..Info::default()
            },
            samples: vec![left, right, pluck],
            instruments: vec![piano, pluck_inst],
            presets,
        }
    }

    /// Everything except the sample audio must survive unchanged.
    fn assert_same_structure(a: &SoundFont, b: &SoundFont) {
        assert_eq!(a.info, b.info);
        assert_eq!(a.instruments, b.instruments);
        assert_eq!(a.presets, b.presets);
        assert_eq!(a.samples.len(), b.samples.len());
        for (x, y) in a.samples.iter().zip(&b.samples) {
            assert_eq!(x.name, y.name);
            assert_eq!(x.sample_rate, y.sample_rate);
            assert_eq!((x.loop_start, x.loop_end), (y.loop_start, y.loop_end));
            assert_eq!(x.original_key, y.original_key);
            assert_eq!(x.pitch_correction, y.pitch_correction);
            assert_eq!((x.kind, x.link), (y.kind, y.link));
            assert_eq!(x.data.frames(), y.data.frames());
        }
    }

    #[test]
    fn sf2_roundtrip() {
        let font = test_font();
        let bytes = write(&font, Format::Sf2).expect("writes");
        let (read_back, warnings) = read(&bytes).expect("reads");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_same_structure(&font, &read_back);
        for (x, y) in font.samples.iter().zip(&read_back.samples) {
            assert_eq!(x.data.pcm(), y.data.pcm());
        }
        // Writing what was read gives the very same file.
        assert_eq!(write(&read_back, Format::Sf2).expect("writes"), bytes);
    }

    #[test]
    fn sf2_roundtrip_24bit() {
        let mut font = test_font();
        let samples: Vec<i32> = (0..2000)
            .map(|i| (i * 7919) % 8_000_000 - 4_000_000)
            .collect();
        font.samples[2].data = SampleData::from_pcm(Pcm::from_24bit(&samples));
        let bytes = write(&font, Format::Sf2).expect("writes");
        let (read_back, _) = read(&bytes).expect("reads");
        assert_same_structure(&font, &read_back);
        for (x, y) in font.samples.iter().zip(&read_back.samples) {
            assert_eq!(x.data.pcm(), y.data.pcm());
        }
    }

    #[test]
    fn sf3_roundtrip() {
        let font = test_font();
        let format = Format::Sf3 { quality: 0.5 };
        assert!(!is_ready(&font, format));
        let bytes = write(&font, format).expect("writes");
        assert!(is_ready(&font, format));
        let sf2_size = write(&font, Format::Sf2).expect("writes").len();
        assert!(bytes.len() < sf2_size, "SF3 should be smaller than SF2");

        let (read_back, warnings) = read(&bytes).expect("reads");
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_same_structure(&font, &read_back);
        // Nothing is decoded until it is needed…
        assert!(read_back.samples.iter().all(|s| !s.data.is_decoded()));
        // …and saving again passes the compressed streams through untouched.
        assert!(is_ready(&read_back, format));
        assert_eq!(write(&read_back, format).expect("writes"), bytes);

        // The audio is lossy but must resemble the original.
        for (x, y) in font.samples.iter().zip(&read_back.samples) {
            let (a, b) = (&x.data.pcm().data, &y.data.pcm().data);
            let noise: f64 = a
                .iter()
                .zip(b)
                .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
                .sum();
            let signal: f64 = a.iter().map(|a| f64::from(*a).powi(2)).sum();
            assert!(
                signal / noise.max(1.0) > 50.0,
                "sample {} is too noisy",
                x.name
            );
        }

        // And SF3 → SF2 → read works too.
        let sf2 = write(&read_back, Format::Sf2).expect("writes");
        let (from_sf2, _) = read(&sf2).expect("reads");
        assert_same_structure(&font, &from_sf2);
    }

    #[test]
    fn empty_font_roundtrip() {
        let font = SoundFont::default();
        for format in [Format::Sf2, Format::Sf3 { quality: 0.3 }] {
            let bytes = write(&font, format).expect("writes");
            let (read_back, _) = read(&bytes).expect("reads");
            assert_eq!(read_back, font);
        }
    }

    #[test]
    fn rejects_garbage_and_survives_truncation() {
        assert!(read(b"").is_err());
        assert!(read(b"RIFF\0\0\0\0WAVEfmt ").is_err());
        let bytes = write(&test_font(), Format::Sf2).expect("writes");
        // Must never panic, whatever is cut off.
        for len in (0..bytes.len()).step_by(97) {
            let _ = read(&bytes[..len]);
        }
    }
}
