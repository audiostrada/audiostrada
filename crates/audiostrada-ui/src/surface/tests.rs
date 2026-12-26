use audiostrada_core::automation::AutomationMode;

use super::*;
use crate::document::AppDirs;

fn at_level(db: f32) -> u16 {
    to_position(crate::widgets::fader_position(db))
}

fn digits(unit: &Unit, in_time: bool) -> String {
    position_digits(&unit.doc, unit.doc.player().position(), in_time)
}

/// A surface without a port, and the project it plays with.
struct Unit {
    surface: Surface,
    doc: Document,
    now: Instant,
}

impl Unit {
    /// A project of `count` tracks named T1, T2...
    fn new(count: usize) -> Self {
        let mut doc = Document::new(AppDirs::default());
        doc.history_mut().edit("Setup", |p| {
            for i in 1..=count {
                p.add_track(&format!("T{i}"));
            }
        });
        let mut unit = Self {
            surface: Surface::default(),
            doc,
            now: Instant::now(),
        };
        unit.shown();
        unit
    }

    fn send(&mut self, input: Input) -> Option<Action> {
        let action = self.surface.handle(&mut self.doc, 0, input, self.now);
        self.surface.turn(&mut self.doc, self.now);
        action
    }

    fn press(&mut self, button: u8) -> Option<Action> {
        let action = self.send(Input::Button { button, down: true });
        self.send(Input::Button {
            button,
            down: false,
        });
        action
    }

    fn touch(&mut self, fader: usize, down: bool) {
        self.send(Input::Touch { fader, down });
    }

    fn fader(&mut self, fader: usize, db: f32) {
        let position = at_level(db);
        self.send(Input::Fader { fader, position });
    }

    fn wait(&mut self, time: Duration) {
        self.now += time;
        self.surface.advance(&mut self.doc, self.now);
    }

    fn shown(&mut self) -> Vec<Vec<u8>> {
        self.surface.show(&mut self.doc);
        std::mem::take(&mut self.surface.units[0].out)
    }

    fn line(&self, line: usize) -> [String; STRIPS] {
        let message = self.surface.units[0].shown.lines[line].as_ref().unwrap();
        let text = String::from_utf8(message[7..message.len() - 1].to_vec()).unwrap();
        std::array::from_fn(|i| text[i * 7..(i + 1) * 7].trim().to_owned())
    }

    /// The whole second line, as a message shows on it.
    fn said(&self) -> String {
        self.surface
            .said
            .as_ref()
            .map(|s| s.0.clone())
            .unwrap_or_default()
    }

    fn gain(&self, track: usize) -> f32 {
        self.doc.project().tracks[track].gain_db
    }
}

#[test]
fn nothing_is_sent_twice() {
    let mut unit = Unit::new(3);
    assert!(unit.shown().is_empty());
    let id = unit.doc.project().tracks[1].id;
    unit.doc
        .history_mut()
        .edit("Gain", |p| p.track_mut(id).unwrap().gain_db = -10.0);
    assert_eq!(unit.shown(), [mackie::fader(1, at_level(-10.0))]);
    unit.send(Input::Ready { device: 0x15 });
    let all = unit.shown();
    assert!(all.len() > 40, "a unit switched on is sent everything");
    assert!(
        all.iter()
            .any(|m| m.starts_with(&[0xF0, 0, 0, 0x66, 0x15, 0x12]))
    );
}

#[test]
fn a_fader_moves_its_track_in_one_undo_step_and_is_sent_back() {
    let mut unit = Unit::new(2);
    unit.touch(1, true);
    for db in [-1.0, -3.0, -6.0] {
        unit.fader(1, db);
    }
    assert_eq!(unit.surface.units[0].out.len(), 3, "each move is sent back");
    assert_eq!(
        unit.shown().last().unwrap()[5],
        0x12,
        "only the display changes"
    );
    assert_eq!(unit.line(1)[1], "-6.0");
    unit.touch(1, false);
    assert!((unit.gain(1) + 6.0).abs() < 0.01);
    assert_eq!(unit.gain(0), 0.0);
    unit.shown();
    assert_eq!(unit.line(1)[1], "C");
    unit.doc.history_mut().undo();
    assert_eq!(unit.gain(1), 0.0);
    assert_eq!(unit.shown(), [mackie::fader(1, at_level(0.0))]);
}

#[test]
fn two_faders_moved_together_make_one_undo_step() {
    let mut unit = Unit::new(2);
    unit.touch(0, true);
    unit.touch(1, true);
    for db in [-1.0, -3.0, -6.0] {
        unit.fader(0, db);
        unit.fader(1, db);
    }
    unit.touch(0, false);
    unit.fader(1, -12.0);
    unit.touch(1, false);
    unit.doc.history_mut().undo();
    assert_eq!((unit.gain(0), unit.gain(1)), (0.0, 0.0));
}

