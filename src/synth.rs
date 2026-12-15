//! A small sampler for auditioning samples, instruments and presets.
//!
//! It covers what matters for judging an edit by ear: pitch, looping, the
//! volume envelope, attenuation, pan, the low-pass filter, vibrato and
//! exclusive classes. Modulators and the modulation envelope are not rendered.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicUsize, Ordering};

use crate::model::{SampleData, SoundFont, generator as g};
use crate::resolve::{self, ATTENUATION_DB_PER_CB, Region, cents_to_hz, timecents_to_seconds};

/// What a played note sounds through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Preset(usize),
    Instrument(usize),
    Sample(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopMode {
    Off,
    Continuous,
    /// Loop while the key is held, then play on to the end.
    UntilRelease,
}

#[derive(Clone, Copy, Debug)]
pub struct Envelope {
    pub delay: f32,
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    /// Sustain level as attenuation in decibels.
    pub sustain_db: f32,
    pub release: f32,
}

/// Everything needed to play one sample for one note.
#[derive(Clone, Debug)]
pub struct VoiceSpec {
    pub data: SampleData,
    pub start: usize,
    pub end: usize,
    pub loop_start: usize,
    pub loop_end: usize,
    pub loop_mode: LoopMode,
    /// Sample frames to play per second.
    pub playback_hz: f64,
    pub gain: f32,
    /// -1.0 (left) to 1.0 (right).
    pub pan: f32,
    pub envelope: Envelope,
    pub cutoff_hz: f32,
    pub resonance_db: f32,
    pub vibrato_cents: f32,
    pub vibrato_hz: f32,
    pub vibrato_delay: f32,
    pub exclusive_class: u8,
}

pub enum Command {
    /// Start a note. `id` identifies it for the matching `NoteOff`.
    NoteOn {
        id: u32,
        voices: Vec<VoiceSpec>,
    },
    NoteOff {
        id: u32,
    },
    AllOff,
}

/// How many samples the UI can follow the playback of at once.
pub const WATCH_SLOTS: usize = 2;
/// How many voices of a watched sample have their position published.
pub const PLAYHEADS: usize = 8;

/// State the audio thread shares with the UI.
pub struct Shared {
    pub active_voices: AtomicUsize,
    /// The samples (by [`SampleData::id`]) the UI shows, or 0.
    pub watched: [AtomicUsize; WATCH_SLOTS],
    /// Positions (in frames) of the newest voices playing each watched
    /// sample, newest first. Unused entries are -1.
    pub playheads: [[AtomicI64; PLAYHEADS]; WATCH_SLOTS],
    /// Peak output level of the last block, as `f32` bits.
    pub peak: AtomicU32,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            active_voices: AtomicUsize::new(0),
            watched: std::array::from_fn(|_| AtomicUsize::new(0)),
            playheads: std::array::from_fn(|_| std::array::from_fn(|_| AtomicI64::new(-1))),
            peak: AtomicU32::new(0),
        }
    }
}

impl Shared {
    /// Where the voices playing the sample watched in `slot` are.
    pub fn playheads(&self, slot: usize) -> Vec<usize> {
        self.playheads[slot]
            .iter()
            .filter_map(|position| usize::try_from(position.load(Ordering::Relaxed)).ok())
            .collect()
    }

    fn clear_playheads(&self) {
        for position in self.playheads.iter().flatten() {
            position.store(-1, Ordering::Relaxed);
        }
    }
}

/// The note id used for playing a sample on its own.
pub const WATCHED_NOTE: u32 = 1000;

/// Build the voices for a note. Decodes the samples involved if needed, so
/// the audio thread never has to.
pub fn voices_for_note(font: &SoundFont, target: Target, key: u8, velocity: u8) -> Vec<VoiceSpec> {
    let regions = match target {
        Target::Preset(index) => resolve::preset_regions(font, index),
        Target::Instrument(index) => resolve::instrument_regions(font, index),
        Target::Sample(index) => return sample_voices(font, index, key, velocity),
    };
    regions
        .iter()
        .filter(|region| region.contains(key, velocity))
        .filter_map(|region| region_voice(font, region, key, velocity))
        .collect()
}

