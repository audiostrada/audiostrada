//! The mixer's menus: groups, snapshots, buses and sends, checked by what they do to the mix.

use eframe::egui::Key;

use super::*;

/// The song being mixed, the mixer in front, with one of its tracks selected.
fn mixer(name: &str, track: &str) -> (Harness, audiostrada_core::TrackId) {
    let mut h = sweeps::mix(name);
    h.act(Action::LayoutClassic);
    let track = named(&h.app.doc.borrow(), &[track])[0];
    h.app.doc.borrow_mut().set_track_selection(vec![track]);
    h.settle();
    (h, track)
}

#[test]
fn a_group_is_made_renamed_changed_and_deleted_in_its_menu() {
    let (mut h, tone) = mixer("groups-menu", "tone");
    h.click("Groups");
    h.click("Group selected tracks");
    let groups = h.project().groups;
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[1].tracks, [tone]);
    h.click("Group 2");
    h.write("Voices");
    assert_eq!(h.project().groups[1].name, "Voices", "the menu stays open");
    // The first of its ticks, right of the name: the group itself.
    let on = h.find("On").unwrap().center().x;
    let row = h.place("Voices").y;
    h.click_at(Pos2::new(on, row));
    assert!(!h.project().groups[1].active);
    h.click_at(
        h.find_in("Delete", Rect::everything_below(row - 8.0))
            .unwrap()
            .center(),
    );
    assert_eq!(h.project().groups.len(), 1);
    h.click("Add selected");
    assert!(h.project().groups[0].tracks.contains(&tone));
    h.click("Groups on");
    assert!(h.project().groups_off);
    h.press(Key::Escape);
    assert!(h.find("Groups (off)").is_some());
}

#[test]
fn a_snapshot_is_saved_renamed_and_recalled_in_its_menu() {
    let (mut h, tone) = mixer("snapshots-menu", "tone");
    let set = |h: &mut Harness, db: f32| {
        let mut doc = h.app.doc.borrow_mut();
        doc.history_mut()
            .edit("Level", |p| p.track_mut(tone).unwrap().gain_db = db);
    };
    set(&mut h, -5.0);
    h.click("Snapshots");
    let field = h.place("Save snapshot") - vec2(120.0, 0.0);
    h.click_at(field);
    h.write("Loud");
    h.click("Save snapshot");
    let snapshots = h.project().snapshots;
    assert_eq!(snapshots.len(), 3);
    assert_eq!(snapshots[2].name, "Loud");
    set(&mut h, -20.0);
    h.click("Loud");
    assert_eq!(h.project().track(tone).unwrap().gain_db, -5.0, "recalled");

    let row = h.place("Loud").y;
    let line = Rect::everything_below(row - 8.0);
    h.click_at(h.find_in("Rename", line).unwrap().center());
    h.write("Louder");
    h.press(Key::Enter);
    assert_eq!(h.project().snapshots[2].name, "Louder");
    set(&mut h, 3.0);
    h.click_at(h.find_in("Update", line).unwrap().center());
    set(&mut h, 0.0);
    h.click("Louder");
    assert_eq!(h.project().track(tone).unwrap().gain_db, 3.0, "updated");
    h.click_at(h.find_in("✕", line).unwrap().center());
    assert_eq!(h.project().snapshots.len(), 2);
}

/// The same with the mixer alone, its strips tall enough to show every slot.
fn full_mixer(name: &str, track: &str) -> (Harness, audiostrada_core::TrackId) {
    let (mut h, track) = mixer(name, track);
    for pane in [Pane::Timeline, Pane::Browser, Pane::Inspector] {
        layout::set_visible(&mut h.app.tree, pane, false);
    }
    h.settle();
    (h, track)
}

/// Where a slot of the mixer is.
fn slot(name: &str, id: u64) -> Pos2 {
    crate::mixer::slot(&format!("{name} {id}")).center()
}

