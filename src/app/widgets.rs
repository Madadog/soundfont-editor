//! Small widgets shared by the editors.

use egui::{DragValue, Response, Ui};

use crate::model::generator::{self as g, Def, Unit};
use crate::model::{Zone, note_name, parse_note};
use crate::resolve::{cents_to_hz, hz_to_cents, seconds_to_timecents, timecents_to_seconds};

/// Whether generator values are absolute (instruments) or offsets added to
/// the instrument's values (presets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Instrument,
    Preset,
}

fn leading_number(text: &str) -> Option<f64> {
    let text = text.trim().trim_start_matches(['×', 'x', '+']);
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | ',')))
        .unwrap_or(text.len());
    text[..end].replace(',', ".").parse().ok()
}

fn format_seconds(seconds: f64) -> String {
    if seconds <= 0.0 {
        "0 s".to_owned()
    } else if seconds < 0.1 {
        format!("{:.1} ms", seconds * 1000.0)
    } else if seconds < 10.0 {
        format!("{seconds:.2} s")
    } else {
        format!("{seconds:.1} s")
    }
}

/// How a generator value reads to a human.
pub fn format_value(def: &Def, level: Level, value: i16) -> String {
    let v = i32::from(value);
    let relative = level == Level::Preset && !def.instrument_only;
    match (def.id, def.unit) {
        (g::OVERRIDING_ROOT_KEY, _) if v < 0 => "sample's".to_owned(),
        (g::KEYNUM | g::VELOCITY, _) if v < 0 => "off".to_owned(),
        (g::OVERRIDING_ROOT_KEY | g::KEYNUM, _) => format!("{} ({v})", note_name(v as u8)),
        (g::SAMPLE_MODES, _) => match v {
            1 => "Loop".to_owned(),
            3 => "Loop, then release".to_owned(),
            _ => "No loop".to_owned(),
        },
        (g::SCALE_TUNING, _) => format!("{v} %"),
        (_, Unit::Plain) => v.to_string(),
        (_, Unit::Semitones) => format!("{v} st"),
        (_, Unit::Cents) => format!("{v} ct"),
        (_, Unit::Timecents | Unit::Frequency) if relative => {
            let factor = 2f64.powf(f64::from(v) / 1200.0);
            if factor >= 100.0 {
                format!("×{factor:.0}")
            } else if factor >= 0.1 {
                format!("×{factor:.2}")
            } else {
                format!("×{factor:.5}")
            }
        }
        (_, Unit::Timecents) => format_seconds(timecents_to_seconds(v)),
        (_, Unit::Frequency) => {
            let hz = cents_to_hz(v);
            if hz < 1.0 {
                format!("{hz:.4} Hz")
            } else if hz < 100.0 {
                format!("{hz:.2} Hz")
            } else {
                format!("{hz:.0} Hz")
            }
        }
        (_, Unit::Centibels) => format!("{:.1} dB", f64::from(v) / 10.0),
        (_, Unit::Permille) => format!("{:.1} %", f64::from(v) / 10.0),
    }
}

/// The inverse of [`format_value`], for typed-in values.
pub fn parse_value(def: &Def, level: Level, text: &str) -> Option<f64> {
    let relative = level == Level::Preset && !def.instrument_only;
    let lower = text.trim().to_ascii_lowercase();
    match (def.id, def.unit) {
        (g::OVERRIDING_ROOT_KEY | g::KEYNUM, _) => {
            let token = lower.split_whitespace().next()?;
            parse_note(token).map(f64::from).or(Some(-1.0))
        }
        (g::VELOCITY, _) => leading_number(&lower).or(Some(-1.0)),
        (_, Unit::Timecents | Unit::Frequency) if relative => {
            let factor = leading_number(&lower)?;
            (factor > 0.0).then(|| 1200.0 * factor.log2())
        }
        (_, Unit::Timecents) => {
            let number = leading_number(&lower)?;
            let seconds = if lower.ends_with("ms") {
                number / 1000.0
            } else {
                number
            };
            Some(f64::from(seconds_to_timecents(seconds)))
        }
        (_, Unit::Frequency) => Some(f64::from(hz_to_cents(leading_number(&lower)?))),
        (_, Unit::Centibels | Unit::Permille) => Some(leading_number(&lower)? * 10.0),
        _ => leading_number(&lower),
    }
}