fn velocity_gain(velocity: u8) -> f32 {
    // The standard concave velocity curve: 40 dB per decade.
    let v = f32::from(velocity.clamp(1, 127)) / 127.0;
    v * v
}

/// A bare sample, pitched as if `key` were played on an instrument made of
/// just this sample. Both halves of a stereo pair sound together.
fn sample_voices(font: &SoundFont, index: usize, key: u8, velocity: u8) -> Vec<VoiceSpec> {
    let Some(sample) = font.samples.get(index) else {
        return Vec::new();
    };
    let partner = sample
        .link
        .filter(|l| *l != index)
        .and_then(|l| font.samples.get(l));
    let mut voices = Vec::new();
    for (s, pan) in [
        (
            Some(sample),
            if partner.is_some() {
                pan_of(sample.kind)
            } else {
                0.0
            },
        ),
        (partner, partner.map_or(0.0, |p| pan_of(p.kind))),
    ] {
        let Some(s) = s else { continue };
        let frames = s.data.frames();
        if frames == 0 {
            continue;
        }
        s.data.pcm();
        let cents =
            (f64::from(key) - f64::from(s.original_key)) * 100.0 + f64::from(s.pitch_correction);
        voices.push(VoiceSpec {
            data: s.data.clone(),
            start: 0,
            end: frames,
            loop_start: s.loop_start as usize,
            loop_end: s.loop_end as usize,
            loop_mode: if s.has_loop() {
                LoopMode::UntilRelease
            } else {
                LoopMode::Off
            },
            playback_hz: f64::from(s.sample_rate) * 2f64.powf(cents / 1200.0),
            gain: velocity_gain(velocity),
            pan,
            envelope: Envelope {
                delay: 0.0,
                attack: 0.0,
                hold: 0.0,
                decay: 0.0,
                sustain_db: 0.0,
                release: 0.05,
            },
            cutoff_hz: 20000.0,
            resonance_db: 0.0,
            vibrato_cents: 0.0,
            vibrato_hz: 0.0,
            vibrato_delay: 0.0,
            exclusive_class: 0,
        });
    }
    voices
}

fn pan_of(kind: crate::model::SampleKind) -> f32 {
    match kind {
        crate::model::SampleKind::Left => -1.0,
        crate::model::SampleKind::Right => 1.0,
        _ => 0.0,
    }
}

