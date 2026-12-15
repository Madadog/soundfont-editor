//! A small synthesized SoundFont to play around with, so that the editor
//! is not empty for someone who has no SoundFont at hand.

use std::f64::consts::TAU;

use crate::model::{
    Info, Instrument, Preset, Sample, SampleData, SampleKind, SoundFont, Zone, generator as g,
};

const RATE: u32 = 32000;

fn frequency(key: u8) -> f64 {
    440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0)
}

/// A looping sample of whole periods of `wave`, which maps a phase from 0 to
/// 1 to a level from -1 to 1.
fn looped(name: &str, key: u8, wave: impl Fn(f64) -> f64) -> Sample {
    let period = f64::from(RATE) / frequency(key);
    // Enough whole periods for about a fifth of a second.
    let periods = (f64::from(RATE) * 0.2 / period).round().max(1.0);
    let frames = (period * periods).round() as usize;
    // The pitch that many frames actually give, and what to correct by.
    let actual = periods * f64::from(RATE) / frames as f64;
    let cents = 1200.0 * (frequency(key) / actual).log2();

    let data = (0..frames)
        .map(|i| {
            let phase = (i as f64 * periods / frames as f64).fract();
            (wave(phase) * 22000.0) as i16
        })
        .collect();
    let mut sample = Sample::new(name, SampleData::from_i16(data), RATE);
    sample.original_key = key;
    sample.pitch_correction = cents.round().clamp(-99.0, 99.0) as i8;
    sample.loop_start = 0;
    sample.loop_end = frames as u32;
    sample
}

fn keys_wave(phase: f64) -> f64 {
    let x = phase * TAU;
    (x.sin() + 0.5 * (2.0 * x).sin() + 0.25 * (3.0 * x).sin() + 0.12 * (4.0 * x).sin()) / 1.6
}

fn saw_wave(phase: f64) -> f64 {
    // Band limited, so it does not alias.
    let x = phase * TAU;
    (1..=24)
        .map(|n| (f64::from(n) * x).sin() / f64::from(n))
        .sum::<f64>()
        * 0.55
}

fn square_wave(phase: f64) -> f64 {
    let x = phase * TAU;
    (0..12)
        .map(|n| {
            let harmonic = f64::from(2 * n + 1);
            (harmonic * x).sin() / harmonic
        })
        .sum::<f64>()
        * 0.9
}

/// A decaying burst of noise.
fn noise(name: &str, seconds: f64, brightness: f64) -> Sample {
    let frames = (f64::from(RATE) * seconds) as usize;
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut smoothed = 0.0;
    let data = (0..frames)
        .map(|i| {
            // xorshift
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let white = (state >> 40) as f64 / f64::from(1u32 << 23) - 1.0;
            smoothed += (white - smoothed) * brightness;
            let fade = (1.0 - i as f64 / frames as f64).powi(3);
            (smoothed * fade * 26000.0) as i16
        })
        .collect();
    Sample::new(name, SampleData::from_i16(data), RATE)
}

/// A falling sine: a simple kick drum.
fn kick() -> Sample {
    let frames = (f64::from(RATE) * 0.35) as usize;
    let mut phase = 0.0f64;
    let data = (0..frames)
        .map(|i| {
            let t = i as f64 / f64::from(RATE);
            phase += (45.0 + 140.0 * (-t * 28.0).exp()) / f64::from(RATE);
            ((phase * TAU).sin() * (-t * 9.0).exp() * 30000.0) as i16
        })
        .collect();
    Sample::new("Kick", SampleData::from_i16(data), RATE)
}

/// One looping instrument sampled every octave.
fn melodic(
    font: &mut SoundFont,
    name: &str,
    wave: fn(f64) -> f64,
    keys: &[u8],
    setup: impl Fn(&mut Zone),
) -> usize {
    let mut instrument = Instrument {
        name: name.to_owned(),
        ..Instrument::default()
    };
    instrument.global.set(g::SAMPLE_MODES, Some(1));
    setup(&mut instrument.global);
    for (i, key) in keys.iter().enumerate() {
        let sample_name = format!("{name} {}", crate::model::note_name(*key));
        font.samples.push(looped(&sample_name, *key, wave));
        let mut zone = Zone::new(font.samples.len() - 1);
        let low = if i == 0 {
            0
        } else {
            (keys[i - 1] + key) / 2 + 1
        };
        let high = keys.get(i + 1).map_or(127, |next| (key + next) / 2);
        zone.key_range = Some((low, high));
        instrument.zones.push(zone);
    }
    font.instruments.push(instrument);
    font.instruments.len() - 1
}

fn preset(font: &mut SoundFont, name: &str, bank: u16, program: u16, instruments: &[usize]) {
    font.presets.push(Preset {
        name: name.to_owned(),
        bank,
        program,
        zones: instruments.iter().map(|i| Zone::new(*i)).collect(),
        ..Preset::default()
    });
}