/// The range a generator can take at the given level.
pub fn value_range(def: &Def, level: Level) -> (i16, i16) {
    if level == Level::Preset && !def.instrument_only {
        let span = (i32::from(def.max) - i32::from(def.min)).min(i32::from(i16::MAX)) as i16;
        // Times and frequencies are scaled: ten octaves either way is plenty.
        let span = match def.unit {
            Unit::Timecents | Unit::Frequency => span.min(12000),
            _ => span,
        };
        (-span, span)
    } else {
        (def.min, def.max)
    }
}

/// What a generator does, for a tooltip.
pub fn help(def: &Def, level: Level) -> String {
    let mut text = g::help(def.id).to_owned();
    if level == Level::Preset && !def.instrument_only {
        text.push_str(match def.unit {
            Unit::Timecents | Unit::Frequency => {
                "\n\nIn a preset this multiplies what the instrument says: ×2 doubles it, \
                 ×0.5 halves it."
            }
            _ => "\n\nIn a preset this is added to what the instrument says.",
        });
    }
    text
}

fn drag_speed(def: &Def) -> f64 {
    match def.unit {
        Unit::Timecents | Unit::Frequency => 12.0,
        Unit::Centibels | Unit::Permille => 2.0,
        Unit::Cents if def.max > 1000 => 5.0,
        _ => 0.25,
    }
}

/// An editable generator value. `inherited` is the value in effect when the
/// zone does not set the generator itself; such values are drawn dimmed.
/// Right click to reset.
pub fn gen_cell(
    ui: &mut Ui,
    zone: &mut Zone,
    inherited: Option<i16>,
    def: &'static Def,
    level: Level,
    width: f32,
) -> Response {
    let own = zone.get(def.id);
    let fallback = inherited.unwrap_or(match level {
        Level::Instrument => def.default,
        Level::Preset => 0,
    });
    let mut value = own.unwrap_or(fallback);
    let (min, max) = value_range(def, level);
    let height = ui.spacing().interact_size.y;

    let response = ui
        .scope(|ui| {
            if own.is_none() {
                ui.visuals_mut().override_text_color = Some(ui.visuals().weak_text_color());
            }
            if def.id == g::SAMPLE_MODES {
                let mut changed = false;
                let response = egui::ComboBox::from_id_salt(("loop_mode", ui.next_auto_id()))
                    .width(width - 8.0)
                    .selected_text(format_value(def, level, value))
                    .show_ui(ui, |ui| {
                        for mode in [0, 1, 3] {
                            changed |= ui
                                .selectable_value(&mut value, mode, format_value(def, level, mode))
                                .changed();
                        }
                    })
                    .response;
                if changed {
                    zone.set(def.id, Some(value));
                }
                response
            } else {
                let response = ui.add_sized(
                    [width, height],
                    DragValue::new(&mut value)
                        .range(min..=max)
                        .speed(drag_speed(def))
                        .custom_formatter(|v, _| format_value(def, level, v as i16))
                        .custom_parser(|text| parse_value(def, level, text)),
                );
                if response.changed() {
                    zone.set(def.id, Some(value));
                }
                response
            }
        })
        .inner;

    response.context_menu(|ui| {
        if ui
            .add_enabled(own.is_some(), egui::Button::new("Reset"))
            .clicked()
        {
            zone.set(def.id, None);
            ui.close();
        }
    });
    response
}

/// A MIDI key shown as a note name.
pub fn key_drag(ui: &mut Ui, key: &mut u8, width: f32) -> Response {
    let height = ui.spacing().interact_size.y;
    ui.add_sized(
        [width, height],
        DragValue::new(key)
            .range(0..=127)
            .speed(0.25)
            .custom_formatter(|v, _| note_name(v as u8))
            .custom_parser(|text| parse_note(text).map(f64::from)),
    )
}

