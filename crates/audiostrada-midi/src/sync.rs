//! Leading other devices: MIDI clock and timecode, timed from the audio engine. The audio
//! thread notes where it is at every block; the MIDI thread works out from it what is being
//! heard at any instant, a little ahead of it when a device needs that.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use audiostrada_core::tempo::TempoMap;
use audiostrada_rt::{Receiver, Sender, channel};

/// What the audio thread notes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Note {
    Run(Run),
    Block {
        /// Frames since the stream started.
        frame: u64,
        at: Instant,
        /// Frames before this block is heard.
        latency: u32,
    },
}

/// A stretch without a jump, from `frame` on: stopped, or playing on and around the loop.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Run {
    frame: u64,
    position: u64,
    playing: bool,
    looping: Option<(u64, u64)>,
    /// The stretch it goes on, when only the loop changed: its first frame, how many times it
    /// went round and where it last started.
    stretch: (u64, u64),
    origin: u64,
}

impl Run {
    /// Position `frames` after its start, and how many times the loop went round.
    fn after(&self, frames: f64) -> (f64, u64) {
        if !self.playing {
            return (self.position as f64, 0);
        }
        let position = self.position as f64 + frames.max(0.0);
        match self.looping {
            Some((start, end)) if start < end && self.position < end && position >= end as f64 => {
                let (length, over) = ((end - start) as f64, position - end as f64);
                (
                    start as f64 + over % length,
                    1 + (over / length).floor() as u64,
                )
            }
            _ => (position, 0),
        }
    }
}

/// Audio-thread side: never waits, and says again what a full ring lost.
#[derive(Debug)]
pub struct SyncTap {
    sender: Sender<Note>,
    /// Frames of the blocks before this one, and of this one.
    frame: u64,
    frames: u64,
    run: Option<Run>,
    unsent: bool,
}

impl SyncTap {
    /// At the start of a device block.
    pub fn block(&mut self, at: Instant, frames: usize, latency: u32) {
        self.frame += std::mem::replace(&mut self.frames, frames as u64);
        let frame = self.frame;
        let _ = self.sender.try_send(Note::Block { frame, at, latency });
    }

    /// A stretch of the block, `offset` frames into it.
    pub fn stretch(
        &mut self,
        offset: usize,
        position: u64,
        playing: bool,
        looping: Option<(u64, u64)>,
    ) {
        let frame = self.frame + offset as u64;
        let goes_on = self.run.is_some_and(|r| {
            r.playing == playing
                && r.looping == looping
                && r.after((frame - r.frame) as f64).0 == position as f64
        });
        if !goes_on {
            let same = self.run.filter(|r| r.playing && playing).and_then(|r| {
                let (place, rounds) = r.after((frame - r.frame) as f64);
                (place == position as f64).then(|| {
                    let origin = match (rounds, r.looping) {
                        (1.., Some((start, _))) => start,
                        _ => r.origin,
                    };
                    ((r.stretch.0, r.stretch.1 + rounds), origin)
                })
            });
            let (stretch, origin) = same.unwrap_or(((frame, 0), position));
            self.run = Some(Run {
                frame,
                position,
                playing,
                looping,
                stretch,
                origin,
            });
            self.unsent = true;
        }
        if self.unsent
            && let Some(run) = self.run
        {
            self.unsent = self.sender.try_send(Note::Run(run)).is_err();
        }
    }
}

/// What the MIDI thread reads.
#[derive(Debug)]
pub struct SyncFeed {
    receiver: Receiver<Note>,
    rate: u32,
}

/// Both ends, for a stream at `rate`.
pub fn feed(rate: u32) -> (SyncTap, SyncFeed) {
    let (sender, receiver) = channel(1024);
    let tap = SyncTap {
        sender,
        frame: 0,
        frames: 0,
        run: None,
        unsent: false,
    };
    (tap, SyncFeed { receiver, rate })
}

