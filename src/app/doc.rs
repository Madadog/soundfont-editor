//! An open SoundFont and everything about how it is shown, and the state
//! the panes showing documents share.

use egui::Ui;

use super::keymap::{MapDrag, MapMode};
use super::platform::SaveTarget;
use super::waveform::{SampleView, WaveformView};
use crate::import::Loaded;
use crate::model::{SoundFont, Usage, Zone};
use crate::sf2::Format;

/// What the editor of a document shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    Info,
    Preset(usize),
    Instrument(usize),
    Sample(usize),
}

impl Selection {
    /// "preset", "instrument" or "sample".
    pub fn noun(self) -> &'static str {
        match self {
            Self::Info => "SoundFont",
            Self::Preset(_) => "preset",
            Self::Instrument(_) => "instrument",
            Self::Sample(_) => "sample",
        }
    }
}

/// What the list on the left shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Presets,
    Instruments,
    Samples,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveKind {
    Sf2,
    Sf3,
    Sfz,
}

/// What to do with files once they are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadMode {
    /// Open in a tab of its own (audio files are added to the current
    /// document instead).
    Open,
    /// Add to the document.
    Import,
    /// Add the samples, and a zone for each to this instrument.
    IntoInstrument(usize),
    /// Replace the audio of this sample.
    ReplaceSample(usize),
}

/// Something picked up from a list, to be dropped elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragItem {
    /// The document it comes from.
    pub doc: u64,
    pub item: Selection,
    pub label: String,
}

/// Things a pane wants done to its document once the frame is laid out.
pub enum Action {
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
    /// Show what "Remove unused" would remove, and ask.
    RemoveUnused,
    /// Give the preset the first free bank and program.
    FreeSlot(usize),
    /// Something was dropped on an instrument or preset: add a zone for it,
    /// or use it for the given zone.
    DropOnZones {
        item: DragItem,
        parent: Selection,
        zone: Option<usize>,
    },
    /// Something from another document was dropped on this one: copy it.
    CopyHere(DragItem),
    /// A sample was dropped on a preset, which cannot work.
    SampleOnPreset {
        item: DragItem,
        preset: usize,
    },
}

/// Undo history made of whole-document snapshots. That is cheap, as the
/// audio is shared between snapshots.
#[derive(Default)]
pub struct History {
    pub undo: Vec<SoundFont>,
    pub redo: Vec<SoundFont>,
    /// The document as of the last recorded step.
    pub baseline: SoundFont,
}

impl History {
    const LIMIT: usize = 200;

    pub fn reset(&mut self, font: &SoundFont) {
        self.undo.clear();
        self.redo.clear();
        self.baseline = font.clone();
    }

    /// Record a step if the document changed. Not while `settled` is false,
    /// so that a drag or a bout of typing becomes a single step.
    pub fn observe(&mut self, font: &SoundFont, settled: bool) {
        if settled && *font != self.baseline {
            let previous = std::mem::replace(&mut self.baseline, font.clone());
            self.undo.push(previous);
            if self.undo.len() > Self::LIMIT {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    pub fn undo(&mut self, font: &mut SoundFont) {
        self.observe(font, true);
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(font, previous.clone()));
            self.baseline = previous;
        }
    }

    pub fn redo(&mut self, font: &mut SoundFont) {
        self.observe(font, true);
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(font, next.clone()));
            self.baseline = next;
        }
    }

    pub fn can_undo(&self, font: &SoundFont) -> bool {
        !self.undo.is_empty() || *font != self.baseline
    }
}

/// An open SoundFont.
pub struct Document {
    /// Tells the document apart from the others for as long as the app runs.
    pub id: u64,
    pub font: SoundFont,
    /// The font as last saved or opened.
    pub saved: SoundFont,
    pub modified: bool,
    pub name: String,
    /// The format "Save" writes, and where to (if the file is known).
    pub format: SaveKind,
    pub target: Option<SaveTarget>,
    pub history: History,

    pub selection: Selection,
    pub list: ListKind,
    /// The selected zone of the instrument or preset shown. `None` is the
    /// global zone.
    pub zone: Option<usize>,
    pub search: String,
    /// Only list samples and instruments no preset can reach.
    pub unused_only: bool,
    /// Scroll the list to the selection, as it was changed from elsewhere.
    pub reveal_selection: bool,
    /// How far the list was scrolled when it was last drawn.
    pub list_offset: f32,
    pub waveform: WaveformView,

    /// Facts about the font that several places show, refreshed every frame.
    pub usage: Usage,
    pub clashes: Vec<Option<usize>>,
}