#[test]
fn a_send_is_set_in_its_window() {
    let (mut h, tone) = full_mixer("send-window", "Keys");
    let sends = |h: &Harness| h.project().track(tone).unwrap().sends.clone();
    let room = sends(&h)[0].target;
    h.click_at(slot("send", tone.0));
    h.settle();
    assert!(h.find("Send of Keys").is_some());
    h.click("Pre-fader");
    assert!(sends(&h)[0].pre_fader);
    h.click("Post-fader");
    assert!(!sends(&h)[0].pre_fader);
    h.click("Muted");
    assert!(sends(&h)[0].mute);
    let echo = named(&h.app.doc.borrow(), &["Echo"])[0];
    // The destination's list shows its name last, over the strips'.
    let field = h.find("Destination").unwrap();
    h.click_at(field.right_center() + vec2(160.0, 0.0));
    h.click("Echo");
    assert_eq!(sends(&h)[0].target, echo);
    h.settle();
    assert!(h.find("Send of Keys").is_some(), "the window follows it");
    h.click("Remove the send");
    assert!(sends(&h).is_empty());
    assert!(h.find("Send of Keys").is_none());
    h.act(Action::Undo);
    h.act(Action::Undo);
    assert_eq!(sends(&h)[0].target, room);
}

#[test]
fn a_send_answers_its_modifiers_its_menu_and_the_wheel() {
    let (mut h, keys) = full_mixer("send-slot", "Keys");
    let sends = |h: &Harness| h.project().track(keys).unwrap().sends.clone();
    let at = slot("send", keys.0);
    let before = sends(&h)[0].clone();
    h.holding(egui::Modifiers::SHIFT, |h| h.click_at(at));
    assert!(sends(&h)[0].mute);
    h.right_click_at(at);
    h.click("Unmute");
    assert!(!sends(&h)[0].mute);
    h.right_click_at(at);
    h.click("Pre-fader");
    assert!(sends(&h)[0].pre_fader);
    h.scroll(at, 50.0);
    assert!(sends(&h)[0].gain_db > before.gain_db, "the wheel raises it");
    h.holding(egui::Modifiers::COMMAND, |h| h.click_at(at));
    assert!(sends(&h).is_empty());
    h.click_at(slot("add send", keys.0));
    h.click("Echo");
    assert_eq!(sends(&h).len(), 1);
    h.right_click_at(slot("send", keys.0));
    h.click("Remove");
    assert!(sends(&h).is_empty());
}

#[test]
fn sends_and_inserts_are_dragged_onto_other_tracks() {
    let (mut h, tone) = full_mixer("send-drag", "tone");
    let [keys, drums] = named(&h.app.doc.borrow(), &["Keys", "Drums"])[..] else {
        panic!("the song has its tracks");
    };
    let sends = |h: &Harness, t| {
        let track = h.project().track(t).cloned().unwrap();
        track.sends.iter().map(|s| s.target).collect::<Vec<_>>()
    };
    let echo = named(&h.app.doc.borrow(), &["Echo"])[0];
    assert_eq!(sends(&h, tone).last(), Some(&echo));
    // The slot seen last is that of the last send.
    let last = slot("send", tone.0);
    h.drag(last, slot("send", keys.0));
    assert_eq!(sends(&h, keys)[0], echo, "copied before the send there");
    assert_eq!(sends(&h, tone).len(), 2);
    h.holding(egui::Modifiers::ALT, |h| {
        h.drag(last, slot("send", drums.0))
    });
    assert_eq!(sends(&h, drums)[0], echo);
    assert_eq!(sends(&h, tone).len(), 1, "moved");
    h.act(Action::Undo);
    h.settle();
    let first = slot("send", tone.0) - vec2(0.0, 20.0);
    h.drag(slot("send", tone.0), first);
    assert_eq!(sends(&h, tone)[0], echo, "set in another order");

    let inserts = |h: &Harness, t| {
        let list = h.project().track(t).unwrap().inserts.clone();
        let list = list.iter().filter(|i| i.effect != routing::STRIP);
        list.map(|i| (i.id, i.effect.clone())).collect::<Vec<_>>()
    };
    let [(eq, _), ..] = inserts(&h, tone)[..] else {
        panic!("an equalizer");
    };
    let (synth, _) = inserts(&h, keys)[0].clone();
    h.drag(
        slot("insert", eq.0),
        slot("insert", synth.0) + vec2(0.0, 6.0),
    );
    assert_eq!(inserts(&h, keys)[1].1, "eq", "copied after the synth");
    assert!(inserts(&h, tone).iter().any(|i| i.0 == eq));
}

