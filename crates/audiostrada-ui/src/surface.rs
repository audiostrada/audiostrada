//! A control surface on the mixer and the transport: eight strips over the tracks shown, a bank
//! at a time, and the master's fader.

use std::time::{Duration, Instant};

use audiostrada_core::automation::AutomationTarget;
use audiostrada_core::groups;
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{Track, TrackId, TrackKind};
use audiostrada_midi::devices::ControlPort;
use audiostrada_midi::mackie::{
    self, DIGITS, FADER_MAX, FADERS, Input, MASTER, METER_MAX, STRIPS, button,
};

use crate::actions::Action;
use crate::document::{Document, SelectMode};
use crate::i18n::tr;
use crate::mixer;
use crate::trf;
use crate::widgets::{METER_FLOOR, fader_db, fader_position};

/// How long after its last move an encoder, or a fader that does not feel touches, is let go.
const LET_GO: Duration = Duration::from_millis(500);
/// Rewind and forward held: the wait before they repeat, then between two bars.
const SEEK_WAIT: Duration = Duration::from_millis(400);
const SEEK_REPEAT: Duration = Duration::from_millis(150);
/// Meters are sent this often at most, and again after a while: some units let them fall alone.
const METER_EVERY: Duration = Duration::from_millis(40);
const METER_AGAIN: Duration = Duration::from_millis(250);
/// Levels the steps of a meter light up at, the last one at full scale.
const METER_STEPS: [f32; METER_MAX as usize] = [
    METER_FLOOR,
    -50.0,
    -40.0,
    -30.0,
    -20.0,
    -14.0,
    -10.0,
    -8.0,
    -6.0,
    -4.0,
    -2.0,
    0.0,
];
/// A unit silent for this long is asked whether it is there, then given this long to answer.
const ASK_EVERY: Duration = Duration::from_secs(5);
const ANSWER: Duration = Duration::from_secs(2);
/// Steps of the jog wheel in a beat, with Shift.
const JOG_FINE: u32 = 4;
/// Smallest move worth sending to a motor.
const FADER_STEP: u16 = 8;
const PAN_STEP: f32 = 0.02;
/// All the surface's moves held together make one undo step.
const GESTURE: &str = "surface";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Fader(usize),
    Encoder(usize),
}

/// A control in hand, on the channel it was taken on even if the bank changes meanwhile.
#[derive(Debug)]
struct Hold {
    control: Control,
    channel: Channel,
    /// When it is let go; `None` until the surface says so.
    until: Option<Instant>,
}

/// What the surface shows, to send only what changes.
#[derive(Debug)]
struct Shown {
    faders: [Option<u16>; FADERS],
    lights: [Option<bool>; 128],
    rings: [Option<Vec<u8>>; STRIPS],
    lines: [Option<[String; STRIPS]>; mackie::LINES],
    /// The meters are asked for, then their steps and overload lights.
    metering: bool,
    meters: [Option<(u8, Instant)>; STRIPS],
    overloads: [bool; STRIPS],
    meters_sent: Option<Instant>,
    digits: [Option<u8>; DIGITS],
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            faders: [None; FADERS],
            lights: [None; 128],
            rings: Default::default(),
            lines: Default::default(),
            metering: false,
            meters: [None; STRIPS],
            overloads: [false; STRIPS],
            meters_sent: None,
            digits: [None; DIGITS],
        }
    }
}

#[derive(Debug)]
pub struct Surface {
    port: Option<ControlPort>,
    /// Kept once the port is closed.
    last_log: String,
    out: Vec<Vec<u8>>,
    device: u8,
    /// First track of the bank, among those the mixer shows.
    first: usize,
    holds: Vec<Hold>,
    shift: bool,
    /// The position is shown in time instead of beats.
    in_time: bool,
    /// Rewind (-1) or forward (1) held, and when it moves next.
    seek: Option<(i32, Instant)>,
    /// Steps of the jog wheel not followed yet.
    jog: i32,
    /// Where the transport was sent, and where it was then: it goes there at the next block.
    sent: Option<(u64, u64)>,
    /// When the unit was last heard, once it has answered a query.
    heard: Option<Instant>,
    /// Asked whether it is still there, since when.
    asked: Option<Instant>,
    /// Playback was on at the last frame.
    playing: bool,
    shown: Shown,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            port: None,
            last_log: String::new(),
            out: Vec::new(),
            device: mackie::DEFAULT_DEVICE,
            first: 0,
            holds: Vec::new(),
            shift: false,
            in_time: false,
            seek: None,
            jog: 0,
            sent: None,
            heard: None,
            asked: None,
            playing: false,
            shown: Shown::default(),
        }
    }
}

