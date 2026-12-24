//! Hardware inserts: the ends of external gear in the graph, and the bridge that lends the
//! interface to a render, which then goes at the device's pace.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use audiostrada_core::automation::AutomationTarget;
use audiostrada_core::{Insert, InsertId, Project, Track, routing};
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

/// The hardware inserts of `inserts` that are on, and whether each is heard.
fn plugged(inserts: &[Insert], heard: bool, out: &mut Vec<(InsertId, Route, bool)>) {
    for insert in inserts.iter().filter(|i| !i.bypass) {
        let solo = insert.branches.iter().any(|b| b.solo);
        for b in &insert.branches {
            plugged(&b.inserts, heard && !b.mute && (!solo || b.solo), out);
        }
        if insert.effect == ID
            && let Some(info) = audiostrada_dsp::info(ID)
            && let Some(route) = route(&crate::project::param_values(insert, info))
        {
            // The monitoring inserts play in no render.
            out.push((insert.id, route, heard && !insert.monitor));
        }
    }
}

/// Every hardware insert that is on, those heard first. Clips have none: gear cannot be on
/// several of them at once.
fn all_plugged(project: &Project) -> Vec<(InsertId, Route, bool)> {
    let mut found = Vec::new();
    if project.all_fx_off {
        return found;
    }
    let soloed = routing::solo_audible(project);
    let frozen = |track: &Track| {
        let mut at = Some(track);
        // As many steps as tracks: a damaged project may loop.
        (0..=project.tracks.len()).any(|_| {
            let frozen = at.is_some_and(|t| t.frozen.is_some());
            at = at.and_then(|t| project.track(t.parent?));
            frozen
        })
    };
    for track in &project.tracks {
        if track.fx_off || frozen(track) {
            continue;
        }
        let moving = track
            .automation
            .iter()
            .any(|l| l.target == AutomationTarget::Mute);
        let muted = routing::effective_gain(project, track.id).1 && !moving;
        let heard = !muted && soloed.as_ref().is_none_or(|s| s.heard(track.id));
        plugged(&track.inserts, heard, &mut found);
    }
    if !project.master.fx_off {
        plugged(&project.master.inserts, true, &mut found);
    }
    found.sort_by_key(|f| !f.2);
    found
}

/// Whether two routes use the same output or the same input.
fn clash(a: &Route, b: &Route) -> bool {
    let wide = |r: &Route| if r.mono { 1 } else { 2 };
    let cross = |x: usize, y: usize| x < y + wide(b) && y < x + wide(a);
    cross(a.output, b.output) || cross(a.input, b.input)
}

/// One insert at a time per piece of gear: those wired, then those left out.
fn share(all: Vec<(InsertId, Route, bool)>) -> (Vec<(InsertId, Route)>, Vec<InsertId>) {
    let (mut wired, mut out): (Vec<(InsertId, Route)>, _) = (Vec::new(), Vec::new());
    for (id, route, _) in all {
        if wired.iter().any(|(_, r)| clash(r, &route)) {
            out.push(id);
        } else {
            wired.push((id, route));
        }
    }
    (wired, out)
}

/// The inserts that get their gear: only those heard in a render.
pub(crate) fn wired(project: &Project, render: bool) -> Vec<InsertId> {
    let mut all = all_plugged(project);
    all.retain(|a| a.2 || !render);
    share(all).0.into_iter().map(|(id, _)| id).collect()
}

/// The hardware a project sends to and hears in a render. Empty when it uses none.
pub fn routes(project: &Project) -> Vec<Route> {
    let mut all = all_plugged(project);
    all.retain(|a| a.2);
    share(all).0.into_iter().map(|(_, route)| route).collect()
}

