//! The list of presets, instruments or samples on the left.

use egui::{Align, Button, Layout, RichText, ScrollArea, Ui};

use super::{Action, App, LoadMode, Selection, Tab};

impl App {
    pub(super) fn list_panel(&mut self, ui: &mut Ui) {
        egui::Panel::left("list_panel")
            .default_size(260.0)
            .size_range(190.0..=480.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let tabs = [
                        (Tab::Presets, "Presets", self.font.presets.len()),
                        (Tab::Instruments, "Instruments", self.font.instruments.len()),
                        (Tab::Samples, "Samples", self.font.samples.len()),
                    ];
                    for (tab, label, count) in tabs {
                        let text = format!("{label} {count}");
                        if ui.selectable_label(self.tab == tab, text).clicked() && self.tab != tab {
                            self.tab = tab;
                            self.search.clear();
                            self.scroll_to_selection = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let (label, hint, action) = match self.tab {
                        Tab::Presets => ("➕", "New preset", Action::NewPreset),
                        Tab::Instruments => ("➕", "New instrument", Action::NewInstrument),
                        Tab::Samples => (
                            "➕",
                            "Import audio files (WAV, FLAC, Ogg)",
                            Action::PickFiles(LoadMode::Import),
                        ),
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(label).on_hover_text(hint).clicked() {
                            self.actions.push(action);
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("🔍 Search")
                                .desired_width(f32::INFINITY),
                        );
                    });
                });
                ui.separator();
                self.list_rows(ui);
            });
    }

    fn list_rows(&mut self, ui: &mut Ui) {
        let needle = self.search.to_lowercase();
        let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
        let font = &self.font;

        // (selection, label) of every row, in display order.
        let rows: Vec<(Selection, String)> = match self.tab {
            Tab::Presets => {
                let mut order: Vec<usize> = (0..font.presets.len()).collect();
                order.sort_by_key(|i| (font.presets[*i].bank, font.presets[*i].program));
                order
                    .into_iter()
                    .map(|i| {
                        let p = &font.presets[i];
                        let label = format!("{:03}:{:03}  {}", p.bank, p.program, p.name);
                        (Selection::Preset(i), label)
                    })
                    .filter(|(_, label)| matches(label))
                    .collect()
            }
            Tab::Instruments => font
                .instruments
                .iter()
                .enumerate()
                .filter(|(_, inst)| matches(&inst.name))
                .map(|(i, inst)| (Selection::Instrument(i), inst.name.clone()))
                .collect(),
            Tab::Samples => font
                .samples
                .iter()
                .enumerate()
                .filter(|(_, sample)| matches(&sample.name))
                .map(|(i, sample)| (Selection::Sample(i), sample.name.clone()))
                .collect(),
        };

        if rows.is_empty() {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.weak(if needle.is_empty() {
                    match self.tab {
                        Tab::Presets => "No presets yet",
                        Tab::Instruments => "No instruments yet",
                        Tab::Samples => "No samples yet",
                    }
                } else {
                    "Nothing matches"
                });
            });
            return;
        }

        // Up and down arrows walk the list.
        let current = rows.iter().position(|(s, _)| *s == self.selection);
        if !ui.ctx().egui_wants_keyboard_input() && self.dialog.is_none() {
            let step = ui.input(|i| {
                i32::from(i.key_pressed(egui::Key::ArrowDown))
                    - i32::from(i.key_pressed(egui::Key::ArrowUp))
            });
            if step != 0 {
                let next = match current {
                    Some(c) => (c as i32 + step).clamp(0, rows.len() as i32 - 1) as usize,
                    None => 0,
                };
                self.actions.push(Action::Select(rows[next].0));
            }
            if let Some(c) = current
                && ui.input(|i| i.key_pressed(egui::Key::Delete))
            {
                self.actions.push(Action::Delete(rows[c].0));
            }
        }

        let row_height = ui.spacing().interact_size.y;
        let mut area = ScrollArea::vertical().auto_shrink(false);
        if std::mem::take(&mut self.scroll_to_selection)
            && let Some(current) = current
        {
            let spacing = ui.spacing().item_spacing.y;
            let offset = current as f32 * (row_height + spacing) - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
        }
        area.show_rows(ui, row_height, rows.len(), |ui, range| {
            ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                for (selection, label) in &rows[range] {
                    let selected = *selection == self.selection;
                    let text = if matches!(selection, Selection::Preset(_)) {
                        RichText::new(label).monospace()
                    } else {
                        RichText::new(label)
                    };
                    let response = ui.add(Button::selectable(selected, text).truncate());
                    if response.clicked() && !selected {
                        self.actions.push(Action::Select(*selection));
                    }
                    response.context_menu(|ui| {
                        match *selection {
                            Selection::Sample(index) => {
                                if ui.button("New instrument from sample").clicked() {
                                    self.actions.push(Action::InstrumentFromSample(index));
                                    ui.close();
                                }
                                if ui.button("Export WAV…").clicked() {
                                    self.actions.push(Action::ExportWav(index));
                                    ui.close();
                                }
                            }
                            Selection::Instrument(index) => {
                                if ui.button("New preset from instrument").clicked() {
                                    self.actions.push(Action::PresetFromInstrument(index));
                                    ui.close();
                                }
                            }
                            _ => {}
                        }
                        if ui.button("Duplicate").clicked() {
                            self.actions.push(Action::Duplicate(*selection));
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            self.actions.push(Action::Delete(*selection));
                            ui.close();
                        }
                    });
                }
            });
        });
    }
}
