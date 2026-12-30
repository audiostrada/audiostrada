//! Offline rendering of a project, faster than real time: a separate player renders block by
//! block when asked, measuring the peak and the integrated loudness on the way.

use std::collections::HashMap;

use audiostrada_core::routing::{self, Channel};
use audiostrada_core::{InsertId, Project, ProjectPaths, base64};
use audiostrada_io::ChannelBuffers;
use audiostrada_media::AudioData;
use audiostrada_plugins::scan::Database;

use crate::evaluation;
use crate::hardware::{self, Bridge};
use crate::loudness::LoudnessAnalyzer;
use crate::media::MediaPool;
use crate::project::ProjectPlayer;
use crate::{EngineConfig, EngineProcessor};

/// Offline blocks are long: the workers then have enough to do to be worth waking.
const BLOCK: usize = 4096;
/// Shorter through the interface, which waits for them.
const BRIDGED_BLOCK: usize = 1024;
/// Blocks given at most to plugins activated again before a render: one is enough, more when
/// one of them asks for it again.
const RESTART_BLOCKS: usize = 8;

/// A render in progress.
#[derive(Debug)]
pub struct OfflineRender {
    player: ProjectPlayer,
    worker: RenderWorker,
    /// First project sample rendered.
    start: u64,
}

/// The computing part of a render, which can run on any thread (see [`OfflineRender::split`]).
#[derive(Debug)]
pub struct RenderWorker {
    processor: EngineProcessor,
    storage: ChannelBuffers,
    /// What is rendered and kept (engine samples from the start, sorted): everything, or
    /// parts between which the transport jumps.
    spans: Vec<(u64, u64)>,
    /// The span being rendered, and the frames rendered of it, latency included.
    span: usize,
    at: u64,
    /// How late the audio comes out, its effects' delays compensated: as much is dropped at
    /// the start of each span, and rendered past its end.
    latency: u64,
    rendered: u64,
    channels: [Vec<f32>; 2],
    loudness: LoudnessAnalyzer,
    peak: f32,
    rate: u32,
    /// Off for a render only measured, never heard nor written.
    evaluated: bool,
    /// The transport's position at the start, engine samples.
    origin: u64,
    /// The interface, lent for the hardware inserts.
    bridge: Option<Bridge>,
    broken: bool,
}

/// What a render of a project starts from (see [`OfflineRender::ready`]): its player, whose
/// plugins are slow to load for some, and what computes. Either new, the plugins loading
/// meanwhile, or left by an earlier render.
#[derive(Debug)]
pub struct KeptRender {
    // Dropped first: the audio side of the plugins goes before them.
    idle: IdleWorker,
    player: ProjectPlayer,
    states: PluginStates,
    /// An earlier render went through it.
    used: bool,
}

/// The computing part between two renders.
#[derive(Debug)]
pub struct IdleWorker {
    processor: EngineProcessor,
    storage: ChannelBuffers,
}

/// The plugins' saved states, as a project gives them.
type PluginStates = HashMap<InsertId, (Channel, String)>;

fn plugin_states(project: &Project) -> PluginStates {
    let tracks = project.tracks.iter().flat_map(|t| {
        let clips = t.clips.iter().map(|c| (Channel::Clip(c.id), &c.inserts));
        clips.chain([(Channel::Track(t.id), &t.inserts)])
    });
    tracks
        .chain([(Channel::Master, &project.master.inserts)])
        .flat_map(|(channel, inserts)| {
            routing::flatten(inserts)
                .into_iter()
                .filter_map(move |i| Some((i.id, (channel, i.state.clone()?))))
        })
        .collect()
}

impl KeptRender {
    /// What an earlier render of `project` leaves.
    pub fn new(player: ProjectPlayer, idle: IdleWorker, project: &Project) -> Self {
        Self {
            idle,
            player,
            states: plugin_states(project),
            used: true,
        }
    }

    /// For a first render of `project`, at `rate`: its plugins load on other threads, where
    /// they can, until [`KeptRender::loaded`]. `background`: a render measured while the music
    /// plays (see [`OfflineRender::in_background`]).
    pub fn loading(project: &Project, rate: u32, plugins: Database, background: bool) -> Self {
        let mut kept = Self::empty(rate, plugins, if background { 1 } else { every_core() });
        if background {
            kept.idle.processor.lower_workers();
        }
        kept.states = plugin_states(project);
        kept.player.load_ahead(project);
        kept
    }

