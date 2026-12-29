//! AudioStrada built-in audio effects. Kernels are plain stereo processors, free of engine types,
//! described by static tables so that hosts can build generic editors.

pub use audiostrada_midi::MidiEvent;

pub mod amp;
pub mod analog;
pub mod analysis;
pub mod analyzer;
pub mod biquad;
pub mod cell;
pub mod chain;
pub mod channel;
pub mod chorus;
pub mod compressor;
pub mod console;
pub mod convolver;
mod correct;
pub mod deesser;
pub mod delay;
pub mod doubler;
pub mod drive;
pub mod drums;
pub mod eq;
mod era;
pub mod filter;
pub mod flanger;
pub mod gate;
mod hall;
pub mod hardware;
pub mod imager;
pub mod keys;
pub mod limiter;
mod line;
pub mod loudness;
pub mod maximizer;
pub mod measure;
pub mod measure_dynamics;
pub mod modulator;
pub mod multiband;
mod nam;
pub mod phaser;
pub mod pitch;
pub mod pitch_correct;
mod plate;
pub mod prepare;
pub mod report;
pub mod resample;
pub mod retouch;
pub mod reverb;
pub mod rig;
pub mod rotary;
mod shift;
mod spring;
pub mod stomp;
pub mod stretch;
pub mod synth;
pub mod tape;
pub mod tempo;
pub mod transient;
pub mod trigger;
pub mod tuner;
mod utility;
mod vintage;
pub mod vintage_eq;
pub mod wavetable;

/// A parameter of an effect, as shown in the editor and stored in projects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamInfo {
    /// Stable identifier used in project files.
    pub id: &'static str,
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
    /// On/off switch (0 or 1).
    pub toggle: bool,
    /// Names of the whole values from `min`, for a parameter that picks one of a list.
    pub choices: &'static [&'static str],
    /// Read as a whole number (a band, a mask, octaves): it changes at once, never gliding
    /// through the values between.
    pub whole: bool,
}

impl ParamInfo {
    pub(crate) const fn whole(self) -> Self {
        Self {
            whole: true,
            ..self
        }
    }

    /// Changes in steps rather than continuously.
    pub fn stepped(&self) -> bool {
        self.toggle || self.whole || !self.choices.is_empty()
    }
}

#[derive(Debug)]
pub struct EffectInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub params: &'static [ParamInfo],
    /// Values the effect reports for display (gain reduction, spectrum bands...).
    pub meters: &'static [&'static str],
    /// Makes sound from MIDI notes rather than processing its input.
    pub instrument: bool,
    /// Files the effect can load (amp model, impulse response).
    pub files: &'static [FileSlot],
    /// Family shown in the effect browser.
    pub category: &'static str,
    /// One sentence for the effect browser.
    pub description: &'static str,
}

/// Families of the effect browser, in display order.
pub const CATEGORIES: &[&str] = &[
    "Chains",
    "Dynamics",
    "EQ & Filter",
    "Space",
    "Modulation",
    "Color",
    "Stereo",
    "Amp & Cab",
    "Utility",
    "Instrument",
];

#[derive(Debug)]
pub struct FileSlot {
    /// Stable identifier used in project files.
    pub id: &'static str,
    pub name: &'static str,
    pub kind: FileKind,
    pub extensions: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// Handed over as raw bytes.
    Data,
    /// Decoded by the host.
    Audio,
    /// A folder (or a single file) whose files with the slot's extensions are handed over
    /// together, as the captures of an amp at several settings.
    Pack,
}

#[derive(Debug)]
pub enum FileData {
    Data(Vec<u8>),
    Audio { channels: Vec<Vec<f32>>, rate: u32 },
    Pack(Vec<Vec<u8>>),
}

