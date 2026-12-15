//! The editor application.

mod chrome;
mod dnd;
mod doc;
mod editors;
mod keyboard;
mod keymap;
mod list;
mod midi;
mod platform;
mod spectrogram;
mod waveform;
mod widgets;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use egui::{Key, KeyboardShortcut, Modifiers};

use crate::audio::AudioOut;
use crate::codec;
use crate::import::{self, Loaded};
use crate::model::{Instrument, Preset, SampleKind, SoundFont, Zone, generator};
use crate::sf2::{self, Format};
use crate::sfz;
use crate::synth::{self, Command, Target, WATCHED_NOTE};
use doc::{Action, Document, DragItem, Held, LoadMode, SaveKind, Selection, Session};
use midi::MidiIn;
use platform::SaveTarget;

const APP_NAME: &str = "SoundFont Editor";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const REDO_ALT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const CLOSE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::W);

/// Where a held note is played from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The piano at the bottom.
    Mouse,
    /// The computer keyboard.
    Computer,
    Midi,
    /// The key map of an instrument or preset.
    Map,
}

#[derive(Clone, Copy, Debug)]
struct Note {
    source: Source,
    key: u8,
    velocity: u8,
}

/// The id the synth knows a held note by.
fn note_id(source: Source, key: u8) -> u32 {
    source as u32 * 128 + u32::from(key)
}

/// Results of background work.
enum Event {
    Loaded {
        result: Result<Loaded, String>,
        mode: LoadMode,
        /// The document that asked.
        doc: u64,
    },
    Saved {
        result: Result<(), String>,
        target: SaveTarget,
        kind: SaveKind,
        font: SoundFont,
        doc: u64,
    },
    Cancelled,
    Done(Result<String, String>),
}

#[derive(Default)]
struct Progress {
    done: AtomicUsize,
    total: AtomicUsize,
}

struct Busy {
    label: String,
    progress: Arc<Progress>,
}

/// An action that would throw away unsaved changes.
enum Pending {
    Close(u64),
    Quit,
}

enum Dialog {
    Confirm(Pending),
    Message {
        title: String,
        lines: Vec<String>,
    },
    /// What "Remove unused" would remove from this document.
    RemoveUnused(u64),
    /// A sample was dropped on a preset of this document.
    SampleOnPreset {
        doc: u64,
        item: DragItem,
        preset: usize,
    },
    About,
}

pub struct App {
    /// The open SoundFonts, in tab order. Never empty.
    docs: Vec<Document>,
    next_id: u64,
    /// The document shown, or shown on the left of a split view.
    left: u64,
    /// The document shown on the right of a split view.
    right: Option<u64>,
    /// Which of the two has the focus: 0 or 1.
    focus: usize,
    /// How much of the width the left half of a split view takes.
    split: f32,
    /// What the panes want done, with the document each is about.
    queue: Vec<(u64, Action)>,
    cx: Session,

    audio: AudioOut,
    midi: MidiIn,
    velocity: u8,
    octave: i32,
    /// The notes held down right now.
    notes: Vec<Note>,
    mouse_key: Option<u8>,
    computer_keys: BTreeSet<u8>,
    /// The sustain pedal, and the MIDI keys let go of while it is down.
    pedal: bool,
    pedalled: Vec<u8>,

    sender: Sender<Event>,
    receiver: Receiver<Event>,
    busy: Option<Busy>,
    dialog: Option<Dialog>,
    status: String,
    sf3_quality: f32,
    quit_confirmed: bool,
    title: String,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Lists stop where they end, instead of stretching past the end
        // and creeping back.
        cc.egui_ctx
            .all_styles_mut(|style| style.spacing.scroll.kinetic.rubber_band = false);

        let (sender, receiver) = channel();
        let mut app = Self {
            docs: vec![Document::new(1)],
            next_id: 2,
            left: 1,
            right: None,
            focus: 0,
            split: 0.5,
            queue: Vec::new(),
            cx: Session::default(),
            audio: AudioOut::default(),
            midi: MidiIn::default(),
            velocity: 100,
            octave: 0,
            notes: Vec::new(),
            mouse_key: None,
            computer_keys: BTreeSet::new(),
            pedal: false,
            pedalled: Vec::new(),
            sender,
            receiver,
            busy: None,
            dialog: None,
            status: String::new(),
            sf3_quality: 0.5,
            quit_confirmed: false,
            title: String::new(),
        };
        if !MidiIn::ASKS_FIRST {
            app.midi.start(&cc.egui_ctx);
        }