#[test]
fn a_fader_that_feels_no_touch_is_let_go_after_a_while() {
    let mut unit = Unit::new(1);
    unit.fader(0, -6.0);
    assert!(unit.surface.next().is_some());
    unit.wait(LET_GO);
    assert!(unit.surface.holds.is_empty());
    unit.fader(0, -9.0);
    unit.wait(LET_GO);
    unit.doc.history_mut().undo();
    assert!((unit.gain(0) + 6.0).abs() < 0.01, "two moves, two steps");
}

#[test]
fn a_fader_moves_its_group_and_stands_where_its_vca_puts_it() {
    let mut unit = Unit::new(2);
    let id = |unit: &Unit, i: usize| unit.doc.project().tracks[i].id;
    let (a, b) = (id(&unit, 0), id(&unit, 1));
    unit.doc.history_mut().edit("VCA", |p| {
        let vca = routing::add_vca(p, "VCA");
        p.track_mut(vca).unwrap().gain_db = -6.0;
        let _ = routing::set_vca(p, a, Some(vca));
        let mut group = groups::TrackGroup::new("Group", [0; 3]);
        group.tracks = vec![a, b];
        p.groups = vec![group];
    });
    unit.shown();
    assert_eq!(unit.surface.units[0].shown.faders[0], Some(at_level(-6.0)));
    unit.fader(0, -10.0);
    assert!((unit.gain(0) + 4.0).abs() < 0.01);
    assert!((unit.gain(1) + 4.0).abs() < 0.01);
}

#[test]
fn a_touched_fader_writes_automation_until_it_is_released() {
    let mut unit = Unit::new(1);
    let id = unit.doc.project().tracks[0].id;
    unit.doc.history_mut().edit("Mode", |p| {
        p.track_mut(id).unwrap().automation_mode = AutomationMode::Touch;
    });
    let mut processor = unit.doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    let mut run = |doc: &mut Document| {
        for _ in 0..10 {
            processor.render(&mut storage.buffers(64));
            doc.update();
        }
    };
    unit.doc.player_mut().engine_mut().play();
    run(&mut unit.doc);
    unit.touch(0, true);
    unit.fader(0, -12.0);
    run(&mut unit.doc);
    unit.touch(0, false);
    let lane = &unit.doc.project().tracks[0].automation[0];
    assert_eq!(lane.target, AutomationTarget::Gain);
    assert!(lane.points.iter().any(|p| (p.value + 12.0).abs() < 0.01));
    assert_eq!(unit.gain(0), 0.0, "the track's own level stays");
}

#[test]
fn playback_started_with_a_fader_in_hand_writes_it_in_one_undo_step() {
    let mut unit = Unit::new(2);
    let id = unit.doc.project().tracks[0].id;
    unit.doc.history_mut().edit("Mode", |p| {
        let t = p.track_mut(id).unwrap();
        t.automation_mode = AutomationMode::Touch;
        t.gain_db = -3.0;
    });
    let mut processor = unit.doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    let mut run = |unit: &mut Unit| {
        for _ in 0..10 {
            processor.render(&mut storage.buffers(64));
            unit.doc.update();
            unit.surface.advance(&mut unit.doc, unit.now);
        }
    };
    unit.touch(0, true);
    unit.touch(1, true);
    unit.doc.player_mut().engine_mut().play();
    run(&mut unit);
    // The other track's level is its own, moved while the first is written.
    for db in [-1.0, -2.0, -4.0, -6.0] {
        unit.fader(1, db);
        run(&mut unit);
    }
    assert!(!unit.doc.project().tracks[0].automation.is_empty());
    unit.touch(0, false);
    unit.touch(1, false);
    run(&mut unit);
    assert!(
        unit.doc
            .automation_value(Channel::Track(id), &AutomationTarget::Gain)
            .is_none_or(|v| (v + 3.0).abs() < 0.1),
        "nothing is held once let go"
    );
    let mut steps = 0;
    while unit.doc.history().undo_label() != Some("Mode") {
        unit.doc.history_mut().undo();
        steps += 1;
    }
    assert!(steps <= 3, "{steps} undo steps");
}

#[test]
fn a_unit_switched_on_again_holds_nothing_and_one_gone_silent_is_lost() {
    let mut unit = Unit::new(1);
    unit.touch(0, true);
    unit.send(Input::Ready { device: 0x14 });
    assert!(unit.surface.holds.is_empty());
    unit.shown();
    let start = unit.now;
    unit.surface.units[0].ask(start + ASK_EVERY);
    assert_eq!(unit.surface.units[0].out, [mackie::query(0x14)]);
    assert!(!unit.surface.units[0].lost_at(start + ASK_EVERY));
    assert!(unit.surface.units[0].lost_at(start + ASK_EVERY + ANSWER));
    // It answers: nothing is sent again.
    unit.now = start + ASK_EVERY;
    unit.surface.units[0].out.clear();
    unit.touch(0, true);
    unit.send(Input::Ready { device: 0x14 });
    assert!(!unit.surface.units[0].lost_at(unit.now + ANSWER));
    assert_eq!(unit.surface.holds.len(), 1);
    unit.touch(0, false);
    assert!(unit.shown().is_empty());
    // One that never answered is never asked.
    let mut quiet = Unit::new(1);
    quiet.surface.units[0].ask(quiet.now + 10 * ASK_EVERY);
    assert!(quiet.surface.units[0].out.is_empty());
}

