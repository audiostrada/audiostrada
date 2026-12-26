//! The engine handle (UI side) and its real-time processor (audio side).
//!
//! The handle edits the graph and sends compiled schedules and transport commands through a
//! lock-free queue. Replaced schedules come back through a garbage queue so that nothing is
//! freed on the audio thread. When the processor is dropped (stream closed), it returns its
//! processors so that they survive a device change.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use audiostrada_io::{AudioBuffers, AudioCallback, CallbackTime};
use audiostrada_midi::sync::{SyncFeed, SyncTap};
use audiostrada_rt::{Receiver, Sender, channel, permit_alloc};

use crate::automation::AutomationSet;
use crate::graph::{Graph, GraphError, NodeId, NodeKind, Port};
use crate::hardware::{self, Bridge, BridgeEnd};
use crate::pool::WorkerPool;
use crate::record::{self, Capture, Recorder, TakeTarget};
use crate::schedule::{Schedule, compile};
use crate::tap::{InputTap, TapWriter};
use crate::tempo::TempoMap;
use crate::transport::{EngineShared, Transport};
use crate::{Processor, TransportInfo};

const QUEUE_CAPACITY: usize = 256;

enum Command {
    Schedule(Box<Schedule>),
    Play,
    /// Plays after a count-in of so many frames.
    CountIn(u64),
    Stop,
    Locate(u64),
    /// Empties the effects: tails, delays, held voices.
    Flush,
    Loop(Option<(u64, u64)>),
    Tempo(Arc<TempoMap>),
    Capture(Option<Box<Capture>>),
    Tap(Option<Box<TapWriter>>),
    Automation(Box<AutomationSet>),
    Chase(Option<Chase>),
    /// Ready to play, silent until a chase tells when.
    Hold,
    Bridge(Option<Box<BridgeEnd>>),
}

/// Where another device leading the transport is, in engine samples, at an instant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chase {
    pub position: f64,
    pub at: Instant,
    /// Changes when the leader starts or jumps.
    pub start: u64,
    /// Changes when its place moved in the song without a start: gone to at once.
    pub moved: u64,
    /// Playing with others rather than behind a leader: the song keeps its loop.
    pub launch: Option<Launch>,
}

/// How a chase starts when its place is still before the song's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Launch {
    /// Silent until this place, in engine samples.
    pub from: f64,
    /// Length of a bar in engine samples, for the metronome to count meanwhile.
    pub click: Option<f64>,
}

/// Playback asked for while its start is left to others: see [`Engine::set_held`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    /// Where it starts, in engine samples.
    pub position: u64,
    /// Frames of count-in.
    pub count_in: u64,
}

/// Off the leader's place by less, in seconds, playback goes on as it is.
const CLOSE: f64 = 0.02;
/// Off by more for so long, it jumps: once late is a late message.
const PATIENCE: f64 = 0.15;

enum Garbage {
    Schedule(Box<Schedule>),
    Tempo(Arc<TempoMap>),
    Capture(Box<Capture>),
    Tap(Box<TapWriter>),
    Automation(Box<AutomationSet>),
    Bridge(Box<BridgeEnd>),
    /// Final schedule of a dropped processor, with the processors to give back to the graph.
    Returned(Box<Schedule>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EngineConfig {
    /// Worker threads besides the audio thread; `None` picks one per spare core.
    pub workers: Option<usize>,
}

impl EngineConfig {
    fn worker_count(&self) -> usize {
        self.workers.unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get().saturating_sub(1))
                .unwrap_or(0)
                .min(7)
        })
    }
}