/// A stereo effect. `process` runs on the audio thread: no allocation, no locks.
pub trait Effect: Send {
    fn prepare(&mut self, sample_rate: u32, max_frames: usize);
    /// Sets the parameter at `index` in the effect's [`EffectInfo::params`].
    fn set_param(&mut self, index: usize, value: f32);
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
    /// Clears internal state (tails) after a transport jump.
    fn reset(&mut self) {}
    /// Delay added to the signal, in samples.
    fn latency(&self) -> u32 {
        0
    }
    /// Writes the values named in [`EffectInfo::meters`].
    fn meters(&self, _out: &mut [f32]) {}
    /// Whether the effect's window is open: what only it shows (a spectrum) can be left
    /// uncomputed otherwise. Called before each block.
    fn set_watched(&mut self, _watched: bool) {}
    /// A MIDI message, applied before processing the frames that follow it.
    fn midi(&mut self, _event: &MidiEvent) {}
    /// Project tempo at the current block, for effects synced to it.
    fn set_tempo(&mut self, _bpm: f64) {}
    /// Processes with a sidechain key driving the detection (see [`supports_sidechain`]).
    fn process_keyed(&mut self, left: &mut [f32], right: &mut [f32], _key: (&[f32], &[f32])) {
        self.process(left, right);
    }
    /// Loads a file into one of [`EffectInfo::files`], before `prepare`; returns a short
    /// description of what was loaded.
    fn load(&mut self, _slot: &str, _file: FileData) -> Result<String, String> {
        Err("this effect loads no files".into())
    }
    /// Audio the effect keeps that the interface may read and save, after `prepare`.
    fn recording(&self) -> Option<std::sync::Arc<Recording>> {
        None
    }
}

/// A ring of mono audio written by the audio thread and read by the interface without locks.
#[derive(Debug)]
pub struct Recording {
    samples: Box<[std::sync::atomic::AtomicU32]>,
    write: std::sync::atomic::AtomicUsize,
    rate: u32,
}

impl Recording {
    pub fn new(len: usize, rate: u32) -> Self {
        Self {
            samples: (0..len).map(|_| Default::default()).collect(),
            write: Default::default(),
            rate,
        }
    }

    /// Writes `x` at `at`, which becomes the newest sample.
    #[inline]
    pub fn store(&self, at: usize, x: f32) {
        use std::sync::atomic::Ordering::Relaxed;
        if let Some(s) = self.samples.get(at) {
            s.store(x.to_bits(), Relaxed);
            self.write.store((at + 1) % self.samples.len(), Relaxed);
        }
    }

    /// The samples from the oldest to the newest, the silence before the first sound left
    /// out, and their rate.
    pub fn read(&self) -> (Vec<f32>, u32) {
        use std::sync::atomic::Ordering::Relaxed;
        let len = self.samples.len();
        let write = self.write.load(Relaxed);
        let samples: Vec<f32> = (0..len)
            .map(|i| f32::from_bits(self.samples[(write + i) % len].load(Relaxed)))
            .skip_while(|x| x.abs() < 1e-5)
            .collect();
        (samples, self.rate)
    }
}

/// Builds a [`ParamInfo`] (shorthand for the effect tables).
pub(crate) const fn param(
    id: &'static str,
    name: &'static str,
    min: f32,
    max: f32,
    default: f32,
    unit: &'static str,
) -> ParamInfo {
    ParamInfo {
        id,
        name,
        min,
        max,
        default,
        unit,
        toggle: false,
        choices: &[],
        whole: false,
    }
}

/// A parameter picking one of `choices` (0, 1, 2...).
pub(crate) const fn choice(
    id: &'static str,
    name: &'static str,
    choices: &'static [&'static str],
    default: f32,
) -> ParamInfo {
    ParamInfo {
        id,
        name,
        min: 0.0,
        max: (choices.len() - 1) as f32,
        default,
        unit: "",
        toggle: false,
        choices,
        whole: false,
    }
}

/// A switch parameter (0 or 1).
pub(crate) const fn switch(id: &'static str, name: &'static str, default: f32) -> ParamInfo {
    ParamInfo {
        id,
        name,
        min: 0.0,
        max: 1.0,
        default,
        unit: "",
        toggle: true,
        choices: &[],
        whole: false,
    }
}

/// One-pole smoothing coefficient reaching ~63% in `ms` milliseconds.
#[inline]
pub(crate) fn time_coefficient(ms: f32, rate: f32) -> f32 {
    if ms <= 0.0 {
        0.0
    } else {
        (-1.0 / (ms * 0.001 * rate)).exp()
    }
}

/// One-pole low-pass coefficient (`y += c * (x - y)`) for a cutoff, kept below Nyquist.
#[inline]
pub(crate) fn lowpass_coefficient(hz: f32, rate: f32) -> f32 {
    1.0 - pole(hz.min(rate * 0.45), rate)
}

/// Pole of a one-pole filter at `hz` (`y = x + p * (y - x)`; a high-pass uses it on the input).
#[inline]
pub(crate) fn pole(hz: f32, rate: f32) -> f32 {
    (-std::f32::consts::TAU * hz / rate).exp()
}