#[test]
fn steps_received_before_the_next_block_add_up() {
    let mut unit = Unit::new(1);
    let _processor = unit.doc.processor(48_000, 64);
    let beat = crate::transport::step_length(unit.doc.project(), 0, Some(1.0));
    for _ in 0..3 {
        unit.send(Input::Jog { steps: 1 });
    }
    assert_eq!(unit.surface.position(&unit.doc), 3 * beat);
    unit.press(button::FORWARD);
    unit.press(button::FORWARD);
    assert_eq!(unit.surface.position(&unit.doc), 8 * beat);
}

#[test]
fn the_wheel_follows_the_beats_of_the_bars() {
    let mut unit = Unit::new(1);
    unit.doc.history_mut().edit("Signature", |p| {
        p.tempo = audiostrada_core::tempo::TempoMap::constant(120.0, 7, 8);
    });
    let eighth = u64::from(unit.doc.project().sample_rate) / 4;
    unit.send(Input::Jog { steps: 1 });
    assert_eq!(unit.doc.player().position(), eighth);
    unit.send(Input::Jog { steps: 7 });
    assert_eq!(unit.doc.player().position(), 8 * eighth);
    unit.doc.player_mut().locate(7 * eighth + 1000);
    unit.send(Input::Jog { steps: -1 });
    assert_eq!(unit.doc.player().position(), 7 * eighth);
    unit.send(Input::Jog { steps: -1 });
    assert_eq!(unit.doc.player().position(), 6 * eighth);
}

#[test]
fn banks_go_through_the_tracks_and_a_fader_held_keeps_its_own() {
    let mut unit = Unit::new(10);
    assert_eq!(unit.line(0)[7], "T8");
    unit.touch(0, true);
    unit.press(button::BANK_RIGHT);
    unit.shown();
    assert_eq!(unit.line(0)[..3], ["T9", "T10", ""]);
    unit.fader(0, -6.0);
    assert!((unit.gain(0) + 6.0).abs() < 0.01, "T1 is still in hand");
    assert_eq!(unit.gain(8), 0.0);
    unit.touch(0, false);
    unit.press(button::BANK_RIGHT);
    unit.press(button::CHANNEL_RIGHT);
    unit.press(button::CHANNEL_LEFT);
    unit.shown();
    assert_eq!(unit.line(0)[0], "T8");
    unit.press(button::BANK_LEFT);
    unit.shown();
    assert_eq!(unit.line(0)[0], "T1");
}

#[test]
fn an_encoder_pans_and_centers_when_pressed() {
    let mut unit = Unit::new(1);
    unit.send(Input::Encoder {
        strip: 0,
        steps: -5,
    });
    assert!((unit.doc.project().tracks[0].pan + 0.1).abs() < 1e-4);
    unit.shown();
    assert_eq!(unit.line(1)[0], "L10");
    unit.press(button::ENCODER);
    assert_eq!(unit.doc.project().tracks[0].pan, 0.0);
    // Pushed right after a change of bank, it is on the track now shown.
    let mut unit = Unit::new(10);
    unit.doc.history_mut().edit("Pan", |p| {
        let id = p.tracks[8].id;
        p.track_mut(id).unwrap().pan = 0.5;
    });
    unit.send(Input::Encoder { strip: 0, steps: 5 });
    unit.press(button::BANK_RIGHT);
    unit.press(button::ENCODER);
    let pans = [0, 8].map(|i| unit.doc.project().tracks[i].pan);
    assert!((pans[0] - 0.1).abs() < 1e-4 && pans[1] == 0.0, "{pans:?}");
    unit.send(Input::Encoder { strip: 5, steps: 1 });
}

#[test]
fn the_switches_of_a_strip_light_up() {
    let mut unit = Unit::new(2);
    for row in [button::ARM, button::SOLO, button::MUTE, button::SELECT] {
        unit.press(row + 1);
        unit.shown();
        assert_eq!(
            unit.surface.units[0].shown.lights[usize::from(row) + 1],
            Some(true)
        );
        assert_eq!(
            unit.surface.units[0].shown.lights[usize::from(row)],
            Some(false)
        );
    }
    let track = &unit.doc.project().tracks[1];
    assert!(track.armed && track.solo && track.mute);
    for row in [button::ARM, button::SOLO, button::MUTE, button::SELECT] {
        unit.press(row + 7);
    }
}

#[test]
fn the_transport_goes_through_the_commands() {
    let mut unit = Unit::new(1);
    assert_eq!(unit.press(button::PLAY), Some(Action::PlayPause));
    assert_eq!(unit.press(button::STOP), Some(Action::Stop));
    assert_eq!(unit.press(button::RECORD), Some(Action::Record));
    assert_eq!(unit.press(button::UNDO), Some(Action::Undo));
    let shift = |down| Input::Button {
        button: button::SHIFT,
        down,
    };
    unit.send(shift(true));
    assert_eq!(unit.press(button::UNDO), Some(Action::Redo));
    unit.send(shift(false));
    assert_eq!(unit.press(0x7F), None);
}

