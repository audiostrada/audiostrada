//! The whole application, headless, on the dummy audio backend: a project with every kind of
//! track and effect, then every command and window, frame after frame, as on the three systems.

use std::path::PathBuf;

use audiostrada_core::model::Note;
use audiostrada_core::routing::{self, Channel};
use audiostrada_io::{BackendKind, StreamConfig};
use audiostrada_media::{AudioData, write_wav};
use eframe::egui::{Pos2, RawInput, Rect, vec2};

use super::*;

mod audio_editor;
mod express;
mod files;
mod gear;
mod hands;
mod instruments;
mod mixing;
mod online;
mod piano_roll;
mod preferences;
mod presets;
mod sweeps;
mod timeline;
mod tracks;
mod windows;

pub(crate) struct Harness {
    pub app: AudioStradaApp,
    pub ctx: egui::Context,
    frame: eframe::Frame,
    dir: PathBuf,
    /// Keys held during the next frames.
    pub modifiers: egui::Modifiers,
    /// The time of the last frame, in seconds.
    clock: f64,
    /// The texts on the screen, from the back to the front (see `hands`).
    texts: Vec<(String, Rect)>,
    /// The last page opened in the browser.
    opened: Option<String>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    /// The application on an empty project, its files in a folder of its own.
    pub fn new(name: &str) -> Self {
        let dir = audiostrada_core::scratch::dir(&format!("app-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dirs = AppDirs {
            recovery: Some(dir.join("recovery")),
            peaks: Some(dir.join("peaks")),
            recordings: Some(dir.join("recordings")),
        };
        let doc = Rc::new(RefCell::new(Document::new(dirs.clone())));
        let mut host = AudioHost::new({
            let doc = Rc::clone(&doc);
            Box::new(move |info| {
                Box::new(
                    doc.borrow_mut()
                        .processor(info.sample_rate, info.buffer_size as usize),
                )
            })
        });
        host.start(Some(BackendKind::Dummy), StreamConfig::default());
        let hooks = Hooks {
            audio_changed: Box::new(|_| {}),
            recent_changed: Box::new(|_| {}),
            ui_changed: Box::new(|_| {}),
            plugin_scan: Box::new(|_, _, _| std::thread::spawn(Database::default)),
        };
        // English, as the other tests of this process expect (the language is global).
        let prefs = UiPrefs {
            check_updates: Some(false),
            seen_version: Some(crate::whats_new::CURRENT.to_owned()),
            language: crate::i18n::Language::English,
            // The devices of this computer are not the tests' to open.
            midi_disabled: audiostrada_midi::devices::input_names(),
            ..UiPrefs::default()
        };
        let app = AudioStradaApp::new(host, doc, dirs, prefs, Vec::new(), None, hooks);
        Self {
            app,
            ctx: egui::Context::default(),
            frame: eframe::Frame::_new_kittest(),
            dir,
            modifiers: egui::Modifiers::NONE,
            clock: 0.0,
            texts: Vec::new(),
            opened: None,
        }
    }

    /// With a song: an audio track, a synth, a drum machine, every effect, a folder and a VCA.
    pub fn with_song(name: &str) -> Self {
        let h = Self::new(name);
        let wav = h.dir.join("tone.wav");
        let tone: Vec<f32> = (0..96_000)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.3)
            .collect();
        write_wav(&wav, &AudioData::new(vec![tone.clone(), tone], 48_000)).unwrap();
        {
            let mut doc = h.app.doc.borrow_mut();
            doc.import(&[wav]);
            doc.history_mut().edit("Setup", |p| {
                let note = |start, key| Note {
                    start,
                    length: 6_000,
                    key,
                    velocity: 100,
                    channel: 0,
                    probability: 100,
                    muted: false,
                };
                let keys = p.add_track("Keys");
                routing::add_insert(p, Channel::Track(keys), "synth", Default::default());
                p.add_midi_clip(
                    keys,
                    0,
                    96_000,
                    vec![note(0, 60), note(24_000, 64), note(48_000, 67)],
                );
                let drums = p.add_track("Drums");
                routing::add_insert(p, Channel::Track(drums), "drums", Default::default());
                p.add_midi_clip(
                    drums,
                    0,
                    96_000,
                    vec![note(0, 36), note(12_000, 38), note(24_000, 42)],
                );
                let fx = p.add_track("Effects");
                for info in audiostrada_dsp::EFFECTS.iter().filter(|e| !e.instrument) {
                    routing::add_insert(p, Channel::Track(fx), info.id, Default::default());
                }
                let vca = routing::add_vca(p, "VCA");
                let _ = routing::set_vca(p, keys, Some(vca));
                let _ = routing::set_vca(p, drums, Some(vca));
            });
        }
        h
    }

    /// One frame, with `events`, at a desktop size.
    pub fn frame(&mut self, events: Vec<Event>) {
        self.frame_with(events, |_, _| {});
    }

    /// One frame, then `after` with the application inside it.
    pub fn frame_with(
        &mut self,
        events: Vec<Event>,
        after: impl FnOnce(&mut AudioStradaApp, &egui::Context),
    ) {
        let input = RawInput {
            events,
            ..Default::default()
        };
        self.frame_from(input, after);
    }

    /// One frame of what the system tells the window.
    pub fn frame_from(
        &mut self,
        mut input: RawInput,
        after: impl FnOnce(&mut AudioStradaApp, &egui::Context),
    ) {
        self.clock += 1.0 / 60.0;
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0)));
        input.time = Some(self.clock);
        input
            .events
            .insert(0, Event::ModifiersChanged(self.modifiers));
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut after = Some(after);
        let output = self.ctx.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), frame);
            eframe::App::ui(app, ui, frame);
            if let Some(after) = after.take() {
                after(app, ui.ctx());
            }
        });
        self.texts = crate::probe::painted(&output.shapes);
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::OpenUrl(page) = command {
                self.opened = Some(page.url.clone());
            }
        }
        output.drop_without_applying_deltas();
    }

    /// Runs `action` as a menu or a shortcut would, and the frames that follow.
    pub fn act(&mut self, action: Action) {
        self.frame_with(Vec::new(), |app, ctx| app.run(ctx, action));
        self.frame(Vec::new());
        self.frame(Vec::new());
    }
}

#[test]
fn the_app_starts_and_draws_a_song() {
    let mut h = Harness::with_song("song");
    for _ in 0..5 {
        h.frame(Vec::new());
    }
    let doc = h.app.doc.borrow();
    let project = doc.project();
    assert!(project.tracks.len() >= 5, "{} tracks", project.tracks.len());
    assert!(project.tracks.iter().any(|t| t.name == "tone"));
}

