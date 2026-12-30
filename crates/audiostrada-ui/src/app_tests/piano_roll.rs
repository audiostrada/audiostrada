//! The piano roll, its menus and lanes, each checked by what it does to the notes.

use std::sync::Arc;

use audiostrada_core::{ControlPoint, Note, TrackId, edit};
use eframe::egui::{Key, Modifiers};

use super::*;

struct Roll {
    h: Harness,
    track: TrackId,
}

impl Roll {
    /// The notes of the song's Keys, 60, 64 and 67 a beat apart, the panel alone.
    fn new(name: &str) -> Self {
        let mut h = Harness::with_song(name);
        let track = named(&h.app.doc.borrow(), &["Keys"])[0];
        let clip = h.project().track(track).unwrap().clips[0].id;
        h.app.views.borrow_mut().timeline.selection = vec![clip];
        for pane in [Pane::Timeline, Pane::Mixer, Pane::Browser, Pane::Inspector] {
            layout::set_visible(&mut h.app.tree, pane, false);
        }
        h.settle();
        h.click("Piano roll");
        h.settle();
        Self { h, track }
    }

    fn notes(&self) -> Vec<Note> {
        let project = self.h.project();
        let notes = project.track(self.track).unwrap().clips[0].notes.clone();
        notes.unwrap().to_vec()
    }

    fn curve(&self) -> Vec<ControlPoint> {
        let project = self.h.project();
        let controls = project.track(self.track).unwrap().clips[0].controls.clone();
        controls.map(Arc::unwrap_or_clone).unwrap_or_default()
    }

    fn note(&self, time: u64, key: u8) -> Pos2 {
        self.h
            .app
            .views
            .borrow()
            .piano
            .spots(time, key, 0.0)
            .unwrap()
            .0
    }

    fn value(&self, time: u64, value: f32) -> Pos2 {
        self.h
            .app
            .views
            .borrow()
            .piano
            .spots(time, 60, value)
            .unwrap()
            .1
    }

    /// `items` of the menu at `at`: `check` gets the notes after, then it is undone.
    #[track_caller]
    fn command(&mut self, at: Pos2, items: &[&str], check: impl Fn(&[Note])) {
        let before = self.notes();
        self.h.right_click_at(at);
        self.h.choose(items);
        check(&self.notes());
        self.h.act(Action::Undo);
        assert_eq!(self.notes(), before, "{items:?} undone");
    }

    /// The lane under the notes shows `name`.
    fn lane(&mut self, name: &str) {
        let now = self.h.texts.iter().rev().map(|t| t.0.clone());
        let head = now.filter(|t| t.ends_with(" ⏷")).find(|t| {
            ["Velocity", "Probability", "Note", "Modulation", "Pitch"]
                .iter()
                .any(|n| t.starts_with(n))
        });
        self.h.choose(&[&head.expect("the lane's name"), name]);
        self.h.settle();
    }
}

fn velocities(notes: &[Note]) -> Vec<u8> {
    notes.iter().map(|n| n.velocity).collect()
}

#[test]
fn the_menu_of_the_notes_edits_the_selected_ones() {
    let mut r = Roll::new("roll-menu");
    let at = r.note(2_000, 60);
    r.h.click_at(at);
    r.command(at, &["Delete"], |n| assert_eq!(n.len(), 2));
    r.h.click_at(at);
    r.command(at, &["Duplicate"], |n| assert_eq!(n.len(), 4));
    r.h.click_at(at);
    r.command(at, &["Cut"], |n| assert_eq!(n[0].key, 64));
    r.command(at, &["Paste at the playhead"], |n| {
        assert_eq!(n.iter().filter(|n| n.key == 60 && n.start == 0).count(), 2);
    });
    r.h.click_at(at);
    r.command(at, &["Channel", "Channel 5"], |n| {
        assert_eq!(n.iter().map(|n| n.channel).collect::<Vec<_>>(), [4, 0, 0]);
    });
    r.h.right_click_at(at);
    r.h.choose(&["Select all"]);
    r.command(at, &["Mirror"], |n| {
        assert_eq!(n.iter().map(|n| n.key).collect::<Vec<_>>(), [67, 63, 60]);
    });
    r.command(at, &["Mute or unmute"], |n| {
        assert!(n.iter().all(|n| n.muted));
    });
    r.command(at, &["Double length"], |n| {
        assert_eq!(
            n.iter().map(|n| n.start).collect::<Vec<_>>(),
            [0, 48_000, 96_000]
        );
    });
    r.command(at, &["Channel", "Own channels (MPE)"], |n| {
        assert!(n.iter().all(|n| n.channel > 0));
    });
}