pub struct Engine {
    graph: Graph,
    /// Index in the audio thread's schedule of every node whose processor lives there.
    running: HashMap<NodeId, usize>,
    commands: Option<Sender<Command>>,
    /// Where the song is, for the MIDI thread, until it is taken.
    sync: Option<SyncFeed>,
    /// The interface is lent to a render or a measurement: the transport waits.
    lent: bool,
    garbage: Option<Receiver<Garbage>>,
    shared: Arc<EngineShared>,
    tempo: Arc<TempoMap>,
    transport: Transport,
    /// Playback waits for a chase to start it.
    holds: bool,
    held: Option<Held>,
    aside: bool,
    located: Option<(u64, Instant)>,
    sample_rate: u32,
    max_frames: usize,
    config: EngineConfig,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("graph", &self.graph)
            .field("sample_rate", &self.sample_rate)
            .finish_non_exhaustive()
    }
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            graph: Graph::new(),
            running: HashMap::new(),
            commands: None,
            sync: None,
            lent: false,
            garbage: None,
            shared: Arc::new(EngineShared::default()),
            tempo: Arc::new(TempoMap::default()),
            transport: Transport::default(),
            holds: false,
            held: None,
            aside: false,
            located: None,
            sample_rate: 48_000,
            max_frames: 1024,
            config,
        }
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn shared(&self) -> &Arc<EngineShared> {
        &self.shared
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Adds a node; it starts processing at the next [`commit`](Self::commit).
    pub fn add_node(
        &mut self,
        name: &str,
        processor: impl Processor,
        inputs: usize,
        outputs: usize,
    ) -> NodeId {
        self.graph.add(name, Box::new(processor), inputs, outputs)
    }

    pub fn remove_node(&mut self, id: NodeId) -> Result<(), GraphError> {
        self.graph.remove(id)
    }

    pub fn connect(&mut self, from: Port, to: Port) -> Result<(), GraphError> {
        self.graph.connect(from, to)
    }

    pub fn disconnect(&mut self, from: Port, to: Port) -> bool {
        self.graph.disconnect(from, to)
    }

    /// Declares the latency a node adds, for plugin delay compensation.
    pub fn set_latency(&mut self, id: NodeId, samples: u32) -> Result<(), GraphError> {
        self.graph.set_latency(id, samples)
    }

    /// Marks a node as carrying what is played live: no slower path delays it, and the
    /// players feeding it read ahead instead. Returns true if it changed.
    pub fn set_live(&mut self, id: NodeId, live: bool) -> bool {
        self.graph.set_live(id, live)
    }

    /// The node's output is mixed as it comes, never delayed nor waited for (input monitors).
    pub fn set_unaligned(&mut self, id: NodeId) {
        self.graph.set_unaligned(id);
    }

    /// Prepares new processors for the current format.
    fn prepare_pending(&mut self) {
        let (rate, frames) = (self.sample_rate, self.max_frames);
        for spec in self.graph.nodes.values_mut() {
            if let Some(processor) = &mut spec.processor {
                processor.prepare(rate, frames);
            }
        }
    }

    fn running_map(schedule: &Schedule) -> HashMap<NodeId, usize> {
        schedule
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.kind == NodeKind::Processor && (n.processor.is_some() || n.previous.is_some())
            })
            .map(|(i, n)| (n.id, i))
            .collect()
    }

    /// Sends the current graph to the audio thread.
    pub fn commit(&mut self) {
        self.collect_garbage();
        if self.commands.is_none() {
            return;
        }
        self.prepare_pending();
        let schedule = compile(&mut self.graph, &self.running, self.max_frames);
        let running = Self::running_map(&schedule);
        self.shared.set_latency(schedule.latency);
        if let Some(commands) = &mut self.commands {
            match commands.try_send(Command::Schedule(Box::new(schedule))) {
                Ok(()) => self.running = running,
                Err(Command::Schedule(mut schedule)) => {
                    tracing::error!("engine command queue full, graph change dropped");
                    self.give_back(&mut schedule);
                }
                Err(_) => {}
            }
        }
    }

    fn send(&mut self, command: Command) {
        if let Some(commands) = &mut self.commands
            && commands.try_send(command).is_err()
        {
            tracing::error!("engine command queue full");
        }
    }

    pub fn play(&mut self) {
        if self.lent {
            return;
        }
        // Asked for again while playing, as by a recording, it goes on.
        let on = self.playing() && self.transport.playing && !self.aside;
        self.aside = false;
        self.transport.playing = true;
        if on || !self.hold(0) {
            self.send(Command::Play);
        }
    }

    /// Plays for the user alone, a passage to check: no wait, and not for others to follow.
    pub fn audition(&mut self) {
        if self.lent {
            return;
        }
        self.aside = true;
        self.transport.playing = true;
        self.send(Command::Play);
    }

    /// Stops without the user having asked, as at the end of the song: the others go on.
    pub fn stop_aside(&mut self) {
        self.stop();
        self.aside = true;
    }

    /// What plays or stopped last is of no concern to others.
    pub fn aside(&self) -> bool {
        self.aside
    }

    /// With `on`, playback asked for waits, silent, for a chase to start it: see
    /// [`Self::take_held`].
    pub fn set_held(&mut self, on: bool) {
        self.holds = on;
        if !on {
            self.held = None;
        }
    }

    /// Playback just asked for, once.
    pub fn take_held(&mut self) -> Option<Held> {
        self.held.take()
    }

    fn hold(&mut self, count_in: u64) -> bool {
        if !self.holds || self.commands.is_none() {
            return false;
        }
        // The audio thread may not have moved there yet.
        let located = self
            .located
            .filter(|l| l.1.elapsed() < Duration::from_millis(100));
        self.held = Some(Held {
            position: located.map_or_else(|| self.position(), |l| l.0),
            count_in,
        });
        self.send(Command::Hold);
        true
    }

    /// Plays once the metronome has counted `frames` in, the position held meanwhile.
    pub fn play_after_count_in(&mut self, frames: u64) {
        if self.lent {
            return;
        }
        self.transport.playing = true;
        if !self.hold(frames) {
            self.send(Command::CountIn(frames));
        }
    }

    pub fn stop(&mut self) {
        self.transport.playing = false;
        self.held = None;
        self.aside = false;
        self.send(Command::Stop);
    }

    /// Moves the transport; the effects keep ringing, as when stopping (see [`Self::flush`]).
    pub fn locate(&mut self, position: u64) {
        self.transport.position = position;
        self.located = Some((position, Instant::now()));
        self.send(Command::Locate(position));
        // Playing on from there waits for the others again.
        if self.playing() && self.transport.playing && !self.aside {
            self.hold(0);
        }
    }

    /// Silences what the effects still hold: reverb and delay tails, frozen loops, voices.
    pub fn flush(&mut self) {
        self.send(Command::Flush);
    }

    pub fn set_loop(&mut self, range: Option<(u64, u64)>) {
        self.transport.looping = range;
        self.send(Command::Loop(range));
    }

    pub fn looping(&self) -> Option<(u64, u64)> {
        self.transport.looping
    }

    pub fn set_tempo_map(&mut self, map: TempoMap) {
        self.tempo = Arc::new(map);
        let tempo = Arc::clone(&self.tempo);
        self.send(Command::Tempo(tempo));
    }

    pub fn tempo_map(&self) -> &Arc<TempoMap> {
        &self.tempo
    }

    /// The feed of a stream just started, once.
    pub fn take_sync(&mut self) -> Option<SyncFeed> {
        self.sync.take()
    }

    /// Keeps the transport at the place of another device; `None` lets it go on alone.
    pub fn chase(&mut self, chase: Option<Chase>) {
        self.send(Command::Chase(chase));
    }

    /// Starts recording `targets` into WAV files in `dir`, only inside `punch` if given.
    pub fn start_recording(
        &mut self,
        targets: Vec<TakeTarget>,
        dir: PathBuf,
        punch: Option<(u64, u64)>,
    ) -> Result<Recorder, String> {
        if self.commands.is_none() {
            return Err("no audio stream is running".into());
        }
        let (capture, recorder) = record::start(targets, dir, self.sample_rate, punch)
            .map_err(|e| format!("cannot start recording: {e}"))?;
        self.send(Command::Capture(Some(capture)));
        Ok(recorder)
    }

    /// Replaces the automation played on the audio thread.
    pub fn set_automation(&mut self, set: AutomationSet) {
        self.send(Command::Automation(Box::new(set)));
    }

    /// Copies the hardware inputs `channels` for another thread to read, replacing the
    /// previous tap; `seconds` is how long the reader may wait between reads.
    pub fn open_input_tap(
        &mut self,
        channels: Vec<usize>,
        seconds: f32,
    ) -> Result<InputTap, String> {
        if self.commands.is_none() {
            return Err("no audio stream is running".into());
        }
        let (writer, tap) = crate::tap::open(channels, self.sample_rate, seconds);
        self.send(Command::Tap(Some(writer)));
        Ok(tap)
    }

    pub fn close_input_tap(&mut self) {
        self.send(Command::Tap(None));
    }

    /// Lends the interface to a render whose hardware inserts take `routes`, the transport
    /// stopped: nothing else plays until [`Self::close_bridge`].
    pub fn open_bridge(
        &mut self,
        routes: &[audiostrada_dsp::hardware::Route],
    ) -> Result<Bridge, String> {
        if self.commands.is_none() {
            return Err("no audio stream is running".into());
        }
        self.stop();
        let (end, bridge) = hardware::bridge(routes, self.sample_rate);
        self.lent = true;
        self.send(Command::Bridge(Some(end)));
        Ok(bridge)
    }

    pub fn close_bridge(&mut self) {
        self.lent = false;
        self.stop();
        self.send(Command::Bridge(None));
    }

    /// Stops capturing; the recorder finishes once the capture comes back as garbage.
    pub fn stop_recording(&mut self) {
        self.send(Command::Capture(None));
    }

    pub fn playing(&self) -> bool {
        if self.commands.is_some() {
            self.shared.playing()
        } else {
            self.transport.playing
        }
    }

    pub fn position(&self) -> u64 {
        if self.commands.is_some() {
            self.shared.position()
        } else {
            self.transport.position
        }
    }

    /// Moves processors from a schedule back into the graph.
    fn give_back(&mut self, schedule: &mut Schedule) {
        for (id, processor) in schedule.take_processors() {
            if let Some(spec) = self.graph.nodes.get_mut(&id) {
                spec.processor = Some(processor);
            }
        }
    }

    /// Frees what the audio thread handed back. Call regularly from the UI thread.
    pub fn collect_garbage(&mut self) {
        let Some(garbage) = &mut self.garbage else {
            return;
        };
        // Read first: a schedule returned just before the disconnection is then drained below.
        let disconnected = garbage.is_disconnected();
        let mut returned = Vec::new();
        for item in garbage.drain() {
            match item {
                Garbage::Schedule(schedule) => drop(schedule),
                Garbage::Tempo(tempo) => drop(tempo),
                Garbage::Capture(capture) => drop(capture),
                Garbage::Tap(tap) => drop(tap),
                Garbage::Automation(set) => drop(set),
                Garbage::Bridge(end) => drop(end),
                Garbage::Returned(schedule) => returned.push(schedule),
            }
        }
        for mut schedule in returned {
            self.give_back(&mut schedule);
            self.running.clear();
        }
        if disconnected {
            self.garbage = None;
            self.commands = None;
        }
    }

    /// Creates the real-time processor for a stream; the previous one must have been dropped.
    pub fn processor(&mut self, sample_rate: u32, max_frames: usize) -> EngineProcessor {
        if let Some(position) = self.commands.as_ref().map(|_| self.shared.position()) {
            self.transport.position = position;
        }
        self.collect_garbage();
        if !self.running.is_empty() {
            tracing::warn!("previous engine processor still running; its nodes are reset");
            self.running.clear();
        }
        if sample_rate != self.sample_rate {
            // Positions are in samples: keep the same musical time at the new rate.
            let ratio = f64::from(sample_rate) / f64::from(self.sample_rate);
            let scale = |v: u64| (v as f64 * ratio).round() as u64;
            self.transport.position = scale(self.transport.position);
            self.transport.looping = self.transport.looping.map(|(a, b)| (scale(a), scale(b)));
        }
        self.sample_rate = sample_rate;
        self.max_frames = max_frames.max(1);
        self.prepare_pending();
        let schedule = compile(&mut self.graph, &self.running, self.max_frames);
        self.running = Self::running_map(&schedule);
        self.shared.set_latency(schedule.latency);
        self.shared
            .publish(self.transport.playing, self.transport.position);
        let (commands, commands_rx) = channel(QUEUE_CAPACITY);
        let (garbage_tx, garbage) = channel(QUEUE_CAPACITY);
        self.commands = Some(commands);
        let (sync, feed) = audiostrada_midi::sync::feed(sample_rate);
        self.sync = Some(feed);
        self.garbage = Some(garbage);
        EngineProcessor {
            pool: WorkerPool::new(
                self.config.worker_count(),
                self.config.workers.is_none(),
                std::time::Duration::from_secs_f64(
                    self.max_frames as f64 / f64::from(sample_rate.max(1)),
                ),
            ),
            schedule: Some(Box::new(schedule)),
            commands: commands_rx,
            garbage: garbage_tx,
            transport: self.transport,
            tempo: Arc::clone(&self.tempo),
            shared: Arc::clone(&self.shared),
            sample_rate,
            capture: None,
            tap: None,
            automation: None,
            sync: Some(sync),
            now: None,
            chase: None,
            quiet: false,
            chased: None,
            joining: false,
            astray: 0,
            bridge: None,
            declick: Declick::new(sample_rate),
        }
    }
}

