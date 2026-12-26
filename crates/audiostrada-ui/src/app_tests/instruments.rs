//! The instruments' own windows: a drum pattern written and arranged, the synth's modulations
//! and wavetables.

use eframe::egui::Key;

use super::*;

/// The editor of the first instrument of `track`.
fn editor(
    name: &str,
    track: &str,
) -> (
    Harness,
    audiostrada_core::TrackId,
    audiostrada_core::InsertId,
) {
    let mut h = Harness::with_song(name);
    h.act(Action::LayoutUncluttered);
    let track = named(&h.app.doc.borrow(), &[track])[0];
    let insert = h.project().track(track).unwrap().inserts[0].id;
    h.app
        .views
        .borrow_mut()
        .mixer
        .show_editor(Channel::Track(track), insert);
    h.settle();
    (h, track, insert)
}

fn pattern(h: &Harness, track: audiostrada_core::TrackId) -> audiostrada_core::Clip {
    h.project().track(track).unwrap().clips[0].clone()
}

#[test]
fn a_drum_pattern_is_started_from_a_rhythm_and_arranged_in_sections() {
    let (mut h, drums, _) = editor("drum-pattern", "Drums");
    h.click("Pattern");
    let mine = pattern(&h, drums).notes;
    h.choose(&["Rhythms  ▾", "Rock"]);
    let rhythm = h
        .texts
        .iter()
        .rev()
        .find(|t| t.0.contains(" BPM"))
        .unwrap()
        .0
        .clone();
    h.click(&rhythm);
    h.settle();
    let clip = pattern(&h, drums);
    assert_ne!(clip.notes, mine, "written over the pattern");
    assert!(h.last_step().unwrap().starts_with("Rhythm "));

    let names = |h: &Harness| {
        pattern(h, drums)
            .variation_names
            .into_values()
            .collect::<Vec<_>>()
    };
    let bars = pattern(&h, drums).variations.len();
    h.choose(&["+ Section  ▾", "Outro"]);
    h.settle();
    assert_eq!(pattern(&h, drums).variations.len(), bars + 1);
    assert_eq!(names(&h), ["Outro"]);
    h.choose(&["+ Section  ▾", "Bridge"]);
    h.settle();
    assert_eq!(names(&h).len(), 2);

    // A variation is named in its menu, by a usual name, a typed one, then its letter again.
    // The chips stand above the chain, which has the same names.
    let menu = |h: &mut Harness, name: &str| {
        let above = Rect::everything_above(h.place("Chain").y - 8.0);
        let chip = h.find_in(name, above).expect("the variation's chip");
        h.right_click_at(chip.center());
    };
    menu(&mut h, "Outro");
    h.click("Hook");
    h.settle();
    assert!(names(&h).contains(&"Hook".to_owned()), "{:?}", names(&h));
    menu(&mut h, "Bridge");
    let field = h.texts.iter().rposition(|t| t.0 == "Bridge").unwrap();
    let at = h.texts[field].1.center();
    h.click_at(at);
    h.write("Hook");
    h.press(Key::Enter);
    h.settle();
    assert!(
        names(&h).contains(&"Hook 2".to_owned()),
        "two are told apart"
    );
    menu(&mut h, "Hook 2");
    h.click("Back to its letter");
    h.settle();
    assert_eq!(names(&h), ["Hook"]);

    h.click("Hook");
    let before = pattern(&h, drums).notes.unwrap().len();
    h.click("Clear");
    let after = pattern(&h, drums).notes.unwrap().len();
    assert!(after < before, "{after} of {before}: its bar only");
    assert!(after > 0);
}

#[test]
fn a_drum_pattern_is_made_on_an_empty_track() {
    let (mut h, drums, _) = editor("drum-new-pattern", "Drums");
    h.app
        .doc
        .borrow_mut()
        .history_mut()
        .edit("Empty", |p| p.track_mut(drums).unwrap().clips.clear());
    h.click("Pattern");
    assert!(h.find("No MIDI clip on this track yet").is_some());
    h.click("New pattern");
    h.settle();
    let clip = pattern(&h, drums);
    assert!(clip.notes.unwrap().is_empty());
    h.act(Action::Undo);
    h.settle();
    h.choose(&["Rhythms  ▾", "Rock"]);
    let rhythm = h
        .texts
        .iter()
        .rev()
        .find(|t| t.0.contains(" BPM"))
        .unwrap()
        .0
        .clone();
    h.click(&rhythm);
    h.settle();
    assert!(!pattern(&h, drums).notes.unwrap().is_empty());
}

#[test]
fn a_synth_plays_a_wavetable_of_its_own_and_shows_it() {
    let (mut h, keys, synth) = editor("synth-wavetable", "Keys");
    let channel = Channel::Track(keys);
    let param = |h: &Harness, id: &str| {
        let project = h.project();
        let insert = routing::find_insert(&project, channel, synth).unwrap();
        insert.params.get(id).copied().unwrap_or(0.0)
    };
    h.click("Oscillators");
    h.settle();
    h.click("Play it on oscillator 1");
    h.settle();
    assert_eq!(param(&h, "wave"), audiostrada_dsp::synth::WAVETABLE as f32);
    assert!(h.find("No file loaded").is_some());

    let wav = h.dir.join("table.wav");
    let frames = 2048 * 4;
    let wave = (0..frames).map(|i| {
        let t = i as f32 / 2048.0;
        (t * std::f32::consts::TAU * (1.0 + t.floor())).sin()
    });
    write_wav(&wav, &AudioData::new(vec![wave.collect()], 48_000)).unwrap();
    let slot = audiostrada_dsp::info("synth").unwrap().files[0].id;
    let loaded = h
        .app
        .doc
        .borrow_mut()
        .set_effect_file(channel, synth, slot, Some(&wav));
    loaded.unwrap();
    h.app.doc.borrow_mut().history_mut().edit("Table", |p| {
        let table = audiostrada_dsp::wavetable::LOADED as f32;
        routing::set_insert_param(p, channel, synth, "osc1_table", table);
    });
    h.settle();
    assert!(h.find("table").is_some(), "its name");
    h.click("Remove");
    h.settle();
    assert!(h.find("No file loaded").is_some());
}

