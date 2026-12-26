//! Hardware insert: external gear on a track. The engine carries the send to the interface and
//! gives what comes back as the key; here it is levelled, blended with the track delayed as
//! much as the round trip, and that delay declared so that every other track waits for it.

use crate::line::Line;
use crate::{Effect, EffectInfo, db_to_gain, key_peak, param, switch};

pub const ID: &str = "hardware";
/// Longest round trip compensated.
pub const MAX_DELAY_MS: f32 = 500.0;
/// Room over it for the way through an export (see the engine's hardware bridge).
const MARGIN_MS: f32 = 1000.0;

pub const INFO: EffectInfo = EffectInfo {
    id: ID,
    name: "Hardware insert",
    params: &[
        // Numbered from 1 as on the interface; 0 for none. The mix has outputs 1 and 2.
        param("output", "Output", 0.0, 63.0, 0.0, "").whole(),
        param("input", "Input", 0.0, 63.0, 0.0, "").whole(),
        switch("mono", "Mono", 0.0),
        param("send", "Send", -60.0, 24.0, 0.0, "dB"),
        param("return", "Return", -60.0, 24.0, 0.0, "dB"),
        param("mix", "Mix", 0.0, 100.0, 100.0, "%"),
        param("delay", "Round trip", 0.0, MAX_DELAY_MS, 0.0, "ms"),
        // The device's buffer when the round trip was measured.
        param("buffer", "Measured with", 0.0, 1000.0, 0.0, "ms"),
    ],
    meters: &["Sent", "Returned"],
    instrument: false,
    files: &[],
    category: "Utility",
    description: "External gear on a track: sent to the interface's outputs, back through its \
                  inputs, in time with the other tracks.",
};

const OUTPUT: usize = 0;
const INPUT: usize = 1;
const MONO: usize = 2;
const SEND: usize = 3;
const RETURN: usize = 4;
const MIX: usize = 5;
/// Position of the round trip among the parameters.
pub const DELAY: usize = 6;

/// Where a hardware insert goes and comes back, channels from 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    pub output: usize,
    pub input: usize,
    pub mono: bool,
    pub send: f32,
}

/// First output the gear may take: the mix has the two before.
pub const FIRST_OUTPUT: usize = 2;

/// The route set by parameter values, none while an end is not chosen.
pub fn route(values: &[f32]) -> Option<Route> {
    let channel = |v: f32| (v >= 0.5).then(|| v.round() as usize - 1);
    Some(Route {
        output: channel(*values.get(OUTPUT)?).filter(|&o| o >= FIRST_OUTPUT)?,
        input: channel(*values.get(INPUT)?)?,
        mono: values.get(MONO).is_some_and(|&m| m >= 0.5),
        send: db_to_gain(values.get(SEND).copied().unwrap_or(0.0)),
    })
}

/// The round trip in samples, once a route is chosen.
pub(crate) fn latency_of(values: &[f32], rate: f32) -> u32 {
    match (route(values), values.get(DELAY)) {
        (Some(_), Some(ms)) => (f64::from(*ms) * f64::from(rate) / 1000.0).round() as u32,
        _ => 0,
    }
}

#[derive(Debug)]
pub struct Hardware {
    rate: f32,
    values: Vec<f32>,
    delay: usize,
    dry: [Line; 2],
    /// Peaks sent and returned, falling.
    peaks: [f32; 2],
}

impl Default for Hardware {
    fn default() -> Self {
        Self {
            rate: 48_000.0,
            values: INFO.params.iter().map(|p| p.default).collect(),
            delay: 0,
            dry: [Line::default(), Line::default()],
            peaks: [0.0; 2],
        }
    }
}

impl Hardware {
    /// The track as late as what comes back.
    #[inline]
    fn late(&mut self, side: usize, x: f32) -> f32 {
        let line = &mut self.dry[side];
        line.push(x);
        // The value just written is one sample ago for the line.
        line.tap(self.delay + 1)
    }

    fn fall(&mut self, frames: usize) {
        let k = (-(frames as f32) / (self.rate * 0.3)).exp();
        self.peaks.iter_mut().for_each(|p| *p *= k);
    }
}

impl Effect for Hardware {
    fn prepare(&mut self, sample_rate: u32, _max_frames: usize) {
        self.rate = sample_rate as f32;
        let room = ((MAX_DELAY_MS + MARGIN_MS) * 0.001 * self.rate) as usize + 2;
        self.dry = [Line::new(room), Line::new(room)];
        self.delay = latency_of(&self.values, self.rate) as usize;
        self.peaks = [0.0; 2];
    }

