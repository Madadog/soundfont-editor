//! Audio codecs: WAV (read and write), FLAC and Ogg Vorbis (read), Ogg Vorbis
//! (write, for SF3).

use std::io::Cursor;
use std::num::{NonZeroU8, NonZeroU32};

use crate::model::{Sample, SampleData, SampleKind};
use crate::riff;
use crate::sample_data::Pcm;

/// A decoded audio file.
#[derive(Clone, Debug, Default)]
pub struct AudioFile {
    /// One [`Pcm`] per channel.
    pub channels: Vec<Pcm>,
    pub sample_rate: u32,
    /// MIDI root key, if the file says.
    pub root_key: Option<u8>,
    /// Fine tuning in cents, if the file says.
    pub fine_tune: Option<i8>,
    /// Loop `(start, end)` in frames, end exclusive.
    pub loop_points: Option<(u32, u32)>,
}

impl AudioFile {
    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, |c| c.data.len())
    }
}

/// Decode a WAV, FLAC or Ogg Vorbis file, going by its contents.
pub fn decode(bytes: &[u8]) -> Result<AudioFile, String> {
    if bytes.starts_with(b"RIFF") || bytes.starts_with(b"RF64") {
        decode_wav(bytes)
    } else if bytes.starts_with(b"fLaC") {
        decode_flac(bytes)
    } else if bytes.starts_with(b"OggS") {
        decode_ogg(bytes)
    } else if bytes.starts_with(b"ID3") {
        // FLAC files sometimes carry an ID3 tag in front.
        match find(bytes, b"fLaC") {
            Some(pos) => decode_flac(&bytes[pos..]),
            None => Err("unsupported audio format".to_owned()),
        }
    } else {
        Err("unsupported audio format (WAV, FLAC and Ogg Vorbis are supported)".to_owned())
    }
}

/// Turn an audio file into samples: one for mono, a linked left/right pair
/// for stereo (further channels are dropped). `first_index` is the index the
/// first of them will have in the SoundFont, which the stereo links need.
pub fn samples_from_audio(name: &str, audio: &AudioFile, first_index: usize) -> Vec<Sample> {
    let stereo = audio.channels.len() >= 2;
    let frames = audio.frames() as u32;
    audio
        .channels
        .iter()
        .take(2)
        .enumerate()
        .map(|(channel, pcm)| {
            let name = match (stereo, channel) {
                (false, _) => name.to_owned(),
                (true, 0) => format!("{name} L"),
                (true, _) => format!("{name} R"),
            };
            let mut sample =
                Sample::new(name, SampleData::from_pcm(pcm.clone()), audio.sample_rate);
            sample.original_key = audio.root_key.unwrap_or(60);
            sample.pitch_correction = audio.fine_tune.unwrap_or(0);
            if let Some((start, end)) = audio.loop_points
                && start < end.min(frames)
            {
                sample.loop_start = start;
                sample.loop_end = end.min(frames);
            }
            if stereo {
                sample.kind = if channel == 0 {
                    SampleKind::Left
                } else {
                    SampleKind::Right
                };
                sample.link = Some(first_index + 1 - channel);
            }
            sample
        })
        .collect()
}

/// File extensions [`decode`] understands.
pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "wave", "flac", "ogg", "oga"];

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn planar_to_channels(planar: Vec<Vec<i32>>) -> Vec<Pcm> {
    planar.iter().map(|c| Pcm::from_24bit(c)).collect()
}

// ----------------------------------------------------------------------------
// WAV

