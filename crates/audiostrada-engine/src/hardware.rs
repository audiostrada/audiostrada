//! Hardware inserts: the ends of external gear in the graph, and the bridge that lends the
//! interface to a render, which then goes at the device's pace.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use audiostrada_core::{Project, routing};
use audiostrada_dsp::hardware::{ID, Route, route};
use audiostrada_io::AudioBuffers;
use audiostrada_rt::{Receiver, Sender, channel};

use crate::param::SharedParam;
use crate::{ProcessContext, Processor};

/// The way to the interface: the level and, for a mono send, the sum of both sides.
pub(crate) struct HardwareSend {
    gain: SharedParam,
    current: f32,
    mono: bool,
}

impl HardwareSend {
    pub fn new(mono: bool, gain: f32) -> (Self, SharedParam) {
        let shared = SharedParam::new(gain);
        let node = Self {
            gain: shared.clone(),
            current: gain,
            mono,
        };
        (node, shared)
    }
}

impl Processor for HardwareSend {
    fn process(&mut self, ctx: &mut ProcessContext<'_>) {
        let b = &mut ctx.buffers;
        let frames = b.frames();
        let target = self.gain.get();
        let step = (target - self.current) / frames.max(1) as f32;
        for ch in 0..b.output_channels().min(2) {
            let mut gain = self.current;
            for i in 0..frames {
                let x = if self.mono {
                    0.5 * (b.input(0)[i] + b.input(1)[i])
                } else {
                    b.input(ch)[i]
                };
                gain += step;
                b.output(ch)[i] = x * gain;
            }
        }
        self.current = target;
    }
}

/// The way back, as it comes from the interface.
pub(crate) struct HardwareReturn;

impl Processor for HardwareReturn {
    fn process(&mut self, ctx: &mut ProcessContext<'_>) {
        let b = &mut ctx.buffers;
        for ch in 0..b.input_channels().min(b.output_channels()) {
            let (src, dst) = b.io(ch, ch);
            dst.copy_from_slice(src);
        }
    }
}

/// The hardware a project sends to and hears in a render: every insert that is on, of what
/// plays. Empty when it uses none.
pub fn routes(project: &Project) -> Vec<Route> {
    let mut found = Vec::new();
    if project.all_fx_off {
        return found;
    }
    let mut add = |inserts: &[audiostrada_core::Insert]| {
        for insert in routing::flatten(inserts) {
            if insert.effect == ID
                && !insert.bypass
                && !insert.monitor
                && let Some(info) = audiostrada_dsp::info(ID)
                && let Some(route) = route(&crate::project::param_values(insert, info))
            {
                found.push(route);
            }
        }
    };
    for track in &project.tracks {
        if track.frozen.is_none() && !track.fx_off {
            add(&track.inserts);
            track.clips.iter().for_each(|c| add(&c.inserts));
        }
    }
    if !project.master.fx_off {
        add(&project.master.inserts);
    }
    found
}

/// Device outputs and inputs used by routes, sorted, once each.
fn channels(routes: &[Route]) -> (Vec<usize>, Vec<usize>) {
    let list = |first: fn(&Route) -> usize| {
        let mut all: Vec<usize> = routes
            .iter()
            .flat_map(|r| first(r)..first(r) + if r.mono { 1 } else { 2 })
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    (list(|r| r.output), list(|r| r.input))
}

/// How long the bridge holds what a render sends before the interface plays it, in seconds:
/// what the render may be late by.
const HOLD: f64 = 0.9;
/// What the interface may give before the render takes it.
const ROOM: f64 = 4.0;
/// Without news from the device for so long, it is taken for gone.
const PATIENCE: Duration = Duration::from_secs(3);

/// The delay the bridge adds to a round trip, in samples.
pub fn hold(sample_rate: u32) -> u32 {
    (f64::from(sample_rate) * HOLD) as u32
}

/// Audio-thread side of the bridge, played instead of the project while it is there.
pub(crate) struct BridgeEnd {
    outputs: Box<[usize]>,
    inputs: Box<[usize]>,
    sent: Receiver<f32>,
    returned: Sender<f32>,
    started: Arc<AtomicBool>,
    broken: Arc<AtomicBool>,
}

impl BridgeEnd {
    #[cfg(test)]
    pub fn starves(&self, frames: usize) -> bool {
        self.sent.len() < frames * self.outputs.len() && !self.sent.is_disconnected()
    }

    /// Plays what the render sent and gives it what came in, frame for frame.
    pub fn exchange(&mut self, b: &mut AudioBuffers<'_>) {
        let frames = b.frames();
        // Before its first block, a render is still loading its plugins.
        if !self.started.load(Ordering::Acquire)
            || self.broken.load(Ordering::Relaxed)
            || self.sent.is_disconnected()
        {
            return;
        }
        // Late or stalled: one frame lost would shift the rest, the render has to start again.
        if self.sent.len() < frames * self.outputs.len()
            || self.returned.free_slots() < frames * self.inputs.len()
        {
            self.broken.store(true, Ordering::Relaxed);
            return;
        }
        for i in 0..frames {
            for &ch in self.outputs.iter() {
                let x = self.sent.try_recv().unwrap_or(0.0);
                if ch < b.output_channels() {
                    b.output(ch)[i] = x;
                }
            }
            for &ch in self.inputs.iter() {
                let x = if ch < b.input_channels() {
                    b.input(ch)[i]
                } else {
                    0.0
                };
                let _ = self.returned.try_send(x);
            }
        }
    }
}

/// The render's side: what it sends comes back `hold` plus the round trip later.
pub struct Bridge {
    outputs: Vec<usize>,
    inputs: Vec<usize>,
    sent: Sender<f32>,
    returned: Receiver<f32>,
    started: Arc<AtomicBool>,
    broken: Arc<AtomicBool>,
}

impl std::fmt::Debug for Bridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bridge")
            .field("outputs", &self.outputs)
            .field("inputs", &self.inputs)
            .finish_non_exhaustive()
    }
}

