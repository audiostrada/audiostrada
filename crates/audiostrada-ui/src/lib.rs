//! AudioStrada user interface (egui + wgpu).

mod actions;
mod add_tracks;
pub mod appimage;
mod assistants_window;
mod browser;
mod captures;
mod chains;
mod channel_editor;
mod clip_tools;
mod console_ui;
pub mod control;
mod dialog;
mod dialogs;
pub mod document;
mod drum_rhythms;
mod drum_sequencer;
mod drums_editor;
mod editor_frame;
mod effect_browser;
mod effect_editors;
mod effect_frame;
mod effect_shot;
mod export_window;
pub mod extension;
mod favorites;
mod frame_stats;
pub(crate) use audiostrada_editors::gear;
mod host;
pub use audiostrada_editors::{i18n, trf};
#[cfg(test)]
mod i18n_check;
mod inspector;
mod integrations;
mod keymap;
mod layout;
mod license_window;
mod listening;
mod markers;
mod metronome_window;
mod midi_learn;
mod midi_tools;
mod mix_tools;
mod mixer;
mod nam_library;
mod palette;
mod piano_roll;
mod plots;
mod plugin_categories;
mod preferences;
mod prepare_window;
mod presets;
mod recording;
mod reference_window;
mod report;
mod rig_editor;
mod screens;
mod settings;
mod setup_window;
mod song_bar;
mod song_tools;
mod synth_editor;
mod synth_presets;
mod tabs;
pub(crate) use audiostrada_editors::theme;
mod timeline;
mod tone3000;
mod track_icons;
mod track_menu;
mod transport;
mod trigger_editor;
mod ui_prefs;
mod update_window;
mod updates;
mod updates_end;
mod versions_window;
mod video_capture;
mod whats_new;
mod windowing;
pub(crate) use audiostrada_editors::widgets;

#[cfg(test)]
mod app_tests;
#[cfg(test)]
mod test_sweep;

/// The system's configuration folder, where AudioStrada keeps its own; tests get a folder of
/// their own, so that they never touch the user's presets, chains or libraries.
pub(crate) fn config_dir() -> Option<PathBuf> {
    if cfg!(test) {
        return Some(audiostrada_core::scratch::dir("test-config"));
    }
    audiostrada_core::profile::config_dir()
}

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use audiostrada_core::ProjectPaths;
use audiostrada_core::autosave;
use audiostrada_plugins::scan::Database;
use eframe::egui::{self, Event};

pub use crate::actions::Action;
use crate::browser::Browser;
use crate::document::{AppDirs, Document};
pub use crate::host::{AudioHost, ProcessorFactory};
use crate::i18n::tr;
pub use crate::keymap::{Keymap, Preset};
pub use crate::layout::Pane;
use crate::layout::{PaneContent, Workspace};
use crate::mixer::MixerView;
use crate::palette::CommandPalette;
use crate::preferences::PreferencesWindow;
pub use crate::presets::factory_presets;
pub use crate::report::install as install_crash_reports;
pub use crate::settings::{AudioSettingsPanel, SettingsChange};
use crate::timeline::TimelineView;
use crate::transport::{EditMode, EditSettings};
pub use crate::ui_prefs::{ThemeChoice, UiPrefs, WindowState};

const REFRESH: Duration = audiostrada_editors::REFRESH;
pub(crate) use audiostrada_editors::controls::{animate, paint_logo};
/// Repaint rate at rest (stopped, silent): input still repaints at once.
const IDLE_REFRESH: Duration = Duration::from_millis(250);
/// The screen's refresh period, when it does not tell.
const SCREEN_FRAME: Duration = Duration::from_micros(16_667);
/// At rest with a plugin's window open.
const PLUGIN_REFRESH: Duration = Duration::from_millis(50);
const SCREENSHOT_FRAME: u32 = 60;
const MAX_RECENT: usize = 10;
const LAYOUT_SAVE_INTERVAL: Duration = Duration::from_secs(2);
const MIDI_PORTS_INTERVAL: Duration = Duration::from_secs(2);

/// Development aid: with `AUDIOSTRADA_SCREENSHOT=<file.ppm>`, saves the window after a few frames
/// (`AUDIOSTRADA_SCREENSHOT_FRAME`, to leave time for `--control` to set it up) and closes it.
/// With `AUDIOSTRADA_SCREENSHOT_WINDOW` set, the other windows are drawn inside the main one and
/// only the menu or window on top is saved; `AUDIOSTRADA_SCREENSHOT_CLICK=x,y` clicks there (in
/// points) half a second before.
#[derive(Debug)]
struct Screenshot {
    path: PathBuf,
    frames: u32,
    at: u32,
    window: bool,
    click: Option<egui::Pos2>,
    done: Arc<AtomicBool>,
}

impl Screenshot {
    fn from_env() -> Option<Self> {
        std::env::var_os("AUDIOSTRADA_SCREENSHOT").map(|path| Self {
            path: path.into(),
            frames: 0,
            at: std::env::var("AUDIOSTRADA_SCREENSHOT_FRAME")
                .ok()
                .and_then(|f| f.parse().ok())
                .unwrap_or(SCREENSHOT_FRAME),
            window: std::env::var_os("AUDIOSTRADA_SCREENSHOT_WINDOW").is_some(),
            click: std::env::var("AUDIOSTRADA_SCREENSHOT_CLICK")
                .ok()
                .and_then(|c| {
                    let (x, y) = c.split_once(',')?;
                    Some(egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?))
                }),
            done: Arc::new(AtomicBool::new(false)),
        })
    }

    /// The click asked for, in the events of the next frame.
    fn input(&self) -> Vec<egui::Event> {
        let Some(pos) = self.click else {
            return Vec::new();
        };
        let at = self.at.saturating_sub(30);
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        match self.frames + 1 {
            f if f == at => vec![egui::Event::PointerMoved(pos), press(true), press(false)],
            f if f == at + 2 => vec![egui::Event::PointerGone],
            _ => Vec::new(),
        }
    }

    /// Returns true once the screenshot is saved and the window should close.
    fn tick(&mut self, ctx: &egui::Context) -> bool {
        self.frames += 1;
        if self.window {
            ctx.set_embed_viewports(true);
        }
        if self.frames == self.at {
            let (path, done) = (self.path.clone(), Arc::clone(&self.done));
            let area = self
                .window
                .then(|| {
                    ctx.memory(|m| {
                        let areas = m.areas();
                        let top = areas
                            .top_layer_id(egui::Order::Foreground)
                            .or_else(|| areas.top_layer_id(egui::Order::Middle))?;
                        m.area_rect(top.id)
                    })
                })
                .flatten()
                .map(|r| r * ctx.pixels_per_point());
            ctx.request_screenshot(move |image| {
                let [w, h] = image.size;
                let full =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32));
                let r = area.map_or(full, |a| a.round().intersect(full));
                let (x0, y0, x1, y1) = (
                    r.left() as usize,
                    r.top() as usize,
                    r.right() as usize,
                    r.bottom() as usize,
                );
                let mut ppm = format!("P6\n{} {}\n255\n", x1 - x0, y1 - y0).into_bytes();
                for y in y0..y1 {
                    let row = &image.pixels[y * w + x0..y * w + x1];
                    ppm.extend(row.iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                }
                if let Err(e) = std::fs::write(&path, ppm) {
                    tracing::error!("cannot write screenshot {}: {e}", path.display());
                }
                done.store(true, Ordering::Release);
            });
        }
        self.done.load(Ordering::Acquire)
    }
}

pub type AudioHook = Box<dyn FnMut(&AudioHost)>;
pub type RecentHook = Box<dyn FnMut(&[PathBuf])>;
pub type UiHook = Box<dyn FnMut(&UiPrefs)>;
/// Starts a plugin scan with extra folders; `true` rescans everything. It reports how far it
/// is in the `Progress` given.
pub type PluginScanHook = Box<
    dyn FnMut(
        Vec<PathBuf>,
        bool,
        std::sync::Arc<audiostrada_plugins::scan::Progress>,
    ) -> std::thread::JoinHandle<Database>,
>;

/// A plugin scan running in the background, and how far it is.
type PluginScan = (
    std::thread::JoinHandle<Database>,
    std::sync::Arc<audiostrada_plugins::scan::Progress>,
);

/// What a scan tells of the plugins it found that were not there before.
fn new_plugins_message(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [one] => trf!("New plugin: {name}", name = one),
        [_, _] | [_, _, _] => trf!("New plugins: {names}", names = names.join(", ")),
        [first, second, rest @ ..] => trf!(
            "{count} new plugins: {names} and {others} more",
            count = names.len(),
            names = format!("{first}, {second}"),
            others = rest.len()
        ),
    })
}

fn start_scan(hook: &mut PluginScanHook, dirs: Vec<PathBuf>, full: bool) -> PluginScan {
    let progress = std::sync::Arc::default();
    (hook(dirs, full, std::sync::Arc::clone(&progress)), progress)
}

/// Callbacks into the application, to persist preferences.
pub struct Hooks {
    pub audio_changed: AudioHook,
    pub recent_changed: RecentHook,
    pub ui_changed: UiHook,
    pub plugin_scan: PluginScanHook,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks").finish_non_exhaustive()
    }
}

/// What to do once a save, waiting for its file dialog, succeeded.
#[derive(Debug)]
enum AfterSave {
    Perform(Pending),
    Archive,
}

/// What to do once unsaved changes have been dealt with.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pending {
    New,
    /// A project file, and whether it opens in a new tab.
    Open(PathBuf, bool),
    CloseTab,
    Quit,
}

/// An autosave that can be restored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryOffer {
    pub autosave: PathBuf,
    /// Project file the autosave belongs to; `None` for an untitled project.
    pub project: Option<PathBuf>,
}

impl RecoveryOffer {
    /// Recovery available for `file`, or for an untitled project in `dirs`.
    pub fn find(file: Option<&Path>, dirs: &AppDirs) -> Option<Self> {
        match file {
            Some(file) => autosave::recovery_for(&ProjectPaths::new(file)).map(|autosave| Self {
                autosave,
                project: Some(file.to_path_buf()),
            }),
            None => dirs
                .recovery
                .as_deref()
                .and_then(|dir| autosave::untitled_recoveries(dir).into_iter().next())
                .map(|autosave| Self {
                    autosave,
                    project: None,
                }),
        }
    }
}

/// The panel views, drawn inside the dock tree.
struct Views {
    doc: Rc<RefCell<Document>>,
    browser: Browser,
    mixer: MixerView,
    /// The track strip panel: a mixer view of the selected track and the master.
    strip: MixerView,
    timeline: TimelineView,
    piano: piano_roll::PianoRoll,
    edit: EditSettings,
    extensions: Vec<Box<dyn extension::Extension>>,
}

impl Views {
    /// The piano roll the keyboard's commands go to: the one clicked last, in the note editor
    /// or in its panel.
    fn notes(&mut self) -> Option<&mut piano_roll::PianoRoll> {
        if self.timeline.note_piano().is_some() {
            return self.timeline.note_piano();
        }
        self.piano.focused.then_some(&mut self.piano)
    }

    /// True when a panel's menus asked the application for something.
    fn has_requests(&self) -> bool {
        !self.timeline.requests.is_empty()
            || !self.mixer.requests.is_empty()
            || !self.strip.requests.is_empty()
            || self.timeline.stem_request.is_some()
            || self.mixer.stem_request.is_some()
            || self.strip.stem_request.is_some()
            || self.timeline.clip_effects.is_some()
    }
}

impl PaneContent for Views {
    fn pane_ui(&mut self, ui: &mut egui::Ui, pane: Pane) {
        let _timed = frame_stats::scope(pane.stats_name());
        match pane {
            // The mixer scrolls its strips itself; in its own window, or tall enough, it shows
            // its lists.
            Pane::Mixer => {
                self.mixer.detached = ui.ctx().viewport_id() != egui::ViewportId::ROOT;
                self.mixer.show(ui);
            }
            Pane::Timeline => self.timeline.show(ui, &mut self.edit),
            Pane::Browser => self.browser.show(ui, &mut self.doc.borrow_mut()),
            Pane::Inspector => {
                inspector::show(ui, &mut self.doc.borrow_mut(), &self.timeline.selection)
            }
            Pane::Markers => markers::show(ui, &mut self.doc.borrow_mut()),
            Pane::PianoRoll => {
                let clip = self.timeline.midi_clip();
                self.piano.show(ui, &self.edit, clip.as_slice());
            }
            Pane::Rack => self.mixer.rack(ui),
            Pane::Strip => {
                self.strip.detached = ui.ctx().viewport_id() != egui::ViewportId::ROOT;
                self.strip.show(ui);
            }
        }
    }
}

pub struct AudioStradaApp {
    host: AudioHost,
    doc: Rc<RefCell<Document>>,
    dirs: AppDirs,
    /// Shared with the detached panels' windows, which draw on their own.
    views: Rc<RefCell<Views>>,
    /// What the detached windows ask of the application.
    inbox: Rc<RefCell<DetachedInbox>>,
    tree: egui_tiles::Tree<Pane>,
    prefs: UiPrefs,
    edit: EditSettings,
    palette: CommandPalette,
    export: export_window::ExportWindow,
    prepare: prepare_window::PrepareWindow,
    crashes: report::CrashOffer,
    feedback: report::Feedback,
    /// Panels shown in their own windows.
    detached: Vec<Pane>,
    /// Detached panels whose window was closed: showing them opens it again.
    hidden: Vec<Pane>,
    midi_inputs: Option<audiostrada_midi::devices::MidiInputs>,
    /// Where playback last started, to go back there on stop.
    play_start: u64,
    /// Repaint smoothly until then: something moved (playback, sound, armed tracks).
    lively_until: Instant,
    /// When the main window's last frame began.
    frame_started: Instant,
    /// The refresh period of the main window's screen, and when it was last asked.
    screen_frame: (Duration, Option<Instant>),
    /// The main or a panel's window moved, resized or (un)maximized: saved on exit.
    windows_changed: bool,
    /// Frames left before maximizing the main window again: asked while it is still hidden
    /// (as eframe creates it), X11 window managers ignore it.
    maximize_in: u8,
    /// How each detached panel's window opened, kept while it is open: a builder that
    /// changed would resize the window under the user's hand.
    pane_opened: HashMap<Pane, ui_prefs::WindowState>,
    /// Track selected last frame, to follow a new selection with the panels.
    last_selected: Option<audiostrada_core::TrackId>,
    /// Modifier keys held in the window with the keyboard focus, and that window.
    held_keys: (Option<egui::ViewportId>, egui::Modifiers),
    /// The window those keys were lent to with a wheel, to give them back once.
    lent_keys: Option<egui::ViewportId>,
    /// Messages of the document shown in a corner, with when they came.
    toasts: Vec<(String, Instant)>,
    midi_outputs: Option<audiostrada_midi::devices::MidiOutputs>,
    midi_routes: Vec<(String, audiostrada_midi::live::LiveMidi)>,
    /// MIDI ports present at the last check, to notice devices plugged in or out.
    midi_ports: (Instant, Vec<String>, Vec<String>),
    /// Last logged state of the sound cards and of the stream (rate, frames, dropouts).
    audio_state: (Instant, String, (u32, u32, u64)),
    preferences: PreferencesWindow,
    setup: setup_window::SetupWindow,
    /// The setup assistant opens at the first frame (the first start).
    setup_pending: bool,
    /// The track strip's column is narrowed to its strips once they are drawn.
    fit_strip: bool,
    audio_settings: AudioSettingsPanel,
    hooks: Hooks,
    plugin_scan: Option<PluginScan>,
    /// When the startup scan for new plugins starts: once the window is up, so that it does
    /// not slow the start down (the cached list serves meanwhile).
    scan_at: Option<std::time::Instant>,
    /// The scan running looks for plugins installed while AudioStrada runs: its progress shows
    /// only once it has files to scan.
    scan_quiet: bool,
    /// Since when no window of AudioStrada has the focus (another application in front).
    background_since: Option<std::time::Instant>,
    recent: Vec<PathBuf>,
    pending: Option<Pending>,
    recovery: Option<RecoveryOffer>,
    /// The project to recover opens in a new tab.
    recovery_tab: bool,
    /// Projects of the tabs in the background; `None` at the current tab, shown by `doc`.
    tabs: Vec<Option<tabs::Parked>>,
    current: usize,
    /// The tabs open at the start of quitting are noted, and those of the last exit reopened.
    tabs_noted: bool,
    tabs_restored: bool,
    error: Option<String>,
    title: String,
    quitting: bool,
    prefs_applied: bool,
    saved_layout: Option<String>,
    layout_checked: Instant,
    mac: bool,
    screenshot: Option<Screenshot>,
    video: Option<video_capture::Video>,
    /// The About window is open.
    about: bool,
    after_save: Option<AfterSave>,
    license: audiostrada_license::Status,
    license_window: license_window::LicenseWindow,
    updates: updates::Updates,
    update_window: update_window::UpdateWindow,
    updates_end: updates_end::UpdatesEnd,
    whats_new: whats_new::WhatsNew,
    /// The version noted at this start (What's new after an update).
    version_noted: bool,
    /// Tool calls from `audiostrada mcp --connect`, when started with `--control`.
    control: Option<control::Server>,
    /// The last tools assistants called: (tool, when).
    control_log: std::collections::VecDeque<(String, std::time::SystemTime)>,
    assistants_window: assistants_window::AssistantsWindow,
    /// The recording session, while tracks are armed.
    session: Option<recording::Session>,
}