#[test]
fn a_wheel_over_a_window_without_the_keyboard_gets_the_keys_held_in_the_other() {
    let mut h = Harness::new("held-keys");
    let mixer = egui::ViewportId::from_hash_of("mixer");
    let ctrl = egui::Modifiers::CTRL;
    let input = |id, focused, events| egui::RawInput {
        viewport_id: id,
        focused,
        events,
        ..Default::default()
    };
    let wheel = || egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: egui::Modifiers::NONE,
    };
    let ctx = h.ctx.clone();
    let mut hook = |raw: &mut egui::RawInput| eframe::App::raw_input_hook(&mut h.app, &ctx, raw);
    hook(&mut input(
        mixer,
        true,
        vec![egui::Event::ModifiersChanged(ctrl)],
    ));
    let mut timeline = input(egui::ViewportId::ROOT, false, vec![wheel()]);
    hook(&mut timeline);
    assert!(matches!(timeline.events[0], egui::Event::ModifiersChanged(m) if m == ctrl));
    assert!(
        matches!(timeline.events[1], egui::Event::MouseWheel { modifiers, .. } if modifiers == ctrl)
    );
    // Nothing happens over the timeline: nothing is added, else egui would repaint it
    // nonstop; the keys lent for the wheel are given back, once.
    let mut idle = input(egui::ViewportId::ROOT, false, Vec::new());
    hook(&mut idle);
    assert!(
        matches!(idle.events[..], [egui::Event::ModifiersChanged(m)] if m.is_none()),
        "{:?}",
        idle.events
    );
    let mut idle = input(egui::ViewportId::ROOT, false, Vec::new());
    hook(&mut idle);
    assert!(idle.events.is_empty(), "{:?}", idle.events);
    // The mixer lost the keyboard: nothing is held any more.
    hook(&mut input(mixer, false, Vec::new()));
    let mut timeline = input(egui::ViewportId::ROOT, false, vec![wheel()]);
    hook(&mut timeline);
    assert!(
        matches!(timeline.events[0], egui::Event::MouseWheel { modifiers, .. } if modifiers.is_none())
    );
}

#[test]
fn following_the_playhead_turns_off_and_on() {
    let mut h = Harness::with_song("follow");
    h.frame(Vec::new());
    assert!(h.app.prefs.follow_playhead && crate::follows_playhead(&h.ctx));
    h.act(Action::FollowPlayhead);
    h.frame(Vec::new());
    assert!(!h.app.prefs.follow_playhead && !crate::follows_playhead(&h.ctx));
    h.act(Action::FollowPlayhead);
    assert!(h.app.prefs.follow_playhead && crate::follows_playhead(&h.ctx));
}

#[test]
fn the_transport_moves_to_the_bottom_and_grows() {
    let mut h = Harness::with_song("transport");
    h.frame(Vec::new());
    h.act(Action::TransportAtBottom);
    h.act(Action::LargeTransport);
    assert!(h.app.prefs.transport_bottom && h.app.prefs.transport_large);
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    h.act(Action::TransportAtBottom);
    h.act(Action::LargeTransport);
    assert!(!h.app.prefs.transport_bottom && !h.app.prefs.transport_large);
}

#[test]
fn the_selected_tracks_are_routed_to_a_new_bus_named_after_them() {
    let mut h = Harness::new("new-bus");
    h.frame(Vec::new());
    let mut ids = Vec::new();
    h.app.doc.borrow_mut().history_mut().edit("Tracks", |p| {
        ids = ["Bass", "Kick", "Snare"].map(|n| p.add_track(n)).to_vec();
    });
    h.app
        .doc
        .borrow_mut()
        .set_track_selection(ids[1..].to_vec());
    h.act(Action::RouteToNewBus);
    let doc = h.app.doc.borrow();
    let project = doc.project();
    let bus = project.track(ids[1]).unwrap().parent.unwrap();
    assert_eq!(project.track(ids[2]).unwrap().parent, Some(bus));
    assert_eq!(
        project.track(bus).unwrap().kind,
        audiostrada_core::TrackKind::Bus
    );
    assert_eq!(project.track(bus).unwrap().name, "Drums");
    assert_eq!(doc.selected_tracks(), [bus], "the new bus is selected");
}

#[test]
fn the_session_health_shows_while_a_track_is_armed() {
    let mut h = Harness::with_song("session-health");
    h.frame(Vec::new());
    assert!(h.app.session_health().is_none(), "nothing armed");
    let vox = {
        let mut doc = h.app.doc.borrow_mut();
        let mut vox = None;
        doc.history_mut().edit("Arm", |p| {
            let t = p.add_track("Vox");
            p.track_mut(t).unwrap().armed = true;
            vox = Some(t);
        });
        vox.unwrap()
    };
    h.frame(Vec::new());
    assert!(h.app.session_health().is_some());
    h.app.doc.borrow_mut().history_mut().edit("Disarm", |p| {
        p.track_mut(vox).unwrap().armed = false;
    });
    h.frame(Vec::new());
    assert!(h.app.session_health().is_none());
    assert!(
        h.app.session.is_none(),
        "the next arming starts a new session"
    );
}

#[test]
fn reducing_the_monitoring_latency_keeps_a_small_buffer_and_the_low_latency_mode() {
    let mut h = Harness::with_song("reduce-latency");
    h.frame(Vec::new());
    assert!(h.app.host.config().buffer_size > recording::SMALL_BUFFER);
    h.act(Action::ReduceLatency);
    assert_eq!(h.app.host.config().buffer_size, recording::SMALL_BUFFER);
    assert!(h.app.doc.borrow().player().low_latency());
}

#[test]
fn a_module_draws_every_frame_and_keeps_its_data_in_the_project() {
    use std::cell::Cell;
    use std::rc::Rc;
    struct Module(Rc<Cell<u32>>, Option<audiostrada_engine::tap::InputTap>);
    impl extension::Extension for Module {
        fn name(&self) -> &'static str {
            "test"
        }
        fn tick(&mut self, _ctx: &egui::Context, doc: &mut document::Document) {
            self.0.set(self.0.get() + 1);
            if self.0.get() == 2 {
                doc.set_extension_data("test", "Module edit", serde_json::json!({"n": 2}));
                self.1 = doc.open_armed_input_tap(1.0).ok();
            }
        }
        fn menu_title(&self) -> Option<String> {
            Some("Module".into())
        }
    }
    let ticks = Rc::new(Cell::new(0));
    let mut h = Harness::with_song("module");
    h.app
        .add_extension(Box::new(Module(Rc::clone(&ticks), None)));
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    assert_eq!(ticks.get(), 3);
    let data = h.app.doc.borrow().extension_data("test").cloned();
    assert_eq!(data, Some(serde_json::json!({"n": 2})));
    h.act(Action::Undo);
    assert!(h.app.doc.borrow().extension_data("test").is_none());
}

#[test]
fn every_command_runs_without_a_panic() {
    let mut h = Harness::with_song("commands");
    h.frame(Vec::new());
    for &action in Action::ALL {
        // Quitting ends the application; the rest must keep it standing.
        if action == Action::Quit {
            continue;
        }
        h.act(action);
    }
    // Undo everything that changed the song, then redo it.
    for _ in 0..40 {
        h.act(Action::Undo);
    }
    for _ in 0..40 {
        h.act(Action::Redo);
    }
}