    fn empty(rate: u32, plugins: Database, workers: usize) -> Self {
        let mut player = ProjectPlayer::new(EngineConfig {
            workers: Some(workers),
        });
        player.set_offline(true);
        player.set_plugins(plugins);
        let processor = player.processor(rate, BLOCK);
        Self {
            idle: IdleWorker {
                processor,
                storage: ChannelBuffers::new(0, 2, BLOCK),
            },
            player,
            states: PluginStates::new(),
            used: false,
        }
    }

    /// For the next render, of `project`: the plugins it has since load as in
    /// [`KeptRender::loading`].
    pub fn load_new(&mut self, project: &Project) {
        self.player.load_ahead(project);
    }

    /// Whether its plugins are loaded: a render started before would wait for them.
    pub fn loaded(&self) -> bool {
        !self.player.loading_ahead()
    }

    /// Whether a render of what `media` holds, with these plugins, can go on from this one.
    pub fn fits(&self, media: &MediaPool, plugins: &Database) -> bool {
        self.player.engine().sample_rate() == media.rate() && self.player.plugins() == plugins
    }

    /// Keeps the plugins going between two renders; call regularly.
    pub fn update(&mut self) {
        self.player.update();
    }
}

/// The worker threads of a render nothing waits beside: every core, whatever the load, as it
/// is not bound to real time.
fn every_core() -> usize {
    std::thread::available_parallelism()
        .map_or(0, |n| n.get().saturating_sub(1))
        .min(7)
}

/// The rendered audio and its measurements.
#[derive(Debug)]
pub struct Rendered {
    pub audio: AudioData,
    pub peak: f32,
    /// Integrated loudness in LUFS, `None` for silence.
    pub loudness: Option<f64>,
}

impl OfflineRender {
    /// Renders `project` from `start` to `end` (project samples) plus `tail` seconds, at the
    /// rate of `media`.
    pub fn new(
        project: &Project,
        paths: Option<&ProjectPaths>,
        media: &MediaPool,
        plugins: Database,
        start: u64,
        end: u64,
        tail: f64,
    ) -> Self {
        let sources = (paths, media, plugins);
        Self::with_workers(project, sources, (start, end, tail), every_core(), None)
    }

    /// As [`OfflineRender::new`] over (start, end, tail), the hardware inserts of the project
    /// played through the interface `bridge` is lent from, at the device's pace.
    pub fn with_bridge(
        project: &Project,
        paths: Option<&ProjectPaths>,
        media: &MediaPool,
        plugins: Database,
        range: (u64, u64, f64),
        bridge: Option<Bridge>,
    ) -> Self {
        let sources = (paths, media, plugins);
        Self::with_workers(project, sources, range, every_core(), bridge)
    }

    /// A render measured while the music plays: one worker thread, behind the audio (the
    /// thread rendering it is lowered by its caller, see `audiostrada_rt::thread`).
    pub fn in_background(
        project: &Project,
        paths: Option<&ProjectPaths>,
        media: &MediaPool,
        plugins: Database,
        start: u64,
        end: u64,
    ) -> Self {
        let sources = (paths, media, plugins);
        let render = Self::with_workers(project, sources, (start, end, 0.0), 1, None);
        render.worker.processor.lower_workers();
        render.measured_only()
    }

    fn with_workers(
        project: &Project,
        (paths, media, plugins): (Option<&ProjectPaths>, &MediaPool, Database),
        (start, end, tail): (u64, u64, f64),
        workers: usize,
        bridge: Option<Bridge>,
    ) -> Self {
        let kept = KeptRender::empty(media.rate(), plugins, workers);
        Self::ready(kept, project, (paths, media), (start, end, tail), bridge)
    }