impl std::fmt::Debug for AudioStradaApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioStradaApp")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl AudioStradaApp {
    pub fn new(
        host: AudioHost,
        doc: Rc<RefCell<Document>>,
        dirs: AppDirs,
        prefs: UiPrefs,
        recent: Vec<PathBuf>,
        recovery: Option<RecoveryOffer>,
        hooks: Hooks,
    ) -> Self {
        let mut prefs = prefs;
        if prefs.layout_version < layout::VERSION {
            prefs.layout = None;
            prefs.layout_version = layout::VERSION;
        }
        let mut tree = layout::load(prefs.layout.as_deref());
        let detached = prefs.detached.clone();
        for pane in &detached {
            layout::set_visible(&mut tree, *pane, false);
        }
        // Tests keep it at the start, as they expect.
        let delay = std::time::Duration::from_secs(if cfg!(test) { 0 } else { 3 });
        let scan_at = audiostrada_plugins::enabled().then(|| std::time::Instant::now() + delay);
        // AI assistants switched on in a previous session listen again.
        let control = if prefs.assistants {
            control::listen(prefs.assistants_port)
                .inspect_err(|e| tracing::warn!("AI assistants: {e}"))
                .ok()
        } else {
            None
        };
        Self {
            plugin_scan: None,
            scan_at,
            scan_quiet: false,
            background_since: None,
            host,
            views: Rc::new(RefCell::new(Views {
                doc: Rc::clone(&doc),
                browser: Browser::new(),
                mixer: {
                    let mut mixer = MixerView::new(Rc::clone(&doc));
                    mixer.compact = prefs.mixer_compact;
                    mixer.master_left = prefs.master_left;
                    mixer
                },
                strip: {
                    let mut strip = MixerView::new(Rc::clone(&doc));
                    strip.single = true;
                    strip
                },
                timeline: {
                    let mut timeline = TimelineView::new(Rc::clone(&doc));
                    timeline.header_width = prefs.header_width;
                    timeline.tool = prefs.timeline_tool;
                    timeline.wave_view = prefs.waveforms;
                    timeline.show_master = prefs.timeline_master;
                    timeline
                },
                piano: piano_roll::PianoRoll::new(Rc::clone(&doc)),
                edit: EditSettings::default(),
                extensions: Vec::new(),
            })),
            inbox: Rc::default(),
            doc,
            dirs,
            saved_layout: prefs.layout.clone(),
            tree,
            prefs,
            edit: EditSettings::default(),
            palette: CommandPalette::default(),
            export: export_window::ExportWindow::default(),
            prepare: prepare_window::PrepareWindow::default(),
            crashes: report::CrashOffer::default(),
            feedback: report::Feedback::default(),
            detached,
            hidden: Vec::new(),
            midi_inputs: None,
            play_start: 0,
            lively_until: Instant::now(),
            frame_started: Instant::now(),
            screen_frame: (SCREEN_FRAME, None),
            windows_changed: false,
            maximize_in: 0,
            pane_opened: HashMap::new(),
            last_selected: None,
            toasts: Vec::new(),
            midi_outputs: None,
            midi_routes: Vec::new(),
            midi_ports: (
                Instant::now(),
                audiostrada_midi::devices::input_names(),
                audiostrada_midi::devices::output_names(),
            ),
            audio_state: (Instant::now(), String::new(), (0, 0, 0)),
            preferences: PreferencesWindow::default(),
            setup: setup_window::SetupWindow::default(),
            setup_pending: false,
            fit_strip: false,
            audio_settings: AudioSettingsPanel::default(),
            hooks,
            recent,
            pending: None,
            recovery,
            recovery_tab: false,
            tabs: vec![None],
            current: 0,
            tabs_noted: false,
            tabs_restored: false,
            error: None,
            title: String::new(),
            quitting: false,
            prefs_applied: false,
            held_keys: (None, egui::Modifiers::NONE),
            lent_keys: None,
            layout_checked: Instant::now(),
            mac: cfg!(target_os = "macos"),
            screenshot: Screenshot::from_env(),
            video: video_capture::Video::from_env(),
            about: false,
            after_save: None,
            license: {
                let status = audiostrada_license::status(audiostrada_license::load());
                audiostrada_engine::evaluation::set_active(status.evaluation());
                status
            },
            license_window: license_window::LicenseWindow::default(),
            updates: updates::Updates::default(),
            update_window: update_window::UpdateWindow::default(),
            updates_end: updates_end::UpdatesEnd::default(),
            whats_new: whats_new::WhatsNew::default(),
            version_noted: false,
            control,
            control_log: Default::default(),
            assistants_window: Default::default(),
            session: None,
        }
    }

    fn remember(&mut self, file: &Path) {
        self.recent.retain(|p| p != file);
        self.recent.insert(0, file.to_path_buf());
        self.recent.truncate(MAX_RECENT);
        (self.hooks.recent_changed)(&self.recent);
    }

    /// Swaps in another document and restarts the stream on it.
    /// (Re)opens the enabled MIDI inputs, feeding the current document's engine.
    fn open_midi_inputs(&mut self) {
        self.midi_inputs = None;
        let doc = self.doc.borrow();
        let shared = std::sync::Arc::clone(doc.player().engine().shared());
        let disabled = self.prefs.midi_disabled.clone();
        let (inputs, errors) = audiostrada_midi::devices::MidiInputs::open(
            move |name| !disabled.iter().any(|d| d == name),
            &doc.player().live_midi(),
            move || shared.position(),
        );
        drop(doc);
        for e in errors {
            tracing::warn!("MIDI input: {e}");
        }
        self.preferences.set_midi_open(inputs.names());
        self.midi_inputs = Some(inputs);
    }

    /// Logs the sound cards' state and the stream's rate, periods and dropouts when they change,
    /// to tell afterwards what came before a device misbehaving.
    fn log_audio_state(&mut self) {
        if self.audio_state.0.elapsed() < MIDI_PORTS_INTERVAL {
            return;
        }
        let cards = audiostrada_io::diagnostics::sound_cards();
        let stream = self.host.stream().map_or((0, 0, 0), |s| {
            let status = s.status();
            (
                status.current_sample_rate(),
                status.current_buffer_size(),
                status.xruns(),
            )
        });
        let (_, old_cards, old_stream) = &self.audio_state;
        if cards != *old_cards {
            tracing::info!("sound cards: {cards}");
        }
        if stream != *old_stream {
            let (rate, frames, dropouts) = stream;
            tracing::info!(rate, frames, dropouts, "audio stream");
        }
        self.audio_state = (Instant::now(), cards, stream);
    }

    /// Reports audio and MIDI devices plugged in or out, reopening MIDI inputs and retrying
    /// MIDI outputs when they change.
    fn watch_devices(&mut self) {
        if let Some(changes) = self.host.poll_devices() {
            let mut doc = self.doc.borrow_mut();
            for name in changes.added {
                doc.notify(trf!("Audio device connected: {name}", name = name));
            }
            for name in changes.removed {
                doc.notify(trf!("Audio device disconnected: {name}", name = name));
            }
            if changes.restarted {
                doc.notify(tr("Audio restarted").into());
            }
        }
        self.log_audio_state();
        if self.midi_ports.0.elapsed() < MIDI_PORTS_INTERVAL {
            return;
        }
        let inputs = audiostrada_midi::devices::input_names();
        let outputs = audiostrada_midi::devices::output_names();
        let (_, old_inputs, old_outputs) = &self.midi_ports;
        let mut messages = Vec::new();
        for (now, before) in [(&inputs, old_inputs), (&outputs, old_outputs)] {
            messages.extend(
                now.iter()
                    .filter(|p| !before.contains(p))
                    .map(|p| trf!("MIDI device connected: {name}", name = p)),
            );
            messages.extend(
                before
                    .iter()
                    .filter(|p| !now.contains(p))
                    .map(|p| trf!("MIDI device disconnected: {name}", name = p)),
            );
        }
        let inputs_changed = inputs != *old_inputs;
        let outputs_changed = outputs != *old_outputs;
        self.midi_ports = (Instant::now(), inputs, outputs);
        if !messages.is_empty() {
            let mut doc = self.doc.borrow_mut();
            // Inputs and outputs of one device usually share a name.
            let mut seen = std::collections::HashSet::new();
            messages.retain(|m| seen.insert(m.clone()));
            for m in messages {
                doc.notify(m);
            }
        }
        if inputs_changed {
            self.open_midi_inputs();
        }
        if outputs_changed {
            self.midi_routes.clear();
        }
    }

    /// Playback stops once past the last clip, as a stop would (back where it started if the
    /// preferences say so); not while recording or looping. The effects ring out.
    fn stop_at_song_end(&mut self) {
        let mut doc = self.doc.borrow_mut();
        let end = doc.project().length();
        if end == 0
            || !doc.player().engine().playing()
            || doc.recording().is_some()
            || doc.project().looping().is_some()
            || doc.player().position() < end
        {
            return;
        }
        doc.player_mut().engine_mut().stop();
        if self.prefs.return_on_stop {
            doc.player_mut().locate(self.play_start);
        }
    }

    /// Points the MIDI output thread at the tracks playing external instruments.
    fn route_midi_outputs(&mut self) {
        let routes: Vec<(String, audiostrada_midi::live::LiveMidi)> = self
            .doc
            .borrow()
            .player()
            .midi_outputs()
            .into_iter()
            .map(|(_, port, out)| (port, out))
            .collect();
        let unchanged = routes.len() == self.midi_routes.len()
            && routes
                .iter()
                .zip(&self.midi_routes)
                .all(|(a, b)| a.0 == b.0 && a.1.same(&b.1));
        if unchanged {
            return;
        }
        let outputs = self
            .midi_outputs
            .get_or_insert_with(audiostrada_midi::devices::MidiOutputs::start);
        outputs.set_routes(
            routes
                .iter()
                .map(|(port, out)| (port.clone(), out.reader()))
                .collect(),
        );
        self.midi_routes = routes;
    }

    fn replace(&mut self, doc: Document) {
        let mut doc = doc;
        doc.set_plugins(self.doc.borrow().player().plugins().clone());
        let old = std::mem::replace(&mut *self.doc.borrow_mut(), doc);
        {
            let mut views = self.views.borrow_mut();
            views.mixer.reset();
            views.timeline.reset();
            views.piano.reset();
        }
        self.restart();
        // Once the stream has let go of its processor.
        drop(old);
    }

    /// Plays the current document, after it changed, on the stream kept open.
    fn restart(&mut self) {
        self.host.reattach();
        if self.prefs_applied {
            self.open_midi_inputs();
        }
        let auto = self.prefs.auto_monitoring;
        self.doc.borrow_mut().player_mut().set_auto_monitoring(auto);
        let file = self.doc.borrow().paths().map(|p| p.file.clone());
        if let Some(file) = file {
            self.remember(&file);
        }
    }

    /// Runs `pending`, asking first if the current project has unsaved changes.
    fn request(&mut self, ctx: &egui::Context, pending: Pending) {
        if self.doc.borrow().history().is_dirty() {
            self.pending = Some(pending);
        } else {
            self.perform(ctx, pending);
        }
    }

    fn perform(&mut self, ctx: &egui::Context, pending: Pending) {
        match pending {
            Pending::New => {
                self.doc.borrow_mut().discard_autosave();
                self.replace(Document::new(self.dirs.clone()));
            }
            Pending::Open(file, tab) => {
                if let Some(offer) = RecoveryOffer::find(Some(&file), &self.dirs) {
                    self.recovery = Some(offer);
                    self.recovery_tab = tab;
                    return;
                }
                match Document::open(&file, self.dirs.clone()) {
                    Ok(doc) => self.show(doc, tab),
                    Err(e) => {
                        self.error = Some(trf!(
                            "Cannot open {file}: {error}",
                            file = file.display(),
                            error = e
                        ))
                    }
                }
            }
            Pending::CloseTab => self.close_current_tab(),
            Pending::Quit => {
                // Each project with changes asks in its turn.
                if self.quit_next() {
                    self.request(ctx, Pending::Quit);
                    return;
                }
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Shows an opened document in a new tab or in place of the current one.
    fn show(&mut self, doc: Document, tab: bool) {
        if tab {
            self.add_tab(doc);
        } else {
            self.doc.borrow_mut().discard_autosave();
            self.replace(doc);
        }
    }

    /// Opens a project file, showing its tab when it is already open.
    fn open(&mut self, ctx: &egui::Context, file: PathBuf, tab: bool) {
        if let Some(i) = self.tab_of(&file) {
            self.switch_tab(i);
        } else if tab {
            self.perform(ctx, Pending::Open(file, true));
        } else {
            self.request(ctx, Pending::Open(file, false));
        }
    }

    /// Starts quitting, noting the open tabs first.
    fn quit(&mut self, ctx: &egui::Context) {
        if !self.tabs_noted {
            self.remember_tabs();
            self.tabs_noted = true;
        }
        self.request(ctx, Pending::Quit);
    }

    /// Saves, asking for a location if the project has none: then the save happens once the
    /// dialog is answered, and `None` is returned. Otherwise true on success.
    fn save(&mut self, ctx: &egui::Context, choose: bool) -> Option<bool> {
        if self.doc.borrow().paths().is_none() || choose {
            let name = self.doc.borrow().project().name.clone();
            dialogs::start(ctx, "save-project", move || dialogs::save_project(&name));
            return None;
        }
        let result = self.doc.borrow_mut().save();
        Some(self.saved(result))
    }

    fn saved(&mut self, result: Result<(), audiostrada_core::ProjectError>) -> bool {
        match result {
            Ok(()) => true,
            Err(e) => {
                self.error = Some(trf!("Cannot save: {error}", error = e));
                false
            }
        }
    }

    /// Saves, then does `then` if the save succeeded.
    fn save_then(&mut self, ctx: &egui::Context, then: AfterSave) {
        self.after_save = Some(then);
        if let Some(saved) = self.save(ctx, false) {
            self.finish_save(ctx, saved);
        }
    }

    fn finish_save(&mut self, ctx: &egui::Context, saved: bool) {
        match self.after_save.take() {
            Some(AfterSave::Perform(pending)) if saved => self.perform(ctx, pending),
            Some(AfterSave::Archive) if saved => self.run(ctx, Action::ArchiveProject),
            _ => self.tabs_noted = false,
        }
    }

    /// Acts on the file dialogs opened by commands, once they are answered.
    fn file_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(paths) = dialogs::answer::<ProjectPaths>(ctx, "save-project") {
            let saved = paths.is_some_and(|paths| {
                let file = paths.file.clone();
                let result = self.doc.borrow_mut().save_as(paths);
                let saved = self.saved(result);
                if saved {
                    self.remember(&file);
                }
                saved
            });
            self.finish_save(ctx, saved);
        }
        if let Some(Some(file)) = dialogs::answer(ctx, "open-project") {
            self.open(ctx, file, false);
        }
        if let Some(Some(file)) = dialogs::answer(ctx, "open-project-tab") {
            self.open(ctx, file, true);
        }
        if let Some(Some(mut target)) = dialogs::answer::<PathBuf>(ctx, "archive") {
            if !target.to_string_lossy().ends_with(".tar.gz") {
                target.set_extension("tar.gz");
            }
            let mut doc = self.doc.borrow_mut();
            if let Err(e) = doc.archive(target) {
                doc.notify(trf!("Cannot archive the project: {error}", error = e));
            }
        }
        if let Some(Some(files)) = dialogs::answer::<Vec<PathBuf>>(ctx, "import-audio") {
            // As in Reaper: onto the selected track at the playhead, else new tracks.
            let mut doc = self.doc.borrow_mut();
            let track = doc.focused_track().filter(|&t| {
                doc.project()
                    .track(t)
                    .is_some_and(|t| t.kind == audiostrada_core::TrackKind::Audio)
            });
            match track {
                Some(track) => {
                    let at = doc.player().position();
                    doc.import_at(&files, Some(track), at);
                }
                None => doc.import(&files),
            }
        }
        if let Some(Some(path)) = dialogs::answer::<PathBuf>(ctx, "import-midi") {
            // Onto the selected instrument track at the playhead, else new tracks.
            let mut doc = self.doc.borrow_mut();
            let (track, at) = (doc.focused_track(), doc.player().position());
            let result = doc.import_midi_at(&path, track, at);
            drop(doc);
            if let Err(e) = result {
                self.error = Some(trf!(
                    "Cannot import {file}: {error}",
                    file = path.display(),
                    error = e
                ));
            }
        }
        if let Some(Some(path)) = dialogs::answer::<PathBuf>(ctx, "export-dawproject") {
            self.doc.borrow_mut().export_dawproject(&path);
        }
        if let Some(Some(path)) = dialogs::answer::<PathBuf>(ctx, "export-midi") {
            let track = self.doc.borrow().focused_track();
            let result = self.doc.borrow().export_midi(&path, track);
            if let Err(e) = result {
                self.error = Some(trf!("Cannot export MIDI: {error}", error = e));
            }
        }
        if let Some(Some((track, path))) =
            dialogs::answer::<(audiostrada_core::TrackId, PathBuf)>(ctx, "export-track")
        {
            let settings = self.prefs.export.clone();
            let result = self.doc.borrow_mut().export_track(track, settings, &path);
            if let Err(e) = result {
                self.error = Some(trf!("Cannot export: {error}", error = e));
            }
        }
    }

    /// Notes this version, showing what is new when it replaced another one (never at the first
    /// start, where the setup assistant opens).
    fn note_version(&mut self) {
        self.version_noted = true;
        let current = whats_new::CURRENT;
        if self.prefs.seen_version.as_deref() == Some(current) {
            return;
        }
        if !self.setup.is_open() && !self.setup_pending {
            self.whats_new
                .after_update(self.prefs.seen_version.as_deref());
        }
        self.prefs.seen_version = Some(current.to_owned());
        self.ui_changed();
    }

    /// Whether the license covers `release`, for the update's button and window.
    fn coverage(&self, release: &updates::Release) -> &'static str {
        match self.license.license() {
            Some(license) if license.covers(&release.date) => tr("Included in your license"),
            Some(_) => tr("Released after your updates ended: renew to use it"),
            None => tr("Without a license, it runs in evaluation mode too"),
        }
    }

    /// Official builds ask once whether to look for new versions.
    fn ask_for_updates(&mut self, ctx: &egui::Context) {
        if !updates::offered() || self.prefs.check_updates.is_some() {
            return;
        }
        let mut answer = None;
        let mut open = true;
        dialog::Dialog::new("ask-updates", tr("New versions"))
            .detail(tr("Hear when a new version of AudioStrada is out"))
            .width(460.0)
            .modal()
            .show(ctx, &mut open, |ui, part| match part {
                dialog::Part::Body => {
                    ui.label(tr(
                        "AudioStrada can check once a day whether a new version is out. It only \
                         downloads a short version file from the web site: nothing about you or \
                         your projects is sent.",
                    ));
                    dialog::hint(ui, tr("You can change this later in Preferences, General."));
                }
                dialog::Part::Actions => {
                    dialog::buttons(ui, |ui| {
                        if dialog::primary(ui, tr("Check once a day"), true).clicked() {
                            answer = Some(true);
                        }
                        if dialog::secondary(ui, tr("Never")).clicked() {
                            answer = Some(false);
                        }
                    });
                }
            });
        // Closed without an answer: nothing is checked, until chosen in the preferences.
        if !open {
            answer = answer.or(Some(false));
        }
        if let Some(answer) = answer {
            self.prefs.check_updates = Some(answer);
            self.ui_changed();
        }
    }

    /// Offers to install the AppImage it runs from, once (the preferences can do it later).
    fn offer_install(&mut self, ctx: &egui::Context) {
        if self.prefs.appimage_asked
            || updates::offered() && self.prefs.check_updates.is_none()
            || appimage::state() != Some(appimage::State::Loose)
        {
            return;
        }
        let mut install = false;
        let mut answered = false;
        let mut open = true;
        dialog::Dialog::new("install-appimage", tr("Install AudioStrada"))
            .detail(tr("As a package would, for you only"))
            .width(460.0)
            .modal()
            .show(ctx, &mut open, |ui, part| match part {
                dialog::Part::Body => {
                    ui.label(tr(
                        "AudioStrada runs from the AppImage file you downloaded. Installed, it \
                         goes in your programs and in the applications menu, opens .strada files, \
                         and its updates replace it.",
                    ));
                    dialog::hint(ui, tr("You can do it later in Preferences, General."));
                }
                dialog::Part::Actions => {
                    dialog::buttons(ui, |ui| {
                        install = dialog::primary(ui, tr("Install"), true).clicked();
                        answered = dialog::secondary(ui, tr("Not now")).clicked();
                    });
                }
            });
        if !(install || answered || !open) {
            return;
        }
        self.prefs.appimage_asked = true;
        self.ui_changed();
        if install && let Some(appimage) = appimage::running() {
            match appimage::install(&appimage) {
                Ok(_) => self.doc.borrow_mut().notify(
                    tr("AudioStrada is installed: start it from the applications menu").into(),
                ),
                Err(e) => self.error = Some(trf!("Cannot install AudioStrada: {error}", error = e)),
            }
        }
    }

    fn ui_changed(&mut self) {
        let layout = layout::save(&self.tree);
        self.prefs.layout = layout.clone();
        self.saved_layout = layout;
        self.prefs_applied = false;
        (self.hooks.ui_changed)(&self.prefs);
    }

    /// Opens the control channel on `127.0.0.1:port` for `audiostrada mcp --connect`.
    /// A smaller audio buffer and the low latency mode, for what is played to be heard at once.
    fn reduce_latency(&mut self) {
        let recording = self.doc.borrow().recording().is_some();
        let mut config = self.host.config().clone();
        if config.buffer_size > recording::SMALL_BUFFER
            && self.host.stream().is_some()
            && !recording
        {
            config.buffer_size = recording::SMALL_BUFFER;
            self.host.apply(config);
            (self.hooks.audio_changed)(&self.host);
        }
        let mut doc = self.doc.borrow_mut();
        doc.player_mut().set_low_latency(true);
        doc.notify(trf!(
            "Audio buffer of {frames} samples, low latency mode on",
            frames = self.host.config().buffer_size
        ));
    }

    /// The session's health while tracks are armed, measured once a second.
    fn session_health(&mut self) -> Option<recording::Health> {
        let armed = {
            let doc = self.doc.borrow();
            doc.recording().is_some() || doc.project().tracks.iter().any(|t| t.armed)
        };
        if !armed {
            self.session = None;
            return None;
        }
        let xruns = self.host.status().map_or(0, |s| s.xruns());
        let saved = self.session.get_or_insert(recording::Session {
            xruns,
            health: None,
        });
        if let Some((at, health)) = saved.health
            && at.elapsed() < Duration::from_secs(1)
        {
            return Some(health);
        }
        let doc = self.doc.borrow();
        let buffer_ms = self
            .host
            .stream()
            .map_or(0.0, |s| s.info().buffer_latency_ms() as f32);
        let dropouts = self
            .host
            .status()
            .map_or(0, |s| s.xruns().saturating_sub(saved.xruns));
        let dir = doc
            .paths()
            .map(|p| p.audio_dir())
            .or_else(|| self.dirs.recordings.clone());
        let health = recording::Health::measure(
            &doc,
            buffer_ms,
            self.prefs.record_offset,
            dropouts,
            dir.as_deref(),
        );
        saved.health = Some((Instant::now(), health));
        Some(health)
    }

    /// Adds a module, before `run`.
    pub fn add_extension(&mut self, extension: Box<dyn extension::Extension>) {
        self.views.borrow_mut().extensions.push(extension);
    }

    /// Applies a change made in the audio settings (preferences or setup assistant).
    fn apply_audio_change(&mut self, change: SettingsChange) {
        match change {
            SettingsChange::None => {}
            SettingsChange::Backend(kind) => {
                self.host.select_backend(kind);
                (self.hooks.audio_changed)(&self.host);
            }
            SettingsChange::Config(config) => {
                self.host.apply(config);
                (self.hooks.audio_changed)(&self.host);
            }
            SettingsChange::JackCommand(command) => {
                self.host.set_jack_command(&command);
                let jack = Some(audiostrada_io::BackendKind::Jack);
                if self.host.chosen() == jack && self.host.kind() != jack {
                    self.host.select_backend(audiostrada_io::BackendKind::Jack);
                }
                (self.hooks.audio_changed)(&self.host);
            }
        }
    }

    /// Opens the setup assistant once the window is up: the first start.
    pub fn open_setup(&mut self) {
        self.setup_pending = true;
    }

    /// The layout chosen in the setup assistant, in place of the current one.
    fn arrange(
        &mut self,
        arrangement: setup_window::Arrangement,
        window: Option<ui_prefs::WindowState>,
    ) {
        for pane in self.detached.clone() {
            self.reattach(pane);
        }
        let start = match arrangement {
            setup_window::Arrangement::One(start) => start,
            setup_window::Arrangement::TwoScreens => layout::Start::Classic,
        };
        self.tree = layout::start_tree(start);
        self.fit_strip = start == layout::Start::Strip;
        if arrangement == setup_window::Arrangement::TwoScreens {
            if let Some(state) = window {
                self.prefs.pane_windows.retain(|(p, _)| *p != Pane::Mixer);
                self.prefs.pane_windows.push((Pane::Mixer, state));
            }
            self.detach(Pane::Mixer);
        }
        self.ui_changed();
    }

    pub fn listen(&mut self, port: u16) -> Result<(), String> {
        if self.control.as_ref().is_some_and(|c| c.port == port) {
            return Ok(());
        }
        self.control = None;
        self.control = Some(control::listen(port)?);
        Ok(())
    }

    /// The `show` tool: tracks and clips selected, the timeline zoomed on a stretch or on them.
    fn show_for_agent(&mut self, args: &serde_json::Value) -> Result<serde_json::Value, String> {
        let doc = self.doc.borrow();
        let rate = doc.project().sample_rate;
        let mut tracks = Vec::new();
        for v in args
            .get("tracks")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
        {
            tracks.push(control::track_id(&doc, Some(v))?);
        }
        let clips: Vec<audiostrada_core::ClipId> = args
            .get("clips")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_u64())
            .map(audiostrada_core::ClipId)
            .filter(|id| audiostrada_core::edit::clip(doc.project(), *id).is_some())
            .collect();
        let start = control::seconds_to_samples(args.get("start"), rate);
        let end = control::seconds_to_samples(args.get("end"), rate);
        drop(doc);
        let mut doc = self.doc.borrow_mut();
        if !tracks.is_empty() {
            doc.set_track_selection(tracks.clone());
        }
        let mut views = self.views.borrow_mut();
        let timeline = &mut views.timeline;
        timeline.selection = clips;
        timeline.range = match (start, end) {
            (Some(a), Some(b)) if b > a => Some(timeline::Range {
                start: a,
                end: b,
                tracks,
            }),
            _ => None,
        };
        timeline.zoom_back = None;
        timeline.zoom_to_selection(&doc);
        Ok(serde_json::json!("shown"))
    }

    /// Closes the control channel: assistants can no longer reach this window.
    pub fn stop_listening(&mut self) {
        self.control = None;
    }

    /// Answers the tool calls of the control channel, here on the UI thread.
    fn answer_control(&mut self, ctx: &egui::Context) {
        let Some(server) = &self.control else {
            return;
        };
        let requests: Vec<control::Request> = server.requests.try_iter().collect();
        for request in requests {
            self.control_log
                .push_front((request.tool.clone(), std::time::SystemTime::now()));
            self.control_log.truncate(8);
            let answer = match request.tool.as_str() {
                "list_actions" => Ok(control::actions()),
                "show" => self.show_for_agent(&request.args),
                "run_action" => {
                    let name = request
                        .args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    match Action::ALL.iter().find(|a| {
                        a.name().eq_ignore_ascii_case(name.trim_end_matches('…'))
                            || a.name().eq_ignore_ascii_case(name)
                    }) {
                        Some(&action) => {
                            self.run(ctx, action);
                            Ok(serde_json::json!("ok"))
                        }
                        None => Err(format!("no action {name} (see list_actions)")),
                    }
                }
                tool => control::call_tool(&mut self.doc.borrow_mut(), true, tool, &request.args),
            };
            let _ = request.reply.send(answer);
        }
    }

    /// Runs a user command, whatever triggered it (menu, shortcut, palette, button).
    fn run(&mut self, ctx: &egui::Context, action: Action) {
        // Something on the system clipboard, so that Ctrl+V reaches the application.
        if matches!(action, Action::Copy | Action::Cut) {
            ctx.copy_text(tr("AudioStrada clips").to_owned());
        }
        match action {
            Action::NewProject => self.request(ctx, Pending::New),
            Action::OpenProject => dialogs::start(ctx, "open-project", dialogs::pick_project),
            Action::NewProjectTab => self.add_tab(Document::new(self.dirs.clone())),
            Action::OpenProjectInTab => {
                dialogs::start(ctx, "open-project-tab", dialogs::pick_project);
            }
            Action::CloseTab => self.close_tab(ctx, self.current),
            Action::NextTab => self.cycle_tab(1),
            Action::PreviousTab => self.cycle_tab(-1),
            Action::Save => {
                self.save(ctx, false);
            }
            Action::SaveAs => {
                self.save(ctx, true);
            }
            Action::ProjectVersions => versions_window::open(ctx),
            Action::CollectMedia => {
                let mut doc = self.doc.borrow_mut();
                let message = match doc.collect_media() {
                    Ok(0) => tr("Everything the project uses is already in its folder").to_owned(),
                    Ok(n) => trf!("{count} file(s) copied into the project folder", count = n),
                    Err(e) => trf!("Cannot collect the media: {error}", error = e),
                };
                doc.notify(message);
            }
            Action::ArchiveProject => {
                // A project never saved is saved first: the archive is made from its folder.
                if self.doc.borrow().paths().is_none() {
                    self.save_then(ctx, AfterSave::Archive);
                    return;
                }
                let name = self.doc.borrow().title().trim_end_matches(" *").to_owned();
                dialogs::start(ctx, "archive", move || dialogs::save_archive(&name));
            }
            Action::ImportAudio => dialogs::start(ctx, "import-audio", dialogs::pick_audio_files),
            Action::Export => self.export.open(),
            Action::ImportMidi => dialogs::start(ctx, "import-midi", dialogs::pick_midi_file),
            Action::ExportMidi => {
                let name = self.doc.borrow().project().name.clone();
                dialogs::start(ctx, "export-midi", move || dialogs::save_midi_file(&name));
            }
            Action::ImportDawProject => {
                dialogs::start(ctx, "open-project", dialogs::pick_other_project);
            }
            Action::ExportDawProject => {
                let name = self.doc.borrow().project().name.clone();
                dialogs::start(ctx, "export-dawproject", move || {
                    dialogs::save_dawproject(&name)
                });
            }
            Action::Quit => self.quit(ctx),
            Action::Undo => {
                self.doc.borrow_mut().history_mut().undo();
            }
            Action::Redo => {
                self.doc.borrow_mut().history_mut().redo();
            }
            Action::PlayPause => {
                let mut doc = self.doc.borrow_mut();
                if doc.player().engine().playing() {
                    doc.player_mut().engine_mut().stop();
                    if self.prefs.return_on_stop && doc.recording().is_none() {
                        doc.player_mut().locate(self.play_start);
                    }
                } else {
                    self.play_start = doc.player().position();
                    doc.player_mut().engine_mut().play();
                }
            }
            Action::Stop => {
                let mut doc = self.doc.borrow_mut();
                // Effects ring out after a stop; stopping again silences them.
                if doc.player().engine().playing() {
                    doc.player_mut().engine_mut().stop();
                } else {
                    doc.player_mut().engine_mut().flush();
                }
                doc.player_mut().locate(0);
            }
            Action::Panic => {
                self.doc.borrow_mut().player_mut().panic();
                let mut views = self.views.borrow_mut();
                views.piano.release_preview();
                views.timeline.note_piano_any().release_preview();
            }
            Action::GoToStart => {
                self.doc.borrow_mut().player_mut().locate(0);
                self.views.borrow_mut().timeline.reveal = true;
            }
            Action::GoToEnd => {
                let mut doc = self.doc.borrow_mut();
                let end = doc.project().length();
                doc.player_mut().locate(end);
                self.views.borrow_mut().timeline.reveal = true;
            }
            Action::ToggleMetronome => {
                self.doc
                    .borrow_mut()
                    .set_metronome(|m| m.enabled = !m.enabled);
            }
            Action::MetronomeSettings => crate::metronome_window::open(ctx),
            Action::ListenToReference => reference_window::toggle(ctx, &mut self.doc.borrow_mut()),
            Action::LowLatency => {
                let mut doc = self.doc.borrow_mut();
                let on = !doc.player().low_latency();
                doc.player_mut().set_low_latency(on);
                doc.notify(if on {
                    tr(
                        "Low latency mode: effects adding more than 1 ms on the master and on \
                        the folders of the tracks being played are bypassed",
                    )
                    .into()
                } else {
                    tr("Low latency mode off").into()
                });
            }
            Action::ReferenceTrack => reference_window::open(ctx),
            Action::ToggleLoop => {
                // On over the loop kept, else the selection, else the whole project.
                let selection = self
                    .views
                    .borrow()
                    .timeline
                    .range
                    .as_ref()
                    .map(|r| (r.start, r.end));
                let mut doc = self.doc.borrow_mut();
                let project = doc.project();
                let on = project.looping().is_none();
                let range = project
                    .loop_range
                    .or(selection)
                    .unwrap_or((0, project.length().max(1)));
                doc.history_mut()
                    .edit(if on { tr("Loop on") } else { tr("Loop off") }, |p| {
                        p.loop_range = Some(range);
                        p.loop_off = !on;
                    });
            }
            Action::Manual => {
                let page = if i18n::is_french() {
                    "fr/manual/"
                } else {
                    "manual/"
                };
                ctx.open_url(egui::OpenUrl::new_tab(audiostrada_license::link(page)));
            }
            Action::WhatsNew => self.whats_new.open(),
            Action::CheckUpdates => self.check_updates(),
            Action::KeyboardShortcuts => self.preferences.open_keyboard(),
            Action::About => self.about = true,
            Action::License => self.license_window.open(),
            Action::ReportIssue => self.feedback.open(),
            Action::Assistants => self.assistants_window.open(),
            Action::Setup => self.setup.open(ctx),
            Action::AddVca => mixer::add_vca(&mut self.doc.borrow_mut()),
            Action::AddBus => mixer::add_bus(&mut self.doc.borrow_mut()),
            Action::CleanUpTracks | Action::BringOutTracks | Action::PrepareTracks => {
                let mode = match action {
                    Action::CleanUpTracks => prepare_window::Mode::Clean,
                    Action::BringOutTracks => prepare_window::Mode::BringOut,
                    _ => prepare_window::Mode::Both,
                };
                let mut tracks = self.doc.borrow().selected_tracks().to_vec();
                // Nothing selected: the whole song.
                if tracks.is_empty() {
                    tracks = prepare_window::every_track(&self.doc.borrow());
                }
                prepare_window::request(ctx, &tracks, mode);
            }
            Action::ToggleExpressMix => self.prepare.switch(&mut self.doc.borrow_mut()),
            Action::RemovePreparation => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                doc.history_mut().edit(tr("Remove the Express Mix"), |p| {
                    for t in tracks {
                        audiostrada_core::prepare::unprepare(p, t);
                    }
                    audiostrada_core::prepare::tidy_space(p);
                });
            }
            Action::RouteToNewBus => {
                let mut doc = self.doc.borrow_mut();
                let project = doc.project();
                let tracks: Vec<audiostrada_core::TrackId> = doc
                    .selected_tracks()
                    .iter()
                    .copied()
                    .filter(|&t| project.track(t).is_some_and(|t| t.kind.carries_audio()))
                    .collect();
                if tracks.is_empty() {
                    doc.notify(tr("Select the tracks to route to a new bus").into());
                } else if let Err(e) = mixer::route_to_new_bus(&mut doc, &tracks) {
                    doc.notify(e);
                }
            }
            Action::GroupTracks => mixer::group_selection(&mut self.doc.borrow_mut()),
            Action::ToggleGroups => {
                let mut doc = self.doc.borrow_mut();
                let off = !doc.project().groups_off;
                doc.history_mut().modify_unrecorded(|p| p.groups_off = off);
                doc.notify(if off {
                    tr("Groups off: every track behaves on its own").into()
                } else {
                    tr("Groups on").into()
                });
            }
            Action::DuplicateTracks => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                let mut copies = Vec::new();
                doc.history_mut().edit(tr("Duplicate track"), |p| {
                    for &t in &tracks {
                        copies.extend(audiostrada_core::edit::duplicate_track(p, t));
                    }
                });
                if !copies.is_empty() {
                    doc.set_track_selection(copies);
                }
            }
            Action::DeleteTracks => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                if !tracks.is_empty() {
                    doc.history_mut().edit(tr("Delete track"), |p| {
                        for &t in &tracks {
                            p.remove_track(t);
                        }
                        p.prune_sources();
                    });
                }
            }
            Action::SelectPreviousTrack | Action::SelectNextTrack => {
                let mut doc = self.doc.borrow_mut();
                let order: Vec<audiostrada_core::TrackId> =
                    audiostrada_core::routing::visible_tracks(doc.project())
                        .into_iter()
                        .map(|(i, _)| doc.project().tracks[i].id)
                        .collect();
                let current = doc
                    .focused_track()
                    .and_then(|f| order.iter().position(|&t| t == f));
                let next = match (current, action == Action::SelectNextTrack) {
                    (Some(i), true) => (i + 1).min(order.len().saturating_sub(1)),
                    (Some(i), false) => i.saturating_sub(1),
                    (None, _) => 0,
                };
                if let Some(&t) = order.get(next) {
                    doc.select_track(t, document::SelectMode::Only);
                }
            }
            Action::MuteTracks | Action::SoloTracks | Action::ArmTracks => {
                let mut doc = self.doc.borrow_mut();
                let tracks = doc.selected_tracks().to_vec();
                let Some(&first) = tracks.first() else {
                    return;
                };
                let Some(track) = doc.project().track(first) else {
                    return;
                };
                let (link, on, label) = match action {
                    Action::MuteTracks => (
                        audiostrada_core::groups::Link::Mute,
                        !track.mute,
                        tr("Mute"),
                    ),
                    Action::SoloTracks => (
                        audiostrada_core::groups::Link::Solo,
                        !track.solo,
                        tr("Solo"),
                    ),
                    _ => (audiostrada_core::groups::Link::Arm, !track.armed, "Arm"),
                };
                let apply = |p: &mut audiostrada_core::Project| {
                    for &t in &tracks {
                        audiostrada_core::groups::set_switch(p, t, link, on);
                    }
                };
                // Arming is not an edit of the song, as with the R buttons.
                if link == audiostrada_core::groups::Link::Arm {
                    doc.history_mut().modify_unrecorded(apply);
                } else {
                    doc.history_mut().edit(label, apply);
                }
            }
            Action::MoveTrackUp | Action::MoveTrackDown => {
                let focused = self.doc.borrow().focused_track();
                if let Some(track) = focused {
                    let up = action == Action::MoveTrackUp;
                    self.doc
                        .borrow_mut()
                        .history_mut()
                        .edit(tr("Move track"), |p| {
                            audiostrada_core::routing::move_track(p, track, up)
                        });
                }
            }
            Action::AddInstrumentTrack | Action::AddDrumTrack => {
                let mut doc = self.doc.borrow_mut();
                let n = doc.project().tracks.len() + 1;
                // The drum machine comes in at once; an instrument track opens the browser on
                // the instruments, to pick one (the built-in synth or a plugin).
                let drums = action == Action::AddDrumTrack;
                let (label, name) = if drums {
                    (tr("Add drum machine track"), trf!("Drums {n}", n = n))
                } else {
                    (tr("Add instrument track"), trf!("Instrument {n}", n = n))
                };
                let mut created = None;
                let at = add_tracks::below_selection(&doc);
                doc.history_mut().edit(label, |p| {
                    let t = p.add_track(&name);
                    if drums {
                        audiostrada_core::routing::add_insert(
                            p,
                            audiostrada_core::routing::Channel::Track(t),
                            "drums",
                            Default::default(),
                        );
                    }
                    add_tracks::place(p, &[t], at);
                    created = Some(t);
                });
                if let Some(t) = created {
                    doc.select_track(t, document::SelectMode::Only);
                    if !drums {
                        drop(doc);
                        self.views.borrow_mut().mixer.choose_instrument(t, false);
                    }
                }
            }
            Action::NewMidiClip => {
                self.views.borrow_mut().timeline.new_midi_clip(None);
            }
            Action::Quantize => {
                let mut views = self.views.borrow_mut();
                let views = &mut *views;
                // The note editor's notes while it is open, else the panel's.
                let piano = if views.timeline.note_editor_open() {
                    views.timeline.note_piano_any()
                } else {
                    &mut views.piano
                };
                piano.quantize(&self.edit);
            }
            Action::AddTrack | Action::AddStereoTrack => {
                let mut doc = self.doc.borrow_mut();
                let at = add_tracks::below_selection(&doc);
                add_tracks::add_one(&mut doc, action == Action::AddStereoTrack, at);
            }
            Action::AddTracks => {
                let at = add_tracks::below_selection(&self.doc.borrow());
                add_tracks::open(ctx, at);
            }
            Action::ModeSlip => self.edit.mode = EditMode::Slip,
            Action::ModeShuffle => self.edit.mode = EditMode::Shuffle,
            Action::ModeGrid => self.edit.mode = EditMode::Grid,
            Action::ToggleSnap => self.edit.snap = !self.edit.snap,
            Action::GridFiner => self.edit.grid = self.edit.grid.finer(),
            Action::GridCoarser => self.edit.grid = self.edit.grid.coarser(),
            Action::ShowTimeline
            | Action::ShowMixer
            | Action::ShowBrowser
            | Action::ShowInspector
            | Action::ShowMarkers
            | Action::ShowPianoRoll
            | Action::ShowRack
            | Action::ShowStrip => {
                if let Some(pane) = Pane::from_action(action) {
                    if self.detached.contains(&pane) {
                        // Opens or brings its window forward; Detach docks it back.
                        self.hidden.retain(|p| *p != pane);
                        let window = pane_window(pane);
                        ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Focus);
                    } else {
                        layout::toggle(&mut self.tree, pane);
                        self.fit_strip |=
                            pane == Pane::Strip && layout::is_visible(&self.tree, pane);
                        self.ui_changed();
                    }
                }
            }
            Action::RevealRack => self.reveal(ctx, Pane::Rack),
            Action::TransportAtBottom => {
                self.prefs.transport_bottom = !self.prefs.transport_bottom;
                self.ui_changed();
            }
            Action::LargeTransport => {
                self.prefs.transport_large = !self.prefs.transport_large;
                self.ui_changed();
            }
            Action::FollowPlayhead => {
                self.prefs.follow_playhead = !self.prefs.follow_playhead;
                set_follow_playhead(ctx, self.prefs.follow_playhead);
                self.ui_changed();
            }
            Action::MasterTrack => {
                let shown = {
                    let mut views = self.views.borrow_mut();
                    views.timeline.show_master = !views.timeline.show_master;
                    views.timeline.show_master
                };
                self.prefs.timeline_master = shown;
                self.ui_changed();
            }
            Action::MasterOnLeft => {
                let left = {
                    let mut views = self.views.borrow_mut();
                    views.mixer.master_left = !views.mixer.master_left;
                    views.mixer.master_left
                };
                self.prefs.master_left = left;
                self.ui_changed();
            }
            Action::CompactMixer => {
                let compact = {
                    let mut views = self.views.borrow_mut();
                    views.mixer.compact = !views.mixer.compact;
                    views.mixer.compact
                };
                self.prefs.mixer_compact = compact;
                self.ui_changed();
            }
            Action::DetachMixer | Action::DetachPianoRoll => {
                let pane = if action == Action::DetachMixer {
                    Pane::Mixer
                } else {
                    Pane::PianoRoll
                };
                if self.detached.contains(&pane) {
                    self.reattach(pane);
                } else {
                    self.detach(pane);
                }
            }
            Action::ReduceLatency => self.reduce_latency(),
            Action::LayoutClassic | Action::LayoutStrip | Action::LayoutUncluttered => {
                let start = match action {
                    Action::LayoutStrip => layout::Start::Strip,
                    Action::LayoutUncluttered => layout::Start::Focus,
                    _ => layout::Start::Classic,
                };
                self.arrange(setup_window::Arrangement::One(start), None);
            }
            Action::LayoutTwoScreens => {
                let window = setup_window::mixer_window(&screens::monitors(ctx), ctx);
                self.arrange(setup_window::Arrangement::TwoScreens, window);
            }
            Action::ToggleFullscreen => {
                // Follows the main window; detached panels (mixer, piano roll) go with it, each
                // on its own screen.
                let on = !fullscreen(ctx);
                let windows = std::iter::once(egui::ViewportId::ROOT)
                    .chain(self.shown_detached().into_iter().map(pane_window));
                for window in windows {
                    ctx.send_viewport_cmd_to(window, screens::fullscreen(ctx, window, on));
                }
            }
            Action::CommandPalette => self.palette.open(),
            Action::Preferences => self.preferences.open(),
            Action::Record => {
                let inputs = self.host.stream().map_or(0, |s| s.info().inputs as usize);
                let mut doc = self.doc.borrow_mut();
                if doc.recording().is_some() {
                    doc.stop_recording();
                } else if let Err(e) = doc.start_recording(inputs, self.prefs.record_offset) {
                    self.error = Some(e);
                }
            }
            Action::TogglePunch => {
                let mut doc = self.doc.borrow_mut();
                let project = doc.project();
                let range = match (project.punch_range, project.loop_range) {
                    (Some(_), _) => None,
                    (None, Some(range)) => Some(range),
                    (None, None) => {
                        let (tempo, rate) = (&project.tempo, project.sample_rate);
                        let from = doc.player().position();
                        let beat = tempo.sample_to_beat(from, rate);
                        let bars = 4.0 * tempo.signature_at_beat(beat).beats_per_bar();
                        Some((from, tempo.beat_to_sample(beat + bars, rate)))
                    }
                };
                let label = if range.is_some() {
                    tr("Punch on")
                } else {
                    tr("Punch off")
                };
                doc.history_mut().edit(label, |p| p.punch_range = range);
            }
            Action::Delete
                if self
                    .views
                    .borrow_mut()
                    .notes()
                    .is_some_and(|p| p.delete_selected()) => {}
            Action::SelectAll if self.views.borrow_mut().notes().is_some() => {
                if let Some(p) = self.views.borrow_mut().notes() {
                    p.select_all();
                }
            }
            Action::Copy if self.views.borrow_mut().notes().is_some_and(|p| p.copy()) => {}
            Action::Cut if self.views.borrow_mut().notes().is_some_and(|p| p.cut()) => {}
            Action::Paste if self.views.borrow_mut().notes().is_some() => {
                let at = self.doc.borrow().player().position();
                if let Some(p) = self.views.borrow_mut().notes() {
                    p.paste(&self.edit, at);
                }
            }
            Action::Duplicate
                if self
                    .views
                    .borrow_mut()
                    .notes()
                    .is_some_and(|p| p.duplicate()) => {}
            Action::NudgeLeft | Action::NudgeRight
                if self
                    .views
                    .borrow_mut()
                    .notes()
                    .is_some_and(|p| p.nudge(&self.edit, action == Action::NudgeRight)) => {}
            Action::SelectAll
            | Action::Deselect
            | Action::Copy
            | Action::Cut
            | Action::Paste
            | Action::Delete
            | Action::Split
            | Action::Duplicate
            | Action::NudgeLeft
            | Action::NudgeRight
            | Action::LoopSelection
            | Action::AddMarker
            | Action::NextMarker
            | Action::PreviousMarker
            | Action::ZoomIn
            | Action::ZoomOut
            | Action::ZoomToFit
            | Action::ZoomToSelection
            | Action::Fades
            | Action::NextTransient
            | Action::PreviousTransient
            | Action::ToolSmart
            | Action::ToolRange
            | Action::ToolSplit
            | Action::ToolErase
            | Action::ToolMute
            | Action::AutomationEditor
            | Action::NoteEditor
            | Action::AudioEditor
            | Action::TallerTracks
            | Action::ShorterTracks
            | Action::Heal
            | Action::Consolidate
            | Action::StripSilence
            | Action::ProcessClips
            | Action::CropToSelection
            | Action::RangeFromClips
            | Action::RangeFromLoop
            | Action::RangeAllTracks
            | Action::RemoveSection
            | Action::ClearSection
            | Action::WaveformZoomIn
            | Action::WaveformZoomOut
            | Action::WaveformZoomReset
            | Action::NewPlaylist
            | Action::NextPlaylist => {
                self.views.borrow_mut().timeline.run(action, &self.edit);
            }
        }
    }

    /// Actions bound to the keys pressed this frame.
    fn pressed_actions(&self, ctx: &egui::Context) -> Vec<Action> {
        if self.palette.is_open() || self.preferences.capturing_keys() {
            return Vec::new();
        }
        self.views.borrow_mut().timeline.take_editor_keys(ctx);
        pressed_actions(ctx, &self.prefs.keymap)
    }

    /// Plugins installed while AudioStrada runs: when it comes back to the front after ten
    /// seconds or more behind another application (an installer, say), or when the effect
    /// browser opens, the plugin folders are listed again in the background, and what is new
    /// is scanned there, quietly. Files still being written wait for the next time.
    fn look_for_new_plugins(&mut self, ctx: &egui::Context) {
        let active = ctx.input(|i| i.raw.viewports.values().any(|v| v.focused == Some(true)));
        let came_back = match (active, self.background_since) {
            (false, None) => {
                self.background_since = Some(std::time::Instant::now());
                false
            }
            (true, Some(since)) => {
                self.background_since = None;
                since.elapsed() >= std::time::Duration::from_secs(10)
            }
            _ => false,
        };
        let opened = effect_browser::take_opened();
        // Tests set their own plugin list, which a scan would replace.
        if cfg!(test)
            || !(came_back || opened)
            || self.plugin_scan.is_some()
            || self.scan_at.is_some()
            || !audiostrada_plugins::enabled()
        {
            return;
        }
        self.scan_quiet = true;
        self.plugin_scan = Some(start_scan(
            &mut self.hooks.plugin_scan,
            self.prefs.plugin_dirs.clone(),
            false,
        ));
    }

    /// Help › Check for updates: the official builds ask the web site now; the others say
    /// where their new versions come from.
    fn check_updates(&mut self) {
        if updates::offered() {
            self.updates.check_now();
            return;
        }
        let message = if updates::install() == updates::Install::Store {
            tr("Your store keeps AudioStrada up to date")
        } else {
            tr("Only the official builds of AudioStrada look for updates")
        };
        self.doc.borrow_mut().notify(message.to_owned());
    }

    /// What a check asked for found: the update window for a newer version, else a message.
    fn tell_update_check(&mut self, checked: Option<updates::Checked>) {
        let message = match checked {
            None => return,
            Some(updates::Checked::Newer) => {
                self.update_window.open();
                return;
            }
            Some(updates::Checked::UpToDate) => trf!(
                "AudioStrada {version} is up to date",
                version = env!("CARGO_PKG_VERSION")
            ),
            Some(updates::Checked::Failed) => {
                tr("Could not check for updates: audiostrada.com cannot be reached").to_owned()
            }
        };
        self.doc.borrow_mut().notify(message);
    }

    /// Asks where to write one track and exports it with the last export settings.
    fn export_track(&mut self, ctx: &egui::Context, track: audiostrada_core::TrackId) {
        let name = {
            let doc = self.doc.borrow();
            let project = doc.project();
            let track = project.track(track).map_or("Track", |t| t.name.as_str());
            format!("{} - {track}", project.name)
        };
        let extension = self.prefs.export.format.extension();
        dialogs::start(ctx, "export-track", move || {
            dialogs::save_audio_file(&name, extension).map(|path| (track, path))
        });
    }

    /// Moves a panel into its own window, e.g. the console on a second screen.
    fn detach(&mut self, pane: Pane) {
        self.hidden.retain(|p| *p != pane);
        if !self.detached.contains(&pane) {
            layout::set_visible(&mut self.tree, pane, false);
            self.detached.push(pane);
            self.prefs.detached = self.detached.clone();
            self.ui_changed();
        }
    }

    /// Puts a detached panel back in the main window.
    /// Selects a clip a window asked for and shows it in the piano roll.
    fn reveal_clip(&mut self, ctx: &egui::Context) {
        let Some(id) = self.doc.borrow_mut().take_revealed_clip() else {
            return;
        };
        self.views.borrow_mut().timeline.selection = vec![id];
        // The note editor, when open, shows it in place of the panel.
        if !self.views.borrow().timeline.note_editor_open() {
            self.reveal(ctx, Pane::PianoRoll);
        }
    }

    /// With the mixer in its own window, a newly selected track brings its panel forward among
    /// the docked tabs: the rack for an audio track, the piano roll for an instrument.
    fn follow_selection(&mut self) {
        let selected = self.doc.borrow().selected_tracks().last().copied();
        if selected == self.last_selected {
            return;
        }
        self.last_selected = selected;
        let Some(track) = selected else {
            return;
        };
        if !self.detached.contains(&Pane::Mixer) {
            return;
        }
        let doc = self.doc.borrow();
        let Some(kind) = doc.project().track(track).map(|t| t.kind) else {
            return;
        };
        if kind != audiostrada_core::TrackKind::Audio {
            return;
        }
        let pane = if doc.is_instrument_track(track) {
            Pane::PianoRoll
        } else {
            Pane::Rack
        };
        drop(doc);
        if !self.detached.contains(&pane) && layout::is_visible(&self.tree, pane) {
            layout::activate(&mut self.tree, pane);
        }
    }

    /// Shows a panel and brings it forward, docked or in its window.
    fn reveal(&mut self, ctx: &egui::Context, pane: Pane) {
        if self.detached.contains(&pane) {
            self.hidden.retain(|p| *p != pane);
            let window = pane_window(pane);
            ctx.send_viewport_cmd_to(window, egui::ViewportCommand::Focus);
        } else {
            if !layout::is_visible(&self.tree, pane) {
                layout::toggle(&mut self.tree, pane);
            }
            layout::activate(&mut self.tree, pane);
            self.ui_changed();
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    fn reattach(&mut self, pane: Pane) {
        self.hidden.retain(|p| *p != pane);
        if self.detached.contains(&pane) {
            self.detached.retain(|p| *p != pane);
            layout::set_visible(&mut self.tree, pane, true);
            layout::activate(&mut self.tree, pane);
            self.pane_opened.remove(&pane);
            self.prefs.detached = self.detached.clone();
            self.ui_changed();
        }
    }

    /// A detached panel's window closed: the mixer and the piano roll, which View can dock
    /// back, stay detached and hidden; the other panels dock back.
    fn close_window(&mut self, pane: Pane) {
        if matches!(pane, Pane::Mixer | Pane::PianoRoll) {
            if self.detached.contains(&pane) && !self.hidden.contains(&pane) {
                self.hidden.push(pane);
                self.pane_opened.remove(&pane);
            }
        } else {
            self.reattach(pane);
        }
    }

    /// The detached panels whose window is open.
    fn shown_detached(&self) -> Vec<Pane> {
        let shown = self.detached.iter().filter(|p| !self.hidden.contains(p));
        shown.copied().collect()
    }

    /// What the document has to say, in the bottom right corner of the main window for a few
    /// seconds whatever panels are shown, and an archive being written or a plugin scan while
    /// it runs.
    fn toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let (new, archiving) = {
            let mut doc = self.doc.borrow_mut();
            (doc.take_messages(), doc.archiving())
        };
        self.toasts.extend(new.into_iter().map(|m| (m, now)));
        self.toasts
            .retain(|(_, at)| now.duration_since(*at) < Duration::from_secs(8));
        // Only files not scanned before: a start with nothing new shows nothing.
        let scan = self
            .plugin_scan
            .as_ref()
            .map(|s| &*s.1)
            .filter(|p| p.counts().is_some_and(|(done, total)| done < total))
            .map(effect_browser::scan_status);
        if self.toasts.is_empty() && !archiving && scan.is_none() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = theme::current_for(ctx);
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                // A dot of the accent (red for errors), fading out in its last second.
                let toast = |ui: &mut egui::Ui,
                             color: egui::Color32,
                             fade: f32,
                             add: &mut dyn FnMut(&mut egui::Ui)| {
                    ui.scope(|ui| {
                        ui.multiply_opacity(fade);
                        egui::Frame::popup(ui.style())
                            .stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.5)))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let (dot, _) = ui.allocate_exact_size(
                                        egui::vec2(8.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(dot.center(), 3.5, color);
                                    add(ui);
                                });
                            });
                    });
                };
                if archiving {
                    toast(ui, p.accent, 1.0, &mut |ui| {
                        ui.spinner();
                        ui.label(tr("Archiving the project…"));
                    });
                }
                if let Some(scan) = &scan {
                    toast(ui, p.accent, 1.0, &mut |ui| {
                        ui.spinner();
                        ui.label(scan);
                    });
                }
                for (message, at) in &self.toasts {
                    let error = i18n::is_error(message);
                    let color = if error { settings::ERROR } else { p.accent };
                    let left = 8.0 - now.duration_since(*at).as_secs_f32();
                    toast(ui, color, left.clamp(0.0, 1.0), &mut |ui| {
                        ui.colored_label(if error { settings::ERROR } else { p.text }, message);
                    });
                }
            });
    }

    /// How soon to repaint: smoothly while something moves (playback, recording, sound
    /// reaching the master, armed tracks, and a moment after for the meters to fall), slowly
    /// at rest. Input repaints at once either way.
    fn refresh(&mut self) -> Duration {
        let now = Instant::now();
        {
            let doc = self.doc.borrow();
            let player = doc.player();
            let master = player.master_meter();
            // What the meters show: a steady hiss under their floor redraws nothing.
            let floor = 10f32.powf(audiostrada_editors::widgets::METER_FLOOR / 20.0);
            let sounding = (0..master.channels()).any(|c| master.rms(c) > floor);
            // An armed instrument plays through its output, which `sounding` follows; an armed
            // audio track shows its input.
            let listening = doc
                .project()
                .tracks
                .iter()
                .any(|t| t.armed && !doc.is_instrument_track(t.id));
            if player.engine().playing() || doc.recording().is_some() || sounding || listening {
                self.lively_until = now + Duration::from_millis(1500);
            }
        }
        // Screenshots count frames: they run at full rate.
        let refresh = if now < self.lively_until || self.screenshot.is_some() {
            REFRESH
        } else if self.doc.borrow().player().plugin_windows_open() {
            // Shortcuts typed in a plugin's window come through the main loop.
            PLUGIN_REFRESH
        } else {
            IDLE_REFRESH
        };
        self.inbox.borrow_mut().refresh = refresh;
        refresh
    }

    /// Opens the detached panels in their own windows. They draw independently of the main
    /// window (so they keep working when it is covered) and leave their requests in the inbox.
    fn detached_windows(&mut self, ctx: &egui::Context) {
        INBOX.with(|i| {
            i.borrow_mut().get_or_insert_with(|| Rc::clone(&self.inbox));
        });
        {
            let mut inbox = self.inbox.borrow_mut();
            inbox.blocked = self.palette.is_open() || self.preferences.capturing_keys();
            inbox.keymap.clone_from(&self.prefs.keymap);
        }
        // Plugin windows opened from now on hand the transport's shortcuts back.
        let keys = self.prefs.keymap.transport_keys();
        if keys != audiostrada_plugins::window::grabbed_keys() {
            audiostrada_plugins::window::set_grabbed_keys(keys);
        }
        let saved: Vec<(Pane, ui_prefs::WindowState)> =
            std::mem::take(&mut self.inbox.borrow_mut().windows);
        for (pane, state) in saved {
            match self.prefs.pane_windows.iter_mut().find(|(p, _)| *p == pane) {
                Some((_, s)) if *s == state => continue,
                Some((_, s)) => *s = state,
                None => self.prefs.pane_windows.push((pane, state)),
            }
            self.windows_changed = true;
        }
        self.dock_minimized_panels(ctx);
        for pane in self.shown_detached() {
            let opened = *self.pane_opened.entry(pane).or_insert_with(|| {
                self.prefs
                    .pane_windows
                    .iter()
                    .find(|(p, _)| *p == pane)
                    .map(|(_, s)| *s)
                    .unwrap_or(ui_prefs::WindowState {
                        size: match pane {
                            Pane::Mixer => [1100.0, 560.0],
                            Pane::PianoRoll => [1000.0, 520.0],
                            Pane::Rack => [1000.0, 300.0],
                            _ => [420.0, 600.0],
                        },
                        position: None,
                        maximized: false,
                    })
            });
            let builder = floating_builder(
                ctx,
                pane_window(pane),
                Floating::Panel,
                opened.apply_zoomed(
                    egui::ViewportBuilder::default()
                        .with_title(pane_window_title(pane))
                        .with_min_inner_size([240.0, 160.0]),
                    ctx.zoom_factor(),
                ),
            );
            let shared = MainThread((Rc::clone(&self.views), Rc::clone(&self.inbox)));
            ctx.show_viewport_deferred(pane_window(pane), builder, move |ui, _class| {
                pace_input_frame(ui.ctx());
                let (views, inbox) = shared.get();
                let ctx = ui.ctx().clone();
                let mut asked = false;
                // Shortcuts first, so the panel's widgets do not take their keys.
                {
                    let mut inbox = inbox.borrow_mut();
                    if !inbox.blocked {
                        let keys = pressed_actions(&ctx, &inbox.keymap);
                        asked |= !keys.is_empty();
                        inbox.actions.extend(keys);
                    }
                }
                egui::CentralPanel::default().show(ui, |ui| {
                    if let Ok(mut views) = views.try_borrow_mut() {
                        views.pane_ui(ui, pane);
                        if pane == Pane::Mixer {
                            views.mixer.windows(&ctx);
                        }
                        if pane == Pane::Strip {
                            views.strip.windows(&ctx);
                        }
                        asked |= views.has_requests();
                        if let Ok(mut doc) = views.doc.try_borrow_mut() {
                            mixer::save_chain_dialog(&ctx, &mut doc);
                            add_tracks::dialog(&ctx, &mut doc);
                        }
                    }
                });
                let mut inbox = inbox.borrow_mut();
                let previous = inbox
                    .windows
                    .iter()
                    .find(|(p, _)| *p == pane)
                    .map(|(_, s)| *s);
                // Minimized, its place is not kept (see `dock_minimized_panels`).
                let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
                if !minimized
                    && let Some(state) =
                        ui_prefs::WindowState::read(&ctx, previous.or(Some(opened)))
                {
                    inbox.windows.retain(|(p, _)| *p != pane);
                    inbox.windows.push((pane, state));
                }
                if ctx.input(|i| i.viewport().close_requested()) {
                    inbox.hide.push(pane);
                    asked = true;
                }
                // The main window's logic runs the requests, even while it is hidden.
                if asked {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
                // Meters and playheads move on their own: nothing else repaints this window.
                if matches!(pane, Pane::Mixer | Pane::PianoRoll | Pane::Rack) {
                    ctx.request_repaint_after(match inbox.refresh {
                        Duration::ZERO => REFRESH,
                        refresh => refresh,
                    });
                }
            });
        }
    }

    /// A detached panel minimized goes back into the main window. Its
    /// own window no longer runs once minimized (eframe draws nothing it would not show): the
    /// main window looks, at each of its passes. Hidden with the main window minimized, a
    /// panel stays. Windows and macOS also ask the system (see `keep_windows_above`): egui
    /// may not have seen the minimize there.
    fn dock_minimized_panels(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            return;
        }
        let minimized: Vec<Pane> = self
            .shown_detached()
            .into_iter()
            .filter(|&p| {
                ctx.input(|i| {
                    i.raw
                        .viewports
                        .get(&pane_window(p))
                        .is_some_and(|v| v.minimized == Some(true))
                })
            })
            .collect();
        self.inbox.borrow_mut().closed.extend(minimized);
    }

    /// Runs what the panels asked for: menu commands, exports, detached windows' shortcuts.
    fn run_requests(&mut self, ctx: &egui::Context) {
        let typed = self.doc.borrow_mut().player_mut().take_plugin_keys();
        if !self.palette.is_open() && !self.preferences.capturing_keys() {
            let mut inbox = self.inbox.borrow_mut();
            for (sym, mods) in typed {
                inbox
                    .actions
                    .extend(self.prefs.keymap.action_for_keysym(sym, mods));
            }
        }
        let (mut actions, closed, hide) = {
            let mut inbox = self.inbox.borrow_mut();
            (
                std::mem::take(&mut inbox.actions),
                std::mem::take(&mut inbox.closed),
                std::mem::take(&mut inbox.hide),
            )
        };
        for pane in closed {
            self.reattach(pane);
        }
        for pane in hide {
            self.close_window(pane);
        }
        let resized = {
            let mut views = self.views.borrow_mut();
            std::mem::take(&mut views.timeline.header_resized)
                .then_some(views.timeline.header_width)
        };
        if let Some(width) = resized {
            self.prefs.header_width = width;
            (self.hooks.ui_changed)(&self.prefs);
        }
        let (tool, waves) = {
            let views = self.views.borrow();
            (views.timeline.tool, views.timeline.wave_view)
        };
        if tool != self.prefs.timeline_tool || waves != self.prefs.waveforms {
            self.prefs.timeline_tool = tool;
            self.prefs.waveforms = waves;
            (self.hooks.ui_changed)(&self.prefs);
        }
        let stem = {
            let mut views = self.views.borrow_mut();
            if let Some((clip, add)) = views.timeline.clip_effects.take() {
                let doc = Rc::clone(&views.doc);
                if let Ok(mut doc) = doc.try_borrow_mut() {
                    views.mixer.show_clip_effects(&mut doc, clip, add);
                }
            }
            actions.append(&mut views.timeline.requests);
            actions.append(&mut views.mixer.requests);
            actions.append(&mut views.strip.requests);
            views
                .timeline
                .stem_request
                .take()
                .or(views.mixer.stem_request.take())
                .or(views.strip.stem_request.take())
        };
        if let Some(track) = stem {
            self.export_track(ctx, track);
        }
        for action in actions {
            self.run(ctx, action);
        }
    }
}

