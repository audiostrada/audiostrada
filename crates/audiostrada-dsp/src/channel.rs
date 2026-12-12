//! Channel strip: the processing of a console channel, ahead of the inserts. Filters (high and
//! low pass), gate, compressor, a four-band EQ (its outer bands shelves or bells) and a soft
//! drive, each switched on alone; off, a module is not processed at all, so a strip left alone
//! is transparent. The input gain and polarity are the track's own.

use crate::biquad::{Biquad, Coefficients, FilterKind};
use crate::loudness::Hold;
use crate::{Effect, EffectInfo, choice, db_to_gain, gain_to_db, param, switch};

pub const INFO: EffectInfo = EffectInfo {
    id: "channel",
    name: "Strada-Channel",
    description: "Filters, gate, compressor, four-band EQ and drive, as on a console channel.",
    params: &[
        switch("filters", "Filters", 0.0),
        param("hpf", "High pass", 20.0, 5000.0, 80.0, "Hz"),
        param("lpf", "Low pass", 50.0, 20000.0, 20000.0, "Hz"),
        choice("slope", "Slope", &SLOPES, 0.0),
        switch("gate", "Gate", 0.0),
        param("gate_threshold", "Gate threshold", -80.0, 0.0, -50.0, "dB"),
        param("gate_range", "Gate range", -80.0, 0.0, -40.0, "dB"),
        param("gate_attack", "Gate attack", 0.05, 50.0, 1.0, "ms"),
        param("gate_release", "Gate release", 5.0, 2000.0, 120.0, "ms"),
        switch("comp", "Compressor", 0.0),
        choice("comp_type", "Character", &crate::compressor::TYPES, 0.0),
        param("comp_threshold", "Threshold", -60.0, 0.0, -18.0, "dB"),
        param("comp_ratio", "Ratio", 1.0, 20.0, 3.0, ":1"),
        param("comp_attack", "Attack", 0.05, 100.0, 10.0, "ms"),
        param("comp_release", "Release", 10.0, 1200.0, 150.0, "ms"),
        param("comp_makeup", "Makeup", 0.0, 24.0, 0.0, "dB"),
        param("comp_mix", "Mix", 0.0, 100.0, 100.0, "%"),
        switch("eq", "EQ", 0.0),
        param("low_freq", "Low", 30.0, 400.0, 100.0, "Hz"),
        param("low_gain", "Low gain", -15.0, 15.0, 0.0, "dB"),
        param("lmf_freq", "Low mid", 30.0, 5000.0, 400.0, "Hz"),
        param("lmf_gain", "Low mid gain", -15.0, 15.0, 0.0, "dB"),
        param("lmf_q", "Low mid Q", 0.3, 4.0, 0.9, ""),
        param("hmf_freq", "High mid", 300.0, 16000.0, 2500.0, "Hz"),
        param("hmf_gain", "High mid gain", -15.0, 15.0, 0.0, "dB"),
        param("hmf_q", "High mid Q", 0.3, 4.0, 0.9, ""),
        param("high_freq", "High", 2000.0, 16000.0, 8000.0, "Hz"),
        param("high_gain", "High gain", -15.0, 15.0, 0.0, "dB"),
        param("order", "Module order", 0.0, 119.0, 0.0, "").whole(),
        switch("drive", "Drive", 0.0),
        param("drive_amount", "Drive amount", 0.0, 100.0, 30.0, "%"),
        param("output", "Output", -18.0, 18.0, 0.0, "dB"),
        // Set by the engine from the track's console color.
        choice("character", "Character", &CHARACTERS, 0.0),
        switch("low_bell", "Low bell", 0.0),
        switch("high_bell", "High bell", 0.0),
        switch("auto_gain", "Auto gain", 0.0),
        switch("gate_lookahead", "Gate lookahead", 0.0),
        param(
            "gate_key_hpf",
            "Gate detection high pass",
            20.0,
            5000.0,
            20.0,
            "Hz",
        ),
        param(
            "gate_key_lpf",
            "Gate detection low pass",
            50.0,
            20000.0,
            20000.0,
            "Hz",
        ),
        switch("gate_listen", "Gate detection listen", 0.0),
    ],
    meters: &METER_NAMES,
    instrument: false,
    files: &[],
    category: "Channel",
};

pub const SLOPES: [&str; 2] = ["12 dB/oct", "24 dB/oct"];

/// The drive's and the EQ's character: soft, or that of a console (as in
/// [`crate::console::MODELS`]).
pub const CHARACTERS: [&str; 5] = [
    "Soft",
    "British Warm",
    "British Bright",
    "American Punch",
    "Nashville",
];

