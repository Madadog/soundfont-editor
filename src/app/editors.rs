//! The editors in the middle: SoundFont info, sample, instrument and preset.

use egui::{Align, Button, Label, Layout, RichText, ScrollArea, Ui, vec2};

use super::count;
use super::doc::{Action, Document, LoadMode, Selection, Session};
use super::keymap::{self, MapMode, MapZone};
use super::waveform::SampleView;
use super::widgets::{self, Level};
use crate::model::generator::{self as g};
use crate::model::{Sample, SampleKind, SoundFont, Zone};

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

const KEYS_HELP: &str = "The keys this zone plays on, from the lowest to the highest. \
                         Dimmed means all of them.";
const VELOCITY_HELP: &str = "How hard a key has to be struck for this zone to play: from the \
                             softest to the hardest velocity, 0 to 127. Stack zones with \
                             different ranges for velocity layers.";

impl Document {
    pub(super) fn editor(&mut self, ui: &mut Ui, cx: &mut Session) {
        match self.selection {
            Selection::Info => self.info_editor(ui, cx),
            Selection::Sample(index) => self.sample_editor(ui, cx, index),
            Selection::Instrument(index) => self.zone_editor(ui, cx, Level::Instrument, index),
            Selection::Preset(index) => self.zone_editor(ui, cx, Level::Preset, index),
        }
    }

    // ------------------------------------------------------------------------
    // Info

