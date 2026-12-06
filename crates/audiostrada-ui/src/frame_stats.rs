//! Development aid: `AUDIOSTRADA_FRAME_STATS=1` prints, every second, the frames drawn and the
//! time the interface spent building them, in all and by panel.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use eframe::egui;

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("AUDIOSTRADA_FRAME_STATS").is_some())
}

#[derive(Default)]
struct Stats {
    since: Option<Instant>,
    frames: u32,
    busy: Duration,
    longest: Duration,
    parts: Vec<(&'static str, Duration)>,
    causes: Vec<(String, u32)>,
}

thread_local! {
    static STATS: RefCell<Stats> = RefCell::default();
}

/// Times a part of the frame until dropped.
pub struct Scope(Option<(&'static str, Instant)>);

pub fn scope(name: &'static str) -> Scope {
    Scope(enabled().then(|| (name, Instant::now())))
}

impl Drop for Scope {
    fn drop(&mut self) {
        if let Some((name, started)) = self.0.take() {
            let spent = started.elapsed();
            STATS.with_borrow_mut(|s| match s.parts.iter_mut().find(|p| p.0 == name) {
                Some(part) => part.1 += spent,
                None => s.parts.push((name, spent)),
            });
        }
    }
}

/// Counts a frame of the main window that took `spent` to build, asked for by `ctx`'s repaint
/// requests (none: input).
pub fn frame(spent: Duration, ctx: &egui::Context) {
    if !enabled() {
        return;
    }
    let causes = ctx.repaint_causes();
    STATS.with_borrow_mut(|s| {
        let cause = match causes.first() {
            Some(c) => format!("{}:{}", c.file.rsplit('/').next().unwrap_or(c.file), c.line),
            None => "input".to_string(),
        };
        match s.causes.iter_mut().find(|c| c.0 == cause) {
            Some(c) => c.1 += 1,
            None => s.causes.push((cause, 1)),
        }
        let now = Instant::now();
        let since = *s.since.get_or_insert(now);
        s.frames += 1;
        s.busy += spent;
        s.longest = s.longest.max(spent);
        if now - since >= Duration::from_secs(1) {
            let ms = |d: Duration| d.as_secs_f64() * 1000.0;
            let mut parts = std::mem::take(&mut s.parts);
            parts.sort_by_key(|p| std::cmp::Reverse(p.1));
            let parts: Vec<String> = parts
                .iter()
                .map(|(name, d)| format!("{name} {:.1}", ms(*d) / f64::from(s.frames)))
                .collect();
            let mut causes = std::mem::take(&mut s.causes);
            causes.sort_by_key(|c| std::cmp::Reverse(c.1));
            let causes: Vec<String> = causes
                .iter()
                .take(3)
                .map(|(c, n)| format!("{c} {n}"))
                .collect();
            eprintln!(
                "frames {} | build {:.1} ms avg, {:.1} max | {} | asked by {}",
                s.frames,
                ms(s.busy) / f64::from(s.frames),
                ms(s.longest),
                parts.join(", "),
                causes.join(", ")
            );
            *s = Stats {
                since: Some(now),
                ..Stats::default()
            };
        }
    });
}
