//! Setting changes without clicks: a continuous parameter glides to its new value, and a choice
//! or a switch changes while the effect's sound dips to its input for a few milliseconds.

use audiostrada_dsp::{Effect, ParamInfo};

const RAMP_MS: f32 = 10.0;
const DIP_MS: f32 = 5.0;
/// Longest stretch processed between two steps of a ramp or of a dip, in samples.
pub(crate) const CHUNK: usize = 16;

pub(crate) struct Smoothing {
    /// Parameters that change in steps (choices, switches): they wait for a dip.
    stepped: Vec<bool>,
    target: Vec<f32>,
    current: Vec<f32>,
    /// Change of each gliding value per sample, 0 when it is still.
    step: Vec<f32>,
    ramp: f32,
    /// Share of the effect's sound: 1 heard, 0 its input alone, at the bottom of a dip.
    mix: f32,
    dip_step: f32,
    /// A stepped value waits for the bottom of the dip.
    pending: bool,
    dry: [Vec<f32>; 2],
}

impl Smoothing {
    pub fn new(params: &[ParamInfo]) -> Self {
        let n = params.len();
        Self {
            stepped: params.iter().map(ParamInfo::stepped).collect(),
            target: vec![f32::NAN; n],
            current: vec![f32::NAN; n],
            step: vec![0.0; n],
            ramp: 480.0,
            mix: 1.0,
            dip_step: 1.0 / 240.0,
            pending: false,
            dry: [Vec::new(), Vec::new()],
        }
    }

    pub fn prepare(&mut self, sample_rate: u32, max_frames: usize) {
        let rate = sample_rate as f32;
        self.ramp = (rate * RAMP_MS * 0.001).max(1.0);
        self.dip_step = 1.0 / (rate * DIP_MS * 0.001).max(1.0);
        self.dry = [vec![0.0; max_frames], vec![0.0; max_frames]];
        self.current.fill(f32::NAN);
        self.target.fill(f32::NAN);
        self.step.fill(0.0);
        self.mix = 1.0;
        self.pending = false;
    }

    /// The value the parameter `index` should reach. The first one, and every one when `now`,
    /// is applied at once.
    pub fn set(&mut self, effect: &mut dyn Effect, index: usize, value: f32, now: bool) {
        if index >= self.target.len() || value.to_bits() == self.target[index].to_bits() {
            return;
        }
        self.target[index] = value;
        if now || self.current[index].is_nan() {
            self.apply(effect, index);
        } else if self.stepped[index] {
            self.pending = true;
        } else {
            self.step[index] = (value - self.current[index]) / self.ramp;
        }
    }

    /// Something is moving: the block goes through in chunks.
    pub fn active(&self) -> bool {
        self.pending || self.mix < 1.0 || self.step.iter().any(|&s| s != 0.0)
    }

    /// Moves the gliding values on by `frames`, before the effect processes them. During a dip
    /// they wait for its bottom, where everything lands at once.
    pub fn advance(&mut self, effect: &mut dyn Effect, frames: usize) {
        if self.pending {
            return;
        }
        for i in 0..self.step.len() {
            let step = self.step[i];
            if step == 0.0 {
                continue;
            }
            let next = self.current[i] + step * frames as f32;
            let target = self.target[i];
            if (step > 0.0 && next >= target) || (step < 0.0 && next <= target) {
                self.apply(effect, i);
            } else {
                self.current[i] = next;
                effect.set_param(i, next);
            }
        }
    }

    /// Keeps the effect's input aside while a dip is under way.
    pub fn keep(&mut self, left: &[f32], right: &[f32]) {
        if self.dipping() && left.len() <= self.dry[0].len() {
            self.dry[0][..left.len()].copy_from_slice(left);
            self.dry[1][..right.len()].copy_from_slice(right);
        }
    }

