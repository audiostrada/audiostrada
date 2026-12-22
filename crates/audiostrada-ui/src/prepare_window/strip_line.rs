//! Express Mix elsewhere in the interface: its menu, its line on a strip, and what assistants
//! ask for.

use super::*;

/// The tracks a menu of `track` acts on: the selection when it holds it, else that track.
fn targets(doc: &Document, track: TrackId) -> Vec<TrackId> {
    if doc.selected_tracks().contains(&track) {
        doc.selected_tracks().to_vec()
    } else {
        vec![track]
    }
}

fn menu_items(ui: &mut Ui, doc: &mut Document, tracks: &[TrackId]) {
    for (mode, label, hint) in [
        (
            Mode::Clean,
            tr("Clean up…"),
            tr("Useless lows, resonances, plosives and sibilance, bleed"),
        ),
        (
            Mode::BringOut,
            tr("Bring out…"),
            tr("The instrument's colour, an even level"),
        ),
        (Mode::Both, tr("Both…"), tr("Clean up, then bring out")),
    ] {
        if ui.button(label).on_hover_text(hint).clicked() {
            request(ui.ctx(), tracks, mode);
            ui.close();
        }
    }
    let project = doc.project();
    let prepared = tracks
        .iter()
        .any(|t| project.track(*t).is_some_and(|t| t.prepared.is_some()));
    ui.separator();
    if ui
        .add_enabled(prepared, egui::Button::new(tr("Remove the Express Mix")))
        .clicked()
    {
        let tracks = tracks.to_vec();
        doc.history_mut().edit(tr("Remove the Express Mix"), |p| {
            for t in tracks {
                write::unprepare(p, t);
            }
            write::tidy_space(p);
        });
        ui.close();
    }
    let bypassed = is_bypassed(doc.project(), tracks);
    let label = if bypassed {
        tr("Turn the Express Mix back on")
    } else {
        tr("Bypass the Express Mix")
    };
    if ui
        .add_enabled(prepared, egui::Button::new(label))
        .on_hover_text(tr(
            "Compares with the track as it was, without losing anything",
        ))
        .clicked()
    {
        set_bypassed(doc, tracks, !bypassed);
        ui.close();
    }
}

/// Some of `tracks` have their preparation bypassed.
fn is_bypassed(project: &Project, tracks: &[TrackId]) -> bool {
    tracks.iter().any(|t| {
        project
            .track(*t)
            .and_then(|t| t.prepared.as_ref())
            .is_some_and(|p| p.bypassed.is_some())
    })
}

/// Bypasses the preparation of `tracks`, or puts it back, in one undo step.
pub(super) fn set_bypassed(doc: &mut Document, tracks: &[TrackId], on: bool) {
    let label = if on {
        tr("Bypass the Express Mix")
    } else {
        tr("Turn the Express Mix back on")
    };
    doc.history_mut().edit(label, |p| {
        for &t in tracks {
            write::set_bypassed(p, t, on);
        }
    });
}

/// The preparation's submenu, in a track's menu.
pub fn menu(ui: &mut Ui, doc: &mut Document, tracks: &[TrackId]) {
    ui.menu_button(tr("Express Mix"), |ui| menu_items(ui, doc, tracks));
}