/// The tracks in the mixer's order.
fn tracks(doc: &Document) -> Vec<TrackId> {
    let project = doc.project();
    routing::visible_tracks(project)
        .into_iter()
        .map(|(i, _)| project.tracks[i].id)
        .collect()
}

/// A channel's level as the mixer shows it, and what its VCA adds to its own.
fn level(doc: &Document, channel: Channel) -> Option<(f32, f32)> {
    let project = doc.project();
    let (own, offset) = match channel {
        Channel::Master => (project.master.gain_db, 0.0),
        Channel::Track(id) => {
            let track = project.track(id)?;
            (track.gain_db, mixer::vca_offset(doc, track))
        }
        Channel::Clip(_) => return None,
    };
    let own = doc
        .automation_value(channel, &AutomationTarget::Gain)
        .unwrap_or(own);
    Some((own + offset, offset))
}

fn pan(doc: &Document, track: &Track) -> Option<f32> {
    track.kind.carries_audio().then(|| {
        doc.automation_value(Channel::Track(track.id), &AutomationTarget::Pan)
            .unwrap_or(track.pan)
    })
}

/// Short enough for a strip's six characters, and in ASCII.
fn level_label(db: f32) -> String {
    if fader_position(db) <= 0.0 {
        "-inf".to_owned()
    } else {
        format!("{db:+.1}")
    }
}

fn pan_label(pan: f32) -> String {
    match (pan * 100.0).round() as i32 {
        0 => "C".to_owned(),
        p if p < 0 => format!("L{}", -p),
        p => format!("R{p}"),
    }
}

fn to_position(db: f32) -> u16 {
    (fader_position(db) * f32::from(FADER_MAX)).round() as u16
}

fn set_level(doc: &mut Document, channel: Channel, db: f32) {
    let Some((_, offset)) = level(doc, channel) else {
        return;
    };
    let db = db - offset;
    if doc.automation_gesture(channel, &AutomationTarget::Gain, Some(db)) {
        return;
    }
    match channel {
        Channel::Track(id) => {
            let name = doc.project().track(id).map_or("", |t| &t.name);
            let label = trf!("Gain {name}", name = name);
            let key = doc.gesture_key(GESTURE);
            doc.history_mut().edit_merged(&label, key, |p| {
                groups::set_gain_with(p, id, db, &[]);
            });
        }
        _ => {
            let key = doc.gesture_key(GESTURE);
            doc.history_mut()
                .edit_merged(tr("Master gain"), key, |p| p.master.gain_db = db);
        }
    }
}

fn set_pan(doc: &mut Document, id: TrackId, pan: f32) {
    if doc.automation_gesture(Channel::Track(id), &AutomationTarget::Pan, Some(pan)) {
        return;
    }
    let name = doc.project().track(id).map_or("", |t| &t.name);
    let label = trf!("Pan {name}", name = name);
    let key = doc.gesture_key(GESTURE);
    doc.history_mut()
        .edit_merged(&label, key, |p| groups::set_pan(p, id, pan));
}

/// The start of the bar after `position`, or of this one, then of the one before.
fn sought(doc: &Document, position: u64, direction: i32) -> u64 {
    let project = doc.project();
    let (tempo, rate) = (&project.tempo, project.sample_rate);
    let beat = tempo.sample_to_beat(position, rate);
    // Playing, the start of the bar has already gone by when the button comes again.
    let margin = if doc.player().engine().playing() {
        1.0
    } else {
        0.01
    };
    let at = tempo.beat_to_bbt(if direction > 0 {
        beat + 0.001
    } else {
        (beat - margin).max(0.0)
    });
    let to = tempo.bbt_to_beat(audiostrada_core::tempo::BarBeatTick {
        bar: at.bar + u32::from(direction > 0),
        beat: 1,
        tick: 0,
    });
    tempo.beat_to_sample(to, rate)
}

