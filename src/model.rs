//! The in-memory SoundFont model.
//!
//! The model follows the SF2 structure (presets → instruments → samples), since
//! SF3 is the same thing with compressed samples and SFZ maps onto it well enough.

use std::collections::BTreeMap;

pub use crate::sample_data::{Pcm, SampleData};

/// SF2 generator ids and their metadata.
pub mod generator {
    pub const START_ADDRS_OFFSET: u16 = 0;
    pub const END_ADDRS_OFFSET: u16 = 1;
    pub const STARTLOOP_ADDRS_OFFSET: u16 = 2;
    pub const ENDLOOP_ADDRS_OFFSET: u16 = 3;
    pub const START_ADDRS_COARSE_OFFSET: u16 = 4;
    pub const MOD_LFO_TO_PITCH: u16 = 5;
    pub const VIB_LFO_TO_PITCH: u16 = 6;
    pub const MOD_ENV_TO_PITCH: u16 = 7;
    pub const INITIAL_FILTER_FC: u16 = 8;
    pub const INITIAL_FILTER_Q: u16 = 9;
    pub const MOD_LFO_TO_FILTER_FC: u16 = 10;
    pub const MOD_ENV_TO_FILTER_FC: u16 = 11;
    pub const END_ADDRS_COARSE_OFFSET: u16 = 12;
    pub const MOD_LFO_TO_VOLUME: u16 = 13;
    pub const CHORUS_EFFECTS_SEND: u16 = 15;
    pub const REVERB_EFFECTS_SEND: u16 = 16;
    pub const PAN: u16 = 17;
    pub const DELAY_MOD_LFO: u16 = 21;
    pub const FREQ_MOD_LFO: u16 = 22;
    pub const DELAY_VIB_LFO: u16 = 23;
    pub const FREQ_VIB_LFO: u16 = 24;
    pub const DELAY_MOD_ENV: u16 = 25;
    pub const ATTACK_MOD_ENV: u16 = 26;
    pub const HOLD_MOD_ENV: u16 = 27;
    pub const DECAY_MOD_ENV: u16 = 28;
    pub const SUSTAIN_MOD_ENV: u16 = 29;
    pub const RELEASE_MOD_ENV: u16 = 30;
    pub const KEYNUM_TO_MOD_ENV_HOLD: u16 = 31;
    pub const KEYNUM_TO_MOD_ENV_DECAY: u16 = 32;
    pub const DELAY_VOL_ENV: u16 = 33;
    pub const ATTACK_VOL_ENV: u16 = 34;
    pub const HOLD_VOL_ENV: u16 = 35;
    pub const DECAY_VOL_ENV: u16 = 36;
    pub const SUSTAIN_VOL_ENV: u16 = 37;
    pub const RELEASE_VOL_ENV: u16 = 38;
    pub const KEYNUM_TO_VOL_ENV_HOLD: u16 = 39;
    pub const KEYNUM_TO_VOL_ENV_DECAY: u16 = 40;
    pub const INSTRUMENT: u16 = 41;
    pub const KEY_RANGE: u16 = 43;
    pub const VEL_RANGE: u16 = 44;
    pub const STARTLOOP_ADDRS_COARSE_OFFSET: u16 = 45;
    pub const KEYNUM: u16 = 46;
    pub const VELOCITY: u16 = 47;
    pub const INITIAL_ATTENUATION: u16 = 48;
    pub const ENDLOOP_ADDRS_COARSE_OFFSET: u16 = 50;
    pub const COARSE_TUNE: u16 = 51;
    pub const FINE_TUNE: u16 = 52;
    pub const SAMPLE_ID: u16 = 53;
    pub const SAMPLE_MODES: u16 = 54;
    pub const SCALE_TUNING: u16 = 56;
    pub const EXCLUSIVE_CLASS: u16 = 57;
    pub const OVERRIDING_ROOT_KEY: u16 = 58;