#[test]
fn the_wheel_goes_beat_by_beat_and_finer_with_shift() {
    let mut unit = Unit::new(1);
    let beat = crate::transport::step_length(unit.doc.project(), 0, Some(1.0));
    unit.send(Input::Jog { steps: 3 });
    assert_eq!(unit.doc.player().position(), 3 * beat);
    unit.send(Input::Button {
        button: button::SHIFT,
        down: true,
    });
    unit.send(Input::Jog { steps: -1 });
    assert_eq!(unit.doc.player().position(), 3 * beat - beat / 4);
    unit.send(Input::Button {
        button: button::SHIFT,
        down: false,
    });
    unit.send(Input::Jog { steps: -1 });
    assert_eq!(unit.doc.player().position(), 2 * beat);
    unit.send(Input::Jog { steps: -9 });
    assert_eq!(unit.doc.player().position(), 0);
}

#[test]
fn the_position_shows_in_beats_or_in_time() {
    let mut unit = Unit::new(1);
    let beat = crate::transport::step_length(unit.doc.project(), 0, Some(1.0));
    unit.doc.player_mut().locate(5 * beat);
    assert_eq!(digits(&unit, false), "  2 2  000");
    let sent = unit.shown();
    assert_eq!(sent, [mackie::digit(2, b'2'), mackie::digit(4, b'2')]);
    unit.press(button::TIME_BEATS);
    unit.shown();
    let light = |b: u8| unit.surface.units[0].shown.lights[usize::from(b)];
    assert_eq!(light(button::TIME_LIGHT), Some(true));
    assert_eq!(light(button::BEATS_LIGHT), Some(false));
    let rate = u64::from(unit.doc.project().sample_rate);
    unit.doc.player_mut().locate(rate * 3725 + rate / 2);
    assert_eq!(digits(&unit, true), "  10205500");
}

#[test]
fn meters_follow_the_levels_without_a_flood() {
    let steps = [-90.0, METER_FLOOR, -55.0, -20.0, -1.0, 0.0, 6.0].map(meter_step);
    assert_eq!(steps, [0, 0, 1, 5, 11, 12, 12]);
    let mut unit = Unit::new(1);
    let now = unit.now;
    unit.surface.show_meters(&unit.doc, now);
    let first = std::mem::take(&mut unit.surface.units[0].out);
    assert_eq!(first.len(), 2 * STRIPS + 1, "asked for, then all down");
    unit.surface.show_meters(&unit.doc, now + 10 * METER_AGAIN);
    assert!(unit.surface.units[0].out.is_empty(), "silence is said once");
    unit.surface.units[0].shown.meters[0] = Some((3, now));
    unit.surface.show_meters(&unit.doc, now + 11 * METER_AGAIN);
    assert_eq!(unit.surface.units[0].out, [mackie::meter(0, 0)]);
}

#[test]
fn forward_goes_bar_by_bar_while_held_and_rewind_comes_back() {
    let mut unit = Unit::new(1);
    let bar = crate::transport::step_length(unit.doc.project(), 0, None);
    let hold = |button, down| Input::Button { button, down };
    unit.send(hold(button::FORWARD, true));
    assert_eq!(unit.doc.player().position(), bar);
    unit.wait(REPEAT_WAIT);
    assert_eq!(unit.doc.player().position(), 2 * bar);
    unit.send(hold(button::FORWARD, false));
    unit.wait(REPEAT_WAIT);
    assert_eq!(unit.doc.player().position(), 2 * bar);
    unit.press(button::REWIND);
    assert_eq!(unit.doc.player().position(), bar);
    unit.press(button::REWIND);
    unit.press(button::REWIND);
    assert_eq!(unit.doc.player().position(), 0);
}

/// Two tracks sending to a bus, the first with an equalizer and a compressor.
fn mixed() -> (Unit, TrackId) {
    let mut unit = Unit::new(2);
    let ids: Vec<_> = unit.doc.project().tracks.iter().map(|t| t.id).collect();
    let mut bus = ids[0];
    unit.doc.history_mut().edit("Mix", |p| {
        bus = routing::add_bus(p, "Hall");
        for id in &ids {
            routing::add_send(p, *id, bus).unwrap();
        }
        for effect in ["compressor", "eq"] {
            routing::add_insert(p, Channel::Track(ids[0]), effect, Default::default());
        }
    });
    unit.doc.select_track(ids[0], SelectMode::Only);
    unit.shown();
    (unit, bus)
}

impl Unit {
    fn send_gain(&self, track: usize) -> f32 {
        self.doc.project().tracks[track].sends[0].gain_db
    }

