//! Following another device: where its MIDI clock or its timecode says the song is, each
//! message's jitter averaged out.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::sync::FrameRate;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Clock,
    Timecode,
}

/// A place in the song, as the leader names it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Quarter notes from the start.
    Beat(f64),
    Seconds(f64),
}

/// The leader plays: it was at `place` at the instant `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub place: Place,
    pub at: Instant,
    /// Changes when it starts or jumps.
    pub start: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub line: Option<Line>,
    /// Where it stands while stopped, with a number that changes each time it says so.
    pub stands: Option<(u64, Place)>,
    /// Started, its first tick still to come.
    pub starting: bool,
    /// The tempo of the clock, once known.
    pub bpm: Option<f64>,
    /// Known over several beats, to a few hundredths.
    pub steady: bool,
    /// Something was received lately.
    pub alive: bool,
}

/// Ticks averaged at most: eight beats.
const WINDOW: usize = 192;
/// Ticks before a tempo is told.
const ENOUGH: usize = 24;
/// Silence after which a leader is taken for stopped or gone.
const GONE: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
struct State {
    source: Source,
    heard: Option<Instant>,
    playing: bool,
    start: u64,
    stands: Option<(u64, Place)>,
    /// Times of the last clock ticks, and the number of the last one from the start.
    ticks: VecDeque<Instant>,
    /// Time between ticks known before the ones above.
    settled: Option<f64>,
    tick: i64,
    /// Song position in ticks, from which the clock goes on.
    from: i64,
    /// Quarter frames of the time being received.
    pieces: [u8; 8],
    wanted: u8,
    /// The last times received, in seconds, with their instants.
    times: VecDeque<(Instant, f64)>,
}

/// Numbers starts, jumps and places, never the same from one follower to the next.
static COUNT: AtomicU64 = AtomicU64::new(1);

type Wake = Box<dyn Fn() + Send + Sync>;

/// Fed by the thread of a MIDI input, read by the interface.
#[derive(Default)]
pub struct Follower {
    state: Mutex<State>,
    wake: Option<Wake>,
}

impl std::fmt::Debug for Follower {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Follower").finish_non_exhaustive()
    }
}

impl Follower {
    pub fn new(source: Source) -> Self {
        Self {
            state: Mutex::new(State {
                source,
                ..State::default()
            }),
            wake: None,
        }
    }

    /// Calls `wake` when the leader starts, stops or moves.
    pub fn waking(mut self, wake: impl Fn() + Send + Sync + 'static) -> Self {
        self.wake = Some(Box::new(wake));
        self
    }

    pub fn message(&self, message: &[u8], now: Instant) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let before = (state.playing, state.start, state.stands, state.tick < 0);
        match state.source {
            Source::Clock => state.clock(message, now),
            Source::Timecode => state.timecode(message, now),
        }
        let changed = before != (state.playing, state.start, state.stands, state.tick < 0);
        drop(state);
        if changed && let Some(wake) = &self.wake {
            wake();
        }
    }

    pub fn status(&self, now: Instant) -> Status {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.status(now)
    }
}

impl State {
    fn next() -> u64 {
        COUNT.fetch_add(1, Ordering::Relaxed)
    }

    fn stand(&mut self, place: Place) {
        let number = Self::next();
        self.stands = Some((number, place));
    }

    fn clock(&mut self, message: &[u8], now: Instant) {
        match *message {
            [0xF8, ..] => {
                // A pause, or another tempo: the average starts again.
                if let Some(&last) = self.ticks.back() {
                    let gap = now.saturating_duration_since(last).as_secs_f64();
                    let steady = self.period().is_none_or(|p| gap < p * 2.5 + 0.02);
                    if gap > GONE.as_secs_f64() || !steady || self.changed(now) {
                        self.ticks.clear();
                        self.settled = None;
                    }
                }
                // The beat starts anew with the song, at the same pace.
                if self.playing && self.tick < 0 {
                    self.settled = self.period();
                    self.ticks.clear();
                }
                self.ticks.push_back(now);
                if self.ticks.len() > WINDOW {
                    self.ticks.pop_front();
                }
                if self.playing {
                    self.tick += 1;
                }
            }
            [0xFA, ..] => self.go(0),
            [0xFB, ..] => self.go(self.from),
            [0xFC, ..] => {
                if std::mem::take(&mut self.playing) {
                    // The tick after the last one is the first once it goes on.
                    self.from += self.tick + 1;
                    self.stand(Place::Beat(self.from as f64 / 24.0));
                }
            }
            [0xF2, low, high, ..] => {
                self.from = (i64::from(low & 0x7F) | i64::from(high & 0x7F) << 7) * 6;
                if self.playing {
                    self.go(self.from);
                } else {
                    self.stand(Place::Beat(self.from as f64 / 24.0));
                }
            }
            _ => return,
        }
        self.heard = Some(now);
    }

    /// Plays from `from`, a tick reached by the next message.
    fn go(&mut self, from: i64) {
        self.from = from;
        self.tick = -1;
        self.playing = true;
        self.start = Self::next();
    }

