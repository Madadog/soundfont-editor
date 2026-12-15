//! The editors in the middle: SoundFont info, sample, instrument and preset.

use egui::{
    Align, Button, Color32, Label, Layout, RichText, ScrollArea, Sense, Stroke, Ui, pos2, vec2,
};

use super::widgets::{self, Level};
use super::{Action, App, LoadMode, Selection};
use crate::model::generator::{self as g};
use crate::model::{Sample, SampleKind, SoundFont, Zone, note_name};

/// Column widths of the zone table.
const W_INDEX: f32 = 30.0;
const W_KEYS: f32 = 92.0;
const W_VELS: f32 = 76.0;
const W_DELETE: f32 = 24.0;

/// The generator columns of the zone table: `(generator, heading, width)`.
const INSTRUMENT_COLUMNS: &[(u16, &str, f32)] = &[
    (g::OVERRIDING_ROOT_KEY, "Root key", 78.0),
    (g::COARSE_TUNE, "Semitones", 62.0),
    (g::FINE_TUNE, "Cents", 56.0),
    (g::INITIAL_ATTENUATION, "Attenuation", 74.0),
    (g::PAN, "Pan", 64.0),
    (g::SAMPLE_MODES, "Loop", 138.0),
];
const PRESET_COLUMNS: &[(u16, &str, f32)] = &[
    (g::COARSE_TUNE, "Semitones", 62.0),
    (g::FINE_TUNE, "Cents", 56.0),
    (g::INITIAL_ATTENUATION, "Attenuation", 74.0),
    (g::PAN, "Pan", 64.0),
];

/// A zone as drawn on the key map.
struct MapZone {
    index: usize,
    keys: (u8, u8),
    vels: (u8, u8),
    root: Option<u8>,
}

impl App {
    pub(super) fn editor(&mut self, ui: &mut Ui) {
        match self.selection {
            Selection::Info => self.info_editor(ui),
            Selection::Sample(index) => self.sample_editor(ui, index),
            Selection::Instrument(index) => self.zone_editor(ui, Level::Instrument, index),
            Selection::Preset(index) => self.zone_editor(ui, Level::Preset, index),
        }
    }

    // ------------------------------------------------------------------------
    // Info