    /// As [`OfflineRender::with_bridge`], from `kept`: new, its plugins loaded meanwhile, or
    /// left by an earlier render of the project, of which only what changed since is made
    /// again, the plugins left as they are.
    pub fn ready(
        kept: KeptRender,
        project: &Project,
        (paths, media): (Option<&ProjectPaths>, &MediaPool),
        (start, end, tail): (u64, u64, f64),
        bridge: Option<Bridge>,
    ) -> Self {
        let rate = media.rate();
        let KeptRender {
            mut idle,
            mut player,
            states,
            used,
        } = kept;
        if let Some(bridge) = &bridge {
            player.set_bridged(hardware::hold(rate));
            let (inputs, outputs) = bridge.width();
            idle.storage = ChannelBuffers::new(inputs, outputs.max(2), BLOCK);
        }
        let mut project = project.clone();
        project.loop_range = None;
        player.sync(&project, paths, media);
        // Plugins activated again in place (see `ProjectPlayer::restarting`): the graph without
        // them goes through what computes, which lets go of them.
        for _ in 0..RESTART_BLOCKS {
            if !player.restarting() {
                break;
            }
            let mut buffers = idle.storage.buffers(BLOCK);
            idle.processor.render(&mut buffers);
            player.update();
            player.sync(&project, paths, media);
        }
        if used {
            // Plugins changed from their own window since.
            for (id, (channel, state)) in plugin_states(&project) {
                if states.get(&id).is_some_and(|(_, was)| *was != state)
                    && let Some(plugin) = player.plugin(channel, id)
                    && let Some(data) = base64::decode(&state)
                {
                    plugin.load_state(&data);
                }
            }
            // What the effects still hold of the last render.
            player.engine_mut().flush();
        }
        player.locate(start);
        player.engine_mut().play();
        let total =
            player.to_engine(end.saturating_sub(start)) + (tail.max(0.0) * f64::from(rate)) as u64;
        let origin = player.to_engine(start);
        let latency = u64::from(player.engine().shared().latency());
        Self {
            player,
            worker: RenderWorker {
                processor: idle.processor,
                storage: idle.storage,
                spans: if total > 0 {
                    vec![(0, total)]
                } else {
                    Vec::new()
                },
                span: 0,
                at: 0,
                latency,
                rendered: 0,
                channels: [Vec::new(), Vec::new()],
                loudness: LoudnessAnalyzer::new(rate),
                peak: 0.0,
                rate,
                evaluated: true,
                origin,
                bridge,
                broken: false,
            },
            start,
        }
    }

    /// A render to measure only: its audio is never heard nor written, so the evaluation's
    /// dropouts would only falsify the figures.
    pub fn measured_only(mut self) -> Self {
        self.worker.evaluated = false;
        self
    }

    /// Keeps only what plays within `spans` (project samples, sorted, apart): a project's long
    /// gaps are rendered but never held in memory, and the render stops after the last span.
    pub fn keeping(mut self, spans: &[(u64, u64)]) -> Self {
        let w = &mut self.worker;
        let total = w.spans.last().map_or(0, |s| s.1);
        w.spans = spans
            .iter()
            .map(|&(a, b)| {
                let a = self.player.to_engine(a.saturating_sub(self.start));
                let b = self.player.to_engine(b.saturating_sub(self.start));
                (a.min(total), b.min(total))
            })
            .filter(|(a, b)| b > a)
            .collect();
        self
    }

    /// Renders up to `frames` more frames; true once everything is rendered.
    pub fn render(&mut self, frames: u64) -> bool {
        let done = self.worker.render(frames);
        self.player.update();
        done
    }

    pub fn finish(self) -> Rendered {
        self.worker.finish()
    }

    /// Splits the render: the worker computes on another thread while the player, which
    /// holds the plugins, stays on this one and is updated (`ProjectPlayer::update`) until
    /// the worker is done.
    pub fn split(self) -> (ProjectPlayer, RenderWorker) {
        (self.player, self.worker)
    }
}

