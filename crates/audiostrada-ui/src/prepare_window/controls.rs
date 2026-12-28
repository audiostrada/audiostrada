//! The window's own controls and drawings: chips, rows, tiles, faders, doses, the spectrum.

use super::*;

pub(super) fn segment_corners(p: &Palette, k: usize, count: usize) -> egui::CornerRadius {
    let r = radius(p) as u8;
    egui::CornerRadius {
        nw: if k == 0 { r } else { 0 },
        sw: if k == 0 { r } else { 0 },
        ne: if k + 1 == count { r } else { 0 },
        se: if k + 1 == count { r } else { 0 },
    }
}

/// A button of the window's bars, as wide as its text.
pub(super) fn chip(ui: &mut Ui, id: impl egui::AsIdSalt, text: &str, face: Face) -> Response {
    let corners = egui::CornerRadius::same(radius(&theme::current(ui)) as u8);
    chip_with(ui, id, text, face, corners)
}

pub(super) fn chip_with(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    text: &str,
    face: Face,
    corners: egui::CornerRadius,
) -> Response {
    let p = theme::current(ui);
    let width = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::strong(12.0), p.text)
        .size()
        .x
        + 26.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    text_button(ui, rect, ui.scope_id().with(id), text, face, corners)
}

/// A small switch.
pub(super) fn toggle(ui: &mut Ui, p: &Palette, on: &mut bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 16.0), Sense::click());
    switch(ui, p, rect, response, on)
}

pub(super) fn switch(
    ui: &Ui,
    p: &Palette,
    rect: Rect,
    mut response: Response,
    on: &mut bool,
) -> Response {
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let fill = if *on {
        theme::mix(p.surface, p.accent, 0.8)
    } else {
        field_fill(p)
    };
    ui.painter().rect(
        rect,
        8.0,
        fill,
        Stroke::new(1.0, line_edge(p)),
        StrokeKind::Inside,
    );
    let x = if *on {
        rect.right() - 8.0
    } else {
        rect.left() + 8.0
    };
    ui.painter().circle_filled(
        pos2(x, rect.center().y),
        5.0,
        if *on { Color32::WHITE } else { p.weak },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A track of the list; returns whether it was clicked and whether its proposal changed.
#[allow(clippy::too_many_arguments)]
pub(super) fn track_row(
    ui: &mut Ui,
    p: &Palette,
    doc: &mut Document,
    row: &mut Row,
    k: usize,
    (shown, movable): (bool, bool),
    mode: Mode,
    strengths: Doses,
) -> (bool, bool) {
    let sense = if movable {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), sense);
    if movable {
        response.dnd_set_drag_payload(Item::Track(row.track));
    }
    let painter = ui.painter().clone();
    let fill = if response.dragged() {
        theme::mix(p.surface, row.color, 0.3)
    } else if shown {
        theme::mix(p.surface, row.color, 0.22)
    } else if response.hovered() {
        p.hover
    } else {
        Color32::TRANSPARENT
    };
    let unknown =
        row.included && matches!(&row.state, State::Ready(r) if r.guess == Guess::Unknown);
    let stroke = if unknown {
        Stroke::new(1.0, WARN.gamma_multiply(0.8))
    } else if shown {
        Stroke::new(1.0, theme::mix(p.surface, row.color, 0.6))
    } else {
        Stroke::NONE
    };
    painter.rect(rect, radius(p), fill, stroke, StrokeKind::Inside);
    painter.rect_filled(
        Rect::from_min_size(
            rect.left_top() + vec2(4.0, 9.0),
            vec2(3.0, rect.height() - 18.0),
        ),
        1.5,
        row.color,
    );
    let mut changed = false;
    let failed = matches!(row.state, State::Failed(_));
    let id = ui.scope_id().with(("row", k));
    let on = Rect::from_min_size(
        pos2(rect.left() + 14.0, rect.top() + 10.0),
        vec2(28.0, 16.0),
    );
    if !failed
        && switch(
            ui,
            p,
            on,
            ui.interact(on, id.with("on"), Sense::click()),
            &mut row.included,
        )
        .on_hover_text(tr("Off, this track is left as it is"))
        .changed()
    {
        changed = true;
    }
    // Mute and solo, to hear the proposal in the mix or alone.
    let (mute, solo) = doc
        .project()
        .track(row.track)
        .map_or((false, false), |t| (t.mute, t.solo));
    let solo_rect = Rect::from_min_size(
        pos2(rect.right() - 28.0, rect.top() + 9.0),
        vec2(20.0, 18.0),
    );
    let mute_rect = solo_rect.translate(vec2(-24.0, 0.0));
    for (rect, link, letter, on, color, hint) in [
        (mute_rect, Link::Mute, "M", mute, theme::MUTE, tr("Mute")),
        (solo_rect, Link::Solo, "S", solo, theme::SOLO, tr("Solo")),
    ] {
        let response = ui.interact(rect, id.with(letter), Sense::click());
        theme::flat_toggle(ui, rect, &response, letter, on, color);
        if response.on_hover_text(hint).clicked() {
            doc.history_mut()
                .modify_unrecorded(|project| groups::set_switch(project, row.track, link, !on));
        }
    }
    let left = on.right() + 10.0;
    let ink = if row.included && !failed {
        p.text
    } else {
        p.weak
    };
    painter
        .with_clip_rect(Rect::from_min_max(
            pos2(left, rect.top()),
            pos2(
                mute_rect.left() - if row.new { 70.0 } else { 6.0 },
                rect.bottom(),
            ),
        ))
        .text(
            pos2(left, on.center().y),
            Align2::LEFT_CENTER,
            &row.name,
            theme::strong(12.5),
            ink,
        );
    if row.new {
        new_tag(ui, p, pos2(mute_rect.left() - 8.0, on.center().y));
    }
    let line = Rect::from_min_max(
        pos2(left, rect.top() + 29.0),
        pos2(rect.right() - 8.0, rect.bottom() - 4.0),
    );
    let small = FontId::proportional(10.5);
    match &mut row.state {
        State::Failed(e) => {
            painter.text(
                line.left_center(),
                Align2::LEFT_CENTER,
                e.as_str(),
                small,
                theme::MUTE,
            );
        }
        State::Ready(r) => {
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(line)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().interact_size.y = 18.0;
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let bus = row.bus.as_ref();
                    if instrument_combo(ui, ("instrument", k), r, bus.is_some(), 160.0) {
                        r.steps =
                            propose(&r.analysis, r.instrument, mode, strengths, bus, &row.hands);
                        changed = true;
                    }
                },
            );
        }
        state => {
            let progress = match state {
                State::Measuring(m) => m.progress(),
                State::Analysing(..) => 1.0,
                _ => 0.0,
            };
            let text = if matches!(state, State::Queued) {
                tr("Waiting")
            } else {
                tr("Listening…")
            };
            painter.text(
                line.left_center() - vec2(0.0, 3.0),
                Align2::LEFT_CENTER,
                text,
                small,
                p.weak,
            );
            let bar = Rect::from_min_size(
                pos2(line.left(), line.center().y + 6.0),
                vec2(line.width().min(150.0), 3.0),
            );
            painter.rect_filled(bar, 1.5, field_fill(p));
            painter.rect_filled(
                bar.with_max_x(bar.left() + bar.width() * progress.clamp(0.0, 1.0)),
                1.5,
                p.accent,
            );
        }
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    (response.clicked(), changed)
}