    fn info_editor(&mut self, ui: &mut Ui) {
        if self.font.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.22);
                ui.heading(RichText::new(super::APP_NAME).size(28.0));
                ui.add_space(4.0);
                ui.label("A dirt simple editor for SF2, SF3 and SFZ instruments.");
                ui.add_space(16.0);
                if ui
                    .add(
                        Button::new(RichText::new("Open a SoundFont…").size(16.0))
                            .min_size(vec2(220.0, 36.0)),
                    )
                    .clicked()
                {
                    self.actions.push(Action::PickFiles(LoadMode::Open));
                }
                ui.add_space(4.0);
                if ui
                    .add(Button::new("Try the demo SoundFont").min_size(vec2(220.0, 28.0)))
                    .clicked()
                {
                    self.actions.push(Action::OpenDemo);
                }
                ui.add_space(8.0);
                ui.weak("…or drop files anywhere in this window:");
                ui.weak(".sf2 · .sf3 · .sfz with its samples · .zip · .wav · .flac · .ogg");
                ui.add_space(8.0);
                ui.weak("Starting from scratch? Drop some audio files to get samples.");
            });
            return;
        }

        ui.heading("SoundFont");
        ui.add_space(4.0);
        let info = &mut self.font.info;
        egui::Grid::new("info_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                let row = |ui: &mut Ui, label: &str, text: &mut String| {
                    ui.label(label);
                    ui.add(egui::TextEdit::singleline(text).desired_width(360.0));
                    ui.end_row();
                };
                row(ui, "Name", &mut info.name);
                row(ui, "Author", &mut info.engineers);
                row(ui, "Copyright", &mut info.copyright);
                row(ui, "Product", &mut info.product);
                row(ui, "Date", &mut info.creation_date);
                row(ui, "Made with", &mut info.software);
                ui.label("Comment");
                ui.add(
                    egui::TextEdit::multiline(&mut info.comment)
                        .desired_width(360.0)
                        .desired_rows(5),
                );
                ui.end_row();
            });

        ui.add_space(12.0);
        let compressed = self
            .font
            .samples
            .iter()
            .filter(|s| s.data.source_ogg().is_some())
            .count();
        let seconds: f64 = self.font.samples.iter().map(Sample::seconds).sum();
        ui.weak(format!(
            "{} presets, {} instruments and {} samples with {:.1} minutes of audio.",
            self.font.presets.len(),
            self.font.instruments.len(),
            self.font.samples.len(),
            seconds / 60.0
        ));
        if compressed > 0 {
            ui.weak(format!(
                "{compressed} samples are Ogg Vorbis compressed. They are decoded when needed, \
                 and saved to SF3 exactly as they are."
            ));
        }
    }

    // ------------------------------------------------------------------------
    // Sample

    fn sample_editor(&mut self, ui: &mut Ui, index: usize) {
        let users: Vec<(usize, String)> = self
            .font
            .sample_users(index)
            .into_iter()
            .map(|i| (i, self.font.instruments[i].name.clone()))
            .collect();
        let link_name = self
            .font
            .samples
            .get(index)
            .and_then(|s| s.link)
            .and_then(|l| self.font.samples.get(l).map(|s| (l, s.name.clone())));
        let playing = self.sample_is_playing();
        let playhead = self
            .audio
            .shared
            .playhead
            .load(std::sync::atomic::Ordering::Relaxed);
        let Some(sample) = self.font.samples.get_mut(index) else {
            return;
        };
        let actions = &mut self.actions;
        let selection = Selection::Sample(index);

        ui.horizontal(|ui| {
            ui.heading("Sample");
            ui.add(egui::TextEdit::singleline(&mut sample.name).desired_width(240.0));
            name_warning(ui, &sample.name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("🗑 Delete").clicked() {
                    actions.push(Action::Delete(selection));
                }
                if ui.button("Duplicate").clicked() {
                    actions.push(Action::Duplicate(selection));
                }
            });
        });
        ui.add_space(4.0);

        let frames = sample.data.frames() as u32;
        egui::Grid::new("sample_grid")
            .num_columns(4)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Root key");
                widgets::key_drag(ui, &mut sample.original_key, 70.0)
                    .on_hover_text("The note this sample sounds at when played unchanged");
                ui.label("Fine tune");
                ui.add(
                    egui::DragValue::new(&mut sample.pitch_correction)
                        .range(-99..=99)
                        .speed(0.25)
                        .suffix(" ct"),
                );
                ui.end_row();

                ui.label("Sample rate");
                ui.add(
                    egui::DragValue::new(&mut sample.sample_rate)
                        .range(1000..=192_000)
                        .speed(10.0)
                        .suffix(" Hz"),
                );
                ui.label("Stereo");
                ui.horizontal(|ui| match (&link_name, sample.kind) {
                    (Some((link, name)), kind) => {
                        ui.label(match kind {
                            SampleKind::Left => "Left, with",
                            SampleKind::Right => "Right, with",
                            _ => "Linked to",
                        });
                        if ui.link(name).clicked() {
                            actions.push(Action::Select(Selection::Sample(*link)));
                        }
                    }
                    (None, _) => {
                        ui.label("Mono");
                    }
                });
                ui.end_row();

                ui.label("Loop");
                ui.horizontal(|ui| {
                    let mut has_loop = sample.has_loop();
                    if ui.checkbox(&mut has_loop, "").changed() {
                        if has_loop {
                            sample.loop_start = 0;
                            sample.loop_end = frames;
                        } else {
                            sample.loop_start = 0;
                            sample.loop_end = 0;
                        }
                    }
                    if has_loop {
                        let end = sample.loop_end;
                        ui.add(
                            egui::DragValue::new(&mut sample.loop_start)
                                .range(0..=end.saturating_sub(1))
                                .speed(1.0),
                        );
                        ui.label("to");
                        let start = sample.loop_start;
                        ui.add(
                            egui::DragValue::new(&mut sample.loop_end)
                                .range(start + 1..=frames)
                                .speed(1.0),
                        );
                    } else {
                        ui.weak("off");
                    }
                });
                ui.label("Audio");
                let storage = match sample.data.source_ogg() {
                    Some(ogg) => format!("Ogg Vorbis, {:.0} kB", ogg.len() as f64 / 1024.0),
                    None if sample.data.pcm().lsb.is_some() => "24 bit".to_owned(),
                    None => "16 bit".to_owned(),
                };
                ui.label(format!(
                    "{frames} frames · {:.3} s · {storage}",
                    sample.seconds()
                ));
                ui.end_row();
            });

        ui.horizontal_wrapped(|ui| {
            ui.label("Used by");
            if users.is_empty() {
                ui.weak("no instrument");
            }
            for (instrument, name) in &users {
                if ui.link(name).clicked() {
                    actions.push(Action::Select(Selection::Instrument(*instrument)));
                }
            }
        });
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            if playing {
                if ui.button("⏹ Stop").clicked() {
                    actions.push(Action::Stop);
                }
            } else if ui.button("▶ Play").on_hover_text("Space").clicked() {
                actions.push(Action::PlaySample(index));
            }
            ui.checkbox(&mut self.loop_playback, "Loop")
                .on_hover_text("Keep playing around the loop until stopped");
            ui.separator();
            if ui.button("Replace audio…").clicked() {
                actions.push(Action::PickFiles(LoadMode::ReplaceSample(index)));
            }
            if ui.button("Export WAV…").clicked() {
                actions.push(Action::ExportWav(index));
            }
            if ui.button("New instrument from sample").clicked() {
                actions.push(Action::InstrumentFromSample(index));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.weak("scroll to zoom · drag to pan · double click to fit");
            });
        });
        ui.add_space(2.0);

        let playhead = usize::try_from(playhead).ok();
        self.waveform.show(ui, sample, playhead);
    }

    // ------------------------------------------------------------------------
    // Instrument and preset

    fn zone_editor(&mut self, ui: &mut Ui, level: Level, index: usize) {
        let selection = match level {
            Level::Instrument => Selection::Instrument(index),
            Level::Preset => Selection::Preset(index),
        };
        let users: Vec<(usize, String)> = match level {
            Level::Instrument => self
                .font
                .instrument_users(index)
                .into_iter()
                .map(|i| (i, self.font.presets[i].name.clone()))
                .collect(),
            Level::Preset => Vec::new(),
        };

        // Only needed for presets, whose zones point at instruments.
        let instrument_names: Vec<String> = match level {
            Level::Instrument => Vec::new(),
            Level::Preset => self
                .font
                .instruments
                .iter()
                .map(|i| i.name.clone())
                .collect(),
        };

        let SoundFont {
            samples,
            instruments,
            presets,
            ..
        } = &mut self.font;
        let actions = &mut self.actions;

        // The parts of an instrument and of a preset that are edited alike.
        let (name, global, zones) = match level {
            Level::Instrument => {
                let Some(instrument) = instruments.get_mut(index) else {
                    return;
                };
                (
                    &mut instrument.name,
                    &mut instrument.global,
                    &mut instrument.zones,
                )
            }
            Level::Preset => {
                let Some(preset) = presets.get_mut(index) else {
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label("Bank");
                    ui.add(
                        egui::DragValue::new(&mut preset.bank)
                            .range(0..=16383)
                            .speed(0.1),
                    )
                    .on_hover_text("Bank 128 is for percussion");
                    ui.label("Program");
                    ui.add(
                        egui::DragValue::new(&mut preset.program)
                            .range(0..=127)
                            .speed(0.1),
                    );
                });
                (&mut preset.name, &mut preset.global, &mut preset.zones)
            }
        };
        let samples: &[Sample] = samples;
        let target_count = match level {
            Level::Instrument => samples.len(),
            Level::Preset => instrument_names.len(),
        };
        let target_name = |target: usize| -> String {
            match level {
                Level::Instrument => samples.get(target).map(|s| s.name.clone()),
                Level::Preset => instrument_names.get(target).cloned(),
            }
            .unwrap_or_else(|| "(missing)".to_owned())
        };

        // Keep the zone selection valid.
        if let Some(zone) = self.zone
            && zone >= zones.len()
        {
            self.zone = zones.len().checked_sub(1);
        }

        ui.horizontal(|ui| {
            ui.heading(match level {
                Level::Instrument => "Instrument",
                Level::Preset => "Preset",
            });
            ui.add(egui::TextEdit::singleline(name).desired_width(240.0));
            name_warning(ui, name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("🗑 Delete").clicked() {
                    actions.push(Action::Delete(selection));
                }
                if ui.button("Duplicate").clicked() {
                    actions.push(Action::Duplicate(selection));
                }
                if level == Level::Instrument && ui.button("New preset from this").clicked() {
                    actions.push(Action::PresetFromInstrument(index));
                }
            });
        });
        if level == Level::Instrument {
            ui.horizontal_wrapped(|ui| {
                ui.label("Used by");
                if users.is_empty() {
                    ui.weak("no preset, so it cannot be played from a keyboard yet");
                }
                for (preset, name) in &users {
                    if ui.link(name).clicked() {
                        actions.push(Action::Select(Selection::Preset(*preset)));
                    }
                }
            });
        }
        ui.add_space(4.0);

        // Everything about the selected zone, on the right.
        egui::Panel::right("zone_details")
            .default_size(270.0)
            .size_range(230.0..=420.0)
            .show(ui, |ui| {
                let (title, zone, inherited): (String, &mut Zone, Option<&Zone>) = match self.zone {
                    Some(i) => (format!("Zone {}", i + 1), &mut zones[i], Some(&*global)),
                    None => ("Global zone".to_owned(), &mut *global, None),
                };
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.strong(title);
                    if inherited.is_some() {
                        let label = target_name(zone.target);
                        if ui.link(label).on_hover_text("Go there").clicked() {
                            actions.push(Action::Select(match level {
                                Level::Instrument => Selection::Sample(zone.target),
                                Level::Preset => Selection::Instrument(zone.target),
                            }));
                        }
                    } else {
                        ui.weak("applies to every zone");
                    }
                });
                ui.weak("Dimmed values are defaults. Right click to reset.");
                ui.separator();
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    generator_list(ui, zone, inherited, level);
                    if !zone.mods.is_empty() {
                        ui.add_space(6.0);
                        ui.weak(format!(
                            "{} modulator(s), kept as they are.",
                            zone.mods.len()
                        ));
                    }
                });
            });

        // The key map.
        let map_zones: Vec<MapZone> = zones
            .iter()
            .enumerate()
            .map(|(i, zone)| MapZone {
                index: i,
                keys: zone.key_range.or(global.key_range).unwrap_or((0, 127)),
                vels: zone.vel_range.or(global.vel_range).unwrap_or((0, 127)),
                root: match level {
                    Level::Instrument => zone
                        .get(g::OVERRIDING_ROOT_KEY)
                        .or(global.get(g::OVERRIDING_ROOT_KEY))
                        .and_then(|k| u8::try_from(k).ok())
                        .or_else(|| samples.get(zone.target).map(|s| s.original_key)),
                    Level::Preset => None,
                },
            })
            .collect();
        let (hit, held) = key_map(ui, &map_zones, self.zone, &target_name, zones);
        if let Some(hit) = hit {
            self.zone = Some(hit);
        }
        if held != self.map_key {
            if let Some((key, _)) = self.map_key.take() {
                actions.push(Action::NoteOff(key));
            }
            if let Some((key, velocity)) = held {
                actions.push(Action::NoteOn(key, velocity));
                self.map_key = held;
            }
        }
        ui.add_space(4.0);

        // Buttons above the table.
        ui.horizontal(|ui| {
            let what = match level {
                Level::Instrument => "sample",
                Level::Preset => "instrument",
            };
            if ui
                .add_enabled(target_count > 0, Button::new("➕ Zone"))
                .on_hover_text(format!("Add a zone playing a {what}"))
                .on_disabled_hover_text(format!("There is no {what} to use yet"))
                .clicked()
            {
                let target = self.zone.and_then(|z| zones.get(z)).map_or(0, |z| z.target);
                zones.push(Zone::new(target));
                self.zone = Some(zones.len() - 1);
            }
            if level == Level::Instrument {
                if ui
                    .button("➕ Zones from audio files…")
                    .on_hover_text("Import audio files and add a zone for each")
                    .clicked()
                {
                    actions.push(Action::PickFiles(LoadMode::IntoInstrument(index)));
                }
                if ui
                    .add_enabled(zones.len() > 1, Button::new("Spread across keys"))
                    .on_hover_text(
                        "Give each zone the keys closest to its root key, \
                         so every key plays the best fitting sample",
                    )
                    .clicked()
                {
                    spread_across_keys(zones, global, samples);
                }
            }
        });
        ui.add_space(2.0);

        // The zone table.
        let columns = match level {
            Level::Instrument => INSTRUMENT_COLUMNS,
            Level::Preset => PRESET_COLUMNS,
        };
        let row_height = ui.spacing().interact_size.y;
        let spacing = ui.spacing().item_spacing.x;
        let fixed_width = W_INDEX
            + W_KEYS
            + W_VELS
            + W_DELETE
            + columns.iter().map(|c| c.2).sum::<f32>()
            + spacing * (columns.len() + 4) as f32
            + 16.0;
        // The name column takes what is left, within reason.
        let w_target = (ui.available_width() - fixed_width).clamp(120.0, 300.0);
        let table_width = fixed_width + w_target;
        let mut delete = None;
        let selected_zone = &mut self.zone;
        ScrollArea::horizontal()
            .id_salt("zone_table")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.set_min_width(table_width);
                ui.horizontal(|ui| {
                    let heading = |ui: &mut Ui, text: &str, width: f32| {
                        ui.add_sized(
                            [width, row_height],
                            Label::new(RichText::new(text).small().weak()).truncate(),
                        );
                    };
                    heading(ui, "#", W_INDEX);
                    heading(
                        ui,
                        match level {
                            Level::Instrument => "Sample",
                            Level::Preset => "Instrument",
                        },
                        w_target,
                    );
                    heading(ui, "Keys", W_KEYS);
                    heading(ui, "Velocity", W_VELS);
                    for (_, text, width) in columns {
                        heading(ui, text, *width);
                    }
                });
                ScrollArea::vertical()
                    .id_salt("zone_rows")
                    .auto_shrink(false)
                    .show_rows(ui, row_height, zones.len() + 1, |ui, rows| {
                        for row in rows {
                            // Row 0 is the global zone.
                            let zone_index = row.checked_sub(1);
                            ui.push_id(row, |ui| {
                                ui.horizontal(|ui| {
                                    let selected = *selected_zone == zone_index;
                                    let label =
                                        zone_index.map_or("G".to_owned(), |i| (i + 1).to_string());
                                    let button = ui.add_sized(
                                        [W_INDEX, row_height],
                                        Button::selectable(selected, label),
                                    );
                                    if button.clicked() {
                                        *selected_zone = zone_index;
                                    }

                                    let (zone, inherited) = match zone_index {
                                        Some(i) => (&mut zones[i], Some(&*global)),
                                        None => (&mut *global, None),
                                    };
                                    if zone_index.is_some() {
                                        let id = ui.scope_id().with("target");
                                        if widgets::picker(
                                            ui,
                                            id,
                                            &mut zone.target,
                                            target_count,
                                            &target_name,
                                            w_target,
                                        ) {
                                            *selected_zone = zone_index;
                                        }
                                    } else {
                                        button.on_hover_text(
                                            "The global zone: defaults for all other zones",
                                        );
                                        ui.add_sized(
                                            [w_target, row_height],
                                            Label::new(RichText::new("Global zone").weak()),
                                        );
                                    }
                                    widgets::range_cell(ui, &mut zone.key_range, true, W_KEYS);
                                    widgets::range_cell(ui, &mut zone.vel_range, false, W_VELS);
                                    for (id, _, width) in columns {
                                        let Some(def) = g::find(*id) else {
                                            continue;
                                        };
                                        let mut fallback = inherited.and_then(|g| g.get(*id));
                                        if *id == g::OVERRIDING_ROOT_KEY && zone_index.is_some() {
                                            // Show the key that is actually in effect.
                                            fallback = fallback.filter(|k| *k >= 0).or_else(|| {
                                                samples
                                                    .get(zone.target)
                                                    .map(|s| i16::from(s.original_key))
                                            });
                                        }
                                        widgets::gen_cell(ui, zone, fallback, def, level, *width);
                                    }
                                    if zone_index.is_some()
                                        && ui
                                            .add_sized(
                                                [W_DELETE, row_height],
                                                Button::new("🗑").frame(false),
                                            )
                                            .on_hover_text("Remove this zone")
                                            .clicked()
                                    {
                                        delete = zone_index;
                                    }
                                });
                            });
                        }
                    });
            });
        if let Some(zone) = delete {
            zones.remove(zone);
            if *selected_zone == Some(zone) {
                *selected_zone = zone.checked_sub(1).or((!zones.is_empty()).then_some(0));
            } else if let Some(selected) = selected_zone
                && *selected > zone
            {
                *selected -= 1;
            }
        }
    }
}