        // Files given on the command line, as "Open with" does.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let paths: Vec<std::path::PathBuf> =
                std::env::args_os().skip(1).map(Into::into).collect();
            if !paths.is_empty() {
                let send = app.send_when_done(&cc.egui_ctx);
                platform::spawn(async move {
                    let mut files = Vec::new();
                    for path in &paths {
                        read_dropped(path, &mut files, 0);
                    }
                    load_and_send(files, LoadMode::Open, 1, &send);
                });
            }
        }
        app
    }

    // ------------------------------------------------------------------------
    // Documents

    fn index_of(&self, id: u64) -> Option<usize> {
        self.docs.iter().position(|doc| doc.id == id)
    }

    fn doc(&self, id: u64) -> Option<&Document> {
        self.docs.iter().find(|doc| doc.id == id)
    }

    fn doc_mut(&mut self, id: u64) -> Option<&mut Document> {
        self.docs.iter_mut().find(|doc| doc.id == id)
    }

    /// The document with the focus.
    fn active_id(&self) -> u64 {
        match self.right {
            Some(right) if self.focus == 1 => right,
            _ => self.left,
        }
    }

    fn active(&self) -> &Document {
        self.doc(self.active_id()).unwrap_or(&self.docs[0])
    }

    fn active_mut(&mut self) -> &mut Document {
        let index = self.index_of(self.active_id()).unwrap_or(0);
        &mut self.docs[index]
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Bring a document to the front, in the half that has the focus.
    fn show(&mut self, id: u64) {
        if self.right == Some(id) {
            self.focus = 1;
        } else if self.left == id {
            self.focus = 0;
        } else if self.right.is_some() && self.focus == 1 {
            self.right = Some(id);
        } else {
            self.left = id;
            self.focus = 0;
        }
        self.release_all();
    }

    fn new_document(&mut self) {
        if self.active().is_blank() {
            return;
        }
        let id = self.new_id();
        self.docs.push(Document::new(id));
        self.show(id);
    }

    fn request_close(&mut self, id: u64) {
        if self.doc(id).is_some_and(|doc| doc.modified) {
            self.dialog = Some(Dialog::Confirm(Pending::Close(id)));
        } else {
            self.close(id);
        }
    }

    fn close(&mut self, id: u64) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        self.stop_all();
        self.docs.remove(index);
        if self.right == Some(id) {
            self.right = None;
        }
        if self.left == id {
            // The other half takes over, or else a neighbouring tab.
            let neighbour = index.min(self.docs.len().saturating_sub(1));
            if let Some(right) = self.right.take() {
                self.left = right;
            } else if let Some(doc) = self.docs.get(neighbour) {
                self.left = doc.id;
            }
        }
        self.fix_panes();
    }

    /// Make sure there is a document and that what is shown exists.
    fn fix_panes(&mut self) {
        if self.docs.is_empty() {
            let id = self.new_id();
            self.docs.push(Document::new(id));
        }
        if self.index_of(self.left).is_none() {
            self.left = self.docs[0].id;
        }
        if self
            .right
            .is_some_and(|right| right == self.left || self.index_of(right).is_none())
        {
            self.right = None;
        }
        if self.right.is_none() {
            self.focus = 0;
        }
    }

    fn toggle_split(&mut self) {
        if let Some(right) = self.right.take() {
            // Keep looking at what had the focus.
            if self.focus == 1 {
                self.left = right;
            }
            self.focus = 0;
            return;
        }
        // The next tab goes on the right. With only one SoundFont open, an
        // empty one does, ready to have things dragged into it.
        let index = self.index_of(self.left).unwrap_or(0);
        let other = self
            .docs
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|i| self.docs.get(i)))
            .map(|doc| doc.id);
        let other = other.unwrap_or_else(|| {
            let id = self.new_id();
            self.docs.push(Document::new(id));
            id
        });
        self.right = Some(other);
    }

    fn show_beside(&mut self, id: u64) {
        if self.left == id {
            if self.right.is_none() {
                self.toggle_split();
            }
            self.focus = 0;
        } else {
            self.right = Some(id);
            self.focus = 1;
        }
    }

    fn show_warnings(&mut self, title: &str, warnings: Vec<String>) {
        if !warnings.is_empty() {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                lines: warnings,
            });
        }
    }

    fn apply_loaded(&mut self, mut loaded: Loaded, mode: LoadMode, id: u64) {
        let warnings = std::mem::take(&mut loaded.warnings);
        match mode {
            LoadMode::Open if loaded.is_font => {
                self.status = format!("Opened {}", loaded.name);
                self.stop_all();
                // An untouched empty document makes way; anything else
                // stays open beside the new one.
                match self.index_of(id).filter(|i| self.docs[*i].is_blank()) {
                    Some(index) => {
                        self.docs[index] = Document::from_loaded(id, loaded);
                        self.show(id);
                    }
                    None => {
                        let id = self.new_id();
                        self.docs.push(Document::from_loaded(id, loaded));
                        self.show(id);
                    }
                }
            }
            LoadMode::Open | LoadMode::Import => {
                let id = if self.index_of(id).is_some() {
                    id
                } else {
                    self.active_id()
                };
                let Some(doc) = self.doc_mut(id) else {
                    return;
                };
                let first_sample = doc.font.samples.len();
                let first_preset = doc.font.presets.len();
                let (samples, presets) = (loaded.font.samples.len(), loaded.font.presets.len());
                if doc.font.is_empty() && loaded.is_font {
                    doc.font.info = loaded.font.info.clone();
                    doc.name = loaded.name.clone();
                }
                doc.font.merge(loaded.font);
                doc.select(if presets > 0 {
                    Selection::Preset(first_preset)
                } else {
                    Selection::Sample(first_sample)
                });
                self.status = format!(
                    "Imported {} and {}",
                    count(samples, "sample"),
                    count(presets, "preset")
                );
            }
            LoadMode::IntoInstrument(index) => {
                let Some(doc) = self.doc_mut(id) else {
                    return;
                };
                let font = &mut doc.font;
                let first = font.samples.len();
                if font.instruments.get(index).is_none() {
                    return;
                }
                font.samples
                    .extend(loaded.font.samples.into_iter().map(|mut s| {
                        s.link = s.link.map(|l| l + first);
                        s
                    }));
                let instrument = &mut font.instruments[index];
                doc.zone = Some(instrument.zones.len());
                for (index, sample) in font.samples.iter().enumerate().skip(first) {
                    let mut zone = Zone::new(index);
                    match sample.kind {
                        SampleKind::Left => zone.set(generator::PAN, Some(-500)),
                        SampleKind::Right => zone.set(generator::PAN, Some(500)),
                        _ => {}
                    }
                    if sample.has_loop() {
                        zone.set(generator::SAMPLE_MODES, Some(1));
                    }
                    instrument.zones.push(zone);
                }
                self.status = format!("Added {}", count(font.samples.len() - first, "zone"));
            }
            LoadMode::ReplaceSample(index) => {
                let Some(doc) = self.doc_mut(id) else {
                    return;
                };
                let (Some(sample), Some(new)) = (
                    doc.font.samples.get_mut(index),
                    loaded.font.samples.into_iter().next(),
                ) else {
                    return;
                };
                sample.data = new.data;
                sample.sample_rate = new.sample_rate;
                sample.loop_start = new.loop_start;
                sample.loop_end = new.loop_end;
                self.status = "Replaced the sample audio".to_owned();
            }
        }
        self.show_warnings("Some things did not load", warnings);
    }

    // ------------------------------------------------------------------------
    // Background work

    fn send_when_done(&self, ctx: &egui::Context) -> impl Fn(Event) + Send + 'static {
        let sender = self.sender.clone();
        let ctx = ctx.clone();
        move |event| {
            // The app is gone if this fails.
            let _ignored = sender.send(event);
            ctx.request_repaint();
        }
    }

    fn pick_files(&mut self, mode: LoadMode, doc: u64, ctx: &egui::Context) {
        let audio_only = matches!(
            mode,
            LoadMode::IntoInstrument(_) | LoadMode::ReplaceSample(_)
        );
        let mut extensions: Vec<&str> = codec::AUDIO_EXTENSIONS.to_vec();
        let filter = if audio_only {
            "Audio files"
        } else {
            extensions.splice(0..0, import::FONT_EXTENSIONS.iter().copied());
            "SoundFonts and audio"
        };
        let pick = platform::pick_files(filter, &extensions);
        let send = self.send_when_done(ctx);
        platform::spawn(async move {
            let files = pick.await;
            if !files.is_empty() {
                load_and_send(files, mode, doc, &send);
            }
        });
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() || self.busy.is_some() {
            return;
        }
        let send = self.send_when_done(ctx);
        let doc = self.active_id();
        platform::spawn(async move {
            let mut files = Vec::new();
            for file in dropped {
                #[cfg(not(target_arch = "wasm32"))]
                read_dropped(file.path(), &mut files, 0);
                #[cfg(target_arch = "wasm32")]
                if let Ok(bytes) = file.bytes_async().await {
                    files.push(import::InputFile {
                        name: file.path().to_string_lossy().into_owned(),
                        path: None,
                        bytes,
                    });
                }
            }
            load_and_send(files, LoadMode::Open, doc, &send);
        });
    }

    /// Save the document with the focus.
    fn save(&mut self, kind: SaveKind, target: Option<SaveTarget>, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let doc = self.active();
        let (id, font, name) = (doc.id, doc.font.clone(), doc.name.clone());
        let quality = self.sf3_quality;
        let progress = Arc::new(Progress::default());
        self.busy = Some(Busy {
            label: match kind {
                SaveKind::Sfz => "Exporting…".to_owned(),
                _ => "Saving…".to_owned(),
            },
            progress: Arc::clone(&progress),
        });
        let pick = match (&target, kind) {
            (Some(_), _) => None,
            (None, SaveKind::Sf2) => Some(platform::pick_save_file(&name, "SoundFont 2", "sf2")),
            (None, SaveKind::Sf3) => Some(platform::pick_save_file(&name, "SoundFont 3", "sf3")),
            (None, SaveKind::Sfz) => Some(platform::pick_save_folder(&name)),
        };
        let send = self.send_when_done(ctx);
        let repaint = ctx.clone();
        platform::spawn(async move {
            let target = match (target, pick) {
                (Some(target), _) => Some(target),
                (None, Some(pick)) => pick.await,
                (None, None) => None,
            };
            let Some(target) = target else {
                send(Event::Cancelled);
                return;
            };
            let result = write_font(&font, kind, quality, &target, &progress, &repaint).await;
            send(Event::Saved {
                result,
                target,
                kind,
                font,
                doc: id,
            });
        });
    }

    /// "Save": write to where the document came from, or ask.
    fn save_current(&mut self, ctx: &egui::Context) {
        let doc = self.active();
        let kind = if doc.format == SaveKind::Sfz {
            SaveKind::Sf2
        } else {
            doc.format
        };
        self.save(kind, doc.target.clone(), ctx);
    }

    fn export_wav(&mut self, doc: u64, index: usize, ctx: &egui::Context) {
        let Some(sample) = self
            .doc(doc)
            .and_then(|doc| doc.font.samples.get(index))
            .cloned()
        else {
            return;
        };
        let pick = platform::pick_save_file(&sfz_safe_name(&sample.name), "WAV audio", "wav");
        let send = self.send_when_done(ctx);
        platform::spawn(async move {
            let Some(target) = pick.await else {
                return;
            };
            let loop_points = sample
                .has_loop()
                .then_some((sample.loop_start, sample.loop_end));
            let wav = codec::encode_wav(
                sample.data.pcm(),
                sample.sample_rate,
                sample.original_key,
                sample.pitch_correction,
                loop_points,
            );
            let result = platform::write_file(&target, wav).await;
            send(Event::Done(
                result.map(|()| format!("Exported {}", target.display_name())),
            ));
        });
    }

    fn poll_events(&mut self) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                Event::Loaded { result, mode, doc } => match result {
                    Ok(loaded) => self.apply_loaded(loaded, mode, doc),
                    Err(err) => self.error("Could not open", err),
                },
                Event::Saved {
                    result,
                    target,
                    kind,
                    font,
                    doc,
                } => {
                    self.busy = None;
                    match result {
                        Ok(()) if kind == SaveKind::Sfz => {
                            self.status = format!("Exported SFZ to {}", target.display_name());
                        }
                        Ok(()) => {
                            let file_name = target.display_name();
                            self.status = format!("Saved {file_name}");
                            if let Some(doc) = self.doc_mut(doc) {
                                doc.name = file_name
                                    .rsplit_once('.')
                                    .map_or(file_name.clone(), |(stem, _)| stem.to_owned());
                                doc.saved = font;
                                doc.format = kind;
                                doc.target = Some(target);
                            }
                        }
                        Err(err) => self.error("Could not save", err),
                    }
                }
                Event::Cancelled => self.busy = None,
                Event::Done(Ok(message)) => self.status = message,
                Event::Done(Err(err)) => self.error("Something went wrong", err),
            }
        }
    }

    fn error(&mut self, title: &str, message: String) {
        self.dialog = Some(Dialog::Message {
            title: title.to_owned(),
            lines: message.lines().map(str::to_owned).collect(),
        });
    }

    // ------------------------------------------------------------------------
    // Sound

    /// Start a note. It sounds through what the document shows.
    fn press(&mut self, source: Source, key: u8, velocity: u8, doc: Option<u64>) {
        let id = note_id(source, key);
        if self
            .notes
            .iter()
            .any(|n| n.source == source && n.key == key)
            || (source == Source::Midi && self.pedalled.contains(&key))
        {
            // Struck again before it was let go.
            self.notes.retain(|n| !(n.source == source && n.key == key));
            self.pedalled.retain(|k| *k != key);
            self.audio.send(Command::NoteOff { id });
        }
        let doc = doc.unwrap_or_else(|| self.active_id());
        if let Some(doc) = self.doc(doc) {
            let target = match doc.selection {
                Selection::Preset(i) => Some(Target::Preset(i)),
                Selection::Instrument(i) => Some(Target::Instrument(i)),
                Selection::Sample(i) => Some(Target::Sample(i)),
                Selection::Info => (!doc.font.presets.is_empty()).then_some(Target::Preset(0)),
            };
            if let Some(target) = target {
                let voices = synth::voices_for_note(&doc.font, target, key, velocity);
                if !voices.is_empty() {
                    self.audio.send(Command::NoteOn { id, voices });
                }
            }
        }
        self.notes.push(Note {
            source,
            key,
            velocity,
        });
    }

    fn release(&mut self, source: Source, key: u8) {
        let held = self.notes.len();
        self.notes.retain(|n| !(n.source == source && n.key == key));
        if self.notes.len() == held {
            return;
        }
        if source == Source::Midi && self.pedal {
            // The pedal keeps it sounding.
            self.pedalled.push(key);
        } else {
            self.audio.send(Command::NoteOff {
                id: note_id(source, key),
            });
        }
    }

    /// Let go of every held note.
    fn release_all(&mut self) {
        for note in std::mem::take(&mut self.notes) {
            self.audio.send(Command::NoteOff {
                id: note_id(note.source, note.key),
            });
        }
        for key in std::mem::take(&mut self.pedalled) {
            self.audio.send(Command::NoteOff {
                id: note_id(Source::Midi, key),
            });
        }
        self.mouse_key = None;
        self.cx.map_key = None;
    }

    /// Play a sample as it is, at its own pitch.
    fn play_sample(&mut self, doc: u64, index: usize) {
        let loop_playback = self.cx.loop_playback;
        let Some(doc) = self.doc(doc) else {
            return;
        };
        let Some(sample) = doc.font.samples.get(index) else {
            return;
        };
        let mut voices =
            synth::voices_for_note(&doc.font, Target::Sample(index), sample.original_key, 127);
        for voice in &mut voices {
            // Play at the nominal rate, ignoring the pitch correction.
            voice.playback_hz = f64::from(sample.sample_rate);
            if !loop_playback {
                voice.loop_mode = synth::LoopMode::Off;
            }
        }
        self.audio.send(Command::NoteOff { id: WATCHED_NOTE });
        self.audio.send(Command::NoteOn {
            id: WATCHED_NOTE,
            voices,
        });
    }

    fn stop_all(&mut self) {
        if self.audio.is_playing() {
            self.audio.send(Command::AllOff);
        }
        self.notes.clear();
        self.pedalled.clear();
        self.mouse_key = None;
        self.cx.map_key = None;
    }

    fn poll_midi(&mut self) {
        for [status, first, second] in self.midi.poll() {
            let (first, second) = (first & 0x7F, second & 0x7F);
            match status & 0xF0 {
                0x90 if second > 0 => self.press(Source::Midi, first, second, None),
                0x80 | 0x90 => self.release(Source::Midi, first),
                // Controllers: the sustain pedal, and the two "all off"s.
                0xB0 => match first {
                    64 => {
                        self.pedal = second >= 64;
                        if !self.pedal {
                            for key in std::mem::take(&mut self.pedalled) {
                                self.audio.send(Command::NoteOff {
                                    id: note_id(Source::Midi, key),
                                });
                            }
                        }
                    }
                    120 | 123 => self.stop_all(),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    /// Play notes from the computer keyboard, tracker style.
    fn computer_keyboard(&mut self, ctx: &egui::Context) {
        const LOWER: [Key; 13] = [
            Key::Z,
            Key::S,
            Key::X,
            Key::D,
            Key::C,
            Key::V,
            Key::G,
            Key::B,
            Key::H,
            Key::N,
            Key::J,
            Key::M,
            Key::Comma,
        ];
        const UPPER: [Key; 17] = [
            Key::Q,
            Key::Num2,
            Key::W,
            Key::Num3,
            Key::E,
            Key::R,
            Key::Num5,
            Key::T,
            Key::Num6,
            Key::Y,
            Key::Num7,
            Key::U,
            Key::I,
            Key::Num9,
            Key::O,
            Key::Num0,
            Key::P,
        ];
        let typing = ctx.egui_wants_keyboard_input() || self.dialog.is_some();
        let mut down = BTreeSet::new();
        if !typing {
            ctx.input(|input| {
                if input.modifiers.any() {
                    return;
                }
                let base = 48 + 12 * self.octave;
                let rows = [(&LOWER[..], base), (&UPPER[..], base + 12)];
                for (keys, start) in rows {
                    for (offset, key) in keys.iter().enumerate() {
                        let note = start + offset as i32;
                        if input.key_down(*key) && (0..=127).contains(&note) {
                            down.insert(note as u8);
                        }
                    }
                }
            });
        }
        let released: Vec<u8> = self.computer_keys.difference(&down).copied().collect();
        let pressed: Vec<u8> = down.difference(&self.computer_keys).copied().collect();
        for key in released {
            self.release(Source::Computer, key);
        }
        for key in pressed {
            self.press(Source::Computer, key, self.velocity, None);
        }
        self.computer_keys = down;
    }

    // ------------------------------------------------------------------------
    // Actions

    /// Bring something that was dragged into the document `to`, copying it
    /// if it comes from another one. Returns what it is there.
    fn bring(&mut self, item: &DragItem, to: u64) -> Option<Selection> {
        if item.doc == to {
            return Some(item.item);
        }
        let (from, to) = (self.index_of(item.doc)?, self.index_of(to)?);
        let (source, target) = if from < to {
            let (head, tail) = self.docs.split_at_mut(to);
            (&head[from], &mut tail[0])
        } else {
            let (head, tail) = self.docs.split_at_mut(from);
            (&tail[0], &mut head[to])
        };
        let (source, target) = (&source.font, &mut target.font);
        match item.item {
            Selection::Sample(i) => target.copy_sample_from(source, i).map(Selection::Sample),
            Selection::Instrument(i) => target
                .copy_instrument_from(source, i)
                .map(Selection::Instrument),
            Selection::Preset(i) => target.copy_preset_from(source, i).map(Selection::Preset),
            Selection::Info => None,
        }
    }

    /// A sample or instrument was dropped on an instrument or preset.
    fn drop_on_zones(&mut self, id: u64, item: &DragItem, parent: Selection, zone: Option<usize>) {
        let Some(local) = self.bring(item, id) else {
            return;
        };
        let Some(doc) = self.doc_mut(id) else {
            return;
        };
        let (target, new_zones) = match (local, parent) {
            (Selection::Sample(sample), Selection::Instrument(_)) => {
                (sample, doc.font.zones_for_sample(sample))
            }
            (Selection::Instrument(instrument), Selection::Preset(_)) => {
                (instrument, vec![Zone::new(instrument)])
            }
            _ => return,
        };
        let shown = doc.selection == parent;
        let parent_name = doc.item_name(parent).unwrap_or_default().to_owned();
        let Some(zones) = doc.zones_mut(parent) else {
            return;
        };
        let status = match zone {
            Some(zone) => {
                let Some(existing) = zones.get_mut(zone) else {
                    return;
                };
                existing.target = target;
                format!("Zone {} now plays {}", zone + 1, item.label)
            }
            None => {
                let first = zones.len();
                let pair = new_zones.len() > 1;
                zones.extend(new_zones);
                if shown {
                    doc.zone = Some(first);
                }
                format!(
                    "Added {}{} to {parent_name}",
                    item.label,
                    if pair { " (both sides of it)" } else { "" }
                )
            }
        };
        self.status = status;
    }

    fn run_actions(&mut self, ctx: &egui::Context) {
        for (id, action) in std::mem::take(&mut self.queue) {
            match action {
                Action::Select(selection) => {
                    if let Some(doc) = self.doc_mut(id) {
                        doc.select(selection);
                    }
                }
                Action::Delete(selection) => {
                    self.stop_all();
                    if let Some(doc) = self.doc_mut(id) {
                        match selection {
                            Selection::Preset(i) => doc.font.remove_preset(i),
                            Selection::Instrument(i) => doc.font.remove_instrument(i),
                            Selection::Sample(i) => doc.font.remove_sample(i),
                            Selection::Info => {}
                        }
                    }
                }
                Action::Duplicate(selection) => {
                    if let Some(doc) = self.doc_mut(id) {
                        duplicate(doc, selection);
                    }
                }
                Action::NewPreset => {
                    if let Some(doc) = self.doc_mut(id) {
                        let (bank, program) = doc.font.free_preset_slot();
                        doc.font.presets.push(Preset {
                            name: "New preset".to_owned(),
                            bank,
                            program,
                            ..Preset::default()
                        });
                        doc.select(Selection::Preset(doc.font.presets.len() - 1));
                    }
                }
                Action::NewInstrument => {
                    if let Some(doc) = self.doc_mut(id) {
                        doc.font.instruments.push(Instrument {
                            name: "New instrument".to_owned(),
                            ..Instrument::default()
                        });
                        doc.select(Selection::Instrument(doc.font.instruments.len() - 1));
                    }
                }
                Action::InstrumentFromSample(index) => {
                    if let Some(doc) = self.doc_mut(id)
                        && let Some(instrument) = instrument_from_sample(&mut doc.font, index)
                    {
                        // And a preset, so that it can be played right away.
                        let (bank, program) = doc.font.free_preset_slot();
                        doc.font.presets.push(Preset {
                            name: doc.font.instruments[instrument].name.clone(),
                            bank,
                            program,
                            zones: vec![Zone::new(instrument)],
                            ..Preset::default()
                        });
                        doc.select(Selection::Instrument(instrument));
                    }
                }
                Action::PresetFromInstrument(index) => {
                    if let Some(doc) = self.doc_mut(id)
                        && let Some(instrument) = doc.font.instruments.get(index)
                    {
                        let name = instrument.name.clone();
                        let (bank, program) = doc.font.free_preset_slot();
                        doc.font.presets.push(Preset {
                            name,
                            bank,
                            program,
                            zones: vec![Zone::new(index)],
                            ..Preset::default()
                        });
                        doc.select(Selection::Preset(doc.font.presets.len() - 1));
                    }
                }
                Action::ExportWav(index) => self.export_wav(id, index, ctx),
                Action::PickFiles(mode) => self.pick_files(mode, id, ctx),
                Action::OpenDemo => self.apply_loaded(
                    Loaded {
                        font: crate::demo::font(),
                        warnings: Vec::new(),
                        name: "Demo".to_owned(),
                        is_font: true,
                        origin: None,
                    },
                    LoadMode::Open,
                    id,
                ),
                Action::PlaySample(index) => self.play_sample(id, index),
                Action::Stop => self.audio.send(Command::AllOff),
                Action::NoteOn(key, velocity) => self.press(Source::Map, key, velocity, Some(id)),
                Action::NoteOff(key) => self.release(Source::Map, key),
                Action::RemoveUnused => self.dialog = Some(Dialog::RemoveUnused(id)),
                Action::FreeSlot(index) => {
                    if let Some(doc) = self.doc_mut(id) {
                        let slot = doc.font.free_preset_slot();
                        if let Some(preset) = doc.font.presets.get_mut(index) {
                            (preset.bank, preset.program) = slot;
                        }
                    }
                }
                Action::DropOnZones { item, parent, zone } => {
                    self.drop_on_zones(id, &item, parent, zone);
                }
                Action::CopyHere(item) => {
                    let from = self
                        .doc(item.doc)
                        .map_or_else(String::new, |doc| doc.name.clone());
                    if let Some(local) = self.bring(&item, id) {
                        if let Some(doc) = self.doc_mut(id) {
                            doc.select(local);
                        }
                        self.status =
                            format!("Copied the {} {} from {from}", item.item.noun(), item.label);
                    }
                }
                Action::SampleOnPreset { item, preset } => {
                    self.dialog = Some(Dialog::SampleOnPreset {
                        doc: id,
                        item,
                        preset,
                    });
                }
            }
        }
    }

    // ------------------------------------------------------------------------
    // The frame

    /// Set up what the panes share for this frame.
    fn begin_session(&mut self) {
        let cx = &mut self.cx;
        cx.modal_open = self.dialog.is_some() || self.busy.is_some();
        cx.drop_handled = false;
        cx.drop_hint = None;
        cx.held = self
            .notes
            .iter()
            .map(|note| Held {
                key: note.key,
                velocity: note.velocity,
            })
            .collect();

        // Follow the playback of the samples on screen.
        let shown = [Some(self.left), self.right];
        for (slot, id) in shown.into_iter().enumerate() {
            let watched = id
                .and_then(|id| self.docs.iter().find(|doc| doc.id == id))
                .and_then(|doc| match doc.selection {
                    Selection::Sample(index) => doc.font.samples.get(index),
                    _ => None,
                })
                .map_or(0, |sample| sample.data.id());
            let shared = &self.audio.shared;
            if shared.watched[slot].swap(watched, Ordering::Relaxed) == watched {
                cx.playheads[slot] = shared.playheads(slot);
            } else {
                // What is published is still about the sample shown before.
                cx.playheads[slot].clear();
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let editing_text = ctx.text_edit_focused();
        let (undo, redo, open, save, close) = ctx.input_mut(|i| {
            // Redo first: its shortcut contains the one for undo.
            let redo =
                !editing_text && (i.consume_shortcut(&REDO) || i.consume_shortcut(&REDO_ALT));
            let undo = !editing_text && i.consume_shortcut(&UNDO);
            (
                undo,
                redo,
                i.consume_shortcut(&OPEN),
                i.consume_shortcut(&SAVE),
                !cfg!(target_arch = "wasm32") && i.consume_shortcut(&CLOSE),
            )
        });
        if undo {
            let doc = self.active_mut();
            doc.history.undo(&mut doc.font);
        }
        if redo {
            let doc = self.active_mut();
            doc.history.redo(&mut doc.font);
        }
        if open {
            self.pick_files(LoadMode::Open, self.active_id(), ctx);
        }
        if save {
            self.save_current(ctx);
        }
        if close {
            self.request_close(self.active_id());
        }
        if !ctx.egui_wants_keyboard_input()
            && let Selection::Sample(index) = self.active().selection
            && ctx.input(|i| i.key_pressed(Key::Space))
        {
            if self.cx.playheads[self.focus].is_empty() {
                self.play_sample(self.active_id(), index);
            } else {
                self.audio.send(Command::AllOff);
            }
        }
    }

    /// One document, or two side by side.
    fn panes(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let rect = ui.max_rect();
                if self.right.is_none() {
                    self.pane(ui, 0, rect);
                    return;
                }
                let split_x = (rect.left() + rect.width() * self.split).round();
                self.pane(ui, 0, rect.with_max_x(split_x - 1.0));
                self.pane(ui, 1, rect.with_min_x(split_x + 1.0));

                // The divider, which can be dragged.
                let handle =
                    egui::Rect::from_x_y_ranges(split_x - 3.0..=split_x + 3.0, rect.y_range());
                let response = ui
                    .interact(
                        handle,
                        ui.scope_id().with("split"),
                        egui::Sense::click_and_drag(),
                    )
                    .on_hover_and_drag_cursor(egui::CursorIcon::ResizeHorizontal);
                if response.dragged()
                    && let Some(pointer) = response.interact_pointer_pos()
                {
                    self.split = ((pointer.x - rect.left()) / rect.width()).clamp(0.25, 0.75);
                }
                if response.double_clicked() {
                    self.split = 0.5;
                }
                let visuals = ui.visuals();
                let stroke = if response.hovered() || response.dragged() {
                    visuals.widgets.hovered.fg_stroke
                } else {
                    visuals.widgets.noninteractive.bg_stroke
                };
                ui.painter().vline(split_x, rect.y_range(), stroke);
            });
    }

    fn pane(&mut self, ui: &mut egui::Ui, slot: usize, rect: egui::Rect) {
        let id = match (slot, self.right) {
            (1, Some(right)) => right,
            _ => self.left,
        };
        let Some(index) = self.index_of(id) else {
            return;
        };
        // Pressing anywhere in a half gives it the focus (but not pressing
        // on a menu that happens to hang over it).
        if self.right.is_some()
            && self.focus != slot
            && ui.input(|i| i.pointer.any_pressed())
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
            && rect.contains(pointer)
            && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id())
        {
            self.release_all();
            self.focus = slot;
        }
        self.cx.slot = slot;
        self.cx.active = self.focus == slot;

        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("pane", slot))
                .max_rect(rect),
        );
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        let doc = &mut self.docs[index];
        doc.pane(&mut child, &mut self.cx);
        doc.pane_drop_zone(&child, &mut self.cx, rect);
        if self.right.is_some() && self.focus == slot {
            let accent = ui.visuals().selection.bg_fill;
            ui.painter().hline(
                rect.x_range(),
                rect.top() + 1.0,
                egui::Stroke::new(2.0, accent),
            );
        }
        for action in self.cx.actions.drain(..) {
            self.queue.push((id, action));
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_events();
        self.poll_midi();
        self.handle_dropped_files(&ctx);
        self.fix_panes();
        for doc in &mut self.docs {
            doc.refresh();
        }

        // Ask before closing the window on unsaved changes.
        if ctx.input(|i| i.viewport().close_requested())
            && self.docs.iter().any(|doc| doc.modified)
            && !self.quit_confirmed
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Confirm(Pending::Quit));
        }

        self.begin_session();
        self.handle_shortcuts(&ctx);
        self.top_bar(ui);
        self.tab_bar(ui);
        self.status_bar(ui);
        self.keyboard_panel(ui);
        self.panes(ui);
        self.dialogs(&ctx);
        Self::drop_overlay(&ctx);
        dnd::paint_dragged(&ctx, self.cx.drop_hint.as_ref());

        self.run_actions(&ctx);
        self.fix_panes();
        self.computer_keyboard(&ctx);

        let settled = !ctx.egui_is_using_pointer() && !ctx.text_edit_focused();
        for doc in &mut self.docs {
            doc.validate_selection();
            doc.history.observe(&doc.font, settled);
        }

        if self.audio.is_playing() {
            ctx.request_repaint();
        }
        let title = format!("{} — {APP_NAME}", self.active().title());
        if title != self.title {
            platform::set_title(&ctx, &title);
            self.title = title;
        }
        platform::warn_before_leaving(self.docs.iter().any(|doc| doc.modified));
    }
}

