use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use audiostrada_core::routing::{self, Channel};
use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};

use super::MixerView;
use crate::document::{AppDirs, Document};

#[test]
fn parked_views_reopen_plugin_windows_and_forget_where_windows_opened() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let mut view = MixerView::new(Rc::clone(&doc));
    let other = MixerView::new(doc);
    assert_ne!(view.places, other.places, "each tab keeps its own places");
    let window = (Channel::Master, audiostrada_core::InsertId(3));
    view.park(vec![window]);
    view.park(vec![window]);
    assert_eq!(view.open_gui, [window]);
    assert!(view.parked);
}

#[test]
fn labels_read_as_on_a_console() {
    assert_eq!(super::pan_label(0.004), "C");
    assert_eq!(super::pan_label(-0.4), "L: 40%");
    assert_eq!(super::pan_label(0.25), "R: 25%");
    assert_eq!(super::db_label(super::FADER_MIN_DB), "-∞");
    assert_eq!(super::db_label(3.0), "+3.0");
    assert_eq!(super::input_label(0, false), "In 1");
    assert_eq!(super::input_label(2, true), "In 3-4");
    assert_eq!(
        super::format_time(48_000 * 90 + 24_000, 48_000),
        "01:30.500"
    );
    assert_eq!(super::format_time(0, 0), "00:00.000");
}

#[test]
fn strips_give_the_fader_its_share_first() {
    let tall = super::StripSizes::new(1000.0, 230.0, super::SENDS_EXTRA);
    assert_eq!((tall.fx, tall.sends, tall.input), (150.0, Some(90.0), true));
    let short = super::StripSizes::new(300.0, 230.0, super::SENDS_EXTRA);
    assert_eq!((short.fx, short.sends, short.input), (44.0, None, false));
    assert!(tall.close_to(&super::StripSizes::new(1000.4, 230.0, super::SENDS_EXTRA)));
    assert!(!tall.close_to(&short));
}

thread_local! {
    static RECTS: RefCell<HashMap<String, Rect>> = RefCell::new(HashMap::new());
}

/// Where a widget was drawn, for the tests to point at it.
pub(super) fn seen(name: String, rect: Rect) {
    RECTS.with(|r| r.borrow_mut().insert(name, rect));
}

pub(crate) fn rect(name: &str) -> Rect {
    RECTS.with(|r| {
        let rects = r.borrow();
        let found = rects.get(name).copied();
        found.unwrap_or_else(|| panic!("no {name} among {:?}", rects.keys()))
    })
}

/// A frame of the rack's panel.
pub(super) fn rack_frame(ctx: &egui::Context, view: &mut MixerView, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 400.0))),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, |ui| view.rack(ui))
        .drop_without_applying_deltas();
}

fn frame(ctx: &egui::Context, view: &mut MixerView, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, |ui| {
        view.show(ui);
        view.windows(ui.ctx());
    })
    .drop_without_applying_deltas();
}

/// A frame of the mixer alone in a panel `height` tall, as when its panel is resized.
fn panel_frame(ctx: &egui::Context, view: &mut MixerView, height: f32) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, height))),
        ..Default::default()
    };
    ctx.run_ui(input, |ui| view.show(ui))
        .drop_without_applying_deltas();
}

#[test]
fn vcas_have_their_automation_mode_and_lists_leave_their_empty_room_to_the_faders() {
    let mut doc = Document::new(AppDirs::default());
    let mut vca = super::TrackId(0);
    doc.history_mut().edit("Setup", |p| {
        let a = p.add_track("A");
        p.add_track("B");
        routing::add_insert(p, Channel::Track(a), "eq", Default::default());
        vca = routing::add_vca(p, "VCA");
        let _ = routing::set_vca(p, a, Some(vca));
    });
    let doc = Rc::new(RefCell::new(doc));
    let ctx = egui::Context::default();
    let mut view = MixerView::new(Rc::clone(&doc));
    for _ in 0..4 {
        doc.borrow_mut().update();
        frame(&ctx, &mut view, Vec::new());
    }
    assert!(rect(&format!("mode {}", vca.0)).width() > 0.0);
    assert_eq!(
        view.sizes.fx,
        2.0 * super::SLOT - 2.0,
        "one insert and a + row"
    );
    assert_eq!(view.sizes.sends, Some(super::SLOT - 2.0), "a + row");
}