/// Values used only on the main thread. eframe calls the deferred viewports' callbacks on
/// the event loop thread, where the application lives, so sharing them there is sound.
pub(crate) struct MainThread<T>(pub(crate) T);

impl<T> MainThread<T> {
    /// A method rather than the field, so closures capture the whole wrapper.
    pub(crate) fn get(&self) -> &T {
        &self.0
    }
}

// SAFETY: see above; native eframe never runs viewport callbacks on another thread.
unsafe impl<T> Send for MainThread<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for MainThread<T> {}

/// Requests left by the detached windows for the main window's logic.
#[derive(Debug, Default)]
struct DetachedInbox {
    actions: Vec<Action>,
    /// Panels to dock back (minimized).
    closed: Vec<Pane>,
    /// Panels whose window was closed.
    hide: Vec<Pane>,
    blocked: bool,
    keymap: Keymap,
    /// Repaint rate the main window chose (zero before it did).
    refresh: Duration,
    /// How the detached windows are, as they report it.
    windows: Vec<(Pane, ui_prefs::WindowState)>,
}

thread_local! {
    /// The inbox, for the effect windows the panels open.
    static INBOX: RefCell<Option<Rc<RefCell<DetachedInbox>>>> = const { RefCell::new(None) };
}

/// A menu button's shortcut at its right. egui draws it weak, gray on the selection's blue
/// when the button is selected: it then takes the selection's text color.
fn menu_shortcut<'a>(
    ui: &egui::Ui,
    button: egui::Button<'a>,
    label: String,
    selected: bool,
) -> egui::Button<'a> {
    if selected {
        let color = ui.visuals().selection.stroke.color;
        button.right_text(egui::RichText::new(label).color(color))
    } else {
        button.shortcut_text(label)
    }
}