#[test]
fn an_insert_answers_its_modifiers_and_its_menu() {
    let (mut h, tone) = full_mixer("insert-slot", "tone");
    let list = |h: &Harness| {
        let inserts = h.project().track(tone).unwrap().inserts.clone();
        inserts
            .into_iter()
            .filter(|i| i.effect != routing::STRIP)
            .collect::<Vec<_>>()
    };
    let eq = list(&h)[0].id;
    let at = slot("insert", eq.0);
    h.holding(egui::Modifiers::SHIFT, |h| h.click_at(at));
    assert!(list(&h)[0].bypass);
    h.right_click_at(at);
    h.click("Enable");
    assert!(!list(&h)[0].bypass);
    h.right_click_at(at);
    h.click("Move down");
    assert_eq!(list(&h)[1].id, eq);
    h.settle();
    h.right_click_at(slot("insert", eq.0));
    h.click("Move up");
    assert_eq!(list(&h)[0].id, eq);
    h.settle();
    h.right_click_at(slot("insert", eq.0));
    h.click("Replace…");
    h.settle();
    h.press(Key::Escape);
    h.settle();
    h.holding(egui::Modifiers::COMMAND, |h| {
        h.click_at(slot("insert", eq.0))
    });
    assert!(list(&h).iter().all(|i| i.id != eq));
}

/// The rack of `tone`, its panel in front.
fn rack(name: &str) -> (Harness, audiostrada_core::TrackId) {
    let (mut h, tone) = mixer(name, "tone");
    h.act(Action::RevealRack);
    h.settle();
    (h, tone)
}

#[test]
fn a_parallel_chain_is_worked_on_in_the_rack() {
    let (mut h, tone) = rack("rack-branches");
    let chain = |h: &Harness| {
        let inserts = h.project().track(tone).unwrap().inserts.clone();
        let chain = inserts.into_iter().find(|i| !i.branches.is_empty());
        chain.expect("the parallel chain")
    };
    let id = chain(&h).id;
    let lane = |b: usize| crate::mixer::slot(&format!("branch {} {b}", id.0));
    let inside = |h: &Harness, text: &str, b: usize| {
        let found = h.find_in(text, lane(b));
        let found = found.unwrap_or_else(|| panic!("no {text} in branch {b}: {:?}", h.texts));
        found.center()
    };
    h.app.doc.borrow_mut().history_mut().edit("Branch", |p| {
        while p
            .track(tone)
            .unwrap()
            .inserts
            .iter()
            .any(|i| i.id == id && i.branches.len() < 2)
        {
            routing::add_branch(p, Channel::Track(tone), id);
        }
    });
    h.settle();
    let count = chain(&h).branches.len();
    let name = chain(&h).branches[0].name.clone();
    h.right_click_at(inside(&h, &name, 0));
    let field = h.texts.iter().rev().find(|t| t.0 == name).unwrap().1;
    h.click_at(field.center());
    h.write("Crushed");
    assert_eq!(chain(&h).branches[0].name, "Crushed");
    h.press(Key::Escape);
    h.settle();

    h.click_at(inside(&h, "M", 0));
    assert!(chain(&h).branches[0].mute);
    h.click_at(inside(&h, "S", 0));
    assert!(chain(&h).branches[0].solo);

    // An effect put in a branch answers as those of the strip.
    h.app.doc.borrow_mut().history_mut().edit("Squash", |p| {
        for _ in 0..2 {
            let place = (Some((id, 0)), 0);
            routing::add_insert_at(p, Channel::Track(tone), place, "compressor").unwrap();
        }
    });
    h.settle();
    let inserts = |h: &Harness| chain(h).branches[0].inserts.clone();
    let head = |h: &Harness| inside(h, "Strada-Comp", 0);
    h.holding(egui::Modifiers::SHIFT, |h| h.click_at(head(h)));
    assert_eq!(inserts(&h).iter().filter(|i| i.bypass).count(), 1);
    h.holding(egui::Modifiers::COMMAND, |h| h.click_at(head(h)));
    assert_eq!(inserts(&h).len(), 1);
    h.settle();
    h.right_click_at(head(&h));
    h.click("Remove");
    assert!(inserts(&h).is_empty());
    h.settle();
    assert!(h.find_in("dry signal", lane(0)).is_some());

    h.right_click_at(inside(&h, "Crushed", 0));
    h.click("Remove the branch");
    assert_eq!(chain(&h).branches.len(), count - 1);
}