/// Marks a track that was not there at the last Express Mix, ending at `right`.
fn new_tag(ui: &Ui, p: &Palette, right: egui::Pos2) {
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(tr("New").to_owned(), FontId::proportional(10.0), EXPRESS);
    let rect = Rect::from_min_size(
        pos2(right.x - galley.size().x - 10.0, right.y - 8.0),
        vec2(galley.size().x + 10.0, 16.0),
    );
    painter.rect_filled(rect, 8.0, theme::mix(p.surface, EXPRESS, 0.18));
    painter.galley(rect.center() - galley.size() / 2.0, galley, EXPRESS);
    ui.interact(
        rect,
        ui.scope_id().with(("new", right.x as i32, right.y as i32)),
        Sense::hover(),
    )
    .on_hover_text(tr(
        "Not there at the last Express Mix: left out until you switch it on",
    ));
}

/// A track on the check screen, on one line: its color, whether it is included, its name,
/// its instrument as found (or the listening going on), its mute and solo. True when its
/// proposal changed.
pub(super) fn check_row(
    ui: &mut Ui,
    p: &Palette,
    doc: &mut Document,
    row: &mut Row,
    k: usize,
    mode: Mode,
    strengths: Doses,
) -> bool {
    let mut changed = false;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let painter = ui.painter().clone();
    let unknown =
        row.included && matches!(&row.state, State::Ready(r) if r.guess == Guess::Unknown);
    let stroke = if unknown {
        Stroke::new(1.0, WARN.gamma_multiply(0.8))
    } else {
        Stroke::new(1.0, line_edge(p))
    };
    painter.rect(rect, radius(p), field_fill(p), stroke, StrokeKind::Inside);
    painter.rect_filled(
        Rect::from_min_size(
            rect.left_top() + vec2(5.0, 8.0),
            vec2(3.0, rect.height() - 16.0),
        ),
        1.5,
        row.color,
    );
    let id = ui.scope_id().with(("check", k));
    let failed = matches!(row.state, State::Failed(_));
    let on = Rect::from_center_size(pos2(rect.left() + 34.0, rect.center().y), vec2(28.0, 16.0));
    if !failed
        && switch(
            ui,
            p,
            on,
            ui.interact(on, id.with("on"), Sense::click()),
            &mut row.included,
        )
        .on_hover_text(tr("Off, this track is left as it is"))
        .changed()
    {
        changed = true;
    }
    let ink = if row.included && !failed {
        p.text
    } else {
        p.weak
    };
    let name_left = on.right() + 14.0;
    let combo_left = name_left + 230.0;
    painter
        .with_clip_rect(Rect::from_min_max(
            pos2(name_left, rect.top()),
            pos2(
                combo_left - if row.new { 74.0 } else { 10.0 },
                rect.bottom(),
            ),
        ))
        .text(
            pos2(name_left, rect.center().y),
            Align2::LEFT_CENTER,
            &row.name,
            theme::strong(13.0),
            ink,
        );
    if row.new {
        new_tag(ui, p, pos2(combo_left - 12.0, rect.center().y));
    }
    let (mute, solo) = doc
        .project()
        .track(row.track)
        .map_or((false, false), |t| (t.mute, t.solo));
    let solo_rect =
        Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(20.0, 18.0));
    let mute_rect = solo_rect.translate(vec2(-24.0, 0.0));
    for (r, link, letter, on, color, hint) in [
        (mute_rect, Link::Mute, "M", mute, theme::MUTE, tr("Mute")),
        (solo_rect, Link::Solo, "S", solo, theme::SOLO, tr("Solo")),
    ] {
        let response = ui.interact(r, id.with(letter), Sense::click());
        theme::flat_toggle(ui, r, &response, letter, on, color);
        if response.on_hover_text(hint).clicked() {
            doc.history_mut()
                .modify_unrecorded(|project| groups::set_switch(project, row.track, link, !on));
        }
    }
    let line = Rect::from_min_max(
        pos2(combo_left, rect.top() + 6.0),
        pos2(mute_rect.left() - 12.0, rect.bottom() - 6.0),
    );
    let small = FontId::proportional(11.0);
    match &mut row.state {
        State::Failed(e) => {
            painter.text(
                line.left_center(),
                Align2::LEFT_CENTER,
                e.as_str(),
                small,
                theme::MUTE,
            );
        }
        State::Ready(r) => {
            let bus = row.bus.as_ref();
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(line)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if instrument_combo(ui, ("check-instrument", k), r, bus.is_some(), 240.0) {
                        r.steps =
                            propose(&r.analysis, r.instrument, mode, strengths, bus, &row.hands);
                        changed = true;
                    }
                    let (found, color) = match r.guess {
                        Guess::Name => (tr("from the track's name"), p.weak),
                        Guess::Instrument if bus.is_some() => (tr("from its tracks"), p.weak),
                        Guess::Instrument => (tr("from its instrument"), p.weak),
                        Guess::Unknown => (tr("not found from its name: choose it"), WARN),
                        Guess::Chosen => (tr("chosen"), p.weak),
                    };
                    ui.label(RichText::new(found).size(11.0).color(color));
                },
            );
        }
        state => {
            let progress = match state {
                State::Measuring(m) => m.progress(),
                State::Analysing(..) => 1.0,
                _ => 0.0,
            };
            let text = if matches!(state, State::Queued) {
                tr("Waiting")
            } else {
                tr("Listening…")
            };
            painter.text(line.left_center(), Align2::LEFT_CENTER, text, small, p.weak);
            let bar = Rect::from_min_size(
                pos2(line.left() + 90.0, line.center().y - 1.5),
                vec2((line.width() - 90.0).min(240.0), 3.0),
            );
            painter.rect_filled(bar, 1.5, bar_fill(p));
            painter.rect_filled(
                bar.with_max_x(bar.left() + bar.width() * progress.clamp(0.0, 1.0)),
                1.5,
                p.accent,
            );
        }
    }
    changed
}