/// The keys of `action` in the current keymap, for tooltips.
pub(crate) fn shortcut_labels(action: Action) -> Vec<String> {
    INBOX
        .with(|i| {
            let inbox = i.borrow().clone()?;
            let inbox = inbox.try_borrow().ok()?;
            let mac = cfg!(target_os = "macos");
            Some(
                inbox
                    .keymap
                    .shortcuts_for(action)
                    .map(|s| s.label(mac))
                    .collect(),
            )
        })
        .unwrap_or_default()
}

/// Whether the timeline and the note editors page along with the playhead while playing.
pub(crate) fn follows_playhead(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(egui::Id::unique("follow-playhead")))
        .unwrap_or(true)
}

pub(crate) fn set_follow_playhead(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("follow-playhead"), on));
}

/// Runs `action` in the main window at its next frame, from a button of another window.
pub(crate) fn send_action(ctx: &egui::Context, action: Action) {
    let Some(inbox) = INBOX.with(|i| i.borrow().clone()) else {
        return;
    };
    if let Ok(mut inbox) = inbox.try_borrow_mut() {
        inbox.actions.push(action);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// Shortcuts typed in an effect window, run as in the main window.
pub(crate) fn window_shortcuts(ctx: &egui::Context) {
    let Some(inbox) = INBOX.with(|i| i.borrow().clone()) else {
        return;
    };
    let Ok(mut inbox) = inbox.try_borrow_mut() else {
        return;
    };
    if inbox.blocked {
        return;
    }
    take_piano_keys(ctx);
    let keys = pressed_actions(ctx, &inbox.keymap);
    if !keys.is_empty() {
        inbox.actions.extend(keys);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// While a synth editor plays from the computer keyboard, its letters go to it instead of the
/// shortcuts.
/// The window of a panel detached from the main one.
fn pane_window(pane: Pane) -> egui::ViewportId {
    egui::ViewportId::from_hash_of(("audiostrada-pane", pane))
}

/// The title of a detached panel's window, which also finds it among the system's windows.
fn pane_window_title(pane: Pane) -> String {
    format!("{} — AudioStrada", pane.title())
}

/// Whether the main window is in full screen, whichever window asks.
fn fullscreen(ctx: &egui::Context) -> bool {
    ctx.input_for(egui::ViewportId::ROOT, |i| {
        i.viewport().fullscreen.unwrap_or(false)
    })
}

fn take_piano_keys(ctx: &egui::Context) {
    let viewport = ctx.viewport_id();
    let claimed = ctx.data(|d| d.get_temp::<bool>(synth_editor::claim_id(viewport)));
    if claimed != Some(true) || ctx.text_edit_focused() {
        return;
    }
    let taken = ctx.input_mut(|i| {
        let mut taken = Vec::new();
        i.events.retain(|e| match e {
            Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                modifiers,
            } if !modifiers.any() => {
                let key = physical_key.unwrap_or(*key);
                if synth_editor::computer_key(key).is_none() {
                    return true;
                }
                if !repeat {
                    taken.push((key, *pressed));
                }
                false
            }
            _ => true,
        });
        taken
    });
    if !taken.is_empty() {
        ctx.data_mut(|d| d.insert_temp(synth_editor::keys_id(viewport), taken));
    }
}

/// Actions bound to the keys pressed this frame in the viewport of `ctx`. Space is consumed
/// when it runs a command, so a focused button does not also take it as a click.
fn pressed_actions(ctx: &egui::Context, keymap: &Keymap) -> Vec<Action> {
    // Only typing in a text field holds plain keys back; a clicked button keeps focus too.
    let typing = ctx.text_edit_focused();
    let mut actions = pressed_keys(ctx, keymap, typing);
    // In another window, closing the tab closes that window, as its close button does.
    if ctx.viewport_id() != egui::ViewportId::ROOT && actions.contains(&Action::CloseTab) {
        actions.retain(|a| *a != Action::CloseTab);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    actions
}

fn pressed_keys(ctx: &egui::Context, keymap: &Keymap, typing: bool) -> Vec<Action> {
    ctx.input_mut(|i| {
        let mut actions = Vec::new();
        i.events.retain(|e| {
            // The system turns Ctrl+C, X and V into clipboard events: outside text fields they
            // are the bound edits.
            let clipboard = match e {
                Event::Copy => Some(egui::Key::C),
                Event::Cut => Some(egui::Key::X),
                Event::Paste(_) | Event::PasteImage(_) => Some(egui::Key::V),
                _ => None,
            };
            if let Some(key) = clipboard {
                if typing {
                    return true;
                }
                if let Some(action) = keymap.action_for(key, egui::Modifiers::COMMAND) {
                    actions.push(action);
                }
                return false;
            }
            let Event::Key {
                key,
                pressed,
                repeat,
                modifiers,
                ..
            } = e
            else {
                return true;
            };
            let Some(action) = keymap.action_for(*key, *modifiers) else {
                return true;
            };
            let repeatable = matches!(
                action,
                Action::NudgeLeft
                    | Action::NudgeRight
                    | Action::ZoomIn
                    | Action::ZoomOut
                    | Action::Undo
                    | Action::Redo
            );
            // While typing in a text field, only shortcuts with Ctrl/Cmd apply.
            if *pressed && (!*repeat || repeatable) && (!typing || modifiers.command) {
                actions.push(action);
            }
            typing || *key != egui::Key::Space
        });
        actions
    })
}

impl AudioStradaApp {
    fn menu_bar(&mut self, ui: &mut egui::Ui) -> Vec<Action> {
        let mut chosen = Vec::new();
        let keymap = self.prefs.keymap.clone();
        let mac = self.mac;
        let (undo, redo) = {
            let doc = self.doc.borrow();
            let h = doc.history();
            (
                h.undo_label().map(str::to_owned),
                h.redo_label().map(str::to_owned),
            )
        };
        let item = |ui: &mut egui::Ui,
                    chosen: &mut Vec<Action>,
                    action: Action,
                    text: Option<String>,
                    enabled: bool| {
            let mut button = egui::Button::new(text.unwrap_or_else(|| action.label().to_owned()));
            if let Some(label) = keymap.label(action, mac) {
                button = button.shortcut_text(label);
            }
            if ui.add_enabled(enabled, button).clicked() {
                chosen.push(action);
                ui.close();
            }
        };
        // A toggle in a menu, under its command's name or `text` inside a submenu named for it.
        let toggle = |ui: &mut egui::Ui,
                      chosen: &mut Vec<Action>,
                      action: Action,
                      on: bool,
                      text: Option<&str>| {
            let mut button = egui::Button::new(text.unwrap_or(action.label())).selected(on);
            if let Some(label) = keymap.label(action, mac) {
                button = menu_shortcut(ui, button, label, on);
            }
            if ui.add(button).clicked() {
                chosen.push(action);
                ui.close();
            }
        };
        let check = |ui: &mut egui::Ui, chosen: &mut Vec<Action>, action: Action, on: bool| {
            let mut button = egui::Button::new(action.label()).selected(on);
            if let Some(label) = keymap.label(action, mac) {
                button = menu_shortcut(ui, button, label, on);
            }
            if ui.add(button).clicked() {
                chosen.push(action);
                ui.close();
            }
        };
        let mut open_recent = None;
        let mut open_audio = false;
        // Roomier than egui's menu bar, so the hovered title stands in a pill.
        let roomy = |style: &mut egui::Style| {
            egui::containers::menu::menu_style(style);
            style.spacing.button_padding = egui::vec2(9.0, 4.0);
            style.spacing.item_spacing.x = 2.0;
        };
        egui::MenuBar::new().style(roomy).ui(ui, |ui| {
            ui.menu_button(tr("File"), |ui| {
                item(ui, &mut chosen, Action::NewProject, None, true);
                item(ui, &mut chosen, Action::OpenProject, None, true);
                ui.menu_button(tr("Open recent"), |ui| {
                    if self.recent.is_empty() {
                        ui.weak(tr("No recent projects"));
                    }
                    for file in &self.recent {
                        if ui.button(file.display().to_string()).clicked() {
                            open_recent = Some(file.clone());
                            ui.close();
                        }
                    }
                });
                ui.menu_button(tr("Tabs"), |ui| {
                    for action in [
                        Action::NewProjectTab,
                        Action::OpenProjectInTab,
                        Action::NextTab,
                        Action::PreviousTab,
                        Action::CloseTab,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::Save, None, true);
                item(ui, &mut chosen, Action::SaveAs, None, true);
                item(ui, &mut chosen, Action::ProjectVersions, None, true);
                ui.separator();
                ui.menu_button(tr("Import"), |ui| {
                    item(ui, &mut chosen, Action::ImportAudio, None, true);
                    item(ui, &mut chosen, Action::ImportMidi, None, true);
                    item(ui, &mut chosen, Action::ImportDawProject, None, true);
                });
                ui.menu_button(tr("Export"), |ui| {
                    item(ui, &mut chosen, Action::Export, None, true);
                    item(ui, &mut chosen, Action::ExportMidi, None, true);
                    item(ui, &mut chosen, Action::ExportDawProject, None, true);
                });
                ui.menu_button(tr("Project files"), |ui| {
                    item(ui, &mut chosen, Action::CollectMedia, None, true);
                    item(ui, &mut chosen, Action::ArchiveProject, None, true);
                });
                ui.separator();
                item(ui, &mut chosen, Action::Quit, None, true);
            });
            ui.menu_button(tr("Edit"), |ui| {
                let text = undo.as_ref().map(|l| trf!("Undo {action}", action = l));
                item(ui, &mut chosen, Action::Undo, text, undo.is_some());
                let text = redo.as_ref().map(|l| trf!("Redo {action}", action = l));
                item(ui, &mut chosen, Action::Redo, text, redo.is_some());
                ui.separator();
                for action in [
                    Action::Cut,
                    Action::Copy,
                    Action::Paste,
                    Action::Duplicate,
                    Action::Delete,
                ] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.separator();
                item(ui, &mut chosen, Action::SelectAll, None, true);
                item(ui, &mut chosen, Action::Deselect, None, true);
                ui.menu_button(tr("Selection"), |ui| {
                    for action in [
                        Action::RangeFromClips,
                        Action::RangeFromLoop,
                        Action::RangeAllTracks,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::Split, None, true);
                ui.menu_button(tr("Nudge"), |ui| {
                    item(ui, &mut chosen, Action::NudgeLeft, None, true);
                    item(ui, &mut chosen, Action::NudgeRight, None, true);
                });
                ui.menu_button(tr("Whole project"), |ui| {
                    for action in [
                        Action::CropToSelection,
                        Action::RemoveSection,
                        Action::ClearSection,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                ui.menu_button(tr("Tools"), |ui| {
                    let tool = self.views.borrow().timeline.tool;
                    for t in crate::timeline::Tool::ALL {
                        check(ui, &mut chosen, t.action(), tool == t);
                    }
                });
                ui.menu_button(tr("Edit mode and grid"), |ui| {
                    for (action, mode) in [
                        (Action::ModeSlip, EditMode::Slip),
                        (Action::ModeShuffle, EditMode::Shuffle),
                        (Action::ModeGrid, EditMode::Grid),
                    ] {
                        check(ui, &mut chosen, action, self.edit.mode == mode);
                    }
                    ui.separator();
                    check(ui, &mut chosen, Action::ToggleSnap, self.edit.snap);
                    item(ui, &mut chosen, Action::GridFiner, None, true);
                    item(ui, &mut chosen, Action::GridCoarser, None, true);
                });
                ui.separator();
                item(ui, &mut chosen, Action::Preferences, None, true);
            });
            ui.menu_button(tr("Clip"), |ui| {
                item(ui, &mut chosen, Action::NewMidiClip, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::Fades, None, true);
                for action in [Action::Heal, Action::Consolidate, Action::StripSilence] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.separator();
                item(ui, &mut chosen, Action::ProcessClips, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::Quantize, None, true);
            });
            ui.menu_button(tr("Track"), |ui| {
                ui.menu_button(tr("Add"), |ui| {
                    for action in [
                        Action::AddTrack,
                        Action::AddStereoTrack,
                        Action::AddInstrumentTrack,
                        Action::AddDrumTrack,
                        Action::AddBus,
                        Action::AddVca,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                    ui.separator();
                    item(ui, &mut chosen, Action::AddTracks, None, true);
                });
                ui.separator();
                ui.label(egui::RichText::new(tr("Selected tracks")).small().weak());
                for action in [
                    Action::DuplicateTracks,
                    Action::DeleteTracks,
                    Action::RouteToNewBus,
                    Action::GroupTracks,
                ] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.menu_button(tr("Express Mix"), |ui| {
                    for action in [
                        Action::CleanUpTracks,
                        Action::BringOutTracks,
                        Action::PrepareTracks,
                        Action::RemovePreparation,
                        Action::ToggleExpressMix,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                for action in [Action::MuteTracks, Action::SoloTracks, Action::ArmTracks] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.menu_button(tr("Move and select"), |ui| {
                    for action in [
                        Action::MoveTrackUp,
                        Action::MoveTrackDown,
                        Action::SelectPreviousTrack,
                        Action::SelectNextTrack,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.menu_button(tr("Playlists"), |ui| {
                    for action in [Action::NewPlaylist, Action::NextPlaylist] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::ToggleGroups, None, true);
            });
            ui.menu_button(tr("Transport"), |ui| {
                for action in [
                    Action::PlayPause,
                    Action::Stop,
                    Action::Panic,
                    Action::Record,
                    Action::GoToStart,
                    Action::GoToEnd,
                ] {
                    item(ui, &mut chosen, action, None, true);
                }
                ui.separator();
                ui.menu_button(tr("Loop and punch"), |ui| {
                    item(ui, &mut chosen, Action::ToggleLoop, None, true);
                    item(ui, &mut chosen, Action::LoopSelection, None, true);
                    ui.separator();
                    item(ui, &mut chosen, Action::TogglePunch, None, true);
                });
                ui.menu_button(tr("Markers"), |ui| {
                    for action in [
                        Action::AddMarker,
                        Action::PreviousMarker,
                        Action::NextMarker,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.menu_button(tr("Transients"), |ui| {
                    item(ui, &mut chosen, Action::PreviousTransient, None, true);
                    item(ui, &mut chosen, Action::NextTransient, None, true);
                });
                ui.menu_button(tr("Metronome"), |ui| {
                    item(ui, &mut chosen, Action::ToggleMetronome, None, true);
                    item(ui, &mut chosen, Action::MetronomeSettings, None, true);
                });
                ui.menu_button(tr("Reference track"), |ui| {
                    item(ui, &mut chosen, Action::ListenToReference, None, true);
                    item(ui, &mut chosen, Action::ReferenceTrack, None, true);
                });
                ui.separator();
                let low = self.doc.borrow().player().low_latency();
                check(ui, &mut chosen, Action::LowLatency, low);
            });
            ui.menu_button(tr("View"), |ui| {
                ui.menu_button(tr("Panels"), |ui| {
                    for pane in Pane::ALL {
                        let action = match pane {
                            Pane::Timeline => Action::ShowTimeline,
                            Pane::Mixer => Action::ShowMixer,
                            Pane::Browser => Action::ShowBrowser,
                            Pane::Inspector => Action::ShowInspector,
                            Pane::Markers => Action::ShowMarkers,
                            Pane::PianoRoll => Action::ShowPianoRoll,
                            Pane::Rack => Action::ShowRack,
                            Pane::Strip => Action::ShowStrip,
                        };
                        check(
                            ui,
                            &mut chosen,
                            action,
                            layout::is_visible(&self.tree, pane)
                                || self.shown_detached().contains(&pane),
                        );
                    }
                });
                ui.menu_button(tr("Layout"), |ui| {
                    for (action, name) in [
                        (Action::LayoutClassic, "Classic"),
                        (Action::LayoutStrip, "Strip at the left"),
                        (Action::LayoutUncluttered, "Uncluttered"),
                    ] {
                        item(ui, &mut chosen, action, Some(tr(name).to_owned()), true);
                    }
                    ui.separator();
                    let two = screens::monitors(ui.ctx()).len() > 1;
                    let name = tr("Mixer on the second screen").to_owned();
                    item(ui, &mut chosen, Action::LayoutTwoScreens, Some(name), two);
                });
                check(
                    ui,
                    &mut chosen,
                    Action::DetachPianoRoll,
                    self.detached.contains(&Pane::PianoRoll),
                );
                ui.separator();
                ui.menu_button(tr("Mixer"), |ui| {
                    let (compact, left) = {
                        let views = self.views.borrow();
                        (views.mixer.compact, views.mixer.master_left)
                    };
                    let detached = self.detached.contains(&Pane::Mixer);
                    toggle(
                        ui,
                        &mut chosen,
                        Action::DetachMixer,
                        detached,
                        Some(tr("In its own window")),
                    );
                    toggle(
                        ui,
                        &mut chosen,
                        Action::CompactMixer,
                        compact,
                        Some(tr("Compact")),
                    );
                    toggle(
                        ui,
                        &mut chosen,
                        Action::MasterOnLeft,
                        left,
                        Some(tr("Master on the left")),
                    );
                });
                ui.menu_button(tr("Transport"), |ui| {
                    let (bottom, large) = (self.prefs.transport_bottom, self.prefs.transport_large);
                    toggle(
                        ui,
                        &mut chosen,
                        Action::TransportAtBottom,
                        bottom,
                        Some(tr("At the bottom")),
                    );
                    toggle(
                        ui,
                        &mut chosen,
                        Action::LargeTransport,
                        large,
                        Some(tr("Large")),
                    );
                });
                let master = self.views.borrow().timeline.show_master;
                check(ui, &mut chosen, Action::MasterTrack, master);
                let follow = self.prefs.follow_playhead;
                check(ui, &mut chosen, Action::FollowPlayhead, follow);
                check(
                    ui,
                    &mut chosen,
                    Action::ToggleFullscreen,
                    fullscreen(ui.ctx()),
                );
                ui.separator();
                ui.menu_button(tr("Zoom"), |ui| {
                    for action in [
                        Action::ZoomIn,
                        Action::ZoomOut,
                        Action::ZoomToSelection,
                        Action::ZoomToFit,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.menu_button(tr("Track height"), |ui| {
                    item(ui, &mut chosen, Action::TallerTracks, None, true);
                    item(ui, &mut chosen, Action::ShorterTracks, None, true);
                });
                ui.menu_button(tr("Waveforms"), |ui| {
                    for action in [
                        Action::WaveformZoomIn,
                        Action::WaveformZoomOut,
                        Action::WaveformZoomReset,
                    ] {
                        item(ui, &mut chosen, action, None, true);
                    }
                });
                ui.separator();
                item(ui, &mut chosen, Action::CommandPalette, None, true);
            });
            for extension in &mut self.views.borrow_mut().extensions {
                if let Some(title) = extension.menu_title() {
                    let doc = &self.doc;
                    ui.menu_button(title, |ui| extension.menu(ui, &mut doc.borrow_mut()));
                }
            }
            ui.menu_button(tr("Help"), |ui| {
                item(ui, &mut chosen, Action::Manual, None, true);
                item(ui, &mut chosen, Action::WhatsNew, None, true);
                item(ui, &mut chosen, Action::CheckUpdates, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::KeyboardShortcuts, None, true);
                item(ui, &mut chosen, Action::CommandPalette, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::ReportIssue, None, true);
                ui.separator();
                item(ui, &mut chosen, Action::Assistants, None, true);
                item(ui, &mut chosen, Action::Setup, None, true);
                item(ui, &mut chosen, Action::License, None, true);
                item(ui, &mut chosen, Action::About, None, true);
            });
            ui.add_space(16.0);
            if let Some(stream) = self.host.stream() {
                let info = stream.info();
                let text = format!(
                    "{} · {} Hz · {:.1} ms",
                    info.backend,
                    info.sample_rate,
                    info.buffer_latency_ms()
                );
                let label =
                    egui::Label::new(egui::RichText::new(text).weak()).sense(egui::Sense::click());
                open_audio |= ui.add(label).on_hover_text(tr("Audio settings")).clicked();
            } else if let Some(error) = self.host.error() {
                open_audio |= ui.colored_label(settings::ERROR, error).clicked();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let version = concat!("AudioStrada ", env!("CARGO_PKG_VERSION"));
                ui.label(egui::RichText::new("AudioStrada").strong().size(15.0))
                    .on_hover_text(version);
                // Right to left: the logo goes before the name.
                let (mark, response) =
                    ui.allocate_exact_size(egui::vec2(18.0, 16.5), egui::Sense::hover());
                paint_logo(ui.painter(), mark);
                response.on_hover_text(version);
                ui.add_space(6.0);
                // The AI assistants: lit while they may drive AudioStrada.
                let listening = self.control.as_ref().map(|c| c.port);
                let (rect, robot) =
                    ui.allocate_exact_size(egui::vec2(26.0, 22.0), egui::Sense::click());
                let p = theme::current(ui);
                if robot.hovered() {
                    ui.painter().rect_filled(rect, 5.0, p.hover);
                }
                let ink = if listening.is_some() {
                    theme::PLAY
                } else if robot.hovered() {
                    p.text
                } else {
                    p.text.gamma_multiply(0.7)
                };
                theme::paint_icon(ui.painter(), rect.shrink(3.0), theme::Icon::Robot, ink);
                let hint = match listening {
                    Some(port) => trf!(
                        "AI assistants: on (port {port}). Click to set them up",
                        port = port
                    ),
                    None => tr("AI assistants: off. Click to connect Claude or another assistant")
                        .to_owned(),
                };
                if robot.on_hover_text(hint).clicked() {
                    self.assistants_window.open();
                }
                if let Some(release) = &self.updates.found {
                    let text = trf!("Version {version} available", version = release.version);
                    if ui
                        .add(egui::Button::new(
                            egui::RichText::new(text).small().strong(),
                        ))
                        .on_hover_text(self.coverage(release))
                        .clicked()
                    {
                        self.update_window.open();
                    }
                }
                if self.license.evaluation() {
                    let badge = egui::Button::new(
                        egui::RichText::new(tr("Evaluation"))
                            .small()
                            .strong()
                            .color(theme::RECORD),
                    )
                    .stroke(egui::Stroke::new(1.0, theme::RECORD))
                    .corner_radius(8.0);
                    if ui
                        .add(badge)
                        .on_hover_text(tr("This copy has no license: see the License window"))
                        .clicked()
                    {
                        self.license_window.open();
                    }
                }
            });
        });
        if open_audio {
            self.preferences.open_audio();
        }
        if let Some(file) = open_recent {
            self.open(ui.ctx(), file, false);
        }
        chosen
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Ok(mut doc) = self.doc.try_borrow_mut() {
            mixer::save_chain_dialog(ctx, &mut doc);
            add_tracks::dialog(ctx, &mut doc);
        }
        if let Some(pending) = self.pending.clone() {
            let title = self.doc.borrow().title();
            let mut choice = None;
            let mut open = true;
            let project = title.trim_end_matches(" *").to_owned();
            dialog::Dialog::new("unsaved", tr("Unsaved changes"))
                .detail(project.clone())
                .width(460.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        ui.label(trf!(
                            "Save the changes to \"{project}\" first?",
                            project = project.as_str()
                        ));
                        dialog::hint(
                            ui,
                            tr("Without saving, the changes made since the last save are lost."),
                        );
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Don't save")).clicked() {
                            choice = Some(1);
                        }
                        dialog::buttons(ui, |ui| {
                            if dialog::primary(ui, tr("Save"), true).clicked() {
                                choice = Some(0);
                            }
                            if dialog::secondary(ui, tr("Cancel")).clicked() {
                                choice = Some(2);
                            }
                        });
                    }
                });
            if !open {
                choice = choice.or(Some(2));
            }
            match choice {
                Some(0) => {
                    self.pending = None;
                    self.save_then(ctx, AfterSave::Perform(pending));
                }
                Some(1) => {
                    self.pending = None;
                    self.perform(ctx, pending);
                }
                Some(_) => {
                    self.pending = None;
                    self.tabs_noted = false;
                }
                None => {}
            }
        }

        if let Some(offer) = self.recovery.clone() {
            let mut choice = None;
            let mut open = true;
            let what = offer.project.as_ref().map_or_else(
                || tr("an untitled project").to_owned(),
                |p| {
                    format!(
                        "\"{}\"",
                        p.file_stem().unwrap_or_default().to_string_lossy()
                    )
                },
            );
            let saved = std::fs::metadata(&offer.autosave)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map(|d| match d.as_secs() {
                    s if s < 60 => trf!("{n} s ago", n = s),
                    s if s < 3600 => trf!("{n} min ago", n = s / 60),
                    s if s < 86_400 => trf!("{n} h ago", n = s / 3600),
                    s => trf!("{n} days ago", n = s / 86_400),
                });
            dialog::Dialog::new("recovery", tr("Recover unsaved work?"))
                .detail(tr("Changes kept by the autosave"))
                .width(500.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        ui.label(trf!(
                            "AudioStrada has an autosave of {what} with changes that were never \
                             saved, probably because it closed unexpectedly.",
                            what = what.as_str()
                        ));
                        if let Some(saved) = &saved {
                            dialog::field(ui, tr("Autosaved"), |ui| ui.label(saved.as_str()));
                        }
                        dialog::hint(
                            ui,
                            tr(
                                "Discard deletes the autosave. Closing this window keeps it, to \
                                decide the next time the project opens.",
                            ),
                        );
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Discard")).clicked() {
                            choice = Some(false);
                        }
                        dialog::buttons(ui, |ui| {
                            if dialog::primary(ui, tr("Recover"), true).clicked() {
                                choice = Some(true);
                            }
                        });
                    }
                });
            if !open && choice.is_none() {
                self.recovery = None;
            }
            if let Some(recover) = choice {
                self.recovery = None;
                if recover {
                    match Document::recover(
                        &offer.autosave,
                        offer.project.as_deref(),
                        self.dirs.clone(),
                    ) {
                        Ok(doc) => self.show(doc, self.recovery_tab),
                        Err(e) => self.error = Some(trf!("Cannot recover: {error}", error = e)),
                    }
                } else {
                    autosave::discard(&offer.autosave);
                    if let Some(file) = offer.project {
                        self.perform(ctx, Pending::Open(file, self.recovery_tab));
                    }
                }
            }
        }

        if self.about {
            let mut open = true;
            let mut close = false;
            let version = env!("CARGO_PKG_VERSION");
            dialog::Dialog::new("about", "AudioStrada")
                .detail(tr("A free digital audio workstation, written in Rust."))
                .width(600.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        dialog::section(ui, tr("This copy"), |ui| {
                            dialog::field(ui, tr("Version"), |ui| ui.label(version));
                            dialog::field(ui, tr("License"), |ui| {
                                ui.label(tr("GNU General Public License, version 3"))
                            });
                            dialog::field(ui, tr("Build"), |ui| match &self.license {
                                audiostrada_license::Status::Unofficial => {
                                    ui.label(tr("Unofficial build, compiled from source"));
                                }
                                audiostrada_license::Status::Evaluation => {
                                    ui.colored_label(theme::RECORD, tr("Evaluation"));
                                }
                                audiostrada_license::Status::Licensed(license)
                                | audiostrada_license::Status::Lapsed(license) => {
                                    ui.label(trf!(
                                        "{plan} of {name}",
                                        plan = license_window::plan_name(license.plan),
                                        name = license.name
                                    ));
                                }
                            });
                        });
                        dialog::section(ui, tr("Credits"), |ui| {
                            dialog::well(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for (k, (title, lines)) in CREDITS.iter().enumerate() {
                                    if k > 0 {
                                        ui.add_space(6.0);
                                    }
                                    ui.label(egui::RichText::new(tr(title)).strong());
                                    for line in *lines {
                                        ui.weak(*line);
                                    }
                                }
                            });
                        });
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Source code")).clicked() {
                            let link = audiostrada_license::link("source");
                            ctx.open_url(egui::OpenUrl::new_tab(link));
                        }
                        if dialog::secondary(ui, tr("Copy the version"))
                            .on_hover_text(tr("For a bug report: the version and the system"))
                            .clicked()
                        {
                            ctx.copy_text(format!(
                                "AudioStrada {version} ({} {})",
                                std::env::consts::OS,
                                std::env::consts::ARCH
                            ));
                        }
                        dialog::buttons(ui, |ui| {
                            close = dialog::primary(ui, tr("Close"), true).clicked();
                        });
                    }
                });
            if close || !open {
                self.about = false;
            }
        }

        if let Some(error) = self.error.clone() {
            let mut open = true;
            let mut close = false;
            dialog::Dialog::new("error", tr("Error"))
                .detail(tr("AudioStrada could not do what was asked"))
                .color(theme::RECORD)
                .width(500.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        ui.label(&error);
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Copy the message")).clicked() {
                            ctx.copy_text(error.clone());
                        }
                        dialog::buttons(ui, |ui| {
                            close = dialog::primary(ui, tr("OK"), true).clicked();
                        });
                    }
                });
            if close || !open {
                self.error = None;
            }
        }
    }

    /// Persists the panel layout when the user rearranged it.
    fn watch_layout(&mut self) {
        if self.layout_checked.elapsed() < LAYOUT_SAVE_INTERVAL {
            return;
        }
        self.layout_checked = Instant::now();
        if layout::save(&self.tree) != self.saved_layout {
            self.ui_changed();
        }
    }
}

/// Whose sounds AudioStrada ships, shown in About.
const CREDITS: [(&str, &[&str]); 2] = [
    (
        "Strada-Trigger drum samples",
        &[
            "Karoryfer Samples: Unruly, Big Rusty and Swirly Drums (CC0 1.0)",
            "SM Drums: Scott McLean, Tod Stillwell, Suleiman Ali",
            "DrumGizmo team: MuldjordKit and DRSKit (CC BY 4.0)",
        ],
    ),
    (
        "Strada-Amp captures and cabinets",
        &[
            "Neural Amp Modeler community captures (GPL v3): Tim R, Phillipe P, George B, \
             Sascha S, Roman A",
            "Guitarix cabinet impulse responses (GPL v2 or later)",
        ],
    ),
];

/// Plugin windows stay above AudioStrada's main window where the system allows it (X11, Windows);
/// a Wayland window cannot parent the plugins' X11 windows.
fn set_plugin_window_parent(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    #[allow(clippy::useless_conversion, reason = "c_ulong is 32 bits on Windows")]
    let parent = match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(h)) => u64::from(h.window),
        Ok(RawWindowHandle::Xcb(h)) => u64::from(h.window.get()),
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as u64,
        // A window number: the plugin hosts hide their windows while it is minimized.
        #[cfg(target_os = "macos")]
        Ok(RawWindowHandle::AppKit(h)) => {
            audiostrada_plugins::window::window_number(h.ns_view.as_ptr())
        }
        _ => 0,
    };
    audiostrada_plugins::window::set_parent(parent);
}

/// Linux: AudioStrada's windows besides the main one stay above it, as owned windows do on
/// Windows (see [`audiostrada_plugins::window::follow_main`]), but for those stepping behind it
/// for one of its menus or dialogs (see [`uncover_main`]). Notes whether AudioStrada is in
/// front, for [`floating_level`]. Returns the panels minimized (the main window not).
#[cfg(all(unix, not(target_os = "macos")))]
fn keep_windows_above(ctx: &egui::Context, detached: &[Pane]) -> Vec<Pane> {
    let viewports: Vec<egui::ViewportId> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
    let title = |v| viewport_title(ctx, v);
    let covered = MAIN_COVERED.load(Ordering::Relaxed);
    let back = ASIDE.with(|a| {
        let a = a.borrow();
        let key = egui::Id::unique("aside-before");
        let before = ctx
            .data_mut(|d| d.get_temp::<Vec<egui::ViewportId>>(key))
            .unwrap_or_default();
        let now: Vec<egui::ViewportId> = a.iter().map(|&(w, _)| w).collect();
        let back = before.iter().any(|w| !now.contains(w));
        ctx.data_mut(|d| d.insert_temp(key, now));
        back
    });
    if back {
        audiostrada_plugins::window::window_back_from_aside();
    }
    let behind: Vec<String> = ASIDE.with(|a| {
        let a = a.borrow();
        viewports
            .iter()
            .filter(|&&v| v != egui::ViewportId::ROOT)
            .filter(|&&v| {
                covered
                    || a.iter()
                        .any(|&(w, owner)| w == v && owner == egui::ViewportId::ROOT)
            })
            .filter_map(|&v| title(v))
            .collect()
    });
    let panels: Vec<String> = detached.iter().map(|&p| pane_window_title(p)).collect();
    let main = audiostrada_plugins::window::parent();
    // The plugin hosts' windows step aside for it themselves.
    let menu = windowing::menus()
        .into_iter()
        .filter(|m| viewports.contains(&m.viewport))
        .find_map(|m| {
            let union = m.areas.iter().copied().reduce(|u, a| {
                [
                    u[0].min(a[0]),
                    u[1].min(a[1]),
                    u[2].max(a[2]),
                    u[3].max(a[3]),
                ]
            })?;
            let title = (m.viewport != egui::ViewportId::ROOT)
                .then(|| viewport_title(ctx, m.viewport))
                .flatten();
            Some((title, union.map(|v| v.round() as i32)))
        });
    audiostrada_plugins::window::publish_menu(main, menu.as_ref().map(|(t, a)| (t.as_deref(), *a)));
    let followed = audiostrada_plugins::window::follow_main(main, &behind, &panels);
    if APP_ACTIVE.swap(followed.active, Ordering::Relaxed) != followed.active {
        ctx.request_repaint();
    }
    // A plugin window or another application taking the front tells this process nothing.
    if viewports.len() > 1 {
        ctx.request_repaint_after(Duration::from_millis(250));
    }
    detached
        .iter()
        .copied()
        .filter(|&p| followed.minimized.contains(&pane_window_title(p)))
        .collect()
}

/// On macOS the detached panels and editors float above the main window while AudioStrada is
/// in use, so that they stay in front when it takes the focus; the main window rises above
/// them while it shows a dialog. On Windows they are owned by it, as Reaper's floating windows
/// are: above it, never behind, out of the taskbar and of Alt+Tab, minimized with it.
/// On Windows, a window over a menu of another one steps aside until it closes (see
/// [`windowing`]).
/// Returns the panels minimized (the main window not), which go back into it.
#[cfg(any(target_os = "macos", windows))]
fn keep_windows_above(ctx: &egui::Context, frame: &eframe::Frame, detached: &[Pane]) -> Vec<Pane> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = frame.window_handle().map(|h| h.as_raw());
    let panels: Vec<String> = detached.iter().map(|&p| pane_window_title(p)).collect();
    // The menus of windows still open.
    let menus: Vec<windowing::Menus> = windowing::menus()
        .into_iter()
        .filter(|m| ctx.input(|i| i.raw.viewports.contains_key(&m.viewport)))
        .collect();
    #[cfg(target_os = "macos")]
    if let Ok(RawWindowHandle::AppKit(h)) = handle {
        let covered = MAIN_COVERED.load(Ordering::Relaxed);
        // A menu closed by its last click is seen on the next pass only, which nothing else
        // asks for: until then windows stay aside and a dialog opened from it under them.
        if covered || !menus.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        let menus: Vec<(Option<String>, Vec<[f64; 4]>)> = menus
            .into_iter()
            .map(|m| {
                let areas = m.areas.iter().map(|a| a.map(f64::from)).collect();
                (m.title, areas)
            })
            .collect();
        let minimized = audiostrada_plugins::window::keep_windows_above(
            h.ns_view.as_ptr(),
            &panels,
            covered,
            &menus,
        );
        return panes_titled(detached, &minimized);
    }
    #[cfg(windows)]
    if let Ok(RawWindowHandle::Win32(h)) = handle {
        let menus: Vec<audiostrada_plugins::window::Menu> = menus
            .into_iter()
            .map(|m| audiostrada_plugins::window::Menu {
                window: m.title,
                areas: m
                    .areas
                    .iter()
                    .map(|a| a.map(|v| v.round() as i32))
                    .collect(),
            })
            .collect();
        let minimized =
            audiostrada_plugins::window::own_windows(h.hwnd.get() as u64, &panels, &menus);
        return panes_titled(detached, &minimized);
    }
    Vec::new()
}

/// The panels among `detached` whose windows are titled `titles`.
#[cfg(any(target_os = "macos", windows))]
fn panes_titled(detached: &[Pane], titles: &[String]) -> Vec<Pane> {
    detached
        .iter()
        .copied()
        .filter(|&p| titles.contains(&pane_window_title(p)))
        .collect()
}

/// A window besides the main one: its level (see [`floating_level`]) and, on Windows, no
/// taskbar button nor minimize box, as it is owned (see [`keep_windows_above`]). Where no
/// place is known yet, centered on the window it was opened from, so that it opens on its
/// screen.
pub(crate) fn floating_builder(
    ctx: &egui::Context,
    id: egui::ViewportId,
    kind: Floating,
    builder: egui::ViewportBuilder,
) -> egui::ViewportBuilder {
    let builder = builder.with_window_level(floating_level(ctx, id, kind));
    if cfg!(all(unix, not(target_os = "macos")))
        && let Some(title) = &builder.title
    {
        TITLES.with(|t| t.borrow_mut().insert(id, title.clone()));
    }
    // Linux: hidden while the main window is minimized, as Windows and macOS do it
    // themselves (see `keep_windows_above`).
    let builder = if cfg!(all(unix, not(target_os = "macos"))) {
        let minimized = ctx.input_for(egui::ViewportId::ROOT, |i| {
            i.viewport().minimized == Some(true)
        });
        builder.with_visible(!minimized)
    } else {
        builder
    };
    if !cfg!(windows) {
        return builder;
    }
    // A panel minimized goes back into the main window (see `detached_windows`): it keeps its
    // minimize box. Another owned window would minimize to a stub over the taskbar.
    let builder = builder
        .with_taskbar(false)
        .with_minimize_button(kind == Floating::Panel);
    let opener = match kind {
        Floating::Panel => egui::ViewportId::ROOT,
        Floating::Browser | Floating::Editor(_) | Floating::Dialog => ctx.viewport_id(),
    };
    if builder.position.is_some() {
        return builder;
    }
    // Chosen once: a position that changes between frames moves the window.
    let key = egui::Id::unique(("floating-place", id));
    let place = ctx.data_mut(|d| d.get_temp::<egui::Pos2>(key)).or_else(|| {
        let around = ctx
            .input_for(opener, |i| i.viewport().outer_rect)
            .or_else(|| ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().outer_rect))?;
        let place = (around.center() - builder.inner_size? / 2.0).max(around.min);
        ctx.data_mut(|d| d.insert_temp(key, place));
        Some(place)
    });
    match place {
        Some(place) => builder.with_position(place),
        None => builder,
    }
}

/// What a window besides the main one is, for its level.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Floating {
    /// The effect browser.
    Browser,
    /// An effect's editor, shown from the viewport drawing it.
    Editor(egui::ViewportId),
    /// A detached panel.
    Panel,
    /// A dialog (see [`dialog::Dialog`]), shown from the viewport drawing it.
    Dialog,
}

/// Whether the main window shows a menu, a popup or a dialog that floating windows must not
/// cover, as of its last frame.
static MAIN_COVERED: AtomicBool = AtomicBool::new(false);

/// Linux: whether AudioStrada or one of its plugin windows is the active window.
static APP_ACTIVE: AtomicBool = AtomicBool::new(true);

thread_local! {
    /// Linux: each floating viewport's title, from its builder. winit reports none on X11
    /// (egui's viewport title stays empty), and the system's windows are found by title.
    static TITLES: RefCell<std::collections::HashMap<egui::ViewportId, String>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Linux: the title of a viewport besides the main one, as given to the system.
#[cfg(all(unix, not(target_os = "macos")))]
fn viewport_title(ctx: &egui::Context, id: egui::ViewportId) -> Option<String> {
    TITLES
        .with(|t| t.borrow().get(&id).cloned())
        .or_else(|| ctx.input_for(id, |i| i.viewport().title.clone()))
}

thread_local! {
    /// Linux: the floating windows stepped aside for a menu, and the window showing it.
    static ASIDE: RefCell<Vec<(egui::ViewportId, egui::ViewportId)>> =
        const { RefCell::new(Vec::new()) };
}

/// Lowers the floating windows under a window showing a menu or a dialog (Linux): those over
/// one of its menus (see [`windowing::stepping_aside`]) or, for a dialog drawn inside the main
/// window, all of them drop to the normal level, then that window comes to the front once. On
/// macOS the main window rises above them instead, for dialogs only, in [`keep_windows_above`].
fn uncover_main(ctx: &egui::Context) {
    if cfg!(windows) {
        return;
    }
    let dialog = ctx.memory(|m| {
        m.top_modal_layer().is_some()
            || m.areas()
                .visible_layer_ids()
                .iter()
                .any(|l| l.order == egui::Order::Middle)
    });
    if cfg!(target_os = "macos") {
        if MAIN_COVERED.swap(dialog, Ordering::Relaxed) != dialog {
            ctx.request_repaint();
        }
        return;
    }
    MAIN_COVERED.store(dialog, Ordering::Relaxed);
    let viewports: Vec<egui::ViewportId> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
    let menus: Vec<(egui::ViewportId, Vec<windowing::Area>)> = windowing::menus()
        .into_iter()
        .filter(|m| viewports.contains(&m.viewport))
        .map(|m| (m.viewport, m.areas))
        .collect();
    let windows: Vec<(egui::ViewportId, windowing::Area)> = viewports
        .iter()
        .filter(|&&v| v != egui::ViewportId::ROOT)
        .filter_map(|&v| Some((v, windowing::outer_area(ctx, v)?)))
        .collect();
    let aside = windowing::stepping_aside(&windows, &menus);
    let raised: Vec<egui::ViewportId> = ASIDE.with(|a| {
        let before = std::mem::replace(&mut *a.borrow_mut(), aside.clone());
        aside
            .iter()
            .filter(|k| !before.contains(k))
            .map(|&(_, owner)| owner)
            .collect()
    });
    // The levels and transients change on this frame: the window showing the menu comes up
    // once the window manager has applied them, or it stays under them.
    let id = egui::Id::unique("covered-since");
    let covering = dialog
        .then_some(egui::ViewportId::ROOT)
        .or(raised.first().copied());
    let now = ctx.input(|i| i.time);
    let (since, raised_once, owner) = ctx.data_mut(|d| {
        let (since, done, o) =
            d.get_temp_mut_or_default::<(Option<f64>, bool, Option<egui::ViewportId>)>(id);
        if covering.is_some() && (!raised.is_empty() || since.is_none()) {
            *o = covering;
            *since = Some(now);
            *done = false;
        }
        if !dialog && aside.is_empty() {
            *since = None;
        }
        (*since, *done, *o)
    });
    let Some(since) = since else {
        return;
    };
    if raised_once {
        return;
    }
    if now - since < 0.2 {
        ctx.request_repaint_after(Duration::from_millis(50));
        return;
    }
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<(Option<f64>, bool, Option<egui::ViewportId>)>(id)
            .1 = true;
    });
    #[cfg(all(unix, not(target_os = "macos")))]
    match owner {
        Some(v) if v != egui::ViewportId::ROOT => {
            if let Some(title) = viewport_title(ctx, v) {
                audiostrada_plugins::window::raise_titled(&title);
            }
        }
        _ => audiostrada_plugins::window::raise_parent(),
    }
    let _ = owner;
}

/// Level of AudioStrada's windows besides the main one. macOS and Windows keep them above it
/// themselves while AudioStrada is in use (see [`keep_windows_above`]). Elsewhere every one but
/// the panels floats while AudioStrada or one of its plugin windows is in front, as the topmost
/// band on Windows; none floats over a dialog or a file chooser, nor over a menu it covers
/// (see [`uncover_main`]).
pub(crate) fn floating_level(
    _ctx: &egui::Context,
    id: egui::ViewportId,
    kind: Floating,
) -> egui::WindowLevel {
    if cfg!(windows) {
        return egui::WindowLevel::Normal;
    }
    if cfg!(target_os = "macos") {
        return egui::WindowLevel::AlwaysOnTop;
    }
    let aside = ASIDE.with(|a| a.borrow().iter().any(|&(w, _)| w == id));
    if aside || MAIN_COVERED.load(Ordering::Relaxed) || dialogs::any_open() {
        return egui::WindowLevel::Normal;
    }
    if kind != Floating::Panel && APP_ACTIVE.load(Ordering::Relaxed) {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    }
}

impl eframe::App for AudioStradaApp {
    /// The keyboard goes to one window only: another one under the pointer gets its wheel
    /// with the modifier keys held there (Ctrl+wheel over the timeline after a move on the
    /// mixer on another screen).
    ///
    /// Only a pass with a wheel gets them, and the next one gives them back: an event added
    /// to every pass made egui repaint the windows without the keyboard nonstop, which held
    /// back the main window's redraws until eframe ran it logic only, its clicks then kept for
    /// the next pass and played in the mixer on the other screen.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let id = raw_input.viewport_id;
        if let Some(shot) = &self.screenshot
            && id == egui::ViewportId::ROOT
        {
            raw_input.events.extend(shot.input());
        }
        if let Some(video) = &mut self.video
            && id == egui::ViewportId::ROOT
        {
            raw_input.events.extend(video.input());
        }
        if self.lent_keys == Some(id) {
            let wheel = raw_input
                .events
                .iter()
                .any(|e| matches!(e, egui::Event::MouseWheel { .. }));
            if raw_input.focused || !wheel {
                // Lent for a wheel that is over: the window has its own keys again.
                self.lent_keys = None;
                if !raw_input.focused {
                    raw_input
                        .events
                        .push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
                }
            }
        }
        if raw_input.focused {
            let latest = raw_input.events.iter().rev().find_map(|e| match e {
                egui::Event::ModifiersChanged(m) => Some(*m),
                _ => None,
            });
            if let Some(modifiers) = latest {
                self.held_keys = (Some(id), modifiers);
            } else if self.held_keys.0 != Some(id) {
                self.held_keys = (Some(id), egui::Modifiers::NONE);
            }
            return;
        }
        let (holder, modifiers) = self.held_keys;
        if holder == Some(id) {
            // Focus gone from this window: its keys no longer count.
            self.held_keys = (None, egui::Modifiers::NONE);
            return;
        }
        let wheel = raw_input
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::MouseWheel { .. }));
        if holder.is_none() || !wheel {
            return;
        }
        for event in &mut raw_input.events {
            if let egui::Event::MouseWheel { modifiers: m, .. } = event {
                *m = modifiers;
            }
        }
        raw_input
            .events
            .insert(0, egui::Event::ModifiersChanged(modifiers));
        self.lent_keys = Some(id);
    }

    /// Everything that must go on while the main window is hidden (covered, minimized) and
    /// a detached panel is used: the engine, devices, and what the panels ask for.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Without vertical sync, every pointer move asks for a frame: input draws at most one
        // per screen refresh.
        if !cfg!(test) && self.screenshot.is_none() && ctx.input(|i| !i.events.is_empty()) {
            let wait = screen_frame(&mut self.screen_frame, frame)
                .saturating_sub(self.frame_started.elapsed());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
        self.frame_started = Instant::now();
        if !self.prefs_applied {
            set_plugin_window_parent(frame);
            windowing::install(ctx);
            self.prefs.keymap.upgrade();
            self.prefs.apply(ctx);
            self.prefs_applied = true;
            if let Some(name) = audiostrada_plugins::guard::take_report() {
                self.doc.borrow_mut().notify(trf!(
                    "{name} crashed AudioStrada while loading: it is ignored while the plugin \
                     sandbox is off",
                    name = name
                ));
            }
            let auto = self.prefs.auto_monitoring;
            self.doc.borrow_mut().player_mut().set_auto_monitoring(auto);
            self.open_midi_inputs();
        }
        if !self.tabs_restored {
            self.tabs_restored = true;
            self.restore_tabs();
        }
        self.watch_devices();
        if let Some(status) = self.host.status() {
            self.doc.borrow_mut().note_dropouts(status.xruns());
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let minimized = keep_windows_above(ctx, frame, &self.shown_detached());
            self.inbox.borrow_mut().closed.extend(minimized);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _timed = frame_stats::scope("windows");
            let minimized = keep_windows_above(ctx, &self.shown_detached());
            self.inbox.borrow_mut().closed.extend(minimized);
        }
        if self
            .scan_at
            .is_some_and(|at| std::time::Instant::now() >= at)
        {
            self.scan_at = None;
            if self.plugin_scan.is_none() {
                self.scan_quiet = false;
                self.plugin_scan = Some(start_scan(
                    &mut self.hooks.plugin_scan,
                    self.prefs.plugin_dirs.clone(),
                    false,
                ));
            }
        } else if let Some(at) = self.scan_at {
            ctx.request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
        }
        self.look_for_new_plugins(ctx);
        let quiet = self.scan_quiet;
        let progress = self
            .plugin_scan
            .as_ref()
            .map(|s| std::sync::Arc::clone(&s.1))
            .filter(|p| !quiet || p.counts().is_some_and(|(_, total)| total > 0));
        self.doc.borrow_mut().set_plugin_scan(progress);
        if self.plugin_scan.as_ref().is_some_and(|s| s.0.is_finished())
            && let Some(Ok(database)) = self.plugin_scan.take().map(|s| s.0.join())
        {
            let mut doc = self.doc.borrow_mut();
            // Files that failed before were already told about.
            let known = doc
                .player()
                .plugins()
                .failures()
                .map(|(p, _)| p.to_path_buf());
            let known: Vec<_> = known.collect();
            let failed = database
                .failures()
                .filter(|(p, _)| !known.iter().any(|k| k == p))
                .count();
            let before: std::collections::HashSet<String> =
                doc.player().plugins().plugins().map(|d| d.key()).collect();
            let added: Vec<String> = database
                .plugins()
                .filter(|d| !before.contains(&d.key()))
                .map(|d| d.name.clone())
                .collect();
            // The first scan finds them all: nothing new to tell then.
            if !before.is_empty()
                && let Some(message) = new_plugins_message(&added)
            {
                doc.notify(message);
            }
            doc.set_plugins(database);
            if failed > 0 {
                doc.notify(trf!(
                    "{count} plugin file(s) could not be loaded and are ignored: see Preferences, \
                     Plugins",
                    count = failed
                ));
            }
        }
        let inputs = self.host.stream().map_or(0, |s| s.info().inputs as usize);
        self.doc.borrow_mut().set_stream_inputs(inputs);
        self.run_requests(ctx);
        self.reveal_clip(ctx);
        self.follow_selection();
        self.answer_control(ctx);
        {
            let _timed = frame_stats::scope("document");
            self.doc.borrow_mut().update();
        }
        self.stop_at_song_end();
        self.route_midi_outputs();
        ctx.request_repaint_after(self.refresh());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        let mut media = Vec::new();
        for path in dropped {
            match license_file(&path) {
                Some(text) => self.license_window.offer(text, &mut self.license),
                None => media.push(path),
            }
        }
        let (midi, dropped): (Vec<PathBuf>, Vec<PathBuf>) =
            media.into_iter().partition(|p| is_midi_file(p));
        if !dropped.is_empty() || !midi.is_empty() {
            let target = ctx
                .input(|i| i.pointer.latest_pos())
                .and_then(|pos| self.views.borrow().timeline.drop_target(pos, &self.edit));
            if !dropped.is_empty() {
                match target {
                    Some((track, at)) => self.doc.borrow_mut().import_at(&dropped, track, at),
                    None => self.doc.borrow_mut().import(&dropped),
                }
            }
            // MIDI files: onto the instrument track under the pointer, else new tracks.
            for path in midi {
                let mut doc = self.doc.borrow_mut();
                let (track, at) = target.unwrap_or((None, doc.player().position()));
                let result = doc.import_midi_at(&path, track, at);
                drop(doc);
                if let Err(e) = result {
                    self.error = Some(trf!(
                        "Cannot import {file}: {error}",
                        file = path.display(),
                        error = e
                    ));
                }
            }
        }

        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            if self.any_unsaved() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if self.pending.is_none() {
                    self.quit(&ctx);
                }
            } else {
                self.remember_tabs();
                self.tabs_noted = true;
                self.quit_next();
            }
        }
        let title = format!("{} — AudioStrada", self.doc.borrow().title());
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        // A press anywhere takes the shortcuts from the piano roll, unless it lands in it.
        if ctx.input(|i| i.pointer.any_pressed()) {
            let mut views = self.views.borrow_mut();
            views.piano.focused = false;
            views.timeline.note_piano_any().focused = false;
        }
        let frame = ctx.cumulative_frame_nr();
        {
            let mut views = self.views.borrow_mut();
            views.piano.release_if_hidden(frame);
            views.timeline.note_piano_any().release_if_hidden(frame);
        }
        let mut actions = self.pressed_actions(&ctx);
        let menu_frame = egui::Frame::side_top_panel(&ctx.global_style())
            .inner_margin(egui::Margin::symmetric(6, 3));
        egui::Panel::top("menu-bar")
            .frame(menu_frame)
            .show(ui, |ui| actions.extend(self.menu_bar(ui)));
        let mut counter = self.prefs.counter;
        let health = self.session_health();
        let mut audio = transport::Audio {
            status: self.host.stream().map(|s| s.status()),
            open_settings: false,
            health,
            buffer: self.host.config().buffer_size,
        };
        let transport_panel = if self.prefs.transport_bottom {
            egui::Panel::bottom("transport")
        } else {
            egui::Panel::top("transport")
        };
        let scale = if self.prefs.transport_large {
            transport::LARGE
        } else {
            1.0
        };
        transport_panel.show(ui, |ui| {
            let mut doc = self.doc.borrow_mut();
            let recording = doc.recording().is_some();
            actions.extend(transport::show(
                ui,
                &mut doc,
                &self.prefs.keymap,
                self.mac,
                (recording, &mut audio),
                &mut counter,
                scale,
            ));
            crate::metronome_window::show(ui.ctx(), &mut doc);
            versions_window::show(ui.ctx(), &mut doc);
            if self.prepare.show(ui.ctx(), &mut doc) {
                actions.push(Action::PlayPause);
            }
            reference_window::show(ui.ctx(), &mut doc);
        });
        if audio.open_settings {
            self.preferences.open_audio();
        }
        if counter != self.prefs.counter {
            self.prefs.counter = counter;
            (self.hooks.ui_changed)(&self.prefs);
        }
        if self.tabs.len() > 1 {
            egui::Panel::top("tabs").show(ui, |ui| self.tab_bar(ui));
        }
        let views = Rc::clone(&self.views);
        let detach = {
            let mut views = views.borrow_mut();
            views.edit = self.edit;
            let detach = egui::CentralPanel::default()
                .show(ui, |ui| {
                    let mut workspace = Workspace {
                        content: &mut *views,
                        detach: None,
                    };
                    self.tree.ui(&mut workspace, ui);
                    workspace.detach
                })
                .inner;
            self.edit = views.edit;
            detach
        };
        if let Some(pane) = detach {
            self.detach(pane);
        }
        if self.fit_strip {
            // The pane's margins around the strips.
            let width = self.views.borrow().strip.single_width + 12.0;
            if width > 12.0 && layout::fit_width(&mut self.tree, Pane::Strip, width) {
                self.fit_strip = false;
            }
        }
        // Docked or hidden, the mixer's windows belong to the main window (else to the mixer's).
        let shown = self.shown_detached();
        if !shown.contains(&Pane::Mixer) {
            self.views.borrow_mut().mixer.windows(&ctx);
        }
        if !shown.contains(&Pane::Strip) {
            self.views.borrow_mut().strip.windows(&ctx);
        }
        self.detached_windows(&ctx);
        for extension in &mut self.views.borrow_mut().extensions {
            extension.tick(&ctx, &mut self.doc.borrow_mut());
        }

        if let Some(action) = self.palette.show(&ctx, &self.prefs.keymap, self.mac) {
            actions.push(action);
        }
        let export_changed = {
            let mut doc = self.doc.borrow_mut();
            self.export.show(&ctx, &mut doc, &mut self.prefs.export)
        };
        if export_changed {
            self.ui_changed();
        }
        if std::mem::take(&mut self.setup_pending) {
            self.setup.open(&ctx);
        }
        let setup = self
            .setup
            .show(&ctx, &mut self.prefs, &mut self.audio_settings, &self.host);
        if setup.midi_changed {
            self.open_midi_inputs();
        }
        if let Some((arrangement, window)) = setup.layout {
            self.arrange(arrangement, window);
        } else if setup.ui_changed {
            self.ui_changed();
        }
        self.apply_audio_change(setup.audio);
        let doc = self.doc.borrow();
        let outcome = self.preferences.show(
            &ctx,
            &mut self.prefs,
            &mut self.audio_settings,
            &self.host,
            self.mac,
            (
                doc.player().plugins(),
                self.plugin_scan.as_ref().map(|s| &*s.1),
            ),
        );
        drop(doc);
        if outcome.midi_changed {
            self.open_midi_inputs();
        }
        if outcome.ui_changed {
            let mut views = self.views.borrow_mut();
            views.mixer.master_left = self.prefs.master_left;
            views.mixer.compact = self.prefs.mixer_compact;
            views.timeline.show_master = self.prefs.timeline_master;
            drop(views);
            self.ui_changed();
        }
        if let Some(full) = outcome.rescan
            && self.plugin_scan.is_none()
            && audiostrada_plugins::enabled()
        {
            self.scan_quiet = false;
            self.plugin_scan = Some(start_scan(
                &mut self.hooks.plugin_scan,
                self.prefs.plugin_dirs.clone(),
                full,
            ));
        }
        self.apply_audio_change(outcome.audio);
        for action in actions {
            self.run(&ctx, action);
        }
        self.run_requests(&ctx);
        self.dialogs(&ctx);
        self.file_dialogs(&ctx);
        self.license_window.show(&ctx, &mut self.license);
        if let Some(release) = self.updates.found.clone() {
            let coverage = self.coverage(&release);
            if let Some(update_window::Outcome::Quit) =
                self.update_window.show(&ctx, &release, coverage)
            {
                self.quit(&ctx);
            }
        }
        self.whats_new.show(&ctx);
        let listening = self.control.as_ref().map(|c| c.port);
        if let Some(change) = self.assistants_window.show(
            &ctx,
            listening,
            self.prefs.assistants_port,
            &self.control_log,
        ) {
            match change {
                assistants_window::Change::Start(port) => match self.listen(port) {
                    Ok(()) => {
                        self.prefs.assistants = true;
                        self.prefs.assistants_port = port;
                    }
                    Err(e) => self.error = Some(e),
                },
                assistants_window::Change::Stop => {
                    self.stop_listening();
                    self.prefs.assistants = false;
                }
            }
            (self.hooks.ui_changed)(&self.prefs);
        }
        // The assistant asks it itself.
        if !self.setup.is_open() && !self.setup_pending {
            self.ask_for_updates(&ctx);
            self.offer_install(&ctx);
            if self.updates_end.show(&ctx, &self.license, &mut self.prefs) {
                self.ui_changed();
            }
        }
        if !self.version_noted {
            self.note_version();
        }
        if self.crashes.show(&ctx, &mut self.prefs) {
            self.ui_changed();
        }
        self.feedback.show(&ctx);
        let checked = self.updates.poll();
        self.tell_update_check(checked);
        if self.updates.start(&mut self.prefs) {
            self.ui_changed();
        }
        self.toasts(&ctx);
        if self.maximize_in > 0 {
            self.maximize_in -= 1;
            if self.maximize_in == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            }
            ctx.request_repaint();
        } else if let Some(state) = ui_prefs::WindowState::read(&ctx, self.prefs.window)
            && Some(state) != self.prefs.window
        {
            self.prefs.window = Some(state);
            self.windows_changed = true;
        }
        self.watch_layout();
        uncover_main(&ctx);
        // Screenshots of a window: the command opening it, run once the main window is up
        // (at the frame AUDIOSTRADA_SCREENSHOT_ACTION_FRAME, 5 unless set).
        let at = std::env::var("AUDIOSTRADA_SCREENSHOT_ACTION_FRAME")
            .ok()
            .and_then(|f| f.parse().ok())
            .unwrap_or(5);
        if self.screenshot.as_ref().is_some_and(|s| s.frames == at)
            && let Ok(name) = std::env::var("AUDIOSTRADA_SCREENSHOT_ACTION")
            && let Some(&action) = Action::ALL.iter().find(|a| format!("{a:?}") == name)
        {
            self.run(&ctx, action);
        }
        let commands = self
            .video
            .as_mut()
            .map(|v| v.tick(&ctx))
            .unwrap_or_default();
        for name in commands {
            if let Some(&action) = Action::ALL.iter().find(|a| format!("{a:?}") == name) {
                self.run(&ctx, action);
            }
        }
        if let Some(screenshot) = &mut self.screenshot
            && screenshot.tick(&ctx)
        {
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(self.refresh());
        frame_stats::frame(self.frame_started.elapsed(), &ctx);
    }

    fn on_exit(&mut self) {
        if !self.tabs_noted {
            self.remember_tabs();
        }
        self.ui_changed();
    }
}

