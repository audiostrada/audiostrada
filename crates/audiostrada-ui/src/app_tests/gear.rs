//! The drum trigger's own sounds and the guitar rig's pedals.

use eframe::egui::{Key, Modifiers};

use super::*;
use crate::dialogs::tests::will_answer;

/// A drum hit every half second at `pitch` Hz, on a track named `track`, and its trigger.
fn trigger(name: &str, track: &str, pitch: f32) -> (Harness, Channel, audiostrada_core::InsertId) {
    let mut h = Harness::new(name);
    let wav = h.dir.join(format!("{track}.wav"));
    write_wav(&wav, &AudioData::new(vec![hits(pitch, 192_000)], 48_000)).unwrap();
    h.app.doc.borrow_mut().import(&[wav]);
    h.wait("the hits imported", |h| {
        let project = h.project();
        project.tracks.iter().any(|t| !t.clips.is_empty())
    });
    let channel = Channel::Track(h.project().tracks[0].id);
    let mut insert = None;
    h.app.doc.borrow_mut().history_mut().edit("Trigger", |p| {
        insert = routing::add_insert(p, channel, "trigger", Default::default());
    });
    h.act(Action::LayoutUncluttered);
    let insert = insert.unwrap();
    h.app.views.borrow_mut().mixer.show_editor(channel, insert);
    h.settle();
    (h, channel, insert)
}

fn hits(pitch: f32, frames: usize) -> Vec<f32> {
    let hit = |i: usize| {
        let t = (i % 24_000) as f32 / 48_000.0;
        (t * pitch * std::f32::consts::TAU).sin() * (-t * 18.0).exp() * 0.8
    };
    (0..frames).map(hit).collect()
}

fn insert(
    h: &Harness,
    channel: Channel,
    id: audiostrada_core::InsertId,
) -> audiostrada_core::Insert {
    routing::find_insert(&h.project(), channel, id)
        .unwrap()
        .clone()
}

#[test]
fn a_sound_of_ones_own_joins_the_triggers_list_and_leaves_it() {
    let (mut h, channel, id) = trigger("trigger-own", "Kick", 60.0);
    let sound = h.dir.join("Boom.wav");
    write_wav(&sound, &AudioData::new(vec![hits(50.0, 20_000)], 48_000)).unwrap();
    h.click("+");
    h.settle();
    assert!(h.find("No file yet").is_some());
    will_answer(sound);
    h.click("Choose a file…");
    h.settle();
    assert!(h.find("Boom").is_some(), "named after its file");
    h.click("Listen");
    h.click("Add");
    h.settle();
    let now = insert(&h, channel, id);
    assert!(
        now.files.values().any(|f| f.ends_with("Boom.wav")),
        "{:?}",
        now.files
    );
    let own = now.params["kick"];
    assert!(h.find("Your sound").is_some());

    // Back to a built-in sound, then to one's own, then off the list.
    let first = h.place("Your sound") - vec2(300.0, 20.0);
    h.click_at(first);
    h.settle();
    assert_ne!(insert(&h, channel, id).params["kick"], own);
    let card = h.place("Boom");
    h.click_at(card);
    h.settle();
    assert_eq!(insert(&h, channel, id).params["kick"], own);
    h.right_click_at(card);
    h.click("Take off the list");
    h.settle();
    let list = crate::config_dir()
        .unwrap()
        .join("audiostrada/trigger_sounds.json");
    assert_eq!(std::fs::read_to_string(list).unwrap(), "[]");
    assert!(
        h.find("File of this project").is_some(),
        "it still plays here"
    );
}

#[test]
fn a_trigger_is_tuned_to_the_drum_of_its_track() {
    let (mut h, channel, id) = trigger("trigger-tune", "Bass drum", 62.0);
    h.app.doc.borrow_mut().history_mut().edit("Match", |p| {
        routing::set_insert_param(p, channel, id, "match", 1.0);
    });
    h.settle();
    let tune = |h: &Harness| {
        insert(h, channel, id)
            .params
            .get("tune")
            .copied()
            .unwrap_or(0.0)
    };
    let found = tune(&h);
    assert!(found != 0.0 && found.abs() <= 6.0, "{found}");
    // Another sound: tuned again.
    h.app.doc.borrow_mut().history_mut().edit("Sound", |p| {
        routing::set_insert_param(p, channel, id, "kick", 3.0);
    });
    h.settle();
    assert_ne!(tune(&h), found);
    // Tuned by hand: let go.
    h.app.doc.borrow_mut().history_mut().edit("Tune", |p| {
        routing::set_insert_param(p, channel, id, "tune", 5.5);
    });
    h.settle();
    let now = insert(&h, channel, id);
    assert_eq!((now.params["match"], now.params["tune"]), (0.0, 5.5));
}

#[test]
fn an_unnamed_drum_is_told_by_its_sound() {
    for (pitch, kind) in [(55.0, 0.0), (200.0, 1.0)] {
        let (h, channel, _) = trigger("trigger-guess", "Audio 1", pitch);
        let doc = h.app.doc.borrow();
        let found = crate::trigger_editor::first_settings(&doc, channel);
        assert_eq!(found.get("kind"), Some(&kind), "{pitch} Hz");
    }
}