/// The instrument's choice, by family; true when another was chosen. Not found from the
/// track's name, it asks to be chosen.
fn instrument_combo(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    r: &mut Ready,
    bus: bool,
    width: f32,
) -> bool {
    let p = theme::current(ui);
    let mut changed = false;
    // A bus by its family, an instrument by its name.
    let name = |i: Instrument| {
        if !bus {
            tr(i.name())
        } else if i == Instrument::Other {
            tr("A mix of everything")
        } else {
            tr(i.category())
        }
    };
    let shown = if r.guess == Guess::Unknown {
        let text = if bus {
            tr("Choose what it holds")
        } else {
            tr("Choose the instrument")
        };
        RichText::new(text).strong().color(WARN)
    } else {
        RichText::new(name(r.instrument)).strong()
    };
    let response = egui::ComboBox::from_id_salt(id)
        .width(width)
        .height(640.0)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if bus {
                for i in rules::BUSES {
                    if ui.selectable_label(r.instrument == i, name(i)).clicked()
                        && (r.instrument != i || r.guess == Guess::Unknown)
                    {
                        r.instrument = i;
                        r.guess = Guess::Chosen;
                        changed = true;
                    }
                }
                return;
            }
            let mut family = "";
            for i in Instrument::ALL {
                if i.category() != family {
                    family = i.category();
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(tr(family).to_uppercase())
                            .size(9.5)
                            .strong()
                            .color(p.weak),
                    );
                }
                if ui
                    .selectable_label(r.instrument == i, tr(i.name()))
                    .clicked()
                    && (r.instrument != i || r.guess == Guess::Unknown)
                {
                    r.instrument = i;
                    r.guess = Guess::Chosen;
                    changed = true;
                }
            }
        })
        .response;
    if r.guess == Guess::Unknown {
        response.on_hover_text(tr(
            "Its name does not tell the instrument: choose it for a proposal that suits it",
        ));
    }
    changed
}

/// A section's title and what it does, a control at its right.
pub(super) fn heading(
    ui: &mut Ui,
    p: &Palette,
    title: &str,
    what: &str,
    right: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(theme::strong(15.0)));
            if !what.is_empty() {
                ui.label(RichText::new(what).size(11.0).color(p.weak));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            out = Some(right(ui));
        });
    });
    ui.add_space(4.0);
    out.unwrap_or_else(|| ui.label(""))
}

/// A section's title with what it is about beside it, on one line.
pub(super) fn title(ui: &mut Ui, p: &Palette, title: &str, what: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(RichText::new(title).font(theme::strong(15.0)));
        ui.label(RichText::new(what).size(11.0).color(p.weak));
    });
    ui.add_space(2.0);
}

/// A switch as a tile: its name, the switch, and under them what it does now. True when
/// switched.
pub(super) fn tile(
    ui: &mut Ui,
    p: &Palette,
    width: f32,
    (name, tint): (&str, Color32),
    on: &mut bool,
    status: &str,
    hint: &str,
) -> bool {
    let mut changed = false;
    let (fill, edge) = if *on {
        (
            theme::mix(field_fill(p), tint, 0.12),
            theme::mix(line_edge(p), tint, 0.55),
        )
    } else {
        (field_fill(p), line_edge(p))
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(radius(p))
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.vertical(|ui| {
                ui.set_min_height(46.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).font(theme::strong(13.5)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        changed = toggle(ui, p, on).changed();
                    });
                });
                let ink = if *on { p.text } else { p.weak };
                ui.label(RichText::new(status).size(11.0).color(ink));
            });
        })
        .response
        .on_hover_text(hint);
    changed
}

/// A column's small title.
fn caption(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .size(9.5)
            .strong()
            .color(p.weak),
    );
}

/// The color of a style, to find it among the others.
pub(super) fn style_color(c: Character) -> Color32 {
    match c {
        Character::Transparent => Color32::from_rgb(0x9a, 0x9c, 0xa3),
        Character::Warm => Color32::from_rgb(0xd9, 0x8a, 0x4a),
        Character::Crisp => Color32::from_rgb(0x5f, 0xb8, 0xe6),
        Character::Punchy => Color32::from_rgb(0xe0, 0x55, 0x55),
        Character::Big => Color32::from_rgb(0x9b, 0x7f, 0xd9),
    }
}

/// The styles, as tiles, none first; the one clicked.
pub(super) fn style_tiles(ui: &mut Ui, p: &Palette, current: Character) -> Option<Character> {
    let gap = 8.0;
    let count = Character::STYLES.len() as f32;
    let width = (ui.available_width() - gap * (count - 1.0)) / count;
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for c in Character::STYLES {
            let (rect, response) = ui.allocate_exact_size(vec2(width, 82.0), Sense::click());
            let on = c == current;
            let tint = style_color(c);
            let fill = if on {
                theme::mix(p.surface, tint, 0.22)
            } else if response.hovered() {
                p.hover
            } else {
                field_fill(p)
            };
            let stroke = if on {
                Stroke::new(1.5, tint)
            } else {
                Stroke::new(1.0, line_edge(p))
            };
            let painter = ui.painter_at(rect);
            painter.rect(rect, radius(p), fill, stroke, StrokeKind::Inside);
            painter.circle_filled(pos2(rect.left() + 15.0, rect.top() + 16.0), 5.0, tint);
            painter.text(
                pos2(rect.left() + 27.0, rect.top() + 16.0),
                Align2::LEFT_CENTER,
                tr(c.name()),
                theme::strong(13.0),
                p.text,
            );
            let galley = painter.layout(
                tr(c.description()).to_owned(),
                FontId::proportional(10.5),
                p.weak,
                width - 24.0,
            );
            painter.galley(pos2(rect.left() + 12.0, rect.top() + 27.0), galley, p.weak);
            let console = match c.console() {
                0 => tr("No console color"),
                k => tr(audiostrada_dsp::console::MODELS[k]),
            };
            painter.text(
                pos2(rect.left() + 12.0, rect.bottom() - 10.0),
                Align2::LEFT_CENTER,
                console,
                FontId::proportional(10.0),
                tint,
            );
            if response
                .on_hover_text(tr(c.description()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                && !on
            {
                picked = Some(c);
            }
        }
    });
    picked
}