/// Opens the main window; returns when it is closed.
pub fn run(mut app: AudioStradaApp) -> eframe::Result {
    // Development aid for screenshots: AUDIOSTRADA_WINDOW_SIZE=1600x1000.
    let forced = std::env::var("AUDIOSTRADA_WINDOW_SIZE").ok().and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some([w.parse().ok()?, h.parse().ok()?])
    });
    let viewport = egui::ViewportBuilder::default()
        .with_title("AudioStrada")
        // Matches the desktop file, so Wayland shows the right icon.
        .with_app_id("audiostrada");
    // The first run opens maximized.
    if forced.is_none() && app.prefs.window.is_none_or(|w| w.maximized) {
        app.maximize_in = 3;
    }
    // As the window was left, else a default size.
    let mut viewport = match (forced, app.prefs.window) {
        (Some(size), _) => viewport.with_inner_size(size),
        (None, Some(state)) => state.apply(viewport),
        (None, None) => viewport.with_inner_size([1280.0, 800.0]),
    };
    match eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../packaging/icons/audiostrada-256.png"
    )) {
        Ok(icon) => viewport = viewport.with_icon(std::sync::Arc::new(icon)),
        Err(e) => tracing::warn!("cannot decode the window icon: {e}"),
    }
    let mut options = eframe::NativeOptions {
        viewport: viewport.with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    // Waiting for the vertical sync stalls every window while one is covered by another (the
    // compositor stops its frames), so that closing a window over another took seconds. The
    // windows only draw when asked, at the meters' pace.
    options.wgpu_options.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    #[cfg(target_os = "linux")]
    {
        let display = std::env::var_os("DISPLAY").is_some();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        if app.prefs.x11_windows && display {
            use winit::platform::x11::EventLoopBuilderExtX11;
            options.event_loop_builder = Some(Box::new(|builder| {
                builder.with_x11();
            }));
        }
        screens::set_x11(display && (app.prefs.x11_windows || !wayland));
    }
    eframe::run_native("AudioStrada", options, Box::new(|_cc| Ok(Box::new(app))))
}