/// How a live stream takes a new graph without a click: its output fades out, the graph is
/// swapped in the silence, then the output fades back in.
struct Declick {
    /// The graph waiting for the silence.
    pending: Option<Box<Schedule>>,
    gain: f32,
    step: f32,
    /// Samples kept silent after a swap, while delay lines fill up again.
    hold: usize,
    /// Feeding a device: offline renders take a new graph at once.
    live: bool,
}

impl Declick {
    /// Fades of 5 ms.
    fn new(sample_rate: u32) -> Self {
        Self {
            pending: None,
            gain: 1.0,
            step: 1.0 / (sample_rate as f32 * 0.005).max(1.0),
            hold: 0,
            live: false,
        }
    }

    /// Ramps the outputs toward silence while a graph waits, keeps them silent while the new
    /// one fills its delay lines, then ramps back to full level.
    fn apply(&mut self, buffers: &mut AudioBuffers<'_>) {
        let target = if self.pending.is_some() { 0.0 } else { 1.0 };
        if self.gain == target && self.hold == 0 {
            return;
        }
        let step = if target > self.gain {
            self.step
        } else {
            -self.step
        };
        let (start, held) = (self.gain, self.hold);
        for channel in 0..buffers.output_channels() {
            let (mut gain, mut hold) = (start, held);
            for sample in buffers.output(channel) {
                if hold > 0 {
                    hold -= 1;
                } else {
                    gain = (gain + step).clamp(0.0, 1.0);
                }
                *sample *= gain;
            }
        }
        let frames = buffers.frames();
        let moving = frames.saturating_sub(held);
        self.hold = held.saturating_sub(frames);
        self.gain = (start + step * moving as f32).clamp(0.0, 1.0);
    }
}