/// Load files and report the outcome. Opening several SoundFonts at once
/// gives each a tab of its own; everything else is taken as one.
fn load_and_send(files: Vec<import::InputFile>, mode: LoadMode, doc: u64, send: &impl Fn(Event)) {
    let groups = if mode == LoadMode::Open {
        import::split(files)
    } else {
        vec![files]
    };
    if groups.is_empty() {
        // Nothing readable: let the loader say so.
        send(Event::Loaded {
            result: import::load(Vec::new()),
            mode,
            doc,
        });
    }
    for files in groups {
        send(Event::Loaded {
            result: import::load(files),
            mode,
            doc,
        });
    }
}

/// "1 sample", "3 samples".
fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

fn copy_name(name: &str) -> String {
    format!("{name} copy")
}

fn sfz_safe_name(name: &str) -> String {
    name.chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect()
}

fn duplicate(doc: &mut Document, selection: Selection) {
    let font = &mut doc.font;
    let copy = match selection {
        Selection::Preset(i) => {
            let Some(mut preset) = font.presets.get(i).cloned() else {
                return;
            };
            (preset.bank, preset.program) = font.free_preset_slot_from(preset.bank);
            preset.name = copy_name(&preset.name);
            font.presets.push(preset);
            Selection::Preset(font.presets.len() - 1)
        }
        Selection::Instrument(i) => {
            let Some(mut instrument) = font.instruments.get(i).cloned() else {
                return;
            };
            instrument.name = copy_name(&instrument.name);
            font.instruments.push(instrument);
            Selection::Instrument(font.instruments.len() - 1)
        }
        Selection::Sample(i) => {
            let Some(mut sample) = font.samples.get(i).cloned() else {
                return;
            };
            sample.name = copy_name(&sample.name);
            sample.link = None;
            sample.kind = SampleKind::Mono;
            font.samples.push(sample);
            Selection::Sample(font.samples.len() - 1)
        }
        Selection::Info => return,
    };
    doc.select(copy);
}