/// What is heard at an instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heard {
    pub playing: bool,
    /// Engine samples.
    pub position: f64,
    /// Where the stretch heard started: after a start, a jump or the end of a loop.
    pub origin: f64,
    /// Tells one stretch from another.
    pub stretch: (u64, u64),
}

/// The engine's time line rebuilt from its notes, the jitter of the audio callbacks smoothed.
#[derive(Debug)]
pub struct Timeline {
    feed: SyncFeed,
    runs: VecDeque<Run>,
    /// An instant and the frame it matches; seconds per frame.
    anchor: Option<(Instant, f64)>,
    pace: f64,
    latency: f64,
    /// The last block, and its instant.
    last: Option<Instant>,
}

/// A callback later or earlier than expected by more than this starts the smoothing again.
const LOST: f64 = 0.05;
/// Without a block for so long, in seconds, the stream is dead and the song stopped.
const DEAD: f64 = 0.5;

impl Timeline {
    pub fn new(feed: SyncFeed) -> Self {
        let pace = 1.0 / f64::from(feed.rate.max(1));
        Self {
            feed,
            runs: VecDeque::new(),
            anchor: None,
            pace,
            latency: 0.0,
            last: None,
        }
    }

    pub fn rate(&self) -> u32 {
        self.feed.rate
    }

    pub fn poll(&mut self) {
        while let Some(note) = self.feed.receiver.try_recv() {
            match note {
                Note::Run(run) => {
                    self.runs.push_back(run);
                    if self.runs.len() > 64 {
                        self.runs.pop_front();
                    }
                }
                Note::Block { frame, at, latency } => {
                    self.latency = f64::from(latency);
                    self.last = Some(at);
                    self.hear(at, frame as f64);
                }
            }
        }
    }

    fn hear(&mut self, at: Instant, frame: f64) {
        let nominal = 1.0 / f64::from(self.feed.rate.max(1));
        let Some((then, before)) = self.anchor.filter(|a| frame > a.1) else {
            self.anchor = Some((at, frame));
            self.pace = nominal;
            return;
        };
        let elapsed = at.saturating_duration_since(then).as_secs_f64();
        let expected = (frame - before) * self.pace;
        let error = elapsed - expected;
        if error.abs() > LOST {
            self.anchor = Some((at, frame));
            self.pace = nominal;
            return;
        }
        // A delay-locked loop following over about a second.
        let weight = (expected * 2.0).min(0.5);
        let moved = (expected + error * weight).max(0.0);
        self.anchor = Some((then + std::time::Duration::from_secs_f64(moved), frame));
        self.pace = (self.pace + error * weight * weight * 0.25 / (frame - before))
            .clamp(nominal * 0.995, nominal * 1.005);
    }

    /// What is heard `ahead` seconds after `now`, before it when negative.
    pub fn at(&self, now: Instant, ahead: f64) -> Option<Heard> {
        let (anchor, frame) = self.anchor?;
        let since = if now >= anchor {
            (now - anchor).as_secs_f64()
        } else {
            -(anchor - now).as_secs_f64()
        };
        let silent = self
            .last
            .map_or(0.0, |l| now.saturating_duration_since(l).as_secs_f64());
        let dead = silent > DEAD;
        let since = if dead { since - silent } else { since };
        let frame = frame + (since + ahead) / self.pace - self.latency;
        let run = self
            .runs
            .iter()
            .rev()
            .find(|r| r.frame as f64 <= frame)
            .or(self.runs.front())?;
        let (position, rounds) = run.after(frame - run.frame as f64);
        let origin = match (rounds, run.looping) {
            (1.., Some((start, _))) => start,
            _ => run.origin,
        };
        if dead {
            return Some(Heard {
                playing: false,
                position,
                origin: position,
                stretch: (u64::MAX, 0),
            });
        }
        Some(Heard {
            playing: run.playing,
            position,
            origin: origin as f64,
            stretch: (run.stretch.0, run.stretch.1 + rounds),
        })
    }
}