pub struct EngineProcessor {
    pool: WorkerPool,
    schedule: Option<Box<Schedule>>,
    commands: Receiver<Command>,
    garbage: Sender<Garbage>,
    transport: Transport,
    tempo: Arc<TempoMap>,
    shared: Arc<EngineShared>,
    sample_rate: u32,
    capture: Option<Box<Capture>>,
    tap: Option<Box<TapWriter>>,
    automation: Option<Box<AutomationSet>>,
    /// Tells the MIDI thread where the song is.
    sync: Option<SyncTap>,
    /// When the device asked for the block being played.
    now: Option<Instant>,
    chase: Option<Chase>,
    /// The count under way is a wait, without clicks.
    quiet: bool,
    /// The start already obeyed.
    /// The start and the move obeyed.
    chased: Option<(u64, u64)>,
    /// Played by hand while led: the leader's place is gone to first.
    joining: bool,
    /// Frames spent away from the leader's place.
    astray: u64,
    /// The interface is lent to a render: the project waits.
    bridge: Option<Box<BridgeEnd>>,
    declick: Declick,
}

impl std::fmt::Debug for EngineProcessor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineProcessor")
            .field("transport", &self.transport)
            .finish_non_exhaustive()
    }
}

impl EngineProcessor {
    /// Moves the transport at once, for an offline render skipping what it does not keep.
    pub fn locate(&mut self, position: u64) {
        self.transport.position = position;
    }

    /// The bridge has not got the next `frames` of the render yet.
    #[cfg(test)]
    pub(crate) fn bridge_starves(&self, frames: usize) -> bool {
        self.bridge.as_ref().is_some_and(|b| b.starves(frames))
    }

    /// Puts the worker threads of a render behind everything else, the audio first.
    pub fn lower_workers(&self) {
        self.pool.lower();
    }

    /// The worker threads take part (the graph is heavy, or their count was set).
    pub fn parallel(&self) -> bool {
        self.pool.parallel()
    }

    fn discard(&mut self, item: Garbage) {
        if let Err(item) = self.garbage.try_send(item) {
            // Last resort when the UI stopped collecting: free here rather than leak.
            permit_alloc(|| drop(item));
        }
    }