pub fn decode_wav(bytes: &[u8]) -> Result<AudioFile, String> {
    if bytes.len() < 12 || &bytes[8..12] != b"WAVE" {
        return Err("not a WAVE file".to_owned());
    }
    let mut format = None;
    let mut data: Option<&[u8]> = None;
    let mut out = AudioFile::default();

    for chunk in riff::chunks(&bytes[12..]) {
        match &chunk.id {
            b"fmt " if chunk.data.len() >= 16 => {
                let d = chunk.data;
                let mut tag = riff::u16_at(d, 0);
                let channels = riff::u16_at(d, 2);
                let rate = riff::u32_at(d, 4);
                let block_align = riff::u16_at(d, 12);
                let bits = riff::u16_at(d, 14);
                if tag == 0xfffe && d.len() >= 26 {
                    tag = riff::u16_at(d, 24);
                }
                format = Some((tag, channels, rate, block_align, bits));
            }
            b"data" => data = Some(chunk.data),
            b"smpl" if chunk.data.len() >= 36 => {
                let d = chunk.data;
                let unity = riff::u32_at(d, 12);
                if unity <= 127 {
                    out.root_key = Some(unity as u8);
                }
                // The pitch fraction is a 32 bit fraction of a semitone, upwards.
                let fraction = riff::u32_at(d, 16);
                let cents = (f64::from(fraction) / 4_294_967_296.0 * 100.0).round() as i32;
                if cents != 0 {
                    // SF2 pitch correction is what has to be added to get in tune.
                    out.fine_tune = Some((-cents).clamp(-99, 99) as i8);
                }
                let loops = riff::u32_at(d, 28);
                if loops > 0 && d.len() >= 36 + 24 {
                    let start = riff::u32_at(d, 36 + 8);
                    let end = riff::u32_at(d, 36 + 12);
                    if end > start {
                        // WAV loop ends are inclusive.
                        out.loop_points = Some((start, end.saturating_add(1)));
                    }
                }
            }
            _ => {}
        }
    }

    let (tag, channels, rate, block_align, bits) =
        format.ok_or_else(|| "WAVE file has no format chunk".to_owned())?;
    let data = data.ok_or_else(|| "WAVE file has no data chunk".to_owned())?;
    let channels = usize::from(channels);
    if channels == 0 || rate == 0 {
        return Err("invalid WAVE format".to_owned());
    }
    let bytes_per_sample = (usize::from(bits)).div_ceil(8);
    let frame_size = usize::from(block_align).max(bytes_per_sample * channels);
    if bytes_per_sample == 0 || frame_size == 0 {
        return Err("invalid WAVE format".to_owned());
    }

    // Everything is brought to 24 bit range.
    let convert: fn(&[u8]) -> i32 = match (tag, bytes_per_sample) {
        (1, 1) => |b| (i32::from(b[0]) - 128) << 16,
        (1, 2) => |b| i32::from(i16::from_le_bytes([b[0], b[1]])) << 8,
        (1, 3) => |b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8,
        (1, 4) => |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) >> 8,
        (3, 4) => |b| float_to_24(f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
        (3, 8) => |b| {
            float_to_24(f64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ]))
        },
        _ => {
            return Err(format!(
                "unsupported WAVE encoding (format {tag}, {bits} bit)"
            ));
        }
    };

    let frames = data.len() / frame_size;
    let mut planar = vec![Vec::with_capacity(frames); channels];
    for frame in data.chunks_exact(frame_size) {
        for (channel, out) in planar.iter_mut().enumerate() {
            let at = channel * bytes_per_sample;
            out.push(convert(&frame[at..at + bytes_per_sample]));
        }
    }

    out.channels = planar_to_channels(planar);
    out.sample_rate = rate;
    Ok(out)
}

fn float_to_24(value: f64) -> i32 {
    if value.is_nan() {
        return 0;
    }
    (value * 8_388_608.0)
        .round()
        .clamp(-8_388_608.0, 8_388_607.0) as i32
}

/// Encode a mono WAV file. 16 bit, or 24 bit if the PCM has a low byte.
pub fn encode_wav(
    pcm: &Pcm,
    sample_rate: u32,
    root_key: u8,
    pitch_correction: i8,
    loop_points: Option<(u32, u32)>,
) -> Vec<u8> {
    let bytes_per_sample: u16 = if pcm.lsb.is_some() { 3 } else { 2 };
    let mut fmt = Vec::with_capacity(16);
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    fmt.extend_from_slice(&(sample_rate * u32::from(bytes_per_sample)).to_le_bytes());
    fmt.extend_from_slice(&bytes_per_sample.to_le_bytes());
    fmt.extend_from_slice(&(bytes_per_sample * 8).to_le_bytes());

    let mut data = Vec::with_capacity(pcm.data.len() * usize::from(bytes_per_sample));
    match &pcm.lsb {
        Some(lsb) => {
            for (hi, lo) in pcm.data.iter().zip(lsb) {
                data.push(*lo);
                data.extend_from_slice(&hi.to_le_bytes());
            }
        }
        None => {
            for s in &pcm.data {
                data.extend_from_slice(&s.to_le_bytes());
            }
        }
    }

    let mut smpl = Vec::with_capacity(60);
    let period_ns = 1_000_000_000 / sample_rate.max(1);
    // A positive correction means the sample is flat, i.e. its unity note
    // lies below `root_key` by that many cents.
    let (unity, fraction) = if pitch_correction > 0 {
        let frac = f64::from(100 - i32::from(pitch_correction)) / 100.0;
        (
            u32::from(root_key).saturating_sub(1),
            (frac * 4_294_967_296.0) as u32,
        )
    } else {
        let frac = f64::from(-i32::from(pitch_correction)) / 100.0;
        (u32::from(root_key), (frac * 4_294_967_296.0) as u32)
    };
    for v in [0, 0, period_ns, unity, fraction, 0, 0] {
        smpl.extend_from_slice(&v.to_le_bytes());
    }
    smpl.extend_from_slice(&u32::from(loop_points.is_some()).to_le_bytes());
    smpl.extend_from_slice(&0u32.to_le_bytes());
    if let Some((start, end)) = loop_points {
        for v in [0, 0, start, end.saturating_sub(1), 0, 0] {
            smpl.extend_from_slice(&v.to_le_bytes());
        }
    }

    let mut body = Vec::with_capacity(data.len() + 128);
    body.extend_from_slice(b"WAVE");
    riff::write_chunk(&mut body, b"fmt ", &fmt);
    riff::write_chunk(&mut body, b"data", &data);
    riff::write_chunk(&mut body, b"smpl", &smpl);
    let mut out = Vec::with_capacity(body.len() + 8);
    riff::write_chunk(&mut out, b"RIFF", &body);
    out
}