#[test]
fn resizing_the_panel_neither_panics_nor_leaves_the_strips_shaking() {
    let mut doc = Document::new(AppDirs::default());
    let mut ids = Vec::new();
    doc.history_mut().edit("Setup", |p| {
        let folder = routing::add_bus(p, "Folder");
        let a = p.add_track("A");
        let b = p.add_track("B");
        let _ = routing::set_parent(p, a, Some(folder));
        routing::add_insert(p, Channel::Track(a), "eq", Default::default());
        ids = vec![folder, a, b];
    });
    let doc = Rc::new(RefCell::new(doc));
    let ctx = egui::Context::default();
    let mut view = MixerView::new(Rc::clone(&doc));
    // Dragged down to nothing and back up, a pixel at a time, then held at heights where
    // the sections fight for room.
    let sweep = (100..=1000).rev().chain(100..=1000).step_by(1);
    for height in sweep {
        doc.borrow_mut().update();
        panel_frame(&ctx, &mut view, height as f32);
    }
    for height in (100..=1000).step_by(3) {
        let height = height as f32;
        let mut seen = Vec::new();
        for _ in 0..12 {
            doc.borrow_mut().update();
            panel_frame(&ctx, &mut view, height);
            seen.push(
                ids.iter()
                    .map(|id| rect(&format!("plate {}", id.0)))
                    .collect::<Vec<_>>(),
            );
        }
        let settled = &seen[6..];
        assert!(
            settled.windows(2).all(|w| w[0] == w[1]),
            "the strips keep moving in a panel {height} px tall: {settled:?}"
        );
    }
}

fn drag(ctx: &egui::Context, view: &mut MixerView, from: Pos2, to: Pos2, alt: bool) {
    let modifiers = if alt { Modifiers::ALT } else { Modifiers::NONE };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    };
    frame(ctx, view, vec![Event::PointerMoved(from)]);
    frame(ctx, view, vec![button(from, true)]);
    for t in [0.1, 0.5, 0.9, 1.0] {
        frame(ctx, view, vec![Event::PointerMoved(from.lerp(to, t))]);
    }
    frame(ctx, view, vec![button(to, false)]);
    frame(ctx, view, vec![]);
}