/// The plugin built with the tests, alone on `track`.
pub(super) fn test_plugin(
    h: &mut Harness,
    track: audiostrada_core::TrackId,
) -> audiostrada_core::InsertId {
    let library =
        audiostrada_test_plugin::built_library().expect("the test plugin is built with the tests");
    std::fs::copy(library, h.dir.join("test-gain.clap")).unwrap();
    let database = audiostrada_plugins::scan::Database::of_folder(&h.dir);
    let mut plugin = None;
    {
        let mut doc = h.app.doc.borrow_mut();
        doc.set_plugins(database);
        doc.history_mut().edit("Plugin", |p| {
            p.track_mut(track).unwrap().inserts.clear();
            let key = "clap:com.audiostrada.test-gain";
            plugin = routing::add_insert(p, Channel::Track(track), key, Default::default());
        });
    }
    h.settle();
    plugin.unwrap()
}

#[test]
fn the_parameters_of_a_plugin_are_chosen_for_the_rack() {
    let (mut h, tone) = rack("rack-macros");
    let id = test_plugin(&mut h, tone);
    let insert = |h: &Harness| {
        let project = h.project();
        routing::find_insert(&project, Channel::Track(tone), id)
            .unwrap()
            .clone()
    };
    assert!(h.find("Right-click to put parameters here").is_some());
    h.right_click_at(h.place("Right-click to put parameters here"));
    h.click("Gain");
    assert_eq!(insert(&h).macros.len(), 1);
    h.press(Key::Escape);
    h.settle();
    assert!(h.find("Right-click to put parameters here").is_none());
    let knob = h.place("Gain") + vec2(0.0, 28.0);
    h.drag(knob, knob - vec2(0.0, 40.0));
    let key = insert(&h).macros[0].clone();
    assert!(insert(&h).params.contains_key(&key), "its knob sets it");
}

#[test]
fn takes_are_comped_by_hand_in_the_timeline() {
    let mut h = sweeps::mix("takes-by-hand");
    h.act(Action::LayoutUncluttered);
    let tone = named(&h.app.doc.borrow(), &["tone"])[0];
    h.app.doc.borrow_mut().history_mut().modify_unrecorded(|p| {
        p.track_mut(tone).unwrap().show_takes = true;
    });
    h.settle();
    let takes = h.project().track(tone).unwrap().takes.clone();
    let track = |h: &Harness| h.project().track(tone).unwrap().clone();
    let spot = |h: &Harness, take: usize, time: u64| {
        h.app.views.borrow().timeline.take_spot(tone, take, time)
    };
    let used =
        |h: &Harness, take: usize| audiostrada_core::edit::comp_sources(&track(h))[take].clone();
    let start = takes[1].clips[0].start;
    let (from, to) = (spot(&h, 1, start + 8_000), spot(&h, 1, start + 24_000));
    h.drag(from, to);
    assert_eq!(h.last_step().as_deref(), Some("Comp takes"));
    let played: u64 = used(&h, 1).iter().map(|r| r.1 - r.0).sum();
    assert!(
        (1..40_000).contains(&played),
        "{played}: a part of it, to the grid"
    );
    // A click takes the whole of it, its button too.
    h.click_at(spot(&h, 2, takes[2].clips[0].start + 10_000));
    h.settle();
    assert_eq!(h.last_step().as_deref(), Some("Comp take"));
    assert!(!used(&h, 2).is_empty());
    let y = spot(&h, 0, 0).y;
    let row = Rect::from_x_y_ranges(0.0..=1600.0, y - 18.0..=y + 18.0);
    h.click_at(h.find_in("✕", row).unwrap().center());
    h.settle();
    assert_eq!(track(&h).takes.len(), takes.len() - 1);
}

