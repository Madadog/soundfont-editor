//! Flattening presets and instruments into playable regions, with all the
//! generator inheritance rules of SF2 applied.

use crate::model::{SoundFont, Zone, generator};

/// One sample as it sounds within an instrument, or within a preset.
#[derive(Clone, Copy)]
pub struct Region<'a> {
    pub sample: usize,
    pub key_range: (u8, u8),
    pub vel_range: (u8, u8),
    zone: &'a Zone,
    global: &'a Zone,
    /// The preset zone and preset global zone, when resolved through a preset.
    preset: Option<(&'a Zone, &'a Zone)>,
}

impl Region<'_> {
    /// The effective value of a generator: the instrument level value (zone,
    /// else global zone, else default) plus the preset level offset.
    pub fn value(&self, id: u16) -> i32 {
        let def = generator::find(id);
        let base = self
            .zone
            .get(id)
            .or_else(|| self.global.get(id))
            .map_or_else(|| i32::from(generator::default_value(id)), i32::from);
        let offset = match self.preset {
            Some((zone, global)) if !def.is_some_and(|d| d.instrument_only) => zone
                .get(id)
                .or_else(|| global.get(id))
                .map_or(0, i32::from),
            _ => 0,
        };
        let value = base + offset;
        match def {
            Some(def) => value.clamp(i32::from(def.min), i32::from(def.max)),
            None => value,
        }
    }

    /// An address offset in frames, combining the fine and coarse generators.
    pub fn offset(&self, fine: u16, coarse: u16) -> i64 {
        i64::from(self.value(fine)) + i64::from(self.value(coarse)) * 32768
    }

    pub fn contains(&self, key: u8, vel: u8) -> bool {
        (self.key_range.0..=self.key_range.1).contains(&key)
            && (self.vel_range.0..=self.vel_range.1).contains(&vel)
    }
}

fn range(zone: &Zone, global: &Zone) -> ((u8, u8), (u8, u8)) {
    (
        zone.key_range.or(global.key_range).unwrap_or((0, 127)),
        zone.vel_range.or(global.vel_range).unwrap_or((0, 127)),
    )
}

fn intersect(a: (u8, u8), b: (u8, u8)) -> Option<(u8, u8)> {
    let lo = a.0.max(b.0);
    let hi = a.1.min(b.1);
    (lo <= hi).then_some((lo, hi))
}

/// The regions of an instrument on its own.
pub fn instrument_regions(font: &SoundFont, instrument: usize) -> Vec<Region<'_>> {
    let Some(inst) = font.instruments.get(instrument) else {
        return Vec::new();
    };
    inst.zones
        .iter()
        .filter(|zone| zone.target < font.samples.len())
        .map(|zone| {
            let (key_range, vel_range) = range(zone, &inst.global);
            Region {
                sample: zone.target,
                key_range,
                vel_range,
                zone,
                global: &inst.global,
                preset: None,
            }
        })
        .collect()
}

/// The regions of a preset: every instrument region of every preset zone,
/// limited to the key and velocity range of the preset zone.
pub fn preset_regions(font: &SoundFont, preset: usize) -> Vec<Region<'_>> {
    let Some(preset) = font.presets.get(preset) else {
        return Vec::new();
    };
    let mut regions = Vec::new();
    for pzone in &preset.zones {
        let (pkeys, pvels) = range(pzone, &preset.global);
        for mut region in instrument_regions(font, pzone.target) {
            let (Some(keys), Some(vels)) = (
                intersect(region.key_range, pkeys),
                intersect(region.vel_range, pvels),
            ) else {
                continue;
            };
            region.key_range = keys;
            region.vel_range = vels;
            region.preset = Some((pzone, &preset.global));
            regions.push(region);
        }
    }
    regions
}

/// `2^(timecents / 1200)` seconds, with the "instant" minimum mapped to zero.
pub fn timecents_to_seconds(timecents: i32) -> f64 {
    if timecents <= -12000 {
        0.0
    } else {
        2f64.powf(f64::from(timecents) / 1200.0)
    }
}

pub fn seconds_to_timecents(seconds: f64) -> i32 {
    if seconds <= 0.001 {
        -12000
    } else {
        (1200.0 * seconds.log2()).round() as i32
    }
}

/// Absolute cents to Hertz.
pub fn cents_to_hz(cents: i32) -> f64 {
    8.176 * 2f64.powf(f64::from(cents) / 1200.0)
}

pub fn hz_to_cents(hz: f64) -> i32 {
    (1200.0 * (hz.max(0.001) / 8.176).log2()).round() as i32
}

/// SoundFont synthesizers traditionally apply only 40% of the stated
/// attenuation (in decibels), following the original hardware. So one
/// centibel of `initialAttenuation` is 0.04 dB.
pub const ATTENUATION_DB_PER_CB: f64 = 0.04;