pub(crate) fn bridge(routes: &[Route], sample_rate: u32) -> (Box<BridgeEnd>, Bridge) {
    let (outputs, inputs) = channels(routes);
    let hold = hold(sample_rate) as usize;
    let room = (f64::from(sample_rate) * ROOM) as usize;
    let (mut sent, sent_rx) = channel((hold + room) * outputs.len().max(1));
    let (returned, returned_rx) = channel(room * inputs.len().max(1));
    for _ in 0..hold * outputs.len() {
        let _ = sent.try_send(0.0);
    }
    let started = Arc::new(AtomicBool::new(false));
    let broken = Arc::new(AtomicBool::new(false));
    let end = BridgeEnd {
        outputs: outputs.clone().into_boxed_slice(),
        inputs: inputs.clone().into_boxed_slice(),
        sent: sent_rx,
        returned,
        started: Arc::clone(&started),
        broken: Arc::clone(&broken),
    };
    let bridge = Bridge {
        outputs,
        inputs,
        sent,
        returned: returned_rx,
        started,
        broken,
    };
    (Box::new(end), bridge)
}

/// The device stopped or the computer could not keep up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

impl Bridge {
    /// Channels the render's buffers need: (inputs, outputs).
    pub(crate) fn width(&self) -> (usize, usize) {
        let width = |list: &[usize]| list.last().map_or(0, |l| l + 1);
        (width(&self.inputs), width(&self.outputs))
    }