#[test]
fn arrows_transpose_by_a_semitone_and_by_an_octave_with_shift() {
    let mut r = Roll::new("roll-transpose");
    let at = r.note(2_000, 60);
    r.h.click_at(at);
    r.h.press(Key::ArrowUp);
    assert_eq!(r.notes()[0].key, 61);
    r.h.holding(Modifiers::SHIFT, |h| h.press(Key::ArrowDown));
    assert_eq!(r.notes()[0].key, 49);
}

#[test]
fn a_chord_of_the_scale_is_chosen_then_drawn_at_once() {
    let mut r = Roll::new("roll-chord");
    r.h.app.doc.borrow_mut().history_mut().edit("Empty", |p| {
        let clip = p.track(r.track).unwrap().clips[0].id;
        edit::set_notes(p, clip, Vec::new());
    });
    let clip = r.h.project().track(r.track).unwrap().clips[0].id;
    r.h.app.views.borrow_mut().timeline.selection = vec![clip];
    r.h.act(Action::LayoutUncluttered);
    r.h.act(Action::NoteEditor);
    r.h.settle();
    r.h.choose(&["No scale  ⏷", "D", "Minor"]);
    r.h.press(Key::Escape);
    r.h.settle();
    // The menu stays for the chord, its inversion and its voicing.
    r.h.choose(&["Chord: off  ⏷", "Sevenths", "1"]);
    r.h.press(Key::Escape);
    r.h.settle();
    r.h.press(Key::B);
    let at = {
        let mut views = r.h.app.views.borrow_mut();
        views
            .timeline
            .note_piano_any()
            .spots(12_000, 62, 0.0)
            .unwrap()
            .0
    };
    r.h.click_at(at);
    let mut keys: Vec<u8> = r.notes().iter().map(|n| n.key).collect();
    keys.sort_unstable();
    assert_eq!(keys, [65, 69, 72, 74], "D minor seventh, its root on top");
}

#[test]
fn the_velocities_and_chances_are_shaped_from_their_lane() {
    let mut r = Roll::new("roll-values");
    let at = r.value(12_000, 0.1);
    r.command(at, &["Crescendo"], |n| {
        let v = velocities(n);
        assert!(
            v[0] == 40 && v[2] == 120 && v[0] < v[1] && v[1] < v[2],
            "{v:?}"
        );
    });
    r.command(at, &["Decrescendo"], |n| {
        assert!(velocities(n)[0] > velocities(n)[2])
    });
    r.command(at, &["Accent the beats"], |n| {
        assert_eq!(velocities(n), [115; 3])
    });
    r.command(at, &["All at 100"], |n| assert_eq!(velocities(n), [100; 3]));
    // By hand: a click on a note's stem.
    r.h.click_at(r.value(24_000, 0.25));
    assert!(
        velocities(&r.notes())[1].abs_diff(32) <= 2,
        "{:?}",
        velocities(&r.notes())
    );
    // Then across the last two.
    r.h.drag(r.value(12_000, 0.9), r.value(60_000, 0.9));
    let drawn = velocities(&r.notes());
    assert!(drawn[1..].iter().all(|v| v.abs_diff(114) <= 3), "{drawn:?}");

    r.lane("Probability");
    let at = r.value(12_000, 0.1);
    let chances = |n: &[Note]| n.iter().map(|n| n.probability).collect::<Vec<_>>();
    r.command(at, &["Half the time"], |n| assert_eq!(chances(n), [50; 3]));
    r.command(at, &["Random chances (50 to 100 %)"], |n| {
        assert!(chances(n).iter().all(|c| (50..=100).contains(c)));
        assert_ne!(chances(n), [100; 3]);
    });
}