/// How a console style's EQ draws its bands: its shelves (their Q, how far towards the mids
/// they really turn over, how far they go for the gain set), its bells (their width for the Q
/// set, how they narrow as the gain grows, their gain and center) and its outer bands switched
/// to bells. Fitted on reference consoles' curves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqStyle {
    pub shelf_q: f32,
    pub shelf_spread: f32,
    pub shelf_gain: f32,
    pub broad: f32,
    pub proportional: f32,
    pub bell_gain: f32,
    pub bell_freq: f32,
    pub outer_broad: f32,
}

impl EqStyle {
    fn nyquist(freq: f32, rate: f64) -> f64 {
        f64::from(freq).min(rate * 0.45)
    }

    /// A shelf at the frequency marked, of the gain set.
    pub fn shelf(&self, kind: FilterKind, freq: f32, gain: f32, rate: f64) -> Coefficients {
        let freq = if kind == FilterKind::LowShelf {
            freq * self.shelf_spread
        } else {
            freq / self.shelf_spread
        };
        Coefficients::design(
            kind,
            Self::nyquist(freq, rate),
            f64::from(self.shelf_q),
            f64::from(gain * self.shelf_gain),
            rate,
        )
    }

    fn narrowing(&self, gain: f32) -> f32 {
        1.0 + gain.abs() / 15.0 * self.proportional
    }

    /// A mid band's bell at the frequency marked, of the gain and Q set.
    pub fn bell(&self, freq: f32, gain: f32, q: f32, rate: f64) -> Coefficients {
        Coefficients::design(
            FilterKind::Peak,
            Self::nyquist(freq * self.bell_freq, rate),
            f64::from(q * self.broad * self.narrowing(gain)),
            f64::from(gain * self.bell_gain),
            rate,
        )
    }

    /// An outer band switched to a bell.
    pub fn outer_bell(&self, freq: f32, gain: f32, rate: f64) -> Coefficients {
        Coefficients::design(
            FilterKind::Peak,
            Self::nyquist(freq, rate),
            f64::from(0.7 * self.outer_broad * self.narrowing(gain)),
            f64::from(gain * self.bell_gain),
            rate,
        )
    }
}

/// The styles, in the order of [`CHARACTERS`]: soft, then each console's as fitted.
pub const EQ_STYLES: [EqStyle; 5] = [
    // Soft: the strip's own, plain.
    EqStyle {
        shelf_q: 0.7,
        shelf_spread: 1.0,
        shelf_gain: 1.0,
        broad: 1.0,
        proportional: 0.0,
        bell_gain: 1.0,
        bell_freq: 1.0,
        outer_broad: 1.0,
    },
    // British Warm.
    EqStyle {
        shelf_q: 0.765,
        shelf_spread: 2.183,
        shelf_gain: 0.97,
        broad: 0.248,
        proportional: 0.246,
        bell_gain: 0.903,
        bell_freq: 1.036,
        outer_broad: 0.204,
    },
    // British Bright.
    EqStyle {
        shelf_q: 0.479,
        shelf_spread: 2.728,
        shelf_gain: 1.034,
        broad: 0.514,
        proportional: 0.0,
        bell_gain: 1.045,
        bell_freq: 0.89,
        outer_broad: 0.508,
    },
    // American Punch.
    EqStyle {
        shelf_q: 0.471,
        shelf_spread: 3.164,
        shelf_gain: 1.067,
        broad: 0.345,
        proportional: 1.135,
        bell_gain: 0.967,
        bell_freq: 1.018,
        outer_broad: 0.393,
    },
    // Nashville.
    EqStyle {
        shelf_q: 0.464,
        shelf_spread: 1.05,
        shelf_gain: 1.264,
        broad: 0.376,
        proportional: 0.96,
        bell_gain: 0.992,
        bell_freq: 0.991,
        outer_broad: 0.491,
    },
];

/// The modules, by the id of their switch, in their default order.
pub const MODULES: [&str; 5] = ["filters", "gate", "comp", "eq", "drive"];

/// Gate gain, compressor reduction, input and output peaks, then the output's spectrum and
/// the input's (see `analyzer::BANDS`), drawn behind the EQ curve while the window is open.
pub const OUTPUT_SPECTRUM: usize = 4;
pub const INPUT_SPECTRUM: usize = 4 + crate::analyzer::BANDS;
const METER_COUNT: usize = 4 + 2 * crate::analyzer::BANDS;
const METER_NAMES: [&str; METER_COUNT] = {
    let mut names = [""; METER_COUNT];
    names[0] = "Gate";
    names[1] = "Reduction";
    names[2] = "Input";
    names[3] = "Output";
    names
};