#[test]
fn the_pedals_of_a_rig_are_changed_moved_and_removed() {
    let mut h = Harness::new("rig-pedals");
    let mut rig = None;
    h.app.doc.borrow_mut().history_mut().edit("Rig", |p| {
        let channel = Channel::Track(p.add_track("Guitar"));
        let id = routing::add_insert(p, channel, "amp_rig", Default::default()).unwrap();
        for (slot, kind) in [("p1_type", 2.0), ("p2_type", 6.0), ("p3_type", 11.0)] {
            routing::set_insert_param(p, channel, id, slot, kind);
        }
        rig = Some((channel, id));
    });
    let (channel, id) = rig.unwrap();
    h.act(Action::LayoutUncluttered);
    h.app.views.borrow_mut().mixer.show_editor(channel, id);
    h.settle();
    let pedals = |h: &Harness| -> Vec<usize> {
        let params = insert(h, channel, id).params;
        let kind = |s: usize| params.get(&format!("p{s}_type")).copied().unwrap_or(0.0) as usize;
        (1..=6).map(kind).filter(|k| *k > 0).collect()
    };
    assert_eq!(pedals(&h), [2, 6, 11]);
    // From its name plate: the footswitch below, the pencil and the cross above.
    let plate = |h: &Harness, name: &str| h.place(name);
    let at = plate(&h, "Green Drive");
    let foot = h.controls();
    let foot = foot
        .iter()
        .rev()
        .find(|c| c.rect.size() == vec2(34.0, 34.0) && (c.rect.center().x - at.x).abs() < 2.0);
    let foot = foot.expect("its footswitch").rect.center();
    h.click_at(foot);
    assert_eq!(insert(&h, channel, id).params["p1_on"], 0.0);

    let icon = |h: &mut Harness, name: &str, from_right: usize| {
        h.move_to(h.place(name));
        h.settle();
        let at = h.place(name);
        let mut icons: Vec<Rect> = h.controls().iter().map(|c| c.rect).collect();
        icons.retain(|r| {
            r.size() == vec2(20.0, 20.0) && r.bottom() < at.y && (r.center().x - at.x).abs() < 80.0
        });
        icons.sort_by(|a, b| b.right().total_cmp(&a.right()));
        h.click_at(icons[from_right].center());
        h.settle();
    };
    icon(&mut h, "Green Drive", 1);
    h.click("Move right");
    h.settle();
    assert_eq!(pedals(&h), [6, 2, 11]);
    assert_eq!(
        insert(&h, channel, id).params["p2_on"],
        0.0,
        "with its switch"
    );
    icon(&mut h, "Reverb", 1);
    h.click("Tape Delay");
    h.settle();
    assert_eq!(pedals(&h), [6, 2, 10]);
    icon(&mut h, "Chorus", 0);
    assert_eq!(pedals(&h), [2, 10]);
    icon(&mut h, "Tape Delay", 1);
    h.click("Remove pedal");
    h.settle();
    assert_eq!(pedals(&h), [2]);
}

