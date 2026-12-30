//! An open project: undo history, file location, autosave, media and playback.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use audiostrada_core::automation::{
    AutomationLane, AutomationMode, AutomationPoint, AutomationTarget, CurveShape,
};
use audiostrada_core::autosave::{self, Autosaver};
use audiostrada_core::file::{self, ProjectError};
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::tempo::TempoMap;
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
mod automation;
mod controllers;
mod export;
mod hardware;
mod import;
mod matching;
mod processing;
mod recording;
mod reference;
mod sync;

use automation::*;
pub use controllers::PresetStep;
use import::*;
pub use processing::{Found, StripSettings};
use recording::*;

pub use export::{ExportRange, ExportSettings, Measuring, Normalize, Process};
pub use hardware::StreamShape;

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);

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
    imported: Vec<crate::import_rates::Imported>,
    /// The project had no audio when the imports under way began.
    import_fresh: bool,
    /// What the last import says of its files' sample rates, for the window to show.
    rate_report: Option<crate::import_rates::RateReport>,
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
    following: sync::Following,
    hardware: hardware::Hardware,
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

/// The rate of the last audio stream, for projects opened later to decode their media at it.
static STREAM_RATE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(48_000);

fn store_states(
    project: &mut Project,
    states: Vec<(Channel, audiostrada_core::InsertId, Vec<u8>)>,
) {
    for (channel, id, state) in states {
        if let Some(insert) = routing::find_insert_mut(project, channel, id) {
            insert.state = Some(base64::encode(&state));
        }
    }
}

impl Document {
    pub(crate) fn with(
        project: Project,
        paths: Option<ProjectPaths>,
        dirs: AppDirs,
        dirty: bool,
    ) -> Self {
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
            import_fresh: false,
            rate_report: None,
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
            following: sync::Following::default(),
            hardware: hardware::Hardware::default(),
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

    /// Changes the tempo map (an undo step, or a part of the gesture `merge`). When the tempo
    /// changes along the song, the playhead stopped stays on its beat: `at`, or where it is.
    /// False when it is refused, with a message.
    pub fn change_tempo(
        &mut self,
        label: &str,
        merge: Option<&str>,
        at: Option<f64>,
        f: impl FnOnce(&TempoMap) -> TempoMap,
    ) -> bool {
        let project = self.project();
        let (rate, old) = (project.sample_rate, project.tempo.clone());
        let new = f(&old);
        if new == old {
            return true;
        }
        let changes = old.tempos().len() > 1 || new.tempos().len() > 1;
        if changes && self.recording().is_some() {
            self.notify(tr("The tempo changes cannot be edited while recording").into());
            return false;
        }
        let follow = changes && !project.audio_keeps_time;
        let beat = at.unwrap_or_else(|| old.beat_playing(self.player.position(), rate));
        let edit = |p: &mut Project| audiostrada_core::edit::set_tempo(p, new.clone());
        match merge {
            Some(key) => self.history.edit_restarted(label, key, edit),
            None => self.history.edit(label, edit),
        };
        if follow && old.tempos() != new.tempos() && !self.player.engine().playing() {
            self.player.locate(new.beat_to_sample(beat, rate));
        }
        true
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
        self.paths.is_none() && !self.is_unsaved()
    }

    /// Something would be lost with it: changes not saved, or the take being recorded.
    pub fn is_unsaved(&self) -> bool {
        self.history.is_dirty() || self.recording.is_some()
    }

    /// Sends the project to the background, another tab taking the stream: stops playback,
    /// auditions and the plugins' own windows, returning those to open again on return.
    pub fn park(&mut self) -> Vec<(Channel, audiostrada_core::InsertId)> {
        self.preview(None);
        self.stop_following();
        self.player.engine_mut().set_held(false);
        self.player.engine_mut().stop_aside();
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

    pub fn stream_inputs(&self) -> usize {
        self.stream().inputs
    }

    /// Shows a short message to the user.
    pub fn notify(&mut self, message: String) {
        self.messages.push(message);
    }

    pub(crate) fn take_rate_report(&mut self) -> Option<crate::import_rates::RateReport> {
        self.rate_report.take()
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

    /// Gives an output of a plugin a strip of its own in the mixer, or takes it away.
    pub fn set_plugin_output(
        &mut self,
        track: TrackId,
        insert: audiostrada_core::InsertId,
        output: &audiostrada_plugins::OutputDesc,
        on: bool,
    ) {
        let (label, channel) = (tr("Plugin outputs"), output.channel);
        if on {
            let strip = audiostrada_core::PluginOutput {
                insert,
                channel,
                stereo: output.stereo,
            };
            self.history.edit(label, |p| {
                routing::add_output(p, track, strip, &output.name);
            });
        } else {
            self.history
                .edit(label, |p| routing::remove_output(p, insert, channel));
        }
    }

    /// The name a plugin gives the output a bus plays, and the track of the plugin.
    pub fn plugin_output_name(
        &mut self,
        bus: &audiostrada_core::Track,
    ) -> Option<(TrackId, String)> {
        let output = bus.plugin_output?;
        let source = routing::output_source(self.project(), bus.id)?;
        let name = self
            .player
            .plugin_outputs(routing::Channel::Track(source), output.insert)
            .iter()
            .find(|o| o.channel == output.channel)
            .map_or_else(|| bus.name.clone(), |o| o.name.clone());
        Some((source, name))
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
        self.set_effect_file_with(channel, insert, slot, file, &[])
            .map(|_| ())
    }

    /// The same, with the parameters that make the effect use the file, in one undo step.
    /// Returns whether anything changed.
    pub fn set_effect_file_with(
        &mut self,
        channel: Channel,
        insert: audiostrada_core::InsertId,
        slot: &str,
        file: Option<&Path>,
        params: &[(String, f32)],
    ) -> Result<bool, String> {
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
        Ok(self.history.edit(label, |p| {
            routing::set_insert_file(p, channel, insert, slot, stored);
            for (name, value) in params {
                routing::set_insert_param(p, channel, insert, name, *value);
            }
        }))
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

    /// Periodic work: media loading, imports, engine sync, autosave. Call every frame.
    pub fn update(&mut self) {
        let project = self.history.project();
        self.track_selection.retain(|&t| project.track(t).is_some());
        self.poll_controllers();
        self.poll_preview();
        self.poll_automation();
        self.poll_export();
        self.poll_hardware();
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
    pub(crate) fn capture_plugin_states(&mut self) {
        let states = self.player.plugin_states();
        if states.is_empty() {
            return;
        }
        self.history.modify_unrecorded(|p| store_states(p, states));
    }

    /// The project with the current state of every plugin, left as it is.
    pub(crate) fn with_plugin_states(&mut self) -> Project {
        let mut project = self.project().clone();
        store_states(&mut project, self.player.plugin_states());
        project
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

#[cfg(test)]
mod tests;