fn region_voice(font: &SoundFont, region: &Region<'_>, key: u8, velocity: u8) -> Option<VoiceSpec> {
    let sample = font.samples.get(region.sample)?;
    let frames = sample.data.frames() as i64;
    if frames == 0 || sample.sample_rate == 0 {
        return None;
    }
    sample.data.pcm();

    let start = region
        .offset(g::START_ADDRS_OFFSET, g::START_ADDRS_COARSE_OFFSET)
        .clamp(0, frames);
    let end = (frames + region.offset(g::END_ADDRS_OFFSET, g::END_ADDRS_COARSE_OFFSET))
        .clamp(start, frames);
    let loop_start = i64::from(sample.loop_start)
        + region.offset(g::STARTLOOP_ADDRS_OFFSET, g::STARTLOOP_ADDRS_COARSE_OFFSET);
    let loop_end = i64::from(sample.loop_end)
        + region.offset(g::ENDLOOP_ADDRS_OFFSET, g::ENDLOOP_ADDRS_COARSE_OFFSET);
    let loop_valid = loop_start >= start && loop_end > loop_start && loop_end <= end;
    let loop_mode = match region.value(g::SAMPLE_MODES) {
        1 if loop_valid => LoopMode::Continuous,
        3 if loop_valid => LoopMode::UntilRelease,
        _ => LoopMode::Off,
    };

    // Fixed key and velocity generators override what was played.
    let key = match region.value(g::KEYNUM) {
        -1 => i32::from(key),
        fixed => fixed,
    };
    let velocity = match region.value(g::VELOCITY) {
        -1 => velocity,
        fixed => fixed.clamp(1, 127) as u8,
    };
    let root = match region.value(g::OVERRIDING_ROOT_KEY) {
        -1 => i32::from(sample.original_key),
        root => root,
    };
    let cents = f64::from(key - root) * f64::from(region.value(g::SCALE_TUNING))
        + f64::from(region.value(g::COARSE_TUNE)) * 100.0
        + f64::from(region.value(g::FINE_TUNE))
        + f64::from(sample.pitch_correction);

    let attenuation_db = f64::from(region.value(g::INITIAL_ATTENUATION)) * ATTENUATION_DB_PER_CB;
    let key_scaled = |id: u16, scale: u16| {
        let timecents = region.value(id) + region.value(scale) * (60 - key);
        timecents_to_seconds(timecents) as f32
    };

    Some(VoiceSpec {
        data: sample.data.clone(),
        start: start as usize,
        end: end as usize,
        loop_start: loop_start.max(0) as usize,
        loop_end: loop_end.max(0) as usize,
        loop_mode,
        playback_hz: f64::from(sample.sample_rate) * 2f64.powf(cents / 1200.0),
        gain: velocity_gain(velocity) * 10f32.powf(-attenuation_db as f32 / 20.0),
        pan: region.value(g::PAN) as f32 / 500.0,
        envelope: Envelope {
            delay: timecents_to_seconds(region.value(g::DELAY_VOL_ENV)) as f32,
            attack: timecents_to_seconds(region.value(g::ATTACK_VOL_ENV)) as f32,
            hold: key_scaled(g::HOLD_VOL_ENV, g::KEYNUM_TO_VOL_ENV_HOLD),
            decay: key_scaled(g::DECAY_VOL_ENV, g::KEYNUM_TO_VOL_ENV_DECAY),
            sustain_db: region.value(g::SUSTAIN_VOL_ENV) as f32 / 10.0,
            release: timecents_to_seconds(region.value(g::RELEASE_VOL_ENV)) as f32,
        },
        cutoff_hz: cents_to_hz(region.value(g::INITIAL_FILTER_FC)) as f32,
        resonance_db: region.value(g::INITIAL_FILTER_Q) as f32 / 10.0,
        vibrato_cents: region.value(g::VIB_LFO_TO_PITCH) as f32,
        vibrato_hz: cents_to_hz(region.value(g::FREQ_VIB_LFO)) as f32,
        vibrato_delay: timecents_to_seconds(region.value(g::DELAY_VIB_LFO)) as f32,
        exclusive_class: region.value(g::EXCLUSIVE_CLASS).clamp(0, 127) as u8,
    })
}

// ----------------------------------------------------------------------------
// Rendering

/// The envelope is evaluated once per this many frames.
const BLOCK: usize = 32;
/// Silence, as far as the envelope is concerned.
const FLOOR_DB: f32 = 100.0;
const MAX_VOICES: usize = 96;

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Delay,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

struct Voice {
    id: u32,
    spec: VoiceSpec,
    position: f64,
    stage: Stage,
    /// Seconds spent in the current stage.
    stage_time: f32,
    /// Seconds since the voice started.
    age: f32,
    /// Envelope attenuation in dB while decaying or releasing.
    attenuation: f32,
    /// Envelope gain at the last block boundary.
    level: f32,
    released: bool,
    done: bool,
    // Biquad low-pass.
    filter: Option<[f32; 5]>,
    z1: f32,
    z2: f32,
    gain_left: f32,
    gain_right: f32,
}