    /// Average time between ticks.
    fn period(&self) -> Option<f64> {
        let n = self.ticks.len();
        if n <= ENOUGH && self.settled.is_some() {
            return self.settled;
        }
        let (first, last) = (self.ticks.front()?, self.ticks.back()?);
        (n > 6).then(|| (*last - *first).as_secs_f64() / (n - 1) as f64)
    }

    /// The last beat went at another pace than the average.
    fn changed(&self, now: Instant) -> bool {
        let n = self.ticks.len();
        let (Some(period), true) = (self.period(), n > 2 * ENOUGH) else {
            return false;
        };
        let lately = now
            .saturating_duration_since(self.ticks[n - ENOUGH])
            .as_secs_f64()
            / ENOUGH as f64;
        (lately / period - 1.0).abs() > 0.03
    }

    fn timecode(&mut self, message: &[u8], now: Instant) {
        match *message {
            [0xF1, data, ..] => {
                let piece = data >> 4 & 7;
                if piece != self.wanted {
                    self.wanted = 0;
                    if piece != 0 {
                        self.heard = Some(now);
                        return;
                    }
                }
                self.pieces[usize::from(piece)] = data & 15;
                self.wanted = (piece + 1) % 8;
                if piece == 7 {
                    let p = self.pieces;
                    let rate = FrameRate::from_code(p[7] >> 1);
                    let named = [
                        p[6] | (p[7] & 1) << 4,
                        p[4] | p[5] << 4,
                        p[2] | p[3] << 4,
                        p[0] | p[1] << 4,
                    ];
                    // The time named is the one of the first piece, seven quarters of a frame ago.
                    let seconds = (rate.join(named) as f64 + 1.75) / rate.fps();
                    let expected = self
                        .times
                        .back()
                        .map(|(t, s)| s + now.saturating_duration_since(*t).as_secs_f64());
                    if !self.playing || expected.is_none_or(|e| (e - seconds).abs() > 0.1) {
                        self.times.clear();
                        self.playing = true;
                        self.start = Self::next();
                    }
                    self.times.push_back((now, seconds));
                    if self.times.len() > 25 {
                        self.times.pop_front();
                    }
                }
            }
            [0xF0, 0x7F, _, 0x01, 0x01, h, m, s, f, ..] => {
                let rate = FrameRate::from_code(h >> 5);
                let seconds = rate.join([h & 31, m, s, f]) as f64 / rate.fps();
                self.playing = false;
                self.times.clear();
                self.wanted = 0;
                self.stand(Place::Seconds(seconds));
            }
            _ => return,
        }
        self.heard = Some(now);
    }

    fn status(&self, now: Instant) -> Status {
        let quiet = self
            .heard
            .is_none_or(|h| now.saturating_duration_since(h) > GONE);
        let mut status = Status {
            stands: self.stands,
            alive: !quiet,
            ..Status::default()
        };
        if quiet {
            return status;
        }
        match self.source {
            Source::Clock => {
                let period = self.period();
                status.bpm = period
                    .filter(|_| self.ticks.len() > ENOUGH || self.settled.is_some())
                    .map(|p| 60.0 / (24.0 * p));
                status.steady = self.ticks.len() >= WINDOW;
                status.starting = self.playing && self.tick < 0;
                if self.playing
                    && self.tick >= 0
                    && let Some(&last) = self.ticks.back()
                {
                    status.line = Some(Line {
                        place: Place::Beat((self.from + self.tick) as f64 / 24.0),
                        at: period.map_or(last, |p| smoothed(&self.ticks, p)),
                        start: self.start,
                    });
                }
            }
            Source::Timecode => {
                // Quarter frames stop with the leader, without a word.
                let lately = self
                    .heard
                    .is_some_and(|h| now.saturating_duration_since(h) < GONE / 3);
                if self.playing
                    && lately
                    && let Some(&(last, _)) = self.times.back()
                {
                    let ahead = self
                        .times
                        .iter()
                        .map(|(t, s)| s + (last - *t).as_secs_f64())
                        .sum::<f64>()
                        / self.times.len() as f64;
                    status.line = Some(Line {
                        place: Place::Seconds(ahead),
                        at: last,
                        start: self.start,
                    });
                }
            }
        }
        status
    }
}