/// Make an instrument out of a sample and its stereo partner. Returns the
/// index of the instrument.
fn instrument_from_sample(font: &mut SoundFont, index: usize) -> Option<usize> {
    let sample = font.samples.get(index)?;
    let name = sample
        .name
        .trim_end_matches([' ', '_', '-'])
        .trim_end_matches(['L', 'R'])
        .trim_end_matches([' ', '_', '-', '('])
        .to_owned();
    let name = if name.is_empty() || sample.link.is_none() {
        sample.name.clone()
    } else {
        name
    };
    let zones = font.zones_for_sample(index);
    font.instruments.push(Instrument {
        name,
        zones,
        ..Instrument::default()
    });
    Some(font.instruments.len() - 1)
}

/// Read a dropped file, or all the interesting files in a dropped folder.
#[cfg(not(target_arch = "wasm32"))]
fn read_dropped(path: &std::path::Path, files: &mut Vec<import::InputFile>, depth: usize) {
    if path.is_dir() {
        if depth < 6
            && let Ok(entries) = std::fs::read_dir(path)
        {
            for entry in entries.flatten() {
                read_dropped(&entry.path(), files, depth + 1);
            }
        }
        return;
    }
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let wanted = import::FONT_EXTENSIONS.contains(&extension.as_str())
        || codec::AUDIO_EXTENSIONS.contains(&extension.as_str());
    // Inside folders only known file types are picked up.
    if (depth == 0 || wanted)
        && let Ok(bytes) = std::fs::read(path)
    {
        files.push(import::InputFile {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: Some(path.to_path_buf()),
            bytes,
        });
    }
}

