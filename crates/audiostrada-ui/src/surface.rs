//! A control surface on the mixer and the transport: strips over the tracks shown, a bank at a
//! time, and the master's fader. Its encoders set the pans, the sends or an effect.

mod aim;

use std::time::{Duration, Instant};

use audiostrada_core::automation::{AutomationMode, AutomationTarget};
use audiostrada_core::groups;
use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{Insert, InsertId, TrackId, TrackKind};
use audiostrada_midi::devices::ControlPort;
use audiostrada_midi::mackie::{
    self, DIGITS, FADER_MAX, FADERS, Input, LINES, MASTER, METER_MAX, STRIPS, button,
};

use crate::actions::Action;
use crate::document::{Document, SelectMode};
use crate::i18n::tr;
use crate::mixer;
use crate::trf;
use crate::widgets::METER_FLOOR;

use aim::{Aim, Lights, Param};

/// How long after its last move an encoder, or a fader that does not feel touches, is let go.
const LET_GO: Duration = Duration::from_millis(500);
/// A button held (rewind, forward, the arrows): the wait before it repeats, then between two.
const REPEAT_WAIT: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(150);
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
/// Steps of the jog wheel in a beat, with Shift or Scrub.
const JOG_FINE: u32 = 4;
/// What is heard after a step of the wheel in Scrub.
const SCRUB: Duration = Duration::from_millis(150);
/// How long the display says something.
const SAID: Duration = Duration::from_millis(1500);
/// Smallest move worth sending to a motor.
const FADER_STEP: u16 = 8;

/// A fader or an encoder, its strip counted from the left of the first unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Fader(usize),
    Encoder(usize),
    Master,
}

/// A control in hand, on what it was taken on even if the bank changes meanwhile.
#[derive(Debug)]
struct Hold {
    control: Control,
    aim: Aim,
    /// When it is let go; `None` until the surface says so.
    until: Option<Instant>,
}

/// What the encoders set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Assign {
    #[default]
    Pan,
    /// Each track's send to one of the buses.
    Sends,
    /// The effects of the selected track, then the parameters of the one opened.
    Plugins,
    Eq,
    Instrument,
}

const ASSIGNS: [(u8, Assign); 5] = [
    (button::PAN, Assign::Pan),
    (button::SENDS, Assign::Sends),
    (button::PLUGINS, Assign::Plugins),
    (button::EQ, Assign::Eq),
    (button::INSTRUMENT, Assign::Instrument),
];

/// The tracks shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    All,
    Audio,
    Instruments,
    /// Buses that sends feed.
    Aux,
    Buses,
    Armed,
    Vcas,
}

/// The first of a view's buttons is the one named so; others light up with it.
const VIEWS: [(u8, View); 8] = [
    (button::VIEW_ALL, View::All),
    (button::VIEW_AUDIO, View::Audio),
    (button::VIEW_MIDI, View::Instruments),
    (button::VIEW_INSTRUMENTS, View::Instruments),
    (button::VIEW_AUX, View::Aux),
    (button::VIEW_BUSES, View::Buses),
    (button::VIEW_INPUTS, View::Armed),
    (button::VIEW_USER, View::Vcas),
];

impl View {
    fn name(self) -> &'static str {
        match self {
            View::All => tr("All tracks"),
            View::Audio => tr("Audio tracks"),
            View::Instruments => tr("Instrument tracks"),
            View::Aux => tr("Buses fed by sends"),
            View::Buses => tr("Buses"),
            View::Armed => tr("Armed tracks"),
            View::Vcas => tr("VCAs"),
        }
    }
}

const MODES: [(u8, AutomationMode); 5] = [
    (button::READ, AutomationMode::Read),
    (button::WRITE, AutomationMode::Write),
    (button::TRIM, AutomationMode::Trim),
    (button::TOUCH_MODE, AutomationMode::Touch),
    (button::LATCH, AutomationMode::Latch),
];

/// What a unit shows, to send only what changes.
#[derive(Debug)]
struct Shown {
    faders: [Option<u16>; FADERS],
    lights: [Option<bool>; 128],
    rings: [Option<Vec<u8>>; STRIPS],
    lines: [Option<Vec<u8>>; LINES],
    colors: Option<Vec<u8>>,
    /// The meters are asked for, then their steps and overload lights.
    metering: bool,
    meters: [Option<(u8, Instant)>; STRIPS],
    overloads: [bool; STRIPS],
    meters_sent: Option<Instant>,
    digits: [Option<u8>; DIGITS],
    assignment: Option<[u8; 2]>,
}

impl Default for Shown {
    fn default() -> Self {
        Self {
            faders: [None; FADERS],
            lights: [None; 128],
            rings: Default::default(),
            lines: Default::default(),
            colors: None,
            metering: false,
            meters: [None; STRIPS],
            overloads: [false; STRIPS],
            meters_sent: None,
            digits: [None; DIGITS],
            assignment: None,
        }
    }
}

/// One of the units side by side, with its own ports.
#[derive(Debug)]
struct Unit {
    /// It has the master's fader, the transport and the other buttons.
    main: bool,
    port: Option<ControlPort>,
    out: Vec<Vec<u8>>,
    device: u8,
    /// Its displays take a color.
    colored: bool,
    /// When it was last heard, once it has answered a query.
    heard: Option<Instant>,
    /// Asked whether it is still there, since when.
    asked: Option<Instant>,
    shown: Shown,
}

impl Unit {
    fn new(main: bool) -> Self {
        Self {
            main,
            port: None,
            out: Vec::new(),
            device: if main {
                mackie::DEFAULT_DEVICE
            } else {
                mackie::EXTENDER
            },
            colored: false,
            heard: None,
            asked: None,
            shown: Shown::default(),
        }
    }