const TICKS: f64 = 24.0;
/// Clock ticks in a song position unit, a sixteenth.
const SIXTEENTH: f64 = 6.0;
/// Highest song position MIDI can name.
const LAST_SIXTEENTH: i64 = 16_383;

/// MIDI clock for one output.
#[derive(Debug, Default)]
pub struct Clock {
    running: bool,
    stretch: Option<(u64, u64)>,
    /// The next tick, counted from the start of the song.
    next: i64,
    /// Start or continue is still to be sent.
    armed: bool,
    /// Ticks since the last one while stopped.
    idle: f64,
}

impl Clock {
    /// The messages due, `elapsed` seconds after the last call.
    pub fn step(
        &mut self,
        heard: &Heard,
        tempo: &TempoMap,
        rate: u32,
        elapsed: f64,
        send: &mut dyn FnMut(&[u8]),
    ) {
        let rate = f64::from(rate.max(1));
        let tick = |position: f64| tempo.seconds_to_beat(position / rate) * TICKS;
        let now = tick(heard.position);
        // The tempo map moved the song under the ticks.
        let lost = self.running && !self.armed && (now - self.next as f64).abs() > TICKS;
        if self.stretch != Some(heard.stretch) || lost {
            if self.running {
                send(&[0xFC]);
                self.running = false;
            }
            self.stretch = Some(heard.stretch);
            // Joined in the middle of it, the stretch is taken from here.
            let origin = tick(heard.origin);
            let from = if lost || now - origin > SIXTEENTH {
                now
            } else {
                origin
            };
            let sixteenth = ((from - 0.05) / SIXTEENTH).ceil().max(0.0) as i64;
            if sixteenth <= LAST_SIXTEENTH && (sixteenth > 0 || !heard.playing) {
                send(&[0xF2, (sixteenth & 0x7F) as u8, (sixteenth >> 7) as u8]);
            }
            self.next = sixteenth * SIXTEENTH as i64;
            self.running = heard.playing;
            self.armed = heard.playing;
        }
        if self.running && !self.armed {
            while self.next as f64 <= now {
                send(&[0xF8]);
                self.next += 1;
            }
            return;
        }
        if self.armed && now >= self.next as f64 - 0.5 {
            // Its first tick, the beat itself, comes with the next step.
            send(&[if self.next == 0 { 0xFA } else { 0xFB }]);
            self.armed = false;
            self.idle = 0.0;
            return;
        }
        // Stopped, the clock goes on for the devices to know the tempo.
        let beat = tempo.seconds_to_beat(heard.position / rate);
        self.idle += elapsed * tempo.bpm_at_beat(beat) / 60.0 * TICKS;
        if self.idle >= 1.0 {
            self.idle = self.idle.fract();
            send(&[0xF8]);
        }
    }

    /// Leaves the device stopped.
    pub fn finish(&mut self, send: &mut dyn FnMut(&[u8])) {
        if std::mem::take(&mut self.running) {
            send(&[0xFC]);
        }
        *self = Self::default();
    }
}

/// Frames per second of the timecode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameRate {
    Film,
    #[default]
    Pal,
    /// 29.97, the count skipping two numbers a minute.
    Drop,
    Full,
}

impl FrameRate {
    pub const ALL: [Self; 4] = [Self::Film, Self::Pal, Self::Drop, Self::Full];

    /// As MIDI numbers them.
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Self {
        Self::ALL[usize::from(code & 3)]
    }

