//! An open project: undo history, file location, autosave, media and playback.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use audiostrada_core::automation::{
    AutomationLane, AutomationMode, AutomationPoint, AutomationTarget, CurveShape, value_at,
};
use audiostrada_core::autosave::{self, Autosaver};
use audiostrada_core::file::{self, ProjectError};
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{
    Clip, ClipId, History, Note, Project, ProjectPaths, RecordSource, Source, SourceId, TrackId,
    TrackKind, base64, edit,
};
use audiostrada_engine::EngineConfig;
use audiostrada_engine::EngineProcessor;
use audiostrada_engine::media::{MediaPool, MediaState};
use audiostrada_engine::project::{ProjectPlayer, media_paths};
use audiostrada_engine::record::{Recorder, TakeTarget};
use audiostrada_midi::live::LiveReader;
use audiostrada_plugins::scan::Database;

use crate::i18n::tr;
use crate::trf;

mod archive;
mod export;
mod matching;
mod processing;
mod reference;
pub use processing::{Found, StripSettings};

pub use export::{ExportRange, ExportSettings, Measuring, Normalize, Process};

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);

/// Standard sound controllers (GM2) and the synth parameter each one turns.
const SYNTH_CONTROLLERS: &[(u8, &str)] = &[
    (74, "cutoff"),
    (71, "resonance"),
    (73, "attack"),
    (75, "decay"),
    (72, "release"),
    (7, "volume"),
];

/// Folders used outside of any project.
#[derive(Clone, Debug, Default)]
pub struct AppDirs {
    /// Autosaves of untitled projects.
    pub recovery: Option<PathBuf>,
    /// Peak caches of media used by untitled projects.
    pub peaks: Option<PathBuf>,
    /// Recordings made before the project was saved.
    pub recordings: Option<PathBuf>,
}

/// A recording in progress, or finishing after the stop.
#[derive(Debug)]
struct Recording {
    recorder: Option<Recorder>,
    /// Tracks recorded after their effects, for their printed twins.
    prints: Vec<Recorder>,
    /// Where the audio dropped out, in project samples.
    dropouts: Vec<u64>,
    /// Audio dropouts counted at the last check.
    xruns: Option<u64>,
    midi: Option<MidiTake>,
    /// Project position where the visible take starts.
    start: u64,
    tracks: Vec<TrackId>,
    offset: i64,
    seen_playing: bool,
    stopping: bool,
}

/// How a click changes the track selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    Only,
    Toggle,
    Extend,
}

impl SelectMode {
    /// From the modifiers of a click: Ctrl (Cmd) toggles, Shift extends.
    pub fn from_modifiers(modifiers: eframe::egui::Modifiers) -> Self {
        if modifiers.command {
            Self::Toggle
        } else if modifiers.shift {
            Self::Extend
        } else {
            Self::Only
        }
    }
}

/// MIDI being recorded on instrument tracks.
#[derive(Debug)]
struct MidiTake {
    reader: LiveReader,
    /// Messages not turned into notes yet, and their arrival position (project samples).
    events: Vec<([u8; 3], u64)>,
    tracks: Vec<TrackId>,
    /// Loop recording: passes merged so far, the clip they went into on each track, the
    /// notes recorded and the playhead at the last poll (to notice the jump back).
    passes: u32,
    clips: Vec<(TrackId, ClipId)>,
    notes: usize,
    last: Option<u64>,
}

/// Notes and controller points of `events` (project positions) between `from` and `to`,
/// relative to `from`. Note-ons more than `early` before `from` are dropped (count-in) and
/// notes still held end at `to`.
fn midi_from_events(
    events: &[([u8; 3], u64)],
    from: u64,
    to: u64,
    early: u64,
) -> (Vec<Note>, Vec<audiostrada_core::ControlPoint>) {
    let to = to.max(from + 1);
    let mut open: Vec<(u8, u8, u64, u8)> = Vec::new();
    let mut notes = Vec::new();
    let mut controls = Vec::new();
    for &(data, position) in events {
        let at = position.clamp(from, to) - from;
        let event = audiostrada_midi::MidiEvent { time: 0, data };
        if event.as_note_on().is_some() && position + early < from {
            continue;
        }
        if let Some(point) = audiostrada_core::ControlPoint::from_message(at, data) {
            if position + early >= from {
                controls.push(point);
            }
            continue;
        }
        if let Some((key, velocity)) = event.as_note_on() {
            open.push((event.channel(), key, at, velocity));
        } else if let Some(key) = event.as_note_off()
            && let Some(i) = open
                .iter()
                .position(|o| o.0 == event.channel() && o.1 == key)
        {
            let (channel, key, on, velocity) = open.remove(i);
            notes.push(Note {
                start: on,
                length: (at - on).max(1),
                key,
                velocity,
                channel,
                ..Default::default()
            });
        }
    }
    for (channel, key, on, velocity) in open {
        notes.push(Note {
            start: on,
            length: (to - from - on).max(1),
            key,
            velocity,
            channel,
            ..Default::default()
        });
    }
    notes.sort_by_key(|n| (n.start, n.key));
    (notes, controls)
}

fn midi_clip(
    name: String,
    start: u64,
    length: u64,
    notes: Vec<Note>,
    controls: Vec<audiostrada_core::ControlPoint>,
) -> Clip {
    Clip {
        controls: (!controls.is_empty()).then(|| std::sync::Arc::new(controls)),
        notes: Some(std::sync::Arc::new(notes)),
        ..Clip::new(ClipId(0), SourceId(0), name, start, length)
    }
}

/// A file being imported: added to the project once decoded.
#[derive(Debug)]
struct Import {
    path: PathBuf,
    copy: FileCopy,
    /// Existing track and position to place it at; `None` adds a track at the start.
    target: Option<(Option<TrackId>, u64)>,
}

/// Where the copy of an imported file into the project's folder is, made in the background.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FileCopy {
    Waiting,
    /// Given to the thread copying, which answers in the order of the imports.
    Running,
    /// Copied, or used where it is by a project without a folder.
    Done,
}

/// The engine of a document: under tests, no worker threads and nothing in real time, as
/// several run at once.
fn engine_config() -> EngineConfig {
    if cfg!(test) {
        audiostrada_rt::thread::forbid_realtime();
        EngineConfig { workers: Some(0) }
    } else {
        EngineConfig::default()
    }
}

/// A clip's sound as far as its tempo goes: its file, offset, length and stretch.
type TempoKey = (PathBuf, u64, u64, u64);

/// The value a controller gives a control of `min` to `max` that is at `now`: moved by as much
/// as the controller turned since its last message (`delta`, in 127ths), so that an endless
/// encoder never makes it jump; `None` at its first message, which only tells where it is.
/// Without a value to start from, the control goes where the controller is (`value`, 0 to
/// 127). Along the knob's own curve for a built-in effect's parameter (times and frequencies
/// on a logarithmic scale), so that the controller turns as the knob does.
fn turned(
    (effect, param): (Option<&str>, &str),
    (min, max): (f32, f32),
    now: Option<f32>,
    value: u8,
    delta: Option<i16>,
) -> Option<f32> {
    use crate::effect_editors::{from_unit, to_unit};
    let info = effect
        .and_then(audiostrada_dsp::info)
        .and_then(|i| i.params.iter().find(|p| p.id == param))
        .filter(|p| p.min == min && p.max == max);
    let unit = |v: f32| {
        let t = match info {
            Some(p) => to_unit(p, v),
            None if max != min => (v - min) / (max - min),
            None => 0.0,
        };
        if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let value_at = |t: f32| match info {
        Some(p) => from_unit(p, t),
        None => min + (max - min) * t,
    };
    match (now, delta) {
        (Some(now), Some(delta)) => Some(value_at(
            (unit(now) + f32::from(delta) / 127.0).clamp(0.0, 1.0),
        )),
        (Some(_), None) => None,
        (None, _) => Some(value_at(f32::from(value) / 127.0)),
    }
}

/// What MIDI asks of an insert's presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetStep {
    Next,
    Previous,
    /// The preset at this place in the menu, from 0 (a program change).
    Number(u8),
}

impl PresetStep {
    /// The names a MIDI mapping gives the presets' arrows, as parameters of the insert.
    pub const NEXT: &str = "@preset-next";
    pub const PREVIOUS: &str = "@preset-previous";

    fn of_param(param: &str) -> Option<Self> {
        match param {
            Self::NEXT => Some(Self::Next),
            Self::PREVIOUS => Some(Self::Previous),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Document {
    history: History,
    paths: Option<ProjectPaths>,
    dirs: AppDirs,
    autosaver: Autosaver,
    untitled_autosave: Option<PathBuf>,
    media: MediaPool,
    player: ProjectPlayer,
    imports: Vec<Import>,
    /// Where the files being copied are, one after the other, until all are.
    copies: Option<std::sync::mpsc::Receiver<Result<PathBuf, String>>>,
    /// Files of the imports under way already added: one message once all are.
    imported: Vec<String>,
    matching: matching::Matching,
    synced: Option<(u64, u64)>,
    messages: Vec<String>,
    /// A clip to select and open in its editor, asked for by a window that cannot do it.
    revealed_clip: Option<ClipId>,
    /// File being auditioned, and whether it still waits for decoding.
    preview: Option<(PathBuf, bool)>,
    /// Media kept loaded though nothing plays it: the audio editor's before and after.
    kept_media: Vec<PathBuf>,
    recording: Option<Recording>,
    writers: HashMap<(Channel, AutomationTarget), Writer>,
    /// Automated controls held in Read mode (overriding their lane).
    held: HashMap<(Channel, AutomationTarget), f32>,
    was_playing: bool,
    exporting: Option<export::Exporting>,
    /// Inputs of the running audio stream, offered to tracks.
    stream_inputs: usize,
    /// Selected tracks, shared by the views; the last one has the focus.
    track_selection: Vec<TrackId>,
    /// The master is selected, in place of any track.
    master_selected: bool,
    /// The clip selected alone in the timeline, whose own effects the rack shows.
    focused_clip: Option<audiostrada_core::ClipId>,
    /// The plugin scan running in the background, for the windows listing plugins.
    plugin_scan: Option<std::sync::Arc<audiostrada_plugins::scan::Progress>>,
    /// Tempos found in clips, by what they play, and those still being looked for.
    tempos: HashMap<TempoKey, Option<f64>>,
    tempo_jobs: HashMap<TempoKey, std::sync::mpsc::Receiver<Option<f64>>>,
    render_queue: Vec<export::QueuedExport>,
    /// Control waiting for a MIDI controller (MIDI learn): target and value range.
    learning: Option<(Channel, AutomationTarget, f32, f32)>,
    controllers: LiveReader,
    /// The last value of each controller (channel, number) and when it came, to tell a
    /// button pressed from one held.
    pressed: HashMap<(u8, u8), (u8, std::time::Instant)>,
    /// Preset changes asked by MIDI, for the windows to make: channel, insert, which.
    preset_steps: Vec<(Channel, audiostrada_core::InsertId, PresetStep)>,
    /// Archive being written, to its file.
    archiving: Option<std::thread::JoinHandle<Result<PathBuf, String>>>,
    /// The reference file measured, and its integrated loudness.
    reference_lufs: Option<(PathBuf, Option<f64>)>,
    /// Track meters, shared by the views (reading a meter takes its peaks), and when they were
    /// last read.
    levels: HashMap<TrackId, crate::widgets::MeterState>,
    master_level: crate::widgets::MeterState,
    levels_read: std::time::Instant,
}

/// Automation being written for one control.
#[derive(Debug)]
struct Writer {
    mode: AutomationMode,
    value: f32,
    held: bool,
    /// Project time of the last written point.
    last: u64,
    start: u64,
    /// The lane before writing (return point).
    original: Vec<AutomationPoint>,
    /// Control value when the touch started (Trim).
    base: f32,
}

/// Delay after a Touch release before returning to the existing automation.
const RETURN_SECONDS: f64 = 0.05;

/// Range used to clamp trimmed values.
fn target_range(target: &AutomationTarget) -> (f32, f32) {
    match target {
        AutomationTarget::Gain | AutomationTarget::Send(_) => (-120.0, 24.0),
        AutomationTarget::Pan => (-1.0, 1.0),
        AutomationTarget::Mute => (0.0, 1.0),
        AutomationTarget::Param { .. } => (f32::MIN, f32::MAX),
    }
}

/// The automation lanes of a channel.
pub(crate) fn lanes_of(project: &Project, channel: Channel) -> &[AutomationLane] {
    match channel {
        Channel::Master => &project.master.automation,
        Channel::Track(id) => project.track(id).map_or(&[], |t| t.automation.as_slice()),
        Channel::Clip(c) => {
            audiostrada_core::edit::clip(project, c).map_or(&[], |c| c.automation.as_slice())
        }
    }
}

/// The lane of `target` on a channel, created if missing.
pub(crate) fn lane_in<'a>(
    project: &'a mut Project,
    channel: Channel,
    target: &AutomationTarget,
) -> Option<&'a mut AutomationLane> {
    let lanes = match channel {
        Channel::Master => &mut project.master.automation,
        Channel::Track(id) => &mut project.track_mut(id)?.automation,
        Channel::Clip(_) => return None,
    };
    if let Some(i) = lanes.iter().position(|l| &l.target == target) {
        return lanes.get_mut(i);
    }
    lanes.push(AutomationLane::new(target.clone()));
    lanes.last_mut()
}

/// The rate of the last audio stream, for projects opened later to decode their media at it.
static STREAM_RATE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(48_000);

impl Document {
    fn with(project: Project, paths: Option<ProjectPaths>, dirs: AppDirs, dirty: bool) -> Self {
        let mut history = History::new(Project::default());
        history.replace(project, dirty);
        let untitled_autosave = dirs.recovery.as_ref().map(|dir| {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            dir.join(format!(
                "untitled-{stamp}-{}.{}",
                std::process::id(),
                file::EXTENSION
            ))
        });
        let peaks = paths
            .as_ref()
            .map(ProjectPaths::peaks_dir)
            .or_else(|| dirs.peaks.clone());
        let mut doc = Self {
            autosaver: Autosaver::new(
                AUTOSAVE_INTERVAL,
                if dirty { u64::MAX } else { history.revision() },
            ),
            history,
            paths,
            dirs,
            untitled_autosave,
            // Tests run side by side: each starts at the same rate.
            media: MediaPool::new(
                if cfg!(test) {
                    48_000
                } else {
                    STREAM_RATE.load(std::sync::atomic::Ordering::Relaxed)
                },
                peaks,
            ),
            player: ProjectPlayer::new(engine_config()),
            imports: Vec::new(),
            copies: None,
            imported: Vec::new(),
            matching: Default::default(),
            synced: None,
            messages: Vec::new(),
            preview: None,
            kept_media: Vec::new(),
            revealed_clip: None,
            recording: None,
            writers: HashMap::new(),
            held: HashMap::new(),
            was_playing: false,
            exporting: None,
            stream_inputs: 0,
            track_selection: Vec::new(),
            master_selected: false,
            focused_clip: None,
            plugin_scan: None,
            tempos: HashMap::new(),
            tempo_jobs: HashMap::new(),
            render_queue: Vec::new(),
            learning: None,
            controllers: audiostrada_midi::live::LiveMidi::default().reader(),
            pressed: HashMap::new(),
            preset_steps: Vec::new(),
            archiving: None,
            reference_lufs: None,
            levels: HashMap::new(),
            master_level: Default::default(),
            levels_read: std::time::Instant::now(),
        };
        doc.controllers = doc.player.live_midi().reader();
        // The media loads at the first update: a tab restored in the background waits until
        // it is shown, and the stream's rate is known by then.
        doc
    }

    /// The rate the stream about to open will run at, when known before it opens: the media
    /// then decodes at it rather than once more when the stream starts.
    pub fn expect_rate(&mut self, rate: u32) {
        self.media.set_rate(rate);
    }

    /// Asks the main window to select a clip and open it in the piano roll.
    pub fn reveal_clip(&mut self, id: ClipId) {
        self.revealed_clip = Some(id);
    }

    pub fn take_revealed_clip(&mut self) -> Option<ClipId> {
        self.revealed_clip.take()
    }

    pub fn new(dirs: AppDirs) -> Self {
        Self::with(Project::default(), None, dirs, false)
    }

    /// Opens a project; one of another DAW is first written as an AudioStrada project beside it.
    pub fn open(path: &Path, dirs: AppDirs) -> Result<Self, ProjectError> {
        if audiostrada_interchange::is_foreign(path) {
            let imported = audiostrada_interchange::import(path).map_err(ProjectError::Import)?;
            let mut doc = Self::open(&imported.file, dirs)?;
            for w in &imported.warnings {
                doc.notify(interchange_warning(w));
            }
            return Ok(doc);
        }
        let project = file::load(path)?;
        let mut doc = Self::with(project, Some(ProjectPaths::new(path)), dirs, false);
        doc.recover_takes();
        Ok(doc)
    }

