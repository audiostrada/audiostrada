//! Exporting mixes and stems, and freezing tracks: renders run a slice at a time from
//! `Document::update`, then a background thread normalizes, resamples and writes each file.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use audiostrada_core::{
    ClipId, Frozen, Project, ProjectPaths, Source, Track, TrackId, TrackKind, names, routing,
};
use audiostrada_engine::export::{IdleWorker, KeptRender, OfflineRender, Rendered};
use audiostrada_engine::media::MediaPool;
use audiostrada_engine::project::ProjectPlayer;
use audiostrada_media::{FileFormat, encode, resample};
use audiostrada_plugins::scan::Database;
use serde::{Deserialize, Serialize};

use super::Document;
use crate::i18n::tr;
use crate::trf;

/// Time spent rendering per interface frame.
const SLICE_FRAMES: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub enum Normalize {
    #[default]
    Off,
    /// Peak level in dBFS.
    Peak(f32),
    /// Integrated loudness in LUFS.
    Loudness(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ExportRange {
    #[default]
    Project,
    Loop,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportSettings {
    pub format: FileFormat,
    /// `None` keeps the stream rate.
    pub sample_rate: Option<u32>,
    pub dither: bool,
    pub normalize: Normalize,
    pub range: ExportRange,
    /// Seconds rendered after the end, for reverb and delay tails.
    pub tail: f32,
    pub mix: bool,
    /// One file per audio track (soloed, with the buses it feeds).
    pub stems: bool,
    /// The master's own effects bypassed for this export; the project is left as it is.
    pub without_master_fx: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: FileFormat::Wav24,
            sample_rate: None,
            dither: true,
            normalize: Normalize::Off,
            range: ExportRange::Project,
            tail: 2.0,
            mix: true,
            stems: false,
            without_master_fx: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobKind {
    Mix,
    Freeze(TrackId),
    /// Rendered onto a new track below this one, which is then muted.
    Bounce(TrackId),
    /// What a track plays in a range, replacing its clips there with one.
    Consolidate {
        track: TrackId,
        start: u64,
        end: u64,
    },
    /// Two tracks rendered side by side, replaced by one stereo track.
    Stereo {
        left: TrackId,
        right: TrackId,
        start: u64,
    },
    /// A clip through an effect (or reversed), replacing its audio.
    Process {
        clip: ClipId,
        reverse: bool,
        tail: bool,
    },
}

/// An offline process for clips (AudioSuite).
#[derive(Clone, Debug, PartialEq)]
pub enum Process {
    /// A built-in effect with its settings; `tail` keeps what rings past the clip.
    Effect {
        id: String,
        params: std::collections::BTreeMap<String, f32>,
        tail: bool,
    },
    Reverse,
    /// To this peak level, in dBFS.
    Normalize(f32),
}

impl Process {
    pub fn name(&self) -> String {
        match self {
            Process::Effect { id, .. } => {
                audiostrada_dsp::info(id).map_or_else(|| id.clone(), |i| i.name.to_owned())
            }
            Process::Reverse => "Reverse".into(),
            Process::Normalize(_) => "Normalize".into(),
        }
    }
}

/// A copy of `project` playing only `clips` of `track`, through `inserts` only, at unity.
fn clips_only(
    project: &Project,
    track: TrackId,
    keep: impl Fn(&audiostrada_core::Clip) -> bool,
    inserts: Vec<audiostrada_core::Insert>,
) -> Option<Project> {
    let mut copy = isolate(project, track)?;
    let members = routing::subtree(project, track);
    copy.tracks
        .retain(|t| t.id == track || !members.contains(&t.id));
    let t = copy.track_mut(track)?;
    bare_input(t);
    t.clips.retain(keep);
    t.inserts = inserts;
    t.automation.clear();
    t.frozen = None;
    Some(copy)
}

/// Leaves out a track's input stage (trim, polarity, console): what is rendered goes through
/// it again on the track.
fn bare_input(t: &mut Track) {
    t.trim_db = 0.0;
    t.invert = false;
    t.console = Some(Default::default());
}

/// What `left` and `right` play (clips only, at unity), hard left and hard right.
fn stereo_pair(project: &Project, left: TrackId, right: TrackId) -> Project {
    let mut copy = project.clone();
    copy.tracks.retain(|t| t.id == left || t.id == right);
    for t in &mut copy.tracks {
        let t = std::sync::Arc::make_mut(t);
        bare_input(t);
        // The pan law adds 3 dB at the sides.
        t.gain_db = -3.0103;
        t.pan = if t.id == left { -1.0 } else { 1.0 };
        t.mute = false;
        t.solo = false;
        t.sends.clear();
        t.parent = None;
        t.vca = None;
        t.master_send = true;
        t.inserts.clear();
        t.automation.clear();
        t.frozen = None;
        t.fx_off = false;
    }
    copy.tracks.extend(keys(project, &[left, right]));
    copy.console = Default::default();
    copy.master.gain_db = 0.0;
    copy.master.inserts.clear();
    copy.master.automation.clear();
    copy
}

/// The name of a stereo track made of `left` and `right`: what their names share once the
/// side is taken away, else both names.
fn stereo_name(project: &Project, left: TrackId, right: TrackId) -> String {
    let name = |id| project.track(id).map_or("", |t| t.name.as_str());
    let (l, r) = (name(left), name(right));
    match (name_side(l), name_side(r)) {
        (Some((_, a)), Some((_, b))) if !a.is_empty() && a.eq_ignore_ascii_case(&b) => a,
        _ => format!("{l} / {r}"),
    }
}

/// The side a track name tells (`Overhead L`, `OH_Right`, `Room (G)`...), and the rest of
/// the name: true for left.
pub(super) fn name_side(name: &str) -> Option<(bool, String)> {
    let trimmed = name.trim().trim_end_matches(')');
    for (words, left) in [
        (["left", "gauche", "l", "g"], true),
        (["right", "droite", "r", "d"], false),
    ] {
        for word in words {
            let Some(at) = trimmed.len().checked_sub(word.len()) else {
                continue;
            };
            if !trimmed.is_char_boundary(at) || !trimmed[at..].eq_ignore_ascii_case(word) {
                continue;
            }
            let base = &trimmed[..at];
            if base.is_empty() || base.ends_with([' ', '_', '-', '.', '(']) {
                let base = base.trim_end_matches([' ', '_', '-', '.', '(']);
                return Some((left, base.to_owned()));
            }
        }
    }
    None
}

#[derive(Debug)]
struct Job {
    settings: ExportSettings,
    project: Project,
    output: PathBuf,
    kind: JobKind,
    start: u64,
    end: u64,
}

#[derive(Debug)]
struct Finished {
    kind: JobKind,
    path: PathBuf,
    frames: u64,
    rate: u32,
}

/// An export waiting in the render queue, with the project as it was when queued.
#[derive(Debug)]
pub(super) struct QueuedExport {
    label: String,
    jobs: Vec<Job>,
}

#[derive(Debug)]
pub(super) struct Exporting {
    pending: VecDeque<Job>,
    /// The next render, its plugins loading.
    loading: Option<(KeptRender, Job)>,
    current: Option<Rendering>,
    writing: Vec<JoinHandle<Result<Finished, String>>>,
    total: usize,
    done: usize,
    written: usize,
    errors: Vec<String>,
    freeze: bool,
    /// Tracks frozen or bounced, applied together once all are rendered.
    ready: Vec<Finished>,
}

/// Rendered audio: left, right, rate.
pub type Audio = (Vec<f32>, Vec<f32>, u32);

/// A render only measured, at low priority while the music plays: its plugins load on threads
/// of their own, then it is computed on another. The interface never waits for it.
#[derive(Debug)]
pub struct Measuring {
    stage: Stage,
    project: Project,
    /// The spans of the project kept (see [`played`]), and where each starts, in the audio and
    /// in the project (seconds).
    spans: Vec<(u64, u64)>,
    timeline: Vec<(f64, f64)>,
    /// Fraction rendered, as the bits of an `f32`.
    progress: Arc<AtomicU32>,
}

#[derive(Debug)]
enum Stage {
    /// Its plugins are loading.
    Loading(Box<KeptRender>),
    Rendering(
        Box<ProjectPlayer>,
        JoinHandle<(Audio, Option<f64>, IdleWorker)>,
    ),
    /// Done, its plugins still loaded.
    Rendered(Box<KeptRender>),
    Failed,
}

/// What a [`Measuring`] gives: the audio and its integrated loudness (`None` for silence).
#[derive(Debug)]
pub(super) struct Measured {
    pub audio: Audio,
    pub loudness: Option<f64>,
}

impl Measuring {
    /// Starts measuring `project` over what it plays, from an `earlier` render of it when it
    /// still fits.
    pub(super) fn start(
        project: Project,
        earlier: Option<Box<KeptRender>>,
        media: &MediaPool,
        plugins: &Database,
    ) -> Self {
        let end = project.length();
        let spans = played(&project);
        let rate = f64::from(project.sample_rate.max(1));
        let mut kept = 0.0;
        let timeline = spans
            .iter()
            .map(|&(a, b)| {
                let at = (kept, a as f64 / rate);
                kept += b.min(end).saturating_sub(a) as f64 / rate;
                at
            })
            .collect();
        let from = match earlier.filter(|k| k.fits(media, plugins)) {
            Some(mut kept) => {
                kept.load_new(&project);
                kept
            }
            None => load_to_measure(&project, media, plugins),
        };
        Self {
            stage: Stage::Loading(from),
            project,
            spans,
            timeline,
            progress: Arc::default(),
        }
    }

    pub fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }

    /// Where each part of the audio measured starts in the project (see `played`).
    pub fn timeline(&self) -> Vec<(f64, f64)> {
        self.timeline.clone()
    }

    /// Moves the render on; the audio once it is rendered.
    pub fn poll(&mut self, doc: &Document) -> Option<Result<Audio, String>> {
        let measured = self.advance(doc.paths.as_ref(), &doc.media, doc.player.plugins())?;
        Some(measured.map(|m| m.audio))
    }

    /// Moves the render on, keeping its plugins going; what it measured, once.
    pub(super) fn advance(
        &mut self,
        paths: Option<&ProjectPaths>,
        media: &MediaPool,
        plugins: &Database,
    ) -> Option<Result<Measured, String>> {
        match std::mem::replace(&mut self.stage, Stage::Failed) {
            // The device or the plugins changed meanwhile.
            Stage::Loading(kept) if !kept.fits(media, plugins) => {
                self.stage = Stage::Loading(load_to_measure(&self.project, media, plugins));
                None
            }
            Stage::Loading(kept) if !kept.loaded() => {
                self.stage = Stage::Loading(kept);
                None
            }
            Stage::Loading(kept) => {
                self.stage = self.render(*kept, paths, media);
                None
            }
            Stage::Rendering(mut player, handle) => {
                player.update();
                if !handle.is_finished() {
                    self.stage = Stage::Rendering(player, handle);
                    return None;
                }
                let Ok((audio, loudness, idle)) = handle.join() else {
                    return Some(Err(tr("The analysis failed").to_owned()));
                };
                self.stage =
                    Stage::Rendered(Box::new(KeptRender::new(*player, idle, &self.project)));
                Some(Ok(Measured { audio, loudness }))
            }
            Stage::Rendered(mut kept) => {
                kept.update();
                self.stage = Stage::Rendered(kept);
                None
            }
            Stage::Failed => None,
        }
    }

    fn render(&self, from: KeptRender, paths: Option<&ProjectPaths>, media: &MediaPool) -> Stage {
        let range = (0, self.project.length(), 0.0);
        let (player, mut render) =
            OfflineRender::ready(from, &self.project, (paths, media), range, None)
                .measured_only()
                .keeping(&self.spans)
                .split();
        let shared = Arc::clone(&self.progress);
        let handle = std::thread::spawn(move || {
            audiostrada_rt::thread::lower_current_thread();
            // Alone to hold it: nobody waits for this render any more.
            while Arc::strong_count(&shared) > 1 && !render.render(SLICE_FRAMES) {
                shared.store(render.progress().to_bits(), Ordering::Relaxed);
            }
            let (rendered, idle) = render.finish_keeping();
            let audio = rendered.audio;
            let left = audio.channel(0).to_vec();
            let right = if audio.channels() > 1 {
                audio.channel(1).to_vec()
            } else {
                left.clone()
            };
            ((left, right, audio.sample_rate()), rendered.loudness, idle)
        });
        Stage::Rendering(Box::new(player), handle)
    }

    /// Once rendered, what the next render of the project goes on from.
    pub fn keep(self) -> Option<Box<KeptRender>> {
        match self.stage {
            Stage::Rendered(kept) => Some(kept),
            _ => None,
        }
    }
}

fn load_to_measure(project: &Project, media: &MediaPool, plugins: &Database) -> Box<KeptRender> {
    Box::new(KeptRender::loading(
        project,
        media.rate(),
        plugins.clone(),
        true,
    ))
}

/// A render running on its own thread, at full speed, then written to its file.
#[derive(Debug)]
struct Rendering {
    /// The player holding the render's plugins, updated here meanwhile.
    player: ProjectPlayer,
    path: PathBuf,
    /// Fraction rendered, as the bits of an `f32`.
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<Result<Finished, String>>,
}

impl Rendering {
    fn start(render: OfflineRender, job: Job, real_time: bool) -> Self {
        let (player, mut render) = render.split();
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (shared, stop) = (Arc::clone(&progress), Arc::clone(&cancel));
        let path = job.output.clone();
        let handle = std::thread::spawn(move || {
            // Through hardware, nothing plays and the device sets the pace.
            if !real_time {
                audiostrada_rt::thread::lower_current_thread();
            }
            while !render.render(SLICE_FRAMES) {
                if stop.load(Ordering::Relaxed) {
                    return Err(tr("Export cancelled").into());
                }
                shared.store(render.progress().to_bits(), Ordering::Relaxed);
            }
            if render.broken() {
                return Err(super::hardware::broken_message());
            }
            write(render.finish(), &job.settings, &job.output, job.kind)
        });
        Self {
            player,
            path,
            progress,
            cancel,
            handle,
        }
    }

    fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }
}

/// Normalizes, resamples and writes a render (on a background thread).
fn write(
    rendered: Rendered,
    settings: &ExportSettings,
    path: &Path,
    kind: JobKind,
) -> Result<Finished, String> {
    let Rendered {
        mut audio,
        peak,
        loudness,
    } = rendered;
    let gain = match settings.normalize {
        Normalize::Off => 1.0,
        Normalize::Peak(db) if peak > 0.0 => audiostrada_dsp::db_to_gain(db) / peak,
        Normalize::Loudness(target) => {
            loudness.map_or(1.0, |l| audiostrada_dsp::db_to_gain(target - l as f32))
        }
        Normalize::Peak(_) => 1.0,
    };
    if (gain - 1.0).abs() > 1e-6 {
        let channels = (0..audio.channels())
            .map(|ch| audio.channel(ch).iter().map(|s| s * gain).collect())
            .collect();
        audio = audiostrada_media::AudioData::new(channels, audio.sample_rate());
    }
    if let Some(rate) = settings.sample_rate
        && rate != audio.sample_rate()
    {
        audio = resample(&audio, rate).map_err(|e| e.to_string())?;
    }
    encode(
        path,
        &audio,
        settings.format,
        settings.dither && settings.format.bits().is_some(),
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Finished {
        kind,
        path: path.to_path_buf(),
        frames: audio.frames() as u64,
        rate: audio.sample_rate(),
    })
}

/// Where `project` is measured: from its start to its last clip, a gap longer than a minute
/// kept to its first minute (its silence still counts). A clip left hours away adds a minute
/// to measure, not hours.
fn played(project: &Project) -> Vec<(u64, u64)> {
    let rate = u64::from(project.sample_rate);
    let (tail, gap) = (2 * rate, 60 * rate);
    let mut clips: Vec<(u64, u64)> = project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().filter(|c| !c.muted))
        .map(|c| (c.start, c.end() + tail))
        .collect();
    clips.sort_unstable();
    let mut out: Vec<(u64, u64)> = vec![(0, 0)];
    for (a, b) in clips {
        let Some(last) = out.last_mut() else {
            continue;
        };
        if a <= last.1 + gap {
            last.1 = last.1.max(b);
        } else {
            last.1 += gap;
            out.push((a, b));
        }
    }
    out.retain(|s| s.1 > s.0);
    out
}

/// Silent copies of the tracks keying the sidechains of `heard`, with what plays into them:
/// they reach no output, and last no longer than what is heard.
fn keys(project: &Project, heard: &[TrackId]) -> Vec<Arc<Track>> {
    // The other outputs of an instrument need it too.
    let sources = |t: &Track| -> Vec<TrackId> {
        let clips = t.clips.iter().flat_map(|c| routing::flatten(&c.inserts));
        routing::flatten(&t.inserts)
            .into_iter()
            .chain(clips)
            .filter_map(|i| i.sidechain)
            .chain(routing::output_source(project, t.id))
            .collect()
    };
    // As long as what is heard, or what plays into the instruments it is an output of.
    let feeding = |id: TrackId| {
        let sent = move |t: &&Arc<Track>| t.sends.iter().any(|s| s.target == id);
        project.tracks.iter().filter(sent).map(|t| t.id)
    };
    let mut lasting = heard.to_vec();
    let mut i = 0;
    while i < lasting.len() {
        let id = lasting[i];
        let mut into: Vec<TrackId> = routing::output_source(project, id).into_iter().collect();
        if i >= heard.len() {
            into.extend(routing::subtree(project, id));
            into.extend(feeding(id));
        }
        into.retain(|t| !lasting.contains(t));
        lasting.extend(into);
        i += 1;
    }
    let end = project
        .tracks
        .iter()
        .filter(|t| lasting.contains(&t.id))
        .flat_map(|t| t.clips.iter().map(|c| c.end()))
        .max()
        .unwrap_or(0);
    let mut wanted: Vec<TrackId> = Vec::new();
    let mut next: Vec<TrackId> = heard
        .iter()
        .filter_map(|&id| project.track(id))
        .flat_map(sources)
        .collect();
    while let Some(id) = next.pop() {
        if heard.contains(&id) || wanted.contains(&id) {
            continue;
        }
        let Some(t) = project.track(id) else {
            continue;
        };
        wanted.push(id);
        next.extend(sources(t));
        next.extend(routing::subtree(project, id));
        next.extend(feeding(id));
    }
    project
        .tracks
        .iter()
        .filter(|t| wanted.contains(&t.id))
        .map(|t| {
            let (gain_db, mute) = routing::effective_gain(project, t.id);
            let mut t = Track::clone(t);
            t.console = Some(audiostrada_core::console::of_track(project, t.id));
            (t.gain_db, t.mute) = (gain_db, mute);
            t.solo = false;
            t.vca = None;
            t.sends.retain(|s| wanted.contains(&s.target));
            if t.parent.is_none_or(|p| !wanted.contains(&p)) {
                t.parent = None;
                t.master_send = false;
            }
            t.clips.retain(|c| c.start < end);
            for c in &mut t.clips {
                c.length = c.length.min(end - c.start);
            }
            Arc::new(t)
        })
        .collect()
}

/// A copy of the project where only `track` (with its folder content) is heard, after its
/// inserts and before its fader. The tracks keying its sidechains play along, silent, as does
/// the instrument it plays an output of.
fn isolate(project: &Project, track: TrackId) -> Option<Project> {
    let mut copy = project.clone();
    let inside = routing::subtree(project, track);
    let mut members: Vec<std::sync::Arc<audiostrada_core::Track>> = copy
        .tracks
        .iter()
        .filter(|t| t.id != track && inside.contains(&t.id))
        .cloned()
        .collect();
    for m in &mut members {
        let m = std::sync::Arc::make_mut(m);
        m.sends.retain(|s| inside.contains(&s.target));
        m.vca = None;
        m.console = m.console.or(Some(project.console));
    }
    let mut t = copy.track(track)?.clone();
    t.console = t.console.or(Some(project.console));
    t.gain_db = 0.0;
    t.pan = 0.0;
    t.mute = false;
    t.solo = false;
    t.sends.clear();
    t.parent = None;
    t.vca = None;
    t.master_send = true;
    t.automation.retain(|l| {
        matches!(
            l.target,
            audiostrada_core::automation::AutomationTarget::Param { .. }
        )
    });
    copy.tracks = std::iter::once(std::sync::Arc::new(t))
        .chain(members)
        .chain(keys(project, &inside))
        .collect();
    if let Some(source) = routing::output_source(project, track)
        && let Some(t) = copy.track_mut(source)
    {
        t.mute = false;
    }
    // The tracks keep the console; the master is not part of what is rendered.
    copy.console = Default::default();
    copy.master.gain_db = 0.0;
    copy.master.inserts.clear();
    copy.master.automation.clear();
    Some(copy)
}

impl Document {
    fn export_range(&self, settings: &ExportSettings) -> (u64, u64) {
        let project = self.project();
        match (settings.range, project.loop_range) {
            (ExportRange::Loop, Some((a, b))) => (a, b),
            _ => (0, project.length()),
        }
    }

    /// Renders `track` alone (after its inserts, before its fader) or the whole mix, from
    /// `start` to `end`, here and now, to be measured: (left, right, rate).
    pub fn render_to_measure(
        &mut self,
        track: Option<TrackId>,
        start: u64,
        end: u64,
    ) -> Result<(Vec<f32>, Vec<f32>, u32), String> {
        let project = match track {
            Some(t) => isolate(self.project(), t).ok_or("no such track")?,
            None => self.project().clone(),
        };
        if end <= start {
            return Err("the range is empty".into());
        }
        let mut render = OfflineRender::new(
            &project,
            self.paths.as_ref(),
            &self.media,
            self.player.plugins().clone(),
            start,
            end,
            0.0,
        )
        .measured_only();
        while !render.render(1 << 16) {}
        let rendered = render.finish();
        let audio = &rendered.audio;
        let left = audio.channel(0).to_vec();
        let right = if audio.channels() > 1 {
            audio.channel(1).to_vec()
        } else {
            left.clone()
        };
        Ok((left, right, audio.sample_rate()))
    }

    /// Starts rendering `track` alone as it reaches its channel strip (its instrument kept,
    /// its effects and console color left out, at the input gain it had before a
    /// preparation), on its own thread, to be prepared.
    pub fn start_source_render(&self, track: TrackId) -> Result<Measuring, String> {
        let mut project = isolate(self.project(), track).ok_or("no such track")?;
        let keep = usize::from(self.is_instrument_track(track));
        if let Some(t) = project.tracks.iter_mut().find(|t| t.id == track) {
            let t = Arc::make_mut(t);
            t.inserts.truncate(keep);
            t.automation.clear();
            t.console = Some(audiostrada_core::console::Console::default());
            if let Some(trim) = t.prepared.as_ref().and_then(|p| p.trim) {
                t.trim_db = trim;
            }
        }
        if project.length() == 0 {
            return Err(tr("The track plays nothing").into());
        }
        let plugins = self.player.plugins();
        Ok(Measuring::start(project, None, &self.media, plugins))
    }

    /// Starts rendering the whole mix as it reaches the master, before its effects and its
    /// fader, on its own thread: what the headroom is measured on. It goes on from `kept`, an
    /// earlier one, whose plugins need not be loaded again.
    pub fn start_mix_render(&self, kept: Option<Box<KeptRender>>) -> Result<Measuring, String> {
        let mut project = self.project().clone();
        project.master.gain_db = 0.0;
        project.master.inserts.clear();
        project.master.automation.clear();
        if project.length() == 0 {
            return Err(tr("The track plays nothing").into());
        }
        let plugins = self.player.plugins();
        Ok(Measuring::start(project, kept, &self.media, plugins))
    }

    /// Starts exporting to `target` (the mix file; stems go next to it).
    pub fn start_export(&mut self, settings: ExportSettings, target: &Path) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("an export is already running").into());
        }
        let jobs = self.export_jobs(settings, target)?;
        self.begin(jobs.into(), false);
        Ok(())
    }

    /// Adds an export to the render queue, keeping the project as it is now.
    pub fn queue_export(&mut self, settings: ExportSettings, target: &Path) -> Result<(), String> {
        let label = format!(
            "{} ({}{})",
            target
                .with_extension(settings.format.extension())
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            settings.format.name(),
            if settings.stems { tr(", stems") } else { "" },
        );
        let jobs = self.export_jobs(settings, target)?;
        self.render_queue.push(QueuedExport { label, jobs });
        Ok(())
    }

    /// The queued exports: what each writes and its number of files.
    pub fn queued_exports(&self) -> Vec<(String, usize)> {
        self.render_queue
            .iter()
            .map(|q| (q.label.clone(), q.jobs.len()))
            .collect()
    }

    pub fn remove_queued_export(&mut self, index: usize) {
        if index < self.render_queue.len() {
            self.render_queue.remove(index);
        }
    }

    /// Renders every queued export, one after the other.
    pub fn render_queue(&mut self) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("an export is already running").into());
        }
        if self.render_queue.is_empty() {
            return Err(tr("the render queue is empty").into());
        }
        let jobs = std::mem::take(&mut self.render_queue)
            .into_iter()
            .flat_map(|q| q.jobs)
            .collect();
        self.begin(jobs, false);
        Ok(())
    }

    fn begin(&mut self, pending: VecDeque<Job>, freeze: bool) {
        self.exporting = Some(Exporting {
            total: pending.len(),
            pending,
            loading: None,
            current: None,
            writing: Vec::new(),
            done: 0,
            written: 0,
            errors: Vec::new(),
            freeze,
            ready: Vec::new(),
        });
    }

    /// The renders an export to `target` needs: the mix and/or one per stem.
    fn export_jobs(&mut self, settings: ExportSettings, target: &Path) -> Result<Vec<Job>, String> {
        self.capture_plugin_states();
        let mut project = self.project().clone();
        project.master.fx_off |= settings.without_master_fx;
        let (start, end) = self.export_range(&settings);
        if end <= start {
            return Err(tr("there is nothing to export").into());
        }
        let ext = settings.format.extension();
        let target = target.with_extension(ext);
        let dir = target.parent().map_or_default(Path::to_path_buf);
        let stem = target
            .file_stem()
            .map_or_else(|| "Mix".to_owned(), |s| s.to_string_lossy().into_owned());
        let mut pending = Vec::new();
        if settings.mix {
            pending.push(Job {
                settings: settings.clone(),
                project: project.clone(),
                output: target,
                kind: JobKind::Mix,
                start,
                end,
            });
        }
        if settings.stems {
            let mut taken = std::collections::HashSet::new();
            for track in project.tracks.iter().filter(|t| {
                let source = routing::output_source(&project, t.id);
                let plays = source.and_then(|s| project.track(s)).unwrap_or(t);
                (t.kind == TrackKind::Audio || source.is_some()) && !plays.clips.is_empty()
            }) {
                // Tracks of one name, in any case, get a file each.
                let name = names::clean(&track.name);
                let name = (1..)
                    .map(|n| names::numbered(&name, n))
                    .find(|n| taken.insert(n.to_lowercase()))
                    .unwrap_or_default();
                let mut soloed = project.clone();
                for t in &mut soloed.tracks {
                    std::sync::Arc::make_mut(t).solo = t.id == track.id;
                }
                // The other outputs of an instrument have files of their own.
                for id in routing::output_strips(&project, track.id) {
                    if let Some(t) = soloed.track_mut(id) {
                        t.mute = true;
                    }
                }
                pending.push(Job {
                    settings: settings.clone(),
                    project: soloed,
                    output: dir.join(format!("{stem} - {name}.{ext}")),
                    kind: JobKind::Mix,
                    start,
                    end,
                });
            }
        }
        if pending.is_empty() {
            return Err(tr("choose the mix, the stems or both").into());
        }
        Ok(pending)
    }

    /// Exports one track, soloed with the buses it feeds, to `target`.
    pub fn export_track(
        &mut self,
        track: TrackId,
        settings: ExportSettings,
        target: &Path,
    ) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("an export is already running").into());
        }
        self.capture_plugin_states();
        let (start, end) = self.export_range(&settings);
        if end <= start {
            return Err(tr("there is nothing to export").into());
        }
        let mut soloed = self.project().clone();
        soloed.master.fx_off |= settings.without_master_fx;
        for t in &mut soloed.tracks {
            std::sync::Arc::make_mut(t).solo = t.id == track;
        }
        let output = target.with_extension(settings.format.extension());
        let job = Job {
            settings,
            project: soloed,
            output,
            kind: JobKind::Mix,
            start,
            end,
        };
        self.begin([job].into(), false);
        Ok(())
    }

    /// Renders a track with its inserts to a file and plays that instead (freeze). The strips
    /// of an instrument's other outputs are rendered first, each to its own file.
    pub fn freeze(&mut self, track: TrackId) -> Result<(), String> {
        let mut tracks = routing::all_output_strips(self.project(), track);
        tracks.retain(|&t| self.project().track(t).is_some_and(|t| t.frozen.is_none()));
        tracks.push(track);
        self.render_tracks(&tracks, JobKind::Freeze, "frozen")
    }

    /// Renders a track with its inserts onto a new track and mutes the original.
    pub fn bounce(&mut self, track: TrackId) -> Result<(), String> {
        let mut tracks = routing::all_output_strips(self.project(), track);
        tracks.push(track);
        self.render_tracks(&tracks, JobKind::Bounce, "bounce")
    }

    fn render_tracks(
        &mut self,
        tracks: &[TrackId],
        kind: impl Fn(TrackId) -> JobKind,
        label: &str,
    ) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("wait for the current export to finish").into());
        }
        self.capture_plugin_states();
        let mut jobs: VecDeque<Job> = VecDeque::new();
        for &track in tracks {
            let job = self.track_job(track, kind(track), label, &jobs)?;
            jobs.push_back(job);
        }
        self.history.end_gesture();
        self.begin(jobs, true);
        Ok(())
    }

    /// Renders a track alone, to a file none of `jobs` writes.
    fn track_job(
        &self,
        track: TrackId,
        kind: JobKind,
        label: &str,
        jobs: &VecDeque<Job>,
    ) -> Result<Job, String> {
        let project = isolate(self.project(), track).ok_or(tr("unknown track"))?;
        let name = names::clean(&project.track(track).ok_or(tr("unknown track"))?.name);
        let dir = self.render_dir()?;
        let output = (1..)
            .map(|n| dir.join(format!("{name} ({label} {n}).wav")))
            .find(|path| !path.exists() && jobs.iter().all(|j| j.output != *path))
            .unwrap_or_default();
        let end = project.length();
        let settings = ExportSettings {
            format: FileFormat::Wav32Float,
            dither: false,
            normalize: Normalize::Off,
            sample_rate: None,
            tail: 2.0,
            ..ExportSettings::default()
        };
        Ok(Job {
            settings,
            project,
            output,
            kind,
            start: 0,
            end,
        })
    }

    /// Consolidate: renders what each of `spans` (track, start, end) plays (no effects, level
    /// or pan) to a file that replaces the clips there.
    pub fn consolidate(&mut self, spans: &[(TrackId, u64, u64)]) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("wait for the current render to finish").into());
        }
        let mut jobs = std::collections::VecDeque::new();
        for &(track, start, end) in spans.iter().filter(|s| s.2 > s.1) {
            let name = self
                .project()
                .track(track)
                .ok_or(tr("unknown track"))?
                .name
                .clone();
            let project = clips_only(self.project(), track, |_| true, Vec::new())
                .ok_or(tr("unknown track"))?;
            let output = self.render_file(&format!("{name} (consolidated)"))?;
            jobs.push_back(Job {
                settings: render_settings(0.0, Normalize::Off),
                project,
                output,
                kind: JobKind::Consolidate { track, start, end },
                start,
                end,
            });
        }
        if jobs.is_empty() {
            return Err(tr("nothing to consolidate").into());
        }
        self.begin(jobs, true);
        Ok(())
    }

    /// Makes one stereo track of two: told left and right by their names, else the upper one
    /// is the left one. Their clips are rendered side by side (no effects, level or pan); the
    /// left track keeps its settings and takes the result, the right one goes.
    pub fn make_stereo(&mut self, a: TrackId, b: TrackId) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("wait for the current render to finish").into());
        }
        let project = self.project();
        let track = |id| project.track(id).ok_or(tr("unknown track"));
        let (ta, tb) = (track(a)?, track(b)?);
        if a == b || ta.kind != TrackKind::Audio || tb.kind != TrackKind::Audio {
            return Err(tr("select two audio tracks").into());
        }
        if routing::has_children(project, a) || routing::has_children(project, b) {
            return Err(tr("folder tracks cannot be converted").into());
        }
        let index = |id| project.tracks.iter().position(|t| t.id == id);
        let (left, right) = match (name_side(&ta.name), name_side(&tb.name)) {
            (Some((true, _)), Some((false, _))) => (a, b),
            (Some((false, _)), Some((true, _))) => (b, a),
            _ if index(a) <= index(b) => (a, b),
            _ => (b, a),
        };
        let clips = [ta, tb]
            .into_iter()
            .flat_map(|t| t.clips.iter().filter(|c| c.notes.is_none()));
        let (start, end) = clips.fold((u64::MAX, 0), |(s, e), c| (s.min(c.start), e.max(c.end())));
        if start >= end {
            return Err(tr("the tracks hold no audio").into());
        }
        let name = stereo_name(project, left, right);
        let pair = stereo_pair(project, left, right);
        let output = self.render_file(&format!("{name} (stereo)"))?;
        self.begin(
            std::collections::VecDeque::from([Job {
                settings: render_settings(0.0, Normalize::Off),
                project: pair,
                output,
                kind: JobKind::Stereo { left, right, start },
                start,
                end,
            }]),
            true,
        );
        Ok(())
    }

    fn apply_stereo(&mut self, left: TrackId, right: TrackId, start: u64, finished: &Finished) {
        let source = self.rendered_source(finished);
        let name = stereo_name(self.project(), left, right);
        self.history.edit(tr("Convert to a stereo track"), |p| {
            let source = p.add_source(source);
            if let Some(t) = p.track_mut(left) {
                t.name = name;
                t.clips.clear();
                t.alternates.clear();
                t.takes.clear();
                t.stereo = true;
                t.pan = 0.0;
                t.frozen = None;
            }
            p.add_clip(left, source, start);
            p.remove_track(right);
            p.prune_sources();
        });
        self.messages.push(tr("Converted to a stereo track").into());
    }

    /// AudioSuite: renders each clip through `process` and puts the result in its place.
    pub fn process_clips(&mut self, clips: &[ClipId], process: &Process) -> Result<(), String> {
        if self.exporting.is_some() {
            return Err(tr("wait for the current render to finish").into());
        }
        self.capture_plugin_states();
        let mut jobs = std::collections::VecDeque::new();
        for &id in clips {
            let project = self.project();
            let Some(clip) =
                audiostrada_core::edit::clip(project, id).filter(|c| c.notes.is_none())
            else {
                continue;
            };
            let Some(track) = project
                .tracks
                .iter()
                .find(|t| t.clips.iter().any(|c| c.id == id))
                .map(|t| t.id)
            else {
                continue;
            };
            let (inserts, normalize, tail) = match process {
                Process::Effect {
                    id: effect,
                    params,
                    tail,
                } => {
                    let mut scratch = project.clone();
                    let insert = routing::add_insert(
                        &mut scratch,
                        routing::Channel::Track(track),
                        effect,
                        params.clone(),
                    )
                    .and_then(|i| {
                        routing::inserts(&scratch, routing::Channel::Track(track))
                            .iter()
                            .find(|x| x.id == i)
                            .cloned()
                    })
                    .ok_or(tr("unknown effect"))?;
                    (vec![insert], Normalize::Off, *tail)
                }
                Process::Reverse => (Vec::new(), Normalize::Off, false),
                Process::Normalize(db) => (Vec::new(), Normalize::Peak(*db), false),
            };
            let (start, end) = (clip.start, clip.end());
            let name = format!("{} ({})", clip.name, process.name());
            let project =
                clips_only(project, track, |c| c.id == id, inserts).ok_or(tr("unknown track"))?;
            let output = self.render_file(&name)?;
            jobs.push_back(Job {
                settings: render_settings(if tail { 10.0 } else { 0.0 }, normalize),
                project,
                output,
                kind: JobKind::Process {
                    clip: id,
                    reverse: *process == Process::Reverse,
                    tail,
                },
                start,
                end,
            });
        }
        if jobs.is_empty() {
            return Err(tr("select audio clips to process").into());
        }
        self.begin(jobs, true);
        Ok(())
    }

    /// The project's audio folder, or where an unsaved project records.
    fn render_dir(&self) -> Result<PathBuf, String> {
        let dir = match (&self.paths, &self.dirs.recordings) {
            (Some(paths), _) => paths.audio_dir(),
            (None, Some(dir)) => dir.clone(),
            (None, None) => std::env::temp_dir().join("audiostrada-recordings"),
        };
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        Ok(dir)
    }

    /// A new file for rendered audio, in the project's audio folder.
    pub(super) fn render_file(&self, name: &str) -> Result<PathBuf, String> {
        let name = names::clean(name);
        Ok(names::free(&self.render_dir()?, |n| {
            format!("{name} {n}.wav")
        }))
    }

    fn apply_consolidate(&mut self, track: TrackId, start: u64, end: u64, finished: &Finished) {
        let source = self.rendered_source(finished);
        self.history.edit(tr("Consolidate"), |p| {
            audiostrada_core::edit::delete_range(p, &[track], start, end, false);
            let source = p.add_source(source);
            if let Some(id) = p.add_clip(track, source, start)
                && let Some(c) = audiostrada_core::edit::clip_mut(p, id)
            {
                c.length = c.length.min(end - start);
            }
        });
        self.messages.push(tr("Clips consolidated").into());
    }

    fn apply_process(&mut self, clip: ClipId, reverse: bool, tail: bool, finished: &Finished) {
        if reverse && let Err(e) = reverse_file(&finished.path) {
            self.messages
                .push(trf!("Cannot reverse: {error}", error = e));
            return;
        }
        let source = self.rendered_source(finished);
        let rate = self.project().sample_rate;
        self.history.edit(tr("Process clip"), |p| {
            let length = source.frames_at(rate);
            let source = p.add_source(source);
            if let Some(c) = audiostrada_core::edit::clip_mut(p, clip) {
                // Gain, fades, stretch, pitch, retouches and effects are in the rendered audio.
                c.source = source;
                c.offset = 0;
                c.stretch = 1.0;
                c.pitch = 0.0;
                c.gain_db = 0.0;
                c.fade_in = 0;
                c.fade_out = 0;
                c.edits = None;
                c.inserts.clear();
                c.automation.clear();
                if tail {
                    c.length = length;
                }
            }
        });
    }

    pub fn unfreeze(&mut self, track: TrackId) {
        self.history.edit(tr("Unfreeze track"), |p| {
            // An output of a frozen instrument has nothing to play without it.
            let mut track = track;
            while let Some(source) = routing::output_source(p, track)
                && p.track(source).is_some_and(|t| t.frozen.is_some())
            {
                track = source;
            }
            let strips = routing::all_output_strips(p, track);
            for id in strips.into_iter().chain([track]) {
                if let Some(t) = p.track_mut(id) {
                    t.frozen = None;
                }
            }
            p.prune_sources();
        });
    }

    /// Progress of the export (0 to 1) and what is being done.
    pub fn export_progress(&self) -> Option<(f32, String)> {
        let e = self.exporting.as_ref()?;
        let current = e.current.as_ref().map_or(0.0, Rendering::progress);
        let fraction = (e.done as f32 + current) / e.total.max(1) as f32;
        let next = e.loading.as_ref().map(|(_, job)| &job.output);
        let what = match e.current.as_ref().map(|r| &r.path).or(next) {
            Some(path) => trf!(
                "Rendering {file}",
                file = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            None => tr("Writing files").into(),
        };
        Some((fraction.min(1.0), what))
    }

    pub fn cancel_export(&mut self) {
        if let Some(e) = self.exporting.take() {
            if let Some(current) = &e.current {
                current.cancel.store(true, Ordering::Relaxed);
            }
            self.end_bridge();
            self.messages.push(tr("Export cancelled").into());
        }
    }

    /// Starts the next render when the previous one is done and collects the results; the
    /// renders themselves run on their own thread.
    pub(super) fn poll_export(&mut self) {
        let Some(mut e) = self.exporting.take() else {
            return;
        };
        if let Some(current) = &mut e.current {
            current.player.update();
        }
        if e.current.as_ref().is_some_and(|r| r.handle.is_finished())
            && let Some(done) = e.current.take()
        {
            let whole = self.end_bridge();
            if whole {
                e.writing.push(done.handle);
            } else {
                let _ = done.handle.join();
                let _ = std::fs::remove_file(&done.path);
                e.errors.push(super::hardware::broken_message());
            }
            e.done += 1;
        }
        // The device or the plugins changed while they loaded.
        if let Some((kept, _)) = &e.loading
            && !kept.fits(&self.media, self.player.plugins())
        {
            e.pending.extend(e.loading.take().map(|(_, job)| job));
            e.pending.rotate_right(1);
        }
        // The next one's plugins load while this one is rendered, unless it goes through the
        // interface, in real time: it must not be disturbed.
        if e.loading.is_none()
            && !self.hardware.lent
            && let Some(job) = e.pending.pop_front()
        {
            let plugins = self.player.plugins().clone();
            let kept = KeptRender::loading(&job.project, self.media.rate(), plugins, false);
            e.loading = Some((kept, job));
        }
        // A render started while media decode would hear silence where they play.
        if e.current.is_none()
            && self.media.loading() == 0
            && let Some((kept, job)) = e.loading.take_if(|(kept, _)| kept.loaded())
        {
            match self.bridge_for(&job.project) {
                Ok(bridge) => {
                    let real_time = bridge.is_some();
                    let render = OfflineRender::ready(
                        kept,
                        &job.project,
                        (self.paths.as_ref(), &self.media),
                        (job.start, job.end, f64::from(job.settings.tail)),
                        bridge,
                    );
                    e.current = Some(Rendering::start(render, job, real_time));
                }
                Err(error) => {
                    e.done += 1;
                    if !e.errors.contains(&error) {
                        e.errors.push(error);
                    }
                }
            }
        }
        let (finished, running): (Vec<_>, Vec<_>) =
            e.writing.into_iter().partition(|h| h.is_finished());
        e.writing = running;
        for handle in finished {
            match handle.join() {
                Ok(Ok(f)) => {
                    e.written += 1;
                    match f.kind {
                        JobKind::Freeze(_) | JobKind::Bounce(_) => e.ready.push(f),
                        JobKind::Consolidate { track, start, end } => {
                            self.apply_consolidate(track, start, end, &f)
                        }
                        JobKind::Stereo { left, right, start } => {
                            self.apply_stereo(left, right, start, &f)
                        }
                        JobKind::Process {
                            clip,
                            reverse,
                            tail,
                        } => self.apply_process(clip, reverse, tail, &f),
                        JobKind::Mix => {}
                    }
                }
                Ok(Err(error)) => e.errors.push(error),
                Err(_) => e.errors.push(tr("the export thread crashed").into()),
            }
        }
        if e.current.is_some()
            || e.loading.is_some()
            || !e.pending.is_empty()
            || !e.writing.is_empty()
        {
            self.exporting = Some(e);
            return;
        }
        if e.errors.is_empty() {
            match self.apply_renders(&e.ready) {
                Ok(message) => self.messages.extend(message.map(str::to_owned)),
                Err(error) => e.errors.push(error),
            }
        }
        self.messages.extend(
            e.errors
                .iter()
                .map(|err| trf!("Export failed: {error}", error = err)),
        );
        if e.written > 0 && !e.freeze {
            self.messages
                .push(trf!("Exported {count} file(s)", count = e.written));
        }
    }

    fn rendered_source(&self, finished: &Finished) -> Source {
        let stored = self
            .paths
            .as_ref()
            .map_or_else(|| finished.path.clone(), |p| p.relativize(&finished.path));
        Source {
            path: stored,
            channels: 2,
            sample_rate: finished.rate,
            frames: finished.frames,
        }
    }

    /// Freezes or bounces the tracks rendered, all of them or none: an instrument frozen without
    /// one of its outputs would lose it. What is said once done.
    fn apply_renders(&mut self, ready: &[Finished]) -> Result<Option<&'static str>, String> {
        let frozen: Vec<TrackId> = ready
            .iter()
            .filter_map(|f| match f.kind {
                JobKind::Freeze(track) => Some(track),
                _ => None,
            })
            .collect();
        let p = self.project();
        let whole = frozen.iter().all(|&track| {
            routing::output_strips(p, track)
                .iter()
                .all(|s| frozen.contains(s) || p.track(*s).is_some_and(|t| t.frozen.is_some()))
        });
        if !whole {
            return Err(
                tr("the outputs of the instrument changed meanwhile: freeze it again").into(),
            );
        }
        let mut message = None;
        for f in ready {
            match f.kind {
                JobKind::Freeze(track) => {
                    self.apply_freeze(track, f);
                    message = Some(tr("Track frozen"));
                }
                JobKind::Bounce(track) => {
                    self.apply_bounce(track, f);
                    message = Some(tr("Track bounced to a new track"));
                }
                _ => {}
            }
        }
        self.history.end_gesture();
        Ok(message)
    }

    fn apply_bounce(&mut self, track: TrackId, finished: &Finished) {
        let source = self.rendered_source(finished);
        self.history.edit_merged(tr("Bounce track"), "bounce", |p| {
            let Some(original) = p.track(track).cloned() else {
                return;
            };
            let source = p.add_source(source);
            let new = p.add_track(&format!("{} (bounce)", original.name));
            p.add_clip(new, source, 0);
            if let Some(t) = p.track_mut(new) {
                // The original's console is in the render.
                t.console = Some(Default::default());
                t.color = original.color;
                t.parent = original.parent;
                t.stereo = true;
                // An output left out of the mix stays out.
                t.mute = original.plugin_output.is_some() && original.mute;
            }
            if let Some(t) = p.track_mut(track) {
                t.mute = true;
            }
            let last = routing::subtree(p, track)
                .iter()
                .filter_map(|id| p.tracks.iter().position(|t| t.id == *id))
                .max();
            if let (Some(last), Some(from)) = (last, p.tracks.iter().position(|t| t.id == new)) {
                let moved = p.tracks.remove(from);
                p.tracks.insert((last + 1).min(p.tracks.len()), moved);
            }
        });
    }

    fn apply_freeze(&mut self, track: TrackId, finished: &Finished) {
        let source = self.rendered_source(finished);
        self.history.edit_merged(tr("Freeze track"), "freeze", |p| {
            let source = p.add_source(source);
            if let Some(t) = p.track_mut(track) {
                t.frozen = Some(Frozen { source, start: 0 });
            }
        });
    }
}