    /// How a generator value is shown to the user.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Unit {
        /// Plain number (sample points, key numbers, …).
        Plain,
        Semitones,
        Cents,
        /// Absolute timecents: `seconds = 2^(v / 1200)`.
        Timecents,
        /// Absolute cents: `Hz = 8.176 * 2^(v / 1200)`.
        Frequency,
        /// Centibels (tenths of a decibel).
        Centibels,
        /// Tenths of a percent.
        Permille,
    }

    pub struct Def {
        pub id: u16,
        pub name: &'static str,
        pub unit: Unit,
        pub min: i16,
        pub max: i16,
        pub default: i16,
        /// Generators that only make sense on the instrument level.
        pub instrument_only: bool,
        /// Heading the generator is listed under.
        pub group: &'static str,
    }

    #[expect(clippy::too_many_arguments, reason = "a table row")]
    const fn def(
        id: u16,
        name: &'static str,
        unit: Unit,
        min: i16,
        max: i16,
        default: i16,
        instrument_only: bool,
        group: &'static str,
    ) -> Def {
        Def {
            id,
            name,
            unit,
            min,
            max,
            default,
            instrument_only,
            group,
        }
    }

    pub const GROUPS: &[&str] = &[
        "Pitch",
        "Volume",
        "Volume envelope",
        "Filter",
        "Modulation envelope",
        "LFOs",
        "Effects",
        "Sample",
    ];

    /// Every editable generator, in a friendly order.
    pub const DEFS: &[Def] = &[
        def(
            OVERRIDING_ROOT_KEY,
            "Root key",
            Unit::Plain,
            -1,
            127,
            -1,
            true,
            "Pitch",
        ),
        def(
            COARSE_TUNE,
            "Tune (semitones)",
            Unit::Semitones,
            -120,
            120,
            0,
            false,
            "Pitch",
        ),
        def(
            FINE_TUNE,
            "Tune (cents)",
            Unit::Cents,
            -99,
            99,
            0,
            false,
            "Pitch",
        ),
        def(
            SCALE_TUNING,
            "Key tracking",
            Unit::Cents,
            0,
            1200,
            100,
            false,
            "Pitch",
        ),
        def(
            INITIAL_ATTENUATION,
            "Attenuation",
            Unit::Centibels,
            0,
            1440,
            0,
            false,
            "Volume",
        ),
        def(PAN, "Pan", Unit::Permille, -500, 500, 0, false, "Volume"),
        def(
            SAMPLE_MODES,
            "Loop mode",
            Unit::Plain,
            0,
            3,
            0,
            true,
            "Sample",
        ),
        def(
            EXCLUSIVE_CLASS,
            "Exclusive class",
            Unit::Plain,
            0,
            127,
            0,
            true,
            "Volume",
        ),
        def(KEYNUM, "Fixed key", Unit::Plain, -1, 127, -1, true, "Pitch"),
        def(
            VELOCITY,
            "Fixed velocity",
            Unit::Plain,
            -1,
            127,
            -1,
            true,
            "Volume",
        ),
        def(
            DELAY_VOL_ENV,
            "Volume env delay",
            Unit::Timecents,
            -12000,
            5000,
            -12000,
            false,
            "Volume envelope",
        ),
        def(
            ATTACK_VOL_ENV,
            "Volume env attack",
            Unit::Timecents,
            -12000,
            8000,
            -12000,
            false,
            "Volume envelope",
        ),
        def(
            HOLD_VOL_ENV,
            "Volume env hold",
            Unit::Timecents,
            -12000,
            5000,
            -12000,
            false,
            "Volume envelope",
        ),
        def(
            DECAY_VOL_ENV,
            "Volume env decay",
            Unit::Timecents,
            -12000,
            8000,
            -12000,
            false,
            "Volume envelope",
        ),
        def(
            SUSTAIN_VOL_ENV,
            "Volume env sustain",
            Unit::Centibels,
            0,
            1440,
            0,
            false,
            "Volume envelope",
        ),
        def(
            RELEASE_VOL_ENV,
            "Volume env release",
            Unit::Timecents,
            -12000,
            8000,
            -12000,
            false,
            "Volume envelope",
        ),
        def(
            KEYNUM_TO_VOL_ENV_HOLD,
            "Key → volume env hold",
            Unit::Plain,
            -1200,
            1200,
            0,
            false,
            "Volume envelope",
        ),
        def(
            KEYNUM_TO_VOL_ENV_DECAY,
            "Key → volume env decay",
            Unit::Plain,
            -1200,
            1200,
            0,
            false,
            "Volume envelope",
        ),
        def(
            INITIAL_FILTER_FC,
            "Filter cutoff",
            Unit::Frequency,
            1500,
            13500,
            13500,
            false,
            "Filter",
        ),
        def(
            INITIAL_FILTER_Q,
            "Filter resonance",
            Unit::Centibels,
            0,
            960,
            0,
            false,
            "Filter",
        ),
        def(
            DELAY_MOD_ENV,
            "Mod env delay",
            Unit::Timecents,
            -12000,
            5000,
            -12000,
            false,
            "Modulation envelope",
        ),
        def(
            ATTACK_MOD_ENV,
            "Mod env attack",
            Unit::Timecents,
            -12000,
            8000,
            -12000,
            false,
            "Modulation envelope",
        ),
        def(
            HOLD_MOD_ENV,
            "Mod env hold",
            Unit::Timecents,
            -12000,
            5000,
            -12000,
            false,
            "Modulation envelope",
        ),
        def(
            DECAY_MOD_ENV,
            "Mod env decay",
            Unit::Timecents,
            -12000,
            8000,
            -12000,
            false,
            "Modulation envelope",
        ),
        def(
            SUSTAIN_MOD_ENV,
            "Mod env sustain",
            Unit::Permille,
            0,
            1000,
            0,
            false,
            "Modulation envelope",
        ),
        def(
            RELEASE_MOD_ENV,
            "Mod env release",
            Unit::Timecents,
            -12000,
            8000,
            -12000,
            false,
            "Modulation envelope",
        ),
        def(
            KEYNUM_TO_MOD_ENV_HOLD,
            "Key → mod env hold",
            Unit::Plain,
            -1200,
            1200,
            0,
            false,
            "Modulation envelope",
        ),
        def(
            KEYNUM_TO_MOD_ENV_DECAY,
            "Key → mod env decay",
            Unit::Plain,
            -1200,
            1200,
            0,
            false,
            "Modulation envelope",
        ),
        def(
            MOD_ENV_TO_PITCH,
            "Mod env → pitch",
            Unit::Cents,
            -12000,
            12000,
            0,
            false,
            "Modulation envelope",
        ),
        def(
            MOD_ENV_TO_FILTER_FC,
            "Mod env → filter",
            Unit::Cents,
            -12000,
            12000,
            0,
            false,
            "Modulation envelope",
        ),
        def(
            DELAY_MOD_LFO,
            "Mod LFO delay",
            Unit::Timecents,
            -12000,
            5000,
            -12000,
            false,
            "LFOs",
        ),
        def(
            FREQ_MOD_LFO,
            "Mod LFO frequency",
            Unit::Frequency,
            -16000,
            4500,
            0,
            false,
            "LFOs",
        ),
        def(
            MOD_LFO_TO_PITCH,
            "Mod LFO → pitch",
            Unit::Cents,
            -12000,
            12000,
            0,
            false,
            "LFOs",
        ),
        def(
            MOD_LFO_TO_FILTER_FC,
            "Mod LFO → filter",
            Unit::Cents,
            -12000,
            12000,
            0,
            false,
            "LFOs",
        ),
        def(
            MOD_LFO_TO_VOLUME,
            "Mod LFO → volume",
            Unit::Centibels,
            -960,
            960,
            0,
            false,
            "LFOs",
        ),
        def(
            DELAY_VIB_LFO,
            "Vibrato delay",
            Unit::Timecents,
            -12000,
            5000,
            -12000,
            false,
            "LFOs",
        ),
        def(
            FREQ_VIB_LFO,
            "Vibrato frequency",
            Unit::Frequency,
            -16000,
            4500,
            0,
            false,
            "LFOs",
        ),
        def(
            VIB_LFO_TO_PITCH,
            "Vibrato depth",
            Unit::Cents,
            -12000,
            12000,
            0,
            false,
            "LFOs",
        ),
        def(
            CHORUS_EFFECTS_SEND,
            "Chorus send",
            Unit::Permille,
            0,
            1000,
            0,
            false,
            "Effects",
        ),
        def(
            REVERB_EFFECTS_SEND,
            "Reverb send",
            Unit::Permille,
            0,
            1000,
            0,
            false,
            "Effects",
        ),
        def(
            START_ADDRS_OFFSET,
            "Sample start offset",
            Unit::Plain,
            0,
            32767,
            0,
            true,
            "Sample",
        ),
        def(
            START_ADDRS_COARSE_OFFSET,
            "Sample start offset ×32768",
            Unit::Plain,
            0,
            32767,
            0,
            true,
            "Sample",
        ),
        def(
            END_ADDRS_OFFSET,
            "Sample end offset",
            Unit::Plain,
            -32768,
            0,
            0,
            true,
            "Sample",
        ),
        def(
            END_ADDRS_COARSE_OFFSET,
            "Sample end offset ×32768",
            Unit::Plain,
            -32768,
            0,
            0,
            true,
            "Sample",
        ),
        def(
            STARTLOOP_ADDRS_OFFSET,
            "Loop start offset",
            Unit::Plain,
            -32768,
            32767,
            0,
            true,
            "Sample",
        ),
        def(
            STARTLOOP_ADDRS_COARSE_OFFSET,
            "Loop start offset ×32768",
            Unit::Plain,
            -32768,
            32767,
            0,
            true,
            "Sample",
        ),
        def(
            ENDLOOP_ADDRS_OFFSET,
            "Loop end offset",
            Unit::Plain,
            -32768,
            32767,
            0,
            true,
            "Sample",
        ),
        def(
            ENDLOOP_ADDRS_COARSE_OFFSET,
            "Loop end offset ×32768",
            Unit::Plain,
            -32768,
            32767,
            0,
            true,
            "Sample",
        ),
    ];

    /// A sentence or two on what a generator does, for tooltips.
    pub fn help(id: u16) -> &'static str {
        match id {
            OVERRIDING_ROOT_KEY => {
                "The key at which the sample plays at its recorded pitch. \
                 Leave it unset to use the root key of the sample itself."
            }
            COARSE_TUNE => "Transposes the zone in semitones.",
            FINE_TUNE => "Fine tuning in cents (hundredths of a semitone).",
            SCALE_TUNING => {
                "How much the pitch changes from one key to the next. 100 is normal, \
                 0 plays every key at the same pitch (useful for drums and effects)."
            }
            INITIAL_ATTENUATION => {
                "Makes the zone quieter by this much. 0 dB is full volume. \
                 Most players apply only 40 % of the value, as the original hardware did."
            }
            PAN => "Position between the speakers: −50 % is hard left, +50 % is hard right.",
            SAMPLE_MODES => {
                "Whether the sample loops while a key is held. \"Loop, then release\" \
                 leaves the loop when the key is let go and plays on to the end of the sample."
            }
            EXCLUSIVE_CLASS => {
                "Zones with the same class (other than 0) cut each other off within a preset. \
                 Used so that a closed hi-hat silences an open one."
            }
            KEYNUM => {
                "Plays as if this key was pressed, whatever key is played. \
                 Affects envelope key scaling, not which zone is chosen."
            }
            VELOCITY => "Plays as if the key was struck this hard, whatever the real velocity.",
            DELAY_VOL_ENV => "Time between pressing the key and the sound starting to fade in.",
            ATTACK_VOL_ENV => "How long the sound takes to fade in to full volume.",
            HOLD_VOL_ENV => "How long the sound stays at full volume before it starts to decay.",
            DECAY_VOL_ENV => {
                "How long the volume takes to fall to the sustain level. \
                 The time given is for a full fall to silence."
            }
            SUSTAIN_VOL_ENV => {
                "How far below full volume the sound settles while the key is held. \
                 0 dB keeps it at full volume, 100 dB or more lets it die away."
            }
            RELEASE_VOL_ENV => "How long the sound takes to fade out after the key is let go.",
            KEYNUM_TO_VOL_ENV_HOLD => {
                "Shortens the hold time towards higher keys (and lengthens it towards lower ones). \
                 In timecents per key away from middle C; 100 halves the time every octave."
            }
            KEYNUM_TO_VOL_ENV_DECAY => {
                "Shortens the decay time towards higher keys, as on a real piano. \
                 In timecents per key away from middle C; 100 halves the time every octave."
            }
            INITIAL_FILTER_FC => {
                "Frequencies above this are filtered out, which makes the sound duller. \
                 At the maximum the filter is off."
            }
            INITIAL_FILTER_Q => {
                "Emphasis right at the cutoff frequency, for a nasal or whistling tone."
            }
            DELAY_MOD_ENV => "Time before the modulation envelope starts to rise.",
            ATTACK_MOD_ENV => "How long the modulation envelope takes to reach its peak.",
            HOLD_MOD_ENV => "How long the modulation envelope stays at its peak.",
            DECAY_MOD_ENV => "How long the modulation envelope takes to fall to its sustain level.",
            SUSTAIN_MOD_ENV => {
                "How far the modulation envelope falls while the key is held: \
                 0 % stays at the peak, 100 % falls all the way back."
            }
            RELEASE_MOD_ENV => {
                "How long the modulation envelope takes to fall back after the key is let go."
            }
            KEYNUM_TO_MOD_ENV_HOLD => {
                "Shortens the modulation envelope's hold time towards higher keys. \
                 In timecents per key away from middle C."
            }
            KEYNUM_TO_MOD_ENV_DECAY => {
                "Shortens the modulation envelope's decay time towards higher keys. \
                 In timecents per key away from middle C."
            }
            MOD_ENV_TO_PITCH => "How far the modulation envelope bends the pitch at its peak.",
            MOD_ENV_TO_FILTER_FC => {
                "How far the modulation envelope moves the filter cutoff at its peak. \
                 Typical for sounds that start bright and turn mellow."
            }
            DELAY_MOD_LFO => "Time before the modulation LFO (a slow wobble) sets in.",
            FREQ_MOD_LFO => "How fast the modulation LFO wobbles.",
            MOD_LFO_TO_PITCH => "How far the modulation LFO bends the pitch up and down.",
            MOD_LFO_TO_FILTER_FC => {
                "How far the modulation LFO moves the filter cutoff, for a wah effect."
            }
            MOD_LFO_TO_VOLUME => "How much the modulation LFO changes the volume, for tremolo.",
            DELAY_VIB_LFO => "Time before the vibrato sets in.",
            FREQ_VIB_LFO => "How fast the vibrato is.",
            VIB_LFO_TO_PITCH => "How far the vibrato bends the pitch up and down.",
            CHORUS_EFFECTS_SEND => "How much of the sound goes to the player's chorus effect.",
            REVERB_EFFECTS_SEND => "How much of the sound goes to the player's reverb effect.",
            START_ADDRS_OFFSET => "Skips this many frames at the start of the sample.",
            START_ADDRS_COARSE_OFFSET => {
                "Skips 32768 times this many frames at the start of the sample."
            }
            END_ADDRS_OFFSET => {
                "Stops this many frames before the end of the sample (a negative number)."
            }
            END_ADDRS_COARSE_OFFSET => {
                "Stops 32768 times this many frames before the end of the sample (a negative number)."
            }
            STARTLOOP_ADDRS_OFFSET => {
                "Moves the loop start of the sample by this many frames, for this zone only."
            }
            STARTLOOP_ADDRS_COARSE_OFFSET => {
                "Moves the loop start of the sample by 32768 times this many frames, for this zone only."
            }
            ENDLOOP_ADDRS_OFFSET => {
                "Moves the loop end of the sample by this many frames, for this zone only."
            }
            ENDLOOP_ADDRS_COARSE_OFFSET => {
                "Moves the loop end of the sample by 32768 times this many frames, for this zone only."
            }
            _ => "",
        }
    }

    pub fn find(id: u16) -> Option<&'static Def> {
        DEFS.iter().find(|d| d.id == id)
    }

    /// The value a generator has when it is absent from an instrument zone.
    pub fn default_value(id: u16) -> i16 {
        find(id).map_or(0, |d| d.default)
    }
}

