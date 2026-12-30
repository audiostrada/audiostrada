//! The global bypass heard at the same loudness: the whole mix is rendered in the background
//! with its effects and without them, and the main output makes up the difference while
//! every effect is bypassed.

use std::time::{Duration, Instant};

use audiostrada_core::Project;
use audiostrada_engine::export::KeptRender;

use super::{Document, Measuring};

/// Quiet time after a change before measuring again.
const SETTLE: Duration = Duration::from_millis(1500);
/// The difference made up at most (dB).
const RANGE: f32 = 24.0;

/// The mix measured in the background: with its effects, then without them.
#[derive(Debug)]
struct Run {
    render: Measuring,
    /// The project without its effects, until it is its turn.
    without: Option<Project>,
    /// The loudness with the effects (`None` for silence).
    with: Option<f64>,
    revision: u64,
}

#[derive(Debug, Default)]
pub(super) struct Matching {
    run: Option<Run>,
    /// What the last render leaves for the next one: its plugins stay loaded.
    kept: Option<Box<KeptRender>>,
    /// What the mix loses without its effects (dB), and for which revision.
    gap: Option<(f32, u64)>,
    /// The revision last seen, and since when.
    seen: Option<(u64, Instant)>,
}

impl Document {
    /// While the global bypass is heard at the same loudness: how much the mix without its
    /// effects is raised (dB), and whether it is being measured again.
    pub fn matched_bypass(&self) -> (Option<f32>, bool) {
        let m = &self.matching;
        (m.gap.map(|g| g.0), m.run.is_some())
    }

    fn measure_loudness(&self, project: Project, kept: Option<Box<KeptRender>>) -> Measuring {
        Measuring::start(project, kept, &self.media, self.player.plugins())
    }

    /// Measures again once the project rests after a change, and sets the gain heard.
    pub(super) fn poll_matching(&mut self) {
        let project = self.history.project();
        if !project.all_fx_matched || project.length() == 0 {
            self.matching = Matching::default();
            self.player.set_matched_gain(0.0);
            return;
        }
        let revision = self.history.revision();
        let mut m = std::mem::take(&mut self.matching);
        if m.seen.is_none_or(|s| s.0 != revision) {
            m.seen = Some((revision, Instant::now()));
        }
        if let Some(run) = m.run.take() {
            self.advance_matching(&mut m, run);
        } else if let Some(kept) = &mut m.kept {
            kept.update();
        }
        let stale = m.gap.is_none_or(|g| g.1 != revision);
        let rested = m.seen.is_some_and(|s| s.1.elapsed() >= SETTLE);
        if m.run.is_none() && stale && rested {
            let mut with = project.clone();
            with.all_fx_off = false;
            let mut without = project.clone();
            without.all_fx_off = true;
            m.run = Some(Run {
                render: self.measure_loudness(with, m.kept.take()),
                without: Some(without),
                with: None,
                revision,
            });
        }
        let gap = m.gap.map_or(0.0, |g| g.0);
        self.matching = m;
        let heard = if self.history.project().all_fx_off {
            gap
        } else {
            0.0
        };
        self.player.set_matched_gain(heard);
    }

    fn advance_matching(&self, m: &mut Matching, mut run: Run) {
        let plugins = self.player.plugins();
        let done = run
            .render
            .advance(self.paths.as_ref(), &self.media, plugins);
        let Some(done) = done else {
            m.run = Some(run);
            return;
        };
        let loudness = done.ok().and_then(|d| d.loudness);
        let kept = run.render.keep();
        if let Some(without) = run.without {
            m.run = Some(Run {
                render: self.measure_loudness(without, kept),
                without: None,
                with: loudness,
                revision: run.revision,
            });
            return;
        }
        m.kept = kept;
        let gap = match (run.with, loudness) {
            (Some(with), Some(without)) => ((with - without) as f32).clamp(-RANGE, RANGE),
            _ => 0.0,
        };
        m.gap = Some((gap, run.revision));
    }
}