/// The order the modules play in, from the `order` parameter: one of the 120 arrangements
/// (indices into [`MODULES`]).
pub fn module_order(code: f32) -> [usize; 5] {
    let mut code = (code.round().max(0.0) as usize).min(119);
    let mut left = [0, 1, 2, 3, 4];
    let mut order = [0; 5];
    for (i, slot) in order.iter_mut().enumerate() {
        let f = FACTORIALS[4 - i];
        let pick = code / f;
        *slot = left[pick];
        left.copy_within(pick + 1.., pick);
        code %= f;
    }
    order
}

/// The `order` parameter of an arrangement of the modules.
pub fn order_code(order: [usize; 5]) -> f32 {
    let mut code = 0;
    for i in 0..5 {
        let smaller = order[i + 1..].iter().filter(|&&m| m < order[i]).count();
        code += smaller * FACTORIALS[4 - i];
    }
    code as f32
}

const FACTORIALS: [usize; 5] = [1, 1, 2, 6, 24];

/// Indices into [`INFO`]'s parameters.
mod p {
    pub const FILTERS: usize = 0;
    pub const HPF: usize = 1;
    pub const LPF: usize = 2;
    pub const SLOPE: usize = 3;
    pub const GATE: usize = 4;
    pub const GATE_FIRST: usize = 5;
    pub const COMP: usize = 9;
    pub const COMP_FIRST: usize = 10;
    pub const EQ: usize = 17;
    pub const EQ_FIRST: usize = 18;
    pub const EQ_LAST: usize = 27;
    pub const ORDER: usize = 28;
    pub const DRIVE: usize = 29;
    pub const DRIVE_AMOUNT: usize = 30;
    pub const OUTPUT: usize = 31;
    pub const CHARACTER: usize = 32;
    pub const LOW_BELL: usize = 33;
    pub const HIGH_BELL: usize = 34;
    pub const AUTO_GAIN: usize = 35;
    pub const GATE_LOOKAHEAD: usize = 36;
    pub const GATE_LISTEN: usize = 39;
}
const COUNT: usize = 40;

/// The gate's lookahead when switched on: enough to catch a drum's first transient.
pub const GATE_LOOKAHEAD_MS: f32 = 2.0;

/// Butterworth sections: one for 12 dB/oct, two for 24.
const Q12: [f64; 1] = [std::f64::consts::FRAC_1_SQRT_2];
const Q24: [f64; 2] = [0.541_196_1, 1.306_563];

#[derive(Debug)]
pub struct Channel {
    values: [f32; COUNT],
    rate: f64,
    /// High pass then low pass sections, and their state per side.
    filters: Vec<Coefficients>,
    filter_state: [[Biquad; 4]; 2],
    bands: [Coefficients; 4],
    band_state: [[Biquad; 4]; 2],
    gate: crate::gate::Gate,
    comp: crate::compressor::Compressor,
    /// Gate gain and compressor reduction, for the meters.
    gate_db: f32,
    reduction: f32,
    /// Input and output peaks, held a little: whoever reads them a frame later still sees
    /// the loudest of the blocks between.
    levels: [Hold; 2],
    order: [usize; 5],
    /// Spectra of the output and of the input, computed only while the window shows them;
    /// none in the copies the editors draw the curve with (see `with_spectra`).
    spectra: Option<Box<[crate::analyzer::Analyzer; 2]>>,
    watched: bool,
    auto: AutoGain,
}

/// Keeps the strip's output as loud as its input: the mean power of each, followed slowly,
/// sets a gain that moves smoothly toward their ratio.
#[derive(Debug, Clone, Copy)]
struct AutoGain {
    input: f64,
    output: f64,
    gain: f32,
}

impl Default for AutoGain {
    fn default() -> Self {
        Self {
            input: 0.0,
            output: 0.0,
            gain: 1.0,
        }
    }
}

/// Below this mean power (-70 dBFS) a side is taken as silent: the gain stays as it was.
const SILENT_POWER: f64 = 1e-7;
/// The gain stays within 24 dB either way.
const AUTO_RANGE_DB: f32 = 24.0;

fn mean_power(left: &[f32], right: &[f32]) -> f64 {
    let sum: f64 = left
        .iter()
        .chain(right)
        .map(|&x| f64::from(x) * f64::from(x))
        .sum();
    sum / (left.len() + right.len()).max(1) as f64
}