/// A mixer strip's line of the preparation: the button preparing the track (lit once it is
/// prepared; right-click for the menu) and the bypass of what it did, beside it.
pub fn strip_line(ui: &mut Ui, doc: &mut Document, track: TrackId, width: f32) {
    let p = theme::current(ui);
    let prepared = doc.project().track(track).and_then(|t| t.prepared.clone());
    if prepared
        .as_ref()
        .is_some_and(|d| write::is_space(&d.instrument))
    {
        // Its room kept: the strip's lists line up with the others'.
        ui.horizontal(|ui| ui.allocate_exact_size(vec2(width - 2.0, 15.0), Sense::hover()));
        return;
    }
    let done = prepared.as_ref().filter(|d| d.cleaned || d.brought_out);
    let bypassed = done.is_some_and(|d| d.bypassed.is_some());
    let tracks = targets(doc, track);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // Drawn as the strip's other small buttons (Rack, Bypass): lit while it is applied.
        let (rect, response) = ui.allocate_exact_size(vec2(width - 17.0, 15.0), Sense::click());
        let hovered = response.hovered();
        let lit = done.is_some() && !bypassed;
        let fill = if lit {
            theme::mix(p.surface, EXPRESS, if hovered { 0.95 } else { 0.8 })
        } else if hovered {
            p.hover
        } else {
            p.surface
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, fill);
        if !lit {
            painter.rect_stroke(
                rect,
                3.0,
                Stroke::new(1.0, Color32::from_black_alpha(if p.dark { 90 } else { 40 })),
                StrokeKind::Inside,
            );
        }
        let ink = if lit {
            theme::text_on(fill)
        } else if hovered {
            p.text
        } else {
            theme::mix(p.weak, p.text, 0.35)
        };
        let text = if bypassed {
            tr("Bypassed")
        } else {
            tr("Express Mix")
        };
        let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(9.0), ink);
        let left = rect.center().x - (galley.size().x + 13.0) / 2.0;
        paint_faders(
            painter,
            Rect::from_min_size(pos2(left, rect.center().y - 4.5), vec2(9.0, 9.0)),
            ink,
        );
        painter.with_clip_rect(rect.shrink(1.0)).galley(
            pos2(left + 13.0, rect.center().y - galley.size().y / 2.0),
            galley,
            ink,
        );
        let hint = match done {
            Some(done) => {
                let instrument = Instrument::from_id(&done.instrument).unwrap_or(Instrument::Other);
                let what = match (done.cleaned, done.brought_out) {
                    (true, true) => tr("cleaned up and brought out"),
                    (true, false) => tr("cleaned up"),
                    _ => tr("brought out"),
                };
                trf!(
                    "Express Mix as: {instrument}, {what}. Click to redo it, right-click to remove it",
                    instrument = tr(instrument.name()),
                    what = what
                )
            }
            None => {
                tr("Express Mix: clean the track up, bring it out (right-click for more)").to_owned()
            }
        };
        let response = response
            .on_hover_text(hint)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            request(ui.ctx(), &tracks, Mode::Both);
        }
        egui::Popup::context_menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let name = doc
                    .project()
                    .track(track)
                    .map(|t| t.name.clone())
                    .unwrap_or_default();
                let title = if tracks.len() > 1 {
                    trf!("Express Mix: {count} tracks", count = tracks.len())
                } else {
                    trf!("Express Mix: “{name}”", name = name)
                };
                ui.label(RichText::new(title).small().weak());
                menu_items(ui, doc, &tracks);
            });
        // The bypass: lit while what the preparation did is switched off.
        let (rect, response) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::click());
        let enabled = done.is_some();
        let fill = if bypassed {
            theme::MUTE
        } else if enabled && response.hovered() {
            p.hover
        } else {
            p.surface
        };
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, fill);
        if !bypassed {
            painter.rect_stroke(
                rect,
                3.0,
                Stroke::new(1.0, Color32::from_black_alpha(if p.dark { 90 } else { 40 })),
                StrokeKind::Inside,
            );
        }
        let ink = if bypassed {
            theme::text_on(theme::MUTE)
        } else if enabled {
            p.text
        } else {
            p.weak.gamma_multiply(0.5)
        };
        paint_power(painter, rect.center(), 4.0, ink);
        if enabled {
            let hint = if bypassed {
                tr("The Express Mix is bypassed: click to hear it again")
            } else {
                tr("Bypass the Express Mix, to compare with the track as it was")
            };
            if response
                .on_hover_text(hint)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                let prepared: Vec<TrackId> = tracks
                    .iter()
                    .copied()
                    .filter(|t| {
                        doc.project()
                            .track(*t)
                            .is_some_and(|t| t.prepared.is_some())
                    })
                    .collect();
                set_bypassed(doc, &prepared, !bypassed);
            }
        }
    });
}

/// Express Mix's mark: three faders at their places, in `rect`.
fn paint_faders(painter: &egui::Painter, rect: Rect, ink: Color32) {
    let stroke = Stroke::new(1.1, ink.gamma_multiply(0.7));
    for (k, at) in [0.35f32, 0.7, 0.5].into_iter().enumerate() {
        let x = rect.left() + rect.width() * (0.2 + 0.3 * k as f32);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], stroke);
        let y = rect.top() + rect.height() * at;
        painter.rect_filled(
            Rect::from_center_size(pos2(x, y), vec2(rect.width() * 0.26, 2.6)),
            1.0,
            ink,
        );
    }
}

/// A power symbol: an open ring and its bar.
fn paint_power(painter: &egui::Painter, c: egui::Pos2, r: f32, ink: Color32) {
    use std::f32::consts::PI;
    let stroke = Stroke::new(1.3, ink);
    let points: Vec<egui::Pos2> = (0..=20)
        .map(|i| {
            let a = -PI / 2.0 + 0.6 + (2.0 * PI - 1.2) * i as f32 / 20.0;
            pos2(c.x + r * a.cos(), c.y + r * a.sin())
        })
        .collect();
    painter.add(egui::Shape::line(points, stroke));
    painter.line_segment([c - vec2(0.0, r + 1.0), c - vec2(0.0, 1.0)], stroke);
}