    pub fn name(self) -> &'static str {
        ["24", "25", "29.97 drop", "30"][self as usize]
    }

    pub fn fps(self) -> f64 {
        match self {
            Self::Film => 24.0,
            Self::Pal => 25.0,
            Self::Drop => 30_000.0 / 1001.0,
            Self::Full => 30.0,
        }
    }

    /// Hours, minutes, seconds and frames of a frame counted from zero.
    pub fn split(self, frame: u64) -> [u8; 4] {
        let base = self.fps().ceil() as u64;
        let frame = if self == Self::Drop {
            let (tens, rest) = (frame / 17_982, frame % 17_982);
            frame + 18 * tens + 2 * (rest.saturating_sub(2) / 1798)
        } else {
            frame
        };
        [
            (frame / (3600 * base) % 24) as u8,
            (frame / (60 * base) % 60) as u8,
            (frame / base % 60) as u8,
            (frame % base) as u8,
        ]
    }

    /// The frame named by hours, minutes, seconds and frames.
    pub fn join(self, [h, m, s, f]: [u8; 4]) -> u64 {
        let base = self.fps().ceil() as u64;
        let minutes = u64::from(h) * 60 + u64::from(m);
        let frame = (minutes * 60 + u64::from(s)) * base + u64::from(f);
        if self == Self::Drop {
            frame - 2 * (minutes - minutes / 10)
        } else {
            frame
        }
    }
}

/// Quarter frames never sent late all at once: two whole times.
const LATE: f64 = 16.0;

/// MIDI timecode for one output, zero at the start of the song.
#[derive(Debug, Default)]
pub struct Timecode {
    stretch: Option<(u64, u64)>,
    /// The next quarter frame.
    next: u64,
}

impl Timecode {
    pub fn step(
        &mut self,
        heard: &Heard,
        rate: u32,
        frames: FrameRate,
        send: &mut dyn FnMut(&[u8]),
    ) {
        let quarter = |position: f64| position / f64::from(rate.max(1)) * frames.fps() * 4.0;
        let now = quarter(heard.position);
        let lost = heard.playing && now - self.next as f64 > LATE;
        if self.stretch != Some(heard.stretch) || lost {
            self.stretch = Some(heard.stretch);
            // Joined in the middle of it, the stretch is taken from here.
            let origin = quarter(heard.origin);
            let from = if now - origin > LATE { now } else { origin };
            let [h, m, s, f] = frames.split((from / 4.0 + 1e-6) as u64);
            let h = h | frames.code() << 5;
            send(&[0xF0, 0x7F, 0x7F, 0x01, 0x01, h, m, s, f, 0xF7]);
            // A time takes eight messages, two frames; they start on an even one.
            self.next = ((from - 1e-3) / 8.0).ceil().max(0.0) as u64 * 8;
        }
        if !heard.playing {
            return;
        }
        while self.next as f64 <= now {
            let [h, m, s, f] = frames.split(self.next / 8 * 2);
            let piece = (self.next % 8) as u8;
            let half = match piece {
                0 => f & 15,
                1 => f >> 4,
                2 => s & 15,
                3 => s >> 4,
                4 => m & 15,
                5 => m >> 4,
                6 => h & 15,
                _ => h >> 4 | frames.code() << 1,
            };
            send(&[0xF1, piece << 4 | half]);
            self.next += 1;
        }
    }
}

/// One output kept in time.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub name: String,
    pub clock: bool,
    pub timecode: bool,
    /// Sent later by so many milliseconds, earlier when negative.
    pub offset_ms: f32,
}

/// Leads the outputs chosen, stepped by the MIDI output thread.
#[derive(Debug, Default)]
pub struct Leader {
    timeline: Option<Timeline>,
    tempo: Arc<TempoMap>,
    frames: FrameRate,
    ports: Vec<(Port, Clock, Timecode)>,
    last: Option<Instant>,
}

impl Leader {
    pub fn set_feed(&mut self, feed: SyncFeed) {
        self.timeline = Some(Timeline::new(feed));
        for (_, clock, timecode) in &mut self.ports {
            clock.stretch = None;
            timecode.stretch = None;
        }
    }

    pub fn set_tempo(&mut self, tempo: Arc<TempoMap>) {
        self.tempo = tempo;
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.ports.iter().map(|p| p.0.name.as_str())
    }

