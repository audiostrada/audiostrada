//! Development aid: with `AUDIOSTRADA_PROBE=1`, tells the acceptance suite (`scripts/uitest`),
//! through the control channel, what every window shows and where, on the desktop: the controls
//! as the accessibility tree names them, and the texts painted. The suite then uses the mouse
//! and the keyboard as a user does.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use eframe::egui::{self, Rect, Shape, accesskit, epaint::ClippedShape};
use serde_json::{Value, json};

use crate::control;
use crate::document::Document;
use crate::windowing::{self, Area};

/// Whether the application was started for the suite.
pub(crate) fn enabled() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("AUDIOSTRADA_PROBE").is_some_and(|v| v == "1"));
    *ON
}

/// A window as of its last pass.
struct Seen {
    title: String,
    /// The window it is drawn by, for a menu.
    inner: Rect,
    area: Area,
    scale: f32,
    focused: bool,
    passes: u64,
    at: Instant,
    controls: Vec<Value>,
    texts: Vec<Value>,
}

#[derive(Default)]
struct Notes {
    windows: HashMap<egui::ViewportId, Seen>,
    /// The window each canvas (the timeline, the notes) was last drawn in.
    canvases: HashMap<&'static str, egui::ViewportId>,
}

static NOTES: LazyLock<Mutex<Notes>> = LazyLock::new(Mutex::default);

fn notes() -> MutexGuard<'static, Notes> {
    NOTES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Watches every window's passes (once, at startup).
pub(crate) fn install(ctx: &egui::Context) {
    if enabled() {
        ctx.add_plugin(Probe::default());
    }
}

/// The current window draws the canvas `name`.
pub(crate) fn canvas(ctx: &egui::Context, name: &'static str) {
    if enabled() {
        notes().canvases.insert(name, ctx.viewport_id());
    }
}

/// Where the canvas `name` shows a place of it, on the desktop.
fn on_desktop(ctx: &egui::Context, name: &str, at: egui::Pos2) -> Option<[f32; 2]> {
    let notes = notes();
    let window = notes.windows.get(notes.canvases.get(name)?)?;
    let [x, y, ..] = windowing::on_desktop(ctx, window.inner, Rect::from_min_max(at, at));
    Some([x, y])
}

/// Where a time is on a canvas, which the accessibility tree does not tell: `canvas` is
/// "timeline" (`track`, `at`, `height` from 0 to 1 or `down` points from the clips' top),
/// "take" (`track`, `take`, `at`), "ruler" (`at`), "lane" (`track`, `lane`, `at`, `value`),
/// "audio" (`at`, `height`) for the audio editor, or "notes" (`at`, `key`, or `value` for the
/// lane under the notes).
pub(crate) fn spot(
    ctx: &egui::Context,
    views: &mut crate::Views,
    doc: &Document,
    args: &Value,
) -> Result<Value, String> {
    let number = |name: &str| args.get(name).and_then(Value::as_f64).map(|v| v as f32);
    let text = |name: &str| args.get(name).and_then(Value::as_str);
    let canvas = text("canvas").unwrap_or("timeline");
    let rate = doc.project().sample_rate;
    let time = control::seconds_to_samples(args.get("at"), rate).unwrap_or(0);
    let track = || control::track_id(doc, args.get("track"));
    let timeline = &views.timeline;
    let (name, place) = match canvas {
        "timeline" => {
            let area = timeline.clips_area(track()?, time, time);
            let down = |r: Rect| match number("down") {
                Some(points) if points < 0.0 => r.bottom() + points,
                Some(points) => r.top() + points,
                None => r.top() + r.height() * number("height").unwrap_or(0.75),
            };
            ("timeline", area.map(|r| egui::pos2(r.left(), down(r))))
        }
        "take" => {
            let take = number("take").unwrap_or(0.0) as usize;
            ("timeline", timeline.take_place(track()?, take, time))
        }
        "ruler" => ("timeline", Some(timeline.ruler_at(time))),
        "audio" => {
            let height = number("height").unwrap_or(0.5);
            ("timeline", timeline.audio_editor_at(time, height))
        }
        "lane" => {
            let (lane, value) = (text("lane").unwrap_or(""), number("value").unwrap_or(0.0));
            let place = timeline.lane_at(track()?, lane, time, value);
            ("timeline", place)
        }
        "notes" => {
            let key = number("key").unwrap_or(60.0) as u8;
            let piano = if views.timeline.note_editor_open() {
                views.timeline.note_piano_any()
            } else {
                &mut views.piano
            };
            let value = number("value");
            let places = piano.spots(time, key, value.unwrap_or(0.0));
            let place = places.map(|(note, lane)| if value.is_some() { lane } else { note });
            ("notes", place)
        }
        other => return Err(format!("no canvas {other}")),
    };
    let shift = egui::vec2(number("right").unwrap_or(0.0), 0.0);
    place
        .filter(|p| p.is_finite())
        .and_then(|p| on_desktop(ctx, name, p + shift))
        .map(|p| json!(p))
        .ok_or_else(|| format!("{canvas} does not show it"))
}