    fn take_schedule(&mut self, mut schedule: Box<Schedule>) {
        if let Some(mut old) = self.schedule.take() {
            let warmup = schedule.adopt(&mut old);
            if self.declick.live {
                self.declick.hold = warmup;
            }
            self.discard(Garbage::Schedule(old));
        }
        self.schedule = Some(schedule);
    }

    fn handle_commands(&mut self) {
        // A graph waiting for the silence holds back the commands sent after it.
        if self.declick.pending.is_some() {
            if self.declick.gain > 0.0 && self.bridge.is_none() {
                return;
            }
            if let Some(schedule) = self.declick.pending.take() {
                self.take_schedule(schedule);
            }
        }
        while let Some(command) = self.commands.try_recv() {
            match command {
                Command::Schedule(schedule) => {
                    if self.declick.live
                        && self.declick.gain > 0.0
                        && self.schedule.is_some()
                        && self.bridge.is_none()
                    {
                        self.declick.pending = Some(schedule);
                        return;
                    }
                    self.take_schedule(schedule);
                }
                Command::Play => {
                    self.joining = self.chase.is_some() && !self.transport.playing;
                    self.transport.playing = true;
                }
                Command::Hold => {
                    self.transport.playing = true;
                    self.transport.count = Some((u64::MAX, u64::MAX));
                    self.quiet = true;
                    self.joining = false;
                }
                Command::CountIn(frames) => {
                    self.joining = self.chase.is_some() && !self.transport.playing;
                    self.transport.playing = true;
                    self.transport.count = (frames > 0).then_some((frames, frames));
                    self.quiet = false;
                }
                Command::Stop => {
                    self.transport.playing = false;
                    self.transport.count = None;
                }
                Command::Locate(position) => self.transport.position = position,
                Command::Flush => {
                    if let Some(schedule) = &mut self.schedule {
                        schedule.nodes.iter_mut().for_each(|n| n.reset());
                    }
                }
                Command::Loop(range) => self.transport.looping = range,
                Command::Tempo(tempo) => {
                    let old = std::mem::replace(&mut self.tempo, tempo);
                    self.discard(Garbage::Tempo(old));
                }
                Command::Automation(set) => {
                    if let Some(old) = self.automation.replace(set) {
                        self.discard(Garbage::Automation(old));
                    }
                }
                Command::Capture(capture) => {
                    if let Some(old) = std::mem::replace(&mut self.capture, capture) {
                        self.discard(Garbage::Capture(old));
                    }
                }
                Command::Chase(chase) => {
                    self.chase = chase;
                    if chase.is_none() && self.quiet {
                        self.transport.count = None;
                    }
                    if chase.is_none() {
                        self.chased = None;
                        self.joining = false;
                    }
                }
                Command::Bridge(end) => {
                    // Back to the project from silence.
                    self.declick.gain = 0.0;
                    if let Some(old) = std::mem::replace(&mut self.bridge, end) {
                        self.discard(Garbage::Bridge(old));
                    }
                }
                Command::Tap(tap) => {
                    if let Some(old) = std::mem::replace(&mut self.tap, tap) {
                        self.discard(Garbage::Tap(old));
                    }
                }
            }
        }
    }

    /// Starts with the leader and stays at its place, what is heard and not what is computed.
    fn keep_up(&mut self, now: Instant, frames: usize, latency: u32) {
        let Some(chase) = self.chase else {
            return;
        };
        let rate = f64::from(self.sample_rate);
        let since = if now >= chase.at {
            (now - chase.at).as_secs_f64()
        } else {
            -(chase.at - now).as_secs_f64()
        };
        let mut place = chase.position + since * rate + f64::from(latency);
        if chase.launch.is_some()
            && let Some((start, end)) = self.transport.looping
        {
            let (start, end) = (start as f64, end as f64);
            if chase.position < end && start < end && place >= end {
                place = start + (place - start) % (end - start);
            }
        }
        let joining = std::mem::take(&mut self.joining);
        let started = self.chased.is_none_or(|c| c.0 != chase.start);
        let moved = self.chased.is_some_and(|c| c.1 != chase.moved);
        // A take under way is never cut: only one just starting goes to the leader's place.
        let taking = self.capture.is_some()
            && self.transport.playing
            && self.transport.count.is_none()
            && !joining;
        self.chased = Some((chase.start, chase.moved));
        if !taking && (joining || started || moved && self.transport.playing) {
            self.transport.playing = true;
            self.transport.count = None;
            if let Some(launch) = chase.launch
                && place < launch.from
            {
                let left = (launch.from - place).round().max(1.0) as u64;
                // The bars counted end where playing starts.
                let total = launch.click.map_or(left, |bar| {
                    let bar = bar.max(1.0);
                    ((left as f64 / bar).ceil() * bar).round().max(left as f64) as u64
                });
                self.transport.count = Some((left, total));
                self.quiet = launch.click.is_none();
                place = launch.from;
            }
        } else if self.transport.count.is_some() {
            return;
        } else if !self.transport.playing
            || (place.max(0.0) - self.transport.position as f64).abs() < CLOSE * rate
        {
            self.astray = 0;
            return;
        } else if taking {
            return;
        } else {
            self.astray += frames as u64;
            if (self.astray as f64) < PATIENCE * rate {
                return;
            }
        }
        self.astray = 0;
        self.transport.position = place.max(0.0) as u64;
    }