    fn set_param(&mut self, index: usize, value: f32) {
        if let Some(v) = self.values.get_mut(index) {
            *v = value;
            self.delay = latency_of(&self.values, self.rate) as usize;
        }
    }

    /// Without its hardware (a render away from the interface), the track goes through.
    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.fall(left.len());
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            (*l, *r) = (self.late(0, *l), self.late(1, *r));
        }
    }

    fn process_keyed(&mut self, left: &mut [f32], right: &mut [f32], key: (&[f32], &[f32])) {
        self.fall(left.len());
        let mono = self.values[MONO] >= 0.5;
        let send = db_to_gain(self.values[SEND]);
        let back = db_to_gain(self.values[RETURN]);
        let wet = (self.values[MIX] / 100.0).clamp(0.0, 1.0);
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let sent = if mono {
                ((*l + *r) * 0.5).abs()
            } else {
                l.abs().max(r.abs())
            };
            self.peaks[0] = self.peaks[0].max(sent * send);
            self.peaks[1] = self.peaks[1].max(key_peak(Some(key), i, 0.0, 0.0) * back);
            let (a, b) = (
                key.0.get(i).copied().unwrap_or(0.0),
                key.1.get(i).copied().unwrap_or(0.0),
            );
            let b = if mono { a } else { b };
            let (dl, dr) = (self.late(0, *l), self.late(1, *r));
            *l = dl * (1.0 - wet) + a * back * wet;
            *r = dr * (1.0 - wet) + b * back * wet;
        }
    }

    fn reset(&mut self) {
        self.dry.iter_mut().for_each(Line::clear);
        self.peaks = [0.0; 2];
    }

    fn latency(&self) -> u32 {
        self.delay as u32
    }

    fn meters(&self, out: &mut [f32]) {
        for (o, p) in out.iter_mut().zip(self.peaks) {
            *o = 20.0 * p.max(1e-5).log10();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert(set: &[(usize, f32)]) -> Hardware {
        let mut h = Hardware::default();
        for &(i, v) in set {
            h.set_param(i, v);
        }
        h.prepare(48_000, 64);
        h
    }

    #[test]
    fn the_track_waits_for_what_comes_back() {
        // A round trip of 2 ms, half of each.
        let mut h = insert(&[(OUTPUT, 3.0), (INPUT, 5.0), (DELAY, 2.0), (MIX, 50.0)]);
        assert_eq!(h.latency(), 96);
        let mut heard = Vec::new();
        for block in 0..4 {
            let (mut l, mut key) = ([0.0; 64], [0.0; 64]);
            if block == 0 {
                l[0] = 1.0;
            }
            if block == 1 {
                key[96 - 64] = 0.5;
            }
            let mut r = l;
            h.process_keyed(&mut l, &mut r, (&key, &key));
            heard.extend(l);
        }
        assert!((heard[96] - 0.75).abs() < 1e-6, "{}", heard[96]);
        assert_eq!(heard.iter().filter(|x| **x != 0.0).count(), 1);
    }

    #[test]
    fn nothing_is_delayed_until_both_ends_are_chosen() {
        let h = insert(&[(OUTPUT, 2.0), (INPUT, 1.0)]);
        assert!(route(&h.values).is_none(), "the mix plays there");
        let mut h = insert(&[(OUTPUT, 3.0), (DELAY, 2.0)]);
        assert_eq!(h.latency(), 0);
        assert!(route(&h.values).is_none());
        let (mut l, mut r) = ([0.5; 64], [0.25; 64]);
        h.process(&mut l, &mut r);
        assert_eq!((l[0], r[63]), (0.5, 0.25));
        h.set_param(INPUT, 1.0);
        let found = route(&h.values).unwrap();
        assert_eq!((found.output, found.input, found.mono), (2, 0, false));
        assert_eq!(h.latency(), 96);
    }

    #[test]
    fn a_mono_return_plays_on_both_sides() {
        let mut h = insert(&[(OUTPUT, 3.0), (INPUT, 1.0), (MONO, 1.0), (RETURN, -6.0206)]);
        let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
        h.process_keyed(&mut l, &mut r, (&[0.5; 64], &[0.1; 64]));
        assert!((l[9] - 0.25).abs() < 1e-4 && (r[9] - 0.25).abs() < 1e-4);
    }
}