    /// Blends the effect's sound with its input along the dip; at its bottom the stepped values
    /// are applied, with every glide finished.
    pub fn blend(&mut self, effect: &mut dyn Effect, left: &mut [f32], right: &mut [f32]) {
        if !self.dipping() {
            return;
        }
        let step = if self.pending {
            -self.dip_step
        } else {
            self.dip_step
        };
        let (start, frames) = (self.mix, left.len());
        if frames <= self.dry[0].len() {
            for (out, dry) in [(left, &self.dry[0]), (right, &self.dry[1])] {
                let mut mix = start;
                for (s, d) in out.iter_mut().zip(dry.iter()) {
                    mix = (mix + step).clamp(0.0, 1.0);
                    *s = d + (*s - d) * mix;
                }
            }
            self.mix = (start + step * frames as f32).clamp(0.0, 1.0);
        } else {
            // No room for the input: the change lands at once rather than never.
            self.mix = if self.pending { 0.0 } else { 1.0 };
        }
        if self.pending && self.mix == 0.0 {
            for i in 0..self.target.len() {
                let (target, current) = (self.target[i], self.current[i]);
                if !target.is_nan() && target.to_bits() != current.to_bits() {
                    self.apply(effect, i);
                }
            }
            self.pending = false;
        }
    }

    fn dipping(&self) -> bool {
        self.pending || self.mix < 1.0
    }

    fn apply(&mut self, effect: &mut dyn Effect, index: usize) {
        let value = self.target[index];
        self.current[index] = value;
        self.step[index] = 0.0;
        effect.set_param(index, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMS: [ParamInfo; 2] = [
        ParamInfo {
            id: "gain",
            name: "Gain",
            min: 0.0,
            max: 1.0,
            default: 1.0,
            unit: "",
            toggle: false,
            choices: &[],
            whole: false,
        },
        ParamInfo {
            id: "invert",
            name: "Invert",
            min: 0.0,
            max: 1.0,
            default: 0.0,
            unit: "",
            toggle: true,
            choices: &[],
            whole: false,
        },
    ];

    /// Scales its input by its gain, upside down when inverted.
    struct Scale([f32; 2]);

    impl Effect for Scale {
        fn prepare(&mut self, _: u32, _: usize) {}
        fn set_param(&mut self, index: usize, value: f32) {
            self.0[index] = value;
        }
        fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
            let g = if self.0[1] >= 0.5 {
                -self.0[0]
            } else {
                self.0[0]
            };
            for s in left.iter_mut().chain(right.iter_mut()) {
                *s *= g;
            }
        }
    }

    /// Plays blocks of 256 frames of a constant 1, setting `values` before the block `at`, as
    /// the insert does.
    fn play(changes: &[(usize, [f32; 2])], blocks: usize) -> Vec<f32> {
        let mut effect = Scale([0.0; 2]);
        let mut smoothing = Smoothing::new(&PARAMS);
        smoothing.prepare(48_000, 256);
        let mut values = [1.0, 0.0];
        let mut heard = Vec::new();
        for block in 0..blocks {
            if let Some((_, v)) = changes.iter().find(|(at, _)| *at == block) {
                values = *v;
            }
            for (i, &v) in values.iter().enumerate() {
                smoothing.set(&mut effect, i, v, false);
            }
            let (mut left, mut right) = ([1.0f32; 256], [1.0f32; 256]);
            let chunk = if smoothing.active() { CHUNK } else { 256 };
            for start in (0..256).step_by(chunk) {
                let end = (start + chunk).min(256);
                let (l, r) = (&mut left[start..end], &mut right[start..end]);
                smoothing.advance(&mut effect, end - start);
                smoothing.keep(l, r);
                effect.process(l, r);
                smoothing.blend(&mut effect, l, r);
            }
            heard.extend(left);
        }
        heard
    }

    fn largest_step(heard: &[f32]) -> f32 {
        heard
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn the_first_values_apply_at_once() {
        let heard = play(&[(0, [0.5, 0.0])], 1);
        assert_eq!(heard[0], 0.5);
    }

    #[test]
    fn a_gain_turned_down_glides_rather_than_clicks() {
        let heard = play(&[(2, [0.0, 0.0])], 8);
        assert!(largest_step(&heard) < 0.05, "{}", largest_step(&heard));
        assert_eq!(heard[511], 1.0);
        assert_eq!(*heard.last().unwrap(), 0.0, "there after 10 ms");
    }

    #[test]
    fn a_switch_turns_while_the_sound_dips_to_the_input() {
        let heard = play(&[(2, [1.0, 1.0])], 8);
        assert!(largest_step(&heard) < 0.01, "{}", largest_step(&heard));
        assert_eq!(*heard.last().unwrap(), -1.0);
    }

    #[test]
    fn a_preset_changing_a_switch_and_a_gain_lands_on_both() {
        let heard = play(&[(2, [0.25, 1.0])], 8);
        assert!(largest_step(&heard) < 0.01, "{}", largest_step(&heard));
        assert_eq!(*heard.last().unwrap(), -0.25);
    }
}