/// SF2 and SF3 only have room for 20 bytes of name.
fn name_warning(ui: &mut Ui, name: &str) {
    if name.len() > 20 {
        ui.colored_label(ui.visuals().warn_fg_color, "⚠")
            .on_hover_text("SF2 and SF3 files only keep the first 20 characters of a name");
    }
}

/// Every generator the zone can have, grouped.
fn generator_list(ui: &mut Ui, zone: &mut Zone, inherited: Option<&Zone>, level: Level) {
    for (group_index, group) in g::GROUPS.iter().enumerate() {
        let defs: Vec<&'static g::Def> = g::DEFS
            .iter()
            .filter(|def| def.group == *group)
            .filter(|def| level == Level::Instrument || !def.instrument_only)
            .collect();
        if defs.is_empty() {
            continue;
        }
        let set = defs.iter().filter(|def| zone.get(def.id).is_some()).count();
        let title = if set > 0 {
            format!("{group} ({set})")
        } else {
            (*group).to_owned()
        };
        egui::CollapsingHeader::new(title)
            .id_salt(group)
            .default_open(group_index < 3)
            .show(ui, |ui| {
                egui::Grid::new(group)
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for def in defs {
                            ui.label(def.name);
                            let fallback = inherited.and_then(|g| g.get(def.id));
                            widgets::gen_cell(ui, zone, fallback, def, level, 104.0);
                            ui.end_row();
                        }
                    });
            });
    }
}