impl Document {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            font: SoundFont::default(),
            saved: SoundFont::default(),
            modified: false,
            name: "Untitled".to_owned(),
            format: SaveKind::Sf2,
            target: None,
            history: History::default(),
            selection: Selection::Info,
            list: ListKind::Presets,
            zone: Some(0),
            search: String::new(),
            unused_only: false,
            reveal_selection: false,
            list_offset: 0.0,
            waveform: WaveformView::default(),
            usage: Usage::default(),
            clashes: Vec::new(),
        }
    }

    pub fn from_loaded(id: u64, loaded: Loaded) -> Self {
        let mut doc = Self::new(id);
        doc.font = loaded.font;
        doc.saved = doc.font.clone();
        doc.history.reset(&doc.font);
        doc.name = loaded.name;
        if let Some((_path, format)) = loaded.origin {
            doc.format = match format {
                Format::Sf2 => SaveKind::Sf2,
                Format::Sf3 { .. } => SaveKind::Sf3,
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                doc.target = Some(SaveTarget::File(_path));
            }
        } else if doc
            .font
            .samples
            .iter()
            .any(|s| s.data.source_ogg().is_some())
        {
            doc.format = SaveKind::Sf3;
        }
        if !doc.font.presets.is_empty() {
            let first = (0..doc.font.presets.len())
                .min_by_key(|i| (doc.font.presets[*i].bank, doc.font.presets[*i].program))
                .unwrap_or(0);
            doc.selection = Selection::Preset(first);
        }
        doc
    }

    /// Nothing in it and nothing done to it: opening a file may reuse it.
    pub fn is_blank(&self) -> bool {
        self.font.is_empty() && !self.modified && self.target.is_none()
    }

    /// The name as shown on tabs and in the window title.
    pub fn title(&self) -> String {
        format!("{}{}", self.name, if self.modified { " •" } else { "" })
    }

    /// Bring the per-frame facts up to date.
    pub fn refresh(&mut self) {
        self.modified = self.font != self.saved;
        self.usage = self.font.usage();
        self.clashes = self.font.preset_clashes();
    }

    pub fn select(&mut self, selection: Selection) {
        if self.selection != selection {
            self.zone = Some(0);
        }
        self.selection = selection;
        let list = match selection {
            Selection::Preset(_) => ListKind::Presets,
            Selection::Instrument(_) => ListKind::Instruments,
            Selection::Sample(_) => ListKind::Samples,
            Selection::Info => self.list,
        };
        if list != self.list {
            self.list = list;
            self.search.clear();
            self.unused_only = false;
        }
        self.reveal_selection = true;
    }

    pub fn validate_selection(&mut self) {
        let (len, index) = match self.selection {
            Selection::Info => return,
            Selection::Preset(i) => (self.font.presets.len(), i),
            Selection::Instrument(i) => (self.font.instruments.len(), i),
            Selection::Sample(i) => (self.font.samples.len(), i),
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

    /// The name of a preset, instrument or sample.
    pub fn item_name(&self, item: Selection) -> Option<&str> {
        match item {
            Selection::Info => None,
            Selection::Preset(i) => self.font.presets.get(i).map(|p| p.name.as_str()),
            Selection::Instrument(i) => self.font.instruments.get(i).map(|i| i.name.as_str()),
            Selection::Sample(i) => self.font.samples.get(i).map(|s| s.name.as_str()),
        }
    }

    /// The zones of an instrument or preset.
    pub fn zones_mut(&mut self, parent: Selection) -> Option<&mut Vec<Zone>> {
        match parent {
            Selection::Instrument(i) => self.font.instruments.get_mut(i).map(|i| &mut i.zones),
            Selection::Preset(i) => self.font.presets.get_mut(i).map(|p| &mut p.zones),
            _ => None,
        }
    }

    /// Draw the document: the list on the left, the editor beside it.
    pub fn pane(&mut self, ui: &mut Ui, cx: &mut Session) {
        self.list_panel(ui, cx);
        egui::CentralPanel::default().show(ui, |ui| {
            // The outline of a drop sits in the margin, clear of the text.
            let rect = ui.max_rect().expand(5.0);
            self.editor(ui, cx);
            self.editor_drop_zone(ui, cx, rect);
        });
    }
}

/// A note that is being held down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub key: u8,
    pub velocity: u8,
}

/// What the panes share: settings, and what goes in and comes out of
/// drawing one.
pub struct Session {
    /// What the pane being drawn wants done to its document.
    pub actions: Vec<Action>,
    /// Which of the two panes is being drawn.
    pub slot: usize,
    /// Whether that pane has the focus: it gets the keys and plays the notes.
    pub active: bool,
    /// A dialog is open, so keys are not for the panes.
    pub modal_open: bool,

    /// The notes held down right now, however they are played.
    pub held: Vec<Held>,
    /// Where the voices playing the sample shown in each pane are.
    pub playheads: [Vec<usize>; 2],
    /// The key and velocity held on a key map.
    pub map_key: Option<(u8, u8)>,
    pub map_mode: MapMode,
    pub map_drag: Option<MapDrag>,

    pub loop_playback: bool,
    pub sample_view: SampleView,

    /// A drop was taken care of this frame.
    pub drop_handled: bool,
    /// What dropping here would do, shown next to the pointer.
    pub drop_hint: Option<DropHint>,
}

/// What letting go of the dragged item would do.
pub struct DropHint {
    pub text: String,
    /// It would not work; say why.
    pub warning: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            slot: 0,
            active: true,
            modal_open: false,
            held: Vec::new(),
            playheads: [Vec::new(), Vec::new()],
            map_key: None,
            map_mode: MapMode::Play,
            map_drag: None,
            loop_playback: true,
            sample_view: SampleView::Wave,
            drop_handled: false,
            drop_hint: None,
        }
    }
}