// ----------------------------------------------------------------------------
// FLAC

pub fn decode_flac(bytes: &[u8]) -> Result<AudioFile, String> {
    let mut reader = claxon::FlacReader::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let info = reader.streaminfo();
    let channels = info.channels as usize;
    if channels == 0 {
        return Err("FLAC file has no channels".to_owned());
    }
    let bits = info.bits_per_sample;
    let mut planar = vec![Vec::new(); channels];
    for (i, sample) in reader.samples().enumerate() {
        let sample = sample.map_err(|e| e.to_string())?;
        let sample = if bits <= 24 {
            sample << (24 - bits)
        } else {
            sample >> (bits - 24)
        };
        planar[i % channels].push(sample);
    }
    Ok(AudioFile {
        channels: planar_to_channels(planar),
        sample_rate: info.sample_rate,
        ..AudioFile::default()
    })
}

// ----------------------------------------------------------------------------
// Ogg Vorbis

/// The number of frames in an Ogg Vorbis stream, read from the granule
/// position of its last page (so without decoding anything).
pub fn ogg_frame_count(ogg: &[u8]) -> Option<usize> {
    // The last page header starts somewhere in the final 64 kB.
    let search_from = ogg.len().saturating_sub(65536 + 282);
    let tail = &ogg[search_from..];
    let pos = tail.windows(4).rposition(|w| w == b"OggS")?;
    let header = tail.get(pos..pos + 14)?;
    let granule = i64::from_le_bytes(header[6..14].try_into().ok()?);
    usize::try_from(granule).ok()
}

fn decode_vorbis_planar(ogg: &[u8]) -> Result<(Vec<Vec<i16>>, u32), String> {
    use lewton::inside_ogg::OggStreamReader;

    let mut reader = OggStreamReader::new(Cursor::new(ogg)).map_err(|e| e.to_string())?;
    let channels = usize::from(reader.ident_hdr.audio_channels);
    let rate = reader.ident_hdr.audio_sample_rate;
    if channels == 0 {
        return Err("Ogg Vorbis stream has no channels".to_owned());
    }
    let mut planar = vec![Vec::new(); channels];
    loop {
        match reader.read_dec_packet() {
            Ok(Some(packet)) => {
                for (out, decoded) in planar.iter_mut().zip(packet) {
                    out.extend_from_slice(&decoded);
                }
            }
            Ok(None) => break,
            Err(err) => return Err(err.to_string()),
        }
    }
    Ok((planar, rate))
}

/// Decode an Ogg Vorbis stream to mono. If `frames` is given, the result is
/// cut or padded to exactly that length.
pub fn decode_vorbis_mono(ogg: &[u8], frames: Option<usize>) -> Result<Vec<i16>, String> {
    let (mut planar, _rate) = decode_vorbis_planar(ogg)?;
    let mut mono = if planar.len() == 1 {
        planar.swap_remove(0)
    } else {
        let count = planar.len() as i32;
        (0..planar[0].len())
            .map(|i| {
                let sum: i32 = planar
                    .iter()
                    .map(|c| i32::from(c.get(i).copied().unwrap_or(0)))
                    .sum();
                (sum / count) as i16
            })
            .collect()
    };
    if let Some(frames) = frames.or_else(|| ogg_frame_count(ogg)) {
        mono.resize(frames, 0);
    }
    Ok(mono)
}