#[test]
fn a_plugin_window_answers_a_user_trying_everything() {
    let library =
        audiostrada_test_plugin::built_library().expect("the test plugin is built with the tests");
    let dir = audiostrada_core::scratch::dir("ui-clap");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(library, dir.join("test-gain.clap")).unwrap();
    let mut database = audiostrada_plugins::scan::Database::default();
    database.refresh(std::slice::from_ref(&dir), audiostrada_plugins::scan_file);
    let plugin = database
        .plugins()
        .find(|p| p.id == "com.audiostrada.test-gain")
        .cloned()
        .expect("the test plugin");
    let mut doc = Document::new(AppDirs::default());
    doc.set_plugins(database);
    let mut target = None;
    doc.history_mut().edit("Insert", |p| {
        let t = p.add_track("A");
        let id = routing::add_insert(p, Channel::Track(t), &plugin.key(), Default::default());
        target = Some((t, id.unwrap()));
    });
    let (track, id) = target.unwrap();
    doc.select_track(track, crate::document::SelectMode::Only);
    let doc = Rc::new(RefCell::new(doc));
    let ctx = egui::Context::default();
    let mut view = MixerView::new(Rc::clone(&doc));
    for _ in 0..3 {
        doc.borrow_mut().update();
        frame(&ctx, &mut view, vec![]);
    }
    view.show_editor(Channel::Track(track), id);
    let area = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    for events in crate::test_sweep::script(area, 30.0, false) {
        doc.borrow_mut().update();
        frame(&ctx, &mut view, events);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_console_menus_answer_a_user_trying_everything() {
    use audiostrada_core::snapshot::MixSnapshot;
    let mut doc = Document::new(AppDirs::default());
    let mut ids = Vec::new();
    doc.history_mut().edit("Setup", |p| {
        let folder = routing::add_bus(p, "Folder");
        let a = p.add_track("A");
        let b = p.add_track("B");
        let bus = p.add_track("Bus");
        let _ = routing::set_parent(p, a, Some(folder));
        let _ = routing::set_parent(p, b, Some(folder));
        routing::add_insert(p, Channel::Track(a), "eq", Default::default());
        routing::add_insert(p, Channel::Track(a), "compressor", Default::default());
        let snapshot = MixSnapshot::capture(p, "Mix A");
        p.snapshots.push(snapshot);
        ids = vec![folder, a, b, bus];
    });
    for &t in &ids[1..3] {
        doc.select_track(t, crate::document::SelectMode::Toggle);
    }
    let ctx = egui::Context::default();
    let mut view = MixerView::new(Rc::new(RefCell::new(Document::new(AppDirs::default()))));
    let area = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 700.0));
    let mut draw = |ctx: &egui::Context, f: &mut dyn FnMut(&mut egui::Ui, &mut Document)| {
        for events in crate::test_sweep::script(area, 24.0, false) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 800.0))),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| f(ui, &mut doc))
                .drop_without_applying_deltas();
        }
    };
    draw(&ctx, &mut |ui, doc| super::groups_menu(ui, doc));
    draw(&ctx, &mut |ui, doc| super::snapshots_menu(ui, doc));
    draw(&ctx, &mut |ui, doc| super::group_submenu(ui, doc, ids[1]));
    draw(&ctx, &mut |ui, doc| {
        let project = doc.project().clone();
        view.add_send_menu(ui, doc, &project, ids[1]);
    });
    // The chain dialog, opened as its button does.
    ctx.data_mut(|d| {
        d.insert_temp(
            super::chain_dialog_id(),
            super::ChainDialog {
                viewport: egui::ViewportId::ROOT,
                name: "My chain".into(),
                inserts: Vec::new(),
                focused: false,
            },
        )
    });
    draw(&ctx, &mut |ui, doc| super::save_chain_dialog(ui.ctx(), doc));
}

#[test]
fn the_rack_answers_a_user_trying_everything() {
    let mut doc = Document::new(AppDirs::default());
    let mut track = None;
    doc.history_mut().edit("Setup", |p| {
        let t = p.add_track("Guitar");
        for id in [
            "eq",
            "compressor",
            "drive",
            "amp_rig",
            "delay",
            "reverb",
            "tape",
        ] {
            routing::add_insert(p, Channel::Track(t), id, Default::default());
        }
        track = Some(t);
    });
    doc.select_track(track.unwrap(), crate::document::SelectMode::Only);
    let doc = Rc::new(RefCell::new(doc));
    let ctx = egui::Context::default();
    let mut view = MixerView::new(Rc::clone(&doc));
    let area = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 400.0));
    for events in crate::test_sweep::script(area, 18.0, true) {
        rack_frame(&ctx, &mut view, events);
    }
}

#[test]
fn the_mixer_answers_a_user_trying_everything() {
    sweep_mixer(true);
}

#[test]
fn the_compact_mixer_answers_a_user_trying_everything() {
    sweep_mixer(false);
}