#[test]
fn a_controller_is_drawn_ramped_and_taken_off() {
    let mut r = Roll::new("roll-controller");
    r.lane("Modulation (CC 1)");
    r.h.click_at(r.value(24_000, 0.5));
    let one = r.curve();
    assert_eq!((one.len(), one[0].controller, one[0].time), (1, 1, 24_000));
    assert!((one[0].value - 0.5).abs() < 0.02);
    r.h.double_click_at(r.value(24_000, 0.5));
    assert!(r.curve().is_empty(), "{:?}", r.curve());
    r.h.drag(r.value(10_000, 0.2), r.value(50_000, 0.8));
    // Every point the pointer went by, from the first to the last.
    let drawn = r.curve();
    assert!(drawn.len() >= 4, "{drawn:?}");
    assert!(
        drawn[0].value < 0.4 && drawn.last().unwrap().value > 0.7,
        "{drawn:?}"
    );
    r.h.act(Action::Undo);
    r.h.holding(Modifiers::SHIFT, |h| {
        let (from, to) = {
            let views = h.app.views.borrow();
            (
                views.piano.spots(0, 60, 0.0).unwrap().1,
                views.piano.spots(48_000, 60, 1.0).unwrap().1,
            )
        };
        h.drag(from, to);
    });
    let ramp = r.curve();
    assert!(ramp.len() > 4, "{ramp:?}");
    assert!(
        ramp.is_sorted_by(|a, b| a.time < b.time && a.value <= b.value),
        "{ramp:?}"
    );
}

#[test]
fn a_note_gets_its_own_expression_on_its_own_channel() {
    let mut r = Roll::new("roll-expression");
    r.lane("Note pitch (MPE)");
    let hint = "Select a note to shape its own expression";
    assert!(r.h.find(hint).is_some());
    r.h.click_at(r.note(26_000, 64));
    r.h.settle();
    assert!(r.h.find(hint).is_none());
    r.h.click("Own channels");
    r.h.settle();
    let channel = r.notes()[1].channel;
    assert!(channel > 0);
    r.h.click_at(r.note(26_000, 64));
    r.h.click_at(r.value(27_000, 0.75));
    let bend = r.curve();
    assert_eq!((bend.len(), bend[0].channel), (1, channel));
    r.h.press(Key::Escape);
}

#[test]
fn notes_are_drawn_copied_shortened_sliced_and_erased_by_hand() {
    let mut r = Roll::new("roll-hands");
    let whole = r.notes();
    // The left edge of the second note, dragged later: its end stays.
    let (from, to) = (r.note(24_300, 64), r.note(36_300, 64));
    r.h.drag(from, to);
    let now = r.notes();
    let end = |n: &Note| n.start + n.length;
    assert!(now[1].start > whole[1].start, "{now:?}");
    assert_eq!(end(&now[1]), end(&whole[1]));
    r.h.act(Action::Undo);
    let (from, to) = (r.note(2_000, 60), r.note(2_000, 62));
    r.h.holding(Modifiers::ALT, |h| h.drag(from, to));
    let now = r.notes();
    assert_eq!(now.len(), 4, "{now:?}");
    assert!(now.contains(&whole[0]), "the original stays");
    assert!(now.iter().any(|n| n.key == 62 && n.start == whole[0].start));
    r.h.act(Action::Undo);

    // Shift and Ctrl add to the selection, then take off.
    r.h.click_at(r.note(2_000, 60));
    let second = r.note(26_000, 64);
    r.h.holding(Modifiers::SHIFT, |h| h.click_at(second));
    r.h.holding(Modifiers::COMMAND, |h| h.click_at(second));
    r.h.press(Key::Delete);
    assert_eq!(r.notes(), whole[1..], "only the first was left selected");
    r.h.act(Action::Undo);
    r.h.double_click_at(second);
    assert_eq!(r.notes().len(), 2);
    r.h.act(Action::Undo);
    let empty = r.note(2_000, 67);
    r.h.double_click_at(empty);
    assert_eq!(r.notes().len(), 4);
    r.h.act(Action::Undo);

    let tool = |r: &mut Roll, tool: editor_frame::Tool| {
        r.h.app.views.borrow_mut().piano.set_tool(tool);
        r.h.settle();
    };
    tool(&mut r, editor_frame::Tool::Scissors);
    let middle = r.note(whole[0].start + whole[0].length / 2, 60);
    r.h.holding(Modifiers::COMMAND, |h| h.click_at(middle));
    let now = r.notes();
    assert_eq!(now.len(), 4, "{now:?}");
    let halves: u64 = now.iter().filter(|n| n.key == 60).map(|n| n.length).sum();
    assert_eq!(halves, whole[0].length);
    r.h.act(Action::Undo);
    tool(&mut r, editor_frame::Tool::Erase);
    r.h.click_at(second);
    assert_eq!(r.notes().len(), 2);
    r.h.act(Action::Undo);
    assert_eq!(r.notes(), whole);
}
