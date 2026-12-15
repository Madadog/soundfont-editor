//! The piano keyboard at the bottom, for trying out sounds.

use egui::{Align2, Color32, FontId, Rect, Sense, Ui, pos2, vec2};

use super::doc::Selection;
use super::midi::{MidiIn, MidiState};
use super::{App, Source};
use crate::resolve;

const WHITE_KEYS: usize = 75;
const BLACK: [bool; 12] = [
    false, true, false, true, false, false, true, false, true, false, true, false,
];

/// How many white keys lie below `key`.
fn whites_before(key: usize) -> usize {
    const BEFORE: [usize; 12] = [0, 1, 1, 2, 2, 3, 4, 4, 5, 5, 6, 6];
    key / 12 * 7 + BEFORE[key % 12]
}

fn key_rect(area: Rect, white_width: f32, key: usize) -> Rect {
    let x = area.left() + whites_before(key) as f32 * white_width;
    if BLACK[key % 12] {
        let width = white_width * 0.62;
        Rect::from_min_size(
            pos2(x - width / 2.0, area.top()),
            vec2(width, area.height() * 0.62),
        )
    } else {
        Rect::from_min_size(pos2(x, area.top()), vec2(white_width, area.height()))
    }
}

impl App {
    /// Which keys make a sound with the current selection, and which are
    /// root keys of a zone.
    fn key_coverage(&self) -> ([bool; 128], [bool; 128]) {
        let mut covered = [false; 128];
        let mut roots = [false; 128];
        let doc = self.active();
        let font = &doc.font;
        let regions = match doc.selection {
            Selection::Preset(i) => resolve::preset_regions(font, i),
            Selection::Instrument(i) => resolve::instrument_regions(font, i),
            Selection::Sample(i) => {
                if let Some(sample) = font.samples.get(i) {
                    roots[usize::from(sample.original_key.min(127))] = true;
                }
                return ([true; 128], roots);
            }
            Selection::Info => resolve::preset_regions(font, 0),
        };
        for region in regions {
            for key in region.key_range.0..=region.key_range.1.min(127) {
                covered[usize::from(key)] = true;
            }
            let root = match region.value(crate::model::generator::OVERRIDING_ROOT_KEY) {
                -1 => font.samples.get(region.sample).map(|s| s.original_key),
                root => u8::try_from(root).ok(),
            };
            if let Some(root) = root.filter(|r| *r <= 127) {
                roots[usize::from(root)] = true;
            }
        }
        (covered, roots)
    }