/// Draw the zones over keys (across) and velocities (up). Returns the zone
/// that was clicked, and the key and velocity under the pressed pointer.
fn key_map(
    ui: &mut Ui,
    map_zones: &[MapZone],
    selected: Option<usize>,
    target_name: &dyn Fn(usize) -> String,
    zones: &[Zone],
) -> (Option<usize>, Option<(u8, u8)>) {
    let size = vec2(ui.available_width(), 96.0);
    let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
    let rect = response.rect;
    let visuals = ui.visuals();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);

    let strip = 9.0;
    let map = egui::Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - strip));
    let key_width = rect.width() / 128.0;
    let x_of = |key: f32| rect.left() + key * key_width;
    let y_of = |velocity: f32| map.bottom() - velocity / 128.0 * map.height();

    // A tiny keyboard along the bottom for orientation.
    for key in 0..128usize {
        let black = matches!(key % 12, 1 | 3 | 6 | 8 | 10);
        let key_rect = egui::Rect::from_min_max(
            pos2(x_of(key as f32), map.bottom()),
            pos2(x_of(key as f32 + 1.0), rect.bottom()),
        );
        let shade = if black { 40 } else { 215 };
        painter.rect_filled(key_rect, 0.0, Color32::from_gray(shade));
        if key % 12 == 0 {
            painter.vline(
                key_rect.left(),
                rect.y_range(),
                Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.25)),
            );
            if key_width > 4.0 {
                painter.text(
                    pos2(key_rect.left() + 2.0, map.top() + 1.0),
                    egui::Align2::LEFT_TOP,
                    format!("C{}", key as i32 / 12 - 1),
                    egui::FontId::proportional(9.0),
                    visuals.weak_text_color(),
                );
            }
        }
    }

    let accent = visuals.selection.bg_fill;
    let zone_rect = |zone: &MapZone| {
        egui::Rect::from_min_max(
            pos2(
                x_of(f32::from(zone.keys.0)),
                y_of(f32::from(zone.vels.1) + 1.0),
            ),
            pos2(
                x_of(f32::from(zone.keys.1) + 1.0),
                y_of(f32::from(zone.vels.0)),
            ),
        )
    };
    for zone in map_zones {
        let is_selected = selected == Some(zone.index);
        let zone_rect = zone_rect(zone).shrink(0.5);
        painter.rect_filled(
            zone_rect,
            2.0,
            accent.gamma_multiply(if is_selected { 0.9 } else { 0.3 }),
        );
        painter.rect_stroke(
            zone_rect,
            2.0,
            Stroke::new(
                1.0,
                if is_selected {
                    visuals.strong_text_color()
                } else {
                    accent
                },
            ),
            egui::StrokeKind::Inside,
        );
        if let Some(root) = zone.root {
            let x = x_of(f32::from(root) + 0.5);
            painter.circle_filled(
                pos2(x, zone_rect.bottom() - 4.0),
                2.0,
                visuals.strong_text_color(),
            );
        }
    }
    if map_zones.is_empty() {
        painter.text(
            map.center(),
            egui::Align2::CENTER_CENTER,
            "No zones yet",
            egui::FontId::proportional(13.0),
            visuals.weak_text_color(),
        );
    }

    let at = |pos: egui::Pos2| -> (u8, u8) {
        let key = ((pos.x - rect.left()) / key_width).clamp(0.0, 127.0) as u8;
        let velocity = ((map.bottom() - pos.y) / map.height() * 128.0).clamp(1.0, 127.0) as u8;
        (key, velocity)
    };
    let hits = |key: u8, velocity: u8| -> Vec<usize> {
        map_zones
            .iter()
            .filter(|z| {
                (z.keys.0..=z.keys.1).contains(&key) && (z.vels.0..=z.vels.1).contains(&velocity)
            })
            .map(|z| z.index)
            .collect()
    };

    let mut clicked = None;
    let mut held = None;
    if let Some(pos) = response.interact_pointer_pos()
        && response.is_pointer_button_down_on()
    {
        let (key, velocity) = at(pos);
        held = Some((key, velocity));
        if response.drag_started()
            || response.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed())
        {
            // Clicking again where zones overlap walks through them.
            let hits = hits(key, velocity);
            let next = selected
                .and_then(|s| hits.iter().position(|h| *h == s))
                .map_or(0, |p| (p + 1) % hits.len().max(1));
            clicked = hits.get(next).copied();
        }
    }
    if let Some(pos) = response.hover_pos() {
        let (key, velocity) = at(pos);
        let mut text = format!("{} ({key}), velocity {velocity}", note_name(key));
        for hit in hits(key, velocity) {
            if let Some(zone) = zones.get(hit) {
                text.push_str(&format!("\nZone {}: {}", hit + 1, target_name(zone.target)));
            }
        }
        response.on_hover_text_at_pointer(text);
    }
    (clicked, held)
}