#[test]
fn a_knob_of_the_synth_is_modulated_from_its_menu() {
    let (mut h, keys, synth) = editor("synth-modulation", "Keys");
    let routed = |h: &Harness| {
        let project = h.project();
        let insert = routing::find_insert(&project, Channel::Track(keys), synth).unwrap();
        let sources = insert
            .params
            .iter()
            .filter(|(k, v)| k.ends_with("_source") && **v > 0.0);
        sources.count()
    };
    h.click("Filter and envelope");
    h.settle();
    let before = routed(&h);
    let knob = h.place("Cutoff") + vec2(0.0, 28.0);
    for expected in [before + 1, before] {
        h.right_click_at(knob);
        h.choose(&["Modulate by", "LFO 2"]);
        h.settle();
        assert_eq!(routed(&h), expected);
    }
    h.right_click_at(knob);
    h.choose(&["Modulate by", "LFO 2"]);
    h.click("Modulation");
    h.settle();
    h.click("✕");
    h.settle();
    assert_eq!(routed(&h), before, "removed from the list of routings");
}

#[test]
fn the_first_start_is_walked_through_to_its_layout() {
    let mut h = Harness::new("setup-walk");
    h.act(Action::Setup);
    h.settle();
    h.click("Studio gray");
    assert_eq!(h.app.prefs.theme, crate::ui_prefs::ThemeChoice::Studio);
    for _ in 0..3 {
        h.click("Next");
        h.settle();
    }
    assert!(h.find("ONE SCREEN").is_some());
    h.click("Back");
    h.settle();
    assert!(h.find("ONE SCREEN").is_none());
    h.click("Next");
    h.settle();
    h.try_every_new_control(|_| {});
    h.click("Uncluttered");
    h.click("Finish");
    h.settle();
    assert!(!h.app.setup.is_open());
    assert!(!layout::is_visible(&h.app.tree, Pane::Browser));
}

#[test]
fn the_steps_and_the_bars_of_a_pattern_are_edited_from_their_menus() {
    let (mut h, drums, _) = editor("drum-steps", "Drums");
    h.click("Pattern");
    h.settle();
    let notes = |h: &Harness| pattern(h, drums).notes.unwrap();
    let kicks = |h: &Harness| {
        let notes = notes(h);
        notes
            .iter()
            .filter(|n| n.key == 36)
            .copied()
            .collect::<Vec<_>>()
    };
    let chain = |h: &Harness| pattern(h, drums).variations;
    // The kick on the second beat, where nothing plays yet.
    let row = Rect::everything_below(h.place("Chain").y + 12.0);
    let kick = h.find_in("Kick", row).expect("the kick's row");
    let beat = h.find_in("2", row).expect("the second beat");
    let step = Pos2::new(beat.center().x, kick.center().y);
    h.app.doc.borrow_mut().history_mut().edit("Empty", |p| {
        let clip = p.track(drums).unwrap().clips[0].id;
        audiostrada_core::edit::set_notes(p, clip, Vec::new());
    });
    h.settle();
    h.right_click_at(step);
    h.click("×3");
    let roll: Vec<u64> = kicks(&h).iter().map(|n| n.start).collect();
    assert_eq!(
        roll,
        [24_000, 26_000, 28_000],
        "three hits in the sixteenth"
    );
    h.choose(&["×1", "25 %", "Accent"]);
    let one = kicks(&h);
    assert_eq!(
        (one.len(), one[0].probability, one[0].velocity),
        (1, 25, 127)
    );
    h.click("On");
    assert_eq!(kicks(&h).len(), 2, "a flam");
    h.click("Remove the step");
    h.settle();
    assert!(kicks(&h).is_empty());
    h.click_at(step);
    assert_eq!(kicks(&h).len(), 1, "a click sets it");

    h.click("+ B");
    h.settle();
    assert_eq!(chain(&h), [0, 1]);
    h.click("+ C");
    h.settle();
    assert_eq!(chain(&h), [0, 1, 3]);
    // Bars added at the end repeat the chain.
    let line = |h: &Harness| Rect::from_center_size(h.place("Chain"), vec2(2000.0, 18.0));
    let count = h.find_in("3", line(&h)).expect("the bars").center();
    h.double_click_at(count);
    h.write("6");
    h.press(Key::Enter);
    h.settle();
    assert_eq!(chain(&h), [0, 1, 3, 0, 1, 3]);
    assert_eq!(pattern(&h, drums).length, 6 * 96_000);
    assert_eq!(kicks(&h).len(), 6);

    let bar = h.find_in("B", line(&h)).expect("the last B").center();
    h.right_click_at(bar);
    h.click("New: Fill");
    h.settle();
    assert_eq!(chain(&h), [0, 1, 3, 0, 2, 3]);
    let swing = h.place("50.0");
    h.double_click_at(swing);
    h.write("66");
    h.press(Key::Enter);
    h.settle();
    assert_eq!(h.last_step().as_deref(), Some("Swing"));
}