/// `steps` beats of the bars, or finer parts of a beat, from `position`, from one to the next.
fn jogged(doc: &Document, position: u64, steps: i32, fine: bool) -> u64 {
    let project = doc.project();
    let (tempo, rate) = (&project.tempo, project.sample_rate);
    let bar_start = |bar| {
        tempo.bbt_to_beat(audiostrada_core::tempo::BarBeatTick {
            bar,
            beat: 1,
            tick: 0,
        })
    };
    // The bar, the steps gone by in it, how many it has, and how long each is.
    let grid = |bar: u32| {
        let start = bar_start(bar);
        let signature = tempo.signature_at_beat(start + 0.001);
        let count = signature.numerator * if fine { JOG_FINE } else { 1 };
        (
            start,
            i64::from(count),
            signature.beats_per_bar() / f64::from(count),
        )
    };
    let at = tempo.sample_to_beat(position, rate);
    let mut bar = tempo.beat_to_bbt(at).bar;
    let (start, _, unit) = grid(bar);
    let within = (at - start) / unit;
    let mut step = if steps > 0 {
        (within + 0.01).floor() as i64
    } else {
        (within - 0.01).ceil() as i64
    } + i64::from(steps);
    while step >= grid(bar).1 {
        step -= grid(bar).1;
        bar += 1;
    }
    while step < 0 && bar > 1 {
        bar -= 1;
        step += grid(bar).1;
    }
    let (start, _, unit) = grid(bar);
    tempo.beat_to_sample((start + step.max(0) as f64 * unit).max(0.0), rate)
}

/// The step of a meter at this level.
fn meter_step(db: f32) -> u8 {
    if db <= METER_FLOOR {
        return 0;
    }
    METER_STEPS.iter().filter(|step| db >= **step).count() as u8
}

/// The position on ten digits: bars (3), beats (2), two blanks and ticks (3); or hours (3),
/// minutes (2), seconds (2) and milliseconds (3).
fn position_digits(doc: &Document, in_time: bool) -> String {
    let project = doc.project();
    let (position, rate) = (doc.player().position(), project.sample_rate.max(1));
    if in_time {
        let ms = position * 1000 / u64::from(rate);
        let seconds = ms / 1000;
        format!(
            "{:>3}{:02}{:02}{:03}",
            seconds / 3600 % 1000,
            seconds / 60 % 60,
            seconds % 60,
            ms % 1000
        )
    } else {
        let tempo = &project.tempo;
        let at = tempo.beat_to_bbt(tempo.sample_to_beat(position, rate));
        format!("{:>3}{:>2}  {:03}", at.bar % 1000, at.beat % 100, at.tick)
    }
}

impl Surface {
    /// Opens the surface on these two ports, closing the one before.
    pub fn open(
        &mut self,
        (input, output): (&str, &str),
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        self.close();
        self.port = Some(ControlPort::open(input, output, wake)?);
        (self.heard, self.asked) = (None, None);
        self.out.push(mackie::query(self.device));
        Ok(())
    }

    /// Leaves the surface dark and frees its ports.
    pub fn close(&mut self) {
        if let Some(port) = self.port.take() {
            for (i, _) in self
                .shown
                .lights
                .iter()
                .enumerate()
                .filter(|l| l.1 == &Some(true))
            {
                port.send(mackie::light(i as u8, false));
            }
            for strip in 0..STRIPS {
                port.send(mackie::ring(strip, None));
                port.send(mackie::meter(strip, 0));
                port.send(mackie::overload(strip, false));
            }
            for line in 0..mackie::LINES {
                port.send(mackie::display(self.device, line, &Default::default()));
            }
            for place in 0..DIGITS {
                port.send(mackie::digit(place, b' '));
            }
            self.last_log = port.log();
        }
        self.out.clear();
        self.shown = Shown::default();
        self.shift = false;
        self.seek = None;
        (self.jog, self.sent) = (0, None);
        (self.heard, self.asked) = (None, None);
        self.device = mackie::DEFAULT_DEVICE;
    }