    fn param(&self, effect: &str, id: &str) -> f32 {
        let track = &self.doc.project().tracks[0];
        let insert = track.inserts.iter().find(|i| i.effect == effect).unwrap();
        let info = audiostrada_dsp::info(effect).unwrap();
        let default = info.params.iter().find(|p| p.id == id).unwrap().default;
        insert.params.get(id).copied().unwrap_or(default)
    }

    fn turn(&mut self, strip: usize, steps: i32) {
        self.send(Input::Encoder { strip, steps });
    }

    fn lit(&self, button: u8) -> bool {
        self.surface.units[0].shown.lights[usize::from(button)] == Some(true)
    }
}

#[test]
fn encoders_set_the_sends_and_flipped_the_faders_do() {
    let (mut unit, _) = mixed();
    unit.press(button::SENDS);
    unit.shown();
    assert_eq!(unit.said(), "Sends to Hall");
    assert!(unit.lit(button::SENDS) && !unit.lit(button::PAN));
    let before = unit.send_gain(0);
    unit.turn(0, 5);
    assert!(unit.send_gain(0) > before);
    assert_eq!(unit.send_gain(1), before, "only that of its track");
    unit.press(button::ENCODER + 1);
    assert!(unit.doc.project().tracks[1].sends[0].mute);
    unit.shown();
    assert_eq!(unit.line(1)[1], "Muted");

    unit.press(button::FLIP);
    unit.fader(1, -6.0);
    assert!((unit.send_gain(1) + 6.0).abs() < 0.02);
    assert_eq!(unit.gain(1), 0.0, "its level stays");
    unit.turn(1, -10);
    assert!(unit.gain(1) < 0.0, "the encoder has it");
    unit.press(button::ENCODER + 1);
    assert_eq!(unit.gain(1), 0.0);
    // The bus sends nowhere: its fader has nothing to set.
    unit.fader(2, -20.0);
    assert_eq!(unit.gain(2), 0.0);
    unit.fader(MASTER, -3.0);
    assert!((unit.doc.project().master.gain_db + 3.0).abs() < 0.02);
}

#[test]
fn the_sends_button_goes_from_a_bus_to_the_next() {
    let (mut unit, _) = mixed();
    let id = unit.doc.project().tracks[0].id;
    unit.doc.history_mut().edit("Bus", |p| {
        let echo = routing::add_bus(p, "Echo");
        routing::add_send(p, id, echo).unwrap();
    });
    let mut said = Vec::new();
    for _ in 0..3 {
        unit.press(button::SENDS);
        said.push(unit.said());
    }
    assert_eq!(said, ["Sends to Hall", "Sends to Echo", "Sends to Hall"]);
    let mut empty = Unit::new(1);
    empty.press(button::SENDS);
    empty.shown();
    assert_eq!(empty.said(), "No send in this project");
    empty.turn(0, 3);
    assert_eq!(empty.doc.project().tracks[0].pan, 0.0);
}

#[test]
fn an_effect_is_opened_from_the_list_and_its_parameters_are_turned() {
    let (mut unit, _) = mixed();
    unit.press(button::PLUGINS);
    unit.shown();
    unit.surface.said = None;
    unit.shown();
    assert_eq!(unit.line(0)[..3], ["Comp", "EQ", ""]);
    assert_eq!(unit.line(1)[..3], ["On", "On", ""]);
    // With Shift, pushing bypasses.
    let shift = |down| Input::Button {
        button: button::SHIFT,
        down,
    };
    unit.send(shift(true));
    unit.press(button::ENCODER);
    unit.send(shift(false));
    assert!(unit.doc.project().tracks[0].inserts[0].bypass);

    unit.press(button::ENCODER);
    unit.shown();
    assert!(unit.said().starts_with("T1: "), "{}", unit.said());
    let info = audiostrada_dsp::info("compressor").unwrap();
    let threshold = &info.params[1];
    let first = threshold.id;
    let before = unit.param("compressor", first);
    unit.turn(1, -7);
    let turned = unit.param("compressor", first);
    assert!(turned < before, "{first}: {before} then {turned}");
    unit.shown();
    assert_eq!(unit.line(1)[1], "-22.2");
    unit.press(button::ENCODER + 1);
    assert_eq!(unit.param("compressor", first), threshold.default);
    unit.doc.history_mut().undo();
    assert_eq!(unit.param("compressor", first), before);

    // Down goes to the next effect, up comes back, the button to the list.
    unit.press(button::DOWN);
    assert_eq!(
        unit.surface.insert,
        Some(unit.doc.project().tracks[0].inserts[1].id)
    );
    unit.press(button::DOWN);
    unit.press(button::UP);
    assert_eq!(
        unit.surface.insert,
        Some(unit.doc.project().tracks[0].inserts[0].id)
    );
    unit.press(button::PLUGINS);
    assert!(unit.surface.listing());
}