impl Default for Channel {
    fn default() -> Self {
        let mut values = [0.0; COUNT];
        for (v, info) in values.iter_mut().zip(INFO.params) {
            *v = info.default;
        }
        let mut channel = Self {
            values,
            rate: 48_000.0,
            filters: Vec::with_capacity(4),
            filter_state: Default::default(),
            bands: [Coefficients::design(FilterKind::Peak, 1000.0, 1.0, 0.0, 48_000.0); 4],
            band_state: Default::default(),
            gate: Default::default(),
            comp: Default::default(),
            gate_db: 0.0,
            reduction: 0.0,
            levels: [Hold::new(48_000), Hold::new(48_000)],
            order: [0, 1, 2, 3, 4],
            spectra: None,
            watched: false,
            auto: AutoGain::default(),
        };
        channel.design();
        channel.forward_all();
        channel
    }
}

impl Channel {
    /// The channel strip as it plays, with the spectra its window shows.
    pub fn with_spectra() -> Self {
        Self {
            spectra: Some(Box::default()),
            ..Self::default()
        }
    }

    fn on(&self, index: usize) -> bool {
        self.values[index] >= 0.5
    }

    fn design(&mut self) {
        let v = &self.values;
        let rate = self.rate;
        let nyquist = rate * 0.45;
        let qs: &[f64] = if v[p::SLOPE] >= 0.5 { &Q24 } else { &Q12 };
        self.filters.clear();
        for &q in qs {
            self.filters.push(Coefficients::design(
                FilterKind::HighPass,
                f64::from(v[p::HPF]).min(nyquist),
                q,
                0.0,
                rate,
            ));
        }
        for &q in qs {
            self.filters.push(Coefficients::design(
                FilterKind::LowPass,
                f64::from(v[p::LPF]).min(nyquist),
                q,
                0.0,
                rate,
            ));
        }
        // Each console's EQ: how its shelves and bells are drawn (see `EqStyle`).
        let style =
            &EQ_STYLES[(v[p::CHARACTER].round().max(0.0) as usize).min(EQ_STYLES.len() - 1)];
        let outer = |kind, bell_on: bool, freq: f32, gain: f32| {
            if bell_on {
                style.outer_bell(freq, gain, rate)
            } else {
                style.shelf(kind, freq, gain, rate)
            }
        };
        self.bands = [
            outer(FilterKind::LowShelf, v[p::LOW_BELL] >= 0.5, v[18], v[19]),
            style.bell(v[20], v[21], v[22], rate),
            style.bell(v[23], v[24], v[25], rate),
            outer(FilterKind::HighShelf, v[p::HIGH_BELL] >= 0.5, v[26], v[27]),
        ];
    }

    /// Hands the gate's and the compressor's settings to them.
    fn forward_all(&mut self) {
        for i in (p::GATE_FIRST..p::COMP).chain(p::GATE_LOOKAHEAD..=p::GATE_LISTEN) {
            self.forward(i);
        }
        for i in p::COMP_FIRST..p::EQ {
            self.forward(i);
        }
        // Fixed: a short hold for the gate; fixed release (not automatic) and a soft knee.
        self.gate.set_param(3, 30.0);
        self.comp.set_param(5, 0.0);
        self.comp.set_param(6, 6.0);
    }