/// Every window open, with what it shows, in the system's units.
pub(crate) fn look(ctx: &egui::Context) -> Value {
    let open: Vec<egui::ViewportId> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
    let mut notes = notes();
    notes.windows.retain(|id, _| open.contains(id));
    let windows: Vec<Value> = notes
        .windows
        .iter()
        .map(|(id, w)| {
            json!({
                "id": format!("{:x}", id.0.value()),
                "main": *id == egui::ViewportId::ROOT,
                "title": w.title,
                "area": w.area,
                "scale": w.scale,
                "focused": w.focused,
                "passes": w.passes,
                "age": w.at.elapsed().as_secs_f32(),
                "controls": w.controls,
                "texts": w.texts,
            })
        })
        .collect();
    json!({ "windows": windows })
}

#[derive(Default)]
struct Probe {
    /// The window whose pass just ended: its output comes next.
    ended: Option<egui::ViewportId>,
}

impl egui::Plugin for Probe {
    fn debug_name(&self) -> &'static str {
        "audiostrada-probe"
    }

    fn on_begin_pass(&mut self, ui: &mut egui::Ui) {
        // The system's own readers turn it off when they leave.
        ui.ctx().enable_accesskit();
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx();
        let id = ctx.viewport_id();
        self.ended = Some(id);
        let Some(inner) = ctx.input(|i| i.viewport().inner_rect) else {
            return;
        };
        // winit reports no title on X11: a menu's is the one it was given.
        let title = windowing::title_of(ctx, id)
            .filter(|t| !t.is_empty() || id == egui::ViewportId::ROOT)
            .or_else(|| ctx.viewport(|v| v.builder.title.clone()))
            .unwrap_or_default();
        let content = Rect::from_min_size(egui::Pos2::ZERO, inner.size());
        let mut notes = notes();
        let seen = notes.windows.entry(id).or_insert_with(|| Seen {
            title: String::new(),
            inner,
            area: [0.0; 4],
            scale: 1.0,
            focused: false,
            passes: 0,
            at: Instant::now(),
            controls: Vec::new(),
            texts: Vec::new(),
        });
        seen.title = title;
        seen.inner = inner;
        seen.area = windowing::on_desktop(ctx, inner, content);
        seen.scale = ctx.pixels_per_point();
        seen.focused = ctx.input(|i| i.focused);
        seen.passes += 1;
        seen.at = Instant::now();
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let Some(id) = self.ended.take() else {
            return;
        };
        let mut notes = notes();
        let Some(seen) = notes.windows.get_mut(&id) else {
            return;
        };
        let inner = seen.inner;
        let place = |rect: Rect| windowing::on_desktop(ctx, inner, rect);
        let content = Rect::from_min_size(egui::Pos2::ZERO, inner.size());
        seen.texts = painted(&output.shapes)
            .into_iter()
            .filter(|(_, rect)| content.intersects(*rect))
            .map(|(text, rect)| json!([text, place(rect.intersect(content))]))
            .collect();
        if let Some(update) = &output.platform_output.accesskit_update {
            seen.controls = controls(update, content)
                .into_iter()
                .map(|(mut control, rect)| {
                    control["area"] = json!(place(rect));
                    control
                })
                .collect();
        }
    }
}

/// The texts painted, from the back to the front, each with the part of it not cut off.
pub(crate) fn painted(shapes: &[ClippedShape]) -> Vec<(String, Rect)> {
    fn add(shape: &Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| add(s, clip, out)),
            Shape::Text(text) => {
                let rect = text.visual_bounding_rect().intersect(clip);
                if rect.is_positive() {
                    out.push((text.galley.text().to_owned(), rect));
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        add(&s.shape, s.clip_rect, &mut out);
    }
    out
}

/// The controls of a window's accessibility tree that can be reached within `content`.
fn controls(update: &accesskit::TreeUpdate, content: Rect) -> Vec<(Value, Rect)> {
    let names: HashMap<accesskit::NodeId, &str> = update
        .nodes
        .iter()
        .filter_map(|(id, n)| Some((*id, n.label().or_else(|| n.value())?)))
        .collect();
    update
        .nodes
        .iter()
        .filter_map(|(_, node)| {
            let b = node.bounds()?;
            let rect = Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            )
            .intersect(content);
            if !rect.is_positive() {
                return None;
            }
            let mut control = json!({"role": format!("{:?}", node.role())});
            let name = node.label().map(str::to_owned).or_else(|| {
                let of = node.labelled_by().iter().filter_map(|id| names.get(id));
                let name = of.copied().collect::<Vec<_>>().join(" ");
                (!name.is_empty()).then_some(name)
            });
            if let Some(name) = name {
                control["name"] = json!(name);
            }
            if let Some(value) = node.value() {
                control["value"] = json!(value);
            }
            if let Some(number) = node.numeric_value() {
                control["number"] = json!(number);
            }
            if let Some(on) = node.toggled() {
                control["on"] = json!(on == accesskit::Toggled::True);
            }
            if node.is_disabled() {
                control["disabled"] = json!(true);
            }
            Some((control, rect))
        })
        .collect()
}