    /// Changes the outputs led; those left are told to stop through `send`.
    pub fn set_ports(
        &mut self,
        ports: &[Port],
        frames: FrameRate,
        send: &mut dyn FnMut(&str, &[u8]),
    ) {
        if frames != self.frames {
            self.frames = frames;
            self.ports
                .iter_mut()
                .for_each(|p| p.2 = Timecode::default());
        }
        let mut old = std::mem::take(&mut self.ports);
        for port in ports {
            let kept = old
                .iter()
                .position(|o| o.0.name == port.name)
                .map(|i| old.swap_remove(i));
            let (mut clock, mut timecode) = kept.map(|k| (k.1, k.2)).unwrap_or_default();
            if !port.clock {
                clock.finish(&mut |m| send(&port.name, m));
            }
            if !port.timecode {
                timecode = Timecode::default();
            }
            self.ports.push((port.clone(), clock, timecode));
        }
        for (port, mut clock, _) in old {
            clock.finish(&mut |m| send(&port.name, m));
        }
    }

    /// The devices `there` does not know have gone or just come: they start anew.
    pub fn rejoin(&mut self, there: impl Fn(&str) -> bool) {
        for (port, clock, timecode) in &mut self.ports {
            if !there(&port.name) {
                *clock = Clock::default();
                *timecode = Timecode::default();
            }
        }
    }

    pub fn step(&mut self, now: Instant, send: &mut dyn FnMut(&str, &[u8])) {
        let Some(timeline) = &mut self.timeline else {
            return;
        };
        timeline.poll();
        let elapsed = self
            .last
            .replace(now)
            .map_or(0.0, |l| now.saturating_duration_since(l).as_secs_f64());
        let rate = timeline.rate();
        for (port, clock, timecode) in &mut self.ports {
            let Some(heard) = timeline.at(now, f64::from(-port.offset_ms) / 1000.0) else {
                continue;
            };
            let mut send = |m: &[u8]| send(&port.name, m);
            if port.clock {
                clock.step(&heard, &self.tempo, rate, elapsed, &mut send);
            }
            if port.timecode {
                timecode.step(&heard, rate, self.frames, &mut send);
            }
        }
    }