/// The mixer's button preparing every track at once (not the buses nor the VCAs): its mark
/// and its name.
pub fn all_button(ui: &mut Ui, doc: &Document) {
    let p = theme::current(ui);
    let text = tr("Express Mix");
    let font = theme::strong(13.0);
    let width = ui.fonts_mut(|f| {
        f.layout_no_wrap(text.to_owned(), font.clone(), p.text)
            .size()
            .x
    });
    let height = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(width + 36.0, height), Sense::click());
    let fill = theme::mix(
        p.surface,
        EXPRESS,
        if response.hovered() { 0.95 } else { 0.8 },
    );
    let ink = theme::text_on(fill);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, ink);
    let painter = ui.painter();
    painter.rect_filled(rect, radius(&p), fill);
    paint_faders(
        painter,
        Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(12.0, 12.0)),
        ink,
    );
    painter.galley(
        pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0),
        galley,
        ink,
    );
    if response
        .on_hover_text(tr(
            "Cleans up and brings out every track (not the buses): each one is listened to, \
             then you hear the proposal and leave out the tracks you want",
        ))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        request(ui.ctx(), &every_track(doc), Mode::Both);
    }
}

/// The mixer's switch of the whole Express Mix, lit while it is off; true when clicked.
pub fn switch_button(ui: &mut Ui, doc: &Document) -> bool {
    if !write::any(doc.project()) {
        return false;
    }
    let p = theme::current(ui);
    let off = doc.project().express_off.is_some();
    let side = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let fill = if off {
        theme::MUTE
    } else if response.hovered() {
        p.hover
    } else {
        p.surface
    };
    let ink = if off { theme::text_on(fill) } else { p.text };
    ui.painter().rect_filled(rect, radius(&p), fill);
    paint_power(ui.painter(), rect.center(), 5.0, ink);
    let hint = if off {
        tr("The Express Mix is off: click to switch it back on")
    } else {
        tr("Switches the whole Express Mix off, to hear and export the song without it")
    };
    response
        .on_hover_text(hint)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// An Express Mix asked without its window: what is given replaces the settings last applied.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub tracks: Vec<TrackId>,
    /// Doses, 0 to 1.
    pub clean: Option<f32>,
    pub bring: Option<f32>,
    pub depth: Option<f32>,
    pub ambience: Option<f32>,
    pub wide: Option<f32>,
    pub balance: Option<f32>,
    pub intensity: Option<f32>,
    pub style: Option<Character>,
    pub buses: Option<bool>,
    pub headroom: Option<bool>,
    /// The instruments of tracks, where the names do not tell.
    pub instruments: Vec<(TrackId, Instrument)>,
}

/// Measures the tracks, proposes and applies, as the window does on Apply; the tracks done.
pub fn run(doc: &mut Document, request: &Request) -> Result<usize, String> {
    let mode = Mode::Both;
    let mut window = PrepareWindow::default();
    window.open(doc, request.tracks.clone(), mode);
    // Nobody to check the tracks: the proposal is heard, and measured, at once.
    if window.view == View::Check {
        window.view = View::Overview;
    }
    let unit = |v: f32| v.clamp(0.0, 1.0);
    if let Some(v) = request.clean {
        window.clean = Strength(unit(v));
    }
    if let Some(v) = request.bring {
        window.bring = Strength(unit(v));
    }
    if let Some(c) = request.style {
        window.flavor.character = c;
        (window.depth, window.ambience, window.wide) = c.place();
    }
    if let Some(v) = request.depth {
        window.depth = unit(v);
    }
    if let Some(v) = request.ambience {
        window.ambience = unit(v);
    }
    if let Some(v) = request.wide {
        window.wide = unit(v);
    }
    if let Some(v) = request.intensity {
        window.flavor.amount = unit(v);
    }

    if let Some(on) = request.buses {
        window.grouping = on;
    }
    if let Some(on) = request.headroom {
        window.headroom = on;
    }
    if let Some(v) = request.balance {
        window.balance = unit(v);
    }
    // Every track asked for is mixed, new or left out last time.
    for row in &mut window.rows {
        row.included = true;
        row.new = false;
    }
    let started = std::time::Instant::now();
    loop {
        // The instruments given, as soon as their tracks are measured.
        for row in &mut window.rows {
            if let State::Ready(r) = &mut row.state
                && let Some(&(_, i)) = request.instruments.iter().find(|x| x.0 == row.track)
                && r.instrument != i
            {
                r.instrument = i;
                r.guess = Guess::Chosen;
                r.steps.clear();
            }
        }
        if !window.advance(doc, mode) {
            break;
        }
        if started.elapsed() > std::time::Duration::from_secs(900) {
            window.cancel(doc);
            return Err("the tracks took too long to measure".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let done = window
        .rows
        .iter()
        .filter(|r| r.included && matches!(r.state, State::Ready(_)))
        .count();
    if done == 0 {
        window.cancel(doc);
        return Err("no track could be measured".into());
    }
    window.apply(doc, mode);
    Ok(done)
}

/// The tracks an Express Mix of the whole song takes: the audio ones, not the buses.
pub fn every_track(doc: &Document) -> Vec<TrackId> {
    doc.project()
        .tracks
        .iter()
        .filter(|t| t.kind == audiostrada_core::TrackKind::Audio)
        .map(|t| t.id)
        .collect()
}