/// Settings of an internal render: float WAV at the project rate.
fn render_settings(tail: f32, normalize: Normalize) -> ExportSettings {
    ExportSettings {
        format: FileFormat::Wav32Float,
        dither: false,
        normalize,
        sample_rate: None,
        tail,
        ..ExportSettings::default()
    }
}

/// Reverses a WAV file in place.
fn reverse_file(path: &std::path::Path) -> Result<(), String> {
    let data = audiostrada_media::load(path).map_err(|e| e.to_string())?;
    let channels: Vec<Vec<f32>> = (0..data.channels())
        .map(|ch| data.channel(ch).iter().rev().copied().collect())
        .collect();
    let reversed = audiostrada_media::AudioData::new(channels, data.sample_rate());
    audiostrada_media::write_wav(path, &reversed).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use audiostrada_core::Source;

    #[test]
    fn a_clip_left_hours_away_adds_a_minute_to_measure_not_hours() {
        let mut p = Project::new("p", 1_000);
        let t = p.add_track("t");
        let s = p.add_source(Source {
            path: "a.wav".into(),
            channels: 1,
            sample_rate: 1_000,
            frames: 10_000,
        });
        for at in [5_000, 30_000, 9_000_000] {
            p.add_clip(t, s, at);
        }
        // A song with gaps under a minute is measured whole, from its start.
        assert_eq!(played(&p)[0], (0, 42_000 + 60_000));
        assert_eq!(played(&p)[1], (9_000_000, 9_012_000));
        assert_eq!(played(&p).len(), 2);
    }

    #[test]
    fn clips_are_rendered_without_the_input_stage_of_their_track() {
        use audiostrada_core::console::{Console, ConsoleModel};
        let mut p = Project::new("p", 48_000);
        let t = p.add_track("t");
        p.console = Console {
            model: ConsoleModel::Iron,
            amount: 50.0,
        };
        let track = p.track_mut(t).unwrap();
        (track.trim_db, track.invert) = (6.0, true);
        let clips = clips_only(&p, t, |_| true, Vec::new()).unwrap();
        assert_eq!(
            (clips.tracks[0].trim_db, clips.tracks[0].invert),
            (0.0, false)
        );
        assert!(!audiostrada_core::console::of_track(&clips, t).colors());
        // A freeze keeps the stage (the engine then leaves it out), but not the master's console.
        let frozen = isolate(&p, t).unwrap();
        assert_eq!(frozen.tracks[0].trim_db, 6.0);
        assert!(audiostrada_core::console::of_track(&frozen, t).colors());
        assert!(!frozen.console.colors());
    }

    #[test]
    fn a_track_rendered_alone_keeps_its_sidechain_key_silent() {
        let mut p = Project::new("p", 48_000);
        let bass = p.add_track("bass");
        let drums = routing::add_bus(&mut p, "drums");
        let kick = p.add_track("kick");
        let other = p.add_track("other");
        routing::set_parent(&mut p, kick, Some(drums)).unwrap();
        p.add_midi_clip(bass, 0, 1_000, Vec::new());
        p.add_midi_clip(kick, 0, 5_000, Vec::new());
        let channel = routing::Channel::Track(bass);
        let id = routing::add_insert(&mut p, channel, "compressor", Default::default()).unwrap();
        routing::find_insert_mut(&mut p, channel, id)
            .unwrap()
            .sidechain = Some(drums);
        let alone = isolate(&p, bass).unwrap();
        assert!(alone.track(other).is_none());
        assert!(!alone.track(drums).unwrap().master_send);
        let kick = alone.track(kick).unwrap();
        assert_eq!((kick.parent, kick.master_send), (Some(drums), true));
        assert_eq!(alone.length(), 1_000, "no longer than the track itself");
    }
}