/// Build the demo SoundFont.
pub fn font() -> SoundFont {
    let mut font = SoundFont {
        info: Info {
            name: "Demo".to_owned(),
            comment: "Synthesized by SoundFont Editor. Do with it as you please.".to_owned(),
            software: "SoundFont Editor".to_owned(),
            ..Info::default()
        },
        ..SoundFont::default()
    };

    let keys = melodic(
        &mut font,
        "Soft Keys",
        keys_wave,
        &[36, 48, 60, 72, 84],
        |zone| {
            zone.set(g::DECAY_VOL_ENV, Some(2400));
            zone.set(g::SUSTAIN_VOL_ENV, Some(400));
            zone.set(g::RELEASE_VOL_ENV, Some(-1800));
        },
    );
    let lead = melodic(&mut font, "Saw Lead", saw_wave, &[48, 60, 72], |zone| {
        zone.set(g::ATTACK_VOL_ENV, Some(-5000));
        zone.set(g::RELEASE_VOL_ENV, Some(-3000));
        zone.set(g::INITIAL_FILTER_FC, Some(10500));
        zone.set(g::VIB_LFO_TO_PITCH, Some(12));
        zone.set(g::DELAY_VIB_LFO, Some(-1500));
    });
    let bass = melodic(
        &mut font,
        "Square Bass",
        square_wave,
        &[28, 40, 52],
        |zone| {
            zone.set(g::DECAY_VOL_ENV, Some(600));
            zone.set(g::SUSTAIN_VOL_ENV, Some(120));
            zone.set(g::RELEASE_VOL_ENV, Some(-4000));
            zone.set(g::INITIAL_FILTER_FC, Some(8400));
            zone.set(g::INITIAL_FILTER_Q, Some(60));
        },
    );
    // A wide pad: the keys sample twice, detuned and panned apart.
    let pad = {
        let source = font.instruments[keys].clone();
        let mut instrument = Instrument {
            name: "Wide Pad".to_owned(),
            ..Instrument::default()
        };
        instrument.global.set(g::SAMPLE_MODES, Some(1));
        instrument.global.set(g::ATTACK_VOL_ENV, Some(-1200));
        instrument.global.set(g::RELEASE_VOL_ENV, Some(0));
        for (pan, tune) in [(-400, -7), (400, 7)] {
            for zone in &source.zones {
                let mut zone = zone.clone();
                zone.set(g::PAN, Some(pan));
                zone.set(g::FINE_TUNE, Some(tune));
                instrument.zones.push(zone);
            }
        }
        font.instruments.push(instrument);
        font.instruments.len() - 1
    };

    // A little drum kit, one sample per key.
    let drums = {
        let mut instrument = Instrument {
            name: "Drum Kit".to_owned(),
            ..Instrument::default()
        };
        let hits = [
            (36u8, kick(), 0i16),
            (38, noise("Snare", 0.25, 0.45), 0),
            (42, noise("Closed Hat", 0.06, 0.95), 1),
            (46, noise("Open Hat", 0.4, 0.95), 1),
        ];
        for (key, mut sample, class) in hits {
            sample.original_key = key;
            font.samples.push(sample);
            let mut zone = Zone::new(font.samples.len() - 1);
            zone.key_range = Some((key, key));
            // Let every hit ring out, whatever the key does.
            zone.set(g::RELEASE_VOL_ENV, Some(1200));
            if class != 0 {
                // The closed hat cuts off the open one.
                zone.set(g::EXCLUSIVE_CLASS, Some(class));
            }
            instrument.zones.push(zone);
        }
        font.instruments.push(instrument);
        font.instruments.len() - 1
    };

    preset(&mut font, "Soft Keys", 0, 4, &[keys]);
    preset(&mut font, "Square Bass", 0, 38, &[bass]);
    preset(&mut font, "Saw Lead", 0, 81, &[lead]);
    preset(&mut font, "Wide Pad", 0, 89, &[pad]);
    preset(&mut font, "Keys and Pad", 0, 90, &[keys, pad]);
    preset(&mut font, "Drum Kit", 128, 0, &[drums]);

    debug_assert!(font.samples.iter().all(|s| s.kind == SampleKind::Mono));
    font
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sf2::{self, Format};
    use crate::synth::{self, Target};

    #[test]
    fn demo_font_is_sound() {
        let font = font();
        assert_eq!(font.presets.len(), 6);
        // Every key of every melodic preset plays something.
        for preset in 0..5 {
            for key in [0, 30, 60, 90, 127] {
                let voices = synth::voices_for_note(&font, Target::Preset(preset), key, 100);
                assert!(!voices.is_empty(), "preset {preset}, key {key}");
            }
        }
        // The looped samples are in tune to within a cent.
        for sample in font.samples.iter().filter(|s| s.has_loop()) {
            let periods = (f64::from(sample.loop_end) * frequency(sample.original_key)
                / f64::from(RATE))
            .round();
            let actual = periods * f64::from(RATE) / f64::from(sample.loop_end);
            let cents = 1200.0 * (actual / frequency(sample.original_key)).log2()
                + f64::from(sample.pitch_correction);
            assert!(
                cents.abs() < 1.0,
                "{} is off by {cents:.2} cents",
                sample.name
            );
        }
        // And it survives being saved in both formats.
        for format in [Format::Sf2, Format::Sf3 { quality: 0.4 }] {
            let bytes = sf2::write(&font, format).expect("writes");
            let (read_back, warnings) = sf2::read(&bytes).expect("reads");
            assert!(warnings.is_empty());
            assert_eq!(read_back.presets, font.presets);
            assert_eq!(read_back.instruments, font.instruments);
        }
    }
}