/// The main window's screen refresh period (µs), for the other windows' pacing.
static SCREEN_PERIOD: AtomicU64 = AtomicU64::new(16_667);

/// Without vertical sync, every pointer move over a window asks for a frame: a window other than
/// the main one, drawn for input, waits until a screen refresh has passed since its last frame.
pub(crate) fn pace_input_frame(ctx: &egui::Context) {
    thread_local! {
        static LAST: RefCell<HashMap<egui::ViewportId, Instant>> = RefCell::default();
    }
    let id = ctx.viewport_id();
    if cfg!(test) || id == egui::ViewportId::ROOT {
        return;
    }
    let input = ctx.input(|i| !i.events.is_empty());
    let period = Duration::from_micros(SCREEN_PERIOD.load(Ordering::Relaxed));
    LAST.with_borrow_mut(|last| {
        if input && let Some(at) = last.get(&id) {
            let wait = period.saturating_sub(at.elapsed());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
        last.insert(id, Instant::now());
    });
}

/// The refresh period of the main window's screen, asked every few seconds (the window may
/// have moved to another screen).
fn screen_frame(known: &mut (Duration, Option<Instant>), frame: &eframe::Frame) -> Duration {
    let (period, asked) = known;
    if asked.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
        *asked = Some(Instant::now());
        *period = frame
            .winit_window()
            .and_then(|w| w.current_monitor())
            .and_then(|m| m.refresh_rate_millihertz())
            .filter(|&mhz| mhz >= 30_000)
            .map_or(SCREEN_FRAME, |mhz| {
                Duration::from_secs_f64(1000.0 / f64::from(mhz))
            });
        SCREEN_PERIOD.store(period.as_micros() as u64, Ordering::Relaxed);
    }
    *period
}

