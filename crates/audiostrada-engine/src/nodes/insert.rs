//! Insert slot: runs a built-in effect in place, parameters shared with the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use audiostrada_dsp::{Effect, ParamInfo};

use crate::nodes::bypass::BypassFade;
use crate::nodes::levels::{LevelControls, Levels};
use crate::nodes::smoothing::{CHUNK, Smoothing};
use crate::nodes::{MidiLayer, MidiPlayer};
use crate::param::SharedParam;
use crate::{ProcessContext, Processor};

/// UI side of an insert.
#[derive(Clone, Debug)]
pub struct InsertControls {
    pub params: Arc<[SharedParam]>,
    bypass: Arc<AtomicBool>,
    /// Values reported by the effect for display.
    pub meters: Arc<[SharedParam]>,
    /// The key inputs (channels 2 and 3) carry a sidechain signal.
    pub keyed: Arc<AtomicBool>,
    pub levels: LevelControls,
}

impl InsertControls {
    pub fn set_bypass(&self, bypass: bool) {
        self.bypass.store(bypass, Ordering::Relaxed);
    }
}

pub struct Insert {
    effect: Box<dyn Effect>,
    controls: InsertControls,
    smoothing: Smoothing,
    meters: Vec<f32>,
    midi: Option<MidiPlayer>,
    /// An instrument layered on the track's lead: its notes, and the sound it is given,
    /// kept aside to be added back under its own.
    layer: Option<MidiLayer>,
    under: [Vec<f32>; 2],
    /// Copy of the key inputs for the block.
    key: [Vec<f32>; 2],
    levels: Levels,
    fade: BypassFade,
}

impl std::fmt::Debug for Insert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Insert")
            .field("controls", &self.controls)
            .finish_non_exhaustive()
    }
}

impl Insert {
    /// `values` are the initial parameter values, in the order of `params`; `meters` is the
    /// number of values the effect reports.
    pub fn new(
        effect: Box<dyn Effect>,
        params: &[ParamInfo],
        values: &[f32],
        meters: usize,
    ) -> (Self, InsertControls) {
        // Meters start at what the effect reports at rest (silence), not at 0 dB.
        let mut rest = vec![0.0; meters];
        effect.meters(&mut rest);
        let (levels, level_controls) = Levels::new();
        let controls = InsertControls {
            params: values.iter().map(|&v| SharedParam::new(v)).collect(),
            bypass: Arc::new(AtomicBool::new(false)),
            meters: rest.iter().map(|&v| SharedParam::new(v)).collect(),
            keyed: Arc::new(AtomicBool::new(false)),
            levels: level_controls,
        };
        (
            Self {
                effect,
                controls: controls.clone(),
                smoothing: Smoothing::new(params),
                meters: vec![0.0; meters],
                midi: None,
                layer: None,
                under: [Vec::new(), Vec::new()],
                key: [Vec::new(), Vec::new()],
                levels,
                fade: BypassFade::new(),
            },
            controls,
        )
    }
}

impl Insert {
    /// Gives the insert the track's MIDI (instrument slot).
    pub fn with_midi(mut self, midi: Option<MidiPlayer>) -> Self {
        self.midi = midi;
        self
    }

    /// Layers the insert on the track's lead instrument: it plays the lead's notes, over the
    /// sound it is given.
    pub fn with_layer(mut self, layer: Option<MidiLayer>) -> Self {
        self.layer = layer;
        self
    }
}

/// Processes a segment, listening to the sidechain key when there is one.
fn run(
    effect: &mut dyn Effect,
    left: &mut [f32],
    right: &mut [f32],
    key: Option<(&[f32], &[f32])>,
) {
    match key {
        Some(key) => effect.process_keyed(left, right, key),
        None => effect.process(left, right),
    }
}

impl Processor for Insert {
    fn prepare(&mut self, sample_rate: u32, max_frames: usize) {
        self.effect.prepare(sample_rate, max_frames);
        self.levels.prepare(sample_rate);
        self.key = [vec![0.0; max_frames], vec![0.0; max_frames]];
        self.under = [vec![0.0; max_frames], vec![0.0; max_frames]];
        self.smoothing.prepare(sample_rate, max_frames);
        self.fade.prepare(sample_rate, max_frames);
    }

