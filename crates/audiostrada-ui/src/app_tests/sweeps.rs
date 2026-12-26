//! Every control of every panel and window, used one by one.

use super::*;

/// A song with markers and its imported tone, ready to be tried.
fn song(name: &str) -> Harness {
    let mut h = Harness::with_song(&format!("try-{name}"));
    h.wait("the tone imported", |h| {
        h.project().tracks.iter().any(|t| t.name == "tone")
    });
    h.act(Action::AddMarker);
    h.app.doc.borrow_mut().player_mut().locate(48_000);
    h.act(Action::AddMarker);
    h
}

/// The same song being mixed: buses, sends, takes, automation, a group, snapshots, a drum
/// pattern with variations, a clip with effects.
pub(super) fn mix(name: &str) -> Harness {
    use audiostrada_core::automation::{AutomationTarget, CurveShape, lane_mut, master_lane_mut};
    use audiostrada_core::edit;
    let h = song(name);
    {
        let mut doc = h.app.doc.borrow_mut();
        let [tone, keys, drums] = named(&doc, &["tone", "Keys", "Drums"])[..] else {
            panic!("the song has its tracks");
        };
        doc.history_mut().edit("Mix", |p| {
            let room = routing::add_bus(p, "Room");
            routing::add_insert(p, Channel::Track(room), "reverb", Default::default());
            let echo = routing::add_bus(p, "Echo");
            for track in [tone, keys, drums] {
                routing::add_send(p, track, room).unwrap();
            }
            routing::add_send(p, tone, echo).unwrap();
            routing::new_bus(p, &[keys, drums], "Band").unwrap();
            let eq = routing::add_insert(p, Channel::Track(tone), "eq", Default::default());
            let eq = eq.expect("an equalizer");
            routing::add_parallel(p, Channel::Track(tone), 1);
            routing::ensure_strip(p, Channel::Track(tone), false);
            routing::ensure_strip(p, Channel::Master, false);
            routing::add_insert(p, Channel::Master, "limiter", Default::default());

            let clip = p.track(tone).unwrap().clips[0].clone();
            for k in 0..3u64 {
                let take = audiostrada_core::Clip {
                    start: 20_000 * k,
                    length: 40_000,
                    ..clip.clone()
                };
                edit::place_recorded_take(p, tone, take, k, vec![9_000; k as usize]);
            }
            edit::comp_take(p, tone, 1, 10_000, 30_000);
            edit::set_take_rating(p, tone, 2, 2);
            let first = p.track(tone).unwrap().clips[0].id;
            routing::add_insert(p, Channel::Clip(first), "drive", Default::default());

            let shapes = [CurveShape::Linear, CurveShape::Step, CurveShape::Smooth];
            let param = audiostrada_dsp::EFFECTS
                .iter()
                .find(|e| e.id == "eq")
                .map(|e| e.params[0].id.to_owned())
                .unwrap();
            let targets = [
                AutomationTarget::Gain,
                AutomationTarget::Pan,
                AutomationTarget::Mute,
                AutomationTarget::Send(room),
                AutomationTarget::Param { insert: eq, param },
            ];
            let track = p.track_mut(tone).unwrap();
            track.show_automation = true;
            for target in &targets {
                let lane = lane_mut(track, target);
                lane.visible = true;
                for (i, shape) in shapes.into_iter().enumerate() {
                    lane.add(12_000 * (i as u64 + 1), 0.2 * i as f32, shape);
                }
            }
            master_lane_mut(&mut p.master, &AutomationTarget::Gain).add(0, -3.0, shapes[0]);

            let pattern = p.track(drums).unwrap().clips[0].id;
            let pattern = edit::clip_mut(p, pattern).unwrap();
            pattern.variations = vec![0, 1];
            let mut group = audiostrada_core::groups::TrackGroup::new("Band", [200, 80, 40]);
            group.tracks = vec![keys, drums];
            p.groups.push(group);
            for name in ["Before", "After"] {
                let taken = audiostrada_core::snapshot::MixSnapshot::capture(p, name);
                p.snapshots.push(taken);
            }
            p.punch_range = Some((10_000, 30_000));
            p.loop_range = Some((0, 48_000));
        });
    }
    h
}

fn show_action(pane: Pane) -> Action {
    match pane {
        Pane::Timeline => Action::ShowTimeline,
        Pane::Mixer => Action::ShowMixer,
        Pane::Browser => Action::ShowBrowser,
        Pane::Inspector => Action::ShowInspector,
        Pane::Markers => Action::ShowMarkers,
        Pane::PianoRoll => Action::ShowPianoRoll,
        Pane::Rack => Action::ShowRack,
        Pane::Strip => Action::ShowStrip,
    }
}

/// A panel shown alone with a track of the song selected: every control within it.
fn try_panel(name: &str, pane: Pane, track: &str) {
    try_panel_of(song(name), name, pane, track);
}

fn try_panel_of(mut h: Harness, name: &str, pane: Pane, track: &str) {
    let selected = named(&h.app.doc.borrow(), &[track]);
    let clips = h.project().track(selected[0]).unwrap().clips.clone();
    h.app.views.borrow_mut().timeline.selection = clips.iter().map(|c| c.id).collect();
    h.app.doc.borrow_mut().set_track_selection(selected);
    let drawn = |h: &Harness| {
        let tile = h.app.tree.tiles.find_pane(&pane)?;
        h.app.tree.tiles.rect(tile)
    };
    h.settle();
    if drawn(&h).is_none() {
        if layout::is_visible(&h.app.tree, pane) {
            // Behind another one: its tab.
            h.click(pane.title());
        } else {
            h.act(show_action(pane));
        }
        h.settle();
    }
    let area = drawn(&h).expect("the panel drawn");
    let tried = h.try_every_control(area);
    println!("{name}: {tried} controls");
    assert!(tried > 3, "{name}: {tried} controls only");
}

