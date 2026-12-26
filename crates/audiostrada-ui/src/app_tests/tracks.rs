//! A track's menu and its automation, each command checked by what it does to the project.

use audiostrada_core::automation::{AutomationTarget, CurveShape, lane_mut};
use audiostrada_core::{Track, TrackId};

use super::*;

struct Tracks {
    h: Harness,
}

impl Tracks {
    fn new(name: &str) -> Self {
        let mut h = Harness::with_song(name);
        h.wait("the tone imported", |h| {
            h.project().tracks.iter().any(|t| t.name == "tone")
        });
        h.act(Action::LayoutUncluttered);
        h.settle();
        Self { h }
    }

    fn id(&self, name: &str) -> TrackId {
        named(&self.h.app.doc.borrow(), &[name])[0]
    }

    fn track(&self, name: &str) -> Track {
        self.h.project().track(self.id(name)).unwrap().clone()
    }

    /// Where the name of `track` is, at the left of the timeline.
    fn header(&self, track: &str) -> Pos2 {
        let left = Rect::everything_left_of(300.0);
        self.h.find_in(track, left).expect("its header").center()
    }

    fn choose(&mut self, track: &str, items: &[&str]) {
        self.h.right_click_at(self.header(track));
        self.h.choose(items);
        self.h.settle();
    }

    fn count(&self) -> usize {
        self.h.project().tracks.len()
    }
}

#[test]
fn the_menu_of_a_track_does_what_it_says() {
    let mut t = Tracks::new("track-menu");
    let count = t.count();
    t.choose("tone", &["Stereo track"]);
    let stereo = t.track("tone").stereo;
    t.h.act(Action::Undo);
    assert_ne!(t.track("tone").stereo, stereo);
    t.choose("tone", &["Duplicate track"]);
    assert_eq!(t.count(), count + 1);
    t.h.act(Action::Undo);
    let at = |t: &Tracks| t.h.project().tracks.iter().position(|x| x.name == "tone");
    let before = at(&t);
    t.choose("tone", &["Add a track above"]);
    assert_eq!(at(&t), before.map(|b| b + 1));
    t.h.act(Action::Undo);
    t.choose("tone", &["Add a track below"]);
    assert_eq!((at(&t), t.count()), (before, count + 1));
    t.h.act(Action::Undo);
    t.choose("tone", &["New playlist"]);
    assert!(t.track("tone").clips.is_empty());
    t.h.act(Action::Undo);
    t.choose("tone", &["Show automation"]);
    assert!(t.track("tone").show_automation);
    t.choose("tone", &["Hide automation"]);
    assert!(!t.track("tone").show_automation);
    let song = t.h.dir.join("tone.wav");
    crate::dialogs::tests::will_answer(vec![song]);
    t.choose("Drums", &["Import audio file…"]);
    t.choose("tone", &["Effects rack"]);
    assert!(layout::is_visible(&t.h.app.tree, Pane::Rack));
    t.h.act(Action::LayoutUncluttered);
    t.h.settle();
    let id = t.id("tone");
    let file = t.h.dir.join("stem.wav");
    crate::dialogs::tests::will_answer((id, file.clone()));
    t.choose("tone", &["Export track…"]);
    t.h.wait("the exported track", |_| file.exists());
}

#[test]
fn a_track_is_frozen_and_bounced_from_its_menu() {
    let mut t = Tracks::new("track-freeze");
    t.choose("tone", &["Freeze"]);
    t.h.wait("the frozen track", |h| {
        h.project()
            .tracks
            .iter()
            .any(|t| t.name == "tone" && t.frozen.is_some())
    });
    t.choose("tone", &["Unfreeze"]);
    assert!(t.track("tone").frozen.is_none());
    let count = t.count();
    t.choose("tone", &["Bounce to a new track"]);
    t.h.wait("the bounced track", |h| {
        h.project().tracks.len() == count + 1
    });
    assert!(t.track("tone").mute, "the original is muted");
}

#[test]
fn two_mono_tracks_become_a_stereo_one() {
    let mut t = Tracks::new("track-stereo");
    let pair = ["Oh L", "Oh R"];
    t.h.app.doc.borrow_mut().history_mut().edit("Pair", |p| {
        let tone = p.tracks.iter().find(|t| t.name == "tone").unwrap().clone();
        for name in pair {
            let id = p.add_track(name);
            let source = tone.clips[0].source;
            p.add_clip(id, source, 0);
        }
    });
    let ids = pair.map(|n| t.id(n));
    t.h.app.doc.borrow_mut().set_track_selection(ids.to_vec());
    t.h.settle();
    t.choose("Oh L", &["Convert to a stereo track"]);
    t.h.wait("the stereo track", |h| {
        h.project()
            .tracks
            .iter()
            .filter(|t| t.name.starts_with("Oh"))
            .count()
            == 1
    });
}