    /// Brings the output back to the input's loudness when `input` (its mean power) is given;
    /// switched off, the gain glides back to unity.
    fn auto_gain(&mut self, left: &mut [f32], right: &mut [f32], input: Option<f64>) {
        let frames = left.len();
        if frames == 0 {
            return;
        }
        let auto = &mut self.auto;
        let target = match input {
            Some(input) => {
                // Powers followed over about 400 ms.
                let a = 1.0 - (-(frames as f64) / (self.rate * 0.4)).exp();
                auto.input += a * (input - auto.input);
                auto.output += a * (mean_power(left, right) - auto.output);
                if auto.input > SILENT_POWER && auto.output > SILENT_POWER {
                    let db = (10.0 * (auto.input / auto.output).log10()) as f32;
                    db_to_gain(db.clamp(-AUTO_RANGE_DB, AUTO_RANGE_DB))
                } else {
                    auto.gain
                }
            }
            None => {
                auto.input = 0.0;
                auto.output = 0.0;
                1.0
            }
        };
        if auto.gain == 1.0 && target == 1.0 {
            return;
        }
        // Toward the target in about 50 ms, ramped across the block.
        let k = 1.0 - (-(frames as f64) / (self.rate * 0.05)).exp() as f32;
        let end = auto.gain + (target - auto.gain) * k;
        let end = if (end - 1.0).abs() < 1e-4 && target == 1.0 {
            1.0
        } else {
            end
        };
        let step = (end - auto.gain) / frames as f32;
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let g = auto.gain + step * (i + 1) as f32;
            *l *= g;
            *r *= g;
        }
        auto.gain = end;
    }

    fn forward(&mut self, index: usize) {
        let value = self.values[index];
        match index {
            5 => self.gate.set_param(0, value),
            6 => self.gate.set_param(1, value),
            7 => self.gate.set_param(2, value),
            8 => self.gate.set_param(4, value),
            36 => self
                .gate
                .set_param(6, if value >= 0.5 { GATE_LOOKAHEAD_MS } else { 0.0 }),
            37 => self.gate.set_param(7, value),
            38 => self.gate.set_param(8, value),
            39 => self.gate.set_param(9, value),
            10 => self.comp.set_param(0, value),
            11 => self.comp.set_param(1, value),
            12 => self.comp.set_param(2, value),
            13 => self.comp.set_param(3, value),
            14 => self.comp.set_param(4, value),
            15 => self.comp.set_param(7, value),
            16 => self.comp.set_param(10, value),
            _ => {}
        }
    }

    fn filters(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (side, buffer) in [left, right].into_iter().enumerate() {
            let state = &mut self.filter_state[side];
            for x in buffer.iter_mut() {
                let mut y = f64::from(*x);
                for (c, s) in self.filters.iter().zip(state.iter_mut()) {
                    y = s.process(c, y);
                }
                *x = y as f32;
            }
        }
    }

    fn eq(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (side, buffer) in [left, right].into_iter().enumerate() {
            let state = &mut self.band_state[side];
            for x in buffer.iter_mut() {
                let mut y = f64::from(*x);
                for (c, s) in self.bands.iter().zip(state.iter_mut()) {
                    y = s.process(c, y);
                }
                *x = y as f32;
            }
        }
    }

    fn compress(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.comp.process(left, right);
        let mut out = [0.0; 3];
        self.comp.meters(&mut out);
        self.reduction = out[0];
    }

    /// A saturation in the console's character (gentle without one): unchanged for small
    /// signals, rounder peaks, its harmonics, at about the same loudness.
    fn drive(&mut self, left: &mut [f32], right: &mut [f32]) {
        // A -12 dBFS signal keeps its level; louder ones round off, softer ones barely rise.
        const REFERENCE: f32 = 0.25;
        let amount = self.values[p::DRIVE_AMOUNT].clamp(0.0, 100.0) / 100.0;
        let (push, even) =
            crate::console::strip_character(self.values[p::CHARACTER].round() as usize)
                .unwrap_or((1.0, 0.05));
        let g = 1.0 + amount * 2.0 * push;
        let bias = even * amount;
        let offset = (g * bias).tanh();
        let k = REFERENCE * g / ((g * (REFERENCE + bias)).tanh() - offset);
        for x in left.iter_mut().chain(right.iter_mut()) {
            *x = ((g * (*x + bias)).tanh() - offset) / g * k;
        }
    }

    pub fn eq_response_db(&self, freq: f64) -> f64 {
        let mut db = 0.0;
        if self.on(p::EQ) {
            db += self
                .bands
                .iter()
                .map(|c| c.magnitude_db(freq, self.rate))
                .sum::<f64>();
        }
        if self.on(p::FILTERS) {
            db += self
                .filters
                .iter()
                .map(|c| c.magnitude_db(freq, self.rate))
                .sum::<f64>();
        }
        db
    }
}

/// Pushes the louder side of each frame into `hold`.
fn hold_peaks(hold: &mut Hold, left: &[f32], right: &[f32]) {
    for (l, r) in left.iter().zip(right) {
        hold.push(l.abs().max(r.abs()));
    }
}

impl Effect for Channel {
    fn prepare(&mut self, sample_rate: u32, max_frames: usize) {
        self.rate = f64::from(sample_rate);
        self.levels = [Hold::new(sample_rate), Hold::new(sample_rate)];
        for spectrum in self.spectra.iter_mut().flat_map(|s| s.iter_mut()) {
            spectrum.prepare(sample_rate, max_frames);
        }
        self.gate.prepare(sample_rate, max_frames);
        self.comp.prepare(sample_rate, max_frames);
        self.forward_all();
        self.design();
        self.reset();
    }