fn sweep_mixer(full: bool) {
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Setup", |p| {
        let folder = routing::add_bus(p, "Folder");
        let a = p.add_track("A");
        let bus = p.add_track("Bus");
        let synth = p.add_track("Synth");
        routing::add_insert(p, Channel::Track(synth), "synth", Default::default());
        for id in ["eq", "compressor", "reverb"] {
            routing::add_insert(p, Channel::Track(a), id, Default::default());
        }
        routing::add_insert(p, Channel::Master, "maximizer", Default::default());
        let _ = routing::set_parent(p, a, Some(folder));
        let _ = routing::add_send(p, a, bus);
        let vca = routing::add_vca(p, "VCA");
        let _ = routing::set_vca(p, a, Some(vca));
    });
    let ctx = egui::Context::default();
    let mut view = MixerView::new(Rc::new(RefCell::new(doc)));
    view.full_strips = full;
    view.fader_height = 300.0;
    let area = Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0));
    for events in crate::test_sweep::script(area, 32.0, true) {
        frame(&ctx, &mut view, events);
    }
}

#[test]
fn every_kind_of_strip_draws_in_every_layout() {
    use audiostrada_core::console::{Console, ConsoleModel};
    let mut doc = Document::new(AppDirs::default());
    doc.history_mut().edit("Setup", |p| {
        let folder = routing::add_bus(p, "Folder");
        let a = p.add_track("A");
        let b = p.add_track("B");
        let bus = p.add_track("Bus");
        let synth = p.add_track("Synth");
        routing::add_insert(p, Channel::Track(synth), "synth", Default::default());
        for id in ["eq", "compressor", "channel", "reverb"] {
            routing::add_insert(p, Channel::Track(a), id, Default::default());
        }
        routing::add_insert(p, Channel::Master, "maximizer", Default::default());
        let _ = routing::set_parent(p, a, Some(folder));
        let _ = routing::set_parent(p, b, Some(folder));
        let _ = routing::add_send(p, a, bus);
        let _ = routing::add_send(p, b, bus);
        let vca = routing::add_vca(p, "VCA");
        let _ = routing::set_vca(p, a, Some(vca));
        let _ = routing::set_vca(p, b, Some(vca));
        p.console = Console {
            model: ConsoleModel::Iron,
            amount: 70.0,
        };
        if let Some(t) = p.track_mut(b) {
            t.console = Some(Console {
                model: ConsoleModel::Velvet,
                amount: 30.0,
            });
            t.mute = true;
            t.solo = true;
        }
    });
    let ids: Vec<_> = doc.project().tracks.iter().map(|t| t.id).collect();
    let doc = Rc::new(RefCell::new(doc));
    let ctx = egui::Context::default();
    for full in [true, false] {
        for compact in [false, true] {
            for height in [120.0, 400.0] {
                let mut view = MixerView::new(Rc::clone(&doc));
                view.full_strips = full;
                view.compact = compact;
                view.fader_height = height;
                for &t in ids.iter().take(3) {
                    doc.borrow_mut()
                        .select_track(t, crate::document::SelectMode::Toggle);
                }
                frame(&ctx, &mut view, vec![]);
                frame(&ctx, &mut view, vec![]);
            }
        }
    }
    // The console menus, for the project and for a track.
    let input = RawInput::default();
    ctx.run_ui(input, |ui| {
        crate::console_ui::console_menu(ui, &mut doc.borrow_mut());
        crate::console_ui::track_menu(ui, &mut doc.borrow_mut(), ids[2]);
        crate::console_ui::power_switch(ui, &mut doc.borrow_mut());
    })
    .drop_without_applying_deltas();
    assert!(crate::console_ui::stage_gains(&mut doc.borrow_mut(), -18.0) <= ids.len());
}

