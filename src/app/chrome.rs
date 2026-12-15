//! What surrounds the documents: the menu, the tabs, the status bar and
//! the dialogs.

use egui::{Align, Button, Layout, RichText, ScrollArea};

use super::doc::{Action, DragItem, DropHint, LoadMode, SaveKind};
use super::{APP_NAME, App, Dialog, OPEN, Pending, REDO, REPOSITORY, SAVE, UNDO, count, dnd};
use crate::model::SoundFont;
use std::sync::atomic::Ordering;

/// What a click in the tab bar asks for.
enum TabAction {
    Show(u64),
    Close(u64),
    CloseOthers(u64),
    Beside(u64),
    New,
    ToggleSplit,
    Drop(u64, DragItem),
}

impl App {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("top_bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui
                        .button("New")
                        .on_hover_text("Start an empty SoundFont in a new tab")
                        .clicked()
                    {
                        self.new_document();
                    }
                    if ui
                        .add(Button::new("Open…").shortcut_text(ctx.format_shortcut(&OPEN)))
                        .on_hover_text("Open SoundFonts in tabs of their own")
                        .clicked()
                    {
                        self.pick_files(LoadMode::Open, self.active_id(), &ctx);
                    }
                    if ui
                        .button("Open the demo")
                        .on_hover_text("A small synthesized SoundFont to play with")
                        .clicked()
                    {
                        self.queue.push((self.active_id(), Action::OpenDemo));
                    }
                    if ui
                        .button("Import…")
                        .on_hover_text("Add SoundFonts, SFZ instruments or audio files to this one")
                        .clicked()
                    {
                        self.pick_files(LoadMode::Import, self.active_id(), &ctx);
                    }
                    ui.separator();
                    if ui
                        .add(Button::new("Save").shortcut_text(ctx.format_shortcut(&SAVE)))
                        .clicked()
                    {
                        self.save_current(&ctx);
                    }
                    if ui.button("Save as SF2…").clicked() {
                        self.save(SaveKind::Sf2, None, &ctx);
                    }
                    if ui
                        .button("Save as SF3…")
                        .on_hover_text("Compressed with Ogg Vorbis")
                        .clicked()
                    {
                        self.save(SaveKind::Sf3, None, &ctx);
                    }
                    if ui
                        .button("Export as SFZ…")
                        .on_hover_text(if cfg!(target_arch = "wasm32") {
                            "One .sfz file per preset plus WAV samples, as a zip archive"
                        } else {
                            "One .sfz file per preset plus WAV samples, into a folder"
                        })
                        .clicked()
                    {
                        self.save(SaveKind::Sfz, None, &ctx);
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label("SF3 quality");
                        ui.add(
                            egui::Slider::new(&mut self.sf3_quality, 0.1..=1.0)
                                .step_by(0.1)
                                .fixed_decimals(1),
                        )
                        .on_hover_text(
                            "Ogg Vorbis quality for samples that are not compressed yet.\n\
                             Samples loaded from an SF3 are kept exactly as they are.",
                        );
                    });
                    ui.separator();
                    if ui.button("Close tab").clicked() {
                        self.request_close(self.active_id());
                    }
                    if !cfg!(target_arch = "wasm32") && ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                ui.menu_button("Edit", |ui| {
                    let id = self.active_id();
                    let doc = self.active_mut();
                    if ui
                        .add_enabled(
                            doc.history.can_undo(&doc.font),
                            Button::new("Undo").shortcut_text(ctx.format_shortcut(&UNDO)),
                        )
                        .clicked()
                    {
                        doc.history.undo(&mut doc.font);
                    }
                    if ui
                        .add_enabled(
                            !doc.history.redo.is_empty(),
                            Button::new("Redo").shortcut_text(ctx.format_shortcut(&REDO)),
                        )
                        .clicked()
                    {
                        doc.history.redo(&mut doc.font);
                    }
                    ui.separator();
                    if ui.button("New preset").clicked() {
                        self.queue.push((id, Action::NewPreset));
                    }
                    if ui.button("New instrument").clicked() {
                        self.queue.push((id, Action::NewInstrument));
                    }
                    ui.separator();
                    if ui
                        .button("Remove unused…")
                        .on_hover_text(
                            "Lists the instruments and samples no preset can reach, \
                             and asks before removing them",
                        )
                        .clicked()
                    {
                        self.queue.push((id, Action::RemoveUnused));
                    }
                });

