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
mod commands;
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
mod files;
mod frame_stats;
pub mod graphics;
mod hardware_editor;
pub(crate) use audiostrada_editors::gear;
mod host;
pub use audiostrada_editors::{i18n, trf};
#[cfg(test)]
mod i18n_check;
mod import_rates;
mod inspector;
mod integrations;
mod keymap;
mod layout;
mod license_window;
mod link;
mod listening;
mod main_dialogs;
mod markers;
mod menu_bar;
mod menu_windows;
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
mod probe;
mod recording;
mod reference_window;
mod report;
mod rig_editor;
mod screens;
mod settings;
mod setup_window;
mod song_bar;
mod song_tools;
mod surface;
mod sync;
mod synth_editor;
mod synth_presets;
mod tabs;
pub(crate) use audiostrada_editors::theme;
mod template_window;
mod templates;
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
mod test_net;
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
    /// A new project from a template, by its key.
    Template(String),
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
    import_rates: import_rates::ImportRates,
    midi_outputs: Option<audiostrada_midi::devices::MidiOutputs>,
    midi_routes: Vec<(String, audiostrada_midi::live::LiveMidi)>,
    sync: sync::Sync,
    link: link::Link,
    /// The engine the MIDI inputs feed.
    midi_engine: usize,
    surface: surface::Surface,
    /// The control surface's ports changed: it is opened again at the next frame.
    surface_changed: bool,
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
        // The acceptance suite gives its own list, which a scan would replace.
        let scan_at = (audiostrada_plugins::enabled() && !probe::enabled())
            .then(|| std::time::Instant::now() + delay);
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
                    timeline.show_tempo = prefs.timeline_tempo;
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
            import_rates: import_rates::ImportRates::default(),
            midi_outputs: None,
            midi_routes: Vec::new(),
            sync: sync::Sync::default(),
            link: link::Link::default(),
            midi_engine: 0,
            surface: Default::default(),
            surface_changed: true,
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

    /// Swaps in another document and restarts the stream on it.
    /// (Re)opens the enabled MIDI inputs, feeding the current document's engine.
    fn open_midi_inputs(&mut self) {
        let doc = self.doc.borrow();
        let shared = std::sync::Arc::clone(doc.player().engine().shared());
        // Those feeding another document close first.
        let engine = std::sync::Arc::as_ptr(&shared) as usize;
        let kept = self
            .midi_inputs
            .take()
            .filter(|_| self.midi_engine == engine);
        self.midi_engine = engine;
        let disabled = self.prefs.midi_disabled.clone();
        let names = audiostrada_midi::devices::input_names();
        let surface = self.prefs.surface_inputs(&names);
        let (inputs, errors) = audiostrada_midi::devices::MidiInputs::open(
            kept,
            move |name| !surface.iter().any(|s| s == name) && !disabled.iter().any(|d| d == name),
            &doc.player().live_midi(),
            move || shared.position(),
            self.prefs
                .sync
                .leader
                .as_deref()
                .zip(self.sync.follower.as_ref()),
        );
        drop(doc);
        for e in errors {
            tracing::warn!("MIDI input: {e}");
        }
        self.preferences.set_midi_open(inputs.names());
        self.midi_inputs = Some(inputs);
    }

    /// What the control surface and AudioStrada said to each other, for a bug report.
    fn surface_log(&self) -> String {
        let ports = &self.prefs.surface;
        let extensions: String = (self.prefs.surface_extensions.iter())
            .map(|e| format!("extension: {}, {}\n", e.input, e.output))
            .collect();
        format!(
            "AudioStrada {} on {}, Mackie Control\ninput: {}\noutput: {}\n{extensions}{}",
            whats_new::CURRENT,
            std::env::consts::OS,
            ports.input,
            ports.output,
            self.surface.log()
        )
    }

    /// Opens the control surface when its ports appear or change, and follows it.
    fn poll_surface(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.surface_changed) | self.surface.lost() {
            self.surface.let_go(&mut self.doc.borrow_mut());
            self.surface.close();
            let (_, inputs, outputs) = &self.midi_ports;
            let units = self.prefs.surface_units(inputs, outputs);
            let ctx = ctx.clone();
            // From the port's thread, the viewport is not the one of any window.
            let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
            let error = self.surface.open(&units, wake).err();
            if let Some(e) = &error {
                tracing::warn!("control surface: {e}");
            }
            self.preferences.set_surface(self.surface.is_open(), error);
        }
        self.surface.keys.clone_from(&self.prefs.surface_keys);
        let actions = self.surface.poll(&mut self.doc.borrow_mut());
        for action in actions {
            self.run(ctx, action);
        }
        if let Some(next) = self.surface.next() {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
        }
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
        self.surface_changed |= self.prefs.surface_units(&inputs, &outputs)
            != self.prefs.surface_units(old_inputs, old_outputs);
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
            if let Some(outputs) = &self.midi_outputs {
                outputs.devices_changed(self.midi_ports.2.clone());
            }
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
        doc.player_mut().engine_mut().stop_aside();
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
                "ui_ping" if probe::enabled() => Ok(serde_json::json!(true)),
                "ui_look" if probe::enabled() => Ok(probe::look(ctx)),
                "ui_spot" if probe::enabled() => {
                    let doc = self.doc.borrow();
                    probe::spot(ctx, &mut self.views.borrow_mut(), &doc, &request.args)
                }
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
            || probe::enabled()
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
        self.follow_import_rates();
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
        let offering = self.import_rates.offering();
        if self.toasts.is_empty() && !archiving && scan.is_none() && !offering {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let p = theme::current_for(ctx);
        let recording = self.doc.borrow().recording().is_some();
        let mut switch = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .interactable(offering)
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
                if offering {
                    toast(ui, p.accent, 1.0, &mut |ui| {
                        switch = switch.or(self.import_rates.show(ui, !recording));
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
        if let Some(rate) = switch {
            self.switch_rate(rate);
        }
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
            // A leader heard is about to start.
            let led = self.sync.status.alive && self.prefs.sync.following;
            if player.engine().playing()
                || doc.recording().is_some()
                || sounding
                || listening
                || led
            {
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
        // Under X11 the window manager tells it (see `keep_windows_above`): egui still has a
        // panel minimized for a while once it is back with the main window.
        #[cfg(target_os = "linux")]
        if screens::x11() {
            return;
        }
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

/// Whether a text field of this window has the keys. It still had them when Escape was pressed:
/// egui takes them from it before the frame begins.
pub(crate) fn typing(ctx: &egui::Context) -> bool {
    let id = egui::Id::unique(("typing", ctx.viewport_id()));
    let (pass, now) = (ctx.cumulative_pass_nr(), ctx.text_edit_focused());
    let (seen, before, last) = ctx
        .data(|d| d.get_temp::<(u64, bool, bool)>(id))
        .unwrap_or_default();
    let before = if seen == pass { before } else { last };
    ctx.data_mut(|d| d.insert_temp(id, (pass, before, now)));
    now || before && ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

/// Actions bound to the keys pressed this frame in the viewport of `ctx`. Space is consumed
/// when it runs a command, so a focused button does not also take it as a click.
fn pressed_actions(ctx: &egui::Context, keymap: &Keymap) -> Vec<Action> {
    // Only typing in a text field holds plain keys back; a clicked button keeps focus too.
    let mut actions = pressed_keys(ctx, keymap, typing(ctx));
    // In another window, closing the tab closes that window, as its close button does.
    if ctx.viewport_id() != egui::ViewportId::ROOT && actions.contains(&Action::CloseTab) {
        actions.retain(|a| *a != Action::CloseTab);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    actions
}

/// The keys text fields use with Ctrl/Cmd: all the text, and by words.
fn is_text_key(key: egui::Key) -> bool {
    use egui::Key;
    matches!(
        key,
        Key::A
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::Home
            | Key::End
            | Key::Backspace
            | Key::Delete
    )
}

/// The key pressed with Ctrl/Cmd for a clipboard event, which the system sends in its place.
fn clipboard_key(event: &Event) -> Option<egui::Key> {
    match event {
        Event::Copy => Some(egui::Key::C),
        Event::Cut => Some(egui::Key::X),
        Event::Paste(_) | Event::PasteImage(_) => Some(egui::Key::V),
        _ => None,
    }
}

fn pressed_keys(ctx: &egui::Context, keymap: &Keymap, typing: bool) -> Vec<Action> {
    let menu = egui::Popup::is_any_open(ctx);
    ctx.input_mut(|i| {
        let mut actions = Vec::new();
        i.events.retain(|e| {
            // Outside text fields they are the bound edits.
            if let Some(key) = clipboard_key(e) {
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
                physical_key,
                pressed,
                repeat,
                modifiers,
            } = e
            else {
                return true;
            };
            // Escape closes the open menu, and nothing else.
            if menu && *key == egui::Key::Escape {
                return true;
            }
            let Some(action) = keymap.action_for_press(*key, *physical_key, *modifiers) else {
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
            // While typing in a text field, only shortcuts with Ctrl/Cmd apply, but those that
            // select, move or delete in it.
            let held = typing && (!modifiers.command || is_text_key(*key));
            if *pressed && (!*repeat || repeatable) && !held {
                actions.push(action);
            }
            typing || *key != egui::Key::Space
        });
        actions
    })
}

impl AudioStradaApp {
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
    let title = |v| windowing::title_of(ctx, v);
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
    if ctx.input(|i| i.viewport().minimized == Some(true)) {
        audiostrada_plugins::window::main_window_minimized();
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
                .then(|| windowing::title_of(ctx, m.viewport))
                .flatten();
            Some((title, union.map(|v| v.round() as i32)))
        });
    audiostrada_plugins::window::publish_menu(main, menu.as_ref().map(|(t, a)| (t.as_deref(), *a)));
    audiostrada_plugins::window::publish_dialog(main, dialogs::any_open());
    let followed = audiostrada_plugins::window::follow_main(main, &behind, &panels);
    if APP_ACTIVE.swap(followed.active, Ordering::Relaxed) != followed.active {
        ctx.request_repaint();
    }
    if followed.settling {
        ctx.request_repaint_after(Duration::from_millis(100));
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
/// On Windows, menus have windows of their own, above them all (see [`menu_windows`]).
/// Returns the panels minimized (the main window not), which go back into it.
#[cfg(any(target_os = "macos", windows))]
fn keep_windows_above(ctx: &egui::Context, frame: &eframe::Frame, detached: &[Pane]) -> Vec<Pane> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = frame.window_handle().map(|h| h.as_raw());
    let panels: Vec<String> = detached.iter().map(|&p| pane_window_title(p)).collect();
    // The menus of windows still open.
    #[cfg(target_os = "macos")]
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
        let minimized = audiostrada_plugins::window::own_windows(h.hwnd.get() as u64, &panels);
        if audiostrada_plugins::window::panels_opening() {
            ctx.request_repaint();
        }
        menu_windows::place(ctx, h.hwnd.get() as u64);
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
    // The panels' own titles find them (see `pane_window_title`): no other window has one.
    let builder = match builder.title.clone() {
        Some(title) => builder.with_title(windowing::give_title(ctx, id, &title)),
        None => builder,
    };
    let level = floating_level(ctx, id, kind);
    // Linux: hidden while the main window is minimized, as Windows and macOS do it
    // themselves (see `keep_windows_above`), or while a dialog waits for its height. X11 only
    // gives its level to a window shown.
    let builder = if cfg!(all(unix, not(target_os = "macos"))) {
        let minimized = ctx.input_for(egui::ViewportId::ROOT, |i| {
            i.viewport().minimized == Some(true)
        });
        let shown = builder.visible != Some(false) && !minimized;
        let level = if shown {
            level
        } else {
            egui::WindowLevel::Normal
        };
        builder.with_visible(shown).with_window_level(level)
    } else {
        builder.with_window_level(level)
    };
    if !cfg!(windows) {
        return builder;
    }
    // Windows makes a window at a place and a size of its own, then moves it: hidden during its
    // first pass, or it is seen there. A dialog waits longer, for its height. To be maximized is
    // to be shown: later too (see `own_windows`).
    let builder = if builder.visible.is_none() && !ctx.embed_viewports() {
        let opening = !ctx.input(|i| i.raw.viewports.contains_key(&id));
        if opening {
            ctx.request_repaint();
        }
        let maximized = builder.maximized.map(|m| m && !opening);
        egui::ViewportBuilder {
            maximized,
            ..builder.with_visible(!opening)
        }
    } else {
        builder
    };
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

/// Whether the main window shows a dialog that floating windows must not cover, as of its last
/// frame.
static MAIN_COVERED: AtomicBool = AtomicBool::new(false);

/// Linux: whether AudioStrada or one of its plugin windows is the active window.
static APP_ACTIVE: AtomicBool = AtomicBool::new(true);

thread_local! {
    /// Linux: the floating windows stepped aside for a menu, and the window showing it.
    static ASIDE: RefCell<Vec<(egui::ViewportId, egui::ViewportId)>> =
        const { RefCell::new(Vec::new()) };
}

/// The main window shows a dialog drawn inside it. A clip's editor is not one: the floating
/// windows stay over it.
fn covered_by_dialog(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.top_modal_layer().is_some())
}

/// Lowers the floating windows under a window showing a menu or a dialog (Linux): those over
/// one of its menus (see [`windowing::stepping_aside`]) or, for a dialog drawn inside the main
/// window, all of them drop to the normal level, then that window comes to the front once. On
/// macOS the main window rises above them instead, for dialogs only, in [`keep_windows_above`].
fn uncover_main(ctx: &egui::Context) {
    if cfg!(windows) {
        return;
    }
    let dialog = covered_by_dialog(ctx);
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
            if let Some(title) = windowing::title_of(ctx, v) {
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
    /// Behind the panels, which cover the main window; the menus' windows need nothing there.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if menu_windows::transparent() {
            return [0.0; 4];
        }
        egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
    }

    /// The keyboard goes to one window only: another one under the pointer gets its wheel
    /// with the modifier keys held there (Ctrl+wheel over the timeline after a move on the
    /// mixer on another screen).
    ///
    /// Only a pass with a wheel gets them, and the next one gives them back: an event added
    /// to every pass made egui repaint the windows without the keyboard nonstop, which held
    /// back the main window's redraws until eframe ran it logic only, its clicks then kept for
    /// the next pass and played in the mixer on the other screen.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "macos")]
        dialogs::let_go_of_keys(_ctx, raw_input);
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
            #[cfg(target_os = "macos")]
            {
                audiostrada_plugins::window::watch_keyboard();
                let ctx = ctx.clone();
                audiostrada_plugins::window::watch_quit(move || {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                });
            }
            windowing::install(ctx);
            probe::install(ctx);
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
            self.start_from_default();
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
        // Cmd+Q, the Dock or the end of the session, as the window's own close button.
        #[cfg(target_os = "macos")]
        if audiostrada_plugins::window::quit_asked(self.any_unsaved()) && self.pending.is_none() {
            self.quit(ctx);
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
        let stream = self.host.stream().map_or_else(Default::default, |s| {
            let (info, status) = (s.info(), s.status());
            document::StreamShape {
                inputs: info.inputs as usize,
                outputs: info.outputs as usize,
                // What the device does now, which may not be what was asked.
                buffer_ms: match (status.current_buffer_size(), status.current_sample_rate()) {
                    (0, _) | (_, 0) => info.buffer_latency_ms() as f32,
                    (frames, rate) => frames as f32 * 1000.0 / rate as f32,
                },
                dropouts: status.xruns(),
            }
        });
        self.doc.borrow_mut().set_stream(stream);
        self.run_requests(ctx);
        self.reveal_clip(ctx);
        self.follow_selection();
        self.answer_control(ctx);
        self.poll_surface(ctx);
        {
            let _timed = frame_stats::scope("document");
            self.doc.borrow_mut().update();
        }
        self.stop_at_song_end();
        self.route_midi_outputs();
        self.synchronize(ctx);
        self.play_with_others(ctx);
        ctx.request_repaint_after(self.refresh());
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        graphics::frame();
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
            sync: self.sync_light(),
            link: self.link_light(),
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
        self.preferences
            .set_sync_text(sync::describe(&self.prefs.sync, &self.sync.status));
        self.preferences.set_link_text(self.link_text());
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
        if outcome.surface_changed {
            // Closed first: on Windows, a port opens only once.
            self.surface.let_go(&mut self.doc.borrow_mut());
            self.surface.close();
            self.surface_changed = true;
        }
        if outcome.midi_changed || outcome.surface_changed {
            self.open_midi_inputs();
        }
        if outcome.surface_log {
            ctx.copy_text(self.surface_log());
        }
        if outcome.ui_changed {
            let mut views = self.views.borrow_mut();
            views.mixer.master_left = self.prefs.master_left;
            views.mixer.compact = self.prefs.mixer_compact;
            views.timeline.show_master = self.prefs.timeline_master;
            views.timeline.show_tempo = self.prefs.timeline_tempo;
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

/// Opens the main window, drawn by `graphics`; returns when it is closed.
pub fn run(mut app: AudioStradaApp, graphics: graphics::Graphics) -> eframe::Result {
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
    // Surfaces may be transparent only if the main window asks for it, though it is not.
    if menu_windows::transparent() {
        options.viewport.transparent = Some(true);
        options.window_builder = Some(Box::new(|window| window.with_transparent(false)));
    }
    graphics::opening(graphics, &mut options);
    eframe::run_native(
        "AudioStrada",
        options,
        Box::new(move |cc| {
            graphics::simulated_failure(graphics)?;
            menu_windows::check_surface(cc);
            Ok(Box::new(app))
        }),
    )?;
    graphics::closed();
    Ok(())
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

    #[test]
    fn escape_leaves_a_field_or_a_menu_before_it_deselects() {
        let ctx = egui::Context::default();
        let keymap = Keymap::default();
        let frame = |escape: bool, typing: bool, menu: Option<bool>| {
            // Pressed then released, or the next press would be a repeat.
            let press = dialog::key_press(egui::Key::Escape, egui::Modifiers::NONE);
            let mut release = press.clone();
            if let Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            let input = egui::RawInput {
                events: if escape {
                    vec![press, release]
                } else {
                    Vec::new()
                },
                ..Default::default()
            };
            let mut actions = Vec::new();
            ctx.run_ui(input, |ui| {
                actions = pressed_actions(ui.ctx(), &keymap);
                let field = ui.text_edit_singleline(&mut String::new());
                if typing {
                    field.request_focus();
                }
                egui::Popup::menu(&ui.button("Menu"))
                    .open_memory(menu.map(egui::SetOpenCommand::Bool))
                    .show(|ui| ui.label("Entry"));
            })
            .drop_without_applying_deltas();
            actions
        };
        frame(false, true, None);
        frame(false, false, None);
        assert_eq!(frame(true, false, None), [], "the field had the key");
        frame(false, false, Some(true));
        assert_eq!(frame(true, false, None), [], "the menu had the key");
        assert_eq!(frame(true, false, None), [Action::Deselect]);
    }
}