    fn light(&mut self, button: u8, on: bool) {
        let shown = &mut self.shown.lights[usize::from(button)];
        if *shown != Some(on) {
            *shown = Some(on);
            self.out.push(mackie::light(button, on));
        }
    }

    fn ring(&mut self, strip: usize, lights: Option<Lights>) {
        let ring = match lights {
            Some(Lights::Left(share)) => mackie::ring_up_to(strip, share),
            Some(Lights::Center(place)) => mackie::ring(strip, Some(place)),
            None => mackie::ring(strip, None),
        };
        if self.shown.rings[strip].as_ref() != Some(&ring) {
            self.out.push(ring.clone());
            self.shown.rings[strip] = Some(ring);
        }
    }

    fn line(&mut self, line: usize, message: Vec<u8>) {
        if self.shown.lines[line].as_ref() != Some(&message) {
            self.out.push(message.clone());
            self.shown.lines[line] = Some(message);
        }
    }

    /// Moves a fader to a share of its travel.
    fn motor(&mut self, fader: usize, share: f32) {
        let position = to_position(share);
        let shown = &mut self.shown.faders[fader];
        if shown.is_none_or(|p| p.abs_diff(position) >= FADER_STEP) {
            *shown = Some(position);
            self.out.push(mackie::fader(fader, position));
        }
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

    fn lost_at(&self, now: Instant) -> bool {
        (self.asked.zip(self.heard)).is_some_and(|(a, h)| h < a && now >= a + ANSWER)
    }

    /// Leaves it dark; returns what was said both ways.
    fn close(self) -> Option<String> {
        let port = self.port?;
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
        for line in 0..LINES {
            port.send(mackie::message_line(self.device, line, ""));
        }
        if self.main {
            for place in 0..DIGITS {
                port.send(mackie::digit(place, b' '));
            }
            for message in mackie::assignment(*b"  ") {
                port.send(message);
            }
        }
        Some(port.log())
    }
}

/// A unit to open: the names of its two ports, and whether it is the main one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitPorts<'a> {
    pub input: &'a str,
    pub output: &'a str,
    pub main: bool,
}

#[derive(Debug)]
pub struct Surface {
    /// From left to right.
    units: Vec<Unit>,
    /// The commands of the function buttons, from 0.
    pub keys: Vec<(u8, Action)>,
    /// Kept once the ports are closed.
    last_log: String,
    /// First track of the bank, among those shown.
    first: usize,
    view: View,
    holds: Vec<Hold>,
    assign: Assign,
    flipped: bool,
    /// The bus whose sends are set.
    send: Option<TrackId>,
    /// The effect opened among those of the selected track.
    insert: Option<InsertId>,
    page: usize,
    /// The parameters of the effect set now, and whose they are.
    params: Vec<Param>,
    params_of: Option<(Channel, InsertId)>,
    shift: bool,
    /// The arrows zoom.
    zoom: bool,
    /// The wheel lets the song be heard.
    scrub: bool,
    /// Heard now, until when, and where the wheel left the song.
    scrubbing: Option<(Instant, u64)>,
    /// The position is shown in time instead of beats.
    in_time: bool,
    /// A button held that repeats, and when next.
    repeat: Option<(u8, Instant)>,
    /// Steps of the jog wheel not followed yet.
    jog: i32,
    /// Where the transport was sent, and where it was then: it goes there at the next block.
    sent: Option<(u64, u64)>,
    /// Said on the main display for a moment.
    said: Option<(String, Instant)>,
    /// Playback was on at the last frame.
    playing: bool,
}

impl Default for Surface {
    fn default() -> Self {
        Self {
            units: vec![Unit::new(true)],
            keys: Vec::new(),
            last_log: String::new(),
            first: 0,
            view: View::All,
            holds: Vec::new(),
            assign: Assign::Pan,
            flipped: false,
            send: None,
            insert: None,
            page: 0,
            params: Vec::new(),
            params_of: None,
            shift: false,
            zoom: false,
            scrub: false,
            scrubbing: None,
            in_time: false,
            repeat: None,
            jog: 0,
            sent: None,
            said: None,
            playing: false,
        }
    }
}

/// The buses that sends feed, in the mixer's order.
fn send_buses(doc: &Document) -> Vec<TrackId> {
    let tracks = &doc.project().tracks;
    let fed = |id| {
        tracks
            .iter()
            .any(|t| t.sends.iter().any(|s| s.target == id))
    };
    tracks.iter().map(|t| t.id).filter(|&id| fed(id)).collect()
}

/// The channel whose effects and automation mode are set: the one selected last.
fn focus(doc: &Document) -> Option<Channel> {
    if doc.is_master_selected() {
        return Some(Channel::Master);
    }
    let id = doc.focused_track()?;
    doc.project().track(id).map(|_| Channel::Track(id))
}

fn channel_name(doc: &Document, channel: Channel) -> String {
    match channel {
        Channel::Track(id) => doc.project().track(id).map_or("", |t| &t.name).to_owned(),
        _ => tr("Master").to_owned(),
    }
}

/// The effects of a channel, those of its parallel chains after each chain.
fn inserts(doc: &Document, channel: Channel) -> Vec<&Insert> {
    routing::flatten(routing::inserts(doc.project(), channel))
}

fn is_eq(doc: &Document, insert: &Insert) -> bool {
    match audiostrada_dsp::info(&insert.effect) {
        Some(info) => info.id == "eq",
        None => doc
            .player()
            .plugins()
            .find(&insert.effect)
            .is_some_and(|p| {
                p.tags.iter().any(|t| {
                    let t = t.to_ascii_lowercase();
                    t.split(['|', '-', ' '])
                        .any(|w| matches!(w, "eq" | "equalizer"))
                })
            }),
    }
}