    fn set_param(&mut self, index: usize, value: f32) {
        let Some(v) = self.values.get_mut(index) else {
            return;
        };
        if *v == value {
            return;
        }
        *v = value;
        match index {
            p::HPF | p::LPF | p::SLOPE | p::CHARACTER | p::LOW_BELL | p::HIGH_BELL => self.design(),
            i if (p::EQ_FIRST..=p::EQ_LAST).contains(&i) => self.design(),
            p::ORDER => self.order = module_order(value),
            _ => self.forward(index),
        }
    }

    fn set_watched(&mut self, watched: bool) {
        if self.watched && !watched {
            for spectrum in self.spectra.iter_mut().flat_map(|s| s.iter_mut()) {
                spectrum.reset();
            }
        }
        self.watched = watched;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        hold_peaks(&mut self.levels[0], left, right);
        let auto = self.on(p::AUTO_GAIN);
        let input = if auto { mean_power(left, right) } else { 0.0 };
        if self.watched
            && let Some(spectra) = &mut self.spectra
        {
            // The analyzer reads its input and leaves it untouched.
            spectra[1].process(left, right);
        }
        self.gate_db = 0.0;
        if !self.on(p::COMP) {
            self.reduction = 0.0;
        }
        for module in self.order {
            match module {
                0 if self.on(p::FILTERS) => self.filters(left, right),
                1 if self.on(p::GATE) => {
                    self.gate.process(left, right);
                    let mut out = [0.0; 2];
                    self.gate.meters(&mut out);
                    self.gate_db = out[0];
                }
                2 if self.on(p::COMP) => self.compress(left, right),
                3 if self.on(p::EQ) => self.eq(left, right),
                4 if self.on(p::DRIVE) => self.drive(left, right),
                _ => {}
            }
        }
        self.auto_gain(left, right, auto.then_some(input));
        let output = self.values[p::OUTPUT];
        if output != 0.0 {
            let g = db_to_gain(output);
            for x in left.iter_mut().chain(right.iter_mut()) {
                *x *= g;
            }
        }
        hold_peaks(&mut self.levels[1], left, right);
        if self.watched
            && let Some(spectra) = &mut self.spectra
        {
            spectra[0].process(left, right);
        }
    }

    fn reset(&mut self) {
        for side in &mut self.filter_state {
            side.iter_mut().for_each(Biquad::reset);
        }
        for side in &mut self.band_state {
            side.iter_mut().for_each(Biquad::reset);
        }
        self.gate.reset();
        self.comp.reset();
        self.levels.iter_mut().for_each(Hold::reset);
        self.auto = AutoGain::default();
    }

    fn latency(&self) -> u32 {
        // A module off is not processed: it adds nothing.
        let comp = if self.on(p::COMP) {
            self.comp.latency()
        } else {
            0
        };
        let gate = if self.on(p::GATE) {
            self.gate.latency()
        } else {
            0
        };
        comp + gate
    }