#[test]
fn the_other_outputs_of_a_plugin_get_strips_of_their_own() {
    let (mut h, tone) = full_mixer("plugin-outputs", "tone");
    let id = test_plugin(&mut h, tone);
    let count = h.project().tracks.len();
    h.right_click_at(slot("insert", id.0));
    h.click("Outputs");
    // The menu stays as it is while the plugin starts again with this output.
    h.click("Aux");
    h.click("Mono (mono)");
    h.settle();
    let outputs = |h: &Harness| {
        let project = h.project();
        let own = project
            .tracks
            .iter()
            .filter_map(|t| Some((t, t.plugin_output?)));
        own.filter(|(_, o)| o.insert == id)
            .map(|(t, o)| (t.name.clone(), o.stereo))
            .collect::<Vec<_>>()
    };
    assert_eq!(h.project().tracks.len(), count + 2);
    assert_eq!(
        outputs(&h),
        [("Aux".to_owned(), true), ("Mono".to_owned(), false)]
    );
    h.click("Aux");
    h.settle();
    h.press(Key::Escape);
    h.press(Key::Escape);
    // Its window, then its automation written from there.
    h.app
        .views
        .borrow_mut()
        .mixer
        .show_editor(Channel::Track(tone), id);
    h.settle();
    assert!(h.find("Gain").is_some());
}

#[test]
fn the_master_is_automated_from_its_header() {
    let mut h = sweeps::mix("master-lanes");
    h.act(Action::LayoutUncluttered);
    if h.find("Master").is_none() {
        h.click("Master track");
        h.settle();
    }
    let lanes = |h: &Harness| {
        let master = h.project().master;
        master.automation.iter().filter(|l| l.visible).count()
    };
    let before = lanes(&h);
    // Its button for lanes, right of its name.
    let row = Rect::from_center_size(h.place("Master"), vec2(400.0, 20.0));
    let button = h.find_in("+", row).expect("a button to add a lane");
    h.click_at(button.center());
    h.settle();
    let threshold = h
        .texts
        .iter()
        .rev()
        .find(|t| t.0.contains("Strada"))
        .unwrap()
        .0
        .clone();
    h.click(&threshold);
    h.settle();
    assert_eq!(lanes(&h), before + 1);
    assert_eq!(h.last_step().as_deref(), Some("Add automation lane"));
    h.click("✕");
    h.settle();
    assert_eq!(lanes(&h), before);
}

#[test]
fn agents_read_a_plugin_and_choose_the_outputs_heard() {
    use serde_json::json;
    let (mut h, tone) = rack("agent-plugin");
    let id = test_plugin(&mut h, tone);
    let call = |name: &str, args: serde_json::Value| {
        crate::control::call_tool(&mut h.app.doc.borrow_mut(), true, name, &args)
    };
    let insert = json!({"track": tone.0, "insert": id.0});
    let params = call("plugin_params", insert.clone()).unwrap();
    let gain = &params[0];
    assert_eq!(gain["name"], "Gain");
    assert!(
        gain["value"].is_number() && gain["text"].is_string(),
        "{gain}"
    );
    let outputs = call("plugin_outputs", insert.clone()).unwrap();
    let names: Vec<_> = outputs.as_array().unwrap().iter().collect();
    assert!(names.len() >= 2, "{outputs}");
    let second = names[1]["name"].clone();
    let mut heard = insert.clone();
    heard["heard"] = json!([second]);
    let outputs = call("plugin_outputs", heard.clone()).unwrap();
    assert!(outputs[1]["bus"].is_number(), "{outputs}");
    heard["heard"] = json!(["Nothing"]);
    assert!(call("plugin_outputs", heard).is_err());
}