#[test]
fn names_are_told_apart_in_six_characters() {
    let names = [
        ("Gain", "Gain"),
        ("Strada-MB-Comp", "MB-Com"),
        ("Threshold", "Thresh"),
        ("Band 1 frequency", "B1Freq"),
        ("Fréquence bande 1", "FréqB1"),
        ("Q bande 1", "QBand1"),
        ("Pedal 2", "Pedal2"),
        ("Gate release", "GRelea"),
        ("Kick out", "KicOut"),
        ("a b c d e f g h", "ABCDEF"),
        ("", ""),
    ];
    for (name, short) in names {
        assert_eq!(aim::short_name(name), short);
    }
    // Few parameters of a page of the built-in effects read the same.
    let mut same = 0;
    for effect in audiostrada_dsp::EFFECTS.iter() {
        for page in effect.params.chunks(STRIPS) {
            let names: std::collections::HashSet<_> =
                page.iter().map(|p| aim::short_name(p.name)).collect();
            same += page.len() - names.len();
        }
    }
    assert!(same < 10, "{same}");
}

#[test]
fn parameters_go_by_pages_and_a_choice_by_whole_steps() {
    let (mut unit, _) = mixed();
    unit.press(button::PLUGINS);
    unit.press(button::ENCODER);
    let info = audiostrada_dsp::info("compressor").unwrap();
    assert!(info.params.len() > STRIPS);
    unit.press(button::RIGHT);
    unit.shown();
    assert_eq!(unit.surface.page, 1);
    unit.surface.said = None;
    unit.shown();
    let second = tr(info.params[STRIPS].name);
    assert_eq!(unit.line(0)[0], aim::short_name(second));
    for _ in 0..9 {
        unit.press(button::RIGHT);
    }
    assert!(unit.surface.page < info.params.len().div_ceil(STRIPS));
    let (at, p) = (info.params.iter().enumerate())
        .find(|(_, p)| p.stepped())
        .unwrap();
    while unit.surface.page > at / STRIPS {
        unit.press(button::LEFT);
    }
    let strip = at % STRIPS;
    unit.turn(strip, -50);
    assert_eq!(unit.param("compressor", p.id), p.min);
    unit.turn(strip, 1);
    assert_eq!(unit.param("compressor", p.id), p.min + 1.0);
    // Pushed, it goes round.
    for _ in 0..(p.max - p.min) as i32 {
        unit.press(button::ENCODER + strip as u8);
    }
    assert_eq!(unit.param("compressor", p.id), p.min);
}

#[test]
fn the_equalizer_and_the_instrument_have_their_buttons() {
    let (mut unit, _) = mixed();
    unit.press(button::EQ);
    let eq = unit.doc.project().tracks[0].inserts[1].id;
    assert_eq!(unit.surface.params_of.map(|p| p.1), Some(eq));
    unit.press(button::INSTRUMENT);
    assert_eq!(unit.said(), "No instrument on T1");
    // Its faders keep the levels, even flipped.
    unit.press(button::FLIP);
    unit.fader(0, -6.0);
    assert!((unit.gain(0) + 6.0).abs() < 0.02);
    let id = unit.doc.project().tracks[1].id;
    unit.doc.history_mut().edit("Synth", |p| {
        routing::add_insert(p, Channel::Track(id), "synth", Default::default());
    });
    // The arrows and Select choose another track, whose instrument comes.
    unit.press(button::SELECT + 1);
    unit.shown();
    assert_eq!(
        unit.surface.params_of.map(|p| p.0),
        Some(Channel::Track(id))
    );
    unit.press(button::EQ);
    assert_eq!(unit.said(), "No equalizer on T2");
    assert_eq!(unit.press(button::UP), Some(Action::SelectPreviousTrack));
    unit.doc.select_master();
    unit.press(button::PLUGINS);
    assert_eq!(unit.said(), "No effect on Master");
    let mut none = Unit::new(1);
    none.doc.set_track_selection(Vec::new());
    none.press(button::PLUGINS);
    assert_eq!(none.said(), "Select a track to set its effects");
    none.press(button::LATCH);
    assert_eq!(none.said(), "Select a track to set its automation");
}

#[test]
fn a_parameter_turned_in_touch_mode_is_written_and_let_go() {
    let (mut unit, _) = mixed();
    unit.press(button::TOUCH_MODE);
    unit.press(button::PLUGINS);
    unit.press(button::ENCODER);
    let mut processor = unit.doc.processor(48_000, 64);
    let mut storage = audiostrada_io::ChannelBuffers::new(0, 2, 64);
    unit.doc.player_mut().engine_mut().play();
    for steps in [0, -3, -3] {
        for _ in 0..10 {
            processor.render(&mut storage.buffers(64));
            unit.doc.update();
        }
        if steps != 0 {
            unit.turn(0, steps);
        }
    }
    let track = &unit.doc.project().tracks[0];
    let param = AutomationTarget::Param {
        insert: track.inserts[0].id,
        param: audiostrada_dsp::info("compressor").unwrap().params[0]
            .id
            .into(),
    };
    assert!(track.automation.iter().any(|l| l.target == param));
    unit.wait(LET_GO);
    assert!(unit.surface.holds.is_empty());
}