impl Harness {
    /// Every clip selected and a range over them, as before a processing command.
    fn select_everything(&mut self) {
        let clips: Vec<_> = self
            .app
            .doc
            .borrow()
            .project()
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().map(|c| c.id))
            .collect();
        self.app.views.borrow_mut().timeline.selection = clips;
        self.act(Action::RangeFromClips);
    }
}

#[test]
fn every_command_runs_on_a_selection() {
    let mut h = Harness::with_song("selection");
    h.frame(Vec::new());
    for &action in Action::ALL {
        if matches!(
            action,
            Action::Quit | Action::Deselect | Action::NewProject | Action::CloseTab
        ) {
            continue;
        }
        h.select_everything();
        h.act(action);
    }
}

#[test]
fn the_inspector_and_the_track_menu_draw_for_every_kind_of_track() {
    let mut h = Harness::with_song("inspector");
    h.frame(Vec::new());
    let doc = Rc::clone(&h.app.doc);
    let tracks: Vec<_> = doc.borrow().project().tracks.iter().map(|t| t.id).collect();
    let clips: Vec<_> = doc
        .borrow()
        .project()
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(|c| c.id))
        .collect();
    let input = || RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 900.0))),
        ..Default::default()
    };
    let ctx = egui::Context::default();
    for selection in [Vec::new(), clips.clone()]
        .into_iter()
        .chain(clips.iter().map(|&c| vec![c]))
    {
        ctx.run_ui(input(), |ui| {
            crate::inspector::show(ui, &mut doc.borrow_mut(), &selection);
        })
        .drop_without_applying_deltas();
    }
    for &track in &tracks {
        ctx.run_ui(input(), |ui| {
            let requests = crate::track_menu::show(ui, &mut doc.borrow_mut(), track);
            assert!(requests.is_empty());
        })
        .drop_without_applying_deltas();
    }
}

/// The application swept by a user trying everything, `part` of four bands of the window.
fn sweep_app(part: usize) {
    let mut h = Harness::with_song(&format!("sweep-{part}"));
    h.frame(Vec::new());
    let band = Rect::from_min_size(Pos2::new(0.0, part as f32 * 250.0), vec2(1600.0, 250.0));
    for events in crate::test_sweep::script(band, 45.0, true) {
        h.frame(events);
    }
    // Then with every panel shown, in their tabs.
    for action in [
        Action::ShowMixer,
        Action::ShowPianoRoll,
        Action::ShowRack,
        Action::ShowBrowser,
        Action::ShowInspector,
        Action::ShowMarkers,
        Action::ShowStrip,
    ] {
        h.act(action);
        for events in crate::test_sweep::script(band, 90.0, false) {
            h.frame(events);
        }
    }
}

#[test]
fn the_app_answers_a_user_trying_everything_0() {
    sweep_app(0);
}

#[test]
fn the_app_answers_a_user_trying_everything_1() {
    sweep_app(1);
}

#[test]
fn the_app_answers_a_user_trying_everything_2() {
    sweep_app(2);
}

#[test]
fn the_app_answers_a_user_trying_everything_3() {
    sweep_app(3);
}

#[test]
fn the_inspector_and_the_audio_settings_answer_a_user_trying_everything() {
    let h = Harness::with_song("inspector-sweep");
    let doc = Rc::clone(&h.app.doc);
    let tracks: Vec<_> = doc.borrow().project().tracks.iter().map(|t| t.id).collect();
    let ctx = egui::Context::default();
    let area = Rect::from_min_size(Pos2::ZERO, vec2(500.0, 900.0));
    for &track in tracks.iter().take(3) {
        doc.borrow_mut()
            .select_track(track, crate::document::SelectMode::Only);
        let selection: Vec<_> = doc
            .borrow()
            .project()
            .track(track)
            .map(|t| t.clips.iter().map(|c| c.id).collect())
            .unwrap_or_default();
        for events in crate::test_sweep::script(area, 30.0, true) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 900.0))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                crate::inspector::show(ui, &mut doc.borrow_mut(), &selection)
            })
            .drop_without_applying_deltas();
        }
    }
    let mut panel = crate::settings::AudioSettingsPanel::default();
    let ctx = egui::Context::default();
    for events in crate::test_sweep::script(
        Rect::from_min_size(Pos2::ZERO, vec2(700.0, 700.0)),
        25.0,
        false,
    ) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 700.0))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            let _ = panel.show(ui, &h.app.host);
        })
        .drop_without_applying_deltas();
    }
}

#[test]
fn an_assistant_drives_the_running_application() {
    let mut h = Harness::with_song("live");
    for _ in 0..20 {
        h.frame(Vec::new());
    }
    let (server, requests) = crate::control::Server::for_test();
    h.app.control = Some(server);
    let ctx = {
        let doc = h.app.doc.borrow();
        let project = doc.project();
        crate::control::tests::Guess {
            track: project.tracks[0].name.clone(),
            clips: project
                .tracks
                .iter()
                .flat_map(|t| t.clips.iter().map(|c| c.id.0))
                .collect(),
            file: h.dir.join("tone.wav").to_string_lossy().into_owned(),
        }
    };
    let mut asked = vec![
        ("list_actions".to_owned(), serde_json::json!({})),
        (
            "run_action".to_owned(),
            serde_json::json!({"name": "Toggle metronome"}),
        ),
        (
            "run_action".to_owned(),
            serde_json::json!({"name": "no such action"}),
        ),
        (
            "show".to_owned(),
            serde_json::json!({"track": ctx.track, "start": 0.0, "end": 1.0}),
        ),
        ("show".to_owned(), serde_json::json!({"clips": ctx.clips})),
    ];
    for definition in crate::control::tool_definitions(true) {
        let name = definition["name"].as_str().unwrap_or_default().to_owned();
        let mut args = serde_json::Map::new();
        if let Some(props) = definition["inputSchema"]["properties"].as_object() {
            for (key, schema) in props {
                args.insert(key.clone(), crate::control::tests::guess(key, schema, &ctx));
            }
        }
        for key in ["path", "file", "output"] {
            if args.contains_key(key) && (name.starts_with("export") || name.starts_with("save")) {
                args.insert(
                    key.into(),
                    serde_json::json!(h.dir.join(format!("{name}.out")).to_string_lossy()),
                );
            }
        }
        asked.push((name.clone(), serde_json::json!({})));
        asked.push((name, serde_json::Value::Object(args)));
    }
    let mut answered = 0;
    for (tool, args) in asked {
        let (reply, answer) = std::sync::mpsc::channel();
        requests
            .send(crate::control::Request { tool, args, reply })
            .expect("the application listens");
        h.frame(Vec::new());
        if answer.try_recv().is_ok() {
            answered += 1;
        }
    }
    assert!(answered > 100, "{answered} answers");
    assert!(!h.app.control_log.is_empty());
}