/// Peak of frame `i` of the sidechain `key` when given, else of `l` and `r`.
#[inline]
pub(crate) fn key_peak(key: Option<(&[f32], &[f32])>, i: usize, l: f32, r: f32) -> f32 {
    match key {
        Some((kl, kr)) => kl
            .get(i)
            .map_or(0.0, |v| v.abs())
            .max(kr.get(i).map_or(0.0, |v| v.abs())),
        None => l.abs().max(r.abs()),
    }
}

/// The loudest of the last samples, over a window: a detector that holds a cycle's peak, so
/// that what it drives (a compressor's gain) is steady through the cycle instead of chasing
/// each sample from zero crossing to crest. Never allocates once made.
#[derive(Clone, Debug)]
pub(crate) struct PeakHold {
    /// Candidates for the maximum, by age: each louder than every later one.
    queue: std::collections::VecDeque<(u64, f32)>,
    window: u64,
    now: u64,
}

impl PeakHold {
    pub(crate) fn new(window: usize) -> Self {
        let window = window.max(1);
        Self {
            queue: std::collections::VecDeque::with_capacity(window + 1),
            window: window as u64,
            now: 0,
        }
    }

    /// Pushes a level; returns the loudest of the window.
    #[inline]
    pub(crate) fn push(&mut self, x: f32) -> f32 {
        while self.queue.back().is_some_and(|&(_, v)| v <= x) {
            self.queue.pop_back();
        }
        while self
            .queue
            .front()
            .is_some_and(|&(t, _)| t + self.window <= self.now)
        {
            self.queue.pop_front();
        }
        self.queue.push_back((self.now, x));
        self.now += 1;
        self.queue.front().map_or(x, |&(_, v)| v)
    }

    pub(crate) fn clear(&mut self) {
        self.queue.clear();
        self.now = 0;
    }
}

/// How long a compressor's detector holds a peak: half a cycle of 50 Hz, the lowest note it
/// has to stay steady on.
pub(crate) const DETECTOR_HOLD_MS: f32 = 10.0;

/// Converts a linear gain to decibels (floored at -200 dB).
#[inline]
pub fn gain_to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-10).log10()
}

/// The built-in effects other than the chains, which are made of them.
const BASE: &[&EffectInfo] = &[
    &synth::INFO,
    &drums::INFO,
    &keys::tines::INFO,
    &keys::reed::INFO,
    &keys::ep80::INFO,
    &keys::tonewheel::INFO,
    &keys::fmkeys::INFO,
    &keys::mallets::INFO,
    &keys::bass808::INFO,
    &keys::grain::INFO,
    &channel::INFO,
    &eq::INFO,
    &vintage_eq::INFO,
    &filter::INFO,
    &compressor::INFO,
    &gate::INFO,
    &transient::INFO,
    &deesser::INFO,
    &limiter::INFO,
    &maximizer::INFO,
    &multiband::INFO,
    &reverb::INFO,
    &delay::INFO,
    &imager::INFO,
    &utility::INFO,
    &analyzer::INFO,
    &rig::INFO,
    &tuner::INFO,
    &pitch_correct::INFO,
    &drive::INFO,
    &tape::INFO,
    &chorus::INFO,
    &flanger::INFO,
    &phaser::INFO,
    &rotary::INFO,
    &modulator::INFO,
    &pitch::INFO,
    &doubler::INFO,
    &trigger::INFO,
    &hardware::INFO,
];

/// Every built-in effect, in browser order: the chains' parameter tables are built at start.
pub static EFFECTS: std::sync::LazyLock<Vec<&'static EffectInfo>> =
    std::sync::LazyLock::new(|| {
        let mut all = vec![&*chain::MASTER, &*chain::VOCALS];
        all.extend_from_slice(BASE);
        all
    });

/// A built-in effect that is not a chain.
pub(crate) fn base_info(id: &str) -> Option<&'static EffectInfo> {
    BASE.iter().copied().find(|e| e.id == id)
}