#[test]
fn the_automation_buttons_set_the_mode_of_the_tracks_selected() {
    let mut unit = Unit::new(3);
    let ids: Vec<_> = unit.doc.project().tracks.iter().map(|t| t.id).collect();
    unit.doc.set_track_selection(ids[..2].to_vec());
    let modes = |unit: &Unit| {
        let tracks = &unit.doc.project().tracks;
        tracks.iter().map(|t| t.automation_mode).collect::<Vec<_>>()
    };
    use AutomationMode::{Latch, Off, Read};
    unit.press(button::LATCH);
    unit.shown();
    assert_eq!(modes(&unit), [Latch, Latch, Read]);
    assert!(unit.lit(button::LATCH) && !unit.lit(button::READ));
    unit.press(button::READ);
    assert_eq!(modes(&unit), [Read; 3]);
    unit.press(button::READ);
    assert_eq!(modes(&unit), [Off, Off, Read], "pressed again");
    unit.doc.select_master();
    unit.press(button::TRIM);
    assert_eq!(
        unit.doc.project().master.automation_mode,
        AutomationMode::Trim
    );
    assert_eq!(modes(&unit), [Off, Off, Read]);
}

#[test]
fn the_arrows_go_through_the_tracks_and_the_markers_or_zoom() {
    let mut unit = Unit::new(2);
    assert_eq!(unit.press(button::DOWN), Some(Action::SelectNextTrack));
    assert_eq!(unit.press(button::LEFT), Some(Action::PreviousMarker));
    assert_eq!(unit.press(button::RIGHT), Some(Action::NextMarker));
    unit.press(button::ZOOM);
    let zooms = [button::UP, button::DOWN, button::LEFT, button::RIGHT].map(|b| unit.press(b));
    let expected = [
        Action::TallerTracks,
        Action::ShorterTracks,
        Action::ZoomOut,
        Action::ZoomIn,
    ];
    assert_eq!(zooms, expected.map(Some));
    // Held, it goes on.
    unit.send(Input::Button {
        button: button::RIGHT,
        down: true,
    });
    unit.now += REPEAT_WAIT;
    let again = unit.surface.advance(&mut unit.doc, unit.now);
    assert_eq!(again, Some(Action::ZoomIn));
    assert_eq!(unit.surface.advance(&mut unit.doc, unit.now), None);
}

#[test]
fn the_function_buttons_run_the_commands_chosen() {
    let mut unit = Unit::new(1);
    assert_eq!(unit.press(button::F1), None);
    unit.surface.keys = vec![(0, Action::Split), (7, Action::Heal)];
    assert_eq!(unit.press(button::F1), Some(Action::Split));
    assert_eq!(unit.press(button::F1 + 1), None);
    assert_eq!(unit.press(button::F1 + 7), Some(Action::Heal));
}

#[test]
fn a_view_shows_the_tracks_of_a_kind_until_pressed_again() {
    let (mut unit, _) = mixed();
    let id = unit.doc.project().tracks[1].id;
    unit.doc.history_mut().edit("Kinds", |p| {
        routing::add_insert(p, Channel::Track(id), "synth", Default::default());
        routing::add_bus(p, "Drums");
        routing::add_vca(p, "All");
        p.track_mut(id).unwrap().armed = true;
    });
    let mut names = |button| {
        unit.press(button);
        unit.shown();
        let line = unit.line(0);
        line.into_iter()
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(button::VIEW_AUDIO), ["T1"]);
    assert_eq!(names(button::VIEW_INSTRUMENTS), ["T2"]);
    assert_eq!(names(button::VIEW_AUX), ["Hall"]);
    assert_eq!(names(button::VIEW_BUSES), ["Hall", "Drums"]);
    assert_eq!(names(button::VIEW_INPUTS), ["T2"]);
    assert_eq!(names(button::VIEW_USER), ["All"]);
    let all = ["T1", "T2", "Hall", "Drums", "All"];
    assert_eq!(names(button::VIEW_USER), all);
    assert!(unit.lit(button::VIEW_ALL));
}

#[test]
fn scrub_lets_the_song_be_heard_under_the_wheel_and_stays_where_it_stops() {
    let mut unit = Unit::new(1);
    let beat = crate::transport::step_length(unit.doc.project(), 0, Some(1.0));
    unit.press(button::SCRUB);
    unit.send(Input::Jog { steps: 4 });
    assert!(unit.doc.player().engine().playing());
    assert!(!unit.surface.is_playing(&unit.doc), "Play stays dark");
    unit.send(Input::Jog { steps: 1 });
    assert_eq!(unit.surface.position(&unit.doc), beat + beat / 4);
    unit.wait(SCRUB);
    assert!(!unit.doc.player().engine().playing());
    assert_eq!(unit.doc.player().position(), beat + beat / 4);
    // Play takes over from the wheel.
    unit.send(Input::Jog { steps: 1 });
    assert_eq!(unit.press(button::PLAY), Some(Action::PlayPause));
    assert!(!unit.doc.player().engine().playing());
    // Nothing is heard while a track writes its automation.
    unit.doc
        .select_track(unit.doc.project().tracks[0].id, SelectMode::Only);
    unit.press(button::WRITE);
    unit.send(Input::Jog { steps: 1 });
    assert!(!unit.doc.player().engine().playing());
}