#[test]
fn every_menu_item_is_clicked() {
    use eframe::egui::{PointerButton, pos2};
    let mut h = Harness::with_song("menus");
    h.frame(Vec::new());
    let click = |h: &mut Harness, at: Pos2| {
        h.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            h.frame(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        h.frame(Vec::new());
    };
    let escape = Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // The menu titles sit at the left of the top bar.
    let mut x = 12.0;
    while x < 330.0 {
        let mut y = 34.0;
        while y < 760.0 {
            click(&mut h, pos2(x, 10.0));
            click(&mut h, pos2(x + 40.0, y));
            h.frame(vec![escape.clone()]);
            h.frame(vec![escape.clone()]);
            y += 21.0;
        }
        x += 38.0;
    }
}

impl Harness {
    /// Clicks over the middle of the window, where dialogs and modals stand.
    fn answer_dialogs(&mut self) {
        let area = Rect::from_min_size(Pos2::new(450.0, 300.0), vec2(700.0, 400.0));
        for events in crate::test_sweep::script_every(area, 30.0, false) {
            self.frame(events);
        }
    }
}

#[test]
fn projects_save_open_in_tabs_and_close() {
    let mut h = Harness::with_song("projects");
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    let file = h.dir.join("Song").join("Song.strada");
    h.app
        .doc
        .borrow_mut()
        .save_as(audiostrada_core::ProjectPaths::new(&file))
        .expect("saved");
    h.act(Action::Save);
    assert!(file.exists());
    // Opened again, in a tab of its own, then in place.
    let path = file.clone();
    h.frame_with(Vec::new(), |app, ctx| app.open(ctx, path, true));
    h.act(Action::NextTab);
    h.act(Action::PreviousTab);
    let path = file.clone();
    h.frame_with(Vec::new(), |app, ctx| app.open(ctx, path, false));
    // A file that is not there.
    let missing = h.dir.join("missing.strada");
    h.frame_with(Vec::new(), |app, ctx| app.open(ctx, missing, false));
    h.answer_dialogs();
    // Unsaved changes ask before a new project, closing a tab and quitting.
    for pending in [Pending::New, Pending::CloseTab, Pending::Quit] {
        h.app.doc.borrow_mut().history_mut().edit("Change", |p| {
            p.add_track("More");
        });
        h.frame_with(Vec::new(), |app, ctx| app.request(ctx, pending));
        h.frame(Vec::new());
        h.answer_dialogs();
    }
    h.act(Action::CloseTab);
    h.answer_dialogs();
}

#[test]
fn the_note_editor_opens_on_the_selected_midi_clip_goes_full_screen_and_closes_with_escape() {
    let mut h = Harness::with_song("note-editor");
    h.frame(Vec::new());
    let clip = {
        let doc = h.app.doc.borrow();
        let keys = doc
            .project()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .unwrap();
        keys.clips[0].id
    };
    h.app.views.borrow_mut().timeline.selection = vec![clip];
    h.act(Action::NoteEditor);
    assert!(h.app.views.borrow().timeline.note_editor_open());
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // Every tool of its bar, by its key, draws.
    for k in [
        egui::Key::S,
        egui::Key::B,
        egui::Key::C,
        egui::Key::E,
        egui::Key::Z,
        egui::Key::P,
    ] {
        h.frame(vec![key(k)]);
        h.frame(Vec::new());
    }
    // Only one editor at a time: the automation editor takes its place.
    h.act(Action::AutomationEditor);
    assert!(!h.app.views.borrow().timeline.note_editor_open());
    h.act(Action::AutomationEditor);
    h.act(Action::NoteEditor);
    assert!(h.app.views.borrow().timeline.note_editor_open());
    // The full screen key (F11, Ctrl+Cmd+F on macOS) fills the main window with it; Escape
    // comes back to the window, then closes it.
    let full = |h: &Harness| crate::editor_frame::full_screen(&h.ctx, crate::editor_frame::NOTES);
    let full_key = crate::keymap::full_screen();
    h.frame(vec![Event::Key {
        key: full_key.key().unwrap(),
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: full_key.modifiers(),
    }]);
    h.frame(Vec::new());
    assert!(full(&h));
    h.frame(vec![key(egui::Key::Escape)]);
    h.frame(Vec::new());
    assert!(!full(&h));
    assert!(h.app.views.borrow().timeline.note_editor_open());
    h.frame(vec![key(egui::Key::Escape)]);
    h.frame(Vec::new());
    assert!(!h.app.views.borrow().timeline.note_editor_open());
    let notes = h
        .app
        .doc
        .borrow()
        .project()
        .tracks
        .iter()
        .find(|t| t.name == "Keys")
        .unwrap()
        .clips[0]
        .notes
        .as_ref()
        .map_or(0, |n| n.len());
    assert_eq!(notes, 3, "nothing changed by looking");
}

#[test]
fn the_audio_editor_opens_on_an_audio_clip_and_its_retouches_are_heard() {
    use audiostrada_core::audio_edit::{AudioEdits, Entry, Kind, REMOVED_DB, Region};
    let mut h = Harness::with_song("audio-editor");
    let audio_clip = |h: &Harness| {
        let doc = h.app.doc.borrow();
        doc.project()
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .find(|c| !c.is_midi())
            .map(|c| c.id)
    };
    for _ in 0..1000 {
        h.frame(Vec::new());
        if audio_clip(&h).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let clip = audio_clip(&h).expect("the tone imported");
    h.app.views.borrow_mut().timeline.selection = vec![clip];
    h.act(Action::AudioEditor);
    assert!(h.app.views.borrow().timeline.audio_editor_open());
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for k in [egui::Key::E, egui::Key::Z, egui::Key::S, egui::Key::F] {
        h.frame(vec![key(k)]);
        h.frame(Vec::new());
    }
    // The first half silenced: the clip plays it so, its file untouched.
    h.app.doc.borrow_mut().history_mut().edit("Silence", |p| {
        let edits = AudioEdits {
            entries: vec![Entry::new(Kind::Gain {
                regions: vec![Region::new(0, 48_000)],
                db: REMOVED_DB,
            })],
        };
        audiostrada_core::edit::set_clip_edits(p, clip, Some(edits));
    });
    let heard = |h: &Harness| {
        let doc = h.app.doc.borrow();
        let c = audiostrada_core::edit::clip(doc.project(), clip).unwrap();
        audiostrada_engine::project::clip_media(doc.project(), doc.paths(), c)
            .and_then(|p| doc.media().original(&p).cloned())
    };
    for _ in 0..1000 {
        if heard(&h).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.frame(Vec::new());
    }
    let data = heard(&h).expect("the edited audio is made");
    let peak = |range: std::ops::Range<usize>| {
        data.channel(0)[range]
            .iter()
            .fold(0.0f32, |m, v| m.max(v.abs()))
    };
    assert!(peak(2_000..46_000) < 1e-6, "silenced");
    assert!(peak(50_000..90_000) > 0.2, "the rest as it was");
    // Only one editor at a time.
    h.act(Action::NoteEditor);
    assert!(!h.app.views.borrow().timeline.audio_editor_open());
    h.act(Action::AudioEditor);
    assert!(h.app.views.borrow().timeline.audio_editor_open());
    h.frame(vec![key(egui::Key::Escape)]);
    h.frame(Vec::new());
    assert!(!h.app.views.borrow().timeline.audio_editor_open());
}

#[test]
fn the_note_editor_edits_the_midi_clips_of_several_tracks_together() {
    let mut h = Harness::with_song("note-editor-tracks");
    h.frame(Vec::new());
    let clips: Vec<audiostrada_core::ClipId> = {
        let doc = h.app.doc.borrow();
        ["Keys", "Drums"]
            .iter()
            .map(|name| {
                let track = doc
                    .project()
                    .tracks
                    .iter()
                    .find(|t| &t.name == name)
                    .unwrap();
                track.clips[0].id
            })
            .collect()
    };
    h.app.views.borrow_mut().timeline.selection = clips.clone();
    h.act(Action::NoteEditor);
    for _ in 0..3 {
        h.frame(Vec::new());
    }
    let mut views = h.app.views.borrow_mut();
    assert_eq!(
        views.timeline.note_piano_any().edited_clips(),
        clips.as_slice()
    );
}

#[test]
fn preparing_a_track_measures_it_then_sets_its_strip_in_one_undo_step() {
    let mut h = Harness::with_song("prepare");
    let keys = {
        let mut doc = h.app.doc.borrow_mut();
        let keys = doc
            .project()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .map(|t| t.id)
            .unwrap();
        doc.select_track(keys, crate::document::SelectMode::Only);
        keys
    };
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    assert!(h.app.prepare.ready(), "the track is measured");
    let mut doc = h.app.doc.borrow_mut();
    h.app.prepare.apply_now(&mut doc);
    let track = doc.project().track(keys).unwrap();
    let done = track.prepared.clone().expect("prepared");
    assert_eq!(done.instrument, "keys", "from the track's name");
    assert!(done.cleaned && done.brought_out);
    assert!(
        audiostrada_core::routing::strip(doc.project(), Channel::Track(keys)).is_some(),
        "its channel strip carries the settings"
    );
    doc.history_mut().undo();
    assert!(
        doc.project().track(keys).unwrap().prepared.is_none(),
        "one undo step"
    );
}

/// Draws frames until the tracks to prepare are measured; slow CI machines take a while.
fn wait_prepared(h: &mut Harness) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while !h.app.prepare.ready() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        h.frame(Vec::new());
    }
}

