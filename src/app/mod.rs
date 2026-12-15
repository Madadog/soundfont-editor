//! The editor application.

mod editors;
mod keyboard;
mod list;
mod platform;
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
use platform::SaveTarget;

const APP_NAME: &str = "SoundFont Editor";
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const REDO_ALT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Y);
const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);

/// What the editor in the middle shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Info,
    Preset(usize),
    Instrument(usize),
    Sample(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Presets,
    Instruments,
    Samples,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveKind {
    Sf2,
    Sf3,
    Sfz,
}

/// What to do with files once they are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoadMode {
    /// Replace the document (audio files are added to it instead).
    Open,
    /// Add to the document.
    Import,
    /// Add the samples, and a zone for each to this instrument.
    IntoInstrument(usize),
    /// Replace the audio of this sample.
    ReplaceSample(usize),
}

/// Things the UI wants done once the frame is laid out.
enum Action {
    Select(Selection),
    Delete(Selection),
    Duplicate(Selection),
    NewPreset,
    NewInstrument,
    InstrumentFromSample(usize),
    PresetFromInstrument(usize),
    ExportWav(usize),
    PickFiles(LoadMode),
    OpenDemo,
    PlaySample(usize),
    Stop,
    NoteOn(u8, u8),
    NoteOff(u8),
}

/// Results of background work.
enum Event {
    Loaded {
        result: Result<Loaded, String>,
        mode: LoadMode,
    },
    Saved {
        result: Result<(), String>,
        target: SaveTarget,
        kind: SaveKind,
        font: SoundFont,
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
    New,
    Replace(Box<Loaded>),
    Quit,
}

enum Dialog {
    Confirm(Pending),
    Message { title: String, lines: Vec<String> },
    About,
}

/// Undo history made of whole-document snapshots. That is cheap, as the
/// audio is shared between snapshots.
#[derive(Default)]
struct History {
    undo: Vec<SoundFont>,
    redo: Vec<SoundFont>,
    /// The document as of the last recorded step.
    baseline: SoundFont,
}

impl History {
    const LIMIT: usize = 200;

    fn reset(&mut self, font: &SoundFont) {
        self.undo.clear();
        self.redo.clear();
        self.baseline = font.clone();
    }

    /// Record a step if the document changed. Not while `settled` is false,
    /// so that a drag or a bout of typing becomes a single step.
    fn observe(&mut self, font: &SoundFont, settled: bool) {
        if settled && *font != self.baseline {
            let previous = std::mem::replace(&mut self.baseline, font.clone());
            self.undo.push(previous);
            if self.undo.len() > Self::LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    fn undo(&mut self, font: &mut SoundFont) {
        self.observe(font, true);
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(font, previous.clone()));
            self.baseline = previous;
        }
    }

    fn redo(&mut self, font: &mut SoundFont) {
        self.observe(font, true);
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(font, next.clone()));
            self.baseline = next;
        }
    }
}

pub struct App {
    font: SoundFont,
    /// The document as last saved or opened.
    saved: SoundFont,
    modified: bool,
    name: String,
    /// The format "Save" writes, and where to (if the file is known).
    format: SaveKind,
    target: Option<SaveTarget>,
    history: History,

    selection: Selection,
    tab: Tab,
    /// The selected zone of the instrument or preset shown. `None` is the
    /// global zone.
    zone: Option<usize>,
    search: String,
    scroll_to_selection: bool,
    actions: Vec<Action>,

    audio: AudioOut,
    velocity: u8,
    /// The key held with the mouse, and the keys held on the computer keyboard.
    mouse_key: Option<u8>,
    /// The key and velocity held on the key map of an instrument or preset.
    map_key: Option<(u8, u8)>,
    held_keys: BTreeSet<u8>,
    octave: i32,
    loop_playback: bool,

    sender: Sender<Event>,
    receiver: Receiver<Event>,
    busy: Option<Busy>,
    dialog: Option<Dialog>,
    status: String,
    sf3_quality: f32,
    quit_confirmed: bool,
    title: String,