#[test]
fn a_lane_is_named_once_its_plugin_is_loaded() {
    let mut t = Tracks::new("track-plugin-lane");
    let tone = t.id("tone");
    // The project knows it before the plugin is found on this computer.
    let mut insert = None;
    t.h.app.doc.borrow_mut().history_mut().edit("Plugin", |p| {
        let key = "clap:com.audiostrada.test-gain";
        insert = routing::add_insert(p, Channel::Track(tone), key, Default::default());
    });
    t.h.settle();
    let id = super::mixing::test_plugin(&mut t.h, tone);
    let param = {
        let mut doc = t.h.app.doc.borrow_mut();
        let plugin = doc.player_mut().plugin(Channel::Track(tone), id).unwrap();
        plugin
            .params()
            .iter()
            .find(|p| p.name == "Gain")
            .unwrap()
            .id
    };
    t.h.app.doc.borrow_mut().history_mut().edit("Lane", |p| {
        let track = p.track_mut(tone).unwrap();
        track.show_automation = true;
        let target = AutomationTarget::Param {
            insert: id,
            param: param.to_string(),
        };
        let lane = lane_mut(track, &target);
        lane.visible = true;
        lane.add(0, 0.5, CurveShape::Linear);
    });
    t.h.settle();
    let named = |h: &Harness| h.texts.iter().any(|t| t.0.ends_with(": Gain"));
    assert!(named(&t.h));
    // Not found any more, then again: a scan ending after the project is open.
    let found = t.h.app.doc.borrow().player().plugins().clone();
    let mut doc = t.h.app.doc.borrow_mut();
    doc.set_plugins(Default::default());
    drop(doc);
    t.h.app.doc.borrow_mut().set_plugins(found);
    t.h.settle();
    assert!(named(&t.h));
}

#[test]
fn a_lane_is_muted_drawn_hidden_and_deleted_from_its_header() {
    let mut t = Tracks::new("lane-header");
    let id = t.id("tone");
    t.h.app.doc.borrow_mut().history_mut().edit("Lane", |p| {
        let track = p.track_mut(id).unwrap();
        track.show_automation = true;
        let lane = lane_mut(track, &AutomationTarget::Pan);
        lane.visible = true;
        let point =
            audiostrada_core::automation::AutomationPoint::new(24_000, 0.5, CurveShape::Linear);
        lane.points = vec![point];
    });
    t.h.settle();
    let lane = |t: &Tracks| t.track("tone").automation.first().cloned();
    let on = |t: &Tracks, text: &str| {
        let row = t.header("Pan").y;
        let line = Rect::from_x_y_ranges(0.0..=300.0, row - 14.0..=row + 18.0);
        t.h.find_in(text, line).expect(text).center()
    };
    let at = on(&t, "On");
    t.h.click_at(at);
    assert!(!lane(&t).unwrap().enabled);
    let at = on(&t, "✕");
    t.h.click_at(at);
    assert!(
        t.h.find("Delete this automation and its 1 point(s)?")
            .is_some()
    );
    t.h.click("Cancel");
    assert!(lane(&t).is_some());
    t.h.click_at(at);
    t.h.click("Delete");
    assert!(lane(&t).is_none());
    t.h.act(Action::Undo);
    t.h.settle();
    let at = on(&t, "–");
    t.h.click_at(at);
    assert!(!lane(&t).unwrap().visible);
    assert_eq!(lane(&t).unwrap().points.len(), 1, "its points stay");
}

#[test]
fn a_track_is_made_taller_by_its_lower_edge() {
    let mut t = Tracks::new("header-height");
    let id = t.id("tone");
    let edge = |t: &Tracks| {
        let views = t.h.app.views.borrow();
        Pos2::new(40.0, views.timeline.spot(id, 0, 1.0).y - 1.5)
    };
    let from = edge(&t);
    t.h.drag(from, from + vec2(0.0, 40.0));
    let taller = t.track("tone").height;
    assert!(taller > 1.2, "{taller}");
    let at = edge(&t);
    t.h.double_click_at(at);
    assert_eq!(t.track("tone").height, 1.0);
}

#[test]
fn a_bus_is_folded_and_unfolded_from_its_header() {
    let mut t = Tracks::new("header-bus");
    let (keys, drums) = (t.id("Keys"), t.id("Drums"));
    t.h.app.doc.borrow_mut().history_mut().edit("Bus", |p| {
        audiostrada_core::routing::new_bus(p, &[keys, drums], "Band").unwrap();
    });
    t.h.settle();
    let arrow = |t: &Tracks, text: &str| {
        let row = t.header("Band").y;
        let line = Rect::from_x_y_ranges(0.0..=300.0, row - 14.0..=row + 14.0);
        t.h.find_in(text, line).expect(text).center()
    };
    let at = arrow(&t, "▾");
    t.h.click_at(at);
    assert!(t.track("Band").collapsed);
    let left = Rect::everything_left_of(300.0);
    assert!(t.h.find_in("Keys", left).is_none());
    let at = arrow(&t, "▸");
    t.h.click_at(at);
    assert!(!t.track("Band").collapsed);
}

#[test]
fn a_track_plays_an_external_instrument_chosen_in_its_menu() {
    let mut t = Tracks::new("midi-output");
    t.h.app.doc.borrow_mut().history_mut().edit("Port", |p| {
        let keys = p.tracks.iter().find(|t| t.name == "Keys").unwrap().id;
        p.track_mut(keys).unwrap().midi_out = Some("Gone synth".to_owned());
    });
    t.h.settle();
    let at = t.header("Keys");
    t.h.right_click_at(at);
    t.h.click("MIDI output");
    assert!(t.h.find("Gone synth").is_some(), "kept though unplugged");
    t.h.click("None");
    assert_eq!(t.track("Keys").midi_out, None);
}