    /// Waits for `frames` of what comes back and writes them as the inputs of a render.
    pub(crate) fn receive(
        &mut self,
        frames: usize,
        mut write: impl FnMut(usize, usize, f32),
    ) -> Result<(), Broken> {
        self.started.store(true, Ordering::Release);
        let mut asked = Instant::now();
        let mut before = 0;
        loop {
            let there = self.returned.len();
            if self.broken.load(Ordering::Relaxed) {
                return Err(Broken);
            }
            if there >= frames * self.inputs.len() {
                break;
            }
            if there != before {
                (before, asked) = (there, Instant::now());
            } else if self.returned.is_disconnected() || asked.elapsed() > PATIENCE {
                return Err(Broken);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for i in 0..frames {
            for &ch in &self.inputs {
                write(ch, i, self.returned.try_recv().unwrap_or(0.0));
            }
        }
        Ok(())
    }

    /// Sends `frames` read from the outputs of a render.
    pub(crate) fn send(
        &mut self,
        frames: usize,
        read: impl Fn(usize, usize) -> f32,
    ) -> Result<(), Broken> {
        for i in 0..frames {
            for &ch in &self.outputs {
                if self.sent.try_send(read(ch, i)).is_err() {
                    return Err(Broken);
                }
            }
        }
        Ok(())
    }
}

/// Length of the noise burst a round trip is measured with, in samples.
const BURST: usize = 4096;
const BURST_LEVEL: f32 = 0.25;
/// Longest round trip looked for, in seconds.
const LONGEST: f64 = 0.5;

/// A measured round trip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundTrip {
    pub samples: u32,
    /// Peak of what came back, linear.
    pub peak: f32,
}

/// Sends a short burst of noise through the bridge and finds it in what comes back. `None`
/// when nothing that resembles it does.
pub fn measure(mut bridge: Bridge, sample_rate: u32) -> Result<Option<RoundTrip>, Broken> {
    let mut seed = 0x2545_f491_u32;
    let burst: Vec<f32> = (0..BURST)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let edge = (i.min(BURST - 1 - i) as f32 / 64.0).min(1.0);
            (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * BURST_LEVEL * edge
        })
        .collect();
    let hold = hold(sample_rate) as usize;
    let longest = (f64::from(sample_rate) * LONGEST) as usize;
    let total = hold + longest + BURST;
    let width = bridge.inputs.len();
    let mut heard = vec![Vec::with_capacity(total); width];
    let index: Vec<usize> = bridge.inputs.clone();
    let mut at = 0;
    while at < total {
        let n = (total - at).min(512);
        bridge.receive(n, |ch, _, x| {
            if let Some(k) = index.iter().position(|&c| c == ch) {
                heard[k].push(x);
            }
        })?;
        bridge.send(n, |_, i| burst.get(at + i).copied().unwrap_or(0.0))?;
        at += n;
    }
    let energy: f32 = burst.iter().map(|x| x * x).sum();
    let mut best = (0.0f32, 0usize, 0.0f32);
    for channel in &heard {
        let back = &channel[hold..];
        let mut power: f32 = back[..BURST].iter().map(|x| x * x).sum();
        for lag in 0..longest {
            let window = &back[lag..lag + BURST];
            let sum: f32 = window.iter().zip(&burst).map(|(a, b)| a * b).sum();
            let likeness = sum.abs() / (energy * power.max(1e-9)).sqrt();
            if likeness > best.0 {
                let peak = window.iter().fold(0.0f32, |p, x| p.max(x.abs()));
                best = (likeness, lag, peak);
            }
            power += back[lag + BURST].powi(2) - back[lag].powi(2);
        }
    }
    let (likeness, lag, peak) = best;
    Ok((likeness > 0.3 && peak > 1e-3).then_some(RoundTrip {
        samples: lag as u32,
        peak,
    }))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use audiostrada_core::routing::Channel;
    use audiostrada_core::{Project, Source, scratch};
    use audiostrada_io::ChannelBuffers;
    use audiostrada_media::{AudioData, write_wav};
    use audiostrada_plugins::scan::Database;

    use super::*;
    use crate::export::OfflineRender;
    use crate::media::MediaPool;
    use crate::project::{ProjectPlayer, media_paths};
    use crate::{EngineConfig, EngineProcessor};

    const BLOCK: usize = 256;
    /// Round trip of the gear of the tests, in samples.
    const TRIP: usize = 700;

    /// Outputs 3 and 4 cabled to inputs 1 and 2, at half the level and upside down.
    struct Gear {
        line: [std::collections::VecDeque<f32>; 2],
        storage: ChannelBuffers,
    }

    impl Gear {
        fn new() -> Self {
            let line = || std::iter::repeat_n(0.0, TRIP).collect();
            Self {
                line: [line(), line()],
                storage: ChannelBuffers::new(2, 4, BLOCK),
            }
        }

        fn block(&mut self, processor: &mut EngineProcessor) -> Vec<f32> {
            for (ch, line) in self.line.iter_mut().enumerate() {
                for x in self.storage.input_mut(ch) {
                    *x = line.pop_front().unwrap_or(0.0);
                }
            }
            processor.render(&mut self.storage.buffers(BLOCK));
            for (ch, line) in self.line.iter_mut().enumerate() {
                line.extend(self.storage.output(ch + 2).iter().map(|x| -0.5 * x));
            }
            self.storage.output(0).to_vec()
        }