#[test]
fn units_side_by_side_go_on_from_one_another() {
    let mut unit = Unit::new(20);
    unit.surface.units.insert(0, super::Unit::new(false));
    unit.surface.show(&mut unit.doc);
    let names = |unit: &Unit, u: usize| {
        let message = unit.surface.units[u].shown.lines[0].clone().unwrap();
        String::from_utf8(message[7..10].to_vec()).unwrap()
    };
    assert_eq!(
        (names(&unit, 0), names(&unit, 1)),
        ("T1 ".into(), "T9 ".into())
    );
    let mut send = |u: usize, input| {
        let action = unit.surface.handle(&mut unit.doc, u, input, unit.now);
        unit.surface.show(&mut unit.doc);
        action
    };
    let position = at_level(-6.0);
    send(1, Input::Fader { fader: 2, position });
    // An extension has no master.
    let fader = MASTER;
    send(0, Input::Fader { fader, position });
    let button = button::BANK_RIGHT;
    send(1, Input::Button { button, down: true });
    let button = button::MUTE;
    send(0, Input::Button { button, down: true });
    assert!((unit.gain(10) + 6.0).abs() < 0.02);
    assert_eq!(unit.doc.project().master.gain_db, 0.0);
    assert!(unit.doc.project().tracks[16].mute);
    let extension = &unit.surface.units[0].shown;
    assert!(extension.digits[0].is_none() && extension.assignment.is_none());
    // Switched on again, it alone is sent everything.
    for u in &mut unit.surface.units {
        u.out.clear();
    }
    let device = 0x15;
    unit.surface
        .handle(&mut unit.doc, 0, Input::Ready { device }, unit.now);
    unit.surface.show(&mut unit.doc);
    assert!(unit.surface.units[0].out.len() > 30);
    assert!(unit.surface.units[1].out.is_empty());
}

#[test]
fn the_displays_that_can_take_the_colors_of_the_tracks() {
    let mut unit = Unit::new(1);
    let id = unit.doc.project().tracks[0].id;
    let paint = |unit: &mut Unit, color| {
        unit.doc
            .history_mut()
            .edit("Color", |p| p.track_mut(id).unwrap().color = color);
    };
    paint(&mut unit, [220, 40, 40]);
    assert!(unit.shown().is_empty());
    unit.surface.units[0].colored = true;
    let sent = unit.shown();
    assert_eq!(sent[0][6..8], [1, 7]);
    assert!(unit.shown().is_empty());
}

#[test]
fn a_message_gives_the_display_back_after_a_while() {
    let (mut unit, _) = mixed();
    unit.press(button::SENDS);
    unit.shown();
    let line = |unit: &Unit| {
        let line = unit.surface.units[0].shown.lines[1].clone().unwrap();
        String::from_utf8(line[7..63].to_vec()).unwrap()
    };
    assert!(line(&unit).starts_with("Sends to Hall"));
    assert!(unit.surface.next().is_some());
    unit.wait(SAID);
    unit.shown();
    assert!(!line(&unit).starts_with("Sends to Hall"));
}

#[test]
fn the_parameters_of_a_plugin_are_turned_with_its_own_texts() {
    let dir = audiostrada_core::scratch::dir("surface-plugin");
    let library =
        audiostrada_test_plugin::built_library().expect("the test plugin is built with the tests");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(library, dir.join("test-gain.clap")).unwrap();
    let mut database = audiostrada_plugins::scan::Database::default();
    database.refresh(std::slice::from_ref(&dir), audiostrada_plugins::scan_file);
    let mut unit = Unit::new(1);
    let id = unit.doc.project().tracks[0].id;
    unit.doc.set_plugins(database);
    unit.doc.history_mut().edit("Plugin", |p| {
        let key = "clap:com.audiostrada.test-gain";
        routing::add_insert(p, Channel::Track(id), key, Default::default());
    });
    unit.doc.select_track(id, SelectMode::Only);
    unit.press(button::PLUGINS);
    unit.press(button::ENCODER);
    for _ in 0..500 {
        unit.doc.update();
        unit.shown();
        if !unit.surface.params.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    unit.surface.said = None;
    unit.shown();
    assert_eq!(
        (unit.line(0)[0].as_str(), unit.line(1)[0].as_str()),
        ("Gain", "0.0dB")
    );
    unit.turn(0, -10);
    let track = &unit.doc.project().tracks[0];
    let gain = *track.inserts[0].params.values().next().unwrap();
    assert!(gain < 0.0);
    unit.shown();
    assert_eq!(unit.line(1)[0], format!("{gain:.1}dB"));
    unit.press(button::ENCODER);
    let track = &unit.doc.project().tracks[0];
    assert_eq!(track.inserts[0].params.values().next(), Some(&0.0));
}