/// The inserts heard whose gear serves another one already: they let the sound through.
pub fn left_out(project: &Project) -> Vec<InsertId> {
    let mut all = all_plugged(project);
    all.retain(|a| a.2);
    share(all).1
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

/// Tells a render that what comes back has a hole.
#[derive(Clone, Debug)]
pub struct Breaker(Arc<AtomicBool>);

impl Breaker {
    pub fn trip(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn tripped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The device stopped or the computer could not keep up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

impl Bridge {
    pub fn breaker(&self) -> Breaker {
        Breaker(Arc::clone(&self.broken))
    }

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
    let energy: f64 = burst.iter().map(|&x| f64::from(x).powi(2)).sum();
    let mut best = (0.0f32, 0usize, 0.0f32);
    for channel in &heard {
        let back = &channel[hold..];
        // The sum runs over what is loud and what is not: only `f64` ends near zero again.
        let mut power: f64 = back[..BURST].iter().map(|&x| f64::from(x).powi(2)).sum();
        for lag in 0..longest {
            let window = &back[lag..lag + BURST];
            let sum: f32 = window.iter().zip(&burst).map(|(a, b)| a * b).sum();
            let likeness = if power > energy * 1e-6 {
                (f64::from(sum).abs() / (energy * power).sqrt()) as f32
            } else {
                0.0
            };
            if likeness > best.0 {
                let peak = window.iter().fold(0.0f32, |p, x| p.max(x.abs()));
                best = (likeness, lag, peak);
            }
            power += f64::from(back[lag + BURST]).powi(2) - f64::from(back[lag]).powi(2);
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
        noise: f32,
        seed: u32,
    }

    impl Gear {
        fn new() -> Self {
            let line = || std::iter::repeat_n(0.0, TRIP).collect();
            Self {
                line: [line(), line()],
                storage: ChannelBuffers::new(2, 4, BLOCK),
                noise: 0.0,
                seed: 1,
            }
        }

        fn block(&mut self, processor: &mut EngineProcessor) -> Vec<f32> {
            for (ch, line) in self.line.iter_mut().enumerate() {
                for x in self.storage.input_mut(ch) {
                    self.seed = self
                        .seed
                        .wrapping_mul(1_664_525)
                        .wrapping_add(1_013_904_223);
                    let hiss = (self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * self.noise;
                    *x = line.pop_front().unwrap_or(0.0) + hiss;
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
    fn only_what_is_heard_takes_the_gear_one_insert_at_a_time() {
        let dir = scratch::dir("hardware-heard");
        let (mut p, media) = project(&dir, true);
        assert_eq!(routes(&p).len(), 1);
        let t = p.tracks[0].id;
        let other = p.tracks[1].id;
        for (mute, solo) in [(true, false), (false, true)] {
            p.track_mut(t).unwrap().mute = mute;
            p.track_mut(other).unwrap().solo = solo;
            assert!(routes(&p).is_empty(), "{mute} {solo}");
        }
        p.track_mut(other).unwrap().solo = false;
        // The same gear on the other track too: the first one keeps it.
        let first = p.tracks[0].inserts.last().unwrap().clone();
        let second = routing::add_insert_copy(&mut p, Channel::Track(other), &first).unwrap();
        assert_eq!((routes(&p).len(), left_out(&p)), (1, vec![second]));
        p.track_mut(t).unwrap().mute = true;
        assert!(left_out(&p).is_empty() && routes(&p).len() == 1);
        assert_eq!(wired(&p, false), [second]);
        p.track_mut(t).unwrap().mute = false;
        // One return, one track: the level heard does not double.
        let (twice, _) = live(&p, &media);
        routing::set_bypass(&mut p, Channel::Track(other), second, true);
        let (once, _) = live(&p, &media);
        let peak = |x: &[f32]| x.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak(&twice) < 1.05 * peak(&once));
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
        let measured = |output: usize, hiss: f32| {
            let mut player = ProjectPlayer::new(EngineConfig { workers: Some(0) });
            let processor = player.processor(48_000, BLOCK);
            let bridge = player
                .engine_mut()
                .open_bridge(&[Route { output, ..route }])
                .unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let mut gear = Gear::new();
            gear.noise = hiss;
            let gear = gear.run(processor, Arc::clone(&stop));
            let found = measure(bridge, 48_000).unwrap();
            stop.store(true, Ordering::Relaxed);
            gear.join().unwrap();
            found
        };
        for db in [-100.0, -85.0, -70.0] {
            let found = measured(2, audiostrada_dsp::db_to_gain(db)).unwrap();
            assert_eq!(found.samples as usize, TRIP, "{db} dB of noise");
        }
        let found = measured(2, 0.0).unwrap();
        assert_eq!(found.samples as usize, TRIP);
        assert!((found.peak - BURST_LEVEL / 2.0).abs() < 0.01);
        assert_eq!(measured(1, 1e-4), None, "nothing plugged there");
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