#[test]
fn captures_are_added_named_sorted_and_loaded_from_the_library() {
    let _alone = crate::test_net::alone();
    let mut h = Harness::new("rig-library");
    let mut rig = None;
    h.app.doc.borrow_mut().history_mut().edit("Rig", |p| {
        let channel = Channel::Track(p.add_track("Guitar"));
        let id = routing::add_insert(p, channel, "amp_rig", Default::default()).unwrap();
        rig = Some((channel, id));
    });
    let (channel, id) = rig.unwrap();
    h.act(Action::LayoutUncluttered);
    h.app.views.borrow_mut().mixer.show_editor(channel, id);
    h.settle();
    let capture = |make: &str, kind: &str| {
        let head = format!(
            r#"{{"metadata": {{"gear_make": "{make}", "gear_model": "One", "gear_type": "{kind}"}},"#
        );
        online::CAPTURE.replacen('{', &head, 1)
    };
    let amp = h.dir.join("clean.nam");
    std::fs::write(&amp, capture("Oldie", "amp")).unwrap();
    let pedal = h.dir.join("fuzz.nam");
    std::fs::write(&pedal, capture("Fuzzy", "pedal")).unwrap();

    h.click("All amps…");
    h.settle();
    h.click("My library");
    h.settle();
    let note = h.dir.join("note.nam");
    std::fs::write(&note, "nothing").unwrap();
    will_answer(vec![note]);
    h.click("Add captures…");
    h.settle();
    assert!(h.find("no NAM captures among these files").is_some());
    will_answer(vec![amp.clone(), pedal]);
    h.click("Add captures…");
    h.wait("the amp", |h| h.find("Oldie One").is_some());
    assert!(
        h.find("Fuzzy One").is_none(),
        "a pedal goes on the pedalboard"
    );

    let mut named = |keys: &[Key], old: &str, new: &str| {
        let card = h.place(old);
        h.right_click_at(card);
        h.click("Rename…");
        h.settle();
        h.holding(Modifiers::COMMAND, |h| h.press(Key::A));
        h.write("Mine");
        for key in keys {
            h.press(*key);
        }
        h.settle();
        assert!(h.find(new).is_some(), "{keys:?}");
        assert!(h.find("Rename:").is_none(), "{keys:?}");
    };
    named(&[Key::Escape], "Oldie One", "Oldie One");
    named(&[Key::Enter], "Oldie One", "Mine");
    let card = h.place("Mine");
    h.right_click_at(card);
    h.click("Add to favorites");
    h.settle();
    h.click("★ Favorites  1");
    h.settle();
    assert!(h.find("Mine").is_some());
    h.click("All  1");
    h.settle();
    h.click("Search");
    h.write("nothing like it");
    h.settle();
    assert!(h.find("Mine").is_none());
    h.holding(Modifiers::COMMAND, |h| h.press(Key::A));
    h.press(Key::Backspace);
    h.settle();
    h.click_at(h.place("Mine"));
    h.settle();
    let files = |h: &Harness| insert(h, channel, id).files;
    assert!(files(&h).contains_key("amp"));

    h.click("Effect captures…");
    h.settle();
    h.click("Fuzzy One");
    h.settle();
    assert!(files(&h).contains_key("pedal1"), "{:?}", files(&h));

    // One of a folder used where it is: hidden, its file kept.
    let folder = h.dir.join("mine");
    std::fs::create_dir_all(&folder).unwrap();
    let theirs = folder.join("lead.nam");
    std::fs::write(&theirs, capture("Loud", "amp")).unwrap();
    h.click("All amps…");
    h.settle();
    will_answer(folder);
    h.click("Add folder…");
    h.wait("the folder's", |h| h.find("Loud One").is_some());
    let card = h.place("Loud One");
    h.right_click_at(card);
    h.click("Hide (the files stay in their folder)");
    h.settle();
    assert!(h.find("Loud One").is_none() && theirs.exists());
    let card = h.place("Mine");
    h.right_click_at(card);
    h.choose(&["Category", "Effects"]);
    h.settle();
    assert!(h.find("All  0").is_some(), "no longer an amp");
    h.click("Close");
    h.click("Effect captures…");
    h.settle();
    let card = h.place("Fuzzy One");
    h.right_click_at(card);
    h.click("Delete from the library");
    h.wait("it gone", |h| h.find("All  1").is_some());
}

#[test]
fn a_cabinet_plays_an_impulse_of_ones_own() {
    let mut h = Harness::new("rig-impulse");
    let mut rig = None;
    h.app.doc.borrow_mut().history_mut().edit("Rig", |p| {
        let channel = Channel::Track(p.add_track("Guitar"));
        let id = routing::add_insert(p, channel, "amp_rig", Default::default()).unwrap();
        routing::set_insert_param(p, channel, id, "cab", 99.0);
        rig = Some((channel, id));
    });
    let (channel, id) = rig.unwrap();
    h.act(Action::LayoutUncluttered);
    h.app.views.borrow_mut().mixer.show_editor(channel, id);
    h.settle();
    let over = h.place("AMP AND CABINET");
    h.scroll(over, -4000.0);
    h.settle();
    let label = h.place("Load impulse…");
    let wav = h.dir.join("room.wav");
    let room = vec![1.0, 0.5, 0.25, 0.0];
    write_wav(&wav, &AudioData::new(vec![room], 48_000)).unwrap();
    will_answer(wav);
    h.click_at(label);
    h.settle();
    assert!(insert(&h, channel, id).files.contains_key("ir"));
}

#[test]
fn external_gear_says_what_it_lacks_until_it_is_plugged() {
    let mut h = Harness::new("gear-external");
    let mut gear = None;
    h.app.doc.borrow_mut().history_mut().edit("Gear", |p| {
        let channel = Channel::Track(p.add_track("Bass"));
        gear =
            routing::add_insert(p, channel, "hardware", Default::default()).map(|id| (channel, id));
    });
    let (channel, id) = gear.expect("its id");
    h.act(Action::LayoutUncluttered);
    h.app.views.borrow_mut().mixer.show_editor(channel, id);
    h.settle();
    let says = |h: &Harness, text: &str| h.texts.iter().any(|t| t.0.contains(text));
    assert!(says(&h, "Outputs 1-2 play the mix"));
    let config = StreamConfig {
        inputs: 4,
        outputs: 4,
        ..StreamConfig::default()
    };
    h.app.host.start(Some(BackendKind::Dummy), config);
    h.settle();
    assert!(says(&h, "Choose where the gear is plugged"));
    let set = |h: &mut Harness, values: &[(&str, f32)]| {
        h.app.doc.borrow_mut().history_mut().edit("Plugged", |p| {
            for (name, value) in values {
                routing::set_insert_param(p, channel, id, name, *value);
            }
        });
        h.settle();
    };
    set(&mut h, &[("output", 31.0), ("input", 31.0)]);
    assert!(
        says(&h, "does not have these outputs or inputs"),
        "{:?}",
        h.texts
    );
}