impl Voice {
    fn new(id: u32, spec: VoiceSpec, sample_rate: f32) -> Self {
        let angle = (spec.pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        let filter = (spec.cutoff_hz < sample_rate * 0.45 && spec.cutoff_hz < 19000.0)
            .then(|| lowpass(spec.cutoff_hz, spec.resonance_db, sample_rate));
        Self {
            id,
            position: spec.start as f64,
            stage: Stage::Delay,
            stage_time: 0.0,
            age: 0.0,
            attenuation: 0.0,
            level: 0.0,
            released: false,
            done: spec.end <= spec.start,
            filter,
            z1: 0.0,
            z2: 0.0,
            gain_left: spec.gain * angle.cos() * std::f32::consts::SQRT_2,
            gain_right: spec.gain * angle.sin() * std::f32::consts::SQRT_2,
            spec,
        }
    }

    fn release(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        // Carry the current level over into the release.
        self.attenuation = if self.level > 0.0 {
            (-20.0 * self.level.log10()).clamp(0.0, FLOOR_DB)
        } else {
            FLOOR_DB
        };
        self.stage = Stage::Release;
        self.stage_time = 0.0;
    }

    /// Kill the voice quickly but without a click.
    fn choke(&mut self) {
        self.release();
        self.spec.envelope.release = 0.02;
    }

    /// Advance the envelope by `dt` seconds and return the new gain.
    fn advance_envelope(&mut self, dt: f32) -> f32 {
        let env = self.spec.envelope;
        self.stage_time += dt;
        loop {
            match self.stage {
                Stage::Delay => {
                    if self.stage_time < env.delay {
                        return 0.0;
                    }
                    self.stage_time -= env.delay;
                    self.stage = Stage::Attack;
                }
                Stage::Attack => {
                    if self.stage_time < env.attack {
                        return self.stage_time / env.attack;
                    }
                    self.stage_time -= env.attack;
                    self.stage = Stage::Hold;
                }
                Stage::Hold => {
                    if self.stage_time < env.hold {
                        return 1.0;
                    }
                    self.stage_time -= env.hold;
                    self.stage = Stage::Decay;
                    self.attenuation = 0.0;
                }
                Stage::Decay => {
                    // The decay time is how long a full 100 dB fall would take.
                    let fallen = if env.decay > 0.0 {
                        self.stage_time / env.decay * FLOOR_DB
                    } else {
                        FLOOR_DB
                    };
                    if fallen < env.sustain_db {
                        self.attenuation = fallen;
                        return db_to_gain(fallen);
                    }
                    self.attenuation = env.sustain_db;
                    self.stage = Stage::Sustain;
                }
                Stage::Sustain => {
                    if env.sustain_db >= FLOOR_DB - 4.0 {
                        self.done = true;
                        return 0.0;
                    }
                    return db_to_gain(env.sustain_db);
                }
                Stage::Release => {
                    let rate = FLOOR_DB / env.release.max(0.005);
                    self.attenuation += rate * dt;
                    if self.attenuation >= FLOOR_DB {
                        self.done = true;
                        return 0.0;
                    }
                    return db_to_gain(self.attenuation);
                }
            }
        }
    }

    fn render(&mut self, out: &mut [f32], channels: usize, sample_rate: f32) {
        let data = self.spec.data.clone();
        let pcm = &data.pcm().data;
        let end = self.spec.end.min(pcm.len());
        let (loop_start, loop_end) = (self.spec.loop_start, self.spec.loop_end.min(end));
        let loop_len = loop_end.saturating_sub(loop_start) as f64;
        let base_step = self.spec.playback_hz / f64::from(sample_rate);
        let dt = BLOCK as f32 / sample_rate;

        for block in out.chunks_mut(BLOCK * channels) {
            if self.done {
                break;
            }
            let frames = block.len() / channels;
            let from = self.level;
            let to = self.advance_envelope(dt);
            self.level = to;
            self.age += dt;

            let mut step = base_step;
            if self.spec.vibrato_cents != 0.0 && self.age > self.spec.vibrato_delay {
                let phase = (self.age - self.spec.vibrato_delay) * self.spec.vibrato_hz;
                let cents = (phase * std::f32::consts::TAU).sin() * self.spec.vibrato_cents;
                step *= 2f64.powf(f64::from(cents) / 1200.0);
            }
            let looping = loop_len >= 1.0
                && match self.spec.loop_mode {
                    LoopMode::Off => false,
                    LoopMode::Continuous => true,
                    LoopMode::UntilRelease => !self.released,
                };

            for (i, frame) in block.chunks_mut(channels).enumerate() {
                if looping && self.position >= loop_end as f64 {
                    self.position -=
                        ((self.position - loop_start as f64) / loop_len).floor() * loop_len;
                }
                let index = self.position as usize;
                if index >= end {
                    self.done = true;
                    break;
                }
                // Linear interpolation, wrapping around at the loop end.
                let next = if looping && index + 1 >= loop_end {
                    loop_start
                } else {
                    index + 1
                };
                let a = f32::from(pcm[index]);
                let b = pcm
                    .get(next)
                    .filter(|_| next < end)
                    .map_or(0.0, |s| f32::from(*s));
                let t = (self.position - index as f64) as f32;
                let mut value = (a + (b - a) * t) / 32768.0;
                self.position += step;

                if let Some([b0, b1, b2, a1, a2]) = self.filter {
                    let filtered = b0 * value + self.z1;
                    self.z1 = b1 * value - a1 * filtered + self.z2;
                    self.z2 = b2 * value - a2 * filtered;
                    value = filtered;
                }

                let gain = from + (to - from) * (i as f32 / frames as f32);
                value *= gain;
                if channels >= 2 {
                    frame[0] += value * self.gain_left;
                    frame[1] += value * self.gain_right;
                } else {
                    frame[0] += value * self.spec.gain;
                }
            }
        }
    }
}

fn db_to_gain(attenuation_db: f32) -> f32 {
    10f32.powf(-attenuation_db / 20.0)
}

/// Biquad low-pass coefficients `[b0, b1, b2, a1, a2]`.
fn lowpass(cutoff_hz: f32, resonance_db: f32, sample_rate: f32) -> [f32; 5] {
    let omega = std::f32::consts::TAU * cutoff_hz.clamp(20.0, sample_rate * 0.45) / sample_rate;
    // No resonance means a flat (Butterworth) response.
    let q = std::f32::consts::FRAC_1_SQRT_2 * 10f32.powf(resonance_db / 20.0);
    let alpha = omega.sin() / (2.0 * q);
    let cos = omega.cos();
    let a0 = 1.0 + alpha;
    [
        (1.0 - cos) / 2.0 / a0,
        (1.0 - cos) / a0,
        (1.0 - cos) / 2.0 / a0,
        -2.0 * cos / a0,
        (1.0 - alpha) / a0,
    ]
}

pub struct Synth {
    sample_rate: f32,
    voices: Vec<Voice>,
    shared: Arc<Shared>,
    pub master_gain: f32,
}

impl Synth {
    pub fn new(sample_rate: f32, shared: Arc<Shared>) -> Self {
        shared.clear_playheads();
        Self {
            sample_rate,
            voices: Vec::with_capacity(MAX_VOICES),
            shared,
            master_gain: 0.5,
        }
    }

