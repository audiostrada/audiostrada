//! The timeline's menus and headers, each command checked by what it does to the project.

use audiostrada_core::{Clip, TrackId, edit};
use eframe::egui::{Key, Modifiers};

use super::*;

/// A song and the first clip of one of its tracks.
struct Song {
    h: Harness,
    track: TrackId,
}

impl Song {
    fn on(track: &str, name: &str) -> Self {
        let mut h = Harness::with_song(name);
        h.wait("the tone imported", |h| {
            h.project().tracks.iter().any(|t| t.name == "tone")
        });
        h.act(Action::LayoutUncluttered);
        h.settle();
        let track = named(&h.app.doc.borrow(), &[track])[0];
        Self { h, track }
    }

    fn clips(&self) -> Vec<Clip> {
        self.h.project().track(self.track).unwrap().clips.clone()
    }

    fn clip(&self) -> Clip {
        self.clips()[0].clone()
    }

    fn spot(&self, time: u64, height: f32) -> Pos2 {
        let views = self.h.app.views.borrow();
        views.timeline.spot(self.track, time, height)
    }

    fn ruler(&self, time: u64) -> Pos2 {
        self.h.app.views.borrow().timeline.ruler_spot(time)
    }

    /// Chooses `items`, one menu after the other, in the menu of the clip at `time`.
    fn on_clip(&mut self, time: u64, items: &[&str]) {
        self.h.right_click_at(self.spot(time, 0.6));
        self.h.choose(items);
    }

    fn on_ruler(&mut self, time: u64, items: &[&str]) {
        self.h.right_click_at(self.ruler(time));
        self.h.choose(items);
    }

    fn undo(&mut self) {
        self.h.act(Action::Undo);
    }

    /// One command of the clip's menu: `check` gets the clips before and after, then it is
    /// undone and nothing of it stays.
    #[track_caller]
    fn command(&mut self, items: &[&str], check: impl Fn(&Clip, &[Clip])) {
        let before = self.clips();
        self.on_clip(30_000, items);
        check(&before[0], &self.clips());
        self.undo();
        assert_eq!(self.clips(), before, "{items:?} undone");
    }
}

#[test]
fn the_menu_of_an_audio_clip_does_what_it_says() {
    let mut s = Song::on("tone", "clip-menu");
    s.command(&["Gain", "+1 dB"], |_, c| assert_eq!(c[0].gain_db, 1.0));
    s.command(&["Gain", "-1 dB"], |_, c| assert_eq!(c[0].gain_db, -1.0));
    s.command(&["Gain", "Normalize to -6 dBFS"], |_, c| {
        // The tone peaks at 0.3, -10.5 dB.
        assert!((c[0].gain_db - 4.46).abs() < 0.1, "{}", c[0].gain_db);
    });
    s.command(&["Stretch", "200 %"], |b, c| {
        assert_eq!(c[0].length, b.length * 2);
        assert_eq!(c[0].stretch, 2.0);
    });
    s.command(&["Pitch", "+12 st"], |_, c| assert_eq!(c[0].pitch, 12.0));
    s.command(&["Pitch", "-1 st"], |_, c| assert_eq!(c[0].pitch, -1.0));
    s.command(&["Mute"], |_, c| assert!(c[0].muted));
    s.command(&["Split here"], |b, c| {
        assert_eq!(c.len(), 2);
        assert!(c[0].end().abs_diff(30_000) < 1_500, "{}", c[0].end());
        assert_eq!((c[1].start, c[1].end()), (c[0].end(), b.end()));
    });
    s.command(&["Duplicate"], |b, c| {
        assert_eq!(c.len(), 2);
        assert_eq!((c[1].start, c[1].length), (b.end(), b.length));
    });
    s.command(&["Delete"], |_, c| assert!(c.is_empty()));

    // Twice over: louder, then back to zero; slower, then as recorded.
    s.on_clip(30_000, &["Gain", "+1 dB"]);
    s.on_clip(30_000, &["Gain", "Reset to 0 dB"]);
    assert_eq!(s.clip().gain_db, 0.0);
    let length = s.clip().length;
    s.on_clip(30_000, &["Stretch", "150 %"]);
    s.on_clip(30_000, &["Stretch", "Original speed"]);
    assert_eq!((s.clip().stretch, s.clip().length), (1.0, length));
    s.on_clip(30_000, &["Pitch", "+1 st"]);
    s.on_clip(30_000, &["Pitch", "+1 st"]);
    assert_eq!(s.clip().pitch, 2.0);
    s.on_clip(30_000, &["Pitch", "Original pitch"]);
    assert_eq!(s.clip().pitch, 0.0);

    s.on_clip(30_000, &["Loop these clips"]);
    let clip = s.clip();
    assert_eq!(s.h.project().loop_range, Some((clip.start, clip.end())));
    s.on_clip(30_000, &[Action::RangeFromClips.label()]);
    let range = s.h.app.views.borrow().timeline.range.clone().unwrap();
    assert_eq!((range.start, range.end), (clip.start, clip.end()));
}