/// A bus proposed, heading its tracks in the list: its grip and its name, `note` at its right.
pub(super) fn group_header(
    ui: &mut Ui,
    p: &Palette,
    key: &'static str,
    name: &str,
    shown: bool,
    note: Option<&str>,
) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click_and_drag());
    response.dnd_set_drag_payload(Item::Bus(key));
    let painter = ui.painter_at(rect);
    let fill = if response.dragged() {
        theme::mix(p.surface, p.accent, 0.25)
    } else if shown {
        theme::mix(p.surface, p.accent, 0.18)
    } else if response.hovered() {
        p.hover
    } else {
        theme::mix(bar_fill(p), p.surface, 0.5)
    };
    painter.rect(
        rect,
        radius(p),
        fill,
        Stroke::new(1.0, line_edge(p)),
        StrokeKind::Inside,
    );
    for (dx, dy) in [
        (0.0, -4.0),
        (0.0, 0.0),
        (0.0, 4.0),
        (4.0, -4.0),
        (4.0, 0.0),
        (4.0, 4.0),
    ] {
        painter.circle_filled(
            pos2(rect.left() + 10.0 + dx, rect.center().y + dy),
            1.2,
            p.weak,
        );
    }
    let room = rect.with_max_x(rect.right() - if note.is_some() { 160.0 } else { 40.0 });
    let title = painter.with_clip_rect(room).text(
        pos2(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        theme::strong(12.0),
        p.text,
    );
    painter.text(
        pos2(title.right().min(room.right()) + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        tr("BUS"),
        theme::strong(9.0),
        p.weak,
    );
    if let Some(note) = note {
        painter.text(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            note,
            FontId::proportional(10.0),
            p.weak,
        );
    }
    response
        .on_hover_text(tr(
            "Drag to move the bus; click to see its proposal, double-click to rename it",
        ))
        .on_hover_cursor(egui::CursorIcon::Grab)
}

/// The field over a bus's name while it is renamed: Enter or a click elsewhere keeps the text,
/// Escape leaves the name as it was. Once done, the name to give, if any.
pub(super) fn rename_bus(
    ui: &mut Ui,
    header: Rect,
    key: &str,
    text: &mut String,
) -> Option<Option<String>> {
    let id = ui.scope_id().with(("rename-bus", key));
    let field = Rect::from_min_max(
        header.left_top() + vec2(20.0, 3.0),
        header.right_bottom() - vec2(6.0, 3.0),
    );
    // A child of its own: the rows under it stay where they are.
    let response = ui
        .new_child(egui::UiBuilder::new().max_rect(field))
        .add_sized(
            field.size(),
            egui::TextEdit::singleline(text)
                .id(id)
                .font(theme::strong(12.0)),
        );
    if !response.has_focus() && !response.lost_focus() {
        response.request_focus();
        // The whole name selected, to type a new one.
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let ends = [0, text.chars().count()].map(egui::text::CCursor::new);
        let range = egui::text::CCursorRange::two(ends[0], ends[1]);
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), id);
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        Some(None)
    } else {
        response.lost_focus().then(|| Some(text.clone()))
    }
}

/// A horizontal fader the whole width, from 0 to 100 %: its name, a groove lit in a gradient
/// of `tint` up to the value, a cap; a drag or a click sets it, a double-click brings it back
/// to 50 %.
pub(super) fn fader(
    ui: &mut Ui,
    p: &Palette,
    (id, label): (&str, &str),
    value: &mut f32,
    tint: Color32,
    enabled: bool,
) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let label_width = 96.0;
    let groove = Rect::from_min_max(
        pos2(rect.left() + label_width, rect.center().y - 4.0),
        pos2(rect.right() - 56.0, rect.center().y + 4.0),
    );
    let mut response = ui.interact(
        groove.expand2(vec2(8.0, 9.0)),
        ui.scope_id().with(id),
        sense,
    );
    if let Some(pos) = response.interact_pointer_pos()
        && (response.dragged() || response.clicked())
    {
        let v = ((pos.x - groove.left()) / groove.width() * 100.0).clamp(0.0, 100.0);
        if (v - *value).abs() > f32::EPSILON {
            *value = v;
            response.mark_changed();
        }
    }
    if response.double_clicked() {
        *value = 50.0;
        response.mark_changed();
    }
    let mut painter = ui.painter_at(rect);
    if !enabled {
        painter.multiply_opacity(0.4);
    }
    painter.text(
        pos2(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        label,
        theme::strong(12.0),
        p.text,
    );
    painter.text(
        pos2(rect.right(), rect.center().y),
        Align2::RIGHT_CENTER,
        format!("{:.0} %", *value),
        FontId::monospace(12.0),
        p.text,
    );
    // The groove, then its gradient up to the value.
    let gradient = |painter: &egui::Painter, area: Rect, from: Color32, to: Color32| {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(area.left_top(), from);
        mesh.colored_vertex(area.right_top(), to);
        mesh.colored_vertex(area.right_bottom(), to);
        mesh.colored_vertex(area.left_bottom(), from);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
        painter.circle_filled(area.left_center(), area.height() / 2.0, from);
        painter.circle_filled(area.right_center(), area.height() / 2.0, to);
    };
    gradient(
        &painter,
        groove,
        field_fill(p),
        theme::mix(field_fill(p), tint, 0.35),
    );
    let x = groove.left() + groove.width() * (*value / 100.0);
    if *value > 0.5 {
        let lit = groove.with_max_x(x);
        let at_value = theme::mix(tint.gamma_multiply(0.35), tint, *value / 100.0);
        gradient(&painter, lit, tint.gamma_multiply(0.25), at_value);
    }
    for k in 0..=4 {
        let tx = groove.left() + groove.width() * k as f32 / 4.0;
        painter.line_segment(
            [
                pos2(tx, groove.bottom() + 5.0),
                pos2(tx, groove.bottom() + 8.0),
            ],
            Stroke::new(1.0, p.weak.gamma_multiply(0.6)),
        );
    }
    // The cap, as on a fader.
    let cap = Rect::from_center_size(pos2(x, groove.center().y), vec2(14.0, 22.0));
    let active = response.hovered() || response.dragged();
    painter.rect(
        cap.translate(vec2(0.0, 1.5)),
        3.0,
        Color32::from_black_alpha(80),
        Stroke::NONE,
        StrokeKind::Inside,
    );
    painter.rect(
        cap,
        3.0,
        if active { p.pressed } else { p.hover },
        Stroke::new(1.0, line_edge(p)),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            cap.center_top() + vec2(0.0, 5.0),
            cap.center_bottom() - vec2(0.0, 5.0),
        ],
        Stroke::new(2.0, tint),
    );
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
    } else {
        response
    }
}

