//! The tempo lane under the ruler, when shown: the tempo as a line of steps, the time signatures
//! above it. A double-click adds a change, a drag moves it or changes its value, a right-click
//! types the value or deletes it.

use audiostrada_core::tempo::TempoMap;

use super::*;

pub(super) const LANE: f32 = 58.0;
/// Height of the signatures' strip, at the top of the lane.
const SIGNATURES: f32 = 18.0;
/// The tempos the transport and the lane set.
pub(crate) const TEMPOS: std::ops::RangeInclusive<f64> = 20.0..=400.0;
/// Free positions keep to the ticks of the bars counter.
const TICK: f64 = 1.0 / 960.0;
/// Vertical drag, in BPM per pixel; ten times finer with Shift.
const BPM_PER_PIXEL: f64 = 0.5;

/// A change on the lane: a tempo by its beat, a signature by its bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    Tempo(f64),
    Signature(u32),
}

impl Change {
    fn first(self) -> bool {
        matches!(self, Change::Tempo(0.0) | Change::Signature(0))
    }
}

/// What the pointer drags, and the map it would give.
#[derive(Debug)]
pub(super) struct TempoDrag {
    change: Change,
    origin: Pos2,
    /// Sideways moves it, up and down sets its tempo: settled by the first pixels.
    sideways: Option<bool>,
    /// The pointer went away from where it was pressed: a long press changes nothing.
    pulled: bool,
    map: Option<TempoMap>,
}

/// The value being typed over the lane: a change already there, or a new one.
#[derive(Debug)]
pub(super) struct TempoField {
    change: Change,
    text: String,
    focused: bool,
}