    pub(super) fn keyboard_panel(&mut self, ui: &mut Ui) {
        egui::Panel::bottom("keyboard_panel")
            .resizable(false)
            .show(ui, |ui| {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label("Velocity");
                    ui.add(egui::Slider::new(&mut self.velocity, 1..=127));
                    ui.separator();
                    ui.label("Octave");
                    if ui.small_button("−").clicked() {
                        self.octave = (self.octave - 1).max(-4);
                    }
                    ui.monospace(format!("{:+}", self.octave));
                    if ui.small_button("+").clicked() {
                        self.octave = (self.octave + 1).min(4);
                    }
                    ui.weak("for the computer keyboard (Z S X D C…, Q 2 W 3 E…)");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("⏹").on_hover_text("Stop all sound").clicked() {
                            self.stop_all();
                            self.audio.send(crate::synth::Command::AllOff);
                        }
                        let voices = self
                            .audio
                            .shared
                            .active_voices
                            .load(std::sync::atomic::Ordering::Relaxed);
                        if voices > 0 {
                            let noun = if voices == 1 { "voice" } else { "voices" };
                            ui.weak(format!("{voices} {noun}"));
                        }
                        ui.separator();
                        self.midi_status(ui);
                    });
                });
                self.piano(ui);
                ui.add_space(2.0);
            });
    }

    /// Which MIDI inputs are listened to, or how to get there.
    fn midi_status(&mut self, ui: &mut Ui) {
        let warn = ui.visuals().warn_fg_color;
        match self.midi.state {
            MidiState::Off if MidiIn::ASKS_FIRST => {
                if ui
                    .button("Connect MIDI")
                    .on_hover_text(
                        "Play with a MIDI keyboard. The browser will ask whether this page \
                         may use your MIDI devices.",
                    )
                    .clicked()
                {
                    self.midi.start(ui.ctx());
                }
                if let Some(error) = &self.midi.error {
                    ui.colored_label(warn, format!("No MIDI: {error}"));
                }
            }
            MidiState::Off => {
                if let Some(error) = &self.midi.error {
                    ui.colored_label(warn, "No MIDI").on_hover_text(error);
                }
            }
            MidiState::On if self.midi.ports.is_empty() => {
                ui.weak("MIDI: nothing plugged in")
                    .on_hover_text("Plug in a MIDI keyboard to play with it");
            }
            MidiState::On => {
                let names = self.midi.ports.join(", ");
                ui.add(
                    egui::Label::new(egui::RichText::new(format!("MIDI: {names}")).weak())
                        .truncate(),
                )
                .on_hover_text(format!(
                    "Listening to {names}.\nNotes play what is selected; the sustain pedal works."
                ));
            }
        }
    }

    fn piano(&mut self, ui: &mut Ui) {
        let (covered, roots) = self.key_coverage();
        let size = vec2(ui.available_width(), 64.0);
        let (response, painter) = ui.allocate_painter(size, Sense::click_and_drag());
        let area = response.rect;
        let white_width = area.width() / WHITE_KEYS as f32;
        let dark = ui.visuals().dark_mode;
        let accent = ui.visuals().selection.bg_fill;
        let outline = if dark {
            Color32::from_gray(20)
        } else {
            Color32::from_gray(110)
        };

        let is_down = |key: usize| self.notes.iter().any(|note| usize::from(note.key) == key);

        // White keys first, black keys on top.
        for black in [false, true] {
            for key in (0..128).filter(|k| BLACK[k % 12] == black) {
                let rect = key_rect(area, white_width, key);
                let fill = if is_down(key) {
                    accent
                } else {
                    match (black, covered[key]) {
                        (false, true) => Color32::from_gray(245),
                        (false, false) => Color32::from_gray(if dark { 130 } else { 190 }),
                        (true, true) => Color32::from_gray(25),
                        (true, false) => Color32::from_gray(if dark { 70 } else { 120 }),
                    }
                };
                painter.rect_filled(rect.shrink(0.5), 2.0, fill);
                painter.rect_stroke(rect, 2.0, (1.0, outline), egui::StrokeKind::Inside);
                if roots[key] {
                    let center = pos2(rect.center().x, rect.bottom() - 6.0);
                    painter.circle_filled(center, 2.5, accent);
                }
                if !black && key % 12 == 0 && white_width > 9.0 {
                    painter.text(
                        pos2(rect.center().x, rect.bottom() - 12.0),
                        Align2::CENTER_BOTTOM,
                        format!("C{}", key as i32 / 12 - 1),
                        FontId::proportional(9.0),
                        Color32::from_gray(90),
                    );
                }
            }
        }

        // The mouse plays, and sliding along the keys is a glissando.
        let pointed = response
            .interact_pointer_pos()
            .filter(|_| response.is_pointer_button_down_on())
            .and_then(|pos| {
                let hit = |black: bool| {
                    (0..128usize)
                        .filter(|k| BLACK[k % 12] == black)
                        .find(|k| key_rect(area, white_width, *k).contains(pos))
                };
                hit(true).or_else(|| hit(false))
            })
            .map(|key| key as u8);
        if pointed != self.mouse_key {
            if let Some(old) = self.mouse_key.take() {
                self.release(Source::Mouse, old);
            }
            if let Some(new) = pointed {
                self.press(Source::Mouse, new, self.velocity, None);
                self.mouse_key = Some(new);
            }
        }
        if let Some(pos) = response.hover_pos() {
            let hit = |black: bool| {
                (0..128usize)
                    .filter(|k| BLACK[k % 12] == black)
                    .find(|k| key_rect(area, white_width, *k).contains(pos))
            };
            if let Some(key) = hit(true).or_else(|| hit(false)) {
                response.on_hover_text_at_pointer(format!(
                    "{} ({key})",
                    crate::model::note_name(key as u8)
                ));
            }
        }
    }
}