impl RenderWorker {
    /// Renders up to `frames` more frames; true once everything is rendered.
    pub fn render(&mut self, frames: u64) -> bool {
        if self.rendered == 0 && self.channels[0].capacity() == 0 {
            let kept: u64 = self.spans.iter().map(|(a, b)| b - a).sum();
            for c in &mut self.channels {
                c.reserve_exact(kept as usize);
            }
        }
        let mut left = frames;
        while left > 0
            && let Some(&(a, b)) = self.spans.get(self.span)
        {
            // On to the next span, the silence between left unrendered.
            if self.at == 0 && a > 0 {
                self.processor.locate(self.origin + a);
            }
            // A block is dropped or kept whole.
            let early = self.at < self.latency;
            let length = b - a + self.latency;
            let until = if early { self.latency } else { length };
            let block = if self.bridge.is_some() {
                BRIDGED_BLOCK
            } else {
                BLOCK
            };
            let n = (until - self.at).min(left).min(block as u64) as usize;
            let storage = &mut self.storage;
            if let Some(bridge) = &mut self.bridge
                && bridge
                    .receive(n, |ch, i, x| storage.input_mut(ch)[i] = x)
                    .is_err()
            {
                self.broken = true;
                return true;
            }
            let mut buffers = storage.buffers(n);
            self.processor.render(&mut buffers);
            if let Some(bridge) = &mut self.bridge
                && bridge.send(n, |ch, i| storage.output(ch)[i]).is_err()
            {
                self.broken = true;
                return true;
            }
            let mut buffers = storage.buffers(n);
            if !early {
                let time = (a + self.at - self.latency) as f64 / f64::from(self.rate);
                if self.evaluated
                    && let Some(t) = evaluation::export_clock(time)
                {
                    evaluation::apply(&mut buffers, n, t, self.rate);
                }
                let (l, r) = (&self.storage.output(0)[..n], &self.storage.output(1)[..n]);
                self.peak = l.iter().chain(r).fold(self.peak, |p, s| p.max(s.abs()));
                self.loudness.push(l, r);
                self.channels[0].extend_from_slice(l);
                self.channels[1].extend_from_slice(r);
            }
            left -= n as u64;
            self.at += n as u64;
            self.rendered += n as u64;
            if self.at == length {
                self.span += 1;
                self.at = 0;
            }
        }
        self.span >= self.spans.len()
    }

    /// The interface stopped, or the render could not keep up with it: what was rendered is
    /// not to be kept.
    pub fn broken(&self) -> bool {
        self.broken
    }

    /// Fraction rendered, 0 to 1.
    pub fn progress(&self) -> f32 {
        let total: u64 = self.spans.iter().map(|(a, b)| b - a + self.latency).sum();
        if total == 0 {
            1.0
        } else {
            self.rendered as f32 / total as f32
        }
    }

    pub fn finish(self) -> Rendered {
        self.finish_keeping().0
    }