/// The track's view, first column: its instrument (or what a bus holds), and how it was found.
pub(super) fn identity(
    ui: &mut Ui,
    p: &Palette,
    k: usize,
    r: &mut Ready,
    (bus, hands): (Option<&Bus>, &[&'static str]),
    mode: Mode,
    strengths: Doses,
) -> bool {
    let mut changed = false;
    ui.spacing_mut().item_spacing.y = 6.0;
    caption(
        ui,
        p,
        if bus.is_some() {
            tr("What the bus holds")
        } else {
            tr("Instrument")
        },
    );
    let width = ui.available_width() - 12.0;
    if instrument_combo(ui, ("instrument", k), r, bus.is_some(), width) {
        r.steps = propose(&r.analysis, r.instrument, mode, strengths, bus, hands);
        changed = true;
    }
    let found = match r.guess {
        Guess::Name => tr("from the track's name"),
        Guess::Instrument if bus.is_some() => tr("from its tracks"),
        Guess::Instrument => tr("from its instrument"),
        Guess::Unknown => tr("not found from its name: choose it"),
        Guess::Chosen => "",
    };
    let ink = if r.guess == Guess::Unknown {
        WARN
    } else {
        p.weak
    };
    ui.label(RichText::new(found).size(11.0).color(ink));
    if let Some(bus) = bus {
        let text = if bus.prepared > 0 {
            trf!(
                "{count} of its {total} tracks have their Express Mix: the bus gets a lighter \
                 touch and some glue",
                count = bus.prepared,
                total = bus.members.len()
            )
        } else {
            tr("Some glue and a light touch, nothing that belongs to its tracks").to_owned()
        };
        ui.label(RichText::new(text).size(11.0).color(p.weak));
    }
    changed
}

/// The track's view, third column: where it goes in the mix.
pub(super) fn placement(
    ui: &mut Ui,
    p: &Palette,
    (planned, shift): (Option<&Planned>, f32),
    group: Option<&str>,
    bus: bool,
) {
    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
    caption(ui, p, tr("In the mix"));
    let mut any = false;
    ui.horizontal_wrapped(|ui| {
        if shift.abs() >= 0.1 {
            let text = trf!("Input gain: {gain} dB", gain = format!("{shift:+.1}"));
            pill(ui, p, &text, CUT).on_hover_text(tr(
                "Brought to -18 dBFS first, the level its console and its compressors expect",
            ));
            any = true;
        }
        if let Some(name) = group {
            pill(ui, p, &trf!("In the bus {name}", name = name), p.accent);
            any = true;
        }
        if let Some((_, prep, send)) = planned {
            if let Some(db) = send.0 {
                let text = trf!("Space: send at {db} dB", db = format!("{db:.0}"));
                pill(ui, p, &text, SPACE);
                any = true;
            }
            if let Some(db) = send.1 {
                let text = trf!("Echo: send at {db} dB", db = format!("{db:.0}"));
                pill(ui, p, &text, AMBIENCE);
                any = true;
            }
            if let Some(pan) = prep.pan.filter(|p| p.abs() > 0.005) {
                pill(ui, p, &trf!("Pan: {pan}", pan = pan_text(pan)), WIDE);
                any = true;
            }
        }
    });
    if !any {
        let text = if bus {
            tr("A bus: no space, no spread")
        } else {
            tr("Stays where it is")
        };
        ui.label(RichText::new(text).size(11.0).color(p.weak));
    }
}

/// A pan as the mixer reads it: L 30, R 30.
fn pan_text(pan: f32) -> String {
    let side = if pan < 0.0 { "L" } else { "R" };
    format!("{side} {:.0}", pan.abs() * 100.0)
}

/// The word for the spread's dose.
pub(super) fn wide_word(v: f32) -> &'static str {
    match v {
        x if x < 0.01 => tr("Off"),
        x if x < 0.35 => tr("Subtle"),
        x if x < 0.7 => tr("Open"),
        _ => tr("Wide open"),
    }
}

/// The word for the balance's dose.
pub(super) fn balance_word(v: f32) -> &'static str {
    match v {
        x if x < 0.01 => tr("Off"),
        x if x < 0.35 => tr("A little"),
        x if x < 0.75 => tr("Halfway"),
        _ => tr("Balanced"),
    }
}

/// The ambience at a place of its knob.
pub(super) fn ambience_word(v: f32) -> &'static str {
    tr(Ambience::at(v).0.name())
}

/// The word for the space's dose.
pub(super) fn space_word(v: f32) -> &'static str {
    match v {
        x if x < 0.01 => tr("Off"),
        x if x < 0.35 => tr("A touch"),
        x if x < 0.7 => tr("Some room"),
        _ => tr("Generous"),
    }
}

/// A part's dose, with its big knob; returns whether it moved, and whether it settled (the
/// preview follows then, not at every step of a drag).
pub(super) fn dose(
    ui: &mut Ui,
    p: &Palette,
    (id, title, tint): (&str, &str, Color32),
    what: &str,
    (value, usual): (&mut f32, f32),
    width: f32,
    word: &dyn Fn(f32) -> &'static str,
) -> (bool, bool) {
    let mut out = (false, false);
    egui::Frame::new()
        .fill(field_fill(p))
        .stroke(Stroke::new(1.0, line_edge(p)))
        .corner_radius(radius(p))
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(width - 20.0);
            // Every knob's box as tall, whatever its text.
            ui.set_min_height(DOSE_HEIGHT);
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.label(RichText::new(title).font(theme::strong(14.0)));
                ui.add_space(2.0);
                let diameter = (width - 70.0).clamp(64.0, 80.0);
                let (v, response) = big_knob(ui, p, (id, usual), *value, tint, diameter);
                let moved = v != *value;
                *value = v;
                out = (
                    moved,
                    (moved && !response.dragged()) || response.drag_stopped(),
                );
                ui.add_space(2.0);
                let ink = if *value < 0.01 { p.weak } else { p.text };
                ui.label(
                    RichText::new(word(*value))
                        .font(theme::strong(16.0))
                        .color(ink),
                );
                ui.label(
                    RichText::new(format!("{:.0} %", *value * 100.0))
                        .font(FontId::monospace(11.0))
                        .color(p.weak),
                );
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(what).size(11.0).color(p.weak)).wrap());
            });
        });
    out
}