/// When the last tick should have come, from the last beat of them at an even `period`.
fn smoothed(ticks: &VecDeque<Instant>, period: f64) -> Instant {
    let last = *ticks.back().expect("called with ticks");
    let n = ticks.len().min(ENOUGH);
    let late = ticks
        .iter()
        .rev()
        .take(n)
        .enumerate()
        .map(|(i, t)| i as f64 * period - (last - *t).as_secs_f64())
        .sum::<f64>()
        / n as f64;
    if late >= 0.0 {
        last + Duration::from_secs_f64(late)
    } else {
        last.checked_sub(Duration::from_secs_f64(-late))
            .unwrap_or(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(start: Instant, seconds: f64) -> Instant {
        start + Duration::from_secs_f64(seconds)
    }

    /// Late by up to 2 ms, unevenly.
    fn late(i: usize) -> f64 {
        ((i * 7919) % 100) as f64 / 100.0 * 0.002
    }

    #[test]
    fn a_clock_is_followed_from_its_first_beat() {
        let follower = Follower::new(Source::Clock);
        let t0 = Instant::now();
        let period = 60.0 / (125.0 * 24.0);
        for i in 0..72 {
            follower.message(&[0xF8], after(t0, i as f64 * period + late(i)));
        }
        let status = follower.status(after(t0, 72.0 * period));
        assert!((status.bpm.unwrap() - 125.0).abs() < 0.3);
        assert!(status.line.is_none(), "stopped");

        follower.message(&[0xF2, 16, 0], after(t0, 71.2 * period));
        let status = follower.status(after(t0, 72.0 * period));
        assert_eq!(status.stands.unwrap().1, Place::Beat(4.0));
        follower.message(&[0xFB], after(t0, 71.5 * period));
        for i in 72..600 {
            follower.message(&[0xF8], after(t0, i as f64 * period + late(i)));
        }
        // The 528th tick from beat 4 is beat 25.96, near the instant it was due.
        let now = after(t0, 599.5 * period);
        let line = follower.status(now).line.unwrap();
        assert_eq!(line.place, Place::Beat(4.0 + 527.0 / 24.0));
        let due = after(t0, 599.0 * period + 0.001);
        let error = if line.at > due {
            line.at - due
        } else {
            due - line.at
        };
        assert!(error < Duration::from_micros(600), "{error:?}");
        assert!((follower.status(now).bpm.unwrap() - 125.0).abs() < 0.05);

        follower.message(&[0xFC], now);
        let status = follower.status(now);
        assert!(status.line.is_none());
        assert_eq!(status.stands.unwrap().1, Place::Beat(4.0 + 528.0 / 24.0));
        // Going on without a position, its next tick is the next one.
        follower.message(&[0xFB], after(now, 0.1));
        assert!(follower.status(after(now, 0.1)).starting);
        follower.message(&[0xF8], after(now, 0.11));
        let line = follower.status(after(now, 0.11)).line.unwrap();
        assert_eq!(line.place, Place::Beat(4.0 + 528.0 / 24.0));
        assert!(!follower.status(after(now, 2.0)).alive);
    }

    #[test]
    fn starts_are_told_at_once_and_numbered_apart_from_one_follower_to_the_next() {
        use std::sync::Arc;
        let told = Arc::new(AtomicU64::new(0));
        let mut starts = Vec::new();
        for _ in 0..2 {
            let t = Arc::clone(&told);
            let follower = Follower::new(Source::Clock).waking(move || {
                t.fetch_add(1, Ordering::Relaxed);
            });
            let now = Instant::now();
            follower.message(&[0xFA], now);
            follower.message(&[0xF8], after(now, 0.01));
            starts.push(follower.status(after(now, 0.01)).line.unwrap().start);
        }
        assert_ne!(starts[0], starts[1]);
        assert_eq!(told.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn a_change_of_tempo_is_heard_within_two_beats() {
        let follower = Follower::new(Source::Clock);
        let t0 = Instant::now();
        let mut t = 0.0;
        for i in 0..400 {
            t += 60.0 / 24.0 / if i < 300 { 120.0 } else { 90.0 };
            follower.message(&[0xF8], after(t0, t));
        }
        let bpm = follower.status(after(t0, t)).bpm.unwrap();
        assert!((bpm - 90.0).abs() < 0.5, "{bpm}");
    }

    #[test]
    fn timecode_is_read_back_as_it_was_sent() {
        for rate in FrameRate::ALL {
            let follower = Follower::new(Source::Timecode);
            let t0 = Instant::now();
            let begin = rate.join([1, 2, 3, 4]);
            let quarter = 1.0 / rate.fps() / 4.0;
            let mut t = 0.0;
            for q in 0..80u64 {
                let [h, m, s, f] = rate.split(begin + q / 8 * 2);
                let half = [
                    f & 15,
                    f >> 4,
                    s & 15,
                    s >> 4,
                    m & 15,
                    m >> 4,
                    h & 15,
                    h >> 4 | rate.code() << 1,
                ][(q % 8) as usize];
                t = q as f64 * quarter;
                let at = after(t0, t + late(q as usize));
                follower.message(&[0xF1, ((q % 8) as u8) << 4 | half], at);
            }
            let line = follower.status(after(t0, t + 0.01)).line.unwrap();
            let Place::Seconds(seconds) = line.place else {
                panic!("{line:?}");
            };
            let wanted = begin as f64 / rate.fps() + (line.at - t0).as_secs_f64();
            assert!((seconds - wanted).abs() < 0.002, "{seconds} {wanted}");
            // It stops without a word.
            assert!(follower.status(after(t0, t + 0.3)).line.is_none());
        }
    }

    #[test]
    fn a_full_time_places_the_song_while_stopped() {
        let follower = Follower::new(Source::Timecode);
        let now = Instant::now();
        let full = [0xF0, 0x7F, 0x7F, 1, 1, 1 << 5, 0, 2, 5, 0xF7];
        follower.message(&full, now);
        let (_, place) = follower.status(now).stands.unwrap();
        assert_eq!(place, Place::Seconds(2.2));
    }
}