/// Convert the samples as needed and write the SoundFont to `target`.
async fn write_font(
    font: &SoundFont,
    kind: SaveKind,
    quality: f32,
    target: &SaveTarget,
    progress: &Progress,
    ctx: &egui::Context,
) -> Result<(), String> {
    let step = || {
        progress.done.fetch_add(1, Ordering::Relaxed);
        ctx.request_repaint();
    };
    match kind {
        SaveKind::Sf2 | SaveKind::Sf3 => {
            let format = if kind == SaveKind::Sf3 {
                Format::Sf3 { quality }
            } else {
                Format::Sf2
            };
            let todo: Vec<usize> = (0..font.samples.len())
                .filter(|i| !sf2::sample_is_ready(&font.samples[*i], format))
                .collect();
            progress.total.store(todo.len(), Ordering::Relaxed);
            platform::for_each_parallel(todo.len(), |i| {
                sf2::prepare_sample(&font.samples[todo[i]], format);
                step();
            })
            .await;
            let bytes = sf2::write(font, format)?;
            platform::write_file(target, bytes).await
        }
        SaveKind::Sfz => {
            let todo: Vec<usize> = (0..font.samples.len())
                .filter(|i| !font.samples[*i].data.is_decoded())
                .collect();
            progress.total.store(todo.len(), Ordering::Relaxed);
            platform::for_each_parallel(todo.len(), |i| {
                font.samples[todo[i]].data.pcm();
                step();
            })
            .await;
            platform::write_files(target, sfz::write(font)).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Sample, SampleData};

    #[test]
    fn an_instrument_made_from_half_a_pair_plays_both_halves() {
        let mut left = Sample::new("Piano C4 L", SampleData::from_i16(vec![0; 8]), 44100);
        left.kind = SampleKind::Left;
        left.link = Some(1);
        let mut right = Sample::new("Piano C4 R", SampleData::from_i16(vec![0; 8]), 44100);
        right.kind = SampleKind::Right;
        right.link = Some(0);
        let mono = Sample::new("Bell", SampleData::from_i16(vec![0; 8]), 44100);
        let mut font = SoundFont {
            samples: vec![left, right, mono],
            ..SoundFont::default()
        };
        assert_eq!(instrument_from_sample(&mut font, 0), Some(0));
        assert_eq!(font.instruments[0].name, "Piano C4");
        assert_eq!(font.instruments[0].zones.len(), 2);
        // A name that just happens to end in L or R is left alone.
        font.samples[2].name = "Bell".to_owned();
        assert_eq!(instrument_from_sample(&mut font, 2), Some(1));
        assert_eq!(font.instruments[1].name, "Bell");
        assert_eq!(instrument_from_sample(&mut font, 9), None);
    }

    #[test]
    fn notes_from_different_sources_have_ids_of_their_own() {
        assert_ne!(note_id(Source::Mouse, 60), note_id(Source::Midi, 60));
        assert!(note_id(Source::Map, 127) < WATCHED_NOTE);
    }
}