#[test]
fn preparing_a_track_again_proposes_what_it_had_not_more() {
    let mut h = Harness::with_song("prepare-again");
    let keys = {
        let mut doc = h.app.doc.borrow_mut();
        let keys = doc
            .project()
            .tracks
            .iter()
            .find(|t| t.name == "Keys")
            .map(|t| t.id)
            .unwrap();
        doc.select_track(keys, crate::document::SelectMode::Only);
        keys
    };
    let prepare = |h: &mut Harness| {
        h.act(Action::PrepareTracks);
        wait_prepared(h);
        assert!(h.app.prepare.ready(), "the track is measured");
        let mut doc = h.app.doc.borrow_mut();
        h.app.prepare.apply_now(&mut doc);
        let project = doc.project();
        let track = project.track(keys).unwrap();
        let strip = audiostrada_core::routing::strip(project, Channel::Track(keys))
            .map(|s| s.params.clone());
        (track.trim_db, track.inserts.len(), strip)
    };
    let first = prepare(&mut h);
    let second = prepare(&mut h);
    assert_eq!(first, second, "the same input gain, effects and settings");
}

/// The tracks of the song named so.
fn named(doc: &crate::document::Document, names: &[&str]) -> Vec<audiostrada_core::TrackId> {
    names
        .iter()
        .map(|name| {
            let track = doc.project().tracks.iter().find(|t| &t.name == name);
            track.expect("a track of the song").id
        })
        .collect()
}

#[test]
fn an_express_mix_is_heard_only_once_the_tracks_are_checked() {
    let mut h = Harness::with_song("express-check");
    h.frame(Vec::new());
    let tracks = named(&h.app.doc.borrow(), &["Keys", "Drums"]);
    // The song's imported tone lands meanwhile: only the tracks prepared are compared.
    let chosen = |h: &Harness| {
        let doc = h.app.doc.borrow();
        let p = doc.project();
        tracks
            .iter()
            .map(|t| p.track(*t).cloned())
            .collect::<Vec<_>>()
    };
    h.app.doc.borrow_mut().set_track_selection(tracks.clone());
    let before = chosen(&h);
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    assert!(h.app.prepare.ready(), "the tracks are measured");
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    assert_eq!(
        chosen(&h),
        before,
        "heard as they are while they are checked"
    );
    h.app.prepare.continue_now();
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    assert_ne!(chosen(&h), before, "then as proposed");
}

#[test]
fn an_express_mix_with_everything_at_zero_changes_nothing() {
    let mut h = Harness::with_song("express-zero");
    h.frame(Vec::new());
    let mut doc = h.app.doc.borrow_mut();
    let before = doc.project().clone();
    let request = prepare_window::Request {
        tracks: named(&doc, &["Keys", "Drums"]),
        clean: Some(0.0),
        bring: Some(0.0),
        depth: Some(0.0),
        wide: Some(0.0),
        balance: Some(0.0),
        buses: Some(false),
        ..Default::default()
    };
    assert_eq!(prepare_window::run(&mut doc, &request), Ok(2));
    let after = doc.project();
    assert_eq!(after.tracks, before.tracks, "not a track touched");
    assert_eq!(after.master, before.master, "nor the master");
    assert_eq!(after.console, before.console);
}

#[test]
fn an_express_mix_balances_the_faders_and_gives_each_instrument_its_space() {
    use audiostrada_core::prepare::{SPACE, SPACES, space_bus, space_buses};
    let mut h = Harness::with_song("express-balance");
    h.frame(Vec::new());
    let mut doc = h.app.doc.borrow_mut();
    let tracks = named(&doc, &["Keys", "Drums"]);
    let request = prepare_window::Request {
        tracks: tracks.clone(),
        depth: Some(0.6),
        ambience: Some(0.35),
        balance: Some(1.0),
        buses: Some(false),
        ..Default::default()
    };
    assert_eq!(prepare_window::run(&mut doc, &request), Ok(2));
    let p = doc.project();
    // The balance set all the way: the faders it found kept to come back to.
    for t in &tracks {
        let track = p.track(*t).unwrap();
        let done = track.prepared.as_ref().expect("prepared");
        assert_eq!(done.gain, Some(0.0), "{}", track.name);
    }
    let (keys, drums) = (p.track(tracks[0]).unwrap(), p.track(tracks[1]).unwrap());
    assert!(keys.gain_db != 0.0 || drums.gain_db != 0.0);
    // The keys go to the hall, the drums to the room: two buses, each with its reverb.
    let (hall, room) = (
        space_bus(p, SPACE).unwrap(),
        space_bus(p, SPACES[0]).unwrap(),
    );
    assert!(keys.sends.iter().any(|s| s.target == hall));
    assert!(drums.sends.iter().any(|s| s.target == room));
    assert_eq!(space_buses(p).len(), 2);
    let kind = |bus| p.track(bus).unwrap().inserts[0].params["type"];
    assert_ne!(kind(hall), kind(room));
    // One undo step takes it all back.
    doc.history_mut().undo();
    assert!(space_buses(doc.project()).is_empty());
    assert_eq!(doc.project().track(tracks[0]).unwrap().gain_db, 0.0);
}