/// The delay an effect adds with these parameter values (in its order), when its settings
/// change it; `None` when it never changes.
pub fn declared_latency(id: &str, values: &[f32], rate: u32) -> Option<u32> {
    match id {
        "compressor" => Some(compressor::latency_of(values, rate as f32)),
        "gate" => Some(gate::latency_of(values, rate as f32)),
        "deesser" => Some(deesser::latency_of(values, rate as f32)),
        "limiter" => Some(limiter::latency_of(values, rate as f32)),
        "flanger" => Some(flanger::latency_of(values, rate as f32)),
        "pitch" => Some(pitch::latency_of(values, rate as f32)),
        hardware::ID => Some(hardware::latency_of(values, rate as f32)),
        // Chains add up their stages, some of them left out in a take: made to be asked.
        "mastering" | "vocals" => {
            type Known = Vec<(String, u32, Vec<u32>, u32)>;
            // Asked at every sync of the engine: the last answers are kept.
            static KNOWN: std::sync::Mutex<Known> = std::sync::Mutex::new(Vec::new());
            let bits: Vec<u32> = values.iter().map(|v| v.to_bits()).collect();
            let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(k) = known
                .iter()
                .find(|k| k.0 == id && k.1 == rate && k.2 == bits)
            {
                return Some(k.3);
            }
            let mut chain = create(id)?;
            for (i, &v) in values.iter().enumerate() {
                chain.set_param(i, v);
            }
            chain.prepare(rate, 64);
            let latency = chain.latency();
            if known.len() >= 16 {
                known.remove(0);
            }
            known.push((id.to_owned(), rate, bits, latency));
            Some(latency)
        }
        "channel" => {
            let index = |id: &str| channel::INFO.params.iter().position(|p| p.id == id);
            let value = |id: &str| {
                index(id)
                    .and_then(|i| values.get(i))
                    .copied()
                    .unwrap_or(0.0)
            };
            let colored =
                value("comp") >= 0.5 && value("comp_type").round() as usize != compressor::CLEAN;
            let comp = if colored {
                compressor::COLOR_LATENCY
            } else {
                0
            };
            let lookahead = value("gate") >= 0.5 && value("gate_lookahead") >= 0.5;
            let gate = if lookahead {
                (channel::GATE_LOOKAHEAD_MS * 0.001 * rate as f32).round() as u32
            } else {
                0
            };
            Some(comp + gate)
        }
        _ => None,
    }
}

/// Effects whose detection can listen to another track.
pub fn supports_sidechain(id: &str) -> bool {
    matches!(id, "compressor" | "gate" | "grain")
}

pub fn info(id: &str) -> Option<&'static EffectInfo> {
    EFFECTS.iter().copied().find(|e| e.id == id)
}

pub fn create(id: &str) -> Option<Box<dyn Effect>> {
    match id {
        "mastering" => Some(Box::new(chain::Chain::master())),
        "vocals" => Some(Box::new(chain::Chain::vocals())),
        "utility" => Some(Box::new(utility::Utility::default())),
        hardware::ID => Some(Box::new(hardware::Hardware::default())),
        "imager" => Some(Box::new(imager::Imager::default())),
        "channel" => Some(Box::new(channel::Channel::with_spectra())),
        "eq" => Some(Box::new(eq::Equalizer::default())),
        "vintage_eq" => Some(Box::new(vintage_eq::VintageEq::default())),
        "filter" => Some(Box::new(filter::Filter::default())),
        "compressor" => Some(Box::new(compressor::Compressor::default())),
        "gate" => Some(Box::new(gate::Gate::default())),
        "transient" => Some(Box::new(transient::Transient::default())),
        "deesser" => Some(Box::new(deesser::DeEsser::default())),
        "limiter" => Some(Box::new(limiter::Limiter::default())),
        "maximizer" => Some(Box::new(maximizer::Maximizer::default())),
        "mb_comp" => Some(Box::new(multiband::MultibandComp::default())),
        "reverb" => Some(Box::new(reverb::Reverb::default())),
        "delay" => Some(Box::new(delay::Delay::default())),
        "analyzer" => Some(Box::new(analyzer::Analyzer::default())),
        "drums" => Some(Box::new(drums::Drums::default())),
        "synth" => Some(Box::new(synth::Synth::default())),
        "tines" => Some(Box::new(keys::tines::Tines::default())),
        "reed" => Some(Box::new(keys::reed::Reed::default())),
        "ep80" => Some(Box::new(keys::ep80::Ep80::default())),
        "tonewheel" => Some(Box::new(keys::tonewheel::Tonewheel::default())),
        "fmkeys" => Some(Box::new(keys::fmkeys::FmKeys::default())),
        "mallets" => Some(Box::new(keys::mallets::Mallets::default())),
        "bass808" => Some(Box::new(keys::bass808::Bass808::default())),
        "grain" => Some(Box::new(keys::grain::GrainSynth::default())),
        "amp_rig" => Some(Box::new(rig::Rig::default())),
        "tuner" => Some(Box::new(tuner::Tuner::default())),
        "pitch_correct" => Some(Box::new(pitch_correct::PitchCorrect::default())),
        "drive" => Some(Box::new(drive::Drive::default())),
        "tape" => Some(Box::new(tape::Tape::default())),
        "chorus" => Some(Box::new(chorus::Chorus::default())),
        "flanger" => Some(Box::new(flanger::Flanger::default())),
        "phaser" => Some(Box::new(phaser::Phaser::default())),
        "rotary" => Some(Box::new(rotary::RotaryEffect::default())),
        "modulator" => Some(Box::new(modulator::Modulator::default())),
        "pitch" => Some(Box::new(pitch::Pitch::default())),
        "doubler" => Some(Box::new(doubler::Doubler::default())),
        "trigger" => Some(Box::new(trigger::Trigger::default())),
        _ => None,
    }
}