#[test]
fn a_list_with_midi_learn_stays_open() {
    let mut doc = Document::new(AppDirs::default());
    let ctx = egui::Context::default();
    let mut button = Rect::NOTHING;
    let mut frame = |events: Vec<Event>, button: &mut Rect| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            let response = egui::ComboBox::from_id_salt("note")
                .selected_text("1/8")
                .show_ui(ui, |ui| {
                    for i in 0..12 {
                        ui.label(i.to_string());
                    }
                })
                .response;
            super::learn_menu(
                &response,
                &mut doc,
                Channel::Master,
                &audiostrada_core::automation::AutomationTarget::Gain,
                (0.0, 1.0),
            );
            *button = response.rect;
        })
        .drop_without_applying_deltas();
    };
    frame(vec![], &mut button);
    let at = button.center();
    let click = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(at)], &mut button);
    frame(vec![click(true)], &mut button);
    frame(vec![click(false)], &mut button);
    frame(vec![], &mut button);
    assert!(
        egui::Popup::is_any_open(&ctx),
        "the list opened and stays open"
    );
}

#[test]
fn instruments_lead_their_track_layered_or_in_place_of_the_first() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let mut track = None;
    doc.borrow_mut().history_mut().edit("Setup", |p| {
        let t = p.add_track("Keys");
        routing::add_insert(p, Channel::Track(t), "eq", Default::default());
        track = Some(t);
    });
    let channel = Channel::Track(track.unwrap());
    let mut view = MixerView::new(Rc::clone(&doc));
    let effects = || {
        routing::inserts(doc.borrow().project(), channel)
            .iter()
            .map(|i| i.effect.clone())
            .collect::<Vec<_>>()
    };
    view.add_insert(&mut doc.borrow_mut(), channel, false, "synth", "Synth");
    assert_eq!(effects(), ["synth", "eq"], "first");
    let first = routing::inserts(doc.borrow().project(), channel)[0].id;
    // Another instrument is layered after those leading the track, before the effects.
    view.add_insert(&mut doc.borrow_mut(), channel, false, "drums", "Drums");
    assert_eq!(effects(), ["synth", "drums", "eq"], "layered");
    assert_eq!(
        routing::inserts(doc.borrow().project(), channel)[0].id,
        first
    );
    // "Change instrument…" replaces the first one.
    let Channel::Track(track) = channel else {
        unreachable!()
    };
    view.choose_instrument(track, true);
    view.add_insert(&mut doc.borrow_mut(), channel, false, "synth", "Synth");
    assert_eq!(effects(), ["synth", "drums", "eq"], "replaced, not added");
    assert_ne!(
        routing::inserts(doc.borrow().project(), channel)[0].id,
        first
    );
    // The next one is layered again.
    view.add_insert(&mut doc.borrow_mut(), channel, false, "synth", "Synth");
    assert_eq!(effects(), ["synth", "drums", "synth", "eq"]);
    view.add_insert(
        &mut doc.borrow_mut(),
        channel,
        false,
        "compressor",
        "Compressor",
    );
    assert_eq!(
        effects(),
        ["synth", "drums", "synth", "eq", "compressor"],
        "effects go last"
    );
}

#[test]
fn a_chain_adds_its_effects_with_their_settings() {
    let mut doc = Document::new(AppDirs::default());
    let (mut source, mut track) = (None, None);
    doc.history_mut().edit("Setup", |p| {
        let from = Channel::Track(p.add_track("Lead"));
        for (effect, params) in [
            ("eq", vec![]),
            ("compressor", vec![("ratio".to_owned(), 3.0)]),
            ("deesser", vec![]),
            ("reverb", vec![]),
        ] {
            routing::add_insert(p, from, effect, params.into_iter().collect());
        }
        (source, track) = (Some(from), Some(p.add_track("Vox")));
    });
    let channel = Channel::Track(track.unwrap());
    let vocal = crate::chains::Chain {
        name: "Vocal".into(),
        inserts: routing::inserts(doc.project(), source.unwrap()).to_vec(),
    };
    let added = super::apply_chain(&mut doc, (channel, false), &vocal);
    let inserts = routing::inserts(doc.project(), channel);
    assert_eq!(added.len(), 4);
    assert_eq!(inserts[1].effect, "compressor");
    assert_eq!(inserts[1].params["ratio"], 3.0);
    assert_eq!(
        doc.history_mut().undo().as_deref(),
        Some("Add chain Vocal"),
        "one undo step"
    );
}