        /// Runs as fast as the bridge allows, on its own thread, until `stop`.
        fn run(
            mut self,
            mut processor: EngineProcessor,
            stop: Arc<AtomicBool>,
        ) -> std::thread::JoinHandle<()> {
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if processor.bridge_starves(BLOCK) {
                        std::thread::sleep(Duration::from_micros(200));
                    } else {
                        self.block(&mut processor);
                    }
                }
            })
        }
    }

    /// Two tracks playing the same noise, the first one through the gear when `wired`.
    fn project(dir: &Path, wired: bool) -> (Project, MediaPool) {
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join("noise.wav");
        let noise: Vec<f32> = (0..24_000)
            .map(|i| ((i * 7919) % 1000) as f32 / 1000.0 * 0.4 - 0.2)
            .collect();
        write_wav(&file, &AudioData::new(vec![noise], 48_000)).unwrap();
        let mut p = Project::new("Gear", 48_000);
        let source = p.add_source(Source {
            path: file,
            channels: 1,
            sample_rate: 48_000,
            frames: 24_000,
        });
        for name in ["wired", "dry"] {
            let t = p.add_track(name);
            p.add_clip(t, source, 0);
            // An effect with a delay before the gear.
            routing::add_insert(&mut p, Channel::Track(t), "limiter", Default::default());
        }
        let t = p.tracks[0].id;
        let set = [
            ("output", 3.0),
            ("input", 1.0),
            // Back at the level it left at; the gear turns it upside down.
            ("return", 6.0206),
            ("delay", TRIP as f32 / 48.0),
        ];
        let params = set.map(|(k, v)| (k.to_owned(), v)).into();
        let id = routing::add_insert(&mut p, Channel::Track(t), ID, params).unwrap();
        routing::set_bypass(&mut p, Channel::Track(t), id, !wired);
        p.track_mut(t).unwrap().invert = wired;
        let mut media = MediaPool::new(48_000, None);
        media.retain(&media_paths(&p, None));
        assert!(media.wait(Duration::from_secs(10)));
        (p, media)
    }

    fn live(p: &Project, media: &MediaPool) -> (Vec<f32>, usize) {
        let mut player = ProjectPlayer::new(EngineConfig { workers: Some(0) });
        let mut processor = player.processor(48_000, BLOCK);
        player.sync(p, None, media);
        player.engine_mut().play();
        let latency = player.engine().shared().latency() as usize;
        let mut gear = Gear::new();
        let mut out = Vec::new();
        for _ in 0..100 {
            out.extend(gear.block(&mut processor));
        }
        (out, latency)
    }

    fn same(a: &[f32], b: &[f32]) {
        let worst = a
            .iter()
            .zip(b)
            .enumerate()
            .map(|(i, (x, y))| ((x - y).abs(), i))
            .max_by(|x, y| x.0.total_cmp(&y.0))
            .unwrap();
        assert!(worst.0 < 1e-3, "{worst:?}");
        assert!(b.iter().any(|x| x.abs() > 0.1));
    }

    #[test]
    fn gear_on_a_track_stays_in_time_with_the_others() {
        let dir = scratch::dir("hardware-live");
        let (p, media) = project(&dir, true);
        let (heard, late) = live(&p, &media);
        let (p, media) = project(&dir, false);
        let (plain, early) = live(&p, &media);
        assert_eq!(late, early + TRIP);
        same(&heard[late..late + 20_000], &plain[early..early + 20_000]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_render_goes_through_the_gear_and_comes_out_in_time() {
        let dir = scratch::dir("hardware-render");
        let (p, media) = project(&dir, false);
        let render = |p: &Project, bridge: Option<Bridge>| {
            let plugins = Database::default();
            let range = (0, 24_000, 0.1);
            let mut render = OfflineRender::with_bridge(p, None, &media, plugins, range, bridge);
            while !render.render(1 << 14) {}
            let (_, worker) = render.split();
            assert!(!worker.broken());
            worker.finish().audio
        };
        assert!(routes(&p).is_empty(), "bypassed");
        let plain = render(&p, None);
        let (p, _) = project(&dir, true);
        // The live project, its transport left alone meanwhile.
        let mut player = ProjectPlayer::new(EngineConfig { workers: Some(0) });
        let processor = player.processor(48_000, BLOCK);
        let bridge = player.engine_mut().open_bridge(&routes(&p)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let gear = Gear::new().run(processor, Arc::clone(&stop));
        let through = render(&p, Some(bridge));
        stop.store(true, Ordering::Relaxed);
        gear.join().unwrap();
        assert_eq!(through.frames(), plain.frames());
        same(through.channel(0), plain.channel(0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_round_trip_is_measured_to_the_sample() {
        let route = Route {
            output: 2,
            input: 0,
            mono: true,
            send: 1.0,
        };
        let measured = |output: usize| {
            let mut player = ProjectPlayer::new(EngineConfig { workers: Some(0) });
            let processor = player.processor(48_000, BLOCK);
            let bridge = player
                .engine_mut()
                .open_bridge(&[Route { output, ..route }])
                .unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let gear = Gear::new().run(processor, Arc::clone(&stop));
            let found = measure(bridge, 48_000).unwrap();
            stop.store(true, Ordering::Relaxed);
            gear.join().unwrap();
            found
        };
        let found = measured(2).unwrap();
        assert_eq!(found.samples as usize, TRIP);
        assert!((found.peak - BURST_LEVEL / 2.0).abs() < 0.01);
        assert_eq!(measured(1), None, "nothing plugged there");
    }

    #[test]
    fn a_render_whose_interface_goes_away_says_so() {
        let mut player = ProjectPlayer::new(EngineConfig { workers: Some(0) });
        let processor = player.processor(48_000, BLOCK);
        let route = Route {
            output: 2,
            input: 0,
            mono: false,
            send: 1.0,
        };
        let bridge = player.engine_mut().open_bridge(&[route]).unwrap();
        drop(processor);
        player.engine_mut().collect_garbage();
        assert_eq!(measure(bridge, 48_000), Err(Broken));
    }
}