    waveform: waveform::WaveformView,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (sender, receiver) = channel();
        let app = Self {
            font: SoundFont::default(),
            saved: SoundFont::default(),
            modified: false,
            name: "Untitled".to_owned(),
            format: SaveKind::Sf2,
            target: None,
            history: History::default(),
            selection: Selection::Info,
            tab: Tab::Presets,
            zone: Some(0),
            search: String::new(),
            scroll_to_selection: false,
            actions: Vec::new(),
            audio: AudioOut::default(),
            velocity: 100,
            mouse_key: None,
            map_key: None,
            held_keys: BTreeSet::new(),
            octave: 0,
            loop_playback: true,
            sender,
            receiver,
            busy: None,
            dialog: None,
            status: String::new(),
            sf3_quality: 0.5,
            quit_confirmed: false,
            title: String::new(),
            waveform: waveform::WaveformView::default(),
        };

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
                    send(Event::Loaded {
                        result: import::load(files),
                        mode: LoadMode::Open,
                    });
                });
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = cc;

        app
    }

    // ------------------------------------------------------------------------
    // Document

    fn set_document(&mut self, loaded: Loaded) {
        self.font = loaded.font;
        self.saved = self.font.clone();
        self.history.reset(&self.font);
        self.name = loaded.name;
        self.format = SaveKind::Sf2;
        self.target = None;
        if let Some((_path, format)) = loaded.origin {
            self.format = match format {
                Format::Sf2 => SaveKind::Sf2,
                Format::Sf3 { .. } => SaveKind::Sf3,
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.target = Some(SaveTarget::File(_path));
            }
        } else if self
            .font
            .samples
            .iter()
            .any(|s| s.data.source_ogg().is_some())
        {
            self.format = SaveKind::Sf3;
        }
        self.search.clear();
        self.tab = Tab::Presets;
        self.zone = Some(0);
        self.selection = if self.font.presets.is_empty() {
            Selection::Info
        } else {
            let first = (0..self.font.presets.len())
                .min_by_key(|i| (self.font.presets[*i].bank, self.font.presets[*i].program))
                .unwrap_or(0);
            Selection::Preset(first)
        };
        self.stop_all();
    }

    fn new_document(&mut self) {
        self.set_document(Loaded {
            font: SoundFont::default(),
            warnings: Vec::new(),
            name: "Untitled".to_owned(),
            is_font: true,
            origin: None,
        });
        self.selection = Selection::Info;
    }

    fn request_new(&mut self) {
        if self.modified {
            self.dialog = Some(Dialog::Confirm(Pending::New));
        } else {
            self.new_document();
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

    fn apply_loaded(&mut self, mut loaded: Loaded, mode: LoadMode) {
        let warnings = std::mem::take(&mut loaded.warnings);
        match mode {
            LoadMode::Open if loaded.is_font => {
                if self.modified {
                    loaded.warnings = warnings;
                    self.dialog = Some(Dialog::Confirm(Pending::Replace(Box::new(loaded))));
                    return;
                }
                self.status = format!("Opened {}", loaded.name);
                self.set_document(loaded);
            }
            LoadMode::Open | LoadMode::Import => {
                let first_sample = self.font.samples.len();
                let first_preset = self.font.presets.len();
                let (samples, presets) = (loaded.font.samples.len(), loaded.font.presets.len());
                let was_empty = self.font.is_empty();
                if was_empty && loaded.is_font {
                    self.font.info = loaded.font.info.clone();
                    self.name = loaded.name.clone();
                }
                self.font.merge(loaded.font);
                self.status = format!("Imported {samples} sample(s) and {presets} preset(s)");
                let selection = if presets > 0 {
                    Selection::Preset(first_preset)
                } else {
                    Selection::Sample(first_sample)
                };
                self.select(selection);
            }
            LoadMode::IntoInstrument(index) => {
                let first = self.font.samples.len();
                let Some(_) = self.font.instruments.get(index) else {
                    return;
                };
                self.font
                    .samples
                    .extend(loaded.font.samples.into_iter().map(|mut s| {
                        s.link = s.link.map(|l| l + first);
                        s
                    }));
                let instrument = &mut self.font.instruments[index];
                self.zone = Some(instrument.zones.len());
                for sample in first..self.font.samples.len() {
                    let mut zone = Zone::new(sample);
                    match self.font.samples[sample].kind {
                        SampleKind::Left => zone.set(generator::PAN, Some(-500)),
                        SampleKind::Right => zone.set(generator::PAN, Some(500)),
                        _ => {}
                    }
                    if self.font.samples[sample].has_loop() {
                        zone.set(generator::SAMPLE_MODES, Some(1));
                    }
                    instrument.zones.push(zone);
                }
                self.status = format!("Added {} zone(s)", self.font.samples.len() - first);
            }
            LoadMode::ReplaceSample(index) => {
                let (Some(sample), Some(new)) = (
                    self.font.samples.get_mut(index),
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

    fn select(&mut self, selection: Selection) {
        if self.selection != selection {
            self.zone = Some(0);
        }
        self.selection = selection;
        self.tab = match selection {
            Selection::Preset(_) => Tab::Presets,
            Selection::Instrument(_) => Tab::Instruments,
            Selection::Sample(_) => Tab::Samples,
            Selection::Info => self.tab,
        };
        self.search.clear();
        self.scroll_to_selection = true;
    }

    fn validate_selection(&mut self) {
        let len = match self.selection {
            Selection::Info => return,
            Selection::Preset(_) => self.font.presets.len(),
            Selection::Instrument(_) => self.font.instruments.len(),
            Selection::Sample(_) => self.font.samples.len(),
        };
        let index = match self.selection {
            Selection::Preset(i) | Selection::Instrument(i) | Selection::Sample(i) => i,
            Selection::Info => 0,
        };
        if len == 0 {
            self.selection = Selection::Info;
        } else if index >= len {
            self.selection = match self.selection {
                Selection::Preset(_) => Selection::Preset(len - 1),
                Selection::Instrument(_) => Selection::Instrument(len - 1),
                Selection::Sample(_) => Selection::Sample(len - 1),
                Selection::Info => Selection::Info,
            };
        }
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

    fn pick_files(&mut self, mode: LoadMode, ctx: &egui::Context) {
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
                send(Event::Loaded {
                    result: import::load(files),
                    mode,
                });
            }
        });
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() || self.busy.is_some() {
            return;
        }
        let send = self.send_when_done(ctx);
        let mode = LoadMode::Open;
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
            send(Event::Loaded {
                result: import::load(files),
                mode,
            });
        });
    }

    fn save(&mut self, kind: SaveKind, target: Option<SaveTarget>, ctx: &egui::Context) {
        if self.busy.is_some() {
            return;
        }
        let font = self.font.clone();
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
            (None, SaveKind::Sf2) => {
                Some(platform::pick_save_file(&self.name, "SoundFont 2", "sf2"))
            }
            (None, SaveKind::Sf3) => {
                Some(platform::pick_save_file(&self.name, "SoundFont 3", "sf3"))
            }
            (None, SaveKind::Sfz) => Some(platform::pick_save_folder(&self.name)),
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
            });
        });
    }

    /// "Save": write to where the document came from, or ask.
    fn save_current(&mut self, ctx: &egui::Context) {
        let kind = if self.format == SaveKind::Sfz {
            SaveKind::Sf2
        } else {
            self.format
        };
        self.save(kind, self.target.clone(), ctx);
    }

    fn export_wav(&mut self, index: usize, ctx: &egui::Context) {
        let Some(sample) = self.font.samples.get(index).cloned() else {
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
                Event::Loaded { result, mode } => match result {
                    Ok(loaded) => self.apply_loaded(loaded, mode),
                    Err(err) => self.error("Could not open", err),
                },
                Event::Saved {
                    result,
                    target,
                    kind,
                    font,
                } => {
                    self.busy = None;
                    match result {
                        Ok(()) if kind == SaveKind::Sfz => {
                            self.status = format!("Exported SFZ to {}", target.display_name());
                        }
                        Ok(()) => {
                            self.status = format!("Saved {}", target.display_name());
                            let file_name = target.display_name();
                            self.name = file_name
                                .rsplit_once('.')
                                .map_or(file_name.clone(), |(stem, _)| stem.to_owned());
                            self.saved = font;
                            self.format = kind;
                            self.target = Some(target);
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

    fn target(&self) -> Option<Target> {
        match self.selection {
            Selection::Preset(i) => Some(Target::Preset(i)),
            Selection::Instrument(i) => Some(Target::Instrument(i)),
            Selection::Sample(i) => Some(Target::Sample(i)),
            Selection::Info => (!self.font.presets.is_empty()).then_some(Target::Preset(0)),
        }
    }

    fn note_on(&mut self, key: u8, velocity: u8) {
        let Some(target) = self.target() else {
            return;
        };
        let voices = synth::voices_for_note(&self.font, target, key, velocity);
        if !voices.is_empty() {
            self.audio.send(Command::NoteOn {
                id: u32::from(key),
                voices,
            });
        }
    }

    fn note_off(&mut self, key: u8) {
        self.audio.send(Command::NoteOff { id: u32::from(key) });
    }

    /// Play a sample as it is, at its own pitch.
    fn play_sample(&mut self, index: usize) {
        let Some(sample) = self.font.samples.get(index) else {
            return;
        };
        let mut voices =
            synth::voices_for_note(&self.font, Target::Sample(index), sample.original_key, 127);
        for voice in &mut voices {
            // Play at the nominal rate, ignoring the pitch correction.
            voice.playback_hz = f64::from(sample.sample_rate);
            if !self.loop_playback {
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
        self.mouse_key = None;
        self.map_key = None;
        self.held_keys.clear();
    }

    fn sample_is_playing(&self) -> bool {
        self.audio.shared.playhead.load(Ordering::Relaxed) >= 0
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
        let released: Vec<u8> = self.held_keys.difference(&down).copied().collect();
        let pressed: Vec<u8> = down.difference(&self.held_keys).copied().collect();
        for key in released {
            self.note_off(key);
        }
        for key in pressed {
            self.note_on(key, self.velocity);
        }
        self.held_keys = down;
    }

    // ------------------------------------------------------------------------
    // Actions

    fn run_actions(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.actions) {
            match action {
                Action::Select(selection) => self.select(selection),
                Action::Delete(selection) => {
                    self.stop_all();
                    match selection {
                        Selection::Preset(i) => self.font.remove_preset(i),
                        Selection::Instrument(i) => self.font.remove_instrument(i),
                        Selection::Sample(i) => self.font.remove_sample(i),
                        Selection::Info => {}
                    }
                }
                Action::Duplicate(selection) => self.duplicate(selection),
                Action::NewPreset => {
                    let (bank, program) = self.font.free_preset_slot();
                    self.font.presets.push(Preset {
                        name: "New preset".to_owned(),
                        bank,
                        program,
                        ..Preset::default()
                    });
                    self.select(Selection::Preset(self.font.presets.len() - 1));
                }
                Action::NewInstrument => {
                    self.font.instruments.push(Instrument {
                        name: "New instrument".to_owned(),
                        ..Instrument::default()
                    });
                    self.select(Selection::Instrument(self.font.instruments.len() - 1));
                }
                Action::InstrumentFromSample(index) => self.instrument_from_sample(index),
                Action::PresetFromInstrument(index) => {
                    let Some(instrument) = self.font.instruments.get(index) else {
                        continue;
                    };
                    let (bank, program) = self.font.free_preset_slot();
                    self.font.presets.push(Preset {
                        name: instrument.name.clone(),
                        bank,
                        program,
                        zones: vec![Zone::new(index)],
                        ..Preset::default()
                    });
                    self.select(Selection::Preset(self.font.presets.len() - 1));
                }
                Action::ExportWav(index) => self.export_wav(index, ctx),
                Action::PickFiles(mode) => self.pick_files(mode, ctx),
                Action::OpenDemo => self.apply_loaded(
                    Loaded {
                        font: crate::demo::font(),
                        warnings: Vec::new(),
                        name: "Demo".to_owned(),
                        is_font: true,
                        origin: None,
                    },
                    LoadMode::Open,
                ),
                Action::PlaySample(index) => self.play_sample(index),
                Action::Stop => self.audio.send(Command::AllOff),
                Action::NoteOn(key, velocity) => self.note_on(key, velocity),
                Action::NoteOff(key) => self.note_off(key),
            }
        }
    }

    fn duplicate(&mut self, selection: Selection) {
        match selection {
            Selection::Preset(i) => {
                let Some(mut preset) = self.font.presets.get(i).cloned() else {
                    return;
                };
                (preset.bank, preset.program) = self.font.free_preset_slot();
                preset.name = copy_name(&preset.name);
                self.font.presets.push(preset);
                self.select(Selection::Preset(self.font.presets.len() - 1));
            }
            Selection::Instrument(i) => {
                let Some(mut instrument) = self.font.instruments.get(i).cloned() else {
                    return;
                };
                instrument.name = copy_name(&instrument.name);
                self.font.instruments.push(instrument);
                self.select(Selection::Instrument(self.font.instruments.len() - 1));
            }
            Selection::Sample(i) => {
                let Some(mut sample) = self.font.samples.get(i).cloned() else {
                    return;
                };
                sample.name = copy_name(&sample.name);
                sample.link = None;
                sample.kind = SampleKind::Mono;
                self.font.samples.push(sample);
                self.select(Selection::Sample(self.font.samples.len() - 1));
            }
            Selection::Info => {}
        }
    }

    /// Make an instrument (and a preset to play it) out of a sample and its
    /// stereo partner.
    fn instrument_from_sample(&mut self, index: usize) {
        let Some(sample) = self.font.samples.get(index) else {
            return;
        };
        let mut zones = Vec::new();
        let mut members = vec![index];
        members.extend(
            sample
                .link
                .filter(|l| *l != index && *l < self.font.samples.len()),
        );
        for member in members {
            let sample = &self.font.samples[member];
            let mut zone = Zone::new(member);
            match sample.kind {
                SampleKind::Left => zone.set(generator::PAN, Some(-500)),
                SampleKind::Right => zone.set(generator::PAN, Some(500)),
                _ => {}
            }
            if sample.has_loop() {
                zone.set(generator::SAMPLE_MODES, Some(1));
            }
            zones.push(zone);
        }
        let name = sample
            .name
            .trim_end_matches([' ', '_', '-'])
            .trim_end_matches(['L', 'R'])
            .trim_end_matches([' ', '_', '-', '('])
            .to_owned();
        let name = if name.is_empty() {
            sample.name.clone()
        } else {
            name
        };
        self.font.instruments.push(Instrument {
            name: name.clone(),
            zones,
            ..Instrument::default()
        });
        let instrument = self.font.instruments.len() - 1;
        let (bank, program) = self.font.free_preset_slot();
        self.font.presets.push(Preset {
            name,
            bank,
            program,
            zones: vec![Zone::new(instrument)],
            ..Preset::default()
        });
        self.select(Selection::Instrument(instrument));
    }

    // ------------------------------------------------------------------------
    // Top level UI

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.busy.is_some() || self.dialog.is_some() {
            return;
        }
        let editing_text = ctx.text_edit_focused();
        let (undo, redo, open, save) = ctx.input_mut(|i| {
            // Redo first: its shortcut contains the one for undo.
            let redo =
                !editing_text && (i.consume_shortcut(&REDO) || i.consume_shortcut(&REDO_ALT));
            let undo = !editing_text && i.consume_shortcut(&UNDO);
            (
                undo,
                redo,
                i.consume_shortcut(&OPEN),
                i.consume_shortcut(&SAVE),
            )
        });
        if undo {
            self.history.undo(&mut self.font);
        }
        if redo {
            self.history.redo(&mut self.font);
        }
        if open {
            self.pick_files(LoadMode::Open, ctx);
        }
        if save {
            self.save_current(ctx);
        }
        if !ctx.egui_wants_keyboard_input()
            && let Selection::Sample(index) = self.selection
            && ctx.input(|i| i.key_pressed(Key::Space))
        {
            if self.sample_is_playing() {
                self.audio.send(Command::AllOff);
            } else {
                self.play_sample(index);
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::top("top_bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New").clicked() {
                        self.request_new();
                    }
                    if ui
                        .add(egui::Button::new("Open…").shortcut_text(ctx.format_shortcut(&OPEN)))
                        .clicked()
                    {
                        self.pick_files(LoadMode::Open, &ctx);
                    }
                    if ui
                        .button("Open the demo")
                        .on_hover_text("A small synthesized SoundFont to play with")
                        .clicked()
                    {
                        self.actions.push(Action::OpenDemo);
                    }
                    if ui
                        .button("Import…")
                        .on_hover_text("Add SoundFonts, SFZ instruments or audio files to this one")
                        .clicked()
                    {
                        self.pick_files(LoadMode::Import, &ctx);
                    }
                    ui.separator();
                    if ui
                        .add(egui::Button::new("Save").shortcut_text(ctx.format_shortcut(&SAVE)))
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
                    if !cfg!(target_arch = "wasm32") {
                        ui.separator();
                        if ui.button("Quit").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                });

                ui.menu_button("Edit", |ui| {
                    if ui
                        .add_enabled(
                            !self.history.undo.is_empty() || self.font != self.history.baseline,
                            egui::Button::new("Undo").shortcut_text(ctx.format_shortcut(&UNDO)),
                        )
                        .clicked()
                    {
                        self.history.undo(&mut self.font);
                    }
                    if ui
                        .add_enabled(
                            !self.history.redo.is_empty(),
                            egui::Button::new("Redo").shortcut_text(ctx.format_shortcut(&REDO)),
                        )
                        .clicked()
                    {
                        self.history.redo(&mut self.font);
                    }
                    ui.separator();
                    if ui.button("New preset").clicked() {
                        self.actions.push(Action::NewPreset);
                    }
                    if ui.button("New instrument").clicked() {
                        self.actions.push(Action::NewInstrument);
                    }
                    ui.separator();
                    if ui
                        .button("Remove unused")
                        .on_hover_text(
                            "Remove instruments no preset uses and samples no instrument uses",
                        )
                        .clicked()
                    {
                        let (samples, instruments) = self.font.remove_unused();
                        self.status =
                            format!("Removed {samples} sample(s) and {instruments} instrument(s)");
                    }
                });

                ui.menu_button("Help", |ui| {
                    ui.label("Play notes with the keyboard:");
                    ui.weak("Z S X D C …  and  Q 2 W 3 E …");
                    ui.weak("Space plays the selected sample");
                    ui.separator();
                    ui.hyperlink_to("Source code", REPOSITORY);
                    if ui.button("About").clicked() {
                        self.dialog = Some(Dialog::About);
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::widgets::global_theme_preference_buttons(ui);
                    ui.separator();
                    let title = format!("{}{}", self.name, if self.modified { " •" } else { "" });
                    if ui
                        .add(egui::Button::selectable(
                            self.selection == Selection::Info,
                            egui::RichText::new(title).strong(),
                        ))
                        .on_hover_text("SoundFont information")
                        .clicked()
                    {
                        self.selection = Selection::Info;
                    }
                });
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(error) = &self.audio.error {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("No sound: {error}"));
                } else {
                    ui.weak(&self.status);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let bytes: usize = self.font.samples.iter().map(|s| s.data.memory()).sum();
                    ui.weak(format!(
                        "{} presets · {} instruments · {} samples · {:.1} MB",
                        self.font.presets.len(),
                        self.font.instruments.len(),
                        self.font.samples.len(),
                        bytes as f64 / 1_048_576.0
                    ));
                });
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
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
            ui.set_width(360.0);
            match &dialog {
                Dialog::Confirm(_) => {
                    ui.heading("Discard changes?");
                    ui.label(format!("\"{}\" has changes that are not saved.", self.name));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Discard").clicked() {
                            confirmed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Message { title, lines } => {
                    ui.heading(title);
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .show(ui, |ui| {
                            for line in lines {
                                ui.label(line);
                            }
                        });
                    ui.add_space(8.0);
                    if ui.button("OK").clicked() {
                        keep = false;
                    }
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

        if confirmed {
            if let Dialog::Confirm(pending) = dialog {
                self.modified = false;
                match pending {
                    Pending::New => self.new_document(),
                    Pending::Replace(loaded) => self.apply_loaded(*loaded, LoadMode::Open),
                    Pending::Quit => {
                        self.quit_confirmed = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        } else if keep {
            self.dialog = Some(dialog);
        }
    }

    fn drop_overlay(ctx: &egui::Context) {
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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_events();
        self.handle_dropped_files(&ctx);
        self.modified = self.font != self.saved;

        // Ask before closing the window on unsaved changes.
        if ctx.input(|i| i.viewport().close_requested()) && self.modified && !self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Some(Dialog::Confirm(Pending::Quit));
        }

        self.handle_shortcuts(&ctx);
        self.top_bar(ui);
        self.status_bar(ui);
        self.keyboard_panel(ui);
        self.list_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| self.editor(ui));
        self.dialogs(&ctx);
        Self::drop_overlay(&ctx);

        self.run_actions(&ctx);
        self.validate_selection();
        self.computer_keyboard(&ctx);

        let settled = !ctx.egui_is_using_pointer() && !ctx.text_edit_focused();
        self.history.observe(&self.font, settled);

        if self.audio.is_playing() {
            ctx.request_repaint();
        }
        let title = format!(
            "{}{} — {APP_NAME}",
            self.name,
            if self.modified { " •" } else { "" }
        );
        if title != self.title {
            platform::set_title(&ctx, &title);
            platform::warn_before_leaving(self.modified);
            self.title = title;
        }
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