    /// Stops every device, before the thread ends.
    pub fn finish(&mut self, send: &mut dyn FnMut(&str, &[u8])) {
        for (port, clock, _) in &mut self.ports {
            clock.finish(&mut |m| send(&port.name, m));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const RATE: u32 = 48_000;
    const BLOCK: usize = 256;

    /// A transport played block by block, the callbacks late by up to 3 ms at random.
    struct Player {
        tap: SyncTap,
        start: Instant,
        frame: u64,
        position: u64,
        playing: bool,
        looping: Option<(u64, u64)>,
        seed: u32,
    }

    impl Player {
        fn new() -> (Self, SyncFeed) {
            let (tap, feed) = feed(RATE);
            let player = Self {
                tap,
                start: Instant::now(),
                frame: 0,
                position: 0,
                playing: false,
                looping: None,
                seed: 7,
            };
            (player, feed)
        }

        fn block(&mut self) {
            self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let late = f64::from(self.seed >> 16 & 0xFF) / 255.0 * 0.003;
            let at = self.time(self.frame as f64) + Duration::from_secs_f64(late);
            self.tap.block(at, BLOCK, 0);
            let mut done = 0;
            while done < BLOCK {
                let mut n = BLOCK - done;
                let wrap = self.looping.filter(|l| self.playing && self.position < l.1);
                if let Some((_, end)) = wrap {
                    n = n.min((end - self.position) as usize);
                }
                self.tap
                    .stretch(done, self.position, self.playing, self.looping);
                done += n;
                if self.playing {
                    self.position += n as u64;
                    if let Some((start, end)) = wrap
                        && self.position >= end
                    {
                        self.position = start;
                    }
                }
            }
            self.frame += BLOCK as u64;
        }

        fn time(&self, frame: f64) -> Instant {
            self.start + Duration::from_secs_f64(frame / f64::from(RATE))
        }
    }

    type Script<'a> = &'a [(f64, fn(&mut Player))];

    /// Plays `script` (time in seconds, change) for `seconds`, stepping the leader every
    /// millisecond; the messages with the time they were sent at.
    fn lead(port: Port, tempo: TempoMap, seconds: f64, script: Script<'_>) -> Vec<(f64, Vec<u8>)> {
        let (mut player, feed) = Player::new();
        let mut leader = Leader::default();
        leader.set_feed(feed);
        leader.set_tempo(Arc::new(tempo));
        leader.set_ports(&[port], FrameRate::Pal, &mut |_, _| {});
        let mut sent = Vec::new();
        let mut script = script.iter().peekable();
        for ms in 0..(seconds * 1000.0) as u64 {
            let t = ms as f64 / 1000.0;
            while player.frame as f64 / f64::from(RATE) <= t {
                if let Some((_, change)) = script.next_if(|s| s.0 <= t) {
                    change(&mut player);
                }
                player.block();
            }
            // Late as well, as a thread is.
            leader.step(player.time(t * f64::from(RATE)), &mut |_, m| {
                sent.push((t, m.to_vec()));
            });
        }
        sent
    }

    fn clock(offset_ms: f32) -> Port {
        Port {
            name: "out".into(),
            clock: true,
            timecode: false,
            offset_ms,
        }
    }

    fn times(sent: &[(f64, Vec<u8>)], status: u8) -> Vec<f64> {
        sent.iter()
            .filter(|m| m.1[0] == status)
            .map(|m| m.0)
            .collect()
    }

    #[test]
    fn the_clock_starts_on_the_beat_and_stays_on_it() {
        let sent = lead(
            clock(0.0),
            TempoMap::constant(120.0, 4, 4),
            21.0,
            &[(1.0, |p| p.playing = true)],
        );
        let start = times(&sent, 0xFA);
        assert_eq!(start.len(), 1);
        let ticks: Vec<f64> = times(&sent, 0xF8)
            .into_iter()
            .filter(|t| *t > start[0])
            .collect();
        assert!(ticks[0] - 1.0 < 0.012, "{}", ticks[0]);
        // 48 ticks a second, within the jitter of the callbacks and of the steps.
        let begun = ticks[0];
        for (i, t) in ticks.iter().enumerate().skip(48) {
            let wanted = begun + i as f64 / 48.0;
            assert!((t - wanted).abs() < 0.005, "tick {i}: {t} for {wanted}");
        }
        assert!(ticks.len() > 950);
        // Before the start, the tempo is told all the same.
        let before = times(&sent, 0xF8).iter().filter(|t| **t < 1.0).count();
        assert!((44..=50).contains(&before), "{before}");
    }

    #[test]
    fn the_clock_follows_tempo_changes_loops_and_jumps() {
        use audiostrada_core::tempo::{TempoPoint, TimeSignature};
        let signature = TimeSignature {
            bar: 0,
            numerator: 4,
            denominator: 4,
        };
        let map = TempoMap::new(
            vec![
                TempoPoint {
                    beat: 0.0,
                    bpm: 120.0,
                },
                TempoPoint {
                    beat: 4.0,
                    bpm: 60.0,
                },
            ],
            vec![signature],
        );
        // Two seconds at 48 ticks a second, then two at 24.
        let sent = lead(clock(0.0), map, 4.1, &[(0.0, |p| p.playing = true)]);
        let ticks = times(&sent, 0xF8);
        let count = |a: f64, b: f64| ticks.iter().filter(|t| (a..b).contains(*t)).count();
        assert!((95..=97).contains(&count(0.0, 2.0)), "{}", count(0.0, 2.0));
        assert!((47..=49).contains(&count(2.0, 4.0)), "{}", count(2.0, 4.0));

        // A loop of the second bar at 120: sent back to it at each turn.
        let sent = lead(
            clock(0.0),
            TempoMap::constant(120.0, 4, 4),
            7.0,
            &[
                (0.0, |p| {
                    p.playing = true;
                    p.position = 96_000;
                    p.looping = Some((96_000, 192_000));
                }),
                (5.0, |p| p.playing = false),
            ],
        );
        let places: Vec<_> = sent.iter().filter(|m| m.1[0] == 0xF2).collect();
        // At the start, at each turn, then where it stopped (not told: past the ticks).
        assert_eq!(places[0].1, [0xF2, 16, 0]);
        assert_eq!(places[1].1, [0xF2, 16, 0]);
        assert!((places[1].0 - 2.0).abs() < 0.01, "{}", places[1].0);
        assert_eq!(times(&sent, 0xFB).len(), 3);
        let stops = times(&sent, 0xFC);
        assert_eq!(stops.len(), 3);
        assert!((stops[2] - 5.0).abs() < 0.015);
        let turn = sent.iter().filter(|m| (2.0..3.99).contains(&m.0));
        let ticks = turn.filter(|m| m.1[0] == 0xF8).count();
        assert!((94..=97).contains(&ticks), "{ticks}");
    }

    #[test]
    fn starting_between_two_sixteenths_waits_for_the_next() {
        // An eighth and a bit at 120: 0.3 s, the next sixteenth at 0.375.
        let sent = lead(
            clock(0.0),
            TempoMap::constant(120.0, 4, 4),
            1.0,
            &[(0.0, |p| {
                p.position = 14_400;
                p.playing = true;
            })],
        );
        let place = sent.iter().find(|m| m.1[0] == 0xF2 && m.1[1] > 0).unwrap();
        assert_eq!(place.1, [0xF2, 3, 0]);
        let go = times(&sent, 0xFB)[0];
        let beat = times(&sent, 0xF8).into_iter().find(|t| *t > go).unwrap();
        assert!((beat - 0.075).abs() < 0.006, "{beat}");
    }

    #[test]
    fn an_offset_moves_the_clock_either_way() {
        let at = |offset: f32| {
            let sent = lead(
                clock(offset),
                TempoMap::constant(120.0, 4, 4),
                4.0,
                &[(1.0, |p| p.playing = true)],
            );
            let start = times(&sent, 0xFA)[0];
            // The hundredth tick after the start.
            times(&sent, 0xF8)
                .into_iter()
                .filter(|t| *t > start)
                .nth(100)
                .unwrap()
        };
        let straight = at(0.0);
        assert!((at(30.0) - straight - 0.030).abs() < 0.004);
        assert!((at(-30.0) - straight + 0.030).abs() < 0.004);
    }

    #[test]
    fn timecode_counts_as_its_rate_does() {
        assert_eq!(FrameRate::Pal.split(25 * 3661 + 7), [1, 1, 1, 7]);
        // The first number after a minute is 2, but every ten minutes.
        assert_eq!(FrameRate::Drop.split(1799), [0, 0, 59, 29]);
        assert_eq!(FrameRate::Drop.split(1800), [0, 1, 0, 2]);
        assert_eq!(FrameRate::Drop.split(17_982), [0, 10, 0, 0]);
        for rate in FrameRate::ALL {
            assert_eq!(FrameRate::from_code(rate.code()), rate);
            for frame in (0..200_000).step_by(37).chain([1799, 1800, 17_981, 17_982]) {
                assert_eq!(rate.join(rate.split(frame)), frame, "{rate:?}");
            }
        }
    }

    #[test]
    fn timecode_names_the_time_heard() {
        let port = Port {
            clock: false,
            timecode: true,
            ..clock(0.0)
        };
        let sent = lead(
            port,
            TempoMap::default(),
            3.0,
            &[(0.5, |p| {
                p.position = 48_000 * 62;
                p.playing = true;
            })],
        );
        let full = sent.iter().rev().find(|m| m.1[0] == 0xF0).unwrap();
        assert_eq!(full.1[5..9], [1 << 5, 1, 2, 0]);
        let quarters: Vec<_> = sent.iter().filter(|m| m.1[0] == 0xF1).collect();
        // A hundred a second at 25 frames.
        assert!((248..=252).contains(&quarters.len()), "{}", quarters.len());
        let pieces: Vec<u8> = quarters[..8].iter().map(|m| m.1[1]).collect();
        assert_eq!(pieces, [0, 0x10, 0x22, 0x30, 0x41, 0x50, 0x60, 0x72]);
        // A second later, the time of the frame is a second more.
        assert_eq!(quarters[104].1[1] >> 4, 0);
        assert_eq!(quarters[104 + 2].1[1], 0x23);
    }

    #[test]
    fn changing_the_loop_does_not_stop_the_devices() {
        let sent = lead(
            clock(0.0),
            TempoMap::constant(120.0, 4, 4),
            6.0,
            &[
                (0.0, |p| p.playing = true),
                (1.0, |p| p.looping = Some((0, 192_000))),
                (1.3, |p| p.looping = Some((96_000, 192_000))),
                // Past its end once: it went round, then lets go.
                (4.5, |p| p.looping = None),
            ],
        );
        assert_eq!(times(&sent, 0xFC).len(), 1, "only where it goes round");
        let port = Port {
            clock: false,
            timecode: true,
            ..clock(0.0)
        };
        let sent = lead(
            port,
            TempoMap::default(),
            2.0,
            &[
                (0.0, |p| p.playing = true),
                (1.0, |p| p.looping = Some((0, 192_000))),
            ],
        );
        assert_eq!(times(&sent, 0xF0).len(), 1);
    }

    #[test]
    fn a_dead_stream_stops_the_devices() {
        let (mut player, feed) = Player::new();
        let mut leader = Leader::default();
        leader.set_feed(feed);
        leader.set_ports(&[clock(0.0)], FrameRate::Pal, &mut |_, _| {});
        player.playing = true;
        let mut sent = Vec::new();
        for ms in 0..3000 {
            let t = f64::from(ms) / 1000.0;
            while t < 1.0 && player.frame as f64 / f64::from(RATE) <= t {
                player.block();
            }
            leader.step(player.time(t * f64::from(RATE)), &mut |_, m| {
                sent.push((t, m.to_vec()));
            });
        }
        let stops = times(&sent, 0xFC);
        assert_eq!(stops.len(), 1);
        assert!((1.4..1.6).contains(&stops[0]), "{}", stops[0]);
    }

    #[test]
    fn an_output_joining_in_the_middle_starts_from_there() {
        let (mut player, feed) = Player::new();
        let mut leader = Leader::default();
        leader.set_feed(feed);
        player.playing = true;
        let port = Port {
            timecode: true,
            ..clock(0.0)
        };
        let mut sent = Vec::new();
        for ms in 0..8000 {
            let t = f64::from(ms) / 1000.0;
            while player.frame as f64 / f64::from(RATE) <= t {
                player.block();
            }
            match ms {
                4000 => {
                    leader.set_ports(std::slice::from_ref(&port), FrameRate::Pal, &mut |_, _| {})
                }
                // Its device went and came back.
                6000 => leader.rejoin(|_| false),
                _ => {}
            }
            leader.step(player.time(t * f64::from(RATE)), &mut |_, m| {
                sent.push((t, m.to_vec()));
            });
        }
        // Eight beats in, then twelve.
        let places: Vec<_> = sent.iter().filter(|m| m.1[0] == 0xF2).collect();
        assert_eq!(places.len(), 2);
        assert!((32..=33).contains(&places[0].1[1]) && (48..=49).contains(&places[1].1[1]));
        assert_eq!(times(&sent, 0xFB).len(), 2);
        let full: Vec<_> = sent.iter().filter(|m| m.1[0] == 0xF0).collect();
        let frame = |m: &[u8]| i32::from(m[7]) * 25 + i32::from(m[8]);
        assert!((frame(&full[0].1) - 100).abs() <= 1 && (frame(&full[1].1) - 150).abs() <= 1);
        assert!((380..=402).contains(&times(&sent, 0xF1).len()));
    }
}