/// A raw SF2 modulator. They are preserved, not edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Modulator {
    pub src: u16,
    pub dest: u16,
    pub amount: i16,
    pub amount_src: u16,
    pub transform: u16,
}

/// A zone of an instrument (pointing to a sample) or of a preset (pointing to
/// an instrument). Also used for global zones, where `target` is unused.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Zone {
    /// Index of the sample (instrument zones) or instrument (preset zones).
    pub target: usize,
    pub key_range: Option<(u8, u8)>,
    pub vel_range: Option<(u8, u8)>,
    /// All generators except the ranges and the target link.
    pub gens: BTreeMap<u16, i16>,
    pub mods: Vec<Modulator>,
}

impl Zone {
    pub fn new(target: usize) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }

    pub fn get(&self, id: u16) -> Option<i16> {
        self.gens.get(&id).copied()
    }

    /// Set a generator, or remove it with `None`.
    pub fn set(&mut self, id: u16, value: Option<i16>) {
        match value {
            Some(v) => {
                self.gens.insert(id, v);
            }
            None => {
                self.gens.remove(&id);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.key_range.is_none()
            && self.vel_range.is_none()
            && self.gens.is_empty()
            && self.mods.is_empty()
    }

    pub fn contains(&self, key: u8, vel: u8) -> bool {
        let (klo, khi) = self.key_range.unwrap_or((0, 127));
        let (vlo, vhi) = self.vel_range.unwrap_or((0, 127));
        (klo..=khi).contains(&key) && (vlo..=vhi).contains(&vel)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Instrument {
    pub name: String,
    pub global: Zone,
    pub zones: Vec<Zone>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Preset {
    pub name: String,
    pub bank: u16,
    pub program: u16,
    pub library: u32,
    pub genre: u32,
    pub morphology: u32,
    pub global: Zone,
    pub zones: Vec<Zone>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SampleKind {
    #[default]
    Mono,
    Right,
    Left,
    Linked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub name: String,
    pub data: SampleData,
    pub sample_rate: u32,
    /// Loop points in frames, relative to the start of the sample.
    /// `loop_end` is exclusive: it is the frame that is equivalent to `loop_start`.
    pub loop_start: u32,
    pub loop_end: u32,
    pub original_key: u8,
    /// Pitch correction in cents.
    pub pitch_correction: i8,
    pub kind: SampleKind,
    /// The other half of a stereo pair.
    pub link: Option<usize>,
}

impl Sample {
    pub fn new(name: impl Into<String>, data: SampleData, sample_rate: u32) -> Self {
        Self {
            name: name.into(),
            data,
            sample_rate,
            loop_start: 0,
            loop_end: 0,
            original_key: 60,
            pitch_correction: 0,
            kind: SampleKind::Mono,
            link: None,
        }
    }

    pub fn has_loop(&self) -> bool {
        self.loop_end > self.loop_start && self.loop_end as usize <= self.data.frames()
    }

    pub fn seconds(&self) -> f64 {
        self.data.frames() as f64 / f64::from(self.sample_rate.max(1))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub sound_engine: String,
    pub rom_name: String,
    pub rom_version: Option<(u16, u16)>,
    pub creation_date: String,
    pub engineers: String,
    pub product: String,
    pub copyright: String,
    pub comment: String,
    pub software: String,
}

impl Default for Info {
    fn default() -> Self {
        Self {
            name: "Untitled".to_owned(),
            sound_engine: "EMU8000".to_owned(),
            rom_name: String::new(),
            rom_version: None,
            creation_date: String::new(),
            engineers: String::new(),
            product: String::new(),
            copyright: String::new(),
            comment: String::new(),
            software: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct SoundFont {
    pub info: Info,
    pub samples: Vec<Sample>,
    pub instruments: Vec<Instrument>,
    pub presets: Vec<Preset>,
}

/// Which samples and instruments a preset can reach. See [`SoundFont::usage`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub samples: Vec<bool>,
    pub instruments: Vec<bool>,
}

impl Usage {
    pub fn unused_samples(&self) -> usize {
        self.samples.iter().filter(|used| !**used).count()
    }

    pub fn unused_instruments(&self) -> usize {
        self.instruments.iter().filter(|used| !**used).count()
    }
}

impl SoundFont {
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty() && self.instruments.is_empty() && self.presets.is_empty()
    }

    /// Remove a sample, along with every zone that uses it.
    pub fn remove_sample(&mut self, index: usize) {
        if index >= self.samples.len() {
            return;
        }
        self.samples.remove(index);
        for sample in &mut self.samples {
            match sample.link {
                Some(l) if l == index => {
                    sample.link = None;
                    sample.kind = SampleKind::Mono;
                }
                Some(l) if l > index => sample.link = Some(l - 1),
                _ => {}
            }
        }
        for inst in &mut self.instruments {
            remove_target(&mut inst.zones, index);
        }
    }

    /// Remove an instrument, along with every preset zone that uses it.
    pub fn remove_instrument(&mut self, index: usize) {
        if index >= self.instruments.len() {
            return;
        }
        self.instruments.remove(index);
        for preset in &mut self.presets {
            remove_target(&mut preset.zones, index);
        }
    }

    pub fn remove_preset(&mut self, index: usize) {
        if index < self.presets.len() {
            self.presets.remove(index);
        }
    }

    /// Indices of the instruments that use the given sample.
    pub fn sample_users(&self, sample: usize) -> Vec<usize> {
        self.instruments
            .iter()
            .enumerate()
            .filter(|(_, inst)| inst.zones.iter().any(|z| z.target == sample))
            .map(|(i, _)| i)
            .collect()
    }

    /// Indices of the presets that use the given instrument.
    pub fn instrument_users(&self, instrument: usize) -> Vec<usize> {
        self.presets
            .iter()
            .enumerate()
            .filter(|(_, preset)| preset.zones.iter().any(|z| z.target == instrument))
            .map(|(i, _)| i)
            .collect()
    }

    /// What no preset can reach: instruments no preset uses, and samples
    /// that are only used by such instruments or by nothing at all.
    pub fn usage(&self) -> Usage {
        let mut instruments = vec![false; self.instruments.len()];
        for preset in &self.presets {
            for zone in &preset.zones {
                if let Some(used) = instruments.get_mut(zone.target) {
                    *used = true;
                }
            }
        }
        let mut samples = vec![false; self.samples.len()];
        for (instrument, _) in self
            .instruments
            .iter()
            .zip(&instruments)
            .filter(|(_, used)| **used)
        {
            for zone in &instrument.zones {
                if let Some(used) = samples.get_mut(zone.target) {
                    *used = true;
                }
            }
        }
        // Both halves of a stereo pair are in use if either one is.
        for index in 0..samples.len() {
            if samples[index]
                && let Some(link) = self.samples[index].link
                && let Some(used) = samples.get_mut(link)
            {
                *used = true;
            }
        }
        Usage {
            samples,
            instruments,
        }
    }

    /// Remove samples and instruments no preset can reach.
    /// Returns how many `(samples, instruments)` were removed.
    pub fn remove_unused(&mut self) -> (usize, usize) {
        let usage = self.usage();
        let mut removed_instruments = 0;
        for index in (0..usage.instruments.len()).rev() {
            if !usage.instruments[index] {
                self.remove_instrument(index);
                removed_instruments += 1;
            }
        }
        let mut removed_samples = 0;
        for index in (0..usage.samples.len()).rev() {
            if !usage.samples[index] {
                self.remove_sample(index);
                removed_samples += 1;
            }
        }
        (removed_samples, removed_instruments)
    }

    /// For every preset, another preset with the same bank and program (if
    /// there is one). Players can only reach one of them.
    pub fn preset_clashes(&self) -> Vec<Option<usize>> {
        let mut first: std::collections::HashMap<(u16, u16), (usize, usize)> =
            std::collections::HashMap::new();
        for (index, preset) in self.presets.iter().enumerate() {
            let entry = first
                .entry((preset.bank, preset.program))
                .or_insert((index, index));
            if entry.0 != index && entry.1 == entry.0 {
                entry.1 = index;
            }
        }
        self.presets
            .iter()
            .enumerate()
            .map(|(index, preset)| {
                let (a, b) = first[&(preset.bank, preset.program)];
                if a == b {
                    None
                } else if a == index {
                    Some(b)
                } else {
                    Some(a)
                }
            })
            .collect()
    }

    /// The zones that play a sample in an instrument: one for the sample and
    /// one for its stereo partner, panned apart, looping if the samples do.
    pub fn zones_for_sample(&self, sample: usize) -> Vec<Zone> {
        let Some(first) = self.samples.get(sample) else {
            return Vec::new();
        };
        let mut members = vec![sample];
        members.extend(
            first
                .link
                .filter(|link| *link != sample && *link < self.samples.len()),
        );
        members
            .into_iter()
            .map(|member| {
                let sample = &self.samples[member];
                let mut zone = Zone::new(member);
                match sample.kind {
                    SampleKind::Left if sample.link.is_some() => {
                        zone.set(generator::PAN, Some(-500));
                    }
                    SampleKind::Right if sample.link.is_some() => {
                        zone.set(generator::PAN, Some(500));
                    }
                    _ => {}
                }
                if sample.has_loop() {
                    zone.set(generator::SAMPLE_MODES, Some(1));
                }
                zone
            })
            .collect()
    }

    /// Copy a sample of another SoundFont (and its stereo partner) into this
    /// one, unless the very same sample is here already. Returns its index.
    pub fn copy_sample_from(&mut self, other: &Self, index: usize) -> Option<usize> {
        let sample = other.samples.get(index)?;
        let partner = sample
            .link
            .filter(|link| *link != index)
            .and_then(|link| other.samples.get(link));
        // The same sample, wherever its stereo partner is.
        let alike = |a: &Sample, b: &Sample| {
            a.name == b.name
                && a.data == b.data
                && a.sample_rate == b.sample_rate
                && a.loop_start == b.loop_start
                && a.loop_end == b.loop_end
                && a.original_key == b.original_key
                && a.pitch_correction == b.pitch_correction
                && a.kind == b.kind
        };
        let existing = self.samples.iter().enumerate().find(|(_, mine)| {
            alike(mine, sample)
                && match (partner, mine.link.and_then(|link| self.samples.get(link))) {
                    (None, None) => true,
                    (Some(theirs), Some(mine)) => alike(mine, theirs),
                    _ => false,
                }
        });
        if let Some((existing, _)) = existing {
            return Some(existing);
        }
        let new = self.samples.len();
        let mut copy = sample.clone();
        copy.link = partner.map(|_| new + 1);
        if partner.is_none() && copy.kind != SampleKind::Mono {
            copy.kind = SampleKind::Mono;
        }
        self.samples.push(copy);
        if let Some(partner) = partner {
            let mut copy = partner.clone();
            copy.link = Some(new);
            self.samples.push(copy);
        }
        Some(new)
    }

    /// Copy an instrument of another SoundFont with the samples it needs,
    /// unless an identical instrument is here already. Returns its index.
    pub fn copy_instrument_from(&mut self, other: &Self, index: usize) -> Option<usize> {
        let mut instrument = other.instruments.get(index)?.clone();
        let mut zones = Vec::with_capacity(instrument.zones.len());
        for mut zone in std::mem::take(&mut instrument.zones) {
            // Zones pointing nowhere are left behind.
            if let Some(target) = self.copy_sample_from(other, zone.target) {
                zone.target = target;
                zones.push(zone);
            }
        }
        instrument.zones = zones;
        if let Some(existing) = self.instruments.iter().position(|i| *i == instrument) {
            return Some(existing);
        }
        self.instruments.push(instrument);
        Some(self.instruments.len() - 1)
    }

    /// Copy a preset of another SoundFont with everything it needs. It keeps
    /// its bank and program if they are free here. Returns its index.
    pub fn copy_preset_from(&mut self, other: &Self, index: usize) -> Option<usize> {
        let mut preset = other.presets.get(index)?.clone();
        let mut zones = Vec::with_capacity(preset.zones.len());
        for mut zone in std::mem::take(&mut preset.zones) {
            if let Some(target) = self.copy_instrument_from(other, zone.target) {
                zone.target = target;
                zones.push(zone);
            }
        }
        preset.zones = zones;
        if self
            .presets
            .iter()
            .any(|p| p.bank == preset.bank && p.program == preset.program)
        {
            (preset.bank, preset.program) = self.free_preset_slot_from(preset.bank);
        }
        self.presets.push(preset);
        Some(self.presets.len() - 1)
    }

    /// Append everything from `other`, keeping its internal links intact.
    pub fn merge(&mut self, other: Self) {
        let sample_offset = self.samples.len();
        let inst_offset = self.instruments.len();
        for mut sample in other.samples {
            sample.link = sample.link.map(|l| l + sample_offset);
            self.samples.push(sample);
        }
        for mut inst in other.instruments {
            for zone in &mut inst.zones {
                zone.target += sample_offset;
            }
            self.instruments.push(inst);
        }
        for mut preset in other.presets {
            for zone in &mut preset.zones {
                zone.target += inst_offset;
            }
            while self
                .presets
                .iter()
                .any(|p| p.bank == preset.bank && p.program == preset.program)
            {
                if preset.program < 127 {
                    preset.program += 1;
                } else {
                    preset.program = 0;
                    preset.bank += 1;
                }
            }
            self.presets.push(preset);
        }
    }

    /// Fold samples that are exact copies of an earlier one into that one,
    /// which happens when several SFZ files share their sample files.
    /// Returns how many samples were removed.
    pub fn merge_identical_samples(&mut self) -> usize {
        let count = self.samples.len();
        let same = |a: &Sample, b: &Sample| {
            a.name == b.name
                && a.sample_rate == b.sample_rate
                && a.loop_start == b.loop_start
                && a.loop_end == b.loop_end
                && a.original_key == b.original_key
                && a.pitch_correction == b.pitch_correction
                && a.kind == b.kind
                && (a.data == b.data
                    || (a.data.is_decoded()
                        && b.data.is_decoded()
                        && a.data.frames() == b.data.frames()
                        && a.data.pcm() == b.data.pcm()))
        };

        // The earliest sample each one is a copy of, links aside.
        let mut twin: Vec<usize> = (0..count).collect();
        let mut by_name: std::collections::HashMap<&str, Vec<usize>> =
            std::collections::HashMap::new();
        for (index, sample) in self.samples.iter().enumerate() {
            let earlier = by_name.entry(sample.name.as_str()).or_default();
            if let Some(&found) = earlier
                .iter()
                .find(|&&other| same(&self.samples[other], sample))
            {
                twin[index] = found;
            } else {
                earlier.push(index);
            }
        }
        // Stereo halves are only folded together with their other half.
        let target: Vec<usize> = (0..count)
            .map(|index| {
                let other = twin[index];
                let linked_alike = match (self.samples[index].link, self.samples[other].link) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a < count && twin[a] == b,
                    _ => false,
                };
                if linked_alike { other } else { index }
            })
            .collect();

        let mut new_index = vec![0usize; count];
        let mut kept = 0usize;
        for index in 0..count {
            if target[index] == index {
                new_index[index] = kept;
                kept += 1;
            }
        }
        for index in 0..count {
            if target[index] != index {
                new_index[index] = new_index[target[index]];
            }
        }
        if kept == count {
            return 0;
        }

        let mut index = 0;
        self.samples.retain(|_| {
            index += 1;
            target[index - 1] == index - 1
        });
        for sample in &mut self.samples {
            sample.link = sample.link.and_then(|link| new_index.get(link).copied());
        }
        for instrument in &mut self.instruments {
            for zone in &mut instrument.zones {
                if let Some(&mapped) = new_index.get(zone.target) {
                    zone.target = mapped;
                }
            }
        }
        count - kept
    }

    /// The first free `(bank, program)` slot.
    pub fn free_preset_slot(&self) -> (u16, u16) {
        self.free_preset_slot_from(0)
    }

    /// The first free `(bank, program)` slot in `bank` or, failing that, in
    /// the melodic banks.
    pub fn free_preset_slot_from(&self, bank: u16) -> (u16, u16) {
        for bank in std::iter::once(bank).chain(0..=127) {
            for program in 0..=127 {
                if !self
                    .presets
                    .iter()
                    .any(|p| p.bank == bank && p.program == program)
                {
                    return (bank, program);
                }
            }
        }
        (0, 0)
    }
}

fn remove_target(zones: &mut Vec<Zone>, index: usize) {
    zones.retain(|z| z.target != index);
    for zone in zones {
        if zone.target > index {
            zone.target -= 1;
        }
    }
}

/// `"C4"` for 60, etc.
pub fn note_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!(
        "{}{}",
        NAMES[usize::from(key % 12)],
        i32::from(key / 12) - 1
    )
}

/// Parse `"c#4"`, `"Db3"` or `"60"` into a MIDI key number.
pub fn parse_note(text: &str) -> Option<u8> {
    let text = text.trim();
    if let Ok(n) = text.parse::<i32>() {
        return u8::try_from(n).ok().filter(|n| *n <= 127);
    }
    let lower = text.to_ascii_lowercase();
    let mut chars = lower.chars();
    let base = match chars.next()? {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let (accidental, rest) = if let Some(r) = rest.strip_prefix('#') {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest)
    };
    let octave: i32 = rest.parse().ok()?;
    let key = (octave + 1) * 12 + base + accidental;
    u8::try_from(key).ok().filter(|n| *n <= 127)
}

/// Trim a string for the 20 byte name fields of SF2.
pub fn clean_name(name: &str) -> String {
    name.trim().chars().take(20).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str) -> Sample {
        Sample::new(name, SampleData::from_i16(vec![0; 16]), 44100)
    }

    /// Two presets on one instrument, a stereo pair, and things nobody uses.
    fn font() -> SoundFont {
        let mut left = sample("pair L");
        left.kind = SampleKind::Left;
        left.link = Some(1);
        let mut right = sample("pair R");
        right.kind = SampleKind::Right;
        right.link = Some(0);
        let instrument = |name: &str, targets: &[usize]| Instrument {
            name: name.to_owned(),
            zones: targets.iter().map(|t| Zone::new(*t)).collect(),
            ..Instrument::default()
        };
        let preset = |name: &str, program: u16, target: usize| Preset {
            name: name.to_owned(),
            program,
            zones: vec![Zone::new(target)],
            ..Preset::default()
        };
        SoundFont {
            samples: vec![
                left,
                right,
                sample("mono"),
                sample("orphan"),
                sample("spare"),
            ],
            instruments: vec![instrument("used", &[0, 2]), instrument("unused", &[3])],
            presets: vec![preset("one", 0, 0), preset("two", 5, 0)],
            ..SoundFont::default()
        }
    }

    #[test]
    fn usage_follows_presets_down_to_samples() {
        let mut font = font();
        let usage = font.usage();
        assert_eq!(usage.instruments, [true, false]);
        // The right half is only used through its link; "orphan" is only
        // used by an instrument that is itself unused.
        assert_eq!(usage.samples, [true, true, true, false, false]);
        assert_eq!((usage.unused_samples(), usage.unused_instruments()), (2, 1));
        assert_eq!(font.remove_unused(), (2, 1));
        assert_eq!(font.samples.len(), 3);
        assert_eq!(font.instruments.len(), 1);
        assert_eq!(font.usage().unused_samples(), 0);
    }

    #[test]
    fn presets_sharing_a_slot_are_found() {
        let mut font = font();
        assert_eq!(font.preset_clashes(), [None, None]);
        font.presets[1].program = 0;
        assert_eq!(font.preset_clashes(), [Some(1), Some(0)]);
        font.presets[1].bank = 128;
        assert_eq!(font.preset_clashes(), [None, None]);
    }

    #[test]
    fn copying_between_fonts_brings_what_is_needed_once() {
        let source = font();
        let mut target = SoundFont::default();
        assert_eq!(target.copy_preset_from(&source, 0), Some(0));
        assert_eq!(target.instruments.len(), 1);
        // The stereo pair stays a pair, the unused samples stay behind.
        assert_eq!(target.samples.len(), 3);
        let left = target.samples.iter().position(|s| s.name == "pair L");
        let right = target.samples.iter().position(|s| s.name == "pair R");
        assert_eq!(target.samples[left.expect("copied")].link, right);
        assert_eq!(target.samples[right.expect("copied")].link, left);

        // A second preset on the same instrument reuses all of it.
        assert_eq!(target.copy_preset_from(&source, 1), Some(1));
        assert_eq!((target.instruments.len(), target.samples.len()), (1, 3));
        // The same preset again gets a free slot.
        assert_eq!(target.copy_preset_from(&source, 0), Some(2));
        assert_eq!((target.presets[2].bank, target.presets[2].program), (0, 1));
        assert_eq!(target.preset_clashes(), [None, None, None]);

        // Copying one half of a pair copies the pair, once.
        let mut other = SoundFont::default();
        assert_eq!(other.copy_sample_from(&source, 1), Some(0));
        assert_eq!(other.samples.len(), 2);
        assert_eq!(other.copy_sample_from(&source, 0), Some(1));
        assert_eq!(other.samples.len(), 2);
        assert_eq!(other.copy_sample_from(&source, 99), None);
    }

    #[test]
    fn zones_for_a_stereo_sample_are_panned_apart() {
        let font = font();
        let zones = font.zones_for_sample(1);
        assert_eq!(zones.len(), 2);
        assert_eq!(
            (zones[0].target, zones[0].get(generator::PAN)),
            (1, Some(500))
        );
        assert_eq!(
            (zones[1].target, zones[1].get(generator::PAN)),
            (0, Some(-500))
        );
        assert_eq!(font.zones_for_sample(2).len(), 1);
        assert_eq!(font.zones_for_sample(2)[0].get(generator::PAN), None);
    }

    #[test]
    fn every_generator_is_explained() {
        for def in generator::DEFS {
            assert!(
                !generator::help(def.id).is_empty(),
                "{} has no help",
                def.name
            );
        }
    }
}