#[test]
fn a_clip_is_renamed_in_its_menu() {
    let mut s = Song::on("tone", "clip-name");
    s.h.right_click_at(s.spot(30_000, 0.6));
    s.h.click("tone");
    s.h.write("Lead");
    assert_eq!(s.clip().name, "Lead");
    let selected = s.h.app.views.borrow().timeline.selection.clone();
    assert_eq!(selected, [s.clip().id], "Ctrl+A was for the field");
    s.h.press(Key::Escape);
    s.undo();
    assert_eq!(s.clip().name, "tone", "typed in one undo step");
}

#[test]
fn a_marker_is_renamed_in_its_menu_with_its_commands_left_open() {
    let mut s = Song::on("tone", "marker-name");
    s.on_ruler(48_000, &["Add marker here"]);
    let marker = s.h.project().markers[0].clone();
    s.h.right_click_at(s.ruler(marker.position + 400));
    let field = s.h.place("Delete marker") - vec2(0.0, 22.0);
    s.h.click_at(field);
    s.h.write("Chorus");
    assert_eq!(s.h.project().markers[0].name, "Chorus");
    s.h.click("Delete marker");
    assert!(s.h.project().markers.is_empty());
}

#[test]
fn a_track_is_renamed_and_painted_from_its_header() {
    let mut s = Song::on("tone", "track-name");
    let at = s.h.place("tone");
    s.h.right_click_at(at);
    s.h.click("tone");
    s.h.write("Lead");
    assert_eq!(s.h.project().track(s.track).unwrap().name, "Lead");
    s.h.click("Duplicate track");
    assert!(!egui::Popup::is_any_open(&s.h.ctx), "a command closes it");
    let copies =
        s.h.project()
            .tracks
            .iter()
            .filter(|t| t.name.starts_with("Lead"))
            .count();
    assert_eq!(copies, 2);
}

#[test]
fn the_effects_of_a_clip_are_opened_automated_and_removed_from_its_menu() {
    let mut s = Song::on("tone", "clip-effects");
    let clip = s.clip().id;
    s.h.app.doc.borrow_mut().history_mut().edit("Effect", |p| {
        routing::add_insert(p, Channel::Clip(clip), "drive", Default::default());
    });
    let drive = audiostrada_dsp::info("drive").unwrap();
    let param = drive.params[0].name;
    s.on_clip(30_000, &["Automate the clip effects", param]);
    s.h.press(Key::Escape);
    let lanes = s.clip().automation;
    assert_eq!(lanes.len(), 1);
    let flat: Vec<_> = lanes[0].points.iter().map(|p| (p.time, p.value)).collect();
    let value = drive.params[0].default;
    assert_eq!(flat, [(0, value), (s.clip().length, value)]);
    // Unticked, the curve is hidden, not lost.
    s.on_clip(30_000, &["Automate the clip effects", param]);
    s.h.press(Key::Escape);
    let lanes = s.clip().automation;
    assert!(!lanes[0].visible && lanes[0].points.len() == 2);

    s.on_clip(30_000, &["Remove the clip effects"]);
    assert!(s.clip().inserts.is_empty());
}

#[test]
fn a_bar_of_a_drum_pattern_changes_what_it_plays_from_the_menu() {
    use crate::drum_sequencer::{FILL, menu_label};
    let mut s = Song::on("Drums", "bar-menu");
    let clip = s.clip().id;
    s.h.app.doc.borrow_mut().history_mut().edit("Chain", |p| {
        edit::clip_mut(p, clip).unwrap().variations = vec![0];
    });
    let played = s.clip().notes.unwrap().len();
    let fill = menu_label(&s.clip(), FILL);
    s.on_clip(2_000, &["Bar 1 plays", &fill]);
    assert_eq!(s.clip().variations, [FILL]);
    assert!(s.clip().notes.unwrap().len() > played, "a fill was written");
    s.undo();
    assert_eq!(s.clip().variations, [0]);
    s.on_clip(2_000, &["Open in piano roll"]);
    assert!(layout::is_visible(&s.h.app.tree, Pane::PianoRoll));
}