    /// Writes the project as a DAWproject, for other DAWs; says what could not go.
    pub fn export_dawproject(&mut self, out: &Path) {
        // Plugins under their names, for the other DAW to show and find.
        fn name(inserts: &mut [audiostrada_core::Insert], plugins: &Database) {
            for i in inserts {
                if let Some(p) = plugins.find(&i.effect) {
                    i.name = Some(p.name.clone());
                }
                for b in &mut i.branches {
                    name(&mut b.inserts, plugins);
                }
            }
        }
        let mut project = self.project().clone();
        let plugins = self.player.plugins();
        for t in &mut project.tracks {
            name(&mut std::sync::Arc::make_mut(t).inserts, plugins);
        }
        name(&mut project.master.inserts, plugins);
        match audiostrada_interchange::dawproject::export(&project, self.paths(), out) {
            Ok(warnings) => {
                self.notify(trf!("Exported to {file}", file = out.display()));
                for w in &warnings {
                    self.notify(interchange_warning(w));
                }
            }
            Err(e) => self.notify(trf!("Cannot export the DAWproject: {error}", error = e)),
        }
    }

    /// Opens the autosave of a project in place of the saved file, keeping the file location.
    pub fn recover(
        autosave: &Path,
        project_file: Option<&Path>,
        dirs: AppDirs,
    ) -> Result<Self, ProjectError> {
        let project = file::load(autosave)?;
        let mut doc = Self::with(project, project_file.map(ProjectPaths::new), dirs, true);
        if project_file.is_none() {
            doc.untitled_autosave = Some(autosave.to_path_buf());
        }
        Ok(doc)
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }

    pub fn project(&self) -> &Project {
        self.history.project()
    }

    pub fn paths(&self) -> Option<&ProjectPaths> {
        self.paths.as_ref()
    }

    pub fn media(&self) -> &MediaPool {
        &self.media
    }

    pub fn player(&self) -> &ProjectPlayer {
        &self.player
    }

    pub fn player_mut(&mut self) -> &mut ProjectPlayer {
        &mut self.player
    }

    /// A new project nothing was done in yet: opening another one can take its place.
    pub fn is_blank(&self) -> bool {
        self.paths.is_none() && !self.history.is_dirty() && self.project().tracks.is_empty()
    }

    /// Sends the project to the background, another tab taking the stream: stops playback,
    /// auditions and the plugins' own windows, returning those to open again on return.
    pub fn park(&mut self) -> Vec<(Channel, audiostrada_core::InsertId)> {
        self.preview(None);
        self.player.engine_mut().stop();
        self.player.close_plugin_windows()
    }

    /// Window title: project name, with a mark when there are unsaved changes.
    pub fn title(&self) -> String {
        let name = self
            .paths
            .as_ref()
            .and_then(|p| p.file.file_stem())
            .map_or_else(
                || self.project().name.clone(),
                |s| s.to_string_lossy().into_owned(),
            );
        format!("{name}{}", if self.history.is_dirty() { " *" } else { "" })
    }

    pub fn selected_tracks(&self) -> &[TrackId] {
        &self.track_selection
    }

    /// The track last selected, which single-track commands act on.
    pub fn focused_track(&self) -> Option<TrackId> {
        self.track_selection.last().copied()
    }

    pub fn is_track_selected(&self, id: TrackId) -> bool {
        self.track_selection.contains(&id)
    }

    /// Selects a track: alone, toggled in the selection (Ctrl) or extended up to it from the
    /// focused track in the shown order (Shift).
    pub fn select_track(&mut self, id: TrackId, mode: SelectMode) {
        self.master_selected = false;
        match mode {
            SelectMode::Only => self.track_selection = vec![id],
            SelectMode::Toggle => {
                if let Some(i) = self.track_selection.iter().position(|&t| t == id) {
                    self.track_selection.remove(i);
                } else {
                    self.track_selection.push(id);
                }
            }
            SelectMode::Extend => {
                let order: Vec<TrackId> = audiostrada_core::routing::visible_tracks(self.project())
                    .into_iter()
                    .map(|(i, _)| self.project().tracks[i].id)
                    .collect();
                let from = self
                    .focused_track()
                    .and_then(|f| order.iter().position(|&t| t == f));
                let to = order.iter().position(|&t| t == id);
                match (from, to) {
                    (Some(a), Some(b)) => {
                        let range = if a <= b { a..=b } else { b..=a };
                        for t in &order[range] {
                            if !self.track_selection.contains(t) {
                                self.track_selection.push(*t);
                            }
                        }
                        self.track_selection.retain(|&t| t != id);
                        self.track_selection.push(id);
                    }
                    _ => self.track_selection = vec![id],
                }
            }
        }
    }

    pub fn set_track_selection(&mut self, tracks: Vec<TrackId>) {
        self.master_selected = false;
        self.track_selection = tracks;
    }

    /// Selects the master alone: the views show its chain and settings, and commands on the
    /// selected tracks leave it alone.
    pub fn select_master(&mut self) {
        self.track_selection.clear();
        self.master_selected = true;
    }

    pub fn is_master_selected(&self) -> bool {
        self.master_selected
    }

    /// The clip selected alone in the timeline.
    pub fn focused_clip(&self) -> Option<audiostrada_core::ClipId> {
        self.focused_clip
    }

    pub fn set_focused_clip(&mut self, clip: Option<audiostrada_core::ClipId>) {
        self.focused_clip = clip;
    }

    /// Reads the track meters, once for every view drawn in the same frame.
    pub fn update_levels(&mut self) {
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(self.levels_read).as_secs_f32();
        if elapsed < 0.004 {
            return;
        }
        self.levels_read = now;
        // Instruments play MIDI: their meter stays on what they play.
        let instruments: Vec<TrackId> = self
            .project()
            .tracks
            .iter()
            .filter(|t| self.is_instrument_track(t.id))
            .map(|t| t.id)
            .collect();
        take_readout(&mut self.master_level, self.player.master_meter(), elapsed);
        let project = self.history.project();
        self.levels.retain(|id, _| project.track(*id).is_some());
        for track in &project.tracks {
            let Some(output) = self.player.track_meter(track.id) else {
                continue;
            };
            let level = self.levels.entry(track.id).or_default();
            // An armed audio track shows its input, heard or not, to set its level.
            match self.player.track_input_meter(track.id) {
                Some(input)
                    if track.armed
                        && track.kind == TrackKind::Audio
                        && !instruments.contains(&track.id) =>
                {
                    take_readout(level, input, elapsed);
                    for ch in 0..output.channels() {
                        output.take_peak(ch);
                    }
                }
                _ => take_readout(level, output, elapsed),
            }
        }
    }

    pub fn master_level(&self) -> crate::widgets::MeterState {
        self.master_level
    }

    /// Keeps the master's clip light as a view left it.
    pub fn set_master_level(&mut self, level: crate::widgets::MeterState) {
        self.master_level.clipped = level.clipped;
    }

    pub fn track_level(&self, id: TrackId) -> crate::widgets::MeterState {
        self.levels.get(&id).copied().unwrap_or_default()
    }

    /// Keeps what a view changed in a meter (its clip light cleared).
    pub fn set_track_level(&mut self, id: TrackId, level: crate::widgets::MeterState) {
        if let Some(l) = self.levels.get_mut(&id) {
            l.clipped = level.clipped;
        }
    }

    pub fn set_stream_inputs(&mut self, inputs: usize) {
        self.stream_inputs = inputs;
    }

    pub fn stream_inputs(&self) -> usize {
        self.stream_inputs
    }

    /// Shows a short message to the user.
    pub fn notify(&mut self, message: String) {
        self.messages.push(message);
    }