#[test]
fn inserts_drag_to_another_strip_and_within_their_list() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let (mut a, mut b) = (None, None);
    let mut inserts = Vec::new();
    doc.borrow_mut().history_mut().edit("Setup", |p| {
        let (ta, tb) = (p.add_track("A"), p.add_track("B"));
        for effect in ["eq", "compressor"] {
            inserts.extend(routing::add_insert(
                p,
                Channel::Track(ta),
                effect,
                Default::default(),
            ));
        }
        (a, b) = (Some(ta), Some(tb));
    });
    let (a, b) = (a.unwrap(), b.unwrap());
    let mut view = MixerView::new(Rc::clone(&doc));
    let ctx = egui::Context::default();
    frame(&ctx, &mut view, vec![]);
    frame(&ctx, &mut view, vec![]);
    let effects = |t| {
        routing::inserts(doc.borrow().project(), Channel::Track(t))
            .iter()
            .map(|i| i.effect.clone())
            .collect::<Vec<_>>()
    };
    // Onto the other strip: a copy.
    let eq = rect(&format!("insert {}", inserts[0].0)).center();
    drag(
        &ctx,
        &mut view,
        eq,
        rect(&format!("strip {}", b.0)).center(),
        false,
    );
    assert_eq!(effects(b), ["eq"]);
    assert_eq!(effects(a), ["eq", "compressor"]);
    // Below the compressor: reordered.
    let below = rect(&format!("insert {}", inserts[1].0)).center() + vec2(0.0, 6.0);
    drag(&ctx, &mut view, eq, below, false);
    assert_eq!(effects(a), ["compressor", "eq"]);
}

#[test]
fn narrow_strips_line_up_on_both_sides_of_the_open_one() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let mut ids = Vec::new();
    doc.borrow_mut().history_mut().edit("Setup", |p| {
        ids = ["A", "B", "C"].map(|n| p.add_track(n)).to_vec();
    });
    let mut view = MixerView::new(Rc::clone(&doc));
    view.compact = true;
    view.expanded = Some(ids[1]);
    let ctx = egui::Context::default();
    for _ in 0..4 {
        frame(&ctx, &mut view, vec![]);
    }
    let (before, after) = (
        rect(&format!("room {}", ids[0].0)),
        rect(&format!("room {}", ids[2].0)),
    );
    assert_eq!(before.bottom(), after.bottom(), "{before:?} {after:?}");
    // Not pushed down to the open strip's fader: its top is much taller.
    assert!(before.bottom() < 300.0, "{before:?}");
    // And their faders reach as low as the open strip's.
    let strips = [0, 1, 2].map(|i| {
        let key = if i == 1 { "strip" } else { "narrow" };
        rect(&format!("{key} {}", ids[i].0))
    });
    for narrow in [strips[0], strips[2]] {
        assert!(
            (narrow.bottom() - strips[1].bottom()).abs() <= 1.0,
            "{strips:?}"
        );
    }
}

#[test]
fn a_compact_mixer_opens_the_strip_clicked() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let mut ids = Vec::new();
    doc.borrow_mut().history_mut().edit("Setup", |p| {
        ids = ["A", "B"].map(|n| p.add_track(n)).to_vec();
    });
    let mut view = MixerView::new(Rc::clone(&doc));
    view.compact = true;
    let ctx = egui::Context::default();
    frame(&ctx, &mut view, vec![]);
    frame(&ctx, &mut view, vec![]);
    let click = |view: &mut MixerView, at: Pos2| {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, view, vec![Event::PointerMoved(at)]);
        frame(&ctx, view, vec![button(true)]);
        frame(&ctx, view, vec![button(false)]);
        frame(&ctx, view, vec![]);
    };
    let narrow = rect(&format!("narrow {}", ids[1].0));
    assert!(narrow.width() < super::STRIP_WIDTH);
    click(
        &mut view,
        egui::pos2(narrow.center().x, narrow.top() + 60.0),
    );
    assert_eq!(view.expanded, Some(ids[1]));
    assert!(doc.borrow().is_track_selected(ids[1]));
    // Opened full width; a click on it folds it back.
    let full = rect(&format!("strip {}", ids[1].0));
    assert!(full.width() >= super::STRIP_WIDTH);
    click(&mut view, egui::pos2(full.center().x, full.top() + 8.0));
    assert_eq!(view.expanded, None);
}