#[test]
fn an_express_mix_in_another_ambience_leaves_no_send_to_a_missing_bus() {
    use audiostrada_core::prepare::space_buses;
    let mut h = Harness::with_song("express-ambience");
    h.frame(Vec::new());
    let mut doc = h.app.doc.borrow_mut();
    let tracks = named(&doc, &["Keys", "Drums"]);
    // Studio, Live, Natural, Spatial: each one's space buses come and go.
    for ambience in [0.1, 0.6, 0.35, 0.9] {
        let request = prepare_window::Request {
            tracks: tracks.clone(),
            depth: Some(0.6),
            ambience: Some(ambience),
            buses: Some(false),
            ..Default::default()
        };
        assert_eq!(prepare_window::run(&mut doc, &request), Ok(2));
        let p = doc.project();
        let mut sends = p.tracks.iter().flat_map(|t| &t.sends);
        assert!(
            sends.all(|s| p.track(s.target).is_some()),
            "a send to nothing at {ambience}"
        );
        for bus in space_buses(p) {
            let mut sends = p.tracks.iter().flat_map(|t| &t.sends);
            assert!(sends.any(|s| s.target == bus), "an empty bus at {ambience}");
        }
    }
    // The hall kept from one ambience to the next follows it.
    let p = doc.project();
    let hall = audiostrada_core::prepare::space_bus(p, audiostrada_core::prepare::SPACE).unwrap();
    assert_eq!(p.track(hall).unwrap().name, crate::i18n::tr("Spatial"));
    doc.history_mut().undo();
    let p = doc.project();
    let mut sends = p.tracks.iter().flat_map(|t| &t.sends);
    assert!(
        sends.all(|s| p.track(s.target).is_some()),
        "nor once undone"
    );
}

#[test]
fn an_express_mix_leaves_a_space_changed_by_hand_as_it_is() {
    use audiostrada_core::prepare::{SPACE, space_bus};
    let mut h = Harness::with_song("express-by-hand");
    h.frame(Vec::new());
    let mut doc = h.app.doc.borrow_mut();
    let tracks = named(&doc, &["Keys", "Drums"]);
    let request = |ambience| prepare_window::Request {
        tracks: tracks.clone(),
        depth: Some(0.6),
        ambience: Some(ambience),
        buses: Some(false),
        ..Default::default()
    };
    assert_eq!(prepare_window::run(&mut doc, &request(0.6)), Ok(2));
    let hall = space_bus(doc.project(), SPACE).unwrap();
    let insert = doc.project().track(hall).unwrap().inserts[0].id;
    doc.history_mut().edit("By hand", |p| {
        let bus = audiostrada_core::routing::Channel::Track(hall);
        audiostrada_core::routing::set_insert_param(p, bus, insert, "decay", 7.5);
    });
    assert_eq!(prepare_window::run(&mut doc, &request(0.9)), Ok(2));
    let bus = doc.project().track(hall).unwrap();
    assert_eq!(bus.inserts[0].params["decay"], 7.5);
}

