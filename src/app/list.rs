//! The left side of a document: its name, and the list of its presets,
//! instruments or samples.

use egui::{Align, Align2, Button, FontId, Layout, RichText, ScrollArea, Sense, Ui, vec2};

use super::dnd;
use super::doc::{Action, Document, DragItem, ListKind, LoadMode, Selection, Session};

/// A row of the list.
struct Row {
    item: Selection,
    label: String,
    /// No preset can reach it.
    unused: bool,
    /// The preset it shares its bank and program with.
    clash: Option<usize>,
}

impl Document {
    pub(super) fn list_panel(&mut self, ui: &mut Ui, cx: &mut Session) {
        egui::Panel::left(("list_panel", cx.slot))
            .default_size(260.0)
            .size_range(190.0..=480.0)
            .show(ui, |ui| {
                ui.add_space(4.0);
                self.name_row(ui, cx);
                ui.horizontal(|ui| {
                    let tabs = [
                        (ListKind::Presets, "Presets", self.font.presets.len()),
                        (
                            ListKind::Instruments,
                            "Instruments",
                            self.font.instruments.len(),
                        ),
                        (ListKind::Samples, "Samples", self.font.samples.len()),
                    ];
                    for (kind, label, count) in tabs {
                        let text = format!("{label} {count}");
                        let response = ui.selectable_label(self.list == kind, text);
                        // Hovering with something in hand opens the list, so
                        // it can be dropped on a row there.
                        let sprung = dnd::dragged_over(ui, cx, response.rect).is_some();
                        if (response.clicked() || sprung) && self.list != kind {
                            self.list = kind;
                            self.search.clear();
                            self.unused_only = false;
                            self.reveal_selection = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let (hint, action) = match self.list {
                        ListKind::Presets => ("New preset", Action::NewPreset),
                        ListKind::Instruments => ("New instrument", Action::NewInstrument),
                        ListKind::Samples => (
                            "Import audio files (WAV, FLAC, Ogg)",
                            Action::PickFiles(LoadMode::Import),
                        ),
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("➕").on_hover_text(hint).clicked() {
                            cx.actions.push(action);
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("🔍 Search")
                                .desired_width(f32::INFINITY),
                        );
                    });
                });
                self.notices(ui);
                ui.separator();
                self.list_rows(ui, cx);
            });
    }

    /// The name of the SoundFont, which leads to its information.
    fn name_row(&mut self, ui: &mut Ui, cx: &mut Session) {
        let selected = self.selection == Selection::Info;
        let response = ui
            .with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                let text = RichText::new(self.title()).strong();
                ui.add(Button::selectable(selected, text).truncate())
            })
            .inner
            .on_hover_text("About this SoundFont: its name, author, copyright and comment");
        let visuals = ui.visuals();
        let color = if selected {
            visuals.selection.stroke.color
        } else {
            visuals.weak_text_color()
        };
        ui.painter().text(
            response.rect.right_center() - vec2(6.0, 0.0),
            Align2::RIGHT_CENTER,
            "Info",
            FontId::proportional(11.0),
            color,
        );
        if response.clicked() {
            cx.actions.push(Action::Select(Selection::Info));
        }
    }

    /// What is wrong with the things listed, in a line.
    fn notices(&mut self, ui: &mut Ui) {
        let warn = ui.visuals().warn_fg_color;
        match self.list {
            ListKind::Presets => {
                let clashing = self.clashes.iter().flatten().count();
                if clashing > 0 {
                    ui.label(
                        RichText::new(format!("⚠ {clashing} share a bank and program"))
                            .color(warn)
                            .size(11.5),
                    )
                    .on_hover_text(
                        "Presets are called up by bank and program. Of presets that have both \
                         in common, players can only reach one.",
                    );
                }
            }
            ListKind::Instruments | ListKind::Samples => {
                let (unused, why) = if self.list == ListKind::Instruments {
                    (
                        self.usage.unused_instruments(),
                        "Only list the instruments no preset uses. They cannot be played, \
                         and only make the file bigger.",
                    )
                } else {
                    (
                        self.usage.unused_samples(),
                        "Only list the samples that no instrument of a preset uses. They cannot \
                         be played, and only make the file bigger.",
                    )
                };
                if unused > 0 {
                    let text = RichText::new(format!("⚠ {unused} unused"))
                        .color(warn)
                        .size(11.5);
                    ui.toggle_value(&mut self.unused_only, text)
                        .on_hover_text(why);
                } else {
                    self.unused_only = false;
                }
            }
        }
    }

    fn rows(&self) -> Vec<Row> {
        let needle = self.search.to_lowercase();
        let matches = |name: &str| needle.is_empty() || name.to_lowercase().contains(&needle);
        let font = &self.font;
        let used = |flags: &[bool], index: usize| flags.get(index).copied().unwrap_or(true);
        match self.list {
            ListKind::Presets => {
                let mut order: Vec<usize> = (0..font.presets.len()).collect();
                order.sort_by_key(|i| (font.presets[*i].bank, font.presets[*i].program));
                order
                    .into_iter()
                    .map(|i| {
                        let p = &font.presets[i];
                        Row {
                            item: Selection::Preset(i),
                            label: format!("{:03}:{:03}  {}", p.bank, p.program, p.name),
                            unused: false,
                            clash: self.clashes.get(i).copied().flatten(),
                        }
                    })
                    .filter(|row| matches(&row.label))
                    .collect()
            }
            ListKind::Instruments => font
                .instruments
                .iter()
                .enumerate()
                .map(|(i, instrument)| Row {
                    item: Selection::Instrument(i),
                    label: instrument.name.clone(),
                    unused: !used(&self.usage.instruments, i),
                    clash: None,
                })
                .filter(|row| matches(&row.label) && (row.unused || !self.unused_only))
                .collect(),
            ListKind::Samples => font
                .samples
                .iter()
                .enumerate()
                .map(|(i, sample)| Row {
                    item: Selection::Sample(i),
                    label: sample.name.clone(),
                    unused: !used(&self.usage.samples, i),
                    clash: None,
                })
                .filter(|row| matches(&row.label) && (row.unused || !self.unused_only))
                .collect(),
        }
    }

    fn list_rows(&mut self, ui: &mut Ui, cx: &mut Session) {
        let rows = self.rows();
        if rows.is_empty() {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                ui.weak(if self.search.is_empty() {
                    match self.list {
                        ListKind::Presets => "No presets yet",
                        ListKind::Instruments => "No instruments yet",
                        ListKind::Samples => "No samples yet",
                    }
                } else {
                    "Nothing matches"
                });
            });
            return;
        }

        // Up and down arrows walk the list.
        let current = rows.iter().position(|row| row.item == self.selection);
        if cx.active && !cx.modal_open && !ui.ctx().egui_wants_keyboard_input() {
            let step = ui.input(|i| {
                i32::from(i.key_pressed(egui::Key::ArrowDown))
                    - i32::from(i.key_pressed(egui::Key::ArrowUp))
            });
            if step != 0 {
                let next = match current {
                    Some(c) => (c as i32 + step).clamp(0, rows.len() as i32 - 1) as usize,
                    None => 0,
                };
                cx.actions.push(Action::Select(rows[next].item));
            }
            if let Some(c) = current
                && ui.input(|i| i.key_pressed(egui::Key::Delete))
            {
                cx.actions.push(Action::Delete(rows[c].item));
            }
        }

        let row_height = ui.spacing().interact_size.y;
        let spacing = ui.spacing().item_spacing.y;
        // Every kind of list keeps its own scroll position.
        let area_salt = ("list_rows", self.list as u8);
        let mut area = ScrollArea::vertical().id_salt(area_salt).auto_shrink(false);
        if std::mem::take(&mut self.reveal_selection)
            && let Some(current) = current
        {
            // Bring the selection into view if it is not, and leave the
            // list alone otherwise: it must not jump when a row is clicked.
            let height = ui.available_height();
            let top = current as f32 * (row_height + spacing);
            let offset = self.list_offset;
            if top < offset || top + row_height > offset + height {
                area = area.vertical_scroll_offset((top - height / 2.0).max(0.0));
            }
        }

        let visuals = ui.visuals().clone();
        let output = area.show_rows(ui, row_height, rows.len(), |ui, range| {
            ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
                for row in &rows[range] {
                    let selected = row.item == self.selection;
                    let mut text = RichText::new(&row.label);
                    if matches!(row.item, Selection::Preset(_)) {
                        text = text.monospace();
                    }
                    if row.unused && !selected {
                        text = text.weak().italics();
                    }
                    let response = ui.add(
                        Button::selectable(selected, text)
                            .truncate()
                            .sense(Sense::click_and_drag()),
                    );
                    if response.clicked() && !selected {
                        cx.actions.push(Action::Select(row.item));
                    }
                    dnd::drag_source(&response, || DragItem {
                        doc: self.id,
                        item: row.item,
                        label: self.item_name(row.item).unwrap_or_default().to_owned(),
                    });
                    // Samples can be dropped on instruments, and
                    // instruments on presets.
                    self.zone_drop_zone(ui, cx, response.rect, row.item, None);

                    // A badge for what is wrong with it.
                    let badge = if row.unused {
                        Some("unused")
                    } else if row.clash.is_some() {
                        Some("⚠")
                    } else {
                        None
                    };
                    if let Some(badge) = badge {
                        let galley = ui.painter().layout_no_wrap(
                            badge.to_owned(),
                            FontId::proportional(10.5),
                            visuals.warn_fg_color,
                        );
                        let rect = Align2::RIGHT_CENTER
                            .anchor_size(
                                response.rect.right_center() - vec2(6.0, 0.0),
                                galley.size(),
                            )
                            .expand2(vec2(4.0, 1.0));
                        ui.painter()
                            .rect_filled(rect, 6.0, visuals.extreme_bg_color);
                        ui.painter().galley(
                            rect.min + vec2(4.0, 1.0),
                            galley,
                            visuals.warn_fg_color,
                        );
                    }
                    let response = if let Some(other) = row.clash
                        && let Some(other) = self.font.presets.get(other)
                    {
                        response.on_hover_text(format!(
                            "Same bank and program as “{}”. Players can only reach one of them.",
                            other.name
                        ))
                    } else if row.unused {
                        response.on_hover_text(match row.item {
                            Selection::Instrument(_) => "No preset uses this instrument",
                            _ => "No instrument of a preset uses this sample",
                        })
                    } else {
                        response
                    };

                    response.context_menu(|ui| {
                        match row.item {
                            Selection::Sample(index) => {
                                if ui.button("New instrument from sample").clicked() {
                                    cx.actions.push(Action::InstrumentFromSample(index));
                                    ui.close();
                                }
                                if ui.button("Export WAV…").clicked() {
                                    cx.actions.push(Action::ExportWav(index));
                                    ui.close();
                                }
                            }
                            Selection::Instrument(index)
                                if ui.button("New preset from instrument").clicked() =>
                            {
                                cx.actions.push(Action::PresetFromInstrument(index));
                                ui.close();
                            }
                            _ => {}
                        }
                        if ui.button("Duplicate").clicked() {
                            cx.actions.push(Action::Duplicate(row.item));
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            cx.actions.push(Action::Delete(row.item));
                            ui.close();
                        }
                    });
                }
            });
        });
        self.list_offset = output.state.clamped_offset().y;
    }
}