/// A part's dose with a small knob, for the band of a single track: whether it moved, and
/// whether it settled.
pub(super) fn small_dose(
    ui: &mut Ui,
    p: &Palette,
    (id, title, tint): (&str, &str, Color32),
    (value, usual): (&mut f32, f32),
    width: f32,
    word: &dyn Fn(f32) -> &'static str,
) -> (bool, bool) {
    let mut out = (false, false);
    ui.allocate_ui_with_layout(
        vec2(width, BAND - 24.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(theme::strong(12.0)));
            let (v, response) = big_knob(ui, p, (id, usual), *value, tint, 60.0);
            let moved = v != *value;
            *value = v;
            out = (
                moved,
                (moved && !response.dragged()) || response.drag_stopped(),
            );
            let ink = if *value < 0.01 { p.weak } else { p.text };
            ui.label(
                RichText::new(word(*value))
                    .font(theme::strong(12.0))
                    .color(ink),
            );
        },
    );
    out
}

/// A large knob from 0 to 1, its usual dose marked; drag, wheel, double-click to reset.
fn big_knob(
    ui: &mut Ui,
    p: &Palette,
    (id, usual): (&str, f32),
    value: f32,
    tint: Color32,
    diameter: f32,
) -> (f32, Response) {
    use std::f32::consts::PI;
    let (rect, _) = ui.allocate_exact_size(vec2(diameter, diameter), Sense::hover());
    let response = ui.interact(
        rect,
        ui.scope_id().with(("knob", id)),
        Sense::click_and_drag(),
    );
    let fine = ui.input(|i| i.modifiers.shift);
    let mut v = value;
    if response.dragged() {
        let d = response.drag_delta();
        v += (d.x - d.y) / 240.0 * if fine { 0.2 } else { 1.0 };
    }
    if response.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        if wheel != 0.0 {
            v += wheel.signum() * if fine { 0.005 } else { 0.02 };
        }
    }
    if response.double_clicked() {
        v = usual;
    }
    let v = v.clamp(0.0, 1.0);
    let painter = ui.painter();
    let c = rect.center();
    let r = diameter * 0.5;
    // Drawn for 80 px, in proportion below.
    let scale = (diameter / 80.0).clamp(0.6, 1.0);
    let angle = |f: f32| PI * 0.75 + PI * 1.5 * f.clamp(0.0, 1.0);
    let at = |a: f32, radius: f32| pos2(c.x + radius * a.cos(), c.y + radius * a.sin());
    let arc = |from: f32, to: f32, radius: f32| -> Vec<egui::Pos2> {
        let n = ((to - from).abs() / 0.05).ceil().max(1.0) as usize;
        (0..=n)
            .map(|i| at(from + (to - from) * i as f32 / n as f32, radius))
            .collect()
    };
    // The scale, the usual dose a longer mark.
    let mark = (usual * 10.0).round() as usize;
    for k in 0..=10 {
        let a = angle(k as f32 / 10.0);
        let long = k == mark;
        painter.line_segment(
            [
                at(a, r - 1.0),
                at(a, r - (if long { 9.0 } else { 5.0 }) * scale),
            ],
            Stroke::new(
                if long { 2.0 } else { 1.0 },
                p.weak.gamma_multiply(if long { 0.9 } else { 0.5 }),
            ),
        );
    }
    let ring = r - 15.0 * scale;
    painter.add(egui::Shape::line(
        arc(angle(0.0), angle(1.0), ring),
        Stroke::new(6.0 * scale, p.base),
    ));
    if v > 0.005 {
        let lit = arc(angle(0.0), angle(v), ring);
        painter.add(egui::Shape::line(
            lit.clone(),
            Stroke::new(14.0 * scale, tint.gamma_multiply(0.16)),
        ));
        painter.add(egui::Shape::line(lit, Stroke::new(6.0 * scale, tint)));
    }
    let active = response.hovered() || response.dragged();
    let body = r - 26.0 * scale;
    painter.circle_filled(
        c + vec2(0.0, 2.5),
        body + 1.0,
        Color32::from_black_alpha(90),
    );
    painter.circle_filled(c, body, if active { p.pressed } else { p.hover });
    crate::gear::glow(
        painter,
        c - vec2(0.0, body * 0.35),
        body * 0.9,
        Color32::from_white_alpha(if p.dark { 26 } else { 60 }),
        Color32::TRANSPARENT,
    );
    painter.circle_stroke(c, body, Stroke::new(1.0, Color32::from_black_alpha(110)));
    let a = angle(v);
    painter.line_segment(
        [at(a, body * 0.3), at(a, body * 0.85)],
        Stroke::new(3.0, p.text),
    );
    let response = response
        .on_hover_text(tr(
            "Drag up or down (Shift: finely), double-click for the usual dose",
        ))
        .on_hover_cursor(egui::CursorIcon::ResizeVertical);
    (v, response)
}

/// A count of the summary, its dot telling the part.
fn pill(ui: &mut Ui, p: &Palette, text: &str, tint: Color32) -> Response {
    let font = FontId::proportional(11.5);
    let width = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), p.text)
        .size()
        .x
        + 30.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let painter = ui.painter();
    painter.rect(
        rect,
        12.0,
        field_fill(p),
        Stroke::new(1.0, line_edge(p)),
        StrokeKind::Inside,
    );
    painter.circle_filled(pos2(rect.left() + 12.0, rect.center().y), 3.5, tint);
    painter.text(
        pos2(rect.left() + 21.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font,
        p.text,
    );
    response
}