/// An optional `(low, high)` range. Unset ranges are drawn dimmed and mean
/// "everything". Returns whether it changed.
pub fn range_cell(ui: &mut Ui, range: &mut Option<(u8, u8)>, keys: bool, width: f32) -> bool {
    let (mut lo, mut hi) = range.unwrap_or((0, 127));
    let mut changed = false;
    let response = ui
        .scope(|ui| {
            if range.is_none() {
                ui.visuals_mut().override_text_color = Some(ui.visuals().weak_text_color());
            }
            ui.spacing_mut().item_spacing.x = 2.0;
            let each = (width - 2.0) / 2.0;
            let height = ui.spacing().interact_size.y;
            let cell = |ui: &mut Ui, value: &mut u8| {
                if keys {
                    key_drag(ui, value, each)
                } else {
                    ui.add_sized(
                        [each, height],
                        DragValue::new(value).range(0..=127).speed(0.25),
                    )
                }
            };
            let low = cell(ui, &mut lo);
            let high = cell(ui, &mut hi);
            if low.changed() {
                hi = hi.max(lo);
                changed = true;
            }
            if high.changed() {
                lo = lo.min(hi);
                changed = true;
            }
            low.union(high)
        })
        .inner;
    if changed {
        *range = Some((lo, hi));
    }
    response.context_menu(|ui| {
        if ui
            .add_enabled(range.is_some(), egui::Button::new("Reset"))
            .clicked()
        {
            *range = None;
            changed = true;
            ui.close();
        }
    });
    changed
}

/// A button that opens a searchable list to pick one of `count` named things.
/// Returns true if another one was picked.
pub fn picker(
    ui: &mut Ui,
    id: egui::Id,
    current: &mut usize,
    count: usize,
    name: &dyn Fn(usize) -> String,
    width: f32,
) -> bool {
    let height = ui.spacing().interact_size.y;
    let label = if *current < count {
        name(*current)
    } else {
        "(missing)".to_owned()
    };
    let button = ui.add_sized([width, height], egui::Button::new(label).truncate());
    let mut picked = false;
    egui::Popup::menu(&button)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(260.0);
            let mut search: String = ui.data_mut(|d| d.get_temp(id).unwrap_or_default());
            let edit = ui.add(
                egui::TextEdit::singleline(&mut search)
                    .hint_text("Search…")
                    .desired_width(f32::INFINITY),
            );
            if !edit.has_focus() && search.is_empty() {
                edit.request_focus();
            }
            let needle = search.to_lowercase();
            let matches: Vec<usize> = (0..count)
                .filter(|i| needle.is_empty() || name(*i).to_lowercase().contains(&needle))
                .collect();
            let row_height = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .auto_shrink([false, true])
                .show_rows(ui, row_height, matches.len(), |ui, rows| {
                    ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                        for index in &matches[rows] {
                            let button = egui::Button::selectable(*index == *current, name(*index))
                                .truncate();
                            if ui.add(button).clicked() {
                                *current = *index;
                                picked = true;
                            }
                        }
                    });
                });
            ui.data_mut(|d| d.insert_temp(id, search));
            if picked {
                ui.data_mut(|d| d.remove::<String>(id));
                ui.close();
            }
        });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_formatting() {
        for def in g::DEFS {
            for level in [Level::Instrument, Level::Preset] {
                let (min, max) = value_range(def, level);
                for value in [min, max, def.default, 0, 100, -1200, 1200, 3] {
                    let value = value.clamp(min, max);
                    if def.id == g::SAMPLE_MODES {
                        continue;
                    }
                    let text = format_value(def, level, value);
                    let parsed = parse_value(def, level, &text)
                        .unwrap_or_else(|| panic!("{}: cannot parse {text:?}", def.name));
                    // Seconds and Hertz are shown rounded, so allow for that.
                    let tolerance = match def.unit {
                        Unit::Timecents | Unit::Frequency => 40.0,
                        _ => 0.5,
                    };
                    assert!(
                        (parsed - f64::from(value)).abs() <= tolerance,
                        "{}: {value} became {text:?} became {parsed}",
                        def.name
                    );
                }
            }
        }
    }
}