/// Assign every zone the keys nearest to its root key. Zones that share a
/// root key (stereo pairs, velocity layers) share the key range.
fn spread_across_keys(zones: &mut [Zone], global: &Zone, samples: &[Sample]) {
    let root_of = |zone: &Zone| -> i32 {
        zone.get(g::OVERRIDING_ROOT_KEY)
            .or(global.get(g::OVERRIDING_ROOT_KEY))
            .filter(|k| *k >= 0)
            .map(i32::from)
            .or_else(|| samples.get(zone.target).map(|s| i32::from(s.original_key)))
            .unwrap_or(60)
    };
    let mut roots: Vec<i32> = zones.iter().map(&root_of).collect();
    roots.sort_unstable();
    roots.dedup();
    for zone in zones.iter_mut() {
        let root = root_of(zone);
        let Ok(position) = roots.binary_search(&root) else {
            continue;
        };
        let low = match position.checked_sub(1) {
            Some(below) => (roots[below] + root) / 2 + 1,
            None => 0,
        };
        let high = match roots.get(position + 1) {
            Some(above) => (root + above) / 2,
            None => 127,
        };
        zone.key_range = Some((low.clamp(0, 127) as u8, high.clamp(0, 127) as u8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SampleData;

    #[test]
    fn spreading_covers_every_key_once() {
        let samples: Vec<Sample> = [36u8, 48, 60, 60, 72]
            .iter()
            .map(|key| {
                let mut sample = Sample::new("s", SampleData::from_i16(vec![0; 8]), 44100);
                sample.original_key = *key;
                sample
            })
            .collect();
        let mut zones: Vec<Zone> = (0..samples.len()).map(Zone::new).collect();
        spread_across_keys(&mut zones, &Zone::default(), &samples);
        let ranges: Vec<_> = zones.iter().map(|z| z.key_range.expect("set")).collect();
        assert_eq!(ranges, [(0, 42), (43, 54), (55, 66), (55, 66), (67, 127)]);
    }
}