    fn meters(&self, out: &mut [f32]) {
        for (o, v) in out.iter_mut().zip([
            self.gate_db,
            self.reduction,
            gain_to_db(self.levels[0].value()),
            gain_to_db(self.levels[1].value()),
        ]) {
            *o = v;
        }
        if let Some(spectra) = &self.spectra {
            if let Some(out) = out.get_mut(OUTPUT_SPECTRUM..INPUT_SPECTRUM) {
                spectra[0].meters(out);
            }
            if let Some(out) = out.get_mut(INPUT_SPECTRUM..) {
                spectra[1].meters(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gate_lookahead_latency_is_declared() {
        let index = |id: &str| INFO.params.iter().position(|p| p.id == id).unwrap();
        let mut values: Vec<f32> = INFO.params.iter().map(|p| p.default).collect();
        let mut channel = Channel::default();
        channel.prepare(48_000, 256);
        for (id, value) in [("gate", 1.0), ("gate_lookahead", 1.0)] {
            values[index(id)] = value;
            channel.set_param(index(id), value);
        }
        assert_eq!(channel.latency(), 96);
        assert_eq!(
            crate::declared_latency("channel", &values, 48_000),
            Some(96)
        );

        values[index("gate")] = 0.0;
        channel.set_param(index("gate"), 0.0);
        assert_eq!(channel.latency(), 0, "a gate off adds nothing");
        assert_eq!(crate::declared_latency("channel", &values, 48_000), Some(0));
    }

    #[test]
    fn the_spectra_are_measured_while_the_window_is_open() {
        let loudest_near = |watched: bool| {
            let mut c = Channel::with_spectra();
            c.prepare(48_000, 256);
            c.set_watched(watched);
            for block in 0..80 {
                let mut l: Vec<f32> = (0..256)
                    .map(|i| {
                        0.5 * ((block * 256 + i) as f32 * std::f32::consts::TAU * 1000.0 / 48_000.0)
                            .sin()
                    })
                    .collect();
                let mut r = l.clone();
                c.process(&mut l, &mut r);
            }
            let mut meters = vec![-120.0; INFO.meters.len()];
            c.meters(&mut meters);
            let at = |start: usize| {
                (0..crate::analyzer::BANDS)
                    .filter(|&b| (crate::analyzer::band_frequency(b) - 1000.0).abs() < 100.0)
                    .map(|b| meters[start + b])
                    .fold(-120.0f32, f32::max)
            };
            (at(OUTPUT_SPECTRUM), at(INPUT_SPECTRUM))
        };
        let (output, input) = loudest_near(true);
        assert!(output > -20.0 && input > -20.0, "{output} {input}");
        // Closed, nothing is computed.
        assert_eq!(loudest_near(false), (-120.0, -120.0));
    }

    fn index(id: &str) -> usize {
        INFO.params.iter().position(|p| p.id == id).unwrap()
    }

    fn sine(freq: f32, amplitude: f32) -> Vec<f32> {
        (0..48_000)
            .map(|i| amplitude * (i as f32 * freq * std::f32::consts::TAU / 48_000.0).sin())
            .collect()
    }

    fn run(channel: &mut Channel, freq: f32, amplitude: f32) -> f32 {
        let mut left = sine(freq, amplitude);
        let mut right = left.clone();
        for (l, r) in left.chunks_mut(256).zip(right.chunks_mut(256)) {
            channel.process(l, r);
        }
        left[24_000..].iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn the_indices_match_the_table_and_off_is_transparent() {
        assert_eq!(INFO.params.len(), COUNT);
        for (name, i) in [
            ("filters", p::FILTERS),
            ("hpf", p::HPF),
            ("lpf", p::LPF),
            ("slope", p::SLOPE),
            ("gate", p::GATE),
            ("gate_threshold", p::GATE_FIRST),
            ("comp", p::COMP),
            ("comp_type", p::COMP_FIRST),
            ("eq", p::EQ),
            ("low_freq", p::EQ_FIRST),
            ("high_gain", p::EQ_LAST),
            ("order", p::ORDER),
            ("drive", p::DRIVE),
            ("drive_amount", p::DRIVE_AMOUNT),
            ("output", p::OUTPUT),
            ("character", p::CHARACTER),
            ("low_bell", p::LOW_BELL),
            ("high_bell", p::HIGH_BELL),
            ("auto_gain", p::AUTO_GAIN),
        ] {
            assert_eq!(index(name), i, "{name}");
        }
        let mut channel = Channel::default();
        channel.prepare(48_000, 256);
        let mut left = sine(440.0, 0.5);
        let mut right = left.clone();
        let original = left.clone();
        channel.process(&mut left, &mut right);
        assert_eq!(left, original, "untouched while every module is off");
    }

    #[test]
    fn auto_gain_brings_the_output_back_to_the_input_level() {
        let mut channel = Channel::default();
        channel.prepare(48_000, 480);
        // The low shelf, at its highest, lifts a 100 Hz tone (a period per block) by 12 dB.
        for (i, v) in [
            (p::EQ, 1.0),
            (p::EQ_FIRST, 400.0),
            (p::EQ_FIRST + 1, 12.0),
            (p::AUTO_GAIN, 1.0),
        ] {
            channel.set_param(i, v);
        }
        let tone = sine(100.0, 0.1);
        let level = |s: &[f32]| (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
        let mut last = 0.0;
        for _ in 0..400 {
            let (mut left, mut right) = (tone[..480].to_vec(), tone[..480].to_vec());
            channel.process(&mut left, &mut right);
            last = level(&left);
        }
        let ratio = gain_to_db(last / level(&tone[..480]));
        assert!(ratio.abs() < 1.0, "{ratio} dB away from the input");
        // Switched off, the boost comes back without a jump.
        channel.set_param(p::AUTO_GAIN, 0.0);
        let mut previous = last;
        for _ in 0..40 {
            let (mut left, mut right) = (tone[..480].to_vec(), tone[..480].to_vec());
            channel.process(&mut left, &mut right);
            let now = level(&left);
            assert!(now < previous * 1.5, "{previous} then {now}");
            previous = now;
        }
        let back = gain_to_db(previous / level(&tone[..480]));
        assert!(back > 10.0, "the boost comes back to {back} dB only");
    }

    #[test]
    fn the_outer_bands_turn_to_bells() {
        // A shelf lifts everything under it; a bell only around its frequency.
        let mut shelf = Channel::default();
        shelf.prepare(48_000, 256);
        for (i, v) in [(p::EQ, 1.0), (p::EQ_FIRST, 100.0), (p::EQ_FIRST + 1, 9.0)] {
            shelf.set_param(i, v);
        }
        let mut bell = Channel::default();
        bell.prepare(48_000, 256);
        for (i, v) in [
            (p::EQ, 1.0),
            (p::EQ_FIRST, 100.0),
            (p::EQ_FIRST + 1, 9.0),
            (p::LOW_BELL, 1.0),
        ] {
            bell.set_param(i, v);
        }
        assert!(shelf.eq_response_db(20.0) > 8.0);
        assert!(bell.eq_response_db(20.0) < 3.0);
        assert!(bell.eq_response_db(100.0) > 8.0);
    }

    #[test]
    fn every_order_has_its_own_code() {
        for code in 0..120 {
            let order = module_order(code as f32);
            let mut sorted = order;
            sorted.sort_unstable();
            assert_eq!(sorted, [0, 1, 2, 3, 4]);
            assert_eq!(order_code(order), code as f32);
        }
        assert_eq!(module_order(0.0), [0, 1, 2, 3, 4]);
        // The drive first: the compressor then hears the saturated signal.
        let mut channel = Channel::default();
        channel.prepare(48_000, 256);
        channel.set_param(p::ORDER, order_code([4, 0, 1, 2, 3]));
        assert_eq!(channel.order, [4, 0, 1, 2, 3]);
    }

    #[test]
    fn modules_filter_shape_and_compress() {
        let mut channel = Channel::default();
        channel.prepare(48_000, 256);
        channel.set_param(p::FILTERS, 1.0);
        channel.set_param(p::HPF, 200.0);
        channel.set_param(p::SLOPE, 1.0);
        assert!(
            run(&mut channel, 40.0, 0.5) < 0.01,
            "the high pass cuts the lows"
        );
        assert!(
            run(&mut channel, 2_000.0, 0.5) > 0.45,
            "and lets the rest through"
        );
        let mut eq = Channel::default();
        eq.prepare(48_000, 256);
        eq.set_param(p::EQ, 1.0);
        eq.set_param(index("hmf_gain"), 6.0);
        let boosted = run(&mut eq, 2_500.0, 0.25);
        assert!((gain_to_db(boosted / 0.25) - 6.0).abs() < 0.5, "{boosted}");
        assert!((eq.eq_response_db(2_500.0) - 6.0).abs() < 0.2);
        let mut comp = Channel::default();
        comp.prepare(48_000, 256);
        comp.set_param(p::COMP, 1.0);
        comp.set_param(index("comp_threshold"), -30.0);
        comp.set_param(index("comp_ratio"), 8.0);
        let squeezed = run(&mut comp, 200.0, 0.9);
        assert!(squeezed < 0.6, "{squeezed}");
        let mut meters = [0.0; 4];
        comp.meters(&mut meters);
        assert!(meters[1].abs() > 3.0, "the reduction shows: {}", meters[1]);
    }

    #[test]
    fn a_console_character_shapes_the_eq() {
        let mut soft = Channel::default();
        soft.prepare(48_000, 256);
        soft.set_param(p::EQ, 1.0);
        soft.set_param(index("lmf_gain"), 12.0);
        let mut discrete = Channel::default();
        discrete.prepare(48_000, 256);
        discrete.set_param(p::EQ, 1.0);
        discrete.set_param(index("lmf_gain"), 12.0);
        discrete.set_param(p::CHARACTER, 3.0);
        // Nearly the same peak, the broader bell the console has at the default Q: more boost
        // an octave away.
        assert!((soft.eq_response_db(400.0) - discrete.eq_response_db(400.0)).abs() < 0.8);
        assert!(discrete.eq_response_db(800.0) > soft.eq_response_db(800.0) + 1.0);
    }

    #[test]
    fn the_drive_keeps_small_signals_and_rounds_the_peaks() {
        let mut channel = Channel::default();
        channel.prepare(48_000, 256);
        channel.set_param(p::DRIVE, 1.0);
        channel.set_param(p::DRIVE_AMOUNT, 60.0);
        let small = run(&mut channel, 1_000.0, 0.01);
        assert!(
            (gain_to_db(small / 0.01)).abs() < 3.0,
            "about the same level: {small}"
        );
        let loud = run(&mut channel, 1_000.0, 1.0);
        assert!(loud < 1.0, "peaks rounded: {loud}");
    }
}