#[test]
fn an_express_mix_measures_a_track_without_the_console_of_the_master() {
    use audiostrada_core::console::{Console, ConsoleModel};
    let mut h = Harness::with_song("express-console");
    h.frame(Vec::new());
    let mut doc = h.app.doc.borrow_mut();
    let keys = named(&doc, &["Keys"])[0];
    let mut measured = |model| {
        doc.history_mut().edit("Console", |p| {
            p.console = Console {
                model,
                amount: 100.0,
            };
        });
        let mut render = doc.start_source_render(keys).unwrap();
        loop {
            if let Some(audio) = render.poll(&doc) {
                break audio.unwrap().0;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let clean = measured(ConsoleModel::Clean);
    let colored = measured(ConsoleModel::Discrete);
    assert!(clean.iter().any(|&s| s != 0.0));
    assert!(clean == colored, "the console is heard in the measure");
}

#[test]
fn before_takes_off_an_express_mix_applied_earlier_and_cancel_gives_it_back() {
    let mut h = Harness::with_song("express-again");
    h.frame(Vec::new());
    let tracks = named(&h.app.doc.borrow(), &["Keys", "Drums"]);
    let request = prepare_window::Request {
        tracks: tracks.clone(),
        depth: Some(0.6),
        ambience: Some(0.35),
        balance: Some(0.5),
        buses: Some(false),
        ..Default::default()
    };
    let chosen = |h: &Harness| {
        let doc = h.app.doc.borrow();
        let p = doc.project();
        tracks
            .iter()
            .map(|t| p.track(*t).unwrap().clone())
            .collect::<Vec<_>>()
    };
    let apply = |h: &Harness| {
        let mut doc = h.app.doc.borrow_mut();
        assert_eq!(prepare_window::run(&mut doc, &request), Ok(2));
        drop(doc);
        chosen(h)
    };
    // Not undone to compare: applied again without a change, it is no undo step.
    let first = apply(&h);
    let applied = apply(&h);
    assert!(first.iter().any(|t| t.gain_db != 0.0), "a fader is moved");
    for (first, again) in first.iter().zip(&applied) {
        let moved = (first.gain_db - again.gain_db).abs();
        assert!(moved < 0.15, "the balance set again moves nothing: {moved}");
    }
    h.app.doc.borrow_mut().set_track_selection(tracks.clone());
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    h.app.prepare.hear(false);
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    for t in chosen(&h) {
        let done = t.prepared.as_ref().expect("prepared");
        assert!(done.bypassed.is_some(), "{} is heard without it", t.name);
        assert_eq!(t.gain_db, 0.0, "{} has its first fader", t.name);
        assert!(t.sends.iter().all(|s| s.mute), "{} is dry", t.name);
    }
    h.app.prepare.hear(true);
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    for t in chosen(&h) {
        assert!(t.prepared.as_ref().unwrap().bypassed.is_none());
    }
    h.app.prepare.cancel_now(&mut h.app.doc.borrow_mut());
    assert_eq!(chosen(&h), applied);
}

#[test]
fn an_express_mix_switched_off_stays_off_on_cancel_and_comes_back_on_apply() {
    let mut h = Harness::with_song("express-switch");
    h.frame(Vec::new());
    let tracks = named(&h.app.doc.borrow(), &["Keys", "Drums"]);
    let request = prepare_window::Request {
        tracks: tracks.clone(),
        balance: Some(0.5),
        buses: Some(false),
        ..Default::default()
    };
    assert_eq!(
        prepare_window::run(&mut h.app.doc.borrow_mut(), &request),
        Ok(2)
    );
    let chosen = |h: &Harness| {
        let doc = h.app.doc.borrow();
        let p = doc.project();
        tracks
            .iter()
            .map(|t| p.track(*t).unwrap().clone())
            .collect::<Vec<_>>()
    };
    let is_off = |h: &Harness| h.app.doc.borrow().project().express_off.is_some();
    let on = chosen(&h);
    h.act(Action::ToggleExpressMix);
    assert!(is_off(&h));
    let off = chosen(&h);
    assert_ne!(off, on);
    h.app.doc.borrow_mut().history_mut().undo();
    assert_eq!(chosen(&h), on, "one undo step");
    h.act(Action::ToggleExpressMix);
    h.app.doc.borrow_mut().set_track_selection(tracks.clone());
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    for _ in 0..10 {
        h.frame(Vec::new());
    }
    assert!(!is_off(&h), "the proposal is heard");
    h.app.prepare.cancel_now(&mut h.app.doc.borrow_mut());
    assert!(is_off(&h));
    assert_eq!(chosen(&h), off);
    h.act(Action::PrepareTracks);
    wait_prepared(&mut h);
    h.app.prepare.apply_now(&mut h.app.doc.borrow_mut());
    assert!(!is_off(&h));
    for t in chosen(&h) {
        assert!(t.prepared.as_ref().unwrap().bypassed.is_none());
    }
}

#[test]
fn express_mix_opens_again_with_what_was_chosen_and_new_tracks_left_out() {
    let mut h = Harness::with_song("express-memory");
    h.frame(Vec::new());
    let tracks = named(&h.app.doc.borrow(), &["Keys", "Drums"]);
    let (keys, drums) = (tracks[0], tracks[1]);
    let open = |h: &mut Harness, tracks: Vec<audiostrada_core::TrackId>| {
        h.app.doc.borrow_mut().set_track_selection(tracks);
        h.act(Action::PrepareTracks);
        wait_prepared(h);
    };
    open(&mut h, tracks.clone());
    let steps = h.app.prepare.steps_of(keys);
    assert!(!steps.is_empty(), "something is proposed for the keys");
    h.app.prepare.set_step(keys, 0, !steps[0].0, 0.8);
    h.app.prepare.include(drums, false);
    h.app.prepare.apply_now(&mut h.app.doc.borrow_mut());
    let mut tone = None;
    h.app.doc.borrow_mut().history_mut().edit("Bass", |p| {
        let bass = p.add_track("Bass");
        let note = Note {
            start: 0,
            length: 24_000,
            key: 36,
            velocity: 100,
            channel: 0,
            probability: 100,
            muted: false,
        };
        routing::add_insert(p, Channel::Track(bass), "synth", Default::default());
        p.add_midi_clip(bass, 0, 96_000, vec![note]);
        tone = Some(bass);
    });
    let tone = tone.unwrap();
    open(&mut h, vec![keys, drums, tone]);
    let shown = h.app.prepare.tracks_shown();
    assert_eq!(
        shown,
        [
            (keys, true, false),
            (drums, false, false),
            (tone, false, true)
        ]
    );
    assert_eq!(h.app.prepare.steps_of(keys)[0], (!steps[0].0, 0.8));
    h.app.prepare.cancel_now(&mut h.app.doc.borrow_mut());
}

#[test]
fn what_is_new_opens_once_after_an_update() {
    let mut h = Harness::new("whats-new");
    h.app.prefs.seen_version = Some("0.0.1".into());
    h.frame(Vec::new());
    assert!(h.app.whats_new.is_open());
    assert_eq!(
        h.app.prefs.seen_version.as_deref(),
        Some(whats_new::CURRENT)
    );
    // Its controls, clicked through.
    h.answer_dialogs();

    let mut h = Harness::new("whats-new-first");
    h.app.prefs.seen_version = None;
    h.app.open_setup();
    h.frame(Vec::new());
    assert!(!h.app.whats_new.is_open(), "not at the first start");
    assert_eq!(
        h.app.prefs.seen_version.as_deref(),
        Some(whats_new::CURRENT)
    );
}

#[test]
fn the_setup_assistant_opens_at_the_first_start_and_sets_the_layout() {
    use crate::layout::Start;
    use crate::setup_window::Arrangement;
    let mut h = Harness::with_song("setup");
    h.frame(Vec::new());
    assert!(!h.app.setup.is_open(), "not without a first start");
    h.app.open_setup();
    h.frame(Vec::new());
    assert!(h.app.setup.is_open());
    // Its steps and controls, clicked through.
    h.answer_dialogs();
    h.act(Action::Setup);
    assert!(h.app.setup.is_open(), "the Help menu opens it again");

    h.frame_with(Vec::new(), |app, _| {
        app.arrange(Arrangement::One(Start::Strip), None)
    });
    assert!(layout::is_visible(&h.app.tree, Pane::Strip));
    assert!(!layout::is_visible(&h.app.tree, Pane::Mixer));
    let first = h.app.doc.borrow().project().tracks[0].id;
    h.app.doc.borrow_mut().set_track_selection(vec![first]);
    for _ in 0..3 {
        h.frame(Vec::new());
    }

    let window = ui_prefs::WindowState {
        size: [1100.0, 560.0],
        position: Some([1960.0, 40.0]),
        maximized: true,
    };
    h.frame_with(Vec::new(), |app, _| {
        app.arrange(Arrangement::TwoScreens, Some(window))
    });
    assert_eq!(h.app.detached, vec![Pane::Mixer]);
    assert!(h.app.prefs.pane_windows.contains(&(Pane::Mixer, window)));
    assert!(!layout::is_visible(&h.app.tree, Pane::Strip));

    h.frame_with(Vec::new(), |app, _| {
        app.arrange(Arrangement::One(Start::Classic), None)
    });
    assert!(
        h.app.detached.is_empty(),
        "the mixer comes back in the window"
    );
    assert!(layout::is_visible(&h.app.tree, Pane::Mixer));
}

#[test]
fn the_track_strip_column_fits_its_strips_and_resizes() {
    use crate::layout::Start;
    use crate::setup_window::Arrangement;
    use eframe::egui::{PointerButton, pos2};
    let mut h = Harness::with_song("strip-column");
    let first = h.app.doc.borrow().project().tracks[0].id;
    h.app.doc.borrow_mut().set_track_selection(vec![first]);
    h.frame_with(Vec::new(), |app, _| {
        app.arrange(Arrangement::One(Start::Strip), None)
    });
    for _ in 0..4 {
        h.frame(Vec::new());
    }
    assert!(!layout::is_visible(&h.app.tree, Pane::Inspector));
    let column = |h: &Harness| {
        let strip = h.app.tree.tiles.find_pane(&Pane::Strip).unwrap();
        let parent = h.app.tree.tiles.parent_of(strip).unwrap();
        h.app.tree.tiles.rect(parent).unwrap()
    };
    let strips = h.app.views.borrow().strip.single_width;
    let rect = column(&h);
    assert!(
        strips > 200.0,
        "the track and the master side by side: {strips}"
    );
    assert!(
        (rect.width() - strips - 12.0).abs() < 2.0,
        "{rect:?} for {strips}"
    );

    let (x, y) = (rect.right() + 1.5, 500.0);
    let press = |pressed, x| Event::PointerButton {
        pos: pos2(x, y),
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(vec![Event::PointerMoved(pos2(x, y))]);
    h.frame(vec![press(true, x)]);
    for i in 1..=10 {
        h.frame(vec![Event::PointerMoved(pos2(x + 10.0 * i as f32, y))]);
    }
    h.frame(vec![press(false, x + 100.0)]);
    h.frame(Vec::new());
    assert!((column(&h).width() - rect.width() - 100.0).abs() < 2.0);

    // Back to the classic layout from the View menu, then the strip shown in it.
    h.act(Action::LayoutClassic);
    assert!(layout::is_visible(&h.app.tree, Pane::Mixer));
    assert!(!layout::is_visible(&h.app.tree, Pane::Strip));
    h.act(Action::ShowStrip);
    h.frame(Vec::new());
    let timeline = h.app.tree.tiles.find_pane(&Pane::Timeline).unwrap();
    let timeline = h.app.tree.tiles.rect(timeline).unwrap();
    let shown = column(&h);
    assert!(
        shown.right() < timeline.left(),
        "{shown:?} left of {timeline:?}"
    );
    assert!((shown.width() - strips - 12.0).abs() < 2.0, "{shown:?}");
    h.act(Action::LayoutStrip);
    assert!(layout::is_visible(&h.app.tree, Pane::Strip));
    assert!(!layout::is_visible(&h.app.tree, Pane::Mixer));
}

/// A detached panel minimized docks back into the main window; one hidden with the main
/// window minimized stays detached. The main window looks: a minimized
/// window no longer runs its own passes.
#[test]
fn a_detached_panel_minimized_goes_back_into_the_main_window() {
    let mut h = Harness::new("minimized-panel");
    h.app.detach(Pane::Mixer);
    h.frame(Vec::new());
    let pass = |h: &mut Harness, mixer: bool, main: bool| {
        let mut viewports = egui::ViewportIdMap::default();
        let info = |minimized| egui::ViewportInfo {
            minimized: Some(minimized),
            ..Default::default()
        };
        viewports.insert(egui::ViewportId::ROOT, info(main));
        viewports.insert(pane_window(Pane::Mixer), info(mixer));
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 1000.0))),
            viewports,
            ..Default::default()
        };
        let (app, frame) = (&mut h.app, &mut h.frame);
        h.ctx
            .run_ui(input, |ui| {
                eframe::App::logic(app, ui.ctx(), frame);
                eframe::App::ui(app, ui, frame);
            })
            .drop_without_applying_deltas();
    };
    pass(&mut h, true, true);
    pass(&mut h, true, true);
    assert_eq!(
        h.app.detached,
        vec![Pane::Mixer],
        "hidden with the main window"
    );
    pass(&mut h, true, false);
    pass(&mut h, false, false);
    assert!(h.app.detached.is_empty(), "minimized: docked");
    assert!(layout::is_visible(&h.app.tree, Pane::Mixer));
}