    fn process(&mut self, ctx: &mut ProcessContext<'_>) {
        let b = &mut ctx.buffers;
        for ch in 0..b.input_channels().min(b.output_channels()) {
            let (src, dst) = b.io(ch, ch);
            dst.copy_from_slice(src);
        }
        if b.output_channels() < 2 {
            return;
        }
        let bypass = self.controls.bypass.load(Ordering::Relaxed);
        if self.fade.idle(bypass) {
            // A lead bypassed still hands its notes to the instruments layered on it.
            if let Some(midi) = &mut self.midi {
                midi.collect(ctx.transport, b.frames());
            }
            if let Some(layer) = &mut self.layer {
                layer.collect();
            }
            let (left, right) = b.output_pair(0, 1);
            self.levels.bypassed(left, right);
            return;
        }
        // Back from a full bypass the effect starts afresh: its settings need no glide.
        let waking = self.fade.waking(bypass);
        for (i, param) in self.controls.params.iter().enumerate() {
            self.smoothing
                .set(self.effect.as_mut(), i, param.get(), waking);
        }
        self.effect.set_tempo(ctx.transport.bpm);
        let frames = b.frames().min(self.key[0].len());
        let keyed = self.controls.keyed.load(Ordering::Relaxed) && b.input_channels() >= 4;
        if keyed {
            for (k, ch) in self.key.iter_mut().zip([2, 3]) {
                k[..frames].copy_from_slice(&b.input(ch)[..frames]);
            }
        }
        let (left, right) = b.output_pair(0, 1);
        if waking {
            self.effect.reset();
        }
        self.fade.keep(left, right, bypass);
        self.levels.input(left, right);
        // Whatever path the block takes (notes, sidechain, plain): an effect that measures for
        // its window (the channel strip's spectra) does so while the window is open.
        self.effect.set_watched(self.levels.watched());
        // Layered: the sound so far waits aside, the instrument starts from silence.
        let layered = self.layer.is_some() && self.under[0].len() >= left.len();
        if layered {
            self.under[0][..left.len()].copy_from_slice(left);
            self.under[1][..right.len()].copy_from_slice(right);
            left.fill(0.0);
            right.fill(0.0);
        }
        let n = if keyed {
            left.len().min(frames)
        } else {
            left.len()
        };
        let events = match (&mut self.midi, &mut self.layer) {
            (Some(midi), _) => midi.collect(ctx.transport, n),
            (None, Some(layer)) => layer.collect(),
            (None, None) => &[],
        };
        // While settings move, the block goes through in chunks, each with its own values.
        let chunk = if self.smoothing.active() { CHUNK } else { n };
        let mut events = events.iter().peekable();
        let mut cursor = 0;
        while cursor < n {
            while let Some(event) = events.next_if(|e| (e.time as usize).min(n) <= cursor) {
                self.effect.midi(event);
            }
            let next_event = events.peek().map_or(n, |e| (e.time as usize).min(n));
            let end = next_event.min(cursor + chunk).min(n);
            let (l, r) = (&mut left[cursor..end], &mut right[cursor..end]);
            self.smoothing.advance(self.effect.as_mut(), end - cursor);
            self.smoothing.keep(l, r);
            run(
                self.effect.as_mut(),
                l,
                r,
                keyed.then(|| (&self.key[0][cursor..end], &self.key[1][cursor..end])),
            );
            self.smoothing.blend(self.effect.as_mut(), l, r);
            cursor = end;
        }
        for event in events {
            self.effect.midi(event);
        }
        if layered {
            for (s, u) in left.iter_mut().zip(&self.under[0]) {
                *s += u;
            }
            for (s, u) in right.iter_mut().zip(&self.under[1]) {
                *s += u;
            }
        }
        // A broken value would stick in every filter after it: silence and restart the effect.
        if left.iter().chain(right.iter()).any(|s| !s.is_finite()) {
            left.fill(0.0);
            right.fill(0.0);
            self.effect.reset();
        }
        self.fade.blend(left, right, bypass);
        self.levels.output(left, right);
        if !self.meters.is_empty() {
            self.effect.meters(&mut self.meters);
            for (shared, &value) in self.controls.meters.iter().zip(&self.meters) {
                shared.set(value);
            }
        }
    }

    fn reset(&mut self) {
        self.effect.reset();
        self.levels.reset();
    }
}