    pub fn handle(&mut self, command: Command) {
        match command {
            Command::NoteOn { id, voices } => {
                for spec in voices {
                    if spec.exclusive_class != 0 {
                        for voice in &mut self.voices {
                            if voice.spec.exclusive_class == spec.exclusive_class && voice.id != id
                            {
                                voice.choke();
                            }
                        }
                    }
                    if self.voices.len() >= MAX_VOICES {
                        self.voices.remove(0);
                    }
                    self.voices.push(Voice::new(id, spec, self.sample_rate));
                }
            }
            Command::NoteOff { id } => {
                for voice in &mut self.voices {
                    if voice.id == id {
                        voice.release();
                    }
                }
            }
            Command::AllOff => {
                for voice in &mut self.voices {
                    voice.choke();
                }
            }
        }
    }

    /// Render interleaved audio into `out`, replacing its contents.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        out.fill(0.0);
        if channels == 0 {
            return;
        }
        for voice in &mut self.voices {
            voice.render(out, channels, self.sample_rate);
        }
        self.voices.retain(|v| !v.done);

        let mut peak = 0f32;
        for value in out.iter_mut() {
            *value = (*value * self.master_gain).clamp(-1.0, 1.0);
            peak = peak.max(value.abs());
        }
        self.shared.peak.store(peak.to_bits(), Ordering::Relaxed);
        self.shared
            .active_voices
            .store(self.voices.len(), Ordering::Relaxed);
        for (watched, playheads) in self.shared.watched.iter().zip(&self.shared.playheads) {
            let watched = watched.load(Ordering::Relaxed);
            let mut positions = self
                .voices
                .iter()
                .rev()
                .filter(|voice| watched != 0 && voice.spec.data.id() == watched)
                .map(|voice| voice.position as i64);
            for playhead in playheads {
                playhead.store(positions.next().unwrap_or(-1), Ordering::Relaxed);
            }
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Instrument, Sample, Zone};