#[test]
fn a_strip_is_renamed_on_its_plate_and_routed_under_its_fader() {
    let (mut h, tone) = full_mixer("strip-plate", "tone");
    let track = |h: &Harness| h.project().track(tone).unwrap().clone();
    let plate = slot("plate", tone.0);
    h.double_click_at(plate);
    h.write("Lead");
    h.press(Key::Enter);
    assert_eq!(track(&h).name, "Lead");
    h.settle();
    h.double_click_at(slot("plate", tone.0));
    h.write("Nothing");
    h.press(Key::Escape);
    assert_eq!(track(&h).name, "Lead", "Escape leaves it");
    let strip = crate::mixer::slot(&format!("strip {}", tone.0));
    let polarity = h.find_in("Ø", strip).unwrap().center();
    h.click_at(polarity);
    assert!(track(&h).invert);
    h.drag(polarity - vec2(24.0, 0.0), polarity + vec2(16.0, 0.0));
    assert!(track(&h).trim_db > 0.5, "{}", track(&h).trim_db);
    let out = h.find_in("OUT", strip).unwrap().center();
    h.click_at(out + vec2(30.0, 0.0));
    let room = named(&h.app.doc.borrow(), &["Room"])[0];
    h.click("Room  (0)");
    assert_eq!(track(&h).parent, Some(room));
}

#[test]
fn the_lists_of_a_docked_strip_open_beside_its_fader() {
    let (mut h, tone) = mixer("strip-lists", "tone");
    let list = |what: &str| crate::mixer::slot(&format!("list {what} Track({tone:?})")).center();
    h.click_at(list("Inserts"));
    h.settle();
    assert!(h.find("+ Add an effect or a plugin").is_some());
    let eq = |h: &Harness| {
        let inserts = h.project().track(tone).unwrap().inserts.clone();
        inserts.into_iter().find(|i| i.effect == "eq").unwrap()
    };
    let at = slot("insert", eq(&h).id.0);
    h.holding(egui::Modifiers::SHIFT, |h| h.click_at(at));
    assert!(eq(&h).bypass);
    h.press(Key::Escape);
    h.settle();
    h.click_at(list("Sends"));
    h.settle();
    assert!(h.find("Sends: 2").is_some());
}

/// Chooses `sound` in the browser opened by `item`, in the menu of the first effect of `track`;
/// its effects before and after.
fn choose_from_slot(name: &str, track: &str, item: &str, sound: &str) -> [Vec<String>; 2] {
    let (mut h, track) = full_mixer(name, track);
    let effects = |h: &Harness| -> Vec<String> {
        let inserts = h.project().track(track).unwrap().inserts.clone();
        inserts.into_iter().map(|i| i.effect).collect()
    };
    let before = effects(&h);
    let inserts = h.project().track(track).unwrap().inserts.clone();
    let first = inserts.iter().find(|i| i.effect != routing::STRIP).unwrap();
    h.right_click_at(slot("insert", first.id.0));
    h.click(item);
    h.settle();
    h.double_click_at(h.place(sound));
    h.settle();
    [before, effects(&h)]
}

#[test]
fn the_instrument_of_a_track_is_changed_or_layered_from_its_slot() {
    let [before, changed] = choose_from_slot(
        "instrument-change",
        "Keys",
        "Change instrument…",
        "Strada-Reed",
    );
    assert_eq!(changed.len(), before.len(), "{changed:?}");
    assert_ne!(changed[0], before[0]);
    let [before, layered] = choose_from_slot(
        "instrument-layer",
        "Keys",
        "Add an instrument…",
        "Strada-Reed",
    );
    assert_eq!(layered[0], before[0]);
    assert_eq!(layered[1], changed[0], "both play");
}

#[test]
fn an_effect_is_replaced_where_it_stands() {
    let [before, after] = choose_from_slot("insert-replace", "tone", "Replace…", "Strada-Comp");
    assert_eq!(after.len(), before.len());
    let changed: Vec<_> = before.iter().zip(&after).filter(|(a, b)| a != b).collect();
    assert_eq!(changed.len(), 1, "{before:?} {after:?}");
    assert_eq!(changed[0].0, "eq");
}

#[test]
fn an_effect_of_the_master_is_moved_to_monitoring_and_back() {
    let (mut h, _) = full_mixer("master-monitor", "tone");
    let limiter = |h: &Harness| {
        let inserts = h.project().master.inserts.clone();
        let found = inserts.into_iter().find(|i| i.effect == "limiter");
        found.expect("the limiter")
    };
    let id = limiter(&h).id;
    h.right_click_at(slot("insert", id.0));
    h.click("Move to monitoring only");
    assert!(limiter(&h).monitor);
    h.settle();
    h.right_click_at(slot("insert", id.0));
    h.click("Move to the mix (exported)");
    assert!(!limiter(&h).monitor);
}