pub fn decode_ogg(bytes: &[u8]) -> Result<AudioFile, String> {
    let (mut planar, sample_rate) = decode_vorbis_planar(bytes)?;
    if let Some(frames) = ogg_frame_count(bytes) {
        for channel in &mut planar {
            channel.resize(frames, 0);
        }
    }
    Ok(AudioFile {
        channels: planar.into_iter().map(Pcm::new).collect(),
        sample_rate,
        ..AudioFile::default()
    })
}

/// Encode mono PCM as an Ogg Vorbis stream. `quality` goes from 0.0 to 1.0.
pub fn encode_vorbis_mono(pcm: &[i16], sample_rate: u32, quality: f32) -> Result<Vec<u8>, String> {
    use vorbis_enc::{BitrateManagementStrategy, EncoderBuilder};

    let rate = NonZeroU32::new(sample_rate).ok_or_else(|| "sample rate is zero".to_owned())?;
    let mut encoder = EncoderBuilder::new(
        rate,
        NonZeroU8::MIN,
        Vec::with_capacity(pcm.len() / 4 + 4096),
    )
    .bitrate_management_strategy(BitrateManagementStrategy::QualityVbr {
        target_quality: quality.clamp(0.0, 1.0),
    })
    .build()
    .map_err(|e| e.to_string())?;

    let mut block = Vec::with_capacity(4096);
    for chunk in pcm.chunks(4096) {
        block.clear();
        block.extend(chunk.iter().map(|s| f32::from(*s) / 32768.0));
        encoder
            .encode_audio_block([&block[..]])
            .map_err(|e| e.to_string())?;
    }
    encoder.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(frames: usize, rate: u32) -> Vec<i16> {
        (0..frames)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                ((t * 440.0 * std::f64::consts::TAU).sin() * 20000.0) as i16
            })
            .collect()
    }

    #[test]
    fn wav_roundtrip_16() {
        let pcm = Pcm::new(sine(1000, 44100));
        let wav = encode_wav(&pcm, 44100, 57, 0, Some((100, 900)));
        let file = decode_wav(&wav).expect("decodes");
        assert_eq!(file.channels.len(), 1);
        assert_eq!(file.channels[0], pcm);
        assert_eq!(file.sample_rate, 44100);
        assert_eq!(file.root_key, Some(57));
        assert_eq!(file.fine_tune, None);
        assert_eq!(file.loop_points, Some((100, 900)));
    }

    #[test]
    fn wav_roundtrip_24_and_tuning() {
        let samples: Vec<i32> = (0..500).map(|i| i * 16001 - 4_000_000).collect();
        let pcm = Pcm::from_24bit(&samples);
        assert!(pcm.lsb.is_some());
        for correction in [-30i8, 25] {
            let wav = encode_wav(&pcm, 48000, 60, correction, None);
            let file = decode_wav(&wav).expect("decodes");
            assert_eq!(file.channels[0], pcm);
            assert_eq!(file.loop_points, None);
            let root = i32::from(file.root_key.expect("has root"));
            let fine = i32::from(file.fine_tune.unwrap_or(0));
            // Same pitch, however it is split between key and cents.
            assert_eq!(root * 100 - fine, 6000 - i32::from(correction));
        }
    }

    #[test]
    fn vorbis_roundtrip() {
        for frames in [0usize, 37, 5000, 60000] {
            let pcm = sine(frames, 44100);
            let ogg = encode_vorbis_mono(&pcm, 44100, 0.6).expect("encodes");
            assert_eq!(ogg_frame_count(&ogg), Some(frames), "{frames} frames");
            let decoded = decode_vorbis_mono(&ogg, None).expect("decodes");
            assert_eq!(decoded.len(), frames);
            if frames >= 5000 {
                // Lossy, but it has to resemble the input.
                let (mut signal, mut noise) = (0.0f64, 0.0f64);
                for (a, b) in pcm.iter().zip(&decoded) {
                    signal += f64::from(*a).powi(2);
                    noise += (f64::from(*a) - f64::from(*b)).powi(2);
                }
                let snr = 10.0 * (signal / noise.max(1.0)).log10();
                assert!(snr > 20.0, "SNR too low: {snr:.1} dB");
            }
        }
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"definitely not audio").is_err());
        assert!(decode(b"RIFF\x04\0\0\0WAVE").is_err());
        assert!(decode_vorbis_mono(b"OggS but not really", None).is_err());
    }
}