/// The windows some commands open: every control each one brings. Each in an application of
/// its own: a window left open, or opened by a click in another, would bring nothing new.
fn try_windows(name: &str, actions: &[Action]) {
    for &action in actions {
        let mut h = song(&format!("{name}-{action:?}"));
        h.act(Action::LayoutUncluttered);
        h.select_everything();
        let tried = h.try_every_new_control(|h| h.act(action));
        println!("{action:?}: {tried} controls");
        assert!(tried > 0, "{action:?} shows nothing");
    }
}

/// The effects are shared out between so many tests.
const PARTS: usize = 10;

/// The editors of effects in their windows, frames around them included.
fn try_editors(part: usize) {
    let mut h = Harness::with_song(&format!("try-editors-{part}"));
    h.act(Action::LayoutUncluttered);
    let tracks = h.project().tracks;
    let inserts = tracks.iter().flat_map(|t| {
        let channel = Channel::Track(t.id);
        t.inserts
            .iter()
            .map(move |i| (channel, i.id, i.effect.clone()))
    });
    let inserts: Vec<_> = inserts.collect();
    for (channel, insert, key) in inserts.into_iter().skip(part).step_by(PARTS) {
        let tried = h.try_every_new_control(|h| {
            h.app.views.borrow_mut().mixer.show_editor(channel, insert);
            h.frame(Vec::new());
        });
        println!("{key}: {tried} controls");
        assert!(tried > 5, "{key}: {tried} controls only");
        h.app.views.borrow_mut().mixer.close_editors();
        h.frame(Vec::new());
    }
}

macro_rules! sweeps {
    ($($name:ident => $try:expr;)+) => {
        $(#[test]
        fn $name() {
            $try;
        })+
    };
}

sweeps! {
    every_control_of_the_timeline_answers => try_panel("timeline", Pane::Timeline, "tone");
    every_control_of_the_mixer_answers => try_panel("mixer", Pane::Mixer, "Keys");
    every_control_of_the_browser_answers => try_panel("browser", Pane::Browser, "tone");
    every_control_of_the_inspector_answers => try_panel("inspector", Pane::Inspector, "tone");
    every_control_of_the_markers_answers => try_panel("markers", Pane::Markers, "tone");
    every_control_of_the_piano_roll_answers => try_panel("piano-roll", Pane::PianoRoll, "Keys");
    every_control_of_the_rack_answers => try_panel("rack", Pane::Rack, "Effects");
    every_control_of_the_strips_answers => try_panel("strip", Pane::Strip, "Keys");
    every_control_of_the_project_windows_answers => try_windows("project", &[
        Action::NewFromTemplate, Action::SaveAsTemplate, Action::ProjectVersions,
        Action::Export, Action::AddTracks, Action::AddFromTemplate,
    ]);
    every_control_of_the_preferences_answers => try_windows("preferences", &[
        Action::Preferences, Action::KeyboardShortcuts,
    ]);
    every_control_of_the_help_windows_answers => try_windows("help", &[
        Action::About, Action::License, Action::WhatsNew, Action::Setup, Action::ReportIssue,
        Action::Assistants, Action::CommandPalette, Action::CheckUpdates,
    ]);
    every_control_of_the_tool_windows_answers => try_windows("tools", &[
        Action::MetronomeSettings, Action::ReferenceTrack, Action::StripSilence,
        Action::ProcessClips,
    ]);
    every_control_of_express_mix_answers => try_windows("express", &[Action::PrepareTracks]);
    every_control_of_the_clip_editors_answers => try_windows("editors", &[
        Action::NoteEditor, Action::AudioEditor, Action::AutomationEditor,
    ]);
    every_control_of_the_effect_editors_answers_0 => try_editors(0);
    every_control_of_the_effect_editors_answers_1 => try_editors(1);
    every_control_of_the_effect_editors_answers_2 => try_editors(2);
    every_control_of_the_effect_editors_answers_3 => try_editors(3);
    every_control_of_the_effect_editors_answers_4 => try_editors(4);
    every_control_of_the_effect_editors_answers_5 => try_editors(5);
    every_control_of_the_effect_editors_answers_6 => try_editors(6);
    every_control_of_the_effect_editors_answers_7 => try_editors(7);
    every_control_of_the_effect_editors_answers_8 => try_editors(8);
    every_control_of_the_effect_editors_answers_9 => try_editors(9);
    every_control_of_a_mix_answers_in_the_timeline =>
        try_panel_of(mix("m-timeline"), "m-timeline", Pane::Timeline, "tone");
    every_control_of_a_mix_answers_in_the_mixer =>
        try_panel_of(mix("m-mixer"), "m-mixer", Pane::Mixer, "tone");
    every_control_of_a_mix_answers_in_the_inspector =>
        try_panel_of(mix("m-inspector"), "m-inspector", Pane::Inspector, "tone");
    every_control_of_a_mix_answers_in_the_rack =>
        try_panel_of(mix("m-rack"), "m-rack", Pane::Rack, "tone");
    every_control_of_a_mix_answers_in_the_strips =>
        try_panel_of(mix("m-strip"), "m-strip", Pane::Strip, "tone");
}