#[test]
fn plugins_are_filtered_filed_and_starred_in_the_effect_browser() {
    use audiostrada_plugins::{Format, PluginDescriptor};
    let (mut h, track) = full_mixer("effect-browser", "tone");
    let mut plugins = Database::default();
    for (name, vendor) in [("Zebra Verb", "Zoo"), ("Lion Squeeze", "Savanna")] {
        let path = h.dir.join(format!("{name}.clap"));
        let plugin = PluginDescriptor {
            format: Format::Clap,
            id: name.to_owned(),
            name: name.to_owned(),
            vendor: vendor.to_owned(),
            version: "1.0".to_owned(),
            path: path.clone(),
            instrument: false,
            tags: Vec::new(),
        };
        plugins.record(Format::Clap, path, Ok(vec![plugin]));
    }
    h.app.doc.borrow_mut().set_plugins(plugins.clone());
    // A scan goes on meanwhile, until told.
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let progress = Arc::default();
    let scan = std::thread::spawn(move || {
        let _ = ended.recv();
        plugins
    });
    h.app.scan_quiet = false;
    h.app.plugin_scan = Some((scan, progress));
    let inserts = h.project().track(track).unwrap().inserts.clone();
    let eq = inserts.iter().find(|i| i.effect == "eq").unwrap().id;
    h.right_click_at(slot("insert", eq.0));
    h.click("Replace…");
    h.settle();
    assert!(h.find("Looking for plugins…").is_some());
    end.send(()).unwrap();
    h.wait("the scan", |h| h.app.plugin_scan.is_none());
    h.settle();
    assert!(h.find("Looking for plugins…").is_none());

    let ours = |h: &Harness| {
        h.texts
            .iter()
            .filter(|t| t.0.starts_with("Strada-"))
            .count()
    };
    let all = ours(&h);
    h.click("CLAP");
    h.settle();
    assert!(h.find("Zebra Verb").is_some() && h.find("Lion Squeeze").is_some());
    assert!(ours(&h) < all, "of another format");
    h.click("Vendor");
    h.click("Savanna");
    h.settle();
    assert!(h.find("Zebra Verb").is_none());
    let card = h.place("Lion Squeeze");
    h.right_click_at(card);
    h.click("Automatic");
    h.settle();
    let filed = || crate::plugin_categories::load();
    let key = "clap:Lion Squeeze";
    assert!(!filed().contains_key(key));
    h.right_click_at(card);
    let family = Rect::everything_right_of(card.x);
    let at = h.find_in("Stereo", family).expect("a family").center();
    h.click_at(at);
    h.settle();
    assert_eq!(filed().get(key).map(String::as_str), Some("Stereo"));
    h.press(egui::Key::Escape);
}

#[test]
fn the_global_bypass_is_heard_as_loud_as_the_mix_and_follows_it() {
    let mut h = Harness::with_song("matched-bypass");
    let gap = |h: &Harness| h.app.doc.borrow().matched_bypass().0;
    let song = |p: &audiostrada_core::Project| Some(p.tracks.iter().find(|t| t.name == "tone")?.id);
    h.wait("the song imported", |h| song(&h.project()).is_some());
    let edit = |h: &Harness, gain: f32| {
        h.app.doc.borrow_mut().history_mut().edit("Setup", |p| {
            // The imported song alone, then louder through its effect.
            let song = song(p).unwrap();
            p.tracks.retain(|t| t.id == song);
            p.all_fx_matched = true;
            let channel = Channel::Track(song);
            p.track_mut(song).unwrap().inserts.clear();
            let effect = routing::add_insert(p, channel, "utility", Default::default());
            routing::set_insert_param(p, channel, effect.unwrap(), "gain", gain);
        });
    };
    edit(&h, 6.0);
    h.wait("the two measures", |h| gap(h).is_some());
    let first = gap(&h).unwrap();
    assert!((first - 6.0).abs() < 0.3, "{first}");
    // Measured again, from the renders before.
    edit(&h, -4.0);
    h.wait("the new measures", |h| {
        gap(h).is_some_and(|g| (g + 4.0).abs() < 0.3)
    });
}