    /// Processes one block; usable directly for offline rendering.
    pub fn render(&mut self, buffers: &mut AudioBuffers<'_>) {
        let _flush = audiostrada_rt::NoDenormals::new();
        self.handle_commands();
        buffers.clear_outputs();
        let now = self.now.take();
        if let Some(bridge) = &mut self.bridge {
            bridge.exchange(buffers);
            self.shared
                .publish(self.transport.playing, self.transport.position);
            return;
        }
        if let Some(now) = now {
            self.shared.set_block(buffers.frames() as u32);
            // Heard once the graph and the device's own block went through.
            let latency = self.shared.latency() + buffers.frames() as u32;
            self.keep_up(now, buffers.frames(), latency);
            if let Some(sync) = &mut self.sync {
                sync.block(now, buffers.frames(), latency);
            }
        }
        let Some(schedule) = self.schedule.as_deref_mut() else {
            return;
        };
        // The leader has the loops, if any.
        let looping = self.transport.looping;
        let quiet = self.quiet;
        if self.chase.is_some_and(|c| c.launch.is_none()) {
            self.transport.looping = None;
        }
        let heard_loop = self.transport.looping;
        let mut sync = self.sync.as_mut().filter(|_| now.is_some());
        let (pool, tempo, sample_rate, playing, capture, tap, automation) = (
            &mut self.pool,
            &self.tempo,
            self.sample_rate,
            self.transport.playing,
            &mut self.capture,
            &mut self.tap,
            self.automation.as_deref(),
        );
        self.transport
            .advance(buffers.frames(), schedule.max_frames, |segment| {
                // Counting in, nothing moves but the clicks.
                let playing = playing && segment.counted.is_none();
                if let Some(sync) = &mut sync {
                    sync.stretch(segment.offset, segment.position, playing, heard_loop);
                }
                if let Some(automation) = automation {
                    automation.apply(segment.position);
                }
                if playing && let Some(capture) = capture.as_deref_mut() {
                    capture.write(buffers, segment.offset, segment.frames, segment.position);
                }
                if let Some(tap) = tap.as_deref_mut() {
                    let (offset, frames) = (segment.offset, segment.frames);
                    tap.write(buffers, offset, frames, segment.position, playing);
                }
                let beat = tempo.sample_to_beat(segment.position, sample_rate);
                let bbt = tempo.beat_to_bbt(beat);
                let signature = tempo.signature_at_beat(beat);
                let unit = 4.0 / f64::from(signature.denominator.max(1));
                let beat_start =
                    tempo.bbt_to_beat(audiostrada_core::tempo::BarBeatTick { tick: 0, ..bbt });
                let bpm = tempo.bpm_at_beat(beat);
                let bar = match segment.counted {
                    // Whole bars at the tempo where playing starts, from the first beat.
                    Some(counted) => {
                        let units = counted as f64 / (f64::from(sample_rate) * 60.0 / bpm * unit);
                        crate::BarPosition {
                            beat: (units.floor() as u32 % signature.numerator.max(1)) + 1,
                            fraction: units.fract(),
                            beats_per_bar: signature.numerator.max(1),
                            unit,
                        }
                    }
                    None => crate::BarPosition {
                        beat: bbt.beat,
                        fraction: ((beat - beat_start) / unit).clamp(0.0, 1.0),
                        beats_per_bar: signature.numerator.max(1),
                        unit,
                    },
                };
                let transport = TransportInfo {
                    playing,
                    position: segment.position,
                    sample_rate,
                    beat,
                    bpm,
                    bar,
                    counting: segment.counted.is_some() && !quiet,
                };
                pool.run(
                    schedule,
                    buffers,
                    segment.offset,
                    segment.frames,
                    &transport,
                );
            });
        self.transport.looping = looping;
        self.shared
            .publish(self.transport.playing, self.transport.position);
    }
}

impl AudioCallback for EngineProcessor {
    fn process(&mut self, buffers: &mut AudioBuffers<'_>, _time: &CallbackTime) {
        self.declick.live = true;
        self.now = Some(Instant::now());
        self.render(buffers);
        if self.bridge.is_some() {
            return;
        }
        self.declick.apply(buffers);
        if crate::evaluation::active() {
            let frames = buffers.frames();
            crate::evaluation::apply(
                buffers,
                frames,
                crate::evaluation::session(),
                self.sample_rate,
            );
        }
    }
}