#[test]
fn tracks_drag_to_a_new_place() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let mut ids = Vec::new();
    doc.borrow_mut().history_mut().edit("Setup", |p| {
        ids = ["A", "B", "C"].map(|n| p.add_track(n)).to_vec();
    });
    let mut view = MixerView::new(Rc::clone(&doc));
    let ctx = egui::Context::default();
    frame(&ctx, &mut view, vec![]);
    frame(&ctx, &mut view, vec![]);
    let names = || {
        doc.borrow()
            .project()
            .tracks
            .iter()
            .map(|t| t.name.clone())
            .collect::<Vec<_>>()
    };
    let plate = rect(&format!("plate {}", ids[0].0)).center();
    let c = rect(&format!("strip {}", ids[2].0));
    drag(
        &ctx,
        &mut view,
        plate,
        c.center() + vec2(c.width() / 4.0, 0.0),
        false,
    );
    assert_eq!(names(), ["B", "C", "A"]);
    // From the strip's background as well.
    let b = rect(&format!("strip {}", ids[1].0));
    let a = rect(&format!("strip {}", ids[0].0));
    drag(
        &ctx,
        &mut view,
        egui::pos2(b.center().x, b.top() + 8.0),
        a.center() + vec2(a.width() / 4.0, 0.0),
        false,
    );
    assert_eq!(names(), ["C", "A", "B"]);
}

#[test]
fn a_send_is_added_and_its_menu_opens_from_the_list_of_a_docked_strip() {
    let doc = Rc::new(RefCell::new(Document::new(AppDirs::default())));
    let mut id = super::TrackId(0);
    doc.borrow_mut()
        .history_mut()
        .edit("Setup", |p| id = p.add_track("A"));
    let mut view = MixerView::new(Rc::clone(&doc));
    view.detached = false;
    let ctx = egui::Context::default();
    // Too low a panel for the slots: the lists are behind buttons.
    let frame = |ctx: &egui::Context, view: &mut MixerView, events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 480.0))),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| view.show(ui))
            .drop_without_applying_deltas();
    };
    frame(&ctx, &mut view, vec![]);
    frame(&ctx, &mut view, vec![]);
    let click = |view: &mut MixerView, at: Pos2, button: PointerButton| {
        let event = |pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, view, vec![Event::PointerMoved(at)]);
        frame(&ctx, view, vec![event(true)]);
        frame(&ctx, view, vec![event(false)]);
        frame(&ctx, view, vec![]);
        frame(&ctx, view, vec![]);
    };
    let list = rect(&format!("list Sends {:?}", Channel::Track(id)));
    click(&mut view, list.center(), PointerButton::Primary);
    let add = rect(&format!("add send {}", id.0));
    click(&mut view, add.center(), PointerButton::Primary);
    assert!(super::menus::list_menu_open(&ctx));
    assert!(egui::Popup::is_any_open(&ctx), "the list stays under it");
    let bus = rect("new effect bus");
    click(&mut view, bus.center(), PointerButton::Primary);
    assert_eq!(doc.borrow().project().track(id).unwrap().sends.len(), 1);
    assert!(!super::menus::list_menu_open(&ctx));
    let send = rect(&format!("send {}", id.0));
    click(&mut view, send.center(), PointerButton::Secondary);
    assert!(super::menus::list_menu_open(&ctx));
    assert!(egui::Popup::is_any_open(&ctx));
}