/// Converts decibels to a linear gain.
#[inline]
pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_effect_can_be_created() {
        for info in EFFECTS.iter() {
            let mut effect = create(info.id).unwrap();
            effect.prepare(48_000, 64);
            for (i, p) in info.params.iter().enumerate() {
                assert!(p.min <= p.default && p.default <= p.max, "{}", p.id);
                effect.set_param(i, p.default);
            }
            let (mut l, mut r) = (vec![0.25; 64], vec![-0.25; 64]);
            effect.process(&mut l, &mut r);
            assert!(l.iter().chain(&r).all(|s| s.is_finite()));
        }
        assert!(create("nope").is_none());
    }

    #[test]
    fn every_effect_survives_a_lower_sample_rate() {
        // By share of each parameter's range: its default, then both ends.
        for (info, share) in EFFECTS
            .iter()
            .flat_map(|info| [None, Some(0.0), Some(1.0)].map(|share| (info, share)))
        {
            let mut effect = create(info.id).unwrap();
            for (i, p) in info.params.iter().enumerate() {
                let value = share.map_or(p.default, |s: f32| p.min + (p.max - p.min) * s);
                effect.set_param(i, value);
            }
            for rate in [192_000, 96_000, 44_100] {
                effect.prepare(rate, 512);
                effect.midi(&MidiEvent::note_on(0, 0, 60, 100));
                // Long enough for positions beyond the end of the next, shorter lines.
                for _ in 0..rate / 512 / 5 {
                    let (mut l, mut r) = ([0.25; 512], [-0.25; 512]);
                    effect.process(&mut l, &mut r);
                }
            }
        }
    }

    #[test]
    fn every_effect_has_a_family_and_a_description() {
        for info in EFFECTS.iter() {
            // The channel strip lives on the strips, not in the browser.
            let family = CATEGORIES.contains(&info.category) || info.id == "channel";
            assert!(family, "{}", info.id);
            assert!(info.description.len() > 10, "{}", info.id);
        }
    }

    #[test]
    fn trait_defaults_and_shared_helpers() {
        let mut effect = create("utility").unwrap();
        effect.prepare(48_000, 4);
        effect.reset();
        effect.set_tempo(90.0);
        effect.midi(&MidiEvent::note_on(0, 0, 60, 100));
        assert_eq!(effect.latency(), 0);
        let mut meters = [7.0];
        create("chorus").unwrap().meters(&mut meters);
        assert_eq!(meters, [7.0], "no meters by default");
        let (mut l, mut r) = ([0.5f32; 4], [0.5f32; 4]);
        effect.process_keyed(&mut l, &mut r, (&[1.0; 4], &[1.0; 4]));
        assert_eq!(l, [0.5; 4], "the key is ignored without sidechain");
        assert!(effect.load("ir", FileData::Data(Vec::new())).is_err());
        assert!(supports_sidechain("gate") && !supports_sidechain("reverb"));
        assert_eq!(info("delay").unwrap().name, "Strada-Delay");

        assert_eq!(key_peak(None, 0, -0.5, 0.25), 0.5);
        assert_eq!(key_peak(Some((&[0.1], &[-0.3])), 0, 1.0, 1.0), 0.3);
        assert_eq!(key_peak(Some((&[0.1], &[])), 3, 1.0, 1.0), 0.0);
        assert_eq!(time_coefficient(0.0, 48_000.0), 0.0);
        assert!((time_coefficient(1.0, 1000.0) - (-1.0f32).exp()).abs() < 1e-6);
        assert!(
            (pole(1000.0, 48_000.0) + lowpass_coefficient(1000.0, 48_000.0) - 1.0).abs() < 1e-6
        );
        assert_eq!(
            lowpass_coefficient(40_000.0, 48_000.0),
            lowpass_coefficient(21_600.0, 48_000.0),
            "kept below Nyquist"
        );
        assert!((gain_to_db(db_to_gain(-12.0)) + 12.0).abs() < 1e-4);
        assert_eq!(gain_to_db(0.0), -200.0);
    }
}