    fn info_editor(&mut self, ui: &mut Ui, cx: &mut Session) {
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
                    cx.actions.push(Action::PickFiles(LoadMode::Open));
                }
                ui.add_space(4.0);
                if ui
                    .add(Button::new("Try the demo SoundFont").min_size(vec2(220.0, 28.0)))
                    .clicked()
                {
                    cx.actions.push(Action::OpenDemo);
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
                let row = |ui: &mut Ui, label: &str, help: &str, text: &mut String| {
                    ui.label(label).on_hover_text(help);
                    ui.add(egui::TextEdit::singleline(text).desired_width(360.0));
                    ui.end_row();
                };
                row(
                    ui,
                    "Name",
                    "The name of the SoundFont as stored inside the file. \
                     Players show it; it need not be the file name.",
                    &mut info.name,
                );
                row(ui, "Author", "Who made the SoundFont.", &mut info.engineers);
                row(
                    ui,
                    "Copyright",
                    "Who owns it, and under what terms it may be used.",
                    &mut info.copyright,
                );
                row(
                    ui,
                    "Product",
                    "The product the SoundFont was made for, if any.",
                    &mut info.product,
                );
                row(
                    ui,
                    "Date",
                    "When the SoundFont was made, as free text.",
                    &mut info.creation_date,
                );
                row(
                    ui,
                    "Made with",
                    "The software that made and last changed the file.",
                    &mut info.software,
                );
                ui.label("Comment").on_hover_text(
                    "Anything else worth saying: credits, a description, a licence.",
                );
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

        let warn = ui.visuals().warn_fg_color;
        let (samples, instruments) = (self.usage.unused_samples(), self.usage.unused_instruments());
        if samples + instruments > 0 {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    warn,
                    format!(
                        "⚠ {} and {} are not used by any preset.",
                        count(instruments, "instrument"),
                        count(samples, "sample")
                    ),
                );
                if ui.button("Review and remove…").clicked() {
                    cx.actions.push(Action::RemoveUnused);
                }
            });
        }
        let clashing = self.clashes.iter().flatten().count();
        if clashing > 0 {
            ui.add_space(8.0);
            ui.colored_label(
                warn,
                format!(
                    "⚠ {clashing} presets share their bank and program with another preset. \
                     Players can only reach one of each."
                ),
            );
        }
    }

    // ------------------------------------------------------------------------
    // Sample

    fn sample_editor(&mut self, ui: &mut Ui, cx: &mut Session, index: usize) {
        let users: Vec<(usize, String, bool)> = self
            .font
            .sample_users(index)
            .into_iter()
            .map(|i| {
                let used = self.usage.instruments.get(i).copied().unwrap_or(true);
                (i, self.font.instruments[i].name.clone(), used)
            })
            .collect();
        let link_name = self
            .font
            .samples
            .get(index)
            .and_then(|s| s.link)
            .and_then(|l| self.font.samples.get(l).map(|s| (l, s.name.clone())));
        let unused = !self.usage.samples.get(index).copied().unwrap_or(true);
        let playheads = cx.playheads[cx.slot].clone();
        let playing = !playheads.is_empty();
        let Some(sample) = self.font.samples.get_mut(index) else {
            return;
        };
        let actions = &mut cx.actions;
        let selection = Selection::Sample(index);
        let warn = ui.visuals().warn_fg_color;

        title_row(ui, "Sample", &mut sample.name, 180.0, |ui| {
            if ui.button("🗑 Delete").clicked() {
                actions.push(Action::Delete(selection));
            }
            if ui.button("Duplicate").clicked() {
                actions.push(Action::Duplicate(selection));
            }
        });
        ui.add_space(4.0);

        let frames = sample.data.frames() as u32;
        // Two things to a row, or one where the pane is narrow.
        let narrow = ui.available_width() < 540.0;
        egui::Grid::new("sample_grid")
            .num_columns(if narrow { 2 } else { 4 })
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label("Root key").on_hover_text(
                    "The note that was recorded. Played on this key the sample sounds \
                     unchanged; on other keys it is sped up or slowed down to match.",
                );
                widgets::key_drag(ui, &mut sample.original_key, 70.0);
                if narrow {
                    ui.end_row();
                }
                ui.label("Fine tune").on_hover_text(
                    "Corrects a recording that is a little sharp or flat, in cents \
                     (hundredths of a semitone).",
                );
                ui.add(
                    egui::DragValue::new(&mut sample.pitch_correction)
                        .range(-99..=99)
                        .speed(0.25)
                        .suffix(" ct"),
                );
                ui.end_row();

                ui.label("Sample rate").on_hover_text(
                    "How many frames of the recording make a second. Changing it changes \
                     the pitch and the length; the audio itself stays as it is.",
                );
                ui.add(
                    egui::DragValue::new(&mut sample.sample_rate)
                        .range(1000..=192_000)
                        .speed(10.0)
                        .suffix(" Hz"),
                );
                if narrow {
                    ui.end_row();
                }
                ui.label("Stereo").on_hover_text(
                    "SoundFonts keep the left and the right side of a stereo recording as \
                     two samples that point at each other.",
                );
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

                ui.label("Loop").on_hover_text(
                    "The part of the sample that repeats for as long as a key is held, from \
                     the first frame to just before the second. Drag the green markers in \
                     the picture below. Zones choose whether they use the loop.",
                );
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
                if narrow {
                    ui.end_row();
                }
                ui.label("Audio").on_hover_text(
                    "How long the recording is and how it is stored. Audio that came \
                     compressed from an SF3 file stays compressed until it is needed.",
                );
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
                ui.colored_label(warn, "⚠ no instrument, so it cannot be heard");
            }
            for (instrument, name, used) in &users {
                if ui.link(name).clicked() {
                    actions.push(Action::Select(Selection::Instrument(*instrument)));
                }
                if !used {
                    ui.colored_label(warn, "(unused)")
                        .on_hover_text("No preset uses this instrument");
                }
            }
            if unused && !users.is_empty() {
                ui.colored_label(warn, "⚠ no preset plays it");
            }
        });
        ui.add_space(4.0);

        ui.horizontal_wrapped(|ui| {
            if playing {
                if ui.button("⏹ Stop").clicked() {
                    actions.push(Action::Stop);
                }
            } else if ui.button("▶ Play").on_hover_text("Space").clicked() {
                actions.push(Action::PlaySample(index));
            }
            ui.checkbox(&mut cx.loop_playback, "Loop")
                .on_hover_text("Keep playing around the loop until stopped");
            ui.separator();
            ui.selectable_value(&mut cx.sample_view, SampleView::Wave, "Wave")
                .on_hover_text("Show the waveform: loudness over time");
            ui.selectable_value(&mut cx.sample_view, SampleView::Spectrogram, "Spectrogram")
                .on_hover_text("Show which frequencies sound when: pitch up, time across");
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
            if ui.available_width() > 150.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add(
                        Label::new(
                            RichText::new("scroll to zoom · drag to pan · double click to fit")
                                .weak(),
                        )
                        .truncate(),
                    );
                });
            }
        });
        ui.add_space(2.0);

        self.waveform.show(ui, sample, &playheads, cx.sample_view);
    }

    // ------------------------------------------------------------------------
    // Instrument and preset

    fn zone_editor(&mut self, ui: &mut Ui, cx: &mut Session, level: Level, index: usize) {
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
        let clash: Option<String> = match level {
            Level::Preset => self
                .clashes
                .get(index)
                .copied()
                .flatten()
                .and_then(|other| self.font.presets.get(other))
                .map(|other| other.name.clone()),
            Level::Instrument => None,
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
        let warn = ui.visuals().warn_fg_color;

        // The table rows offer themselves as places to drop things, which
        // takes the whole document; remember where they are for later.
        let mut name_cells: Vec<(usize, egui::Rect)> = Vec::new();

        {
            let SoundFont {
                samples,
                instruments,
                presets,
                ..
            } = &mut self.font;
            let actions = &mut cx.actions;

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
                        ui.label("Bank").on_hover_text(
                            "Presets are called up by bank and program number. Bank 0 holds \
                             the usual instruments, bank 128 the drum kits.",
                        );
                        ui.add(
                            egui::DragValue::new(&mut preset.bank)
                                .range(0..=16383)
                                .speed(0.1),
                        );
                        ui.label("Program").on_hover_text(
                            "The number a MIDI program change calls this preset up with, \
                             0 to 127. In General MIDI, 0 is the grand piano.",
                        );
                        ui.add(
                            egui::DragValue::new(&mut preset.program)
                                .range(0..=127)
                                .speed(0.1),
                        );
                        if let Some(other) = &clash {
                            ui.colored_label(warn, format!("⚠ Same as “{other}”"))
                                .on_hover_text(
                                    "Two presets with the same bank and program: players can \
                                     only reach one of them.",
                                );
                            if ui
                                .button("Use a free one")
                                .on_hover_text("Give this preset the first free bank and program")
                                .clicked()
                            {
                                actions.push(Action::FreeSlot(index));
                            }
                        }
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

            let heading = match level {
                Level::Instrument => "Instrument",
                Level::Preset => "Preset",
            };
            let buttons = if level == Level::Instrument {
                330.0
            } else {
                180.0
            };
            title_row(ui, heading, name, buttons, |ui| {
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
            if level == Level::Instrument {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Used by");
                    if users.is_empty() {
                        ui.colored_label(
                            warn,
                            "⚠ no preset, so it cannot be played from a keyboard yet",
                        );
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
            // In a narrow pane there is no room beside the table, so it goes below.
            let narrow = ui.available_width() < 640.0;
            let details = |ui: &mut Ui| {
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
                ui.weak("Dimmed values are defaults. Right click to reset. Hover over a name to learn what it does.");
                ui.separator();
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    generator_list(ui, zone, inherited, level);
                    if !zone.mods.is_empty() {
                        ui.add_space(6.0);
                        ui.weak(format!(
                            "{}, kept as they are.",
                            count(zone.mods.len(), "modulator")
                        ));
                    }
                });
            };
            if narrow {
                egui::Panel::bottom(("zone_details_below", cx.slot))
                    .resizable(true)
                    .default_size(200.0)
                    .size_range(90.0..=420.0)
                    .show(ui, details);
            } else {
                egui::Panel::right(("zone_details", cx.slot))
                    .default_size(270.0)
                    .size_range(230.0..=420.0)
                    .show(ui, details);
            }

            // The key map.
            ui.horizontal(|ui| {
                ui.label("On the key map:");
                ui.selectable_value(&mut cx.map_mode, MapMode::Play, "▶ Play")
                    .on_hover_text("Click the map to hear that key at that velocity");
                ui.selectable_value(&mut cx.map_mode, MapMode::Resize, "↔ Resize")
                    .on_hover_text(
                        "Drag the edges of a zone to change its key and velocity range, \
                         or its middle to move it",
                    );
                ui.add(
                    Label::new(
                        RichText::new(match cx.map_mode {
                            MapMode::Play => "keys across, velocity up · click to hear a spot",
                            MapMode::Resize => {
                                "drag an edge or a whole zone · stacked zones move together, \
                                 Alt for just one"
                            }
                        })
                        .weak(),
                    )
                    .truncate(),
                );
            });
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
                    label: target_name(zone.target),
                })
                .collect();
            let map = keymap::key_map(ui, cx, &map_zones, self.zone);
            let actions = &mut cx.actions;
            if let Some(hit) = map.clicked {
                self.zone = Some(hit);
            }
            for edit in map.edits {
                let (Some(zone), Some(shown)) =
                    (zones.get_mut(edit.zone), map_zones.get(edit.zone))
                else {
                    continue;
                };
                // Only what was changed becomes the zone's own.
                if edit.keys != shown.keys {
                    zone.key_range = Some(edit.keys);
                }
                if edit.vels != shown.vels {
                    zone.vel_range = Some(edit.vels);
                }
            }
            if map.held != cx.map_key {
                if let Some((key, _)) = cx.map_key.take() {
                    actions.push(Action::NoteOff(key));
                }
                if let Some((key, velocity)) = map.held {
                    actions.push(Action::NoteOn(key, velocity));
                    cx.map_key = map.held;
                }
            }
            ui.add_space(4.0);

            // Buttons above the table.
            ui.horizontal_wrapped(|ui| {
                let what = match level {
                    Level::Instrument => "sample",
                    Level::Preset => "instrument",
                };
                if ui
                    .add_enabled(target_count > 0, Button::new("➕ Zone"))
                    .on_hover_text(format!(
                        "Add a zone playing a {what}. You can also drag {what}s here from the list."
                    ))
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
                + 4.0;
            // The name column takes what is left, within reason.
            let w_target = (ui.available_width() - fixed_width).clamp(100.0, 300.0);
            let table_width = fixed_width + w_target;
            let mut delete = None;
            let selected_zone = &mut self.zone;
            ScrollArea::horizontal()
                .id_salt("zone_table")
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.set_min_width(table_width);
                    ui.horizontal(|ui| {
                        let heading = |ui: &mut Ui, text: &str, width: f32, help: &str| {
                            let response = ui.add_sized(
                                [width, row_height],
                                Label::new(RichText::new(text).small().weak()).truncate(),
                            );
                            if !help.is_empty() {
                                response.on_hover_text(help);
                            }
                        };
                        heading(ui, "#", W_INDEX, "");
                        match level {
                            Level::Instrument => heading(
                                ui,
                                "Sample",
                                w_target,
                                "The sample this zone plays. Click to pick another, or drop \
                                 one on it.",
                            ),
                            Level::Preset => heading(
                                ui,
                                "Instrument",
                                w_target,
                                "The instrument this zone plays. Click to pick another, or \
                                 drop one on it.",
                            ),
                        }
                        heading(ui, "Keys", W_KEYS, KEYS_HELP);
                        heading(ui, "Velocity", W_VELS, VELOCITY_HELP);
                        for (id, text, width) in columns {
                            heading(ui, text, *width, g::help(*id));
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
                                        let label = zone_index
                                            .map_or("G".to_owned(), |i| (i + 1).to_string());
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
                                        if let Some(zone_index) = zone_index {
                                            let id = ui.scope_id().with("target");
                                            let cell = egui::Rect::from_min_size(
                                                ui.cursor().min,
                                                vec2(w_target, row_height),
                                            );
                                            name_cells.push((zone_index, cell));
                                            if widgets::picker(
                                                ui,
                                                id,
                                                &mut zone.target,
                                                target_count,
                                                &target_name,
                                                w_target,
                                            ) {
                                                *selected_zone = Some(zone_index);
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
                                            if *id == g::OVERRIDING_ROOT_KEY && zone_index.is_some()
                                            {
                                                // Show the key that is actually in effect.
                                                fallback =
                                                    fallback.filter(|k| *k >= 0).or_else(|| {
                                                        samples
                                                            .get(zone.target)
                                                            .map(|s| i16::from(s.original_key))
                                                    });
                                            }
                                            widgets::gen_cell(
                                                ui, zone, fallback, def, level, *width,
                                            );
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

        // A sample or instrument dropped on the name of a zone takes its place.
        for (zone, cell) in name_cells {
            self.zone_drop_zone(ui, cx, cell, selection, Some(zone));
        }
    }
}

/// SF2 and SF3 only have room for 20 bytes of name.
/// The top of an editor: what is being edited, its name, and its buttons
/// at the right, which get a row of their own where the pane is narrow.
fn title_row(
    ui: &mut Ui,
    heading: &str,
    name: &mut String,
    buttons_width: f32,
    buttons: impl FnOnce(&mut Ui),
) {
    let narrow = ui.available_width() < buttons_width + 300.0;
    let right = Layout::right_to_left(Align::Center);
    if narrow {
        ui.horizontal(|ui| {
            ui.heading(heading);
            let width = (ui.available_width() - 24.0).clamp(60.0, 240.0);
            ui.add(egui::TextEdit::singleline(name).desired_width(width));
            name_warning(ui, name);
        });
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, right, buttons);
    } else {
        ui.horizontal(|ui| {
            ui.heading(heading);
            ui.add(egui::TextEdit::singleline(name).desired_width(240.0));
            name_warning(ui, name);
            ui.with_layout(right, buttons);
        });
    }
}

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
                            ui.label(def.name).on_hover_text(widgets::help(def, level));
                            let fallback = inherited.and_then(|g| g.get(def.id));
                            widgets::gen_cell(ui, zone, fallback, def, level, 104.0);
                            ui.end_row();
                        }
                    });
            });
    }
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