impl Drop for EngineProcessor {
    fn drop(&mut self) {
        self.declick.gain = 0.0;
        self.handle_commands();
        if let Some(schedule) = self.schedule.take() {
            let _ = self.garbage.try_send(Garbage::Returned(schedule));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use audiostrada_io::ChannelBuffers;
    use audiostrada_midi::follow::{Follower, Place, Source};
    use audiostrada_midi::sync::{FrameRate, Leader, Port as SyncPort};

    use super::*;

    const RATE: u32 = 48_000;
    const BLOCK: usize = 128;

    type Script<'a> = &'a [(f64, fn(&mut Engine))];

    /// An engine led by another through MIDI, both stepped on the same made-up clock; how far
    /// apart they are, in milliseconds, checked every 100 ms from `after` seconds.
    fn led(source: Source, after: f64, script: Script<'_>) -> Vec<f64> {
        let new = || {
            let mut engine = Engine::new(EngineConfig { workers: Some(0) });
            let mut processor = engine.processor(RATE, BLOCK);
            processor.render(&mut ChannelBuffers::new(0, 2, BLOCK).buffers(BLOCK));
            (engine, processor)
        };
        let ((mut first, mut one), (mut second, mut two)) = (new(), new());
        let mut leader = Leader::default();
        leader.set_feed(first.take_sync().unwrap());
        leader.set_tempo(Arc::clone(first.tempo_map()));
        let port = SyncPort {
            name: "out".into(),
            clock: source == Source::Clock,
            timecode: source == Source::Timecode,
            offset_ms: 0.0,
        };
        leader.set_ports(&[port], FrameRate::Drop, &mut |_, _| {});
        let follower = Follower::new(source);
        let mut storage = ChannelBuffers::new(0, 2, BLOCK);
        let mut script = script.iter().peekable();
        let begun = Instant::now();
        let mut apart = Vec::new();
        let mut following = false;
        for block in 0..(6.0 * f64::from(RATE)) as u64 / BLOCK as u64 {
            let t = (block * BLOCK as u64) as f64 / f64::from(RATE);
            let now = begun + Duration::from_secs_f64(t);
            if let Some((_, change)) = script.next_if(|s| s.0 <= t) {
                change(&mut first);
            }
            for (processor, late) in [(&mut one, 0), (&mut two, 700)] {
                processor.now = Some(now + Duration::from_micros(late));
                processor.render(&mut storage.buffers(BLOCK));
            }
            leader.step(now, &mut |_, m| follower.message(m, now));
            // The interface looks sixty times a second.
            if block % 6 == 0 {
                let status = follower.status(now);
                if let Some(line) = status.line {
                    let seconds = match line.place {
                        Place::Beat(beat) => second.tempo_map().beat_to_seconds(beat),
                        Place::Seconds(s) => s,
                    };
                    second.chase(Some(Chase {
                        position: seconds * f64::from(RATE),
                        at: line.at,
                        start: line.start,
                        launch: None,
                        moved: 0,
                    }));
                } else if following {
                    second.chase(None);
                    second.stop();
                }
                following = status.line.is_some();
            }
            if t >= after && block % 38 == 0 {
                assert_eq!(one.transport.playing, two.transport.playing, "at {t}");
                if one.transport.playing {
                    let samples = two.transport.position as f64 - one.transport.position as f64;
                    apart.push(samples / f64::from(RATE) * 1000.0);
                }
            }
        }
        apart
    }

    #[test]
    fn an_engine_follows_the_clock_of_another() {
        let apart = led(
            Source::Clock,
            1.3,
            &[(1.0, |e| {
                e.locate(48_000);
                e.play();
            })],
        );
        assert!(apart.len() > 40);
        assert!(apart.iter().all(|ms| ms.abs() < 8.0), "{apart:?}");
    }

    #[test]
    fn an_engine_follows_the_timecode_of_another_through_a_jump() {
        let apart = led(Source::Timecode, 1.4, &[(1.0, |e| e.play())]);
        assert!(apart.len() > 40);
        assert!(apart.iter().all(|ms| ms.abs() < 8.0), "{apart:?}");
        // A jump ahead at 3 s: together again soon after.
        let apart = led(
            Source::Timecode,
            3.5,
            &[(1.0, |e| e.play()), (3.0, |e| e.locate(48_000 * 100))],
        );
        assert!(apart.iter().all(|ms| ms.abs() < 8.0), "{apart:?}");
    }

    #[test]
    fn a_stop_by_hand_is_not_undone_by_the_leader() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let mut processor = engine.processor(RATE, BLOCK);
        let mut storage = ChannelBuffers::new(0, 2, BLOCK);
        let at = Instant::now();
        let mut block = |engine: &mut Engine, start: u64| {
            engine.chase(Some(Chase {
                position: 0.0,
                at,
                start,
                launch: None,
                moved: 0,
            }));
            processor.now = Some(at);
            processor.render(&mut storage.buffers(BLOCK));
            processor.transport.playing
        };
        assert!(block(&mut engine, 1));
        engine.stop();
        assert!(!block(&mut engine, 1));
        assert!(!block(&mut engine, 1));
        assert!(block(&mut engine, 2), "its next start is obeyed");
    }

    /// Plays with others from `position`, `wait` frames later; the transport after each of
    /// `blocks` blocks of 256 frames.
    fn launched(
        engine: &mut Engine,
        wait: f64,
        click: Option<f64>,
        blocks: usize,
    ) -> Vec<Transport> {
        let mut processor = engine.processor(RATE, BLOCK);
        let mut storage = ChannelBuffers::new(0, 2, BLOCK);
        engine.set_held(true);
        engine.locate(4_800);
        engine.play();
        let held = engine.take_held().expect("asked to play");
        assert_eq!((held.position, engine.take_held()), (4_800, None));
        let dir = audiostrada_core::scratch::dir("launched-take");
        let _recorder = engine.start_recording(Vec::new(), dir, None).unwrap();
        let at = Instant::now();
        let mut heard = Vec::new();
        for i in 0..blocks {
            if i == 4 {
                engine.chase(Some(Chase {
                    position: 4_800.0 - wait - BLOCK as f64,
                    at: at + Duration::from_secs_f64((4 * BLOCK) as f64 / f64::from(RATE)),
                    start: 1,
                    moved: 0,
                    launch: Some(Launch {
                        from: 4_800.0,
                        click,
                    }),
                }));
            }
            processor.now =
                Some(at + Duration::from_secs_f64((i * BLOCK) as f64 / f64::from(RATE)));
            processor.render(&mut storage.buffers(BLOCK));
            heard.push(processor.transport);
        }
        heard
    }

    #[test]
    fn playing_with_others_starts_on_the_beat_to_the_sample() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let heard = launched(&mut engine, 1_000.0, Some(700.0), 40);
        assert!(heard[..4].iter().all(|t| t.position == 4_800 && t.playing));
        // Counted by whole bars that end at the start.
        let (left, total) = heard[4].count.unwrap();
        assert!((left as i64 + BLOCK as i64 - 1_000).abs() <= 1 && total == 1_400);
        let after = (40 - 4) * BLOCK as i64 - 1_000;
        assert!((heard[39].position as i64 - 4_800 - after).abs() <= 1);
    }