    /// Takes the messages produced since the last call (import results, autosave errors).
    pub fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.messages)
    }

    /// Absolute path of a project media path.
    pub fn resolve(&self, media: &Path) -> PathBuf {
        self.paths
            .as_ref()
            .map_or_else(|| media.to_path_buf(), |p| p.resolve(media))
    }

    fn request_media(&mut self) {
        let mut wanted = media_paths(self.project(), self.paths.as_ref());
        wanted.extend(
            self.imports
                .iter()
                .filter(|i| i.copy == FileCopy::Done)
                .map(|i| i.path.clone()),
        );
        wanted.extend(self.preview.iter().map(|p| p.0.clone()));
        wanted.extend(self.kept_media.iter().cloned());
        self.media.retain(&wanted);
    }

    /// Keeps these media loaded, whether they play or not.
    pub fn keep_media(&mut self, paths: Vec<PathBuf>) {
        if paths != self.kept_media {
            self.kept_media = paths;
            self.request_media();
        }
    }

    /// Auditions a file from its start (decoded in the background), or stops with `None`.
    pub fn preview(&mut self, file: Option<&Path>) {
        self.player.preview(None);
        self.preview = file.map(|f| (f.to_path_buf(), true));
        if let Some(f) = file {
            self.media.request(f);
        }
    }

    /// The file being auditioned.
    pub fn previewing(&self) -> Option<&Path> {
        match &self.preview {
            Some((path, true)) => Some(path),
            Some((path, false)) if self.player.previewing() => Some(path),
            _ => None,
        }
    }

    fn poll_preview(&mut self) {
        let Some((path, true)) = self.preview.clone() else {
            return;
        };
        match self.media.state(&path) {
            Some(audiostrada_engine::media::MediaState::Ready) => {
                let data = self.media.audio(&path).cloned();
                self.player.preview(data);
                self.preview = Some((path, false));
            }
            Some(audiostrada_engine::media::MediaState::Failed(e)) => {
                self.messages.push(trf!(
                    "Cannot play {path}: {error}",
                    path = path.display(),
                    error = e
                ));
                self.preview = None;
            }
            _ => {}
        }
    }

    /// Starts importing audio files; each becomes a new track once decoded.
    pub fn import(&mut self, files: &[PathBuf]) {
        self.import_to(files, None);
    }

    /// Imports files at `position`: the first on `track` (or a new track), the others on new
    /// tracks.
    pub fn import_at(&mut self, files: &[PathBuf], track: Option<TrackId>, position: u64) {
        self.import_to(files, Some((track, position)));
    }

    fn import_to(&mut self, files: &[PathBuf], target: Option<(Option<TrackId>, u64)>) {
        for (i, file) in files.iter().enumerate() {
            let target = target.map(|(track, position)| (track.filter(|_| i == 0), position));
            let copy = if self.paths.is_some() {
                FileCopy::Waiting
            } else {
                self.media.request(file);
                FileCopy::Done
            };
            self.imports.push(Import {
                path: file.clone(),
                copy,
                target,
            });
        }
        self.poll_copies();
    }

    /// Takes the files copied, to decode them, and has those waiting copied. One thread at a
    /// time, or two files of one name could take the same place.
    fn poll_copies(&mut self) {
        use std::sync::mpsc::TryRecvError;
        while let Some(copies) = &self.copies {
            let copied = match copies.try_recv() {
                Ok(copied) => copied,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.copies = None;
                    break;
                }
            };
            let Some(k) = self
                .imports
                .iter()
                .position(|i| i.copy == FileCopy::Running)
            else {
                continue;
            };
            match copied {
                Ok(path) => {
                    self.media.request(&path);
                    self.imports[k].path = path;
                    self.imports[k].copy = FileCopy::Done;
                }
                Err(e) => {
                    let path = self.imports.remove(k).path;
                    self.messages.push(trf!(
                        "Cannot copy {path}: {error}",
                        path = path.display(),
                        error = e
                    ));
                }
            }
        }
        // Left without an answer by a thread that stopped.
        self.imports.retain(|i| i.copy != FileCopy::Running);
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let mut files = Vec::new();
        for import in &mut self.imports {
            if import.copy == FileCopy::Waiting {
                import.copy = FileCopy::Running;
                files.push(import.path.clone());
            }
        }
        if files.is_empty() {
            return;
        }
        let (sender, copies) = std::sync::mpsc::channel();
        self.copies = Some(copies);
        std::thread::spawn(move || {
            for file in files {
                let copied = file::import_media(&paths, &file)
                    .map(|stored| paths.resolve(&stored))
                    .map_err(|e| e.to_string());
                if sender.send(copied).is_err() {
                    return;
                }
            }
        });
    }

    pub fn importing(&self) -> usize {
        self.imports.len()
    }

    /// Adds decoded imports to the project, one undo step each, in the order requested.
    fn finish_imports(&mut self) {
        let mut pending = Vec::new();
        for import in std::mem::take(&mut self.imports) {
            if !pending.is_empty() || import.copy != FileCopy::Done {
                pending.push(import);
                continue;
            }
            match self.media.state(&import.path) {
                Some(MediaState::Ready) => {
                    let Some((channels, sample_rate, frames)) = self.media.format(&import.path)
                    else {
                        continue;
                    };
                    let source = Source {
                        path: self
                            .paths
                            .as_ref()
                            .map_or_else(|| import.path.clone(), |p| p.relativize(&import.path)),
                        channels: channels as u16,
                        sample_rate,
                        frames: frames as u64,
                    };
                    let name = import
                        .path
                        .file_stem()
                        .map_or_else(|| "Audio".to_owned(), |s| s.to_string_lossy().into_owned());
                    let target = import.target;
                    let source_channels = source.channels;
                    self.history.edit(&trf!("Import {name}", name = name), |p| {
                        let source = p.add_source(source);
                        let (track, position) = match target {
                            Some((Some(track), position)) if p.track(track).is_some() => {
                                (track, position)
                            }
                            Some((_, position)) => (p.add_track(&name), position),
                            None => (p.add_track(&name), 0),
                        };
                        // A stereo file makes a new (or still empty) track stereo.
                        if source_channels > 1
                            && let Some(t) = p.track_mut(track)
                            && t.clips.is_empty()
                        {
                            t.stereo = true;
                        }
                        if let Some(clip) = p.add_clip(track, source, position) {
                            edit::resolve_overlaps(p, track, &[clip]);
                        }
                    });
                    self.imported.push(name);
                }
                Some(MediaState::Failed(e)) => {
                    self.messages.push(trf!(
                        "Cannot import {path}: {error}",
                        path = import.path.display(),
                        error = e
                    ));
                }
                _ => pending.push(import),
            }
        }
        self.imports = pending;
        if self.imports.is_empty() {
            match std::mem::take(&mut self.imported).as_slice() {
                [] => {}
                [name] => self.messages.push(trf!("Imported {name}", name = name)),
                names => self
                    .messages
                    .push(trf!("{count} files imported", count = names.len())),
            }
        }
    }

    /// Sources whose media could not be loaded, with the absolute path and reason.
    pub fn missing(&self) -> Vec<(SourceId, PathBuf, String)> {
        self.project()
            .sources
            .iter()
            .filter_map(|(id, s)| {
                let path = self.resolve(&s.path);
                match self.media.state(&path) {
                    Some(MediaState::Failed(reason)) => Some((*id, path, reason.clone())),
                    _ => None,
                }
            })
            .collect()
    }

    /// Points a source at another file (undoable).
    pub fn relink(&mut self, source: SourceId, file: &Path) {
        let stored = match &self.paths {
            Some(paths) => match file::import_media(paths, file) {
                Ok(stored) => stored,
                Err(e) => {
                    self.messages.push(trf!(
                        "Cannot copy {path}: {error}",
                        path = file.display(),
                        error = e
                    ));
                    return;
                }
            },
            None => file.to_path_buf(),
        };
        // It may be another recording, of another length or rate.
        let format = audiostrada_media::probe(file).ok();
        self.media.forget(&self.resolve(&stored));
        self.history.edit(tr("Relink media"), |p| {
            if let Some(s) = p.sources.get_mut(&source) {
                s.path = stored;
                if let Some((channels, sample_rate, frames)) = format {
                    (s.channels, s.sample_rate, s.frames) = (channels, sample_rate, frames);
                }
            }
        });
    }

    /// Records the armed tracks from the playhead (inside the punch range if set) and starts
    /// playback. `inputs` is the stream's input count; `offset` moves takes earlier.
    pub fn start_recording(&mut self, inputs: usize, offset: i64) -> Result<(), String> {
        if self.recording.is_some() {
            return Ok(());
        }
        let project = self.history.project().clone();
        let armed_all: Vec<_> = project.tracks.iter().filter(|t| t.armed).collect();
        if armed_all.is_empty() {
            return Err(tr("Arm a track with its R button to record on it.").into());
        }
        let (midi_tracks, armed): (Vec<_>, Vec<_>) = armed_all
            .into_iter()
            .partition(|t| self.is_instrument_track(t.id));
        if inputs == 0 && !armed.is_empty() {
            return Err(
                tr("The audio stream has no inputs. Enable some in Preferences › Audio.").into(),
            );
        }
        let mut targets = Vec::new();
        let mut printed = Vec::new();
        for track in &armed {
            let first = usize::from(track.input);
            let channels: Vec<usize> = if track.stereo {
                vec![first, first + 1]
            } else {
                vec![first]
            };
            if let Some(missing) = channels.iter().find(|&&c| c >= inputs) {
                return Err(trf!(
                    "Track \"{name}\" records input {input}, but the stream has {inputs} input(s).",
                    name = track.name,
                    input = missing + 1,
                    inputs = inputs
                ));
            }
            if track.record_source.processed() {
                printed.push((track.id, track.name.clone(), track.stereo));
            }
            if track.record_source.raw() {
                targets.push(TakeTarget {
                    track: track.id,
                    name: track.name.clone(),
                    inputs: channels,
                });
            }
        }
        let dir = match (&self.paths, &self.dirs.recordings) {
            (Some(paths), _) => paths.audio_dir(),
            (None, Some(dir)) => dir.clone(),
            (None, None) => std::env::temp_dir().join("audiostrada-recordings"),
        };
        let mut punch = project.punch_range;
        let tracks = armed.iter().chain(&midi_tracks).map(|t| t.id).collect();
        let position = self.player.position();
        let start = punch.map_or(position, |(a, _)| position.max(a));
        let (count_in, pre_roll) = (project.metronome.count_in, project.metronome.pre_roll);
        let mut counted = 0;
        if count_in + pre_roll > 0 && !self.player.engine().playing() {
            let tempo = &project.tempo;
            let rate = project.sample_rate;
            // The pre-roll plays bars of the song before where recording starts, which only
            // records from there.
            let mut from = position;
            if pre_roll > 0 {
                let beat = tempo.sample_to_beat(start, rate);
                let bars = f64::from(pre_roll) * tempo.signature_at_beat(beat).beats_per_bar();
                from = tempo.beat_to_sample((beat - bars).max(0.0), rate);
                punch = Some(punch.map_or((start, u64::MAX), |(_, b)| (start, b)));
                self.player.locate(from);
            }
            // The count-in clicks its bars before anything plays, even at the song's start.
            if count_in > 0 {
                let beat = tempo.sample_to_beat(from, rate);
                let beats = f64::from(count_in) * tempo.signature_at_beat(beat).beats_per_bar();
                let seconds = beats * 60.0 / tempo.bpm_at_beat(beat).max(1.0);
                counted = self
                    .player
                    .to_engine((seconds * f64::from(rate)).round() as u64);
            }
        }
        let recorder = if targets.is_empty() {
            None
        } else {
            Some(self.player.start_recording(targets, dir.clone(), punch)?)
        };
        // Where the armed tracks record, what they had is not heard: only the new playing. A
        // loop recorded over is quiet from its start on every pass.
        let window = punch.unwrap_or_else(|| {
            let from = project.looping().map_or(start, |(a, _)| start.min(a));
            (from, u64::MAX)
        });
        let mut audio: Vec<TrackId> = armed.iter().map(|t| t.id).collect();
        audio.extend(
            project
                .tracks
                .iter()
                .filter(|t| {
                    t.printed_from
                        .is_some_and(|f| printed.iter().any(|p| p.0 == f))
                })
                .map(|t| t.id),
        );
        self.player.set_record_window(&audio, Some(window));
        // Its effects ring before the start: it starts where the input does.
        let from = Some(punch.unwrap_or((start, u64::MAX)));
        let mut prints = Vec::new();
        for (track, name, stereo) in printed {
            let name = trf!("{name} (printed)", name = name);
            match self
                .player
                .start_print(track, name, stereo, dir.clone(), from)
            {
                Ok(recorder) => prints.push(recorder),
                Err(e) => self.messages.push(e),
            }
        }
        let midi = (!midi_tracks.is_empty()).then(|| MidiTake {
            reader: self.player.live_midi().reader(),
            events: Vec::new(),
            tracks: midi_tracks.iter().map(|t| t.id).collect(),
            passes: 0,
            clips: Vec::new(),
            notes: 0,
            last: None,
        });
        // What was played answered what was heard: the playback, delayed by the effects.
        let heard = self.player.engine().shared().latency();
        let offset = offset + self.player.to_project(u64::from(heard)) as i64;
        self.player.set_recording_click(true);
        if counted > 0 {
            self.player.engine_mut().play_after_count_in(counted);
        } else {
            self.player.engine_mut().play();
        }
        self.recording = Some(Recording {
            recorder,
            prints,
            dropouts: Vec::new(),
            xruns: None,
            midi,
            start,
            tracks,
            offset,
            seen_playing: false,
            stopping: false,
        });
        Ok(())
    }

    /// Stops capturing; takes are added to the project once their files are closed.
    pub fn stop_recording(&mut self) {
        if let Some(recording) = &mut self.recording
            && !recording.stopping
        {
            recording.stopping = true;
            self.player.set_recording_click(false);
            if recording.recorder.is_some() || !recording.prints.is_empty() {
                self.player.stop_recording();
            }
            if let Some(take) = recording.midi.take() {
                let start = recording.start;
                match self.project().looping() {
                    Some((_, b)) if take.passes > 0 => {
                        let end = self.player.position().min(b);
                        if let Some(r) = &mut self.recording {
                            r.midi = Some(take);
                        }
                        self.merge_midi_pass(end, true);
                    }
                    _ => self.finish_midi_take(take, start),
                }
            }
        }
    }

    /// True when the first insert of a track is an instrument: it records MIDI.
    pub fn is_instrument_track(&self, id: TrackId) -> bool {
        let Some(first) = self.project().track(id).and_then(|t| t.inserts.first()) else {
            return false;
        };
        audiostrada_dsp::info(&first.effect).is_some_and(|i| i.instrument)
            || self
                .player
                .plugins()
                .find(&first.effect)
                .is_some_and(|d| d.instrument)
    }

    /// Turns recorded MIDI into a clip on each recorded instrument track.
    fn finish_midi_take(&mut self, mut take: MidiTake, start: u64) {
        let player = &self.player;
        take.reader
            .drain(|data, position| take.events.push((data, player.to_project(position))));
        let end = self.player.position().max(start + 1);
        // Notes played during a count-in are dropped, except a slightly early first note.
        let early = u64::from(self.project().sample_rate) / 10;
        let (notes, controls) = midi_from_events(&take.events, start, end, early);
        if notes.is_empty() && controls.is_empty() {
            self.messages
                .push(tr("No MIDI was received while recording").into());
            return;
        }
        let tracks = take.tracks;
        let count = notes.len();
        self.history.edit(tr("Record MIDI"), |p| {
            for track in tracks {
                let name = p.track(track).map_or_else(String::new, |t| t.name.clone());
                let clip = midi_clip(name, start, end - start, notes.clone(), controls.clone());
                edit::place_take(p, track, clip);
            }
        });
        self.messages
            .push(trf!("Recorded {count} MIDI note(s)", count = count));
    }

    /// Loop recording: when the playhead jumps back to the loop start, merges the pass just
    /// played into the take, so it plays along on the next pass.
    fn poll_midi_loop(&mut self) {
        let Some((a, b)) = self.project().looping() else {
            return;
        };
        let position = self.player.position();
        let Some(take) = self
            .recording
            .as_mut()
            .filter(|r| !r.stopping)
            .and_then(|r| r.midi.as_mut())
        else {
            return;
        };
        let wrapped = take.last.is_some_and(|last| position + (b - a) / 2 < last);
        take.last = Some(position);
        if wrapped {
            self.merge_midi_pass(b, false);
        }
    }

    /// Adds one loop pass, ending at `end`, to the MIDI clip of each recorded track (created at
    /// the first pass with notes, over the loop). The last pass also ends the recording.
    fn merge_midi_pass(&mut self, end: u64, last: bool) {
        let Some((a, b)) = self.project().looping() else {
            return;
        };
        let rate = self.project().sample_rate;
        let Some(recording) = &mut self.recording else {
            return;
        };
        let start = recording.start;
        let Some(take) = &mut recording.midi else {
            return;
        };
        let player = &self.player;
        take.reader
            .drain(|data, position| take.events.push((data, player.to_project(position))));
        // Messages after the jump back belong to the next pass.
        let split = if last {
            take.events.len()
        } else {
            take.events
                .windows(2)
                .position(|w| w[1].1 + (b - a) / 2 < w[0].1)
                .map_or(take.events.len(), |i| i + 1)
        };
        let pass: Vec<_> = take.events.drain(..split).collect();
        let first = take.passes == 0;
        take.passes += 1;
        let from = if first { start } else { a };
        let early = if first { u64::from(rate) / 10 } else { 0 };
        let (notes, controls) = midi_from_events(&pass, from, end, early);
        take.notes += notes.len();
        let clip_start = start.min(a);
        let shift = from - clip_start;
        let notes: Vec<Note> = notes
            .into_iter()
            .map(|n| Note {
                start: n.start + shift,
                ..n
            })
            .collect();
        let controls: Vec<audiostrada_core::ControlPoint> = controls
            .into_iter()
            .map(|c| audiostrada_core::ControlPoint {
                time: c.time + shift,
                ..c
            })
            .collect();
        let tracks = take.tracks.clone();
        let mut clips = take.clips.clone();
        let total = take.notes;
        if !notes.is_empty() || !controls.is_empty() {
            self.history
                .edit_merged(tr("Record MIDI"), "midi-loop-record", |p| {
                    for track in tracks {
                        let existing = clips.iter().find(|c| c.0 == track).map(|c| c.1);
                        let clip = existing.and_then(|id| {
                            p.track_mut(track)?.clips.iter_mut().find(|c| c.id == id)
                        });
                        match clip {
                            Some(clip) => {
                                let all =
                                    std::sync::Arc::make_mut(clip.notes.get_or_insert_default());
                                all.extend(notes.iter().cloned());
                                all.sort_by_key(|n| (n.start, n.key));
                                if !controls.is_empty() {
                                    let all = std::sync::Arc::make_mut(
                                        clip.controls.get_or_insert_default(),
                                    );
                                    all.extend(controls.iter().cloned());
                                    all.sort_by_key(|c| c.time);
                                }
                            }
                            None => {
                                let name =
                                    p.track(track).map_or_else(String::new, |t| t.name.clone());
                                let clip = midi_clip(
                                    name,
                                    clip_start,
                                    b - clip_start,
                                    notes.clone(),
                                    controls.clone(),
                                );
                                let id = edit::place_take(p, track, clip);
                                clips.retain(|c| c.0 != track);
                                clips.push((track, id));
                            }
                        }
                    }
                });
        }
        if let Some(take) = self.recording.as_mut().and_then(|r| r.midi.as_mut()) {
            take.clips = clips;
        }
        if last {
            if let Some(r) = &mut self.recording {
                r.midi = None;
            }
            self.messages.push(if total == 0 {
                tr("No MIDI was received while recording").into()
            } else {
                trf!("Recorded {count} MIDI note(s) in loop", count = total)
            });
        }
    }

    /// Waveforms of the takes being recorded: track, start and length of a peak (project
    /// samples), and the peaks.
    pub fn live_recording(&self, mut each: impl FnMut(TrackId, u64, f64, &[f32])) {
        let Some(recording) = self.recording.as_ref() else {
            return;
        };
        let rate = self.player.engine().sample_rate().max(1);
        let block = f64::from(audiostrada_engine::record::LIVE_BLOCK)
            * f64::from(self.project().sample_rate)
            / f64::from(rate);
        for recorder in recording.recorder.iter().chain(&recording.prints) {
            recorder.live(|track, start, peaks| {
                each(track, self.player.to_project(start), block, peaks)
            });
        }
    }

    /// Start position and tracks of the recording in progress.
    pub fn recording(&self) -> Option<(u64, &[TrackId])> {
        self.recording
            .as_ref()
            .filter(|r| !r.stopping)
            .map(|r| (r.start, r.tracks.as_slice()))
    }

    fn poll_recording(&mut self) {
        let playing = self.player.engine().playing();
        let Some(recording) = &mut self.recording else {
            return;
        };
        recording.seen_playing |= playing;
        if !recording.stopping && recording.seen_playing && !playing {
            self.stop_recording();
            return;
        }
        self.poll_midi_loop();
        let Some(recording) = &mut self.recording else {
            return;
        };
        if !recording.stopping
            || !recording
                .recorder
                .as_ref()
                .is_none_or(Recorder::is_finished)
            || !recording.prints.iter().all(Recorder::is_finished)
        {
            return;
        }
        let Some(recording) = self.recording.take() else {
            return;
        };
        let offset = recording.offset;
        let results: Vec<_> = recording
            .recorder
            .map(|r| (r.finish(), false))
            .into_iter()
            .chain(recording.prints.into_iter().map(|r| (r.finish(), true)))
            .collect();
        for (result, _) in &results {
            self.messages.extend(
                result
                    .errors
                    .iter()
                    .map(|e| trf!("Recording error: {error}", error = e)),
            );
            if result.dropped > 0 {
                self.messages.push(trf!(
                    "{count} frames were lost while recording: the disk did not keep up.",
                    count = result.dropped
                ));
            }
        }
        let takes: Vec<(TrackId, Source, Clip, bool, u64)> = results
            .iter()
            .flat_map(|(result, printed)| result.takes.iter().map(move |take| (take, *printed)))
            .map(|(take, printed)| {
                let (source, clip) =
                    self.take_clip(take, self.player.engine().sample_rate(), offset);
                (take.track, source, clip, printed, take.clipped)
            })
            .collect();
        if takes.is_empty() {
            return;
        }
        let count = takes.len();
        let dropouts = recording.dropouts;
        let twins: HashMap<TrackId, String> = takes
            .iter()
            .filter(|t| t.3)
            .filter_map(|t| self.project().track(t.0))
            .map(|t| (t.id, trf!("{name} (printed)", name = t.name)))
            .collect();
        self.history.edit(tr("Record"), |p| {
            for (track, source, mut clip, printed, clipped) in takes {
                if clip.length == 0 {
                    continue;
                }
                clip.source = p.add_source(source);
                let target = match twins.get(&track).filter(|_| printed) {
                    Some(name) => {
                        // Heard through the effects already: silent beside its raw take.
                        let both = p
                            .track(track)
                            .is_some_and(|t| t.record_source == RecordSource::Both);
                        edit::printed_twin(p, track, name, both)
                    }
                    None => track,
                };
                let (start, end) = (clip.start, clip.start + clip.length);
                let lost = dropouts
                    .iter()
                    .filter(|&&d| d >= start && d < end)
                    .map(|d| d - start + clip.offset)
                    .collect();
                edit::place_recorded_take(p, target, clip, clipped, lost);
            }
        });
        self.messages
            .push(trf!("Recorded {count} take(s)", count = count));
    }

    /// The source and clip of a recorded file; `offset` moves it earlier (project samples).
    fn take_clip(
        &self,
        take: &audiostrada_engine::record::Take,
        rate: u32,
        offset: i64,
    ) -> (Source, Clip) {
        let stored = self
            .paths
            .as_ref()
            .map_or_else(|| take.path.clone(), |p| p.relativize(&take.path));
        let name = take
            .path
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let source = Source {
            path: stored,
            channels: take.channels,
            sample_rate: rate,
            frames: take.frames,
        };
        let project_rate = self.project().sample_rate;
        let to_project = |samples: u64| {
            (u128::from(samples) * u128::from(project_rate) / u128::from(rate.max(1))) as u64
        };
        let start = to_project(take.start) as i64 - offset;
        let trim = (-start).max(0) as u64;
        let length = to_project(take.frames).saturating_sub(trim);
        let clip = Clip {
            offset: trim,
            ..Clip::new(ClipId(0), SourceId(0), name, start.max(0) as u64, length)
        };
        (source, clip)
    }

    /// Notes the audio dropouts counted so far: those during a recording mark its takes.
    pub fn note_dropouts(&mut self, count: u64) {
        let position = self.player.position();
        let Some(recording) = self.recording.as_mut().filter(|r| !r.stopping) else {
            return;
        };
        if recording.xruns.is_some_and(|before| count > before) {
            recording.dropouts.push(position);
        }
        recording.xruns = Some(count);
    }

    /// Puts back the takes of a recording cut short (AudioStrada stopped while recording),
    /// as one undo step.
    fn recover_takes(&mut self) {
        let Some(dir) = self.paths.as_ref().map(ProjectPaths::audio_dir) else {
            return;
        };
        let recovered = audiostrada_engine::record::recover(&dir);
        if recovered.is_empty() {
            return;
        }
        let count = recovered.len();
        let takes: Vec<(TrackId, Source, Clip)> = recovered
            .iter()
            .filter(|(take, _)| self.project().track(take.track).is_some())
            .map(|(take, rate)| {
                let (source, clip) = self.take_clip(take, *rate, 0);
                (take.track, source, clip)
            })
            .collect();
        self.history.edit(tr("Recover takes"), |p| {
            for (track, source, mut clip) in takes {
                clip.source = p.add_source(source);
                edit::place_recorded_take(p, track, clip, 0, Vec::new());
            }
        });
        self.messages.push(trf!(
            "{count} take(s) of a recording cut short were put back on their tracks.",
            count = count
        ));
    }

    pub fn automation_mode(&self, channel: Channel) -> AutomationMode {
        match channel {
            Channel::Master => self.project().master.automation_mode,
            Channel::Track(id) => self
                .project()
                .track(id)
                .map_or(AutomationMode::Off, |t| t.automation_mode),
            // A clip's lanes play as its track's do.
            Channel::Clip(_) => channel
                .track(self.project())
                .and_then(|t| self.project().track(t))
                .map_or(AutomationMode::Off, |t| t.automation_mode),
        }
    }

    /// True when a lane drives this control.
    pub fn automation_active(&self, channel: Channel, target: &AutomationTarget) -> bool {
        self.automation_mode(channel) != AutomationMode::Off
            && lanes_of(self.project(), channel)
                .iter()
                .any(|l| &l.target == target && l.enabled && !l.points.is_empty())
    }

    /// Value to show for an automated control: held or written value, else the lane at the
    /// playhead. `None` when the control is not automated.
    pub fn automation_value(&self, channel: Channel, target: &AutomationTarget) -> Option<f32> {
        let key = (channel, target.clone());
        if let Some(w) = self.writers.get(&key) {
            return Some(w.value);
        }
        if let Some(&v) = self.held.get(&key) {
            return Some(v);
        }
        if !self.automation_active(channel, target) {
            return None;
        }
        let mut position = self.player.position();
        // A clip's lanes count from the start of its content.
        if let Channel::Clip(c) = channel
            && let Some(clip) = audiostrada_core::edit::clip(self.project(), c)
        {
            position = (position + clip.offset).saturating_sub(clip.start);
        }
        lanes_of(self.project(), channel)
            .iter()
            .find(|l| &l.target == target)
            .and_then(|l| l.value_at(position))
    }

    /// A control moved (`Some`) or was released (`None`). Returns true when automation took
    /// the change (written or overriding the lane); false means it is a static edit.
    pub fn automation_gesture(
        &mut self,
        channel: Channel,
        target: &AutomationTarget,
        value: Option<f32>,
    ) -> bool {
        let key = (channel, target.clone());
        let project = self.history.project().clone();
        let Some(value) = value else {
            if let Some(w) = self.writers.get_mut(&key) {
                w.held = false;
                if matches!(w.mode, AutomationMode::Touch | AutomationMode::Trim) {
                    self.finish_writer(&key, true);
                }
                return true;
            }
            if self.held.remove(&key).is_some() {
                self.player.set_override(&project, channel, target, None);
                return true;
            }
            return false;
        };
        if let Some(w) = self.writers.get_mut(&key) {
            w.value = value;
            w.held = true;
            self.player
                .set_override(&project, channel, target, Some(value));
            return true;
        }
        let mode = self.automation_mode(channel);
        let playing = self.player.engine().playing();
        let active = self.automation_active(channel, target);
        // A clip's lanes are drawn, not written during playback.
        let writable = !matches!(channel, Channel::Clip(_));
        if writable && playing && mode.writes() && (mode != AutomationMode::Trim || active) {
            let now = self.player.position();
            let original = lanes_of(&project, channel)
                .iter()
                .find(|l| &l.target == target)
                .map(|l| l.points.clone())
                .unwrap_or_default();
            if mode != AutomationMode::Trim {
                let before = value_at(&original, now).unwrap_or(value);
                self.history
                    .edit_merged(tr("Write automation"), "automation-write", |p| {
                        if let Some(lane) = lane_in(p, channel, target) {
                            lane.add(now, before, CurveShape::Linear);
                        }
                    });
            }
            self.writers.insert(
                key,
                Writer {
                    mode,
                    value,
                    held: true,
                    last: now,
                    start: now,
                    original,
                    base: value,
                },
            );
            self.player
                .set_override(&project, channel, target, Some(value));
            return true;
        }
        if active {
            self.held.insert(key, value);
            self.player
                .set_override(&project, channel, target, Some(value));
            return true;
        }
        false
    }

    /// Stops writing a control, adding a return to the previous automation if asked.
    fn finish_writer(&mut self, key: &(Channel, AutomationTarget), return_point: bool) {
        let Some(w) = self.writers.remove(key) else {
            return;
        };
        let (channel, target) = key;
        let rate = f64::from(self.project().sample_rate);
        let back = w.last + (RETURN_SECONDS * rate) as u64;
        let returned = (return_point && w.mode != AutomationMode::Trim)
            .then(|| value_at(&w.original, back))
            .flatten();
        let (min, max) = target_range(target);
        let tolerance = if max - min < 1e6 {
            (max - min) * 0.002
        } else {
            0.001
        };
        self.history
            .edit_merged(tr("Write automation"), "automation-write", |p| {
                if let Some(lane) = lane_in(p, *channel, target) {
                    if let Some(v) = returned {
                        lane.add(back, v, CurveShape::Linear);
                    }
                    lane.thin(w.start + 1, w.last.saturating_sub(1), tolerance);
                }
            });
        let project = self.history.project().clone();
        self.player.set_override(&project, *channel, target, None);
        if self.writers.is_empty() {
            self.history.end_gesture();
        }
    }

    /// Advances automation writing with the transport.
    fn poll_automation(&mut self) {
        let playing = self.player.engine().playing();
        let now = self.player.position();
        if playing && !self.was_playing {
            // Write mode: every lane of the track is written from the start of playback.
            let project = self.history.project().clone();
            for track in project
                .tracks
                .iter()
                .filter(|t| t.automation_mode == AutomationMode::Write)
            {
                for lane in track.automation.iter().filter(|l| l.enabled) {
                    let key = (Channel::Track(track.id), lane.target.clone());
                    if self.writers.contains_key(&key) {
                        continue;
                    }
                    let value = lane.value_at(now).unwrap_or(0.0);
                    self.writers.insert(
                        key,
                        Writer {
                            mode: AutomationMode::Write,
                            value,
                            held: false,
                            last: now,
                            start: now,
                            original: lane.points.clone(),
                            base: value,
                        },
                    );
                    self.player.set_override(
                        &project,
                        Channel::Track(track.id),
                        &lane.target,
                        Some(value),
                    );
                }
            }
        }
        if playing {
            let mut edits = Vec::new();
            for ((channel, target), w) in &mut self.writers {
                if now < w.last {
                    // Loop wrap: continue from the loop start.
                    w.last = now;
                    w.start = now;
                    continue;
                }
                if now > w.last {
                    edits.push((
                        *channel,
                        target.clone(),
                        w.mode,
                        w.last,
                        now,
                        w.value,
                        w.value - w.base,
                    ));
                    w.last = now;
                }
            }
            if !edits.is_empty() {
                self.history
                    .edit_merged(tr("Write automation"), "automation-write", |p| {
                        for (channel, target, mode, from, to, value, delta) in edits {
                            let (min, max) = target_range(&target);
                            if let Some(lane) = lane_in(p, channel, &target) {
                                if mode == AutomationMode::Trim {
                                    lane.trim(from + 1, to, delta, min, max);
                                } else {
                                    lane.write(from, to, value);
                                }
                            }
                        }
                    });
            }
        } else if self.was_playing {
            let keys: Vec<_> = self.writers.keys().cloned().collect();
            for key in keys {
                self.finish_writer(&key, false);
            }
            self.history.end_gesture();
        }
        self.was_playing = playing;
    }

    /// Sets the gain of audio clips so their peak reaches `target_db`.
    pub fn normalize_clips(&mut self, ids: &[ClipId], target_db: f32) {
        let project = self.project();
        let ratio = f64::from(self.media.rate()) / f64::from(project.sample_rate.max(1));
        let mut gains = Vec::new();
        for &id in ids {
            let Some(clip) = audiostrada_core::edit::clip(project, id).filter(|c| !c.is_midi())
            else {
                continue;
            };
            let Some(source) = project.sources.get(&clip.source) else {
                continue;
            };
            let Some(data) = self.media.audio(&self.resolve(&source.path)) else {
                continue;
            };
            let frame = |s: u64| ((s as f64 * ratio) as usize).min(data.frames());
            let (a, b) = (frame(clip.offset), frame(clip.offset + clip.length));
            let peak = (0..data.channels())
                .flat_map(|ch| data.channel(ch)[a..b].iter())
                .fold(0.0f32, |m, s| m.max(s.abs()));
            if peak > 1e-6 {
                gains.push((id, target_db - 20.0 * peak.log10()));
            }
        }
        if !gains.is_empty() {
            self.history.edit(tr("Normalize"), |p| {
                for (id, gain) in gains {
                    audiostrada_core::edit::set_clip_gain(p, id, gain);
                }
            });
        }
    }

    /// Gives a built-in effect a file (amp model, impulse response), copied into the project's
    /// Models folder when the project is saved; `None` removes it.
    pub fn set_effect_file(
        &mut self,
        channel: Channel,
        insert: audiostrada_core::InsertId,
        slot: &str,
        file: Option<&Path>,
    ) -> Result<(), String> {
        let stored = match (file, &self.paths) {
            (None, _) => None,
            (Some(file), Some(paths)) => {
                Some(file::import_model(paths, file).map_err(|e| e.to_string())?)
            }
            (Some(file), None) => Some(file.to_path_buf()),
        };
        let label = if stored.is_some() {
            tr("Load file")
        } else {
            tr("Remove file")
        };
        self.history.edit(label, |p| {
            routing::set_insert_file(p, channel, insert, slot, stored);
        });
        Ok(())
    }

    /// The tempo of an audio clip: `None` while it is being looked for in the background (the
    /// window repaints once found), `Some(None)` when no clear tempo comes out.
    pub fn clip_tempo(&mut self, clip: ClipId, ctx: &eframe::egui::Context) -> Option<Option<f64>> {
        let project = self.project();
        let c = audiostrada_core::edit::clip(project, clip).filter(|c| !c.is_midi())?;
        let source = project.sources.get(&c.source)?;
        let path = self.resolve(&source.path);
        let key = (path.clone(), c.offset, c.length, c.stretch.to_bits());
        if let Some(found) = self.tempos.get(&key) {
            return Some(*found);
        }
        if let Some(job) = self.tempo_jobs.get(&key) {
            return match job.try_recv() {
                Ok(found) => {
                    self.tempo_jobs.remove(&key);
                    self.tempos.insert(key, found);
                    Some(found)
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => {
                    self.tempo_jobs.remove(&key);
                    Some(None)
                }
            };
        }
        let Some(data) = self.media.audio(&path).cloned() else {
            return Some(None);
        };
        let ratio = f64::from(data.sample_rate()) / f64::from(project.sample_rate) / c.stretch;
        let frame = |s: u64| ((s as f64 * ratio) as usize).min(data.frames());
        let (a, b) = (frame(c.offset), frame(c.offset + c.length));
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("tempo".into())
            .spawn(move || {
                let mono: Vec<f32> = (a..b)
                    .map(|i| {
                        (0..data.channels())
                            .map(|ch| data.channel(ch)[i])
                            .sum::<f32>()
                    })
                    .collect();
                let _ = tx.send(audiostrada_dsp::tempo::detect_bpm(
                    &mono,
                    data.sample_rate(),
                ));
                ctx.request_repaint();
            });
        if spawned.is_err() {
            return Some(None);
        }
        self.tempo_jobs.insert(key, rx);
        None
    }

    /// Changes the metronome; not an undo step.
    pub fn set_metronome(&mut self, f: impl FnOnce(&mut audiostrada_core::MetronomeSettings)) {
        self.history.modify_unrecorded(|p| f(&mut p.metronome));
    }

    /// Imports a `.mid` file at the playhead: one instrument track (built-in Synth) per part.
    pub fn import_midi(&mut self, path: &Path) -> Result<usize, String> {
        let position = self.player.position();
        self.import_midi_at(path, None, position)
    }

    /// Imports a `.mid` file at `position`: onto `track` when it plays an instrument, its parts
    /// in one clip, else one instrument track (built-in Synth) per part. Returns the parts.
    pub fn import_midi_at(
        &mut self,
        path: &Path,
        track: Option<TrackId>,
        position: u64,
    ) -> Result<usize, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut tracks = audiostrada_midi::file::import(&bytes)?;
        if tracks.is_empty() {
            return Err(tr("the file has no notes").into());
        }
        let rate = f64::from(self.project().sample_rate);
        let count = tracks.len();
        let onto = track.filter(|&t| self.is_instrument_track(t));
        if onto.is_some() {
            let mut first = tracks.remove(0);
            for t in tracks {
                first.notes.extend(t.notes);
                first.controls.extend(t.controls);
            }
            first.controls.sort_by(|a, b| a.0.total_cmp(&b.0));
            tracks = vec![first];
        }
        self.history.edit(tr("Import MIDI"), |p| {
            for track in tracks {
                let notes: Vec<Note> = track
                    .notes
                    .iter()
                    .map(|n| Note {
                        start: (n.start * rate) as u64,
                        length: ((n.length * rate) as u64).max(1),
                        key: n.key,
                        velocity: n.velocity,
                        channel: n.channel,
                        ..Default::default()
                    })
                    .collect();
                let controls: Vec<audiostrada_core::ControlPoint> = track
                    .controls
                    .iter()
                    .filter_map(|&(time, data)| {
                        audiostrada_core::ControlPoint::from_message((time * rate) as u64, data)
                    })
                    .collect();
                let length = notes
                    .iter()
                    .map(|n| n.start + n.length)
                    .chain(controls.iter().map(|c| c.time + 1))
                    .max()
                    .unwrap_or(1);
                let t = match onto {
                    Some(t) => t,
                    None => {
                        let t = p.add_track(&track.name);
                        audiostrada_core::routing::add_insert(
                            p,
                            Channel::Track(t),
                            "synth",
                            Default::default(),
                        );
                        t
                    }
                };
                if let Some(clip) = p.add_midi_clip(t, position, length, notes) {
                    edit::set_controls(p, clip, controls);
                }
            }
        });
        Ok(count)
    }

    /// Writes the MIDI clips of `track` (or of every track) to a `.mid` file.
    pub fn export_midi(&self, path: &Path, track: Option<TrackId>) -> Result<(), String> {
        let project = self.project();
        let (tempo, rate) = (&project.tempo, project.sample_rate);
        let mut parts = Vec::new();
        for t in project
            .tracks
            .iter()
            .filter(|t| track.is_none_or(|id| id == t.id))
        {
            let mut notes = Vec::new();
            let mut controls = Vec::new();
            for clip in t.clips.iter().filter(|c| c.is_midi()) {
                let origin = clip.start.saturating_sub(clip.offset);
                for c in clip.controls.iter().flat_map(|c| c.iter()) {
                    let at = origin + c.time;
                    if at >= clip.start && at < clip.end() {
                        controls.push((tempo.sample_to_beat(at, rate), c.message()));
                    }
                }
                for n in clip.notes.iter().flat_map(|n| n.iter()) {
                    let on = origin + n.start;
                    if on < clip.start || on >= clip.end() {
                        continue;
                    }
                    let off = (on + n.length).min(clip.end());
                    let start = tempo.sample_to_beat(on, rate);
                    notes.push(audiostrada_midi::file::FileNote {
                        start,
                        length: tempo.sample_to_beat(off, rate) - start,
                        key: n.key,
                        velocity: n.velocity,
                        channel: n.channel,
                    });
                }
            }
            if !notes.is_empty() || !controls.is_empty() {
                parts.push(audiostrada_midi::file::FileTrack {
                    name: t.name.clone(),
                    notes,
                    controls,
                });
            }
        }
        if parts.is_empty() {
            return Err(tr("there are no MIDI notes to export").into());
        }
        let bytes = audiostrada_midi::file::export(&parts, tempo.bpm_at_beat(0.0))?;
        std::fs::write(path, bytes).map_err(|e| e.to_string())
    }

    /// Waits for the next MIDI controller moved to map it to a control.
    pub fn learn(&mut self, channel: Channel, target: AutomationTarget, min: f32, max: f32) {
        self.learning = Some((channel, target, min, max));
        self.messages
            .push(tr("MIDI learn: move a controller").into());
    }

    /// The kind of effect and the parameter an effect's control stands for: what a controller
    /// learned on it turns in every project.
    fn kind_of(&self, channel: Channel, target: &AutomationTarget) -> Option<(String, String)> {
        let AutomationTarget::Param { insert, param } = target else {
            return None;
        };
        audiostrada_core::routing::find_insert(self.project(), channel, *insert)
            .map(|i| (i.effect.clone(), param.clone()))
    }

    /// The effects of a kind the player plays: on the armed tracks, else on the tracks
    /// selected (the master's when it is selected).
    fn played_inserts(&self, effect: &str) -> Vec<(Channel, audiostrada_core::InsertId)> {
        let project = self.project();
        let of = |channel: Channel, inserts: &[audiostrada_core::Insert]| {
            inserts
                .iter()
                .filter(|i| i.effect == effect)
                .map(|i| (channel, i.id))
                .collect::<Vec<_>>()
        };
        let armed: Vec<_> = project
            .tracks
            .iter()
            .filter(|t| t.armed)
            .flat_map(|t| of(Channel::Track(t.id), &t.inserts))
            .collect();
        if !armed.is_empty() {
            return armed;
        }
        let mut selected: Vec<_> = self
            .track_selection
            .iter()
            .filter_map(|&id| project.track(id))
            .flat_map(|t| of(Channel::Track(t.id), &t.inserts))
            .collect();
        if self.master_selected {
            selected.extend(of(Channel::Master, &project.master.inserts));
        }
        selected
    }

    /// Controller mapped to a control: (channel, controller).
    pub fn mapping(&self, channel: Channel, target: &AutomationTarget) -> Option<(u8, u8)> {
        if let Some((effect, param)) = self.kind_of(channel, target)
            && let Some(learned) = crate::midi_learn::with(|s| s.of(&effect, &param))
        {
            return Some(learned);
        }
        let track = channel.track(self.project());
        self.project()
            .midi_map
            .iter()
            .find(|m| m.track == track && &m.target == target)
            .map(|m| (m.channel, m.controller))
    }

    pub fn forget_mapping(&mut self, channel: Channel, target: &AutomationTarget) {
        if let Some((effect, param)) = self.kind_of(channel, target) {
            crate::midi_learn::change(|s| s.forget(&effect, &param));
        }
        let track = channel.track(self.project());
        self.history.edit(tr("Forget MIDI mapping"), |p| {
            p.midi_map
                .retain(|m| !(m.track == track && &m.target == target));
        });
    }

    /// Sets a control's own value (not automation), merging continuous changes.
    pub fn set_static(&mut self, channel: Channel, target: &AutomationTarget, value: f32) {
        let key = format!("control:{channel:?}:{target:?}");
        self.history
            .edit_merged(tr("Change control"), &key, |p| match (channel, target) {
                (Channel::Master, AutomationTarget::Gain) => p.master.gain_db = value,
                (Channel::Track(t), AutomationTarget::Gain) => {
                    if let Some(t) = p.track_mut(t) {
                        t.gain_db = value;
                    }
                }
                (Channel::Track(t), AutomationTarget::Pan) => {
                    if let Some(t) = p.track_mut(t) {
                        t.pan = value.clamp(-1.0, 1.0);
                    }
                }
                (Channel::Track(t), AutomationTarget::Mute) => {
                    if let Some(t) = p.track_mut(t) {
                        t.mute = value >= 0.5;
                    }
                }
                (Channel::Track(t), AutomationTarget::Send(to)) => {
                    if let Some(s) = p
                        .track_mut(t)
                        .and_then(|t| t.sends.iter_mut().find(|s| s.target == *to))
                    {
                        s.gain_db = value;
                    }
                }
                (_, AutomationTarget::Param { insert, param }) => {
                    audiostrada_core::routing::set_insert_param(p, channel, *insert, param, value);
                }
                _ => {}
            });
    }

    /// The preset changes MIDI asked for since the last call.
    pub fn take_preset_steps(&mut self) -> Vec<(Channel, audiostrada_core::InsertId, PresetStep)> {
        std::mem::take(&mut self.preset_steps)
    }

    /// A controller's value, and whether it presses a button: it rises past the middle, or
    /// comes high again after a pause (buttons that send only their pressed value).
    fn press(&mut self, midi_channel: u8, controller: u8, value: u8) -> bool {
        let now = std::time::Instant::now();
        let last = self
            .pressed
            .insert((midi_channel, controller), (value, now));
        value >= 64
            && last.is_none_or(|(before, at)| {
                before < 64 || now.duration_since(at) > std::time::Duration::from_millis(250)
            })
    }

    /// A program change: the built-in instruments of the armed tracks take that preset.
    fn program_change(&mut self, program: u8) {
        let steps: Vec<_> = self
            .project()
            .tracks
            .iter()
            .filter(|t| t.armed)
            .filter_map(|t| {
                let first = t.inserts.first()?;
                audiostrada_dsp::info(&first.effect)
                    .is_some_and(|i| i.instrument)
                    .then_some((Channel::Track(t.id), first.id, PresetStep::Number(program)))
            })
            .collect();
        self.preset_steps.extend(steps);
    }

    /// Applies MIDI controllers to their mapped controls, or maps one when learning.
    fn poll_controllers(&mut self) {
        let mut moves = Vec::new();
        let mut programs = Vec::new();
        self.controllers.drain(|data, _| {
            let event = audiostrada_midi::MidiEvent { time: 0, data };
            if let Some((controller, value)) = event.as_control() {
                moves.push((event.channel(), controller, value));
            } else if data[0] & 0xF0 == 0xC0 {
                programs.push(data[1] & 0x7F);
            }
        });
        for program in programs {
            self.program_change(program);
        }
        for (midi_channel, controller, value) in moves {
            let before = self.pressed.get(&(midi_channel, controller)).map(|p| p.0);
            let delta = before.map(|b| i16::from(value) - i16::from(b));
            let pressed = self.press(midi_channel, controller, value);
            if let Some((channel, target, min, max)) = self.learning.take() {
                let track = channel.track(self.project());
                // An effect's parameter is learned for every project, by the kind of effect;
                // the mixer's controls (faders, pans, sends) for this project.
                let kind = self.kind_of(channel, &target);
                let project_has = |m: &audiostrada_core::MidiMapping| {
                    (m.channel == midi_channel && m.controller == controller)
                        || (m.track == track && m.target == target)
                };
                match kind {
                    Some((effect, param)) => {
                        crate::midi_learn::change(|s| {
                            s.learn(crate::midi_learn::Learned {
                                channel: midi_channel,
                                controller,
                                effect,
                                param,
                                min,
                                max,
                            });
                        });
                        if self.project().midi_map.iter().any(project_has) {
                            self.history.edit(tr("MIDI learn"), |p| {
                                p.midi_map.retain(|m| !project_has(m));
                            });
                        }
                    }
                    None => {
                        crate::midi_learn::change(|s| {
                            s.forget_controller(midi_channel, controller)
                        });
                        let mapping = audiostrada_core::MidiMapping {
                            channel: midi_channel,
                            controller,
                            track,
                            target: target.clone(),
                            min,
                            max,
                        };
                        self.history.edit(tr("MIDI learn"), |p| {
                            p.midi_map.retain(|m| !project_has(m));
                            p.midi_map.push(mapping);
                        });
                    }
                }
                self.messages.push(trf!(
                    "Mapped controller {controller} (channel {channel})",
                    controller = controller,
                    channel = midi_channel + 1
                ));
                continue;
            }
            let mapped: Vec<_> = self
                .project()
                .midi_map
                .iter()
                .filter(|m| m.channel == midi_channel && m.controller == controller)
                .cloned()
                .collect();
            let learned = crate::midi_learn::with(|s| s.turned_by(midi_channel, controller));
            if mapped.is_empty() && learned.is_empty() {
                self.play_synth_controller(controller, value, delta);
            }
            // What was learned for every project turns its parameter on the effects of that
            // kind the player plays.
            for l in learned {
                for (channel, insert) in self.played_inserts(&l.effect) {
                    if let Some(step) = PresetStep::of_param(&l.param) {
                        if pressed {
                            self.preset_steps.push((channel, insert, step));
                        }
                        continue;
                    }
                    let target = AutomationTarget::Param {
                        insert,
                        param: l.param.clone(),
                    };
                    let now = self.control_value(channel, &target);
                    let range = (l.min, l.max);
                    let Some(v) = turned((Some(&l.effect), &l.param), range, now, value, delta)
                    else {
                        continue;
                    };
                    if !self.automation_gesture(channel, &target, Some(v)) {
                        self.set_static(channel, &target, v);
                    }
                }
            }
            for m in mapped {
                let channel = m.track.map_or(Channel::Master, Channel::Track);
                // A button stepping an insert's presets.
                if let AutomationTarget::Param { insert, param } = &m.target
                    && let Some(step) = PresetStep::of_param(param)
                {
                    if pressed {
                        self.preset_steps.push((channel, *insert, step));
                    }
                    continue;
                }
                // A button switches as it is pressed and let go.
                let now = match m.target {
                    AutomationTarget::Mute => None,
                    _ => self.control_value(channel, &m.target),
                };
                let range = (m.min, m.max);
                let v = match &m.target {
                    AutomationTarget::Param { insert, param } => {
                        let effect = audiostrada_core::routing::find_insert(
                            self.project(),
                            channel,
                            *insert,
                        )
                        .map(|i| i.effect.clone());
                        turned((effect.as_deref(), param), range, now, value, delta)
                    }
                    _ => turned((None, ""), range, now, value, delta),
                };
                let Some(v) = v else {
                    continue;
                };
                if !self.automation_gesture(channel, &m.target, Some(v)) {
                    self.set_static(channel, &m.target, v);
                }
            }
        }
    }

    /// A keyboard's standard sound controllers on the built-in synth of the armed tracks, when
    /// no control was mapped to them.
    fn play_synth_controller(&mut self, controller: u8, value: u8, delta: Option<i16>) {
        let Some(&(_, id)) = SYNTH_CONTROLLERS.iter().find(|(cc, _)| *cc == controller) else {
            return;
        };
        let Some(param) =
            audiostrada_dsp::info("synth").and_then(|i| i.params.iter().find(|p| p.id == id))
        else {
            return;
        };
        let synths: Vec<(TrackId, audiostrada_core::InsertId)> = self
            .project()
            .tracks
            .iter()
            .filter(|t| t.armed)
            .filter_map(|t| {
                let first = t.inserts.first()?;
                let mpe = first.params.get("mpe").is_some_and(|&m| m >= 0.5);
                // In MPE mode CC 74 shapes each note instead.
                (first.effect == "synth" && !first.bypass && !(mpe && controller == 74))
                    .then_some((t.id, first.id))
            })
            .collect();
        for (track, insert) in synths {
            let channel = Channel::Track(track);
            let target = AutomationTarget::Param {
                insert,
                param: id.to_owned(),
            };
            let now = self.control_value(channel, &target);
            let range = (param.min, param.max);
            let Some(v) = turned((Some("synth"), id), range, now, value, delta) else {
                continue;
            };
            if !self.automation_gesture(channel, &target, Some(v)) {
                self.set_static(channel, &target, v);
            }
        }
    }

    /// What a control is at now: its automation where it plays, else its own value.
    fn control_value(&self, channel: Channel, target: &AutomationTarget) -> Option<f32> {
        if let Some(v) = self.automation_value(channel, target) {
            return Some(v);
        }
        let project = self.project();
        match (channel, target) {
            (Channel::Master, AutomationTarget::Gain) => Some(project.master.gain_db),
            (Channel::Track(t), AutomationTarget::Gain) => project.track(t).map(|t| t.gain_db),
            (Channel::Track(t), AutomationTarget::Pan) => project.track(t).map(|t| t.pan),
            (Channel::Track(t), AutomationTarget::Send(to)) => project
                .track(t)?
                .sends
                .iter()
                .find(|s| s.target == *to)
                .map(|s| s.gain_db),
            (_, AutomationTarget::Param { insert, param }) => {
                let insert = audiostrada_core::routing::find_insert(project, channel, *insert)?;
                insert.params.get(param.as_str()).copied().or_else(|| {
                    let info = audiostrada_dsp::info(&insert.effect)?;
                    info.params
                        .iter()
                        .find(|p| p.id == param)
                        .map(|p| p.default)
                })
            }
            _ => None,
        }
    }

    /// Periodic work: media loading, imports, engine sync, autosave. Call every frame.
    pub fn update(&mut self) {
        let project = self.history.project();
        self.track_selection.retain(|&t| project.track(t).is_some());
        self.poll_controllers();
        self.poll_preview();
        self.poll_automation();
        self.poll_export();
        self.poll_archive();
        self.update_reference();
        self.poll_recording();
        self.poll_copies();
        let media_changed = self.media.poll();
        if audiostrada_rt::take_over_budget() {
            static TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !TOLD.swap(true, std::sync::atomic::Ordering::Relaxed) {
                self.notify(
                    tr(
                        "This project's audio is larger than this computer can keep in memory: \
                         playback may stop for an instant when the system runs short of memory",
                    )
                    .to_owned(),
                );
            }
        }
        // A file already loaded (imported again) brings no change: its import goes on anyway.
        if media_changed || !self.imports.is_empty() {
            self.finish_imports();
        }
        let state = (self.history.revision(), self.media.generation());
        if self.synced != Some(state) {
            self.request_media();
            self.player
                .sync(self.history.project(), self.paths.as_ref(), &self.media);
            self.synced = Some((self.history.revision(), self.media.generation()));
        }
        self.player.update();
        self.poll_matching();
        self.apply_plugin_feedback();
        if self.player.take_resync() {
            self.synced = None;
        }
        let target = match &self.paths {
            Some(paths) => Some(paths.autosave()),
            None => self.untitled_autosave.clone(),
        };
        if let Some(target) = target
            && let Some(Err(e)) = self.autosaver.tick(&self.history, &target)
        {
            self.messages
                .push(trf!("Autosave failed: {error}", error = e));
        }
    }

    /// Creates the engine processor for a stream with the given format.
    pub fn processor(&mut self, sample_rate: u32, max_frames: usize) -> EngineProcessor {
        // A device that reports no rate keeps the current one: at 0 Hz the media would be
        // resampled to nothing and stay silent on the next device.
        let sample_rate = if sample_rate == 0 {
            self.player.engine().sample_rate()
        } else {
            sample_rate
        };
        self.media.set_rate(sample_rate);
        STREAM_RATE.store(sample_rate, std::sync::atomic::Ordering::Relaxed);
        let processor = self.player.processor(sample_rate, max_frames);
        self.synced = None;
        processor
    }

    /// Stores the current state of every plugin in the project.
    fn capture_plugin_states(&mut self) {
        let states = self.player.plugin_states();
        if states.is_empty() {
            return;
        }
        self.history.modify_unrecorded(|p| {
            for (channel, id, state) in states {
                if let Some(insert) = routing::find_insert_mut(p, channel, id) {
                    insert.state = Some(base64::encode(&state));
                }
            }
        });
    }

    /// Plugin parameter changes made in plugin windows go into the project.
    fn apply_plugin_feedback(&mut self) {
        let feedback = self.player.take_param_feedback();
        if feedback.is_empty() {
            return;
        }
        self.history.modify_unrecorded(|p| {
            for (channel, id, param, value) in feedback {
                if let Some(insert) = routing::find_insert_mut(p, channel, id) {
                    insert.params.insert(param.to_string(), value as f32);
                }
            }
        });
    }

    pub fn set_plugins(&mut self, database: Database) {
        self.player.set_plugins(database);
    }

    pub fn set_plugin_scan(
        &mut self,
        progress: Option<std::sync::Arc<audiostrada_plugins::scan::Progress>>,
    ) {
        self.plugin_scan = progress;
    }

    /// How far the background plugin scan is, while one runs.
    pub fn plugin_scan(&self) -> Option<&audiostrada_plugins::scan::Progress> {
        self.plugin_scan.as_deref()
    }

    /// Saves to the current file.
    pub fn save(&mut self) -> Result<(), ProjectError> {
        let paths = self
            .paths
            .clone()
            .ok_or_else(|| ProjectError::Format("project has no file yet".into()))?;
        self.capture_plugin_states();
        file::save(self.project(), &paths)?;
        self.saved(&paths);
        Ok(())
    }

    /// Saves to a new location, copying media from outside the new folder into it.
    pub fn save_as(&mut self, paths: ProjectPaths) -> Result<(), ProjectError> {
        self.capture_plugin_states();
        let collected = file::collect_media(self.project(), &paths, self.paths.as_ref())?;
        let name = paths.file.file_stem().map_or_else(
            || self.project().name.clone(),
            |s| s.to_string_lossy().into_owned(),
        );
        let relocate = |p: &mut Project| {
            p.name = name.clone();
            collected.apply(p);
        };
        // The open project only follows once written: a failed save leaves it where it was.
        let mut saved = self.project().clone();
        relocate(&mut saved);
        file::save(&saved, &paths)?;
        self.history.modify_unrecorded(relocate);
        if let Some(untitled) = self.untitled_autosave.take() {
            autosave::discard(&untitled);
        }
        self.media.set_peaks_dir(Some(paths.peaks_dir()));
        self.paths = Some(paths.clone());
        self.saved(&paths);
        self.synced = None;
        Ok(())
    }

    fn saved(&mut self, paths: &ProjectPaths) {
        self.history.mark_saved();
        self.autosaver.saved(self.history.revision());
        autosave::discard(&paths.autosave());
    }

    /// Removes the autosave when closing without saving changes the user discarded.
    pub fn discard_autosave(&mut self) {
        match &self.paths {
            Some(paths) => autosave::discard(&paths.autosave()),
            None => {
                if let Some(path) = &self.untitled_autosave {
                    autosave::discard(path);
                }
            }
        }
    }

    /// Imports still loading, media still decoding.
    pub fn busy(&self) -> bool {
        !self.imports.is_empty() || self.media.loading() > 0
    }

    /// Blocks until media and imports are loaded (command line use).
    pub fn wait_loaded(&mut self, timeout: Duration) -> bool {
        let end = std::time::Instant::now() + timeout;
        loop {
            self.update();
            if !self.busy() {
                return true;
            }
            if std::time::Instant::now() > end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn dirs(&self) -> &AppDirs {
        &self.dirs
    }
}

/// Takes a readout's peaks since the last call, `elapsed` seconds ago.
fn take_readout(
    level: &mut crate::widgets::MeterState,
    readout: &audiostrada_engine::meter::MeterReadout,
    elapsed: f32,
) {
    use crate::widgets::{METER_FALL_DB_PER_S, METER_FLOOR};
    let mut peaks = [METER_FLOOR; 2];
    for (ch, peak) in peaks.iter_mut().enumerate().take(readout.channels()) {
        *peak = audiostrada_io::tools::gain_to_db(readout.take_peak(ch));
    }
    if readout.channels() == 1 {
        peaks[1] = peaks[0];
    }
    level.push(peaks, elapsed * METER_FALL_DB_PER_S, elapsed);
}

/// What a project of another DAW lost on its way, in the interface's words.
fn interchange_warning(w: &audiostrada_interchange::Warning) -> String {
    use audiostrada_interchange::Warning;
    match w {
        Warning::Left(name) => trf!("Left out (no equivalent here): {name}", name = name),
        Warning::NoSettings(name) => {
            trf!("Plugin without its settings: {name}", name = name)
        }
        Warning::Missing(path) => trf!("Audio file not found: {file}", file = path.display()),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_file_imported_again_finishes_loading() {
        use audiostrada_media::{AudioData, write_wav};
        let dir = audiostrada_core::scratch::dir("reimport");
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        write_wav(&wav, &AudioData::new(vec![vec![0.5; 48_000]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(std::slice::from_ref(&wav));
        assert!(doc.wait_loaded(std::time::Duration::from_secs(10)));
        let track = doc.project().tracks[0].id;
        doc.import_at(std::slice::from_ref(&wav), Some(track), 12_000);
        assert!(
            doc.wait_loaded(std::time::Duration::from_secs(10)),
            "on a track"
        );
        doc.import(std::slice::from_ref(&wav));
        assert!(doc.wait_loaded(std::time::Duration::from_secs(10)), "again");
        // A stereo file too.
        let stereo = dir.join("b.wav");
        write_wav(
            &stereo,
            &AudioData::new(vec![vec![0.5; 48_000], vec![-0.5; 48_000]], 48_000),
        )
        .unwrap();
        doc.import(std::slice::from_ref(&stereo));
        assert!(
            doc.wait_loaded(std::time::Duration::from_secs(10)),
            "stereo"
        );
        assert!(doc.project().tracks.iter().any(|t| t.stereo));
        let _ = std::fs::remove_dir_all(dir);
    }

    use super::*;
    use audiostrada_media::{AudioData, write_wav};

    fn temp(name: &str) -> PathBuf {
        let dir = audiostrada_core::scratch::dir(&format!("doc-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn import_save_reopen() {
        let dir = temp("cycle");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.1; 4800]], 48_000)).unwrap();
        let dirs = AppDirs {
            recovery: Some(dir.join("recovery")),
            peaks: Some(dir.join("peaks")),
            recordings: Some(dir.join("recordings")),
        };
        let mut doc = Document::new(dirs.clone());
        doc.import(std::slice::from_ref(&take));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        assert_eq!(doc.project().tracks.len(), 1);
        assert_eq!(doc.history().undo_label(), Some("Import take"));
        assert!(doc.title().ends_with('*'));

        let paths = ProjectPaths::in_new_folder(&dir, "Song");
        doc.save_as(paths.clone()).unwrap();
        assert_eq!(doc.title(), "Song");
        assert!(
            paths.audio_dir().join("take.wav").exists(),
            "media collected into the project"
        );
        let source = doc.project().sources.values().next().unwrap();
        assert_eq!(source.path, PathBuf::from("Audio Files/take.wav"));

        let mut reopened = Document::open(&paths.file, dirs).unwrap();
        assert!(reopened.wait_loaded(Duration::from_secs(10)));
        assert!(reopened.missing().is_empty());
        assert_eq!(reopened.project().tracks.len(), 1);
        assert!(!reopened.history().is_dirty());
        assert!(reopened.dirs().recovery.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recording_adds_takes_with_the_latency_offset() {
        let dir = temp("record");
        let dirs = AppDirs {
            recordings: Some(dir.clone()),
            ..AppDirs::default()
        };
        let mut doc = Document::new(dirs);
        assert!(doc.start_recording(2, 0).is_err(), "nothing armed");
        doc.history_mut().edit("Track", |p| {
            let t = p.add_track("Vox");
            p.track_mut(t).unwrap().armed = true;
        });
        let mut processor = doc.processor(48_000, 64);
        assert!(doc.start_recording(0, 0).is_err(), "no inputs");
        doc.start_recording(2, 100).unwrap();
        let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
        storage.input_mut(0).fill(0.5);
        for _ in 0..20 {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
        assert!(doc.recording().is_some());
        doc.stop_recording();
        processor.render(&mut storage.buffers(64));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while doc.recording.is_some() && std::time::Instant::now() < deadline {
            doc.update();
            std::thread::sleep(Duration::from_millis(5));
        }
        let track = &doc.project().tracks[0];
        assert_eq!(track.clips.len(), 1);
        let clip = &track.clips[0];
        assert_eq!((clip.start, clip.offset), (0, 100));
        assert_eq!(clip.length, 20 * 64 - 100);
        assert_eq!(doc.history().undo_label(), Some("Record"));
        assert!(dir.join("Vox-01.wav").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn takes_land_where_the_delayed_playback_was_heard() {
        let dir = temp("record-heard");
        let dirs = AppDirs {
            recordings: Some(dir.clone()),
            ..AppDirs::default()
        };
        let mut doc = Document::new(dirs);
        doc.history_mut().edit("Track", |p| {
            let t = p.add_track("Vox");
            p.track_mut(t).unwrap().armed = true;
            audiostrada_core::routing::add_insert(
                p,
                Channel::Master,
                "limiter",
                Default::default(),
            )
            .unwrap();
        });
        let mut processor = doc.processor(48_000, 64);
        doc.update();
        let heard = u64::from(doc.player().engine().shared().latency());
        assert!(heard > 0);
        doc.player_mut().locate(2000);
        let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
        processor.render(&mut storage.buffers(64));
        doc.start_recording(2, 10).unwrap();
        for _ in 0..20 {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
        doc.stop_recording();
        processor.render(&mut storage.buffers(64));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while doc.recording.is_some() && std::time::Instant::now() < deadline {
            doc.update();
            std::thread::sleep(Duration::from_millis(5));
        }
        let clip = &doc.project().tracks[0].clips[0];
        assert_eq!(clip.start, 2000 - 10 - heard);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn both_puts_the_processed_take_on_a_silent_twin() {
        let dir = temp("record-both");
        let dirs = AppDirs {
            recordings: Some(dir.clone()),
            ..AppDirs::default()
        };
        let mut doc = Document::new(dirs);
        doc.history_mut().edit("Track", |p| {
            let t = p.add_track("Vox");
            let track = p.track_mut(t).unwrap();
            track.armed = true;
            track.record_source = RecordSource::Both;
            audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "utility",
                Default::default(),
            )
            .unwrap();
        });
        let mut processor = doc.processor(48_000, 64);
        doc.update();
        doc.player_mut().locate(2000);
        let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
        storage.input_mut(0).fill(0.25);
        processor.render(&mut storage.buffers(64));
        doc.start_recording(2, 0).unwrap();
        for _ in 0..20 {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
        doc.stop_recording();
        processor.render(&mut storage.buffers(64));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while doc.recording.is_some() && std::time::Instant::now() < deadline {
            doc.update();
            std::thread::sleep(Duration::from_millis(5));
        }
        let project = doc.project();
        assert_eq!(project.tracks.len(), 2);
        let (vox, twin) = (&project.tracks[0], &project.tracks[1]);
        assert_eq!(twin.name, "Vox (printed)");
        assert_eq!(twin.printed_from, Some(vox.id));
        assert!(twin.mute && twin.inserts.is_empty());
        assert_eq!(vox.clips.len(), 1);
        assert_eq!(twin.clips.len(), 1);
        assert_eq!(vox.clips[0].start, twin.clips[0].start);
        assert_eq!(doc.history().undo_label(), Some("Record"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_pre_roll_starts_before_the_punch_in_and_dropouts_mark_the_take() {
        let dir = temp("record-pre-roll");
        let dirs = AppDirs {
            recordings: Some(dir.clone()),
            ..AppDirs::default()
        };
        let mut doc = Document::new(dirs);
        doc.history_mut().edit("Track", |p| {
            let t = p.add_track("Vox");
            p.track_mut(t).unwrap().armed = true;
            p.punch_range = Some((200_000, 400_000));
            p.metronome.pre_roll = 1;
        });
        let mut processor = doc.processor(48_000, 64);
        doc.update();
        doc.start_recording(2, 0).unwrap();
        let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
        storage.input_mut(0).fill(0.25);
        processor.render(&mut storage.buffers(64));
        let bar = 96_000;
        assert_eq!(
            doc.player().position(),
            200_000 - bar + 64,
            "a bar at 120 BPM in 4/4"
        );
        doc.note_dropouts(4);
        for block in 0..1700 {
            processor.render(&mut storage.buffers(64));
            if block == 1650 {
                doc.update();
                doc.note_dropouts(5);
            }
        }
        doc.stop_recording();
        processor.render(&mut storage.buffers(64));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while doc.recording.is_some() && std::time::Instant::now() < deadline {
            doc.update();
            std::thread::sleep(Duration::from_millis(5));
        }
        let clip = &doc.project().tracks[0].clips[0];
        assert_eq!(clip.start, 200_000);
        let take = clip.take.as_ref().unwrap();
        assert_eq!(take.number, 1);
        assert_eq!(take.dropouts.len(), 1);
        assert!(take.dropouts[0] > 0 && take.dropouts[0] < clip.length);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn takes_cut_short_are_put_back_when_the_project_opens() {
        let dir = temp("recover-takes");
        let paths = ProjectPaths::in_new_folder(&dir, "Song");
        let mut project = Project::new("Song", 48_000);
        let vox = project.add_track("Vox");
        std::fs::create_dir_all(paths.audio_dir()).unwrap();
        audiostrada_core::file::save(&project, &paths).unwrap();
        let wav = paths.audio_dir().join("Vox-01.wav");
        let mut writer = audiostrada_media::WavWriter::create(&wav, 1, 48_000).unwrap();
        for _ in 0..4800 {
            writer.write_frame(&[0.1]).unwrap();
        }
        drop(writer);
        std::fs::write(
            paths.audio_dir().join("Vox-01.wav.take"),
            format!("{} 9600 48000 1", vox.0),
        )
        .unwrap();
        let doc = Document::open(&paths.file, AppDirs::default()).unwrap();
        let clip = &doc.project().track(vox).unwrap().clips[0];
        assert_eq!((clip.start, clip.length), (9600, 4800));
        assert_eq!(doc.history().undo_label(), Some("Recover takes"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn touch_writes_automation_in_one_undo_step() {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Track", |p| {
            let t = p.add_track("Vox");
            p.track_mut(t).unwrap().automation_mode = AutomationMode::Touch;
        });
        let t = doc.project().tracks[0].id;
        let channel = Channel::Track(t);
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        assert!(
            !doc.automation_gesture(channel, &AutomationTarget::Gain, Some(-3.0)),
            "stopped: static edit"
        );
        doc.player_mut().engine_mut().play();
        let mut run = |doc: &mut Document, blocks: usize| {
            for _ in 0..blocks {
                processor.render(&mut storage.buffers(64));
                doc.update();
            }
        };
        run(&mut doc, 4);
        assert!(doc.automation_gesture(channel, &AutomationTarget::Gain, Some(-6.0)));
        run(&mut doc, 10);
        assert!(doc.automation_gesture(channel, &AutomationTarget::Gain, Some(-12.0)));
        run(&mut doc, 10);
        assert!(doc.automation_gesture(channel, &AutomationTarget::Gain, None));
        let lane = &doc.project().tracks[0].automation[0];
        assert_eq!(lane.target, AutomationTarget::Gain);
        assert!(lane.points.len() >= 2);
        assert_eq!(lane.points.last().unwrap().value, -12.0);
        doc.player_mut().engine_mut().stop();
        run(&mut doc, 2);
        assert_eq!(doc.history().undo_label(), Some("Write automation"));
        doc.history_mut().undo();
        assert!(
            doc.project().tracks[0]
                .automation
                .iter()
                .all(|l| l.points.is_empty())
        );
    }

    /// A device that reports no rate (an ASIO driver before one is set) on the way to another:
    /// the media are not resampled to nothing, and play on the next device.
    #[test]
    fn a_device_without_rate_leaves_the_media_playable() {
        let dir = temp("no-rate");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(std::slice::from_ref(&take));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        drop(doc.processor(48_000, 256));
        drop(doc.processor(0, 256));
        assert_eq!(doc.player().engine().sample_rate(), 48_000);
        // Time for a resampling to fail, as the user picks the next device.
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let mut processor = doc.processor(44_100, 256);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        doc.update();
        assert!(doc.missing().is_empty(), "{:?}", doc.missing());
        doc.player_mut().engine_mut().play();
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 256);
        let mut peak = 0.0f32;
        for _ in 0..40 {
            processor.render(&mut storage.buffers(256));
            peak = storage.output(0).iter().fold(peak, |p, s| p.max(s.abs()));
        }
        assert!(peak > 0.1, "silent on the next device");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exports_without_the_master_effects_when_asked_and_leaves_them_in_the_project() {
        let dir = temp("export-master-fx");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(&[take]);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        doc.history_mut().edit("utility", |p| {
            let id = audiostrada_core::routing::add_insert(
                p,
                Channel::Master,
                "utility",
                Default::default(),
            );
            let insert = p.master.inserts.iter_mut().find(|i| Some(i.id) == id);
            insert.unwrap().gain_db = -20.0;
        });
        let mut peak = |without_master_fx: bool, name: &str| {
            let settings = ExportSettings {
                tail: 0.0,
                without_master_fx,
                ..ExportSettings::default()
            };
            doc.start_export(settings, &dir.join(name)).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
                doc.update();
            }
            let mix = audiostrada_media::load(&dir.join(name)).unwrap();
            mix.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()))
        };
        let with = peak(false, "with.wav");
        let without = peak(true, "without.wav");
        assert!((with / without - 0.1).abs() < 0.01, "{with} vs {without}");
        assert!(!doc.project().master.fx_off);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn exports_mix_and_stems_then_freezes() {
        let dir = temp("export");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs {
            recordings: Some(dir.join("recordings")),
            ..AppDirs::default()
        });
        doc.import(&[take.clone(), take.clone()]);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let settings = ExportSettings {
            format: audiostrada_media::FileFormat::Flac24,
            normalize: Normalize::Peak(-6.0206),
            tail: 0.1,
            stems: true,
            ..ExportSettings::default()
        };
        doc.start_export(settings, &dir.join("Song.wav")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        let mix = audiostrada_media::load(&dir.join("Song.flac")).unwrap();
        assert_eq!(mix.frames(), 9600 + 4800);
        let peak = mix.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.001, "normalized to -6 dB: {peak}");
        assert!(dir.join("Song - take.flac").exists(), "stems");
        assert!(
            doc.take_messages()
                .iter()
                .any(|m| m.starts_with("Exported 3"))
        );

        let t = doc.project().tracks[0].id;
        doc.freeze(t).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        let frozen = doc.project().tracks[0].frozen.expect("frozen");
        assert!(doc.project().sources.contains_key(&frozen.source));
        assert_eq!(doc.history().undo_label(), Some("Freeze track"));
        doc.unfreeze(t);
        assert!(doc.project().tracks[0].frozen.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn render_queue_keeps_the_project_as_queued() {
        let dir = temp("queue");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 4800]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(std::slice::from_ref(&take));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let wav = ExportSettings {
            format: audiostrada_media::FileFormat::Wav24,
            tail: 0.0,
            ..ExportSettings::default()
        };
        doc.queue_export(wav.clone(), &dir.join("Loud")).unwrap();
        let t = doc.project().tracks[0].id;
        doc.history_mut()
            .edit("Quieter", |p| p.track_mut(t).unwrap().gain_db = -6.0206);
        let flac = ExportSettings {
            format: audiostrada_media::FileFormat::Flac16,
            ..wav
        };
        doc.queue_export(flac, &dir.join("Quiet")).unwrap();
        assert_eq!(doc.queued_exports().len(), 2);
        doc.render_queue().unwrap();
        assert!(doc.queued_exports().is_empty());
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        let peak = |name: &str| {
            let audio = audiostrada_media::load(&dir.join(name)).unwrap();
            audio.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()))
        };
        assert!((peak("Loud.wav") - 0.25).abs() < 0.01);
        assert!((peak("Quiet.flac") - 0.125).abs() < 0.01);
        assert!(doc.render_queue().is_err(), "empty queue");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A controller learned on an effect's parameter turns it in the next project too, on the
    /// effect of that kind of the armed track.
    #[test]
    fn a_controller_learned_on_an_effect_turns_it_in_every_project() {
        let project = |name: &str| {
            let mut doc = Document::new(AppDirs::default());
            let mut insert = None;
            doc.history_mut().edit(name, |p| {
                let t = p.add_track(name);
                insert = audiostrada_core::routing::add_insert(
                    p,
                    Channel::Track(t),
                    "synth",
                    Default::default(),
                );
                p.track_mut(t).unwrap().armed = true;
            });
            let channel = Channel::Track(doc.project().tracks[0].id);
            (doc, channel, insert.unwrap())
        };
        let turn = |doc: &mut Document, data: [u8; 3]| {
            let mut processor = doc.processor(48_000, 64);
            let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
            doc.player().live_midi().push(data, 0);
            processor.render(&mut storage.buffers(64));
            doc.update();
        };
        let (mut first, channel, insert) = project("Keys");
        let macro1 = AutomationTarget::Param {
            insert,
            param: "macro1".into(),
        };
        first.learn(channel, macro1.clone(), 0.0, 100.0);
        turn(&mut first, [0xB0, 21, 10]);
        assert!(
            first.project().midi_map.is_empty(),
            "kept for every project"
        );
        let (mut second, channel, insert) = project("Lead");
        let macro1 = AutomationTarget::Param {
            insert,
            param: "macro1".into(),
        };
        assert_eq!(second.mapping(channel, &macro1), Some((0, 21)));
        // The first message tells where the controller is, the next moves the macro by as
        // much as it turned.
        turn(&mut second, [0xB0, 21, 0]);
        assert_eq!(
            second.project().tracks[0].inserts[0].params.get("macro1"),
            None
        );
        turn(&mut second, [0xB0, 21, 127]);
        assert_eq!(
            second.project().tracks[0].inserts[0].params.get("macro1"),
            Some(&100.0)
        );
        second.forget_mapping(channel, &macro1);
        assert_eq!(second.mapping(channel, &macro1), None);
        // A time turns along the knob's curve: down to the bottom, then a step up is barely a
        // millisecond, half a turn the middle of the knob.
        let release = AutomationTarget::Param {
            insert,
            param: "release".into(),
        };
        second.learn(channel, release, 1.0, 8000.0);
        turn(&mut second, [0xB0, 22, 127]);
        turn(&mut second, [0xB0, 22, 0]);
        let release_now = |doc: &Document| doc.project().tracks[0].inserts[0].params["release"];
        assert_eq!(release_now(&second), 1.0);
        turn(&mut second, [0xB0, 22, 1]);
        assert!(release_now(&second) < 1.2, "{}", release_now(&second));
        turn(&mut second, [0xB0, 22, 64]);
        assert!((80.0..100.0).contains(&release_now(&second)));
    }

    #[test]
    fn an_endless_encoder_moves_a_control_from_its_value_without_a_jump() {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            p.track_mut(t).unwrap().gain_db = -30.0;
        });
        let t = doc.project().tracks[0].id;
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        let live = doc.player().live_midi();
        let mut turn = |doc: &mut Document, value: u8| {
            live.push([0xB0, 7, value], 0);
            processor.render(&mut storage.buffers(64));
            doc.update();
        };
        doc.learn(Channel::Track(t), AutomationTarget::Gain, -60.0, 12.0);
        turn(&mut doc, 100);
        // The encoder was left far from the fader: it moves the fader by its own turn.
        turn(&mut doc, 101);
        let gain = doc.project().tracks[0].gain_db;
        assert!((gain - (-30.0 + 72.0 / 127.0)).abs() < 1e-3, "{gain}");
        turn(&mut doc, 91);
        let gain = doc.project().tracks[0].gain_db;
        assert!((gain - (-30.0 - 9.0 * 72.0 / 127.0)).abs() < 1e-3, "{gain}");
    }

    #[test]
    fn a_learnt_button_and_a_program_change_step_the_presets() {
        let mut doc = Document::new(AppDirs::default());
        let mut insert = None;
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            insert = audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "synth",
                Default::default(),
            );
            p.track_mut(t).unwrap().armed = true;
        });
        let (t, insert) = (doc.project().tracks[0].id, insert.unwrap());
        let channel = Channel::Track(t);
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        let live = doc.player().live_midi();
        let mut run = |doc: &mut Document| {
            processor.render(&mut storage.buffers(64));
            doc.update();
        };
        let next = AutomationTarget::Param {
            insert,
            param: PresetStep::NEXT.to_owned(),
        };
        doc.learn(channel, next.clone(), 0.0, 1.0);
        live.push([0xB0, 20, 127], 0);
        run(&mut doc);
        assert_eq!(doc.mapping(channel, &next), Some((0, 20)));
        assert!(doc.take_preset_steps().is_empty(), "learning steps nothing");
        // Pressed and let go, then pressed again: two steps, and nothing set as a value.
        for value in [0, 127, 0, 127] {
            live.push([0xB0, 20, value], 0);
            run(&mut doc);
        }
        assert_eq!(
            doc.take_preset_steps(),
            [(channel, insert, PresetStep::Next); 2]
        );
        assert!(
            !doc.project().tracks[0].inserts[0]
                .params
                .contains_key(PresetStep::NEXT)
        );
        // A program change picks the preset of the armed instrument.
        live.push([0xC0, 5, 0], 0);
        run(&mut doc);
        assert_eq!(
            doc.take_preset_steps(),
            [(channel, insert, PresetStep::Number(5))]
        );
    }

    #[test]
    fn records_midi_and_learns_controllers() {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "synth",
                Default::default(),
            );
            p.track_mut(t).unwrap().armed = true;
        });
        let t = doc.project().tracks[0].id;
        assert!(doc.is_instrument_track(t));
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        doc.start_recording(0, 0).unwrap();
        let live = doc.player().live_midi();
        let mut run = |doc: &mut Document, blocks: usize| {
            for _ in 0..blocks {
                processor.render(&mut storage.buffers(64));
                doc.update();
            }
        };
        run(&mut doc, 10);
        live.push([0x90, 60, 100], 1000);
        live.push([0x80, 60, 0], 3000);
        live.push([0x90, 64, 90], 3200);
        run(&mut doc, 60);
        doc.stop_recording();
        run(&mut doc, 2);
        let clip = doc.project().tracks[0]
            .clips
            .first()
            .expect("MIDI clip")
            .clone();
        let notes = clip.notes.unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(
            (notes[0].key, notes[0].start, notes[0].length),
            (60, 1000, 2000)
        );
        assert_eq!(notes[1].key, 64, "held note closed at the stop");

        doc.learn(Channel::Track(t), AutomationTarget::Gain, -60.0, 12.0);
        live.push([0xB0, 7, 10], 0);
        run(&mut doc, 1);
        assert_eq!(
            doc.mapping(Channel::Track(t), &AutomationTarget::Gain),
            Some((0, 7))
        );
        live.push([0xB0, 7, 127], 0);
        run(&mut doc, 1);
        assert_eq!(doc.project().tracks[0].gain_db, 12.0);
    }

    #[test]
    fn an_armed_instrument_meters_what_it_plays_not_the_input() {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Tracks", |p| {
            let keys = p.add_track("Keys");
            audiostrada_core::routing::add_insert(
                p,
                Channel::Track(keys),
                "synth",
                Default::default(),
            );
            let voice = p.add_track("Voice");
            for t in [keys, voice] {
                p.track_mut(t).unwrap().armed = true;
            }
        });
        let (keys, voice) = (doc.project().tracks[0].id, doc.project().tracks[1].id);
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(2, 2, 64);
        storage.input_mut(0).fill(0.5);
        for _ in 0..20 {
            processor.render(&mut storage.buffers(64));
            doc.update();
            std::thread::sleep(std::time::Duration::from_millis(5));
            doc.update_levels();
        }
        assert!(
            doc.track_level(voice).level[0] > -10.0,
            "the audio track shows its input"
        );
        assert!(
            doc.track_level(keys).level[0] < -50.0,
            "the instrument does not"
        );
    }

    #[test]
    fn notes_played_on_the_instruments_keyboard_are_recorded() {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "synth",
                Default::default(),
            );
            p.track_mut(t).unwrap().armed = true;
        });
        let t = doc.project().tracks[0].id;
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        doc.start_recording(0, 0).unwrap();
        let mut run = |doc: &mut Document, blocks: usize| {
            for _ in 0..blocks {
                processor.render(&mut storage.buffers(64));
                doc.update();
            }
        };
        run(&mut doc, 10);
        assert!(doc.player().play_key(t, [0x90, 67, 100]));
        run(&mut doc, 20);
        assert!(doc.player().play_key(t, [0x80, 67, 0]));
        run(&mut doc, 10);
        doc.stop_recording();
        run(&mut doc, 2);
        let clip = doc.project().tracks[0]
            .clips
            .first()
            .expect("MIDI clip")
            .clone();
        let notes = clip.notes.unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].key, 67);
        assert!(notes[0].length > 1000, "{}", notes[0].length);
    }

    #[test]
    fn keyboard_knobs_turn_the_synth_of_armed_tracks() {
        let mut doc = Document::new(AppDirs::default());
        let mut insert = None;
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            insert = audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "synth",
                Default::default(),
            );
        });
        let (t, insert) = (doc.project().tracks[0].id, insert.unwrap());
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        let live = doc.player().live_midi();
        let mut turn = |doc: &mut Document, cc: u8, value: u8| {
            live.push([0xB0, cc, value], 0);
            processor.render(&mut storage.buffers(64));
            doc.update();
        };
        let param =
            |doc: &Document, id: &str| doc.project().tracks[0].inserts[0].params.get(id).copied();
        turn(&mut doc, 74, 127);
        assert_eq!(param(&doc, "cutoff"), None, "not armed");
        doc.history_mut()
            .edit("Arm", |p| p.track_mut(t).unwrap().armed = true);
        // From where the knob was, as much as it turns.
        turn(&mut doc, 74, 0);
        assert_eq!(param(&doc, "cutoff"), Some(40.0));
        turn(&mut doc, 74, 127);
        assert_eq!(param(&doc, "cutoff"), Some(18_000.0));
        turn(&mut doc, 71, 0);
        assert_eq!(
            param(&doc, "resonance"),
            None,
            "a first message moves nothing"
        );
        turn(&mut doc, 71, 127);
        assert_eq!(param(&doc, "resonance"), Some(95.0));
        // A controller mapped by MIDI learn does only what it was mapped to.
        let target = AutomationTarget::Param {
            insert,
            param: "detune".into(),
        };
        doc.learn(Channel::Track(t), target, 0.0, 50.0);
        turn(&mut doc, 73, 0);
        turn(&mut doc, 73, 127);
        assert_eq!(param(&doc, "detune"), Some(50.0));
        assert_eq!(param(&doc, "attack"), None);
    }

    /// Times importing the file in AUDIOSTRADA_BENCH_WAV.
    #[test]
    fn import_speed() {
        let Some(file) = std::env::var_os("AUDIOSTRADA_BENCH_WAV") else {
            return;
        };
        let mut doc = Document::new(AppDirs::default());
        let rate = std::env::var("AUDIOSTRADA_BENCH_RATE").map_or(48_000, |r| r.parse().unwrap());
        let _processor = doc.processor(rate, 256);
        let started = std::time::Instant::now();
        doc.import(&[PathBuf::from(file)]);
        assert!(doc.wait_loaded(Duration::from_secs(120)));
        eprintln!("imported in {:?}", started.elapsed());
    }

    #[test]
    fn loop_recording_overdubs_each_pass() {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "synth",
                Default::default(),
            );
            p.track_mut(t).unwrap().armed = true;
            p.loop_range = Some((0, 9600));
        });
        let mut processor = doc.processor(48_000, 64);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
        doc.update();
        doc.start_recording(0, 0).unwrap();
        let live = doc.player().live_midi();
        let mut run = |doc: &mut Document, blocks: usize| {
            for _ in 0..blocks {
                processor.render(&mut storage.buffers(64));
                doc.update();
            }
        };
        run(&mut doc, 10);
        live.push([0x90, 60, 100], 1000);
        live.push([0x80, 60, 0], 2000);
        run(&mut doc, 160);
        let notes = |doc: &Document| {
            let clips = &doc.project().tracks[0].clips;
            assert_eq!(clips.len(), 1, "one clip over the loop");
            assert_eq!((clips[0].start, clips[0].length), (0, 9600));
            clips[0]
                .notes
                .as_ref()
                .unwrap()
                .iter()
                .map(|n| (n.key, n.start))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            notes(&doc),
            vec![(60, 1000)],
            "first pass plays on the second"
        );
        live.push([0x90, 64, 90], 5000);
        live.push([0x80, 64, 0], 6000);
        run(&mut doc, 150);
        assert_eq!(notes(&doc), vec![(60, 1000), (64, 5000)]);
        live.push([0x90, 67, 90], 300);
        run(&mut doc, 20);
        doc.stop_recording();
        run(&mut doc, 2);
        assert_eq!(notes(&doc), vec![(67, 300), (60, 1000), (64, 5000)]);
        assert!(
            doc.take_messages()
                .iter()
                .any(|m| m.contains("3 MIDI note"))
        );
        doc.history_mut().undo();
        assert!(doc.project().tracks[0].clips.is_empty(), "one undo step");
    }

    #[test]
    fn normalizes_bounces_and_exports_one_track() {
        let dir = temp("bounce");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs {
            recordings: Some(dir.join("recordings")),
            ..AppDirs::default()
        });
        doc.import(&[take.clone(), take]);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let clip = doc.project().tracks[0].clips[0].id;
        doc.normalize_clips(&[clip], -6.0206);
        let gain = doc.project().tracks[0].clips[0].gain_db;
        assert!((gain - 6.0206).abs() < 0.01, "0.25 peak up to 0.5: {gain}");
        let run = |doc: &mut Document| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
                doc.update();
            }
        };
        let t = doc.project().tracks[0].id;
        let settings = ExportSettings {
            tail: 0.0,
            ..ExportSettings::default()
        };
        doc.export_track(t, settings, &dir.join("one.wav")).unwrap();
        run(&mut doc);
        let one = audiostrada_media::load(&dir.join("one.wav")).unwrap();
        let peak = one.channel(0).iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!(
            (peak - 0.5).abs() < 0.01,
            "only the normalized track: {peak}"
        );

        doc.bounce(t).unwrap();
        run(&mut doc);
        let tracks = &doc.project().tracks;
        assert_eq!(tracks.len(), 3);
        assert!(tracks[0].mute, "original muted");
        assert_eq!(tracks[1].name, "take (bounce)");
        assert_eq!(tracks[1].clips.len(), 1);
    }

    #[test]
    fn strips_heals_consolidates_and_reverses() {
        let dir = temp("clip-ops");
        let take = dir.join("take.wav");
        // Loud, silent, quiet: 0.1 s each at 48 kHz, then the silence twice as long.
        let mut samples = vec![0.0f32; 19_200];
        samples[..4800].fill(0.5);
        samples[14_400..].fill(0.2);
        write_wav(&take, &AudioData::new(vec![samples], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs {
            recordings: Some(dir.join("recordings")),
            ..AppDirs::default()
        });
        doc.import(std::slice::from_ref(&take));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let t = doc.project().tracks[0].id;
        let clip = doc.project().tracks[0].clips[0].id;
        let settings = StripSettings {
            pad_before_ms: 0.0,
            pad_after_ms: 0.0,
            ..StripSettings::default()
        };
        let found = doc.find_sound(&[clip], &settings);
        assert_eq!(found[0].1, [(0, 4800), (14_400, 19_200)]);
        doc.strip_silence(&found, audiostrada_core::edit::StripMode::Strip);
        assert_eq!(doc.project().tracks[0].clips.len(), 2);
        assert_eq!(doc.heal(&[t], 0, 19_200), 1);
        assert_eq!(doc.project().tracks[0].clips[0].length, 19_200);

        let run = |doc: &mut Document| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
                doc.update();
            }
        };
        doc.history_mut().edit("Split", |p| {
            audiostrada_core::edit::split(p, 9600, &[]);
        });
        doc.consolidate(&[(t, 0, 19_200)]).unwrap();
        run(&mut doc);
        let clips = &doc.project().tracks[0].clips;
        assert_eq!(clips.len(), 1, "one clip in place of two");
        assert_eq!((clips[0].start, clips[0].length), (0, 19_200));
        let source = clips[0].source;
        let id = clips[0].id;
        assert!(
            doc.project().sources[&source]
                .path
                .to_string_lossy()
                .contains("consolidated")
        );

        doc.process_clips(&[id], &Process::Reverse).unwrap();
        run(&mut doc);
        let c = &doc.project().tracks[0].clips[0];
        assert_ne!(c.source, source);
        let path = doc.project().sources[&c.source].path.clone();
        let reversed = audiostrada_media::load(&path).unwrap();
        let level = |i: usize| reversed.channel(0)[i].abs();
        assert!(
            (level(100) - 0.2).abs() < 0.01,
            "quiet part first: {}",
            level(100)
        );
        assert!((level(19_100) - 0.5).abs() < 0.01, "loud part last");
    }

    #[test]
    fn two_mono_tracks_become_one_stereo_track() {
        let dir = temp("make-stereo");
        let (left, right) = (dir.join("OH L.wav"), dir.join("OH R.wav"));
        write_wav(&left, &AudioData::new(vec![vec![0.5; 9600]], 48_000)).unwrap();
        write_wav(&right, &AudioData::new(vec![vec![0.25; 9600]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs {
            recordings: Some(dir.join("recordings")),
            ..AppDirs::default()
        });
        // The right one first: the names decide, not the order.
        doc.import(&[right, left]);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let ids: Vec<TrackId> = doc.project().tracks.iter().map(|t| t.id).collect();
        doc.make_stereo(ids[0], ids[1]).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        let tracks = &doc.project().tracks;
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].name, "OH");
        assert!(tracks[0].stereo);
        let clip = &tracks[0].clips[0];
        let source = &doc.project().sources[&clip.source];
        let audio = audiostrada_media::load(&doc.resolve(&source.path)).unwrap();
        let (l, r) = (audio.channel(0)[4800], audio.channel(1)[4800]);
        assert!((l - 0.5).abs() < 1e-3 && (r - 0.25).abs() < 1e-3, "{l} {r}");
        assert_eq!(
            doc.history_mut().undo().as_deref(),
            Some("Convert to a stereo track")
        );
        assert_eq!(doc.project().tracks.len(), 2);
        assert!(!doc.project().tracks[0].stereo, "mono files, mono tracks");
        // A stereo file makes a stereo track.
        let both = dir.join("pair.wav");
        write_wav(&both, &AudioData::new(vec![vec![0.1; 4800]; 2], 48_000)).unwrap();
        doc.import(std::slice::from_ref(&both));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        assert!(doc.project().tracks.last().unwrap().stereo);
    }

    #[test]
    fn track_names_tell_the_side() {
        use super::export::name_side as side;
        assert_eq!(side("Overhead Left"), Some((true, "Overhead".into())));
        assert_eq!(side("OH_R"), Some((false, "OH".into())));
        assert_eq!(side("Room (G)"), Some((true, "Room".into())));
        assert_eq!(side("Snare"), None);
        assert_eq!(side("Bell"), None);
    }

    #[test]
    fn stretched_clips_play_their_rendered_variant() {
        let dir = temp("stretch");
        let take = dir.join("tone.wav");
        let tone: Vec<f32> = (0..24_000)
            .map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin())
            .collect();
        write_wav(&take, &AudioData::new(vec![tone], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(std::slice::from_ref(&take));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let clip = doc.project().tracks[0].clips[0].id;
        doc.history_mut().edit("Stretch", |p| {
            audiostrada_core::edit::stretch_clip(p, clip, 48_000)
        });
        let mut processor = doc.processor(48_000, 480);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 480);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let c = doc.project().tracks[0].clips[0].clone();
        let path = audiostrada_engine::project::clip_media(doc.project(), None, &c).unwrap();
        while doc.media().audio(&path).is_none() && std::time::Instant::now() < deadline {
            doc.update();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(doc.media().audio(&path).unwrap().frames(), 48_000);
        doc.update();
        doc.player_mut().locate(36_000);
        doc.player_mut().engine_mut().play();
        let mut energy = 0.0;
        for _ in 0..10 {
            processor.render(&mut storage.buffers(480));
            doc.update();
            energy += storage.output(0).iter().map(|s| s * s).sum::<f32>();
        }
        assert!(energy > 1.0, "plays past the original end: {energy}");
    }

    #[test]
    fn folders_freeze_with_their_content() {
        let dir = temp("folder-freeze");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 4800]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs {
            recordings: Some(dir.join("recordings")),
            ..AppDirs::default()
        });
        doc.import(&[take.clone(), take]);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let (a, b) = (doc.project().tracks[0].id, doc.project().tracks[1].id);
        let mut folder = None;
        doc.history_mut().edit("Folder", |p| {
            let f = audiostrada_core::routing::add_bus(p, "Drums");
            audiostrada_core::routing::set_parent(p, a, Some(f)).unwrap();
            audiostrada_core::routing::set_parent(p, b, Some(f)).unwrap();
            folder = Some(f);
        });
        let folder = folder.unwrap();
        doc.freeze(folder).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        let frozen = doc
            .project()
            .track(folder)
            .unwrap()
            .frozen
            .expect("frozen folder");
        let source = &doc.project().sources[&frozen.source];
        let audio = audiostrada_media::load(&doc.resolve(&source.path)).unwrap();
        let peak = audio.channel(0).iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 0.01, "both children rendered: {peak}");
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let mut processor = doc.processor(48_000, 480);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 480);
        doc.update();
        doc.player_mut().engine_mut().play();
        for _ in 0..4 {
            processor.render(&mut storage.buffers(480));
            doc.update();
        }
        let level = storage.output(0).iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(
            (level - 0.5).abs() < 0.01,
            "children silent while frozen: {level}"
        );
    }

    #[test]
    fn previews_files_without_the_transport() {
        let dir = temp("preview");
        let file = dir.join("hit.wav");
        write_wav(&file, &AudioData::new(vec![vec![0.4; 4800]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        let mut processor = doc.processor(48_000, 480);
        let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 480);
        doc.preview(Some(&file));
        assert_eq!(doc.previewing(), Some(file.as_path()));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut heard = 0.0f32;
        while std::time::Instant::now() < deadline && heard == 0.0 {
            doc.update();
            processor.render(&mut storage.buffers(480));
            heard = storage.output(1).iter().fold(0.0, |m, s| m.max(s.abs()));
        }
        assert!((heard - 0.4).abs() < 1e-3, "mono to both sides: {heard}");
        assert!(!doc.player().engine().playing(), "transport untouched");
        for _ in 0..12 {
            processor.render(&mut storage.buffers(480));
        }
        assert!(
            storage.output(0).iter().all(|&s| s == 0.0),
            "stops at the end"
        );
        assert_eq!(doc.previewing(), None);
    }

    #[test]
    fn effect_files_are_copied_and_loaded() {
        let dir = temp("nam");
        let model = dir.join("amp.nam");
        std::fs::write(
            &model,
            r#"{"version": "0.5.4", "architecture": "WaveNet",
                "config": {"layers": [{"input_size": 1, "condition_size": 1, "channels": 1,
                "head_size": 1, "kernel_size": 1, "dilations": [1], "activation": "ReLU",
                "gated": false, "head_bias": false}], "head": null, "head_scale": 1.0},
                "weights": [1.0, 2.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0]}"#,
        )
        .unwrap();
        let mut doc = Document::new(AppDirs::default());
        let paths = ProjectPaths::in_new_folder(&dir, "Amp");
        doc.save_as(paths.clone()).unwrap();
        let mut insert = None;
        doc.history_mut().edit("Guitar", |p| {
            let t = p.add_track("Guitar");
            insert = audiostrada_core::routing::add_insert(
                p,
                Channel::Track(t),
                "amp_rig",
                Default::default(),
            );
        });
        let (t, insert) = (doc.project().tracks[0].id, insert.unwrap());
        doc.set_effect_file(Channel::Track(t), insert, "amp", Some(&model))
            .unwrap();
        assert!(paths.models_dir().join("amp.nam").exists());
        let stored = &doc.project().tracks[0].inserts[0].files["amp"];
        assert_eq!(stored, std::path::Path::new("Models/amp.nam"));
        let _processor = doc.processor(48_000, 256);
        doc.update();
        assert!(matches!(
            doc.player().effect_file(insert, "amp"),
            Some(Ok(_))
        ));
        doc.set_effect_file(Channel::Track(t), insert, "amp", None)
            .unwrap();
        assert!(doc.project().tracks[0].inserts[0].files.is_empty());
    }

    #[test]
    fn exports_and_imports_midi_files() {
        let mut doc = Document::new(AppDirs::default());
        let note = Note {
            start: 24_000,
            length: 12_000,
            key: 62,
            velocity: 99,
            channel: 0,
            ..Default::default()
        };
        doc.history_mut().edit("Keys", |p| {
            let t = p.add_track("Keys");
            p.add_midi_clip(t, 48_000, 96_000, vec![note]);
        });
        let path = temp("midi").join("keys.mid");
        assert!(doc.export_midi(&path, Some(TrackId(9999))).is_err());
        doc.export_midi(&path, None).unwrap();
        assert_eq!(doc.import_midi(&path), Ok(1));
        let track = &doc.project().tracks[1];
        assert_eq!(track.name, "Keys");
        assert_eq!(track.inserts[0].effect, "synth");
        let notes = track.clips[0].notes.clone().unwrap();
        assert_eq!(
            (
                notes[0].start,
                notes[0].length,
                notes[0].key,
                notes[0].velocity
            ),
            (72_000, 12_000, 62, 99)
        );
    }

    #[test]
    fn a_midi_file_lands_on_the_chosen_instrument_track_only() {
        let mut doc = Document::new(AppDirs::default());
        let note = |key| Note {
            start: 0,
            length: 12_000,
            key,
            velocity: 90,
            channel: 0,
            ..Default::default()
        };
        doc.history_mut().edit("Parts", |p| {
            let keys = p.add_track("Keys");
            p.add_midi_clip(keys, 0, 48_000, vec![note(60)]);
            let bass = p.add_track("Bass");
            p.add_midi_clip(bass, 0, 48_000, vec![note(36)]);
        });
        let path = temp("midi-onto").join("parts.mid");
        doc.export_midi(&path, None).unwrap();
        let (mut piano, mut plain) = (TrackId(0), TrackId(0));
        doc.history_mut().edit("Targets", |p| {
            piano = p.add_track("Piano");
            audiostrada_core::routing::add_insert(
                p,
                Channel::Track(piano),
                "tines",
                Default::default(),
            );
            plain = p.add_track("Plain");
        });
        let tracks = doc.project().tracks.len();
        assert_eq!(doc.import_midi_at(&path, Some(piano), 96_000), Ok(2));
        assert_eq!(doc.project().tracks.len(), tracks, "no new track");
        let clip = &doc.project().track(piano).unwrap().clips[0];
        assert_eq!(clip.start, 96_000);
        let mut keys: Vec<u8> = clip
            .notes
            .iter()
            .flat_map(|n| n.iter())
            .map(|n| n.key)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, vec![36, 60], "both parts in one clip");
        // A track without an instrument gets new instrument tracks instead.
        assert_eq!(doc.import_midi_at(&path, Some(plain), 0), Ok(2));
        assert_eq!(doc.project().tracks.len(), tracks + 2);
        assert!(doc.project().track(plain).unwrap().clips.is_empty());
    }

    #[test]
    fn missing_media_can_be_relinked() {
        let dir = temp("relink");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.1; 480]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(std::slice::from_ref(&take));
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let paths = ProjectPaths::in_new_folder(&dir, "Song");
        doc.save_as(paths.clone()).unwrap();
        std::fs::remove_file(paths.audio_dir().join("take.wav")).unwrap();

        let mut doc = Document::open(&paths.file, AppDirs::default()).unwrap();
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let missing = doc.missing();
        assert_eq!(missing.len(), 1);
        doc.relink(missing[0].0, &take);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        assert!(doc.missing().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_reference_is_measured_and_matched_to_the_mix() {
        let dir = temp("reference");
        let song = dir.join("song.wav");
        let sine: Vec<f32> = (0..96_000)
            .map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin())
            .collect();
        write_wav(&song, &AudioData::new(vec![sine], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        assert_eq!(doc.reference_gain(), 0.0);
        doc.set_reference(Some(&song));
        assert_eq!(doc.history().undo_label(), Some("Reference track"));
        assert!(doc.project().reference.as_ref().unwrap().matched);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while doc.reference_loudness().is_none() && std::time::Instant::now() < deadline {
            doc.update();
            std::thread::sleep(Duration::from_millis(5));
        }
        let lufs = doc.reference_loudness().expect("measured");
        assert!((-12.0..-3.0).contains(&lufs), "{lufs}");
        assert_eq!(doc.reference_gain(), 0.0, "no mix loudness yet");
        doc.set_reference_matched(false);
        assert!(!doc.project().reference.as_ref().unwrap().matched);
        doc.set_reference(Some(&song));
        assert!(
            !doc.project().reference.as_ref().unwrap().matched,
            "a new file keeps the choice"
        );
        doc.player_mut().set_reference_listening(true);
        doc.set_reference(None);
        assert!(doc.project().reference.is_none());
        assert!(!doc.player().reference_listening());
        doc.update();
        assert_eq!(doc.reference_loudness(), None);
        assert_eq!(
            doc.history_mut().undo().as_deref(),
            Some("Remove reference track")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tracks_are_selected_alone_toggled_or_extended() {
        let mut doc = Document::new(AppDirs::default());
        let mut ids = Vec::new();
        doc.history_mut().edit("Tracks", |p| {
            ids = ["A", "B", "C", "D"].map(|n| p.add_track(n)).to_vec();
        });
        assert_eq!(doc.focused_track(), None);
        doc.select_track(ids[1], SelectMode::Only);
        doc.select_track(ids[3], SelectMode::Extend);
        assert_eq!(doc.selected_tracks(), [ids[1], ids[2], ids[3]]);
        assert_eq!(doc.focused_track(), Some(ids[3]));
        doc.select_track(ids[2], SelectMode::Toggle);
        assert!(!doc.is_track_selected(ids[2]));
        doc.select_track(ids[0], SelectMode::Toggle);
        assert_eq!(doc.focused_track(), Some(ids[0]));
        doc.select_track(ids[2], SelectMode::Extend);
        assert_eq!(doc.selected_tracks(), [ids[1], ids[3], ids[0], ids[2]]);
        doc.set_track_selection(Vec::new());
        doc.select_track(ids[2], SelectMode::Extend);
        assert_eq!(doc.selected_tracks(), [ids[2]], "nothing to extend from");
        use eframe::egui::Modifiers;
        assert_eq!(
            SelectMode::from_modifiers(Modifiers::COMMAND),
            SelectMode::Toggle
        );
        assert_eq!(
            SelectMode::from_modifiers(Modifiers::SHIFT),
            SelectMode::Extend
        );
        assert_eq!(
            SelectMode::from_modifiers(Modifiers::NONE),
            SelectMode::Only
        );
        assert_eq!(doc.title(), "Untitled *");
        doc.notify("hello".into());
        assert_eq!(doc.take_messages(), ["hello"]);
        assert!(doc.take_messages().is_empty());
    }

    #[test]
    fn stems_of_tracks_with_one_name_get_a_file_each() {
        let dir = temp("same-stems");
        let take = dir.join("take.wav");
        write_wav(&take, &AudioData::new(vec![vec![0.25; 4800]], 48_000)).unwrap();
        let mut doc = Document::new(AppDirs::default());
        doc.import(&[take.clone(), take]);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let settings = ExportSettings {
            stems: true,
            mix: false,
            tail: 0.0,
            ..ExportSettings::default()
        };
        doc.start_export(settings, &dir.join("Song.wav")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while doc.export_progress().is_some() && std::time::Instant::now() < deadline {
            doc.update();
        }
        assert!(dir.join("Song - take.wav").exists());
        assert!(dir.join("Song - take (2).wav").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_as_takes_the_effect_files_along() {
        let dir = temp("save-as-models");
        let (one, two) = (dir.join("one"), dir.join("two"));
        for (folder, bytes) in [(&one, b"1"), (&two, b"2")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("cab.wav"), bytes).unwrap();
        }
        let mut doc = Document::new(AppDirs::default());
        doc.save_as(ProjectPaths::in_new_folder(&dir, "First"))
            .unwrap();
        let mut ids = Vec::new();
        doc.history_mut().edit("Effects", |p| {
            let channel = Channel::Track(p.add_track("Guitar"));
            let parallel = routing::add_parallel(p, channel, 0).unwrap();
            for branch in 0..2 {
                let id = routing::add_insert(p, channel, "amp_rig", Default::default()).unwrap();
                routing::move_within(p, channel, id, (Some((parallel, branch)), 0)).unwrap();
                ids.push((channel, id));
            }
        });
        for (&(channel, id), folder) in ids.iter().zip([&one, &two]) {
            let file = folder.join("cab.wav");
            doc.set_effect_file(channel, id, "cab", Some(&file))
                .unwrap();
        }
        let paths = ProjectPaths::in_new_folder(&dir, "Second");
        doc.save_as(paths.clone()).unwrap();
        std::fs::remove_dir_all(dir.join("First")).unwrap();
        for (&(channel, id), bytes) in ids.iter().zip([b"1", b"2"]) {
            let insert = routing::find_insert(doc.project(), channel, id).unwrap();
            let file = paths.resolve(&insert.files["cab"]);
            assert_eq!(std::fs::read(file).unwrap(), bytes);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_imported_into_a_saved_project_are_copied_in_order_under_their_own_names() {
        use audiostrada_media::{AudioData, write_wav};
        let dir = audiostrada_core::scratch::dir("import-copies");
        let (a, b) = (dir.join("a"), dir.join("b"));
        for (folder, level) in [(&a, 0.25), (&b, 0.5)] {
            std::fs::create_dir_all(folder).unwrap();
            let audio = AudioData::new(vec![vec![level; 4_800]], 48_000);
            write_wav(&folder.join("kick.wav"), &audio).unwrap();
        }
        let mut doc = Document::new(AppDirs::default());
        let paths = ProjectPaths::in_new_folder(&dir, "Song");
        doc.save_as(paths.clone()).unwrap();
        doc.import(&[a.join("kick.wav"), a.join("gone.wav"), b.join("kick.wav")]);
        assert_eq!(doc.importing(), 3);
        assert!(doc.wait_loaded(Duration::from_secs(10)));
        let project = doc.project();
        let stored: Vec<PathBuf> = project
            .tracks
            .iter()
            .map(|t| project.sources[&t.clips[0].source].path.clone())
            .collect();
        assert_eq!(
            stored,
            [
                PathBuf::from("Audio Files/kick.wav"),
                PathBuf::from("Audio Files/kick (2).wav")
            ]
        );
        let messages = doc.take_messages();
        assert!(
            messages.iter().any(|m| m.contains("gone.wav")),
            "{messages:?}"
        );
    }
}