#[test]
fn closing_the_mixers_window_hides_it_until_it_is_shown_again() {
    let mut h = Harness::new("closed-mixer");
    h.app.detach(Pane::Mixer);
    h.frame(Vec::new());
    h.app.inbox.borrow_mut().hide.push(Pane::Mixer);
    h.frame(Vec::new());
    assert_eq!(h.app.detached, vec![Pane::Mixer], "still in its own window");
    assert!(h.app.shown_detached().is_empty(), "but closed");
    assert!(!layout::is_visible(&h.app.tree, Pane::Mixer));

    h.act(Action::ShowMixer);
    assert_eq!(h.app.shown_detached(), vec![Pane::Mixer], "open again");

    h.app.inbox.borrow_mut().hide.push(Pane::Mixer);
    h.frame(Vec::new());
    h.act(Action::DetachMixer);
    assert!(h.app.detached.is_empty() && h.app.hidden.is_empty());
    assert!(layout::is_visible(&h.app.tree, Pane::Mixer), "docked back");
}

#[test]
fn templates_are_saved_and_start_projects_and_tracks() {
    let enter = || {
        [true, false].map(|pressed| egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        })
    };
    let mut h = Harness::with_song("templates");
    h.frame(Vec::new());
    let first = h.app.doc.borrow().project().tracks[0].id;
    h.act(Action::SaveTracksAsTemplate);
    h.app.doc.borrow_mut().set_track_selection(vec![first]);
    h.act(Action::SaveTracksAsTemplate);
    h.frame(enter().to_vec());
    h.frame(Vec::new());
    let root = crate::templates::root().unwrap();
    let kept = crate::templates::list(Some(&root), crate::templates::Kind::Tracks);
    assert_eq!(
        kept.len(),
        1,
        "named after the track, the name ready to accept"
    );
    let songs = h.app.doc.borrow().project().tracks.len();
    let added = {
        let mut doc = h.app.doc.borrow_mut();
        let kind = crate::templates::Kind::Tracks;
        let template = crate::templates::load(Some(&root), kind, &kept[0].key).unwrap();
        doc.add_template(template, Some((first, true))).unwrap()
    };
    {
        let doc = h.app.doc.borrow();
        assert_eq!(doc.project().tracks[1].id, added[0]);
        assert!(doc.project().tracks[1].clips.is_empty());
        assert_eq!(doc.project().tracks.len(), songs + added.len());
    }

    h.app.prefs.new_project = Some("builtin:band".into());
    h.act(Action::NewProjectTab);
    assert_eq!(h.app.tabs.len(), 2);
    {
        let doc = h.app.doc.borrow();
        assert!(doc.is_blank());
        assert!(doc.project().tracks.iter().any(|t| t.name == "Kick"));
    }
    // Untouched, it leaves its place to the next one.
    h.app.prefs.new_project = Some("user:gone".into());
    h.act(Action::NewProjectTab);
    assert_eq!(h.app.tabs.len(), 2);
    assert!(h.app.doc.borrow().project().tracks.is_empty());
    assert!(h.app.error.is_some(), "a missing template is said");
}