    fn font() -> SoundFont {
        let data: Vec<i16> = (0..4410)
            .map(|i| {
                ((f64::from(i) * 441.0 / 44100.0 * std::f64::consts::TAU).sin() * 30000.0) as i16
            })
            .collect();
        let mut sample = Sample::new("sine", SampleData::from_i16(data), 44100);
        sample.loop_start = 1000;
        sample.loop_end = 4000;
        sample.original_key = 60;
        let mut low = Zone::new(0);
        low.key_range = Some((0, 59));
        let mut high = Zone::new(0);
        high.key_range = Some((60, 127));
        high.set(g::SAMPLE_MODES, Some(1));
        high.set(g::RELEASE_VOL_ENV, Some(-7973)); // 10 ms
        SoundFont {
            samples: vec![sample],
            instruments: vec![Instrument {
                name: "sine".to_owned(),
                zones: vec![low, high],
                ..Instrument::default()
            }],
            ..SoundFont::default()
        }
    }

    fn render(synth: &mut Synth, frames: usize) -> f32 {
        let mut out = vec![0.0; frames * 2];
        synth.render(&mut out, 2);
        out.iter().fold(0.0, |peak, v| peak.max(v.abs()))
    }

    #[test]
    fn notes_pick_the_right_zone() {
        let font = font();
        let voices = voices_for_note(&font, Target::Instrument(0), 72, 100);
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].loop_mode, LoopMode::Continuous);
        // An octave up plays twice as fast.
        assert!((voices[0].playback_hz - 88200.0).abs() < 0.01);
        let voices = voices_for_note(&font, Target::Instrument(0), 48, 100);
        assert_eq!(voices[0].loop_mode, LoopMode::Off);
        assert!((voices[0].playback_hz - 22050.0).abs() < 0.01);
        assert!(voices_for_note(&font, Target::Preset(0), 60, 100).is_empty());
    }

    #[test]
    fn unlooped_note_ends_by_itself() {
        let font = font();
        let mut synth = Synth::new(44100.0, Arc::new(Shared::default()));
        synth.handle(Command::NoteOn {
            id: 48,
            voices: voices_for_note(&font, Target::Instrument(0), 48, 127),
        });
        assert!(render(&mut synth, 4410) > 0.1);
        // 4410 frames at half speed last 8820 frames.
        render(&mut synth, 4500);
        assert_eq!(synth.active_voices(), 0);
        assert!(render(&mut synth, 100) == 0.0);
    }

    #[test]
    fn looped_note_sustains_until_released() {
        let font = font();
        let mut synth = Synth::new(44100.0, Arc::new(Shared::default()));
        synth.handle(Command::NoteOn {
            id: 60,
            voices: voices_for_note(&font, Target::Instrument(0), 60, 127),
        });
        for _ in 0..10 {
            assert!(render(&mut synth, 4410) > 0.1, "should still be sounding");
        }
        synth.handle(Command::NoteOff { id: 60 });
        render(&mut synth, 4410);
        assert_eq!(synth.active_voices(), 0);
    }

    #[test]
    fn sample_audition_reports_its_position() {
        let font = font();
        let shared = Arc::new(Shared::default());
        let mut synth = Synth::new(44100.0, Arc::clone(&shared));
        synth.handle(Command::NoteOn {
            id: WATCHED_NOTE,
            voices: voices_for_note(&font, Target::Sample(0), 60, 127),
        });
        render(&mut synth, 512);
        assert!(shared.playheads(0).is_empty(), "nothing is watched yet");
        shared.watched[1].store(font.samples[0].data.id(), Ordering::Relaxed);
        // A second voice of the same sample, an octave up.
        synth.handle(Command::NoteOn {
            id: 72,
            voices: voices_for_note(&font, Target::Instrument(0), 72, 127),
        });
        render(&mut synth, 100);
        assert_eq!(shared.playheads(1), [200, 612]);
        assert!(shared.playheads(0).is_empty());
        assert_eq!(shared.active_voices.load(Ordering::Relaxed), 2);
    }
}