                ui.menu_button("View", |ui| {
                    let mut split = self.right.is_some();
                    if ui
                        .checkbox(&mut split, "Split view")
                        .on_hover_text(SPLIT_HELP)
                        .clicked()
                    {
                        self.toggle_split();
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label("Theme");
                        egui::widgets::global_theme_preference_buttons(ui);
                    });
                });

                ui.menu_button("Help", |ui| {
                    ui.label("Play notes with the keyboard:");
                    ui.weak("Z S X D C …  and  Q 2 W 3 E …");
                    ui.weak("Space plays the selected sample");
                    ui.weak("A MIDI keyboard works too");
                    ui.separator();
                    ui.label("Drag from the lists:");
                    ui.weak("samples onto an instrument, instruments onto a preset,");
                    ui.weak("and anything onto another SoundFont to copy it");
                    ui.separator();
                    ui.hyperlink_to("Source code", REPOSITORY);
                    if ui.button("About").clicked() {
                        self.dialog = Some(Dialog::About);
                    }
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    egui::widgets::global_theme_preference_buttons(ui);
                });
            });
        });
    }

    /// One tab per open SoundFont.
    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut wanted = None;
        let active = self.active_id();
        let several = self.docs.len() > 1;
        egui::Panel::top("tab_bar").show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(Button::selectable(self.right.is_some(), "Split view"))
                        .on_hover_text(SPLIT_HELP)
                        .clicked()
                    {
                        wanted = Some(TabAction::ToggleSplit);
                    }
                    ui.separator();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ScrollArea::horizontal()
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                for doc in &self.docs {
                                    let shown = doc.id == self.left || Some(doc.id) == self.right;
                                    let mut text = RichText::new(doc.title());
                                    if doc.id == active {
                                        text = text.strong();
                                    }
                                    let where_it_is = doc
                                        .target
                                        .as_ref()
                                        .map_or("Not saved yet".to_owned(), |t| t.location());
                                    ui.spacing_mut().item_spacing.x = 1.0;
                                    let response = ui
                                        .add(Button::selectable(shown, text))
                                        .on_hover_text(where_it_is);
                                    if response.clicked() {
                                        wanted = Some(TabAction::Show(doc.id));
                                    }
                                    if response.middle_clicked() {
                                        wanted = Some(TabAction::Close(doc.id));
                                    }
                                    response.context_menu(|ui| {
                                        if ui.button("Show beside the other").clicked() {
                                            wanted = Some(TabAction::Beside(doc.id));
                                            ui.close();
                                        }
                                        if ui.button("Close").clicked() {
                                            wanted = Some(TabAction::Close(doc.id));
                                            ui.close();
                                        }
                                        if ui
                                            .add_enabled(several, Button::new("Close the others"))
                                            .clicked()
                                        {
                                            wanted = Some(TabAction::CloseOthers(doc.id));
                                            ui.close();
                                        }
                                    });
                                    // Things dragged onto a tab are copied
                                    // into its SoundFont.
                                    if let Some(item) =
                                        dnd::dragged_over(ui, &self.cx, response.rect)
                                        && item.doc != doc.id
                                    {
                                        let hint = DropHint {
                                            text: format!(
                                                "Copy the {} to {}",
                                                item.item.noun(),
                                                doc.name
                                            ),
                                            warning: false,
                                        };
                                        if dnd::claim(ui, &mut self.cx, response.rect, hint) {
                                            wanted = Some(TabAction::Drop(doc.id, (*item).clone()));
                                        }
                                    }
                                    if ui
                                        .add(Button::new("×").frame(false))
                                        .on_hover_text("Close")
                                        .clicked()
                                    {
                                        wanted = Some(TabAction::Close(doc.id));
                                    }
                                    ui.add_space(8.0);
                                }
                                if ui
                                    .button("➕")
                                    .on_hover_text("Start an empty SoundFont in a new tab")
                                    .clicked()
                                {
                                    wanted = Some(TabAction::New);
                                }
                            });
                    });
                });
            });
        });

        match wanted {
            Some(TabAction::Show(id)) => self.show(id),
            Some(TabAction::Close(id)) => self.request_close(id),
            Some(TabAction::CloseOthers(keep)) => {
                // Those with unsaved changes stay, to be closed by hand.
                let closable: Vec<u64> = self
                    .docs
                    .iter()
                    .filter(|doc| doc.id != keep && !doc.modified)
                    .map(|doc| doc.id)
                    .collect();
                for id in closable {
                    self.close(id);
                }
                self.show(keep);
            }
            Some(TabAction::Beside(id)) => self.show_beside(id),
            Some(TabAction::New) => {
                let id = self.new_id();
                self.docs.push(super::doc::Document::new(id));
                self.show(id);
            }
            Some(TabAction::ToggleSplit) => self.toggle_split(),
            Some(TabAction::Drop(id, item)) => self.queue.push((id, Action::CopyHere(item))),
            None => {}
        }
    }

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(error) = &self.audio.error {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("No sound: {error}"));
                } else {
                    ui.weak(&self.status);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let font = &self.active().font;
                    let bytes: usize = font.samples.iter().map(|s| s.data.memory()).sum();
                    ui.weak(format!(
                        "{} presets · {} instruments · {} samples · {:.1} MB",
                        font.presets.len(),
                        font.instruments.len(),
                        font.samples.len(),
                        bytes as f64 / 1_048_576.0
                    ));
                });
            });
        });
    }

    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(busy) = &self.busy {
            egui::Modal::new(egui::Id::unique("busy")).show(ctx, |ui| {
                ui.set_width(260.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.heading(&busy.label);
                });
                let total = busy.progress.total.load(Ordering::Relaxed);
                if total > 0 {
                    let done = busy.progress.done.load(Ordering::Relaxed);
                    ui.add(
                        egui::ProgressBar::new(done as f32 / total as f32)
                            .text(format!("{done} of {total} samples")),
                    );
                }
            });
            return;
        }

        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        let mut confirmed = false;
        let response = egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
            ui.set_width(380.0);
            match &dialog {
                Dialog::Confirm(pending) => {
                    let button = match pending {
                        Pending::Close(id) => {
                            let name = self.doc(*id).map_or("", |doc| doc.name.as_str());
                            ui.heading(format!("Close {name} without saving?"));
                            ui.label("It has changes that are not saved.");
                            "Close without saving"
                        }
                        Pending::Quit => {
                            ui.heading("Quit without saving?");
                            ui.label("These have changes that are not saved:");
                            for doc in self.docs.iter().filter(|doc| doc.modified) {
                                ui.label(format!("  •  {}", doc.name));
                            }
                            "Quit without saving"
                        }
                    };
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(button).clicked() {
                            confirmed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Message { title, lines } => {
                    ui.heading(title);
                    ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for line in lines {
                            ui.label(line);
                        }
                    });
                    ui.add_space(8.0);
                    if ui.button("OK").clicked() {
                        keep = false;
                    }
                }
                Dialog::RemoveUnused(id) => {
                    ui.heading("Remove unused");
                    let Some(doc) = self.doc(*id) else {
                        keep = false;
                        return;
                    };
                    let unused = Unused::of(&doc.font);
                    if unused.count() == 0 {
                        ui.label(
                            "Every instrument is used by a preset, and every sample by one of \
                             those instruments. There is nothing to remove.",
                        );
                        ui.add_space(8.0);
                        if ui.button("OK").clicked() {
                            keep = false;
                        }
                        return;
                    }
                    ui.label(
                        "No preset can reach these, so they cannot be played. Removing them \
                         makes the file smaller and changes nothing about how it sounds.",
                    );
                    ui.add_space(4.0);
                    ScrollArea::vertical()
                        .max_height(300.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if !unused.instruments.is_empty() {
                                ui.strong(count(unused.instruments.len(), "instrument"));
                                for name in &unused.instruments {
                                    ui.label(format!("  •  {name}"));
                                }
                                ui.add_space(4.0);
                            }
                            if !unused.samples.is_empty() {
                                ui.strong(format!(
                                    "{}, {:.1} MB",
                                    count(unused.samples.len(), "sample"),
                                    unused.bytes as f64 / 1_048_576.0
                                ));
                                for name in &unused.samples {
                                    ui.label(format!("  •  {name}"));
                                }
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(format!("Remove these {}", unused.count()))
                            .clicked()
                        {
                            confirmed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                        ui.weak("Undo brings them back.");
                    });
                }
                Dialog::SampleOnPreset { item, preset, doc } => {
                    ui.heading(dnd::SAMPLE_ON_PRESET);
                    let preset_name = self
                        .doc(*doc)
                        .and_then(|doc| doc.font.presets.get(*preset))
                        .map_or("the preset", |preset| preset.name.as_str());
                    ui.label(format!(
                        "A preset is made of instruments, and it is the instruments that are \
                         made of samples. So {} cannot go straight into {preset_name}.",
                        item.label
                    ));
                    ui.add_space(4.0);
                    ui.label(
                        "Drop the sample on an instrument instead, or let me wrap it in a new \
                         instrument and add that to the preset.",
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Make an instrument of it and add that").clicked() {
                            confirmed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::About => {
                    ui.heading(APP_NAME);
                    ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                    ui.label("A dirt simple editor for SF2, SF3 and SFZ instruments.");
                    ui.add_space(4.0);
                    ui.label("Licensed under MIT or Apache-2.0, at your option.");
                    ui.hyperlink(REPOSITORY);
                    ui.add_space(8.0);
                    if ui.button("Close").clicked() {
                        keep = false;
                    }
                }
            }
        });
        if response.should_close() {
            keep = false;
        }

        if !confirmed {
            if keep {
                self.dialog = Some(dialog);
            }
            return;
        }
        match dialog {
            Dialog::Confirm(Pending::Close(id)) => self.close(id),
            Dialog::Confirm(Pending::Quit) => {
                self.quit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Dialog::RemoveUnused(id) => {
                self.stop_all();
                if let Some(doc) = self.doc_mut(id) {
                    let (samples, instruments) = doc.font.remove_unused();
                    self.status = format!(
                        "Removed {} and {}",
                        count(samples, "sample"),
                        count(instruments, "instrument")
                    );
                }
            }
            Dialog::SampleOnPreset { doc, item, preset } => {
                if let Some(super::doc::Selection::Sample(sample)) = self.bring(&item, doc)
                    && let Some(doc) = self.doc_mut(doc)
                    && let Some(instrument) = super::instrument_from_sample(&mut doc.font, sample)
                    && let Some(preset) = doc.font.presets.get_mut(preset)
                {
                    preset.zones.push(crate::model::Zone::new(instrument));
                    self.status = format!(
                        "Made the instrument {} and added it to {}",
                        item.label, preset.name
                    );
                }
            }
            Dialog::Message { .. } | Dialog::About => {}
        }
    }

    pub(super) fn drop_overlay(ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("drop_overlay"),
        ));
        painter.rect_filled(rect, 0.0, egui::Color32::from_black_alpha(160));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Drop to open",
            egui::FontId::proportional(32.0),
            egui::Color32::WHITE,
        );
    }
}

const SPLIT_HELP: &str = "Show two SoundFonts side by side, to drag presets, instruments and \
                          samples from one into the other";

/// What "Remove unused" would remove, by name.
struct Unused {
    instruments: Vec<String>,
    samples: Vec<String>,
    /// The memory the samples take.
    bytes: usize,
}

impl Unused {
    fn of(font: &SoundFont) -> Self {
        let usage = font.usage();
        let unused_samples = || {
            font.samples
                .iter()
                .zip(&usage.samples)
                .filter(|(_, used)| !**used)
                .map(|(sample, _)| sample)
        };
        Self {
            instruments: font
                .instruments
                .iter()
                .zip(&usage.instruments)
                .filter(|(_, used)| !**used)
                .map(|(instrument, _)| instrument.name.clone())
                .collect(),
            samples: unused_samples().map(|sample| sample.name.clone()).collect(),
            bytes: unused_samples().map(|sample| sample.data.memory()).sum(),
        }
    }

    fn count(&self) -> usize {
        self.instruments.len() + self.samples.len()
    }
}