/// A tempo as people write it: "120", "92.5".
pub(crate) fn bpm_text(bpm: f64) -> String {
    let text = format!("{bpm:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn parse_tempo(text: &str) -> Option<f64> {
    let bpm: f64 = text.trim().replace(',', ".").parse().ok()?;
    bpm.is_finite()
        .then(|| bpm.clamp(*TEMPOS.start(), *TEMPOS.end()))
}

fn parse_signature(text: &str) -> Option<(u32, u32)> {
    let (numerator, denominator) = text.split_once('/')?;
    let numerator = numerator.trim().parse().ok()?;
    let denominator = denominator.trim().parse().ok()?;
    ((1..=32).contains(&numerator) && [1, 2, 4, 8, 16].contains(&denominator))
        .then_some((numerator, denominator))
}

/// The map with `change` moved to `to` (a tempo's beat, a signature's nearest bar).
fn moved(map: &TempoMap, change: Change, to: f64) -> TempoMap {
    match change {
        Change::Tempo(beat) => {
            let bpm = map.bpm_at_beat(beat);
            map.without_tempo(beat).with_tempo(to.max(TICK), bpm)
        }
        Change::Signature(bar) => {
            let s = map.signature_at_bar(bar);
            let without = map.without_signature(bar);
            let to = without.nearest_bar(to).max(1);
            without.with_signature(to, s.numerator, s.denominator)
        }
    }
}

fn value_text(map: &TempoMap, change: Change) -> String {
    match change {
        Change::Tempo(beat) => bpm_text(map.bpm_at_beat(beat)),
        Change::Signature(bar) => {
            let s = map.signature_at_bar(bar);
            format!("{}/{}", s.numerator, s.denominator)
        }
    }
}

/// Where each change is drawn: its position and its label's rectangle.
struct Labels {
    tempos: Vec<(f64, f32, Rect)>,
    signatures: Vec<(u32, f32, Rect)>,
}

/// The line's height for a tempo, between the slowest and the fastest of the song.
fn heights(map: &TempoMap, area: Rect) -> impl Fn(f64) -> f32 + use<> {
    let (low, high) = map.tempos().iter().fold((f64::MAX, f64::MIN), |(a, b), t| {
        (a.min(t.bpm), b.max(t.bpm))
    });
    let (top, bottom) = (area.top() + SIGNATURES + 17.0, area.bottom() - 5.0);
    move |bpm| {
        let share = if high - low < 0.01 {
            0.5
        } else {
            ((bpm - low) / (high - low)) as f32
        };
        bottom + (top - bottom) * share
    }
}

fn labels(map: &TempoMap, grid: &TempoMap, area: Rect, scale: Scale, rate: u32) -> Labels {
    let x_of = |beat: f64| scale.x(grid.beat_to_sample(beat, rate));
    let y_of = heights(map, area);
    // What plays at the left edge has its label there.
    let pinned = |x: f32| x.max(area.left());
    let width = |text: &str| text.chars().count() as f32 * 7.0 + 8.0;
    Labels {
        tempos: map
            .tempos()
            .iter()
            .map(|t| {
                let size = vec2(width(&bpm_text(t.bpm)), 16.0);
                let at = pos2(x_of(t.beat), y_of(t.bpm) - 16.0);
                let label = Rect::from_min_size(pos2(pinned(at.x), at.y), size);
                (t.beat, at.x, label)
            })
            .collect(),
        signatures: map
            .signatures()
            .iter()
            .map(|s| {
                let size = vec2(
                    width(&value_text(map, Change::Signature(s.bar))),
                    SIGNATURES - 3.0,
                );
                let at = pos2(x_of(map.bar_start(s.bar)), area.top() + 1.0);
                let label = Rect::from_min_size(pos2(pinned(at.x), at.y), size);
                (s.bar, at.x, label)
            })
            .collect(),
    }
}

impl Labels {
    /// The change under `pos`, the later one first.
    fn at(&self, pos: Pos2, area: Rect) -> Option<Change> {
        let near = |r: &Rect| pos.x >= r.left() - 4.0 && pos.x <= r.right();
        if pos.y < area.top() + SIGNATURES {
            let found = self.signatures.iter().rev().find(|(_, _, r)| near(r));
            return found.map(|(bar, _, _)| Change::Signature(*bar));
        }
        self.tempos
            .iter()
            .rev()
            .find(|(_, x, r)| {
                let on_step = (pos.x - x).abs() <= 4.0;
                on_step || (near(r) && r.y_range().expand(3.0).contains(pos.y))
            })
            .map(|(beat, _, _)| Change::Tempo(*beat))
    }
}

impl TimelineView {
    /// Draws the tempo lane, its name in `head` and its changes in `area`, and edits them.
    pub(super) fn tempo_lane(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        (head, area): (Rect, Rect),
        scale: Scale,
        settings: &EditSettings,
    ) {
        self.tempo_rect = area;
        let visuals = ui.visuals().clone();
        let painter = ui.painter().with_clip_rect(head.union(area));
        painter.rect_filled(head, 0.0, visuals.panel_fill);
        painter.rect_filled(area, 0.0, visuals.extreme_bg_color);
        self.tempo_head(ui, doc, project, head);

        let rate = project.sample_rate;
        let grid = &project.tempo;
        let response = ui.interact(
            area,
            ui.scope_id().with("tempo-lane"),
            Sense::click_and_drag(),
        );
        let shown = labels(grid, grid, area, scale, rate);
        // Where a pointer is, in beats; changes go on the grid, on the beats when it is off, or
        // anywhere with Ctrl.
        let beat_at = |x: f32| grid.sample_to_beat(scale.sample(x), rate);
        let free = ui.input(|i| i.modifiers.command);
        let step = if settings.snapping() {
            settings.grid.beats()
        } else {
            Some(1.0)
        };
        let snapped = |x: f32| {
            if free {
                (beat_at(x) / TICK).round() * TICK
            } else {
                grid.snap_beat(beat_at(x), step)
            }
        };
        let on_signatures = |pos: Pos2| pos.y < area.top() + SIGNATURES;

        if self.tempo_drag.is_none()
            && let Some(pos) = response.hover_pos()
        {
            ui.ctx().set_cursor_icon(match shown.at(pos, area) {
                Some(change) if !change.first() => CursorIcon::Grab,
                None if on_signatures(pos) => CursorIcon::Default,
                Some(Change::Signature(_)) => CursorIcon::PointingHand,
                _ => CursorIcon::ResizeVertical,
            });
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(pos) = ui
                .input(|i| i.pointer.press_origin())
                .or(response.interact_pointer_pos())
        {
            // Away from the changes, a drag sets the tempo playing there.
            let change = shown.at(pos, area).or_else(|| {
                let playing = grid.tempos().iter().rfind(|t| t.beat <= beat_at(pos.x));
                playing
                    .filter(|_| !on_signatures(pos))
                    .map(|t| Change::Tempo(t.beat))
            });
            self.tempo_drag = change.map(|change| TempoDrag {
                change,
                origin: pos,
                sideways: match change {
                    Change::Signature(_) => Some(true),
                    Change::Tempo(_) if change.first() || shown.at(pos, area).is_none() => {
                        Some(false)
                    }
                    Change::Tempo(_) => None,
                },
                pulled: false,
                map: None,
            });
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.tempo_drag = None;
        }
        if let Some(drag) = &mut self.tempo_drag
            && let Some(pos) = ui.input(|i| i.pointer.latest_pos())
        {
            let delta = pos - drag.origin;
            drag.pulled |= delta.length() >= 3.0;
            if drag.sideways.is_none() && delta.length() >= 4.0 {
                drag.sideways = Some(delta.x.abs() >= delta.y.abs());
            }
            drag.map = match (drag.sideways.filter(|_| drag.pulled), drag.change) {
                (Some(true), change) if !change.first() => {
                    let start = match change {
                        Change::Tempo(beat) => beat,
                        Change::Signature(bar) => grid.bar_start(bar),
                    };
                    let x = scale.x(grid.beat_to_sample(start, rate)) + delta.x;
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    Some(moved(grid, change, snapped(x)))
                }
                (Some(false), Change::Tempo(beat)) => {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let speed = BPM_PER_PIXEL * if fine { 0.1 } else { 1.0 };
                    let to = grid.bpm_at_beat(beat) - f64::from(delta.y) * speed;
                    // Whole BPMs, tenths with Shift.
                    let step = if fine { 10.0 } else { 1.0 };
                    let to = ((to * step).round() / step).clamp(*TEMPOS.start(), *TEMPOS.end());
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                    value_tag(
                        ui.ctx(),
                        pos,
                        format!("{} BPM", bpm_text(to)),
                        visuals.selection.bg_fill,
                    );
                    Some(grid.with_tempo(beat, to))
                }
                _ => None,
            };
        }
        let preview = self.tempo_drag.as_ref().and_then(|d| d.map.clone());
        self.draw_tempo(
            &painter.with_clip_rect(area),
            area,
            preview.as_ref().unwrap_or(grid),
            (grid, doc.player().position(), rate),
            scale,
            &visuals,
        );
        painter.hline(
            head.left()..=area.right(),
            head.bottom() - 0.5,
            Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color),
        );
        if response.drag_stopped_by(egui::PointerButton::Primary)
            && let Some(drag) = self.tempo_drag.take()
            && let Some(map) = drag.map
        {
            let label = match drag.change {
                Change::Tempo(_) => tr("Tempo"),
                Change::Signature(_) => tr("Signature"),
            };
            doc.change_tempo(label, None, None, |_| map);
        }

        // A change under the pointer, or where a new one would go.
        let target = |pos: Pos2| -> Change {
            shown.at(pos, area).unwrap_or_else(|| {
                if on_signatures(pos) {
                    Change::Signature(grid.nearest_bar(beat_at(pos.x)))
                } else {
                    Change::Tempo(snapped(pos.x).max(0.0))
                }
            })
        };
        let pointer = response.interact_pointer_pos();
        if response.double_clicked()
            && let Some(pos) = pointer
        {
            self.type_tempo(project, target(pos));
        } else if response.clicked()
            && let Some(pos) = pointer
        {
            doc.player_mut()
                .locate(settings.snap(project, scale.sample(pos.x)));
        }
        if response.secondary_clicked()
            && let Some(pos) = pointer
        {
            self.tempo_target = Some((target(pos), beat_at(pos.x)));
        }
        if let Some((change, beat)) = self.tempo_target {
            response.context_menu(|ui| self.tempo_menu(ui, doc, project, change, beat));
        }
        if self.tempo_drag.is_none() {
            response.on_hover_text(tr(
                "Double-click to add a tempo change, or a time signature change at the top; drag a \
                 change sideways to move it, up or down to set its tempo; right-click to delete it",
            ));
        }
        self.tempo_value_field(ui, doc, project, area, scale);
    }

    /// The lane's name and what follows its changes.
    fn tempo_head(&mut self, ui: &mut Ui, doc: &mut Document, project: &Project, head: Rect) {
        let visuals = ui.visuals().clone();
        let painter = ui.painter().with_clip_rect(head);
        painter.text(
            pos2(head.left() + 10.0, head.top() + 14.0),
            Align2::LEFT_CENTER,
            tr("Tempo"),
            crate::theme::strong(13.0),
            visuals.strong_text_color(),
        );
        let hide = Rect::from_min_size(
            pos2(head.right() - 26.0, head.top() + 5.0),
            vec2(20.0, 18.0),
        );
        if ui
            .put(hide, egui::Button::new("✕").frame(false))
            .on_hover_text(tr("Hide the tempo lane; its changes stay"))
            .clicked()
        {
            self.requests.push(Action::TempoLane);
        }
        let row = Rect::from_min_max(
            pos2(head.left() + 8.0, head.top() + 28.0),
            pos2(head.right() - 8.0, head.bottom() - 6.0),
        );
        let mut follow = !project.audio_keeps_time;
        ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
            ui.set_clip_rect(row.intersect(ui.clip_rect()));
            ui.horizontal_centered(|ui| {
                let text = egui::RichText::new(tr("Audio follows the bars")).size(11.0);
                if ui
                    .checkbox(&mut follow, text)
                    .on_hover_text(tr(
                        "When a change moves the bars, the audio clips after it start on the same \
                         beat, their sound not stretched, with the markers, the loop and the \
                         automation. Off, they keep their time; MIDI always follows the bars",
                    ))
                    .changed()
                {
                    doc.history_mut().edit(tr("Audio follows the bars"), |p| {
                        p.audio_keeps_time = !follow
                    });
                }
            });
        });
    }

    fn draw_tempo(
        &self,
        painter: &egui::Painter,
        area: Rect,
        map: &TempoMap,
        (grid, position, rate): (&TempoMap, u64, u32),
        scale: Scale,
        visuals: &egui::Visuals,
    ) {
        let ink = visuals.text_color();
        let line = visuals.selection.bg_fill;
        let strip = Rect::from_min_max(area.min, pos2(area.right(), area.top() + SIGNATURES));
        painter.rect_filled(strip, 0.0, ink.gamma_multiply(0.04));
        painter.hline(
            strip.x_range(),
            strip.bottom(),
            Stroke::new(1.0, ink.gamma_multiply(0.08)),
        );
        // The bars, as on the tracks.
        let beat = |x: f32| grid.sample_to_beat(scale.sample(x), rate);
        let (from, to) = (beat(area.left()), beat(area.right()));
        for (x, _) in bar_lines(grid, (from, to), scale, rate, 60.0) {
            painter.vline(
                x,
                area.y_range(),
                Stroke::new(1.0, ink.gamma_multiply(0.10)),
            );
        }
        let shown = labels(map, grid, area, scale, rate);
        let y_of = heights(map, area);
        for (i, t) in map.tempos().iter().enumerate() {
            let left = shown.tempos[i].1;
            let next = shown.tempos.get(i + 1).map(|n| n.1);
            let right = next.unwrap_or(area.right()).min(area.right() + 10.0);
            if right < area.left() || left > area.right() {
                continue;
            }
            let y = y_of(t.bpm);
            painter.rect_filled(
                Rect::from_min_max(pos2(left, y), pos2(right, area.bottom())),
                0.0,
                line.gamma_multiply(0.14),
            );
            painter.hline(left..=right, y, Stroke::new(2.0, line));
            if i > 0 {
                let from = y_of(map.tempos()[i - 1].bpm);
                painter.vline(left, from.min(y)..=from.max(y), Stroke::new(2.0, line));
                painter.circle_filled(pos2(left, y), 3.5, line);
            }
            // The tempo playing at the left edge stays readable, unless the next one is there.
            let galley = painter.layout_no_wrap(
                bpm_text(t.bpm),
                crate::theme::strong(11.0),
                visuals.strong_text_color(),
            );
            let x = left.max(area.left()) + 5.0;
            if next.is_none_or(|n| x + galley.size().x < n) {
                painter.galley(pos2(x, y - 14.5), galley, ink);
            }
        }
        for (i, (bar, _, tab)) in shown.signatures.iter().enumerate() {
            let next = shown.signatures.get(i + 1).map(|n| n.1);
            let left = tab.left();
            if left > area.right() || next.is_some_and(|n| left + tab.width() > n && i == 0) {
                continue;
            }
            painter.rect_filled(*tab, 3.0, ink.gamma_multiply(0.16));
            painter.text(
                tab.center(),
                Align2::CENTER_CENTER,
                value_text(map, Change::Signature(*bar)),
                crate::theme::strong(10.5),
                visuals.strong_text_color(),
            );
        }
        let x = scale.x(position);
        if x >= area.left() && x <= area.right() {
            painter.vline(
                x,
                area.y_range(),
                Stroke::new(1.5, Color32::from_rgb(255, 78, 66)),
            );
        }
    }

    /// The menu of a change, or of an empty place of the lane at `beat`.
    fn tempo_menu(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        change: Change,
        beat: f64,
    ) {
        let map = &project.tempo;
        let there = match change {
            Change::Tempo(beat) => map.tempos().iter().any(|t| t.beat == beat),
            Change::Signature(bar) => map.signatures().iter().any(|s| s.bar == bar),
        };
        if there {
            if ui
                .button(trf!("Change {value}…", value = value_text(map, change)))
                .clicked()
            {
                self.type_tempo(project, change);
                ui.close();
            }
            if !change.first() && ui.button(tr("Delete this change")).clicked() {
                doc.change_tempo(tr("Delete this change"), None, None, |map| match change {
                    Change::Tempo(beat) => map.without_tempo(beat),
                    Change::Signature(bar) => map.without_signature(bar),
                });
                ui.close();
            }
            ui.separator();
        }
        let tempo = match change {
            Change::Tempo(beat) => beat,
            Change::Signature(_) => map.bar_start(map.nearest_bar(beat)),
        };
        self.add_change_items(ui, project, tempo);
        ui.separator();
        if ui.button(tr("Hide the tempo lane")).clicked() {
            self.requests.push(Action::TempoLane);
            ui.close();
        }
    }

    /// The menu items adding a tempo change at `beat`, or a signature at the bar nearest to it.
    pub(super) fn add_change_items(&mut self, ui: &mut Ui, project: &Project, beat: f64) {
        for (text, change) in [
            (tr("Add a tempo change here…"), Change::Tempo(beat)),
            (
                tr("Add a time signature change here…"),
                Change::Signature(project.tempo.nearest_bar(beat)),
            ),
        ] {
            if ui.button(text).clicked() {
                if !self.show_tempo {
                    self.requests.push(Action::TempoLane);
                }
                self.type_tempo(project, change);
                ui.close();
            }
        }
    }

    /// Opens the field over the lane, on the value playing where `change` is.
    fn type_tempo(&mut self, project: &Project, change: Change) {
        self.tempo_field = Some(TempoField {
            change,
            text: value_text(&project.tempo, change),
            focused: false,
        });
    }

    /// Enter or a click away keeps the value typed, Escape leaves the lane as it was.
    fn tempo_value_field(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        project: &Project,
        area: Rect,
        scale: Scale,
    ) {
        let Some(field) = &mut self.tempo_field else {
            return;
        };
        let map = &project.tempo;
        let (beat, y) = match field.change {
            Change::Tempo(beat) => (beat, area.top() + SIGNATURES + 6.0),
            Change::Signature(bar) => (map.bar_start(bar), area.top() - 2.0),
        };
        let x = scale.x(map.beat_to_sample(beat, project.sample_rate));
        let x = x.clamp(area.left(), (area.right() - 70.0).max(area.left()));
        let (mut done, mut keep) = (false, false);
        egui::Area::new(egui::Id::unique("tempo-value"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(x, y))
            .show(ui.ctx(), |ui| {
                let output = egui::TextEdit::singleline(&mut field.text)
                    .desired_width(54.0)
                    .font(FontId::proportional(12.0))
                    .show(ui);
                let response = output.response.response;
                if !field.focused {
                    response.request_focus();
                    let mut state = output.state;
                    let all = egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(field.text.chars().count()),
                    );
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), response.id);
                    field.focused = true;
                } else if response.lost_focus() {
                    done = true;
                    keep = !ui.input(|i| i.key_pressed(egui::Key::Escape));
                }
            });
        if !done {
            return;
        }
        let Some(field) = self.tempo_field.take().filter(|_| keep) else {
            return;
        };
        match field.change {
            Change::Tempo(beat) => {
                if let Some(bpm) = parse_tempo(&field.text) {
                    doc.change_tempo(tr("Tempo"), None, None, |m| m.with_tempo(beat, bpm));
                }
            }
            Change::Signature(bar) => {
                if let Some((n, d)) = parse_signature(&field.text) {
                    doc.change_tempo(tr("Signature"), None, None, |m| m.with_signature(bar, n, d));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_typed() {
        assert_eq!(parse_tempo(" 92,5 "), Some(92.5));
        assert_eq!(parse_tempo("5000"), Some(400.0));
        assert_eq!(parse_tempo("fast"), None);
        assert_eq!(parse_signature("7 / 8"), Some((7, 8)));
        for wrong in ["7", "0/4", "4/3", "40/4", "a/b"] {
            assert_eq!(parse_signature(wrong), None, "{wrong}");
        }
        assert_eq!(bpm_text(120.0), "120");
        assert_eq!(bpm_text(92.5), "92.5");
    }

    #[test]
    fn the_label_of_the_tempo_playing_at_the_left_edge_is_found_there() {
        let map = TempoMap::constant(120.0, 4, 4).with_tempo(8.0, 90.0);
        let area = Rect::from_min_size(pos2(100.0, 0.0), vec2(600.0, LANE));
        let scale = Scale {
            left: 100.0,
            scroll: 96_000.0,
            zoom: 480.0,
        };
        let shown = labels(&map, &map, area, scale, 48_000);
        assert_eq!(shown.tempos[0].2.left(), 100.0);
        let on = shown.tempos[0].2.center();
        assert_eq!(shown.at(on, area), Some(Change::Tempo(0.0)));
    }

    #[test]
    fn a_change_moves_with_its_value_and_never_onto_the_start() {
        let map = TempoMap::constant(120.0, 4, 4)
            .with_tempo(8.0, 90.0)
            .with_signature(2, 3, 4);
        let later = moved(&map, Change::Tempo(8.0), 12.0);
        assert_eq!(later.bpm_at_beat(8.0), 120.0);
        assert_eq!(later.bpm_at_beat(12.0), 90.0);
        assert_eq!(
            moved(&map, Change::Tempo(8.0), -3.0).bpm_at_beat(0.0),
            120.0
        );
        let later = moved(&map, Change::Signature(2), 16.4);
        assert_eq!(later.signature_at_bar(3).numerator, 4);
        assert_eq!(later.signature_at_bar(4).numerator, 3);
        let first = moved(&map, Change::Signature(2), 0.0);
        assert_eq!(first.signature_at_bar(0).numerator, 4);
        assert_eq!(first.signature_at_bar(1).numerator, 3);
    }
}