    /// The render, and what computed it for a next one (see [`KeptRender`]).
    pub fn finish_keeping(self) -> (Rendered, IdleWorker) {
        let [left, right] = self.channels;
        let rendered = Rendered {
            audio: AudioData::new(vec![left, right], self.rate),
            peak: self.peak,
            loudness: self.loudness.integrated(),
        };
        let idle = IdleWorker {
            processor: self.processor,
            storage: self.storage,
        };
        (rendered, idle)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use audiostrada_core::Source;
    use audiostrada_media::write_wav;

    use super::*;
    use crate::project::media_paths;

    #[test]
    #[ignore = "times AUDIOSTRADA_BENCH_PROJECT's render"]
    fn bench_render() {
        let path = std::path::PathBuf::from(std::env::var("AUDIOSTRADA_BENCH_PROJECT").unwrap());
        let project = audiostrada_core::file::load(&path).unwrap();
        let paths = audiostrada_core::file::ProjectPaths::new(path);
        let mut media = MediaPool::new(48_000, None);
        media.retain(&media_paths(&project, Some(&paths)));
        assert!(media.wait(Duration::from_secs(60)));
        let end = project.length();
        let started = std::time::Instant::now();
        let mut render = OfflineRender::new(
            &project,
            Some(&paths),
            &media,
            Database::default(),
            0,
            end,
            0.0,
        );
        while !render.render(1 << 20) {}
        eprintln!(
            "render: {:?} for {:.0} s",
            started.elapsed(),
            end as f64 / 48_000.0
        );
    }

    #[test]
    fn renders_the_project_with_tail_and_measures_it() {
        let dir = audiostrada_core::scratch::dir("export");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.wav");
        write_wav(&file, &AudioData::new(vec![vec![0.5; 48_000]], 48_000)).unwrap();
        let mut project = Project::new("Test", 48_000);
        let s = project.add_source(Source {
            path: file.clone(),
            channels: 1,
            sample_rate: 48_000,
            frames: 48_000,
        });
        let t = project.add_track("a");
        project.add_clip(t, s, 0);
        let mut media = MediaPool::new(48_000, None);
        media.retain(&media_paths(&project, None));
        assert!(media.wait(Duration::from_secs(10)));
        let mut render =
            OfflineRender::new(&project, None, &media, Database::default(), 0, 48_000, 0.5);
        let mut steps = 0;
        while !render.render(10_000) {
            steps += 1;
        }
        assert!(steps >= 6);
        let result = render.finish();
        assert_eq!(result.audio.frames(), 72_000);
        assert!((result.peak - 0.5).abs() < 1e-6);
        assert!(
            result.audio.channel(0)[60_000].abs() < 1e-6,
            "tail is silent here"
        );
        // A constant signal is mostly removed by the K-weighting high-pass.
        assert!(result.loudness.is_some_and(|l| l < -20.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_render_going_on_from_another_gives_the_same_as_a_new_one() {
        let dir = audiostrada_core::scratch::dir("export-again");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.wav");
        let sound: Vec<f32> = (0..9600).map(|i| (i as f32 * 0.07).sin() * 0.5).collect();
        write_wav(&file, &AudioData::new(vec![sound], 48_000)).unwrap();
        let mut project = Project::new("Test", 48_000);
        let s = project.add_source(Source {
            path: file.clone(),
            channels: 1,
            sample_rate: 48_000,
            frames: 9600,
        });
        let t = project.add_track("a");
        project.add_clip(t, s, 4800);
        let channel = Channel::Track(t);
        // Still ringing at the end of the first render.
        let echo = routing::add_insert(&mut project, channel, "delay", Default::default());
        let mut media = MediaPool::new(48_000, None);
        media.retain(&media_paths(&project, None));
        assert!(media.wait(Duration::from_secs(10)));
        let plugins = Database::default();
        let new =
            |p: &Project| OfflineRender::in_background(p, None, &media, plugins.clone(), 0, 14_400);
        let finish = |render: OfflineRender| {
            let (player, mut worker) = render.split();
            while !worker.render(1 << 12) {}
            let (rendered, idle) = worker.finish_keeping();
            (rendered, player, idle)
        };
        let (_, player, idle) = finish(new(&project));
        let mut kept = KeptRender::new(player, idle, &project);
        assert!(kept.fits(&media, &plugins));
        kept.update();
        // As Express Mix does: a setting, an effect with a delay, a fader.
        routing::set_insert_param(&mut project, channel, echo.unwrap(), "feedback", 60.0);
        routing::add_insert(&mut project, channel, "limiter", Default::default());
        project.track_mut(t).unwrap().gain_db = -6.0;
        let range = (0, 14_400, 0.0);
        let (again, ..) = finish(
            OfflineRender::ready(kept, &project, (None, &media), range, None).measured_only(),
        );
        let (fresh, ..) = finish(new(&project));
        assert_eq!(again.audio.frames(), fresh.audio.frames());
        assert!(
            again.audio.channel(0)[..4000]
                .iter()
                .all(|x| x.abs() < 1e-6),
            "nothing left of the first render"
        );
        assert!(
            (again.peak - fresh.peak).abs() < 0.001 * fresh.peak,
            "{} for {}",
            again.peak,
            fresh.peak
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn effects_with_latency_leave_the_render_in_time() {
        let dir = audiostrada_core::scratch::dir("export-latency");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.wav");
        write_wav(&file, &AudioData::new(vec![vec![0.1; 9600]], 48_000)).unwrap();
        let mut project = Project::new("Test", 48_000);
        let s = project.add_source(Source {
            path: file.clone(),
            channels: 1,
            sample_rate: 48_000,
            frames: 9600,
        });
        let t = project.add_track("a");
        project.add_clip(t, s, 0);
        let channel = audiostrada_core::routing::Channel::Track(t);
        audiostrada_core::routing::add_insert(&mut project, channel, "limiter", Default::default());
        let mut media = MediaPool::new(48_000, None);
        media.retain(&media_paths(&project, None));
        assert!(media.wait(Duration::from_secs(10)));
        let render =
            || OfflineRender::new(&project, None, &media, Database::default(), 0, 9600, 0.0);
        let mut whole = render();
        assert!(whole.worker.latency > 0, "a lookahead");
        while !whole.render(1000) {}
        let audio = whole.finish().audio;
        assert_eq!(audio.frames(), 9600);
        assert!(audio.channel(0)[0] > 0.05 && audio.channel(0)[9599] > 0.05);
        let mut part = render().keeping(&[(100, 300), (5000, 5100)]);
        while !part.render(64) {}
        assert_eq!(part.finish().audio.frames(), 300);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