#[test]
fn the_menu_of_the_ruler_places_markers_loops_and_punches() {
    let mut s = Song::on("tone", "ruler-menu");
    let near = |a: u64, b: u64| assert!(a.abs_diff(b) < 1_500, "{a} is not {b}");
    s.on_ruler(24_000, &["Go here"]);
    s.h.wait("the playhead", |h| {
        h.app.doc.borrow().player().position() > 0
    });
    near(s.h.app.doc.borrow().player().position(), 24_000);
    s.on_ruler(48_000, &["Add marker here"]);
    let markers = s.h.project().markers;
    assert_eq!(markers.len(), 1);
    near(markers[0].position, 48_000);
    s.on_ruler(markers[0].position + 400, &["Delete marker"]);
    assert!(s.h.project().markers.is_empty());

    s.on_ruler(24_000, &["Start loop here"]);
    s.on_ruler(72_000, &["End loop here"]);
    let (from, to) = s.h.project().loop_range.unwrap();
    near(from, 24_000);
    near(to, 72_000);
    s.on_ruler(24_000, &["Start punch here"]);
    s.on_ruler(60_000, &["End punch here"]);
    let (from, to) = s.h.project().punch_range.unwrap();
    near(from, 24_000);
    near(to, 60_000);
    s.on_ruler(40_000, &["Remove loop"]);
    s.on_ruler(40_000, &["Remove punch"]);
    let p = s.h.project();
    assert_eq!((p.loop_range, p.punch_range), (None, None));
}

#[test]
fn the_menu_of_a_range_edits_that_time_alone() {
    let mut s = Song::on("tone", "range-menu");
    let select = |s: &mut Song| {
        s.h.app.views.borrow_mut().timeline.range = Some(crate::timeline::Range {
            start: 20_000,
            end: 40_000,
            tracks: vec![s.track],
        });
        s.h.settle();
    };
    let spans =
        |s: &Song| -> Vec<(u64, u64)> { s.clips().iter().map(|c| (c.start, c.end())).collect() };
    let end = s.clip().end();
    for (item, want) in [
        ("Delete", vec![(0, 20_000), (40_000, end)]),
        (
            "Delete and close the gap",
            vec![(0, 20_000), (20_000, end - 20_000)],
        ),
        (
            "Split at the edges",
            vec![(0, 20_000), (20_000, 40_000), (40_000, end)],
        ),
        (
            "Insert silence here",
            vec![(0, 20_000), (40_000, end + 20_000)],
        ),
        ("Cut", vec![(0, 20_000), (40_000, end)]),
    ] {
        select(&mut s);
        s.on_clip(30_000, &[item]);
        assert_eq!(spans(&s), want, "{item}");
        s.undo();
        assert_eq!(spans(&s), [(0, end)], "{item} undone");
    }
    select(&mut s);
    s.on_clip(30_000, &["Loop this range"]);
    assert_eq!(s.h.project().loop_range, Some((20_000, 40_000)));
    select(&mut s);
    s.on_clip(30_000, &["Clear the range"]);
    assert!(s.h.app.views.borrow().timeline.range.is_none());
}

/// The same time but for the width of a point.
#[track_caller]
fn near(a: u64, b: u64) {
    assert!(a.abs_diff(b) < 600, "{a} is not {b}");
}

/// The edge of a clip, a few points within it.
fn within(at: Pos2, points: f32) -> Pos2 {
    at + vec2(points, 0.0)
}

#[test]
fn the_edges_and_corners_of_a_clip_trim_fade_and_stretch_it() {
    let mut s = Song::on("tone", "clip-edges");
    let whole = s.clip();
    let end = whole.end();
    s.h.drag(within(s.spot(end, 0.7), -2.0), s.spot(24_000, 0.7));
    near(s.clip().length, 24_000);
    s.undo();
    s.h.drag(within(s.spot(0, 0.7), 2.0), s.spot(24_000, 0.7));
    near(s.clip().start, 24_000);
    assert_eq!(s.clip().offset, s.clip().start);
    s.undo();
    s.h.holding(Modifiers::ALT, |h| {
        let views = h.app.views.borrow();
        let from = within(views.timeline.spot(s.track, end, 0.7), -2.0);
        let to = views.timeline.spot(s.track, 144_000, 0.7);
        drop(views);
        h.drag(from, to);
    });
    near(s.clip().length, 144_000);
    assert!((s.clip().stretch - 1.5).abs() < 0.01);
    assert_eq!(s.h.last_step().as_deref(), Some("Stretch clip"));
    s.undo();

    let top = |s: &Song, time: u64| {
        let clip = s.spot(time, 0.0);
        clip + vec2(0.0, 4.0)
    };
    s.h.drag(within(top(&s, 0), 6.0), top(&s, 12_000));
    s.h.drag(within(top(&s, end), -6.0), top(&s, end - 12_000));
    let faded = s.clip();
    assert!(faded.fade_in > 6_000 && faded.fade_out > 6_000, "{faded:?}");
    // Alt+click turns a fade's shape, a double-click takes the fade off.
    let corner = within(top(&s, end - faded.fade_out), 4.0);
    s.h.holding(Modifiers::ALT, |h| h.click_at(corner));
    assert_ne!(s.clip().out_shape(), faded.out_shape());
    s.h.double_click_at(corner);
    assert_eq!(s.clip().fade_out, 0);
    s.h.double_click_at(within(top(&s, faded.fade_in), -4.0));
    assert_eq!(s.clip().fade_in, 0);
}