    #[test]
    fn playing_with_others_keeps_the_loop() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        engine.set_loop(Some((4_800, 9_600)));
        let heard = launched(&mut engine, 0.0, None, 200);
        assert!(heard.iter().all(|t| (4_800..9_600).contains(&t.position)));
        let played = (200 - 4) * BLOCK as i64;
        let place = 4_800 + played % 4_800;
        assert!((heard[199].position as i64 - place).abs() <= 1);
    }

    #[test]
    fn a_passage_checked_and_a_recording_on_the_fly_do_not_wait() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let mut processor = engine.processor(RATE, BLOCK);
        let mut storage = ChannelBuffers::new(0, 2, BLOCK);
        engine.set_held(true);
        engine.audition();
        processor.render(&mut storage.buffers(BLOCK));
        assert_eq!(processor.transport.position, BLOCK as u64);
        assert!(engine.take_held().is_none() && engine.aside());
        engine.stop();
        processor.render(&mut storage.buffers(BLOCK));
        engine.play();
        assert!(engine.take_held().is_some());
        engine.chase(None);
        processor.render(&mut storage.buffers(BLOCK));
        // Playing: Record plays on.
        engine.play();
        assert!(engine.take_held().is_none());
        processor.render(&mut storage.buffers(BLOCK));
        assert_eq!(processor.transport.position, 3 * BLOCK as u64);
    }

    #[test]
    fn a_wait_let_go_plays_at_once() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let mut processor = engine.processor(RATE, BLOCK);
        let mut storage = ChannelBuffers::new(0, 2, BLOCK);
        engine.set_held(true);
        engine.play();
        processor.render(&mut storage.buffers(BLOCK));
        assert_eq!(processor.transport.position, 0);
        engine.chase(None);
        processor.render(&mut storage.buffers(BLOCK));
        assert_eq!(processor.transport.position, BLOCK as u64);
    }

    /// Position, start and move of a chase.
    type Led = Option<(f64, u64, u64)>;

    /// A processor led by hand: each call renders a block and gives the position after it.
    fn chased(engine: &mut Engine) -> impl FnMut(&mut Engine, Led) -> (bool, u64) + use<> {
        let mut processor = engine.processor(RATE, BLOCK);
        let mut storage = ChannelBuffers::new(0, 2, BLOCK);
        let at = Instant::now();
        move |engine, chase| {
            engine.chase(chase.map(|(position, start, moved)| Chase {
                position,
                at,
                start,
                moved,
                launch: None,
            }));
            processor.now = Some(at);
            processor.render(&mut storage.buffers(BLOCK));
            (processor.transport.playing, processor.transport.position)
        }
    }

    #[test]
    fn a_signal_back_after_a_gap_is_followed_again() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let mut block = chased(&mut engine);
        assert!(block(&mut engine, Some((0.0, 7, 0))).0);
        engine.stop();
        assert!(!block(&mut engine, None).0);
        assert!(block(&mut engine, Some((9_000.0, 7, 0))).0);
    }

    #[test]
    fn played_again_by_hand_the_song_joins_its_leader_at_once() {
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let mut block = chased(&mut engine);
        block(&mut engine, Some((0.0, 1, 0)));
        engine.stop();
        block(&mut engine, Some((0.0, 1, 0)));
        engine.play();
        let (_, position) = block(&mut engine, Some((90_000.0, 1, 0)));
        assert!(position.abs_diff(90_000) < 1_000, "{position}");
        // A new tempo moved the song: gone to at once too.
        let (_, position) = block(&mut engine, Some((70_000.0, 1, 1)));
        assert!(position.abs_diff(70_000) < 1_000, "{position}");
    }

    #[test]
    fn a_take_is_not_moved_once_it_records_but_starts_with_the_leader() {
        let dir = audiostrada_core::scratch::dir("led-take");
        let mut engine = Engine::new(EngineConfig { workers: Some(0) });
        let mut block = chased(&mut engine);
        block(&mut engine, Some((0.0, 1, 0)));
        engine.stop();
        block(&mut engine, Some((0.0, 1, 0)));
        let _recorder = engine.start_recording(Vec::new(), dir, None).unwrap();
        engine.play();
        let (_, position) = block(&mut engine, Some((90_000.0, 1, 0)));
        assert!(position.abs_diff(90_000) < 1_000, "{position}");
        // The leader goes round its loop.
        let (_, position) = block(&mut engine, Some((0.0, 2, 0)));
        assert!(position > 90_000, "{position}");
    }
}