/// The track being rendered and measured.
pub(super) fn waiting(ui: &mut Ui, p: &Palette, progress: f32) {
    let height = ui.available_height().clamp(160.0, 300.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        radius(p),
        field_fill(p),
        Stroke::new(1.0, line_edge(p)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center() - vec2(0.0, 14.0),
        Align2::CENTER_CENTER,
        tr("Listening to the track…"),
        theme::strong(13.0),
        p.text,
    );
    let bar = Rect::from_center_size(rect.center() + vec2(0.0, 12.0), vec2(260.0, 4.0));
    painter.rect_filled(bar, 2.0, p.surface);
    painter.rect_filled(
        bar.with_max_x(bar.left() + bar.width() * progress.clamp(0.0, 1.0)),
        2.0,
        p.accent,
    );
}

fn hz(f: f32) -> String {
    if f >= 1000.0 {
        let k = f / 1000.0;
        if (k - k.round()).abs() < 0.05 {
            format!("{k:.0} kHz")
        } else {
            format!("{k:.1} kHz")
        }
    } else {
        format!("{f:.0} Hz")
    }
}

/// What a step does, and a word on why or how.
fn describe(step: &Step) -> (String, String) {
    let down = |cut: &Cut| format!("{:.1}", cut.depth);
    match step {
        Step::Filters { hpf, lpf, steep } => {
            let what = match (hpf, lpf) {
                (Some(h), Some(l)) => trf!(
                    "High pass {low}, low pass {high}",
                    low = hz(*h),
                    high = hz(*l)
                ),
                (Some(h), None) => trf!("High pass {low}", low = hz(*h)),
                (None, Some(l)) => trf!("Low pass {high}", high = hz(*l)),
                (None, None) => String::new(),
            };
            let slope = if *steep { "24 dB/oct" } else { "12 dB/oct" };
            (what, trf!("Nothing useful beyond, {slope}", slope = slope))
        }
        Step::Resonance(cut) => (
            trf!(
                "Resonance at {freq}: {gain} dB",
                freq = hz(cut.freq),
                gain = down(cut)
            ),
            if cut.threshold.is_some() {
                tr("Strada-EQ, dynamic: only while it stands out").to_owned()
            } else {
                tr("Strada-EQ, fixed: it is always there").to_owned()
            },
        ),
        Step::Mids(cut) => (
            trf!(
                "Honky or nasal mids at {freq}: {gain} dB",
                freq = hz(cut.freq),
                gain = down(cut)
            ),
            tr("Strada-EQ, a broad cut where the mids stand out").to_owned(),
        ),
        Step::Plosives(cut) => (
            trf!(
                "Plosives: {gain} dB under {freq}",
                gain = down(cut),
                freq = hz(cut.freq)
            ),
            tr("Strada-EQ, dynamic: only on the bursts of P and B").to_owned(),
        ),
        Step::DeEss {
            freq, range, sure, ..
        } => (
            trf!(
                "De-esser from {freq}: up to -{range} dB",
                freq = hz(*freq),
                range = format!("{range:.0}")
            ),
            if *sure {
                tr("Strada-DeEss, on the S and T sounds heard").to_owned()
            } else {
                tr("Strada-DeEss: to try on harsh cymbals").to_owned()
            },
        ),
        Step::Gate { threshold, .. } => (
            trf!(
                "Gate at {threshold} dB",
                threshold = format!("{threshold:.0}")
            ),
            tr("Bleed between the hits").to_owned(),
        ),
        Step::Eq {
            band,
            freq,
            gain,
            bell,
            purpose,
            ..
        } => {
            let name = [tr("Low"), tr("Low mid"), tr("High mid"), tr("High")][(*band).min(3)];
            let shape = if *bell { tr("bell") } else { tr("shelf") };
            (
                trf!(
                    "{purpose}: {gain} dB at {freq}",
                    purpose = tr(purpose),
                    gain = format!("{gain:+.1}"),
                    freq = hz(*freq)
                ),
                trf!(
                    "Channel strip EQ, {band}, {shape}",
                    band = name,
                    shape = shape
                ),
            )
        }
        Step::Compressor {
            ratio,
            attack,
            release,
            threshold,
            reduction,
        } => (
            trf!(
                "Compressor {ratio}:1, about -{reduction} dB",
                ratio = format!("{ratio:.1}"),
                reduction = format!("{reduction:.1}")
            ),
            trf!(
                "Threshold {threshold} dB, attack {attack} ms, release {release} ms",
                threshold = format!("{threshold:.0}"),
                attack = format!("{attack:.0}"),
                release = format!("{release:.0}")
            ),
        ),
        Step::Transient { attack, sustain } => (
            trf!(
                "Transients: attack {attack} %, sustain {sustain} %",
                attack = format!("{attack:+.0}"),
                sustain = format!("{sustain:+.0}")
            ),
            if *sustain < 0.0 {
                tr("Strada-Transient: more punch, a shorter ring").to_owned()
            } else {
                tr("Strada-Transient: more punch on soft hits").to_owned()
            },
        ),
        Step::Ride(_) => (
            tr("Level riding, within 6 dB").to_owned(),
            tr("Written as automation of the strip's output, editable").to_owned(),
        ),
        Step::StripSilence(share) => (
            tr("Strip silence (Edit menu)").to_owned(),
            trf!(
                "{percent} % of silence: does better than a gate",
                percent = format!("{:.0}", share * 100.0)
            ),
        ),
    }
}

/// A card of the steps of one part; true when one was ticked or unticked.
pub(super) fn card(
    ui: &mut Ui,
    p: &Palette,
    title: &str,
    tint: Color32,
    r: &mut Ready,
    brings_out: bool,
) -> bool {
    let mut toggled = false;
    egui::Frame::new()
        .fill(field_fill(p))
        .stroke(Stroke::new(1.0, line_edge(p)))
        .corner_radius(radius(p))
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, tint);
                ui.label(RichText::new(title).font(theme::strong(13.0)));
            });
            let mut any = false;
            for (k, c) in r.steps.iter_mut().enumerate() {
                if c.step.brings_out() != brings_out {
                    continue;
                }
                any = true;
                let (what, why) = describe(&c.step.scaled(c.amount * 2.0));
                ui.push_id(k, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if matches!(c.step, Step::StripSilence(_)) {
                            ui.add_space(28.0);
                        } else if toggle(ui, p, &mut c.on).changed() {
                            toggled = true;
                        }
                        let ink = if c.on { p.text } else { p.weak };
                        ui.add(egui::Label::new(RichText::new(what).color(ink)).truncate())
                            .on_hover_text(why);
                        if c.on && c.step.adjustable() {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().slider_width = 64.0;
                                    let hint = trf!(
                                        "How much of it: {percent} % (50 % is what is proposed)",
                                        percent = format!("{:.0}", c.amount * 100.0)
                                    );
                                    let slider = egui::Slider::new(&mut c.amount, 0.0..=1.0)
                                        .show_value(false);
                                    let response = ui.add(slider).on_hover_text(hint);
                                    if response.changed() {
                                        toggled = true;
                                    }
                                    if response.double_clicked() {
                                        c.amount = 0.5;
                                        toggled = true;
                                    }
                                },
                            );
                        }
                    });
                });
            }
            if !any {
                ui.label(
                    RichText::new(tr("Nothing to do here: it is fine as it is.")).color(p.weak),
                );
            }
        });
    toggled
}

/// The response (dB) at `freq` of what the ticked steps set: the strip's filters and EQ, and
/// the cuts of the Strada-EQ at their deepest.
struct Curve {
    pub(super) strip: audiostrada_dsp::channel::Channel,
    pub(super) eq: Vec<f32>,
}