    pub fn is_open(&self) -> bool {
        self.port.is_some()
    }

    /// What was said both ways, of the surface open or of the last one.
    pub fn log(&self) -> String {
        self.port
            .as_ref()
            .map_or_else(|| self.last_log.clone(), ControlPort::log)
    }

    /// Reads the surface, then shows the project on it. The commands it asks for are returned.
    pub fn poll(&mut self, doc: &mut Document) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.port.is_none() {
            self.let_go(doc);
            return actions;
        }
        let now = Instant::now();
        while let Some(message) = self.port.as_ref().and_then(ControlPort::receive) {
            if self.heard.is_some() {
                self.heard = Some(now);
            }
            if let Some(input) = mackie::decode(&message) {
                actions.extend(self.handle(doc, input, now));
            }
        }
        self.advance(doc, now);
        self.ask(now);
        self.show(doc);
        doc.update_levels();
        self.show_meters(doc, now);
        if let Some(port) = &self.port {
            for message in self.out.drain(..) {
                port.send(message);
            }
        }
        actions
    }

    /// When the surface needs another frame without a message from it.
    pub fn next(&self) -> Option<Instant> {
        let holds = self.holds.iter().filter_map(|h| h.until);
        let ask = match (self.asked, self.heard) {
            (Some(asked), _) => Some(asked + ANSWER),
            (None, heard) => heard.map(|h| h + ASK_EVERY),
        };
        holds.chain(self.seek.map(|s| s.1)).chain(ask).min()
    }

    /// Asks a unit silent for a while whether it is there: plugged in again quickly under the
    /// same name, nothing else tells that its ports are dead. Only one that answers queries.
    fn ask(&mut self, now: Instant) {
        // Heard meanwhile, it is there even without an answer.
        if self
            .asked
            .is_some_and(|a| now >= a + ANSWER && self.heard.is_some_and(|h| h >= a))
        {
            self.asked = None;
        }
        if self.asked.is_none() && self.heard.is_some_and(|h| now >= h + ASK_EVERY) {
            self.asked = Some(now);
            self.out.push(mackie::query(self.device));
        }
    }

    /// The unit stopped answering: its ports are to be opened again.
    pub fn lost(&self) -> bool {
        self.lost_at(Instant::now())
    }

    fn lost_at(&self, now: Instant) -> bool {
        (self.asked.zip(self.heard)).is_some_and(|(a, h)| h < a && now >= a + ANSWER)
    }

    /// Where the transport is, or was sent and is about to be.
    fn position(&self, doc: &Document) -> u64 {
        let now = doc.player().position();
        match self.sent {
            Some((from, to)) if from == now => to,
            _ => now,
        }
    }

    fn locate(&mut self, doc: &mut Document, to: u64) {
        let from = doc.player().position();
        doc.player_mut().locate(to);
        self.sent = Some((from, to));
    }

    fn seek(&mut self, doc: &mut Document, direction: i32) {
        if doc.recording().is_none() {
            let to = sought(doc, self.position(doc), direction);
            self.locate(doc, to);
        }
    }

    /// Follows the wheel, the steps received together at once.
    fn turn(&mut self, doc: &mut Document) {
        let steps = std::mem::take(&mut self.jog);
        if steps != 0 && doc.recording().is_none() {
            let to = jogged(doc, self.position(doc), steps, self.shift);
            self.locate(doc, to);
        }
    }

    /// Another bank: an encoder, never felt let go, is on its new track at once.
    fn bank(&mut self, doc: &mut Document, first: usize) {
        self.release(doc, |h| matches!(h.control, Control::Encoder(_)));
        self.first = first;
    }

    /// Lets go of every control, before the project changes.
    pub fn let_go(&mut self, doc: &mut Document) {
        self.seek = None;
        self.release(doc, |_| true);
    }

    fn release(&mut self, doc: &mut Document, which: impl Fn(&Hold) -> bool) {
        let before = self.holds.len();
        self.holds.retain(|hold| {
            if !which(hold) {
                return true;
            }
            let target = match hold.control {
                Control::Fader(_) => AutomationTarget::Gain,
                Control::Encoder(_) => AutomationTarget::Pan,
            };
            doc.automation_gesture(hold.channel, &target, None);
            false
        });
        if self.holds.is_empty() && before > 0 {
            doc.history_mut().end_gesture();
        }
    }

    /// The channel `control` acts on: the one it was taken on, else the one of its strip, taken
    /// for a moment.
    fn hold(&mut self, doc: &Document, control: Control, now: Instant) -> Option<Channel> {
        if let Some(hold) = self.holds.iter_mut().find(|h| h.control == control) {
            if let Some(until) = &mut hold.until {
                *until = now + LET_GO;
            }
            return Some(hold.channel);
        }
        let channel = match control {
            Control::Fader(MASTER) => Channel::Master,
            Control::Fader(strip) | Control::Encoder(strip) => {
                Channel::Track(*tracks(doc).get(self.first + strip)?)
            }
        };
        self.holds.push(Hold {
            control,
            channel,
            until: Some(now + LET_GO),
        });
        Some(channel)
    }

    fn handle(&mut self, doc: &mut Document, input: Input, now: Instant) -> Option<Action> {
        match input {
            Input::Fader { fader, position } => {
                // Motors go back to the last position they were sent: each move is sent back.
                self.shown.faders[fader] = Some(position);
                self.out.push(mackie::fader(fader, position));
                let channel = self.hold(doc, Control::Fader(fader), now)?;
                let db = fader_db(f32::from(position) / f32::from(FADER_MAX));
                set_level(doc, channel, db);
            }
            Input::Touch { fader, down } => {
                let control = Control::Fader(fader);
                self.release(doc, |h| h.control == control);
                if down {
                    let channel = self.hold(doc, control, now)?;
                    if let Some(hold) = self.holds.last_mut() {
                        hold.until = None;
                    }
                    // Touched without a move, the level is held: automation stops moving it.
                    let (shown, offset) = level(doc, channel)?;
                    let target = AutomationTarget::Gain;
                    doc.automation_gesture(channel, &target, Some(shown - offset));
                }
            }
            Input::Encoder { strip, steps } => {
                let id = *tracks(doc).get(self.first + strip)?;
                pan(doc, doc.project().track(id)?)?;
                let Channel::Track(id) = self.hold(doc, Control::Encoder(strip), now)? else {
                    return None;
                };
                let now = pan(doc, doc.project().track(id)?)?;
                let turned = now + steps as f32 * PAN_STEP;
                set_pan(doc, id, turned.clamp(-1.0, 1.0));
            }
            Input::Jog { steps } => self.jog += steps,
            Input::Button { button, down } => {
                self.turn(doc);
                return self.press(doc, button, down, now);
            }
            Input::Ready { device } => {
                self.heard = Some(now);
                // The answer to `ask`: nothing changed.
                if self.asked.take().is_some() && self.device == device {
                    return None;
                }
                // Switched on: whatever was in hand is not any more.
                self.let_go(doc);
                self.shift = false;
                self.device = device;
                self.shown = Shown::default();
            }
        }
        None
    }

    fn press(
        &mut self,
        doc: &mut Document,
        button: u8,
        down: bool,
        now: Instant,
    ) -> Option<Action> {
        match button {
            button::SHIFT => {
                self.shift = down;
                return None;
            }
            button::REWIND | button::FORWARD => {
                self.seek = down.then(|| {
                    let direction = if button == button::REWIND { -1 } else { 1 };
                    self.seek(doc, direction);
                    (direction, now + SEEK_WAIT)
                });
                return None;
            }
            _ if !down => return None,
            _ => {}
        }
        if let Some(row) = [
            button::ARM,
            button::SOLO,
            button::MUTE,
            button::SELECT,
            button::ENCODER,
        ]
        .into_iter()
        .find(|row| (*row..row + STRIPS as u8).contains(&button))
        {
            let strip = usize::from(button - row);
            let id = *tracks(doc).get(self.first + strip)?;
            let track = doc.project().track(id)?.clone();
            match row {
                button::ARM if track.kind == TrackKind::Audio => {
                    mixer::flip_arm(doc, &track, false);
                }
                button::SOLO => mixer::flip_solo(doc, &track, false),
                button::MUTE => mixer::flip_mute(doc, &track, false),
                button::SELECT => doc.select_track(
                    id,
                    if self.shift {
                        SelectMode::Toggle
                    } else {
                        SelectMode::Only
                    },
                ),
                button::ENCODER if pan(doc, &track).is_some() => {
                    if let Channel::Track(id) = self.hold(doc, Control::Encoder(strip), now)? {
                        set_pan(doc, id, 0.0);
                    }
                }
                _ => {}
            }
            return None;
        }
        let playing = doc.player().engine().playing();
        match button {
            button::BANK_LEFT => self.bank(doc, self.first.saturating_sub(STRIPS)),
            button::BANK_RIGHT if self.first + STRIPS < tracks(doc).len() => {
                self.bank(doc, self.first + STRIPS);
            }
            button::CHANNEL_LEFT => self.bank(doc, self.first.saturating_sub(1)),
            button::CHANNEL_RIGHT if self.first + STRIPS < tracks(doc).len() => {
                self.bank(doc, self.first + 1);
            }
            button::TIME_BEATS => self.in_time = !self.in_time,
            // Pressed again while playing, Play does not stop as the space bar does.
            button::PLAY if !playing => return Some(Action::PlayPause),
            // Stopped already, Stop goes back to the start.
            button::STOP if playing => return Some(Action::PlayPause),
            button::STOP => return Some(Action::Stop),
            button::RECORD => return Some(Action::Record),
            button::CYCLE => return Some(Action::ToggleLoop),
            button::CLICK => return Some(Action::ToggleMetronome),
            button::MARKER => return Some(Action::AddMarker),
            button::SAVE => return Some(Action::Save),
            button::UNDO if self.shift => return Some(Action::Redo),
            button::UNDO => return Some(Action::Undo),
            _ => {}
        }
        None
    }

    /// Lets go of what stopped moving, repeats the buttons held.
    fn advance(&mut self, doc: &mut Document, now: Instant) {
        self.turn(doc);
        if self
            .sent
            .is_some_and(|(from, _)| from != doc.player().position())
        {
            self.sent = None;
        }
        // Playback started with a fader in hand: it is written from there.
        let playing = doc.player().engine().playing();
        if playing && !std::mem::replace(&mut self.playing, playing) {
            let touched = self.holds.iter().filter(|h| h.until.is_none());
            for channel in touched.map(|h| h.channel).collect::<Vec<_>>() {
                if let Some((shown, offset)) = level(doc, channel) {
                    let target = AutomationTarget::Gain;
                    doc.automation_gesture(channel, &target, Some(shown - offset));
                }
            }
        }
        self.playing = playing;
        self.release(doc, |h| h.until.is_some_and(|t| t <= now));
        if let Some((direction, at)) = self.seek
            && at <= now
        {
            self.seek(doc, direction);
            self.seek = Some((direction, now + SEEK_REPEAT));
        }
    }

    fn holds(&self, control: Control) -> bool {
        self.holds.iter().any(|h| h.control == control)
    }

    fn light(&mut self, button: u8, on: bool) {
        let shown = &mut self.shown.lights[usize::from(button)];
        if *shown != Some(on) {
            *shown = Some(on);
            self.out.push(mackie::light(button, on));
        }
    }

    /// Sends what changed since the last time.
    fn show(&mut self, doc: &Document) {
        let ids = tracks(doc);
        // Fewer tracks than before: the bank goes back to the last ones.
        if self.first >= ids.len() {
            self.first = ids.len().saturating_sub(1) / STRIPS * STRIPS;
        }
        let mut lines: [[String; STRIPS]; mackie::LINES] = Default::default();
        for strip in 0..STRIPS {
            let track = ids
                .get(self.first + strip)
                .and_then(|id| doc.project().track(*id));
            let pan = track.and_then(|t| pan(doc, t));
            if let Some(track) = track {
                lines[0][strip] = track.name.clone();
                lines[1][strip] = match level(doc, Channel::Track(track.id)) {
                    Some((db, _)) if self.holds(Control::Fader(strip)) => level_label(db),
                    _ => pan.map(pan_label).unwrap_or_default(),
                };
            }
            self.motor(strip, track.and_then(|t| level(doc, Channel::Track(t.id))));
            let ring = mackie::ring(strip, pan);
            if self.shown.rings[strip].as_ref() != Some(&ring) {
                self.out.push(ring.clone());
                self.shown.rings[strip] = Some(ring);
            }
            let at = strip as u8;
            self.light(button::ARM + at, track.is_some_and(|t| t.armed));
            self.light(button::SOLO + at, track.is_some_and(|t| t.solo));
            let muted = track.is_some_and(|t| mixer::shown_mute(doc, t));
            self.light(button::MUTE + at, muted);
            let selected = track.is_some_and(|t| doc.is_track_selected(t.id));
            self.light(button::SELECT + at, selected);
        }
        self.motor(MASTER, level(doc, Channel::Master));
        for (line, cells) in lines.into_iter().enumerate() {
            if self.shown.lines[line].as_ref() != Some(&cells) {
                self.out.push(mackie::display(self.device, line, &cells));
                self.shown.lines[line] = Some(cells);
            }
        }
        let playing = doc.player().engine().playing();
        self.light(button::PLAY, playing);
        self.light(button::STOP, !playing);
        self.light(button::RECORD, doc.recording().is_some());
        self.light(button::CYCLE, doc.project().looping().is_some());
        self.light(button::CLICK, doc.project().metronome.enabled);
        self.light(button::TIME_LIGHT, self.in_time);
        self.light(button::BEATS_LIGHT, !self.in_time);
        let digits = position_digits(doc, self.in_time);
        for (place, figure) in digits.bytes().enumerate().take(DIGITS) {
            if self.shown.digits[place] != Some(figure) {
                self.shown.digits[place] = Some(figure);
                self.out.push(mackie::digit(place, figure));
            }
        }
    }

    fn show_meters(&mut self, doc: &Document, now: Instant) {
        let sent = self.shown.meters_sent;
        if sent.is_some_and(|t| now.duration_since(t) < METER_EVERY) {
            return;
        }
        self.shown.meters_sent = Some(now);
        if !self.shown.metering {
            self.shown.metering = true;
            let device = self.device;
            self.out.push(mackie::upright_meters(device));
            self.out
                .extend((0..STRIPS).map(|strip| mackie::meter_on(device, strip)));
        }
        let ids = tracks(doc);
        for strip in 0..STRIPS {
            let track = ids.get(self.first + strip);
            let level = track.map(|id| doc.track_level(*id)).unwrap_or_default();
            let step = meter_step(level.level[0].max(level.level[1]));
            let again = |(before, at): (u8, Instant)| {
                before != step || (step > 0 && now.duration_since(at) >= METER_AGAIN)
            };
            if self.shown.meters[strip].is_none_or(again) {
                self.shown.meters[strip] = Some((step, now));
                self.out.push(mackie::meter(strip, step));
            }
            if self.shown.overloads[strip] != level.clipped {
                self.shown.overloads[strip] = level.clipped;
                self.out.push(mackie::overload(strip, level.clipped));
            }
        }
    }

    /// Moves a fader where its channel is, unless a hand is on it.
    fn motor(&mut self, fader: usize, level: Option<(f32, f32)>) {
        if self.holds(Control::Fader(fader)) {
            return;
        }
        let position = level.map_or(0, |(db, _)| to_position(db));
        let shown = &mut self.shown.faders[fader];
        if shown.is_none_or(|p| p.abs_diff(position) >= FADER_STEP) {
            *shown = Some(position);
            self.out.push(mackie::fader(fader, position));
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use audiostrada_core::automation::AutomationMode;

    use super::*;
    use crate::document::AppDirs;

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
            let action = self.surface.handle(&mut self.doc, input, self.now);
            self.surface.turn(&mut self.doc);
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
            let position = to_position(db);
            self.send(Input::Fader { fader, position });
        }

        fn wait(&mut self, time: Duration) {
            self.now += time;
            self.surface.advance(&mut self.doc, self.now);
        }

        fn shown(&mut self) -> Vec<Vec<u8>> {
            self.surface.show(&self.doc);
            std::mem::take(&mut self.surface.out)
        }

        fn line(&self, line: usize) -> &[String; STRIPS] {
            self.surface.shown.lines[line].as_ref().unwrap()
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
        assert_eq!(unit.shown(), [mackie::fader(1, to_position(-10.0))]);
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
        assert_eq!(unit.surface.out.len(), 3, "each move is sent back");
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
        assert_eq!(unit.shown(), [mackie::fader(1, to_position(0.0))]);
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
        assert_eq!(unit.surface.shown.faders[0], Some(to_position(-6.0)));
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
        unit.surface.ask(start + ASK_EVERY);
        assert_eq!(unit.surface.out, [mackie::query(0x14)]);
        assert!(!unit.surface.lost_at(start + ASK_EVERY));
        assert!(unit.surface.lost_at(start + ASK_EVERY + ANSWER));
        // It answers: nothing is sent again.
        unit.now = start + ASK_EVERY;
        unit.surface.out.clear();
        unit.touch(0, true);
        unit.send(Input::Ready { device: 0x14 });
        assert!(!unit.surface.lost_at(unit.now + ANSWER));
        assert_eq!(unit.surface.holds.len(), 1);
        unit.touch(0, false);
        assert!(unit.shown().is_empty());
        // One that never answered is never asked.
        let mut quiet = Unit::new(1);
        quiet.surface.ask(quiet.now + 10 * ASK_EVERY);
        assert!(quiet.surface.out.is_empty());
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
            assert_eq!(unit.surface.shown.lights[usize::from(row) + 1], Some(true));
            assert_eq!(unit.surface.shown.lights[usize::from(row)], Some(false));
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
        assert_eq!(position_digits(&unit.doc, false), "  2 2  000");
        let sent = unit.shown();
        assert_eq!(sent, [mackie::digit(2, b'2'), mackie::digit(4, b'2')]);
        unit.press(button::TIME_BEATS);
        unit.shown();
        let light = |b: u8| unit.surface.shown.lights[usize::from(b)];
        assert_eq!(light(button::TIME_LIGHT), Some(true));
        assert_eq!(light(button::BEATS_LIGHT), Some(false));
        let rate = u64::from(unit.doc.project().sample_rate);
        unit.doc.player_mut().locate(rate * 3725 + rate / 2);
        assert_eq!(position_digits(&unit.doc, true), "  10205500");
    }

    #[test]
    fn meters_follow_the_levels_without_a_flood() {
        let steps = [-90.0, METER_FLOOR, -55.0, -20.0, -1.0, 0.0, 6.0].map(meter_step);
        assert_eq!(steps, [0, 0, 1, 5, 11, 12, 12]);
        let mut unit = Unit::new(1);
        let now = unit.now;
        unit.surface.show_meters(&unit.doc, now);
        let first = std::mem::take(&mut unit.surface.out);
        assert_eq!(first.len(), 2 * STRIPS + 1, "asked for, then all down");
        unit.surface.show_meters(&unit.doc, now + 10 * METER_AGAIN);
        assert!(unit.surface.out.is_empty(), "silence is said once");
        unit.surface.shown.meters[0] = Some((3, now));
        unit.surface.show_meters(&unit.doc, now + 11 * METER_AGAIN);
        assert_eq!(unit.surface.out, [mackie::meter(0, 0)]);
    }

    #[test]
    fn forward_goes_bar_by_bar_while_held_and_rewind_comes_back() {
        let mut unit = Unit::new(1);
        let bar = crate::transport::step_length(unit.doc.project(), 0, None);
        let hold = |button, down| Input::Button { button, down };
        unit.send(hold(button::FORWARD, true));
        assert_eq!(unit.doc.player().position(), bar);
        unit.wait(SEEK_WAIT);
        assert_eq!(unit.doc.player().position(), 2 * bar);
        unit.send(hold(button::FORWARD, false));
        unit.wait(SEEK_WAIT);
        assert_eq!(unit.doc.player().position(), 2 * bar);
        unit.press(button::REWIND);
        assert_eq!(unit.doc.player().position(), bar);
        unit.press(button::REWIND);
        unit.press(button::REWIND);
        assert_eq!(unit.doc.player().position(), 0);
    }
}