/// The text of a license file dropped on the window.
/// A standard MIDI file, by its extension.
fn is_midi_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi"))
}

fn license_file(path: &Path) -> Option<String> {
    let small = std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < 16_384);
    let text = small
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()?;
    text.contains("-----BEGIN AUDIOSTRADA LICENSE-----")
        .then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_names_the_new_plugins_it_found() {
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(new_plugins_message(&[]), None);
        assert_eq!(
            new_plugins_message(&names(&["Pro-Q 4"])).as_deref(),
            Some("New plugin: Pro-Q 4")
        );
        assert_eq!(
            new_plugins_message(&names(&["A", "B", "C"])).as_deref(),
            Some("New plugins: A, B, C")
        );
        assert_eq!(
            new_plugins_message(&names(&["A", "B", "C", "D", "E"])).as_deref(),
            Some("5 new plugins: A, B and 3 more")
        );
    }

    #[test]
    fn effect_windows_run_the_shortcuts() {
        let inbox = Rc::new(RefCell::new(DetachedInbox::default()));
        INBOX.with(|i| *i.borrow_mut() = Some(Rc::clone(&inbox)));
        let ctx = egui::Context::default();
        let space = Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let input = egui::RawInput {
            events: vec![space],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| window_shortcuts(ui.ctx()))
            .drop_without_applying_deltas();
        assert_eq!(inbox.borrow().actions, [Action::PlayPause]);
        INBOX.with(|i| *i.borrow_mut() = None);
    }

    #[test]
    fn closing_the_tab_from_another_window_closes_that_window() {
        let ctx = egui::Context::default();
        let keymap = Keymap::default();
        let ctrl_w = |viewport_id| egui::RawInput {
            viewport_id,
            viewports: std::iter::once((viewport_id, egui::ViewportInfo::default())).collect(),
            events: vec![Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            ..Default::default()
        };
        let mut actions = Vec::new();
        ctx.run_ui(ctrl_w(egui::ViewportId::ROOT), |ui| {
            actions = pressed_actions(ui.ctx(), &keymap)
        })
        .drop_without_applying_deltas();
        assert_eq!(actions, [Action::CloseTab]);
        let editor = egui::ViewportId::from_hash_of("editor");
        let output = ctx.run_ui(ctrl_w(editor), |ui| {
            actions = pressed_actions(ui.ctx(), &keymap)
        });
        assert!(actions.is_empty());
        assert!(
            output.viewport_output[&editor]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
    }

    #[test]
    fn the_system_clipboard_keys_run_copy_cut_and_paste() {
        let ctx = egui::Context::default();
        let keymap = Keymap::default();
        let input = egui::RawInput {
            events: vec![Event::Copy, Event::Cut, Event::Paste("x".into())],
            ..Default::default()
        };
        let mut actions = Vec::new();
        ctx.run_ui(input, |ui| actions = pressed_actions(ui.ctx(), &keymap))
            .drop_without_applying_deltas();
        assert_eq!(actions, [Action::Copy, Action::Cut, Action::Paste]);
    }
}