#[test]
fn clips_are_moved_copied_and_slipped() {
    let mut s = Song::on("tone", "clip-moves");
    let id = s.clip().id;
    let (from, to) = (s.spot(12_000, 0.7), s.spot(60_000, 0.7));
    s.h.drag(from, to);
    near(s.clip().start, 48_000);
    s.undo();
    s.h.holding(Modifiers::ALT, |h| h.drag(from, within(to, 40.0)));
    let clips = s.clips();
    assert_eq!(clips.len(), 2);
    assert!(
        clips.iter().any(|c| c.id == id && c.start == 0),
        "the original stays"
    );
    s.undo();
    // Its content slid under it: first room is made at its start.
    s.h.drag(within(s.spot(0, 0.7), 2.0), s.spot(24_000, 0.7));
    let before = s.clip();
    let (a, b) = (s.spot(36_000, 0.7), s.spot(42_000, 0.7));
    s.h.holding(Modifiers::COMMAND | Modifiers::ALT, |h| h.drag(a, b));
    let after = s.clip();
    assert_eq!((after.start, after.length), (before.start, before.length));
    assert!(
        after.offset < before.offset,
        "{} {}",
        after.offset,
        before.offset
    );
    assert_eq!(s.h.last_step().as_deref(), Some("Slip content"));
}

#[test]
fn the_tools_cut_mute_and_erase_what_they_touch() {
    let mut s = Song::on("tone", "clip-tools");
    s.h.act(Action::ToolSplit);
    s.h.click_at(s.spot(24_000, 0.7));
    let spans = |s: &Song| {
        s.clips()
            .iter()
            .map(|c| (c.start, c.end()))
            .collect::<Vec<_>>()
    };
    let end = s.clips().last().unwrap().end();
    let cut = spans(&s)[0].1;
    near(cut, 24_000);
    assert_eq!(spans(&s), [(0, cut), (cut, end)]);
    // Across every track with Alt.
    let keys = named(&s.h.app.doc.borrow(), &["Keys"])[0];
    let at = s.spot(12_000, 0.7);
    s.h.holding(Modifiers::ALT, |h| h.click_at(at));
    assert_eq!(s.clips().len(), 3);
    assert_eq!(s.h.project().track(keys).unwrap().clips.len(), 2);
    s.undo();

    s.h.act(Action::ToolMute);
    let (from, to) = (s.spot(6_000, 0.7), s.spot(40_000, 0.7));
    s.h.drag(from, to);
    assert!(s.clips().iter().all(|c| c.muted));
    s.h.click_at(from);
    assert!(!s.clips()[0].muted && s.clips()[1].muted);
    s.h.act(Action::ToolErase);
    s.h.click_at(from);
    assert_eq!(spans(&s), [(cut, end)]);
    s.undo();
    s.h.drag(from, to);
    assert!(s.clips().is_empty());
    s.undo();

    s.h.act(Action::ToolRange);
    s.h.drag(s.spot(24_000, 0.7), s.spot(46_000, 0.7));
    let range = s.h.app.views.borrow().timeline.range.clone().unwrap();
    near(range.start, 24_000);
    assert_eq!(range.tracks, [s.track]);
}

#[test]
fn a_double_click_opens_a_clip_and_makes_one_where_there_is_none() {
    let mut s = Song::on("Keys", "clip-double");
    let at = s.spot(24_000, 0.7);
    s.h.double_click_at(at);
    s.h.settle();
    assert!(s.h.app.views.borrow().timeline.note_editor_open());
    s.h.press(Key::Escape);
    s.h.settle();
    assert!(!s.h.app.views.borrow().timeline.note_editor_open());
    s.h.double_click_at(s.spot(98_000, 0.7));
    s.h.settle();
    let clips = s.clips();
    assert_eq!(clips.len(), 2);
    assert!(clips[1].is_midi() && clips[1].start >= 96_000);
}

#[test]
fn a_drum_pattern_lengthened_goes_on_with_its_chain() {
    let mut s = Song::on("Drums", "pattern-longer");
    let clip = s.clip().id;
    s.h.app.doc.borrow_mut().history_mut().edit("Chain", |p| {
        edit::clip_mut(p, clip).unwrap().variations = vec![0];
    });
    s.h.settle();
    let played = s.clip().notes.unwrap().len();
    s.h.drag(within(s.spot(96_000, 0.7), -2.0), s.spot(192_000, 0.7));
    near(s.clip().length, 192_000);
    assert_eq!(s.clip().variations, [0, 0]);
    assert_eq!(s.clip().notes.unwrap().len(), 2 * played);
}