fn to_position(share: f32) -> u16 {
    (share.clamp(0.0, 1.0) * f32::from(FADER_MAX)).round() as u16
}

/// The start of the bar after `position`, or of this one, then of the one before.
fn sought(doc: &Document, playing: bool, position: u64, direction: i32) -> u64 {
    let project = doc.project();
    let (tempo, rate) = (&project.tempo, project.sample_rate);
    let beat = tempo.sample_to_beat(position, rate);
    // Playing, the start of the bar has already gone by when the button comes again.
    let margin = if playing { 1.0 } else { 0.01 };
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
fn position_digits(doc: &Document, position: u64, in_time: bool) -> String {
    let project = doc.project();
    let rate = project.sample_rate.max(1);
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
    /// Opens the units, from left to right, closing those before. What could not be opened is
    /// told; the others work.
    pub fn open(
        &mut self,
        ports: &[UnitPorts<'_>],
        wake: impl Fn() + Clone + Send + 'static,
    ) -> Result<(), String> {
        self.close();
        let mut result = Ok(());
        let mut units = Vec::new();
        for p in ports {
            let mut unit = Unit::new(p.main);
            match ControlPort::open(p.input, p.output, wake.clone()) {
                Ok(port) => unit.port = Some(port),
                Err(e) => {
                    result = result.and(Err(e));
                    continue;
                }
            }
            // The compact ones of the family have no such display.
            let name = p.output.to_ascii_lowercase();
            unit.colored =
                name.contains("x-touch") && !name.contains("compact") && !name.contains("mini");
            unit.out.push(mackie::query(unit.device));
            units.push(unit);
        }
        if units.iter().any(|u| u.main) {
            self.units = units;
        }
        result
    }

    /// Leaves the surface dark and frees its ports. What it was set to show stays.
    pub fn close(&mut self) {
        let units = std::mem::replace(&mut self.units, vec![Unit::new(true)]);
        let logs: Vec<String> = units.into_iter().filter_map(Unit::close).collect();
        if !logs.is_empty() {
            self.last_log = logs.join("\n");
        }
        self.shift = false;
        self.repeat = None;
        (self.jog, self.sent) = (0, None);
        self.said = None;
    }

    pub fn is_open(&self) -> bool {
        self.units.iter().any(|u| u.main && u.port.is_some())
    }

    /// What was said both ways, of the units open or of the last ones.
    pub fn log(&self) -> String {
        if !self.is_open() {
            return self.last_log.clone();
        }
        let ports = self.units.iter().filter_map(|u| u.port.as_ref());
        ports.map(ControlPort::log).collect::<Vec<_>>().join("\n")
    }

    /// Reads the surface, then shows the project on it. The commands it asks for are returned.
    pub fn poll(&mut self, doc: &mut Document) -> Vec<Action> {
        let mut actions = Vec::new();
        if !self.is_open() {
            self.let_go(doc);
            return actions;
        }
        let now = Instant::now();
        for unit in 0..self.units.len() {
            while let Some(message) = self.units[unit]
                .port
                .as_ref()
                .and_then(ControlPort::receive)
            {
                if self.units[unit].heard.is_some() {
                    self.units[unit].heard = Some(now);
                }
                if let Some(input) = mackie::decode(&message) {
                    actions.extend(self.handle(doc, unit, input, now));
                }
            }
        }
        actions.extend(self.advance(doc, now));
        for unit in &mut self.units {
            unit.ask(now);
        }
        self.show(doc);
        doc.update_levels();
        self.show_meters(doc, now);
        for unit in &mut self.units {
            if let Some(port) = &unit.port {
                for message in unit.out.drain(..) {
                    port.send(message);
                }
            }
        }
        actions
    }

    /// When the surface needs another frame without a message from it.
    pub fn next(&self) -> Option<Instant> {
        let holds = self.holds.iter().filter_map(|h| h.until);
        let asks = self.units.iter().filter_map(|u| match (u.asked, u.heard) {
            (Some(asked), _) => Some(asked + ANSWER),
            (None, heard) => heard.map(|h| h + ASK_EVERY),
        });
        holds
            .chain(asks)
            .chain(self.repeat.map(|s| s.1))
            .chain(self.scrubbing.map(|s| s.0))
            .chain(self.said.as_ref().map(|s| s.1))
            .min()
    }

    /// A unit stopped answering: the ports are to be opened again.
    pub fn lost(&self) -> bool {
        let now = Instant::now();
        self.units.iter().any(|u| u.lost_at(now))
    }

    /// Strips of all the units.
    fn strips(&self) -> usize {
        self.units.len() * STRIPS
    }

    fn main(&mut self) -> Option<&mut Unit> {
        self.units.iter_mut().find(|u| u.main)
    }

    fn say(&mut self, text: String, now: Instant) {
        self.said = Some((text, now + SAID));
    }

    /// The tracks shown, in the mixer's order.
    fn tracks(&self, doc: &Document) -> Vec<TrackId> {
        let project = doc.project();
        let fed = send_buses(doc);
        routing::visible_tracks(project)
            .into_iter()
            .map(|(i, _)| &project.tracks[i])
            .filter(|t| match self.view {
                View::All => true,
                View::Audio => t.kind == TrackKind::Audio && !doc.is_instrument_track(t.id),
                View::Instruments => doc.is_instrument_track(t.id),
                View::Aux => fed.contains(&t.id),
                View::Buses => t.kind == TrackKind::Bus,
                View::Armed => t.armed,
                View::Vcas => t.kind == TrackKind::Vca,
            })
            .map(|t| t.id)
            .collect()
    }

    /// Playback, not what the wheel lets be heard.
    fn is_playing(&self, doc: &Document) -> bool {
        doc.player().engine().playing() && self.scrubbing.is_none()
    }

    // ------------------------------------------------------------------ The transport

    /// Where the transport is, or was sent and is about to be.
    fn position(&self, doc: &Document) -> u64 {
        if let Some((_, at)) = self.scrubbing {
            return at;
        }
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
            let to = sought(doc, self.is_playing(doc), self.position(doc), direction);
            self.locate(doc, to);
        }
    }

    /// Follows the wheel, the steps received together at once.
    fn turn(&mut self, doc: &mut Document, now: Instant) {
        let steps = std::mem::take(&mut self.jog);
        if steps == 0 || doc.recording().is_some() {
            return;
        }
        let to = jogged(doc, self.position(doc), steps, self.shift || self.scrub);
        self.locate(doc, to);
        // Write mode would write what is only listened to.
        let project = doc.project();
        let modes = project.tracks.iter().map(|t| t.automation_mode);
        let writing = modes
            .chain([project.master.automation_mode])
            .any(|m| m == AutomationMode::Write);
        if self.scrub && !writing && !self.is_playing(doc) {
            if self.scrubbing.is_none() {
                doc.player_mut().engine_mut().audition();
            }
            self.scrubbing = Some((now + SCRUB, to));
        }
    }

    /// Silence again, the song where the wheel left it.
    fn end_scrub(&mut self, doc: &mut Document) {
        if let Some((_, at)) = self.scrubbing.take() {
            doc.player_mut().engine_mut().stop();
            self.locate(doc, at);
        }
    }

    // ------------------------------------------------------- What the controls are on

    /// The effect whose parameters the encoders set.
    fn opened(&self, doc: &Document) -> Option<(Channel, InsertId)> {
        let channel = focus(doc)?;
        let inserts = inserts(doc, channel);
        let found = match self.assign {
            Assign::Pan | Assign::Sends => None,
            Assign::Plugins => inserts.iter().find(|i| Some(i.id) == self.insert),
            Assign::Eq => inserts.iter().find(|i| is_eq(doc, i)),
            Assign::Instrument => inserts.first().filter(|_| {
                let Channel::Track(id) = channel else {
                    return false;
                };
                doc.is_instrument_track(id)
            }),
        };
        found.map(|i| (channel, i.id))
    }

    /// Reads again what the encoders set: the selection, the effects or the sends may have
    /// changed.
    fn follow(&mut self, doc: &mut Document) {
        if self.assign == Assign::Sends {
            let buses = send_buses(doc);
            if !self.send.is_some_and(|b| buses.contains(&b)) {
                self.send = buses.first().copied();
            }
        }
        let opened = self.opened(doc);
        let builtin = opened.is_some_and(|(channel, id)| {
            routing::find_insert(doc.project(), channel, id)
                .is_some_and(|i| audiostrada_dsp::info(&i.effect).is_some())
        });
        if opened != self.params_of {
            self.params_of = opened;
            self.page = 0;
            self.params.clear();
        }
        // A plugin tells its own once it is loaded; an equalizer's come with its bands.
        if let Some((channel, id)) = opened
            && (builtin || self.params.is_empty())
        {
            self.params = aim::params(doc, channel, id);
        }
        self.page = self.page.min(self.pages(doc).saturating_sub(1));
    }

    /// The effects of the selected track are listed, to open one.
    fn listing(&self) -> bool {
        self.assign == Assign::Plugins && self.params_of.is_none()
    }

    fn pages(&self, doc: &Document) -> usize {
        let count = match (self.listing(), focus(doc)) {
            (true, Some(channel)) => inserts(doc, channel).len(),
            (true, None) => 0,
            _ => self.params.len(),
        };
        count.div_ceil(self.strips()).max(1)
    }

    /// The effect listed on a strip.
    fn listed(&self, doc: &Document, strip: usize) -> Option<(Channel, Insert)> {
        let channel = focus(doc).filter(|_| self.listing())?;
        let at = self.page * self.strips() + strip;
        let insert = inserts(doc, channel).get(at).copied()?.clone();
        Some((channel, insert))
    }

    /// What the assignment buttons gave a strip.
    fn assigned(&self, doc: &Document, tracks: &[TrackId], strip: usize) -> Option<Aim> {
        if let Some((channel, insert)) = self.params_of {
            let param = self.params.get(self.page * self.strips() + strip)?;
            let param = param.id.clone();
            let target = AutomationTarget::Param { insert, param };
            return Some(Aim { channel, target });
        }
        let track = doc.project().track(*tracks.get(self.first + strip)?)?;
        match self.assign {
            Assign::Pan if track.kind.carries_audio() => {
                Some(Aim::track(track.id, AutomationTarget::Pan))
            }
            Assign::Sends => {
                let bus = self.send?;
                let has = track.sends.iter().any(|s| s.target == bus);
                has.then(|| Aim::track(track.id, AutomationTarget::Send(bus)))
            }
            _ => None,
        }
    }

    fn aim(&self, doc: &Document, tracks: &[TrackId], control: Control) -> Option<Aim> {
        let level = |strip| {
            let id = *tracks.get(self.first + strip)?;
            Some(Aim::track(id, AutomationTarget::Gain))
        };
        // Without anything on the encoders, the faders keep the levels.
        let flipped = self.flipped && (self.params_of.is_some() || !self.effects());
        match control {
            Control::Master => Some(Aim::gain(Channel::Master)),
            Control::Fader(strip) if flipped => self.assigned(doc, tracks, strip),
            Control::Encoder(strip) if flipped => level(strip),
            Control::Fader(strip) => level(strip),
            Control::Encoder(strip) => self.assigned(doc, tracks, strip),
        }
    }

    /// The encoders are for the effects, not for the tracks of the bank.
    fn effects(&self) -> bool {
        !matches!(self.assign, Assign::Pan | Assign::Sends)
    }

    // ---------------------------------------------------------------- Controls in hand

    /// Lets go of every control, before the project changes.
    pub fn let_go(&mut self, doc: &mut Document) {
        self.repeat = None;
        self.end_scrub(doc);
        self.release(doc, |_| true);
    }

    fn release(&mut self, doc: &mut Document, which: impl Fn(&Hold) -> bool) {
        let before = self.holds.len();
        self.holds.retain(|hold| {
            if !which(hold) {
                return true;
            }
            doc.automation_gesture(hold.aim.channel, &hold.aim.target, None);
            false
        });
        if self.holds.is_empty() && before > 0 {
            doc.history_mut().end_gesture();
        }
    }

    /// The strips get something else: the controls not held by a hand are on it at once.
    fn change(&mut self, doc: &mut Document) {
        self.release(doc, |h| h.until.is_some());
    }

    /// What `control` acts on: what it was taken on, else what is on its strip, taken for a
    /// moment.
    fn hold(&mut self, doc: &Document, control: Control, now: Instant) -> Option<Aim> {
        if let Some(hold) = self.holds.iter_mut().find(|h| h.control == control) {
            if let Some(until) = &mut hold.until {
                *until = now + LET_GO;
            }
            return Some(hold.aim.clone());
        }
        let aim = self.aim(doc, &self.tracks(doc), control)?;
        self.holds.push(Hold {
            control,
            aim: aim.clone(),
            until: Some(now + LET_GO),
        });
        Some(aim)
    }

    fn held(&self, control: Control) -> Option<&Aim> {
        let mut holds = self.holds.iter();
        holds.find(|h| h.control == control).map(|h| &h.aim)
    }

    fn handle(
        &mut self,
        doc: &mut Document,
        unit: usize,
        input: Input,
        now: Instant,
    ) -> Option<Action> {
        self.follow(doc);
        let main = self.units[unit].main;
        let fader_at = |fader: usize| match fader {
            MASTER => main.then_some(Control::Master),
            strip => Some(Control::Fader(unit * STRIPS + strip)),
        };
        match input {
            Input::Fader { fader, position } => {
                // Motors go back to the last position they were sent: each move is sent back.
                self.units[unit].shown.faders[fader] = Some(position);
                self.units[unit].out.push(mackie::fader(fader, position));
                let aim = self.hold(doc, fader_at(fader)?, now)?;
                let share = f32::from(position) / f32::from(FADER_MAX);
                let value = aim.at_share(&self.params, share)?;
                aim.set(doc, &self.params, value);
            }
            Input::Touch { fader, down } => {
                let control = fader_at(fader)?;
                self.release(doc, |h| h.control == control);
                if down {
                    let aim = self.hold(doc, control, now)?;
                    if let Some(hold) = self.holds.last_mut() {
                        hold.until = None;
                    }
                    aim.grip(doc, &self.params);
                }
            }
            Input::Encoder { strip, steps } => {
                let control = Control::Encoder(unit * STRIPS + strip);
                let aim = self.hold(doc, control, now)?;
                let value = aim.value(doc, &self.params)?;
                let value = aim.turned(&self.params, value, steps, self.shift)?;
                aim.set(doc, &self.params, value);
                self.said = None;
            }
            Input::Jog { steps } => self.jog += steps,
            Input::Button { button, down } => {
                self.turn(doc, now);
                return self.press(doc, (unit, button), down, now);
            }
            Input::Ready { device } => {
                let u = &mut self.units[unit];
                u.heard = Some(now);
                // The answer to `ask`: nothing changed.
                if u.asked.take().is_some() && u.device == device {
                    return None;
                }
                u.device = device;
                u.shown = Shown::default();
                // Switched on: whatever was in hand is not any more.
                self.let_go(doc);
                self.shift = false;
            }
        }
        None
    }

    // ------------------------------------------------------------------- The buttons

    fn press(
        &mut self,
        doc: &mut Document,
        (unit, button): (usize, u8),
        down: bool,
        now: Instant,
    ) -> Option<Action> {
        match button {
            button::SHIFT => {
                self.shift = down;
                return None;
            }
            button::REWIND
            | button::FORWARD
            | button::UP
            | button::DOWN
            | button::LEFT
            | button::RIGHT => {
                self.repeat = down.then_some((button, now + REPEAT_WAIT));
                return if down {
                    self.step(doc, button, now)
                } else {
                    None
                };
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
            self.press_strip(doc, row, unit * STRIPS + usize::from(button - row), now);
            return None;
        }
        if let Some((_, assign)) = ASSIGNS.iter().find(|a| a.0 == button) {
            self.press_assign(doc, *assign, now);
            return None;
        }
        if let Some((_, view)) = VIEWS.iter().find(|v| v.0 == button) {
            // Pressed again, every track comes back.
            let view = if self.view == *view { View::All } else { *view };
            self.change(doc);
            (self.view, self.first) = (view, 0);
            self.say(view.name().to_owned(), now);
            return None;
        }
        if let Some((_, mode)) = MODES.iter().find(|m| m.0 == button) {
            self.press_mode(doc, *mode, now);
            return None;
        }
        if (button::F1..button::F1 + 8).contains(&button) {
            let key = button - button::F1;
            return self.keys.iter().find(|k| k.0 == key).map(|k| k.1);
        }
        let playing = self.is_playing(doc);
        let (first, strips, count) = (self.first, self.strips(), self.tracks(doc).len());
        match button {
            button::BANK_LEFT => self.bank(doc, first.saturating_sub(strips)),
            button::BANK_RIGHT if first + strips < count => self.bank(doc, first + strips),
            button::CHANNEL_LEFT => self.bank(doc, first.saturating_sub(1)),
            button::CHANNEL_RIGHT if first + strips < count => self.bank(doc, first + 1),
            button::FLIP => {
                self.change(doc);
                self.flipped = !self.flipped;
            }
            button::ZOOM => self.zoom = !self.zoom,
            button::SCRUB => {
                self.end_scrub(doc);
                self.scrub = !self.scrub;
            }
            button::TIME_BEATS => self.in_time = !self.in_time,
            button::PLAY | button::STOP | button::RECORD => {
                self.end_scrub(doc);
                return match button {
                    // Pressed again while playing, Play does not stop as the space bar does.
                    button::PLAY if playing => None,
                    button::PLAY => Some(Action::PlayPause),
                    // Stopped already, Stop goes back to the start.
                    button::STOP if playing => Some(Action::PlayPause),
                    button::STOP => Some(Action::Stop),
                    _ => Some(Action::Record),
                };
            }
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

    fn bank(&mut self, doc: &mut Document, first: usize) {
        self.change(doc);
        self.first = first;
    }

    fn press_strip(&mut self, doc: &mut Document, row: u8, strip: usize, now: Instant) {
        if row == button::ENCODER {
            self.push(doc, strip, now);
            return;
        }
        let tracks = self.tracks(doc);
        let track = tracks.get(self.first + strip);
        let Some(track) = track.and_then(|id| doc.project().track(*id)).cloned() else {
            return;
        };
        match row {
            button::ARM if track.kind == TrackKind::Audio => mixer::flip_arm(doc, &track, false),
            button::SOLO => mixer::flip_solo(doc, &track, false),
            button::MUTE => mixer::flip_mute(doc, &track, false),
            button::SELECT => {
                let mode = if self.shift {
                    SelectMode::Toggle
                } else {
                    SelectMode::Only
                };
                self.change(doc);
                doc.select_track(track.id, mode);
            }
            _ => {}
        }
    }

    /// An encoder pushed: it opens the effect of the list, or acts on what it sets.
    fn push(&mut self, doc: &mut Document, strip: usize, now: Instant) {
        if let Some((channel, insert)) = self.listed(doc, strip) {
            if self.shift {
                let label = tr("Bypass insert");
                doc.history_mut().edit(label, |p| {
                    routing::set_bypass(p, channel, insert.id, !insert.bypass);
                });
            } else {
                self.open_insert(doc, &insert, now);
            }
            return;
        }
        let Some(aim) = self.hold(doc, Control::Encoder(strip), now) else {
            return;
        };
        if let (AutomationTarget::Send(to), Channel::Track(id)) = (&aim.target, aim.channel) {
            doc.history_mut().edit(tr("Mute send"), |p| {
                let sends = p.track_mut(id).map(|t| &mut t.sends);
                if let Some(s) = sends.and_then(|s| s.iter_mut().find(|s| s.target == *to)) {
                    s.mute = !s.mute;
                }
            });
            return;
        }
        let value = aim.value(doc, &self.params);
        if let Some(value) = value.and_then(|v| aim.pushed(&self.params, v)) {
            aim.set(doc, &self.params, value);
        }
    }

    fn open_insert(&mut self, doc: &mut Document, insert: &Insert, now: Instant) {
        self.change(doc);
        self.insert = Some(insert.id);
        self.follow(doc);
        self.say_page(doc, now);
    }

    /// The effect opened, and the page of its parameters.
    fn say_page(&mut self, doc: &Document, now: Instant) {
        let Some((channel, id)) = self.params_of else {
            return;
        };
        let name = routing::find_insert(doc.project(), channel, id)
            .map_or_else(String::new, |i| mixer::effect_name(doc, &i.effect));
        let track = channel_name(doc, channel);
        let (page, pages) = (self.page + 1, self.pages(doc));
        self.say(format!("{track}: {name} {page}/{pages}"), now);
    }

    fn press_assign(&mut self, doc: &mut Document, assign: Assign, now: Instant) {
        let again = self.assign == assign;
        self.change(doc);
        self.assign = assign;
        match assign {
            Assign::Pan => {}
            Assign::Sends => {
                let buses = send_buses(doc);
                // Pressed again: the next bus.
                let at = buses.iter().position(|b| Some(*b) == self.send);
                let next = at.map_or(0, |i| (i + usize::from(again)) % buses.len());
                self.send = buses.get(next).copied();
                let text = match self.send {
                    Some(bus) => trf!(
                        "Sends to {name}",
                        name = channel_name(doc, Channel::Track(bus))
                    ),
                    None => tr("No send in this project").to_owned(),
                };
                self.say(text, now);
            }
            // Pressed again: back to the list.
            Assign::Plugins => self.insert = self.insert.filter(|_| !again),
            Assign::Eq | Assign::Instrument => {}
        }
        self.follow(doc);
        if !self.effects() {
            return;
        }
        let Some(channel) = focus(doc) else {
            self.say(tr("Select a track to set its effects").to_owned(), now);
            return;
        };
        let name = channel_name(doc, channel);
        if self.params_of.is_some() {
            self.say_page(doc, now);
            return;
        }
        let text = match assign {
            Assign::Eq => trf!("No equalizer on {name}", name = name),
            Assign::Instrument => trf!("No instrument on {name}", name = name),
            _ if inserts(doc, channel).is_empty() => trf!("No effect on {name}", name = name),
            _ => trf!("Effects of {name}", name = name),
        };
        self.say(text, now);
    }

    /// The automation mode of the tracks selected; Read again turns it off.
    fn press_mode(&mut self, doc: &mut Document, mode: AutomationMode, now: Instant) {
        let Some(channel) = focus(doc) else {
            self.say(tr("Select a track to set its automation").to_owned(), now);
            return;
        };
        let mode = match (mode, doc.automation_mode(channel)) {
            (AutomationMode::Read, AutomationMode::Read) => AutomationMode::Off,
            _ => mode,
        };
        let tracks = doc.selected_tracks().to_vec();
        doc.history_mut().edit(tr("Automation mode"), |p| {
            if channel == Channel::Master {
                p.master.automation_mode = mode;
            }
            for id in tracks {
                groups::set_automation_mode(p, id, mode);
            }
        });
        let name = channel_name(doc, channel);
        self.say(format!("{name}: {}", tr(mode.name())), now);
    }

    /// One step of a button that repeats.
    fn step(&mut self, doc: &mut Document, button: u8, now: Instant) -> Option<Action> {
        match button {
            button::REWIND => self.seek(doc, -1),
            button::FORWARD => self.seek(doc, 1),
            button::UP if self.zoom => return Some(Action::TallerTracks),
            button::DOWN if self.zoom => return Some(Action::ShorterTracks),
            button::LEFT if self.zoom => return Some(Action::ZoomOut),
            button::RIGHT if self.zoom => return Some(Action::ZoomIn),
            button::LEFT | button::RIGHT if self.effects() => {
                let page = if button == button::LEFT {
                    self.page.saturating_sub(1)
                } else {
                    (self.page + 1).min(self.pages(doc) - 1)
                };
                if page != self.page {
                    self.change(doc);
                    self.page = page;
                    self.say_page(doc, now);
                }
            }
            button::UP | button::DOWN if self.assign == Assign::Plugins && !self.listing() => {
                self.next_insert(doc, button == button::DOWN, now);
            }
            button::UP => {
                self.change(doc);
                return Some(Action::SelectPreviousTrack);
            }
            button::DOWN => {
                self.change(doc);
                return Some(Action::SelectNextTrack);
            }
            button::LEFT => return Some(Action::PreviousMarker),
            button::RIGHT => return Some(Action::NextMarker),
            _ => {}
        }
        None
    }

    fn next_insert(&mut self, doc: &mut Document, forward: bool, now: Instant) {
        let Some((channel, id)) = self.params_of else {
            return;
        };
        let all = inserts(doc, channel);
        let at = all.iter().position(|i| i.id == id).unwrap_or(0);
        let next = if forward {
            all.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|i| all.get(i))
        };
        if let Some(next) = next.map(|i| (*i).clone()) {
            self.open_insert(doc, &next, now);
        }
    }

    /// Lets go of what stopped moving, repeats the buttons held.
    fn advance(&mut self, doc: &mut Document, now: Instant) -> Option<Action> {
        self.follow(doc);
        self.turn(doc, now);
        if self.scrubbing.is_some_and(|(until, _)| until <= now) {
            self.end_scrub(doc);
        }
        if self
            .sent
            .is_some_and(|(from, _)| from != doc.player().position())
        {
            self.sent = None;
        }
        if self.said.as_ref().is_some_and(|s| s.1 <= now) {
            self.said = None;
        }
        // Playback started with a fader in hand: it is written from there.
        let playing = self.is_playing(doc);
        if playing && !self.playing {
            for hold in self.holds.iter().filter(|h| h.until.is_none()) {
                hold.aim.grip(doc, &self.params);
            }
        }
        self.playing = playing;
        self.release(doc, |h| h.until.is_some_and(|t| t <= now));
        let (button, _) = self.repeat.filter(|r| r.1 <= now)?;
        self.repeat = Some((button, now + REPEAT));
        self.step(doc, button, now)
    }

    // ------------------------------------------------------------- What the units show

    /// Sends what changed since the last time.
    fn show(&mut self, doc: &mut Document) {
        self.follow(doc);
        let tracks = self.tracks(doc);
        // Fewer tracks than before: the bank goes back to the last ones.
        if self.first >= tracks.len() {
            self.first = tracks.len().saturating_sub(1) / self.strips() * self.strips();
        }
        for unit in 0..self.units.len() {
            self.show_strips(doc, &tracks, unit);
        }
        self.show_main(doc);
    }

    fn show_strips(&mut self, doc: &mut Document, tracks: &[TrackId], unit: usize) {
        let mut lines: [[String; STRIPS]; LINES] = Default::default();
        let mut colors = [None; STRIPS];
        for at in 0..STRIPS {
            let strip = unit * STRIPS + at;
            let id = tracks.get(self.first + strip).copied();
            let track = id.and_then(|id| doc.project().track(id)).cloned();
            let (fader, encoder) = (Control::Fader(strip), Control::Encoder(strip));
            // Shown under the name: what is in hand, else what the encoders are for.
            let assigned = self.assigned(doc, tracks, strip);
            let in_hand = self.held(fader).or(self.held(encoder)).cloned();
            let shown = in_hand.or_else(|| assigned.clone());
            if let Some(aim) = &shown
                && let Some(value) = aim.value(doc, &self.params)
            {
                lines[1][at] = aim.text(doc, &self.params, value);
            }
            lines[0][at] = match (&self.params_of, self.listed(doc, strip)) {
                (Some(_), _) => {
                    let param = self.params.get(self.page * self.strips() + strip);
                    param.map(|p| p.name.clone()).unwrap_or_default()
                }
                (None, Some((_, insert))) => {
                    let state = if insert.bypass { tr("Off") } else { tr("On") };
                    lines[1][at] = state.to_owned();
                    mixer::effect_name(doc, &insert.effect)
                }
                _ if self.effects() => String::new(),
                _ => track.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
            };
            lines[0][at] = aim::short_name(&lines[0][at]);
            // An effect's parameters are of its track's color.
            let colored = match self.effects().then(|| focus(doc)).flatten() {
                Some(Channel::Track(id)) => doc.project().track(id).map(|t| t.color),
                Some(_) => None,
                None => track.as_ref().map(|t| t.color),
            };
            colors[at] = colored.filter(|_| !lines[0][at].is_empty());

            // A fader in a hand is not moved under it.
            if self.held(fader).is_none() {
                let aim = self.aim(doc, tracks, fader);
                let value = aim.as_ref().and_then(|a| a.value(doc, &self.params));
                let share = aim.zip(value).map(|(a, v)| a.share(&self.params, v));
                self.units[unit].motor(at, share.unwrap_or(0.0));
            }
            let aim = self.held(encoder).cloned();
            let aim = aim.or_else(|| self.aim(doc, tracks, encoder));
            let value = aim.as_ref().and_then(|a| a.value(doc, &self.params));
            let lights = aim.zip(value).map(|(a, v)| a.lights(&self.params, v));
            let track = track.as_ref();
            let states = [
                (button::ARM, track.is_some_and(|t| t.armed)),
                (button::SOLO, track.is_some_and(|t| t.solo)),
                (
                    button::MUTE,
                    track.is_some_and(|t| mixer::shown_mute(doc, t)),
                ),
                (
                    button::SELECT,
                    track.is_some_and(|t| doc.is_track_selected(t.id)),
                ),
            ];
            let unit = &mut self.units[unit];
            unit.ring(at, lights);
            for (row, on) in states {
                unit.light(row + at as u8, on);
            }
        }
        let unit = &mut self.units[unit];
        let said = self.said.as_ref().filter(|_| unit.main);
        for (line, cells) in lines.iter().enumerate() {
            let message = match said {
                Some((text, _)) if line == 1 => mackie::message_line(unit.device, line, text),
                _ => mackie::display(unit.device, line, cells),
            };
            unit.line(line, message);
        }
        if unit.colored {
            let message = mackie::colors(unit.device, &colors);
            if unit.shown.colors.as_ref() != Some(&message) {
                unit.out.push(message.clone());
                unit.shown.colors = Some(message);
            }
        }
    }

    /// The master's fader, the buttons and the counter.
    fn show_main(&mut self, doc: &mut Document) {
        let playing = self.is_playing(doc);
        let mode = focus(doc).map(|channel| doc.automation_mode(channel));
        let mut lights = vec![
            (button::PLAY, playing),
            (button::STOP, !playing),
            (button::RECORD, doc.recording().is_some()),
            (button::CYCLE, doc.project().looping().is_some()),
            (button::CLICK, doc.project().metronome.enabled),
            (button::TIME_LIGHT, self.in_time),
            (button::BEATS_LIGHT, !self.in_time),
            (button::FLIP, self.flipped),
            (button::ZOOM, self.zoom),
            (button::SCRUB, self.scrub),
        ];
        lights.extend(ASSIGNS.map(|(b, assign)| (b, self.assign == assign)));
        lights.extend(VIEWS.map(|(b, view)| (b, self.view == view)));
        lights.extend(MODES.map(|(b, m)| (b, mode == Some(m))));
        let digits = position_digits(doc, self.position(doc), self.in_time);
        let assignment = match self.assign {
            Assign::Pan => *b"PN",
            Assign::Sends => {
                let buses = send_buses(doc);
                let at = buses.iter().position(|b| Some(*b) == self.send);
                [b'S', at.map_or(b'-', |i| b'0' + (i as u8 + 1).min(9))]
            }
            Assign::Plugins => *b"PL",
            Assign::Eq => *b"EQ",
            Assign::Instrument => *b"IN",
        };
        let held = self.held(Control::Master).is_some();
        let level = aim::level(doc, Channel::Master).map_or(0.0, |l| l.0);
        let Some(unit) = self.main() else {
            return;
        };
        if !held {
            unit.motor(MASTER, crate::widgets::fader_position(level));
        }
        for (button, on) in lights {
            unit.light(button, on);
        }
        for (place, figure) in digits.bytes().enumerate().take(DIGITS) {
            if unit.shown.digits[place] != Some(figure) {
                unit.shown.digits[place] = Some(figure);
                unit.out.push(mackie::digit(place, figure));
            }
        }
        if unit.shown.assignment != Some(assignment) {
            unit.shown.assignment = Some(assignment);
            unit.out.extend(mackie::assignment(assignment));
        }
    }

    fn show_meters(&mut self, doc: &Document, now: Instant) {
        let tracks = self.tracks(doc);
        for (u, unit) in self.units.iter_mut().enumerate() {
            let sent = unit.shown.meters_sent;
            if sent.is_some_and(|t| now.duration_since(t) < METER_EVERY) {
                continue;
            }
            unit.shown.meters_sent = Some(now);
            if !unit.shown.metering {
                unit.shown.metering = true;
                let device = unit.device;
                unit.out.push(mackie::upright_meters(device));
                unit.out
                    .extend((0..STRIPS).map(|strip| mackie::meter_on(device, strip)));
            }
            for strip in 0..STRIPS {
                let track = tracks.get(self.first + u * STRIPS + strip);
                let level = track.map(|id| doc.track_level(*id)).unwrap_or_default();
                let step = meter_step(level.level[0].max(level.level[1]));
                let again = |(before, at): (u8, Instant)| {
                    before != step || (step > 0 && now.duration_since(at) >= METER_AGAIN)
                };
                if unit.shown.meters[strip].is_none_or(again) {
                    unit.shown.meters[strip] = Some((step, now));
                    unit.out.push(mackie::meter(strip, step));
                }
                if unit.shown.overloads[strip] != level.clipped {
                    unit.shown.overloads[strip] = level.clipped;
                    unit.out.push(mackie::overload(strip, level.clipped));
                }
            }
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