impl Curve {
    pub(super) fn new(r: &Ready) -> Self {
        use audiostrada_dsp::Effect;
        let mut strip = audiostrada_dsp::channel::Channel::default();
        strip.prepare(48_000, 64);
        let info = &audiostrada_dsp::channel::INFO;
        for (id, value) in rules::strip_settings(chosen(r).iter()) {
            if let Some(i) = info.params.iter().position(|p| p.id == id) {
                strip.set_param(i, value);
            }
        }
        // Dynamic cuts drawn as deep as they go.
        let deepest: Vec<Step> = chosen(r)
            .iter()
            .filter_map(|s| match s {
                Step::Resonance(c) => Some(Step::Resonance(Cut {
                    threshold: None,
                    ..*c
                })),
                Step::Plosives(c) => Some(Step::Plosives(Cut {
                    threshold: None,
                    ..*c
                })),
                Step::Mids(c) => Some(Step::Mids(*c)),
                _ => None,
            })
            .collect();
        let info = &audiostrada_dsp::eq::INFO;
        let mut eq: Vec<f32> = info.params.iter().map(|p| p.default).collect();
        for (effect, params) in rules::inserts(deepest.iter()) {
            if effect != "eq" {
                continue;
            }
            for (id, value) in params {
                if let Some(i) = info.params.iter().position(|p| p.id == id) {
                    eq[i] = value;
                }
            }
        }
        Self { strip, eq }
    }

    pub(super) fn at(&self, freq: f32) -> f32 {
        (self.strip.eq_response_db(f64::from(freq))
            + audiostrada_dsp::eq::response_db(&self.eq, &[], f64::from(freq), 48_000.0))
            as f32
    }
}

/// The measured spectrum and what the proposal makes of it, with its moves marked.
pub(super) fn spectrum(ui: &mut Ui, p: &Palette, r: &Ready) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        radius(p),
        field_fill(p),
        Stroke::new(1.0, line_edge(p)),
        StrokeKind::Inside,
    );
    let plot = Rect::from_min_max(rect.min + vec2(1.0, 22.0), rect.max - vec2(1.0, 18.0));
    let x = |f: f32| plot.left() + plot.width() * ((f / 20.0).log10() / 3.0).clamp(0.0, 1.0);
    let curve = &r.analysis.report.curve;
    let picked = chosen(r);
    let response = Curve::new(r);
    let after: Vec<(f32, f32)> = curve
        .iter()
        .map(|&(f, db)| (f, db + response.at(f)))
        .collect();
    let top = curve
        .iter()
        .chain(&after)
        .map(|c| c.1)
        .fold(f32::MIN, f32::max)
        + 4.0;
    const SPAN: f32 = 60.0;
    let y = |db: f32| plot.top() + (top - db).clamp(0.0, SPAN) / SPAN * plot.height();
    let grid = if p.dark {
        Color32::from_white_alpha(14)
    } else {
        Color32::from_black_alpha(22)
    };
    for f in [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0] {
        painter.line_segment(
            [pos2(x(f), plot.top()), pos2(x(f), plot.bottom())],
            Stroke::new(1.0, grid),
        );
        painter.text(
            pos2(x(f), rect.bottom() - 9.0),
            Align2::CENTER_CENTER,
            hz(f).replace(" Hz", "").replace(" kHz", "k"),
            FontId::proportional(9.5),
            p.weak,
        );
    }
    // What the filters take away.
    for step in &picked {
        if let Step::Filters { hpf, lpf, .. } = step {
            let shade = CUT.gamma_multiply(0.08);
            if let Some(h) = hpf {
                painter.rect_filled(plot.with_max_x(x(*h)), 0.0, shade);
            }
            if let Some(l) = lpf {
                painter.rect_filled(plot.with_min_x(x(*l)), 0.0, shade);
            }
        }
    }
    // The measured spectrum, filled; then the proposal over it.
    let measured: Vec<egui::Pos2> = curve.iter().map(|&(f, db)| pos2(x(f), y(db))).collect();
    for pair in measured.windows(2) {
        painter.add(egui::Shape::convex_polygon(
            vec![
                pair[0],
                pair[1],
                pos2(pair[1].x, plot.bottom()),
                pos2(pair[0].x, plot.bottom()),
            ],
            p.weak.gamma_multiply(0.16),
            Stroke::NONE,
        ));
    }
    painter.add(egui::Shape::line(
        measured,
        Stroke::new(1.2, p.weak.gamma_multiply(0.9)),
    ));
    let line: Vec<egui::Pos2> = after.iter().map(|&(f, db)| pos2(x(f), y(db))).collect();
    painter.add(egui::Shape::line(
        line.clone(),
        Stroke::new(5.0, p.accent.gamma_multiply(0.18)),
    ));
    painter.add(egui::Shape::line(line, Stroke::new(1.8, p.accent)));
    let level = |f: f32| {
        after
            .iter()
            .min_by(|a, b| (a.0 / f).log2().abs().total_cmp(&(b.0 / f).log2().abs()))
            .map_or(plot.center().y, |c| y(c.1))
    };
    for step in &picked {
        match step {
            Step::Resonance(cut) | Step::Plosives(cut) | Step::Mids(cut) => {
                let c = pos2(x(cut.freq), plot.top() + 5.0);
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        c + vec2(-4.5, -4.0),
                        c + vec2(4.5, -4.0),
                        c + vec2(0.0, 4.0),
                    ],
                    CUT,
                    Stroke::NONE,
                ));
                painter.line_segment(
                    [c + vec2(0.0, 4.0), pos2(c.x, level(cut.freq))],
                    Stroke::new(1.0, CUT.gamma_multiply(0.45)),
                );
            }
            Step::Eq {
                freq,
                gain,
                purpose,
                ..
            } => {
                let c = pos2(x(*freq), level(*freq));
                painter.circle(c, 4.5, p.accent, Stroke::new(1.5, field_fill(p)));
                let above = *gain >= 0.0;
                painter.text(
                    c + vec2(0.0, if above { -11.0 } else { 12.0 }),
                    Align2::CENTER_CENTER,
                    tr(purpose),
                    FontId::proportional(10.0),
                    p.text,
                );
            }
            _ => {}
        }
    }
    // The legend.
    let mut at = pos2(rect.left() + 12.0, rect.top() + 12.0);
    for (text, color) in [(tr("Measured"), p.weak), (tr("After"), p.accent)] {
        painter.line_segment([at, at + vec2(14.0, 0.0)], Stroke::new(2.0, color));
        let r = painter.text(
            at + vec2(19.0, 0.0),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(10.5),
            p.weak,
        );
        at.x = r.right() + 16.0;
    }
}
