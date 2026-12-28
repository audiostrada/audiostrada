//! Which bus each track goes to, by its family or as arranged by hand in the list.

use super::*;

/// How far the tracks of a bus are set in.
pub(super) const INDENT: f32 = 16.0;

/// What the list shows from top to bottom, the tracks of a bus under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Item {
    Bus(&'static str),
    Track(TrackId),
}

/// Where what is dragged can land: a place in a bus, or in the list, out of the buses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Landing {
    InBus(&'static str, usize),
    Top(usize),
}

/// A row of the list, to drop on.
pub(super) struct Zone {
    pub(super) rect: Rect,
    pub(super) on: Spot,
}

/// What a row shows; `at` is the place in the list of the item it belongs to.
#[derive(Clone, Copy)]
pub(super) enum Spot {
    Header {
        key: &'static str,
        at: usize,
    },
    Track {
        key: &'static str,
        place: usize,
        at: usize,
    },
    Alone {
        at: usize,
    },
    End {
        at: usize,
    },
}

impl Spot {
    fn at(self) -> usize {
        match self {
            Spot::Header { at, .. }
            | Spot::Track { at, .. }
            | Spot::Alone { at }
            | Spot::End { at } => at,
        }
    }
}

/// What was arranged by hand.
#[derive(Default)]
pub(super) struct Arranged {
    /// The bus chosen for a track, or none.
    placed: Vec<(TrackId, Option<&'static str>)>,
    /// The order of the buses' tracks. A bus named here is kept with a single track.
    orders: Vec<(&'static str, Vec<TrackId>)>,
    /// The order of the list.
    top: Option<Vec<Item>>,
    /// The buses renamed.
    names: Vec<(&'static str, String)>,
}

impl Arranged {
    fn order(&self, key: &str) -> Option<&Vec<TrackId>> {
        self.orders.iter().find(|o| o.0 == key).map(|o| &o.1)
    }

    fn set_order(&mut self, key: &'static str, tracks: Vec<TrackId>) {
        self.orders.retain(|o| o.0 != key);
        self.orders.push((key, tracks));
    }

    /// The name of a bus: its own, else its family's.
    pub(super) fn name(&self, key: &str) -> &str {
        let own = self.names.iter().find(|n| n.0 == key);
        own.map_or_else(|| family_name(key), |n| n.1.as_str())
    }

    /// Names a bus; nothing gives it its family's name back.
    pub(super) fn rename(&mut self, key: &'static str, name: &str) {
        self.names.retain(|n| n.0 != key);
        let name = name.trim();
        if !name.is_empty() && name != family_name(key) {
            self.names.push((key, name.to_owned()));
        }
    }
}

fn family_name(key: &str) -> &'static str {
    let group = rules::GROUPS.iter().find(|g| g.0 == key);
    group.map_or("", |g| tr(g.1))
}

impl PrepareWindow {
    /// The bus a track goes to; `None` for one left out, or already in a bus of the project.
    fn bus_of(&self, row: &Row) -> Option<&'static str> {
        let State::Ready(r) = &row.state else {
            return None;
        };
        if !self.can_move(row) {
            return None;
        }
        match self.arranged.placed.iter().find(|x| x.0 == row.track) {
            Some((_, key)) => *key,
            None => rules::group(r.instrument),
        }
    }

    /// The track can be dragged to another bus.
    pub(super) fn can_move(&self, row: &Row) -> bool {
        self.grouping
            && row.included
            && row.bus.is_none()
            && row.saved.parent.is_none()
            && matches!(row.state, State::Ready(_))
    }

    /// The tracks going to the bus `key`: in the order set by hand, then in the usual order of
    /// their instruments.
    fn members(&self, key: &'static str) -> Vec<TrackId> {
        let order = self.arranged.order(key);
        let mut tracks: Vec<((usize, usize), TrackId)> = self
            .rows
            .iter()
            .filter(|row| self.bus_of(row) == Some(key))
            .filter_map(|row| {
                let State::Ready(r) = &row.state else {
                    return None;
                };
                let by_hand = order.and_then(|o| o.iter().position(|t| *t == row.track));
                let usual = Instrument::ALL.iter().position(|i| *i == r.instrument)?;
                Some(((by_hand.unwrap_or(usize::MAX), usual), row.track))
            })
            .collect();
        tracks.sort_by_key(|t| t.0);
        tracks.into_iter().map(|t| t.1).collect()
    }

    /// The buses the list shows: those proposed, and those emptied by hand, to drop a track in
    /// again.
    pub(super) fn listed(&self) -> Groups {
        if !self.grouping {
            return Vec::new();
        }
        rules::GROUPS
            .iter()
            .map(|&(key, _)| (key, self.members(key)))
            .filter(|(key, tracks)| tracks.len() >= 2 || self.arranged.order(key).is_some())
            .collect()
    }

    /// The buses proposed, in the order of the list: the groups of at least two tracks kept
    /// that are in no bus yet, and those arranged by hand while they hold a track.
    pub(super) fn groups(&self) -> Groups {
        let mut groups = self.listed();
        groups.retain(|g| !g.1.is_empty());
        let top = self.top();
        groups.sort_by_key(|g| top.iter().position(|i| *i == Item::Bus(g.0)));
        groups
    }

    /// The list from top to bottom: as arranged by hand, else as the project will be, the
    /// buses together where the first of their tracks was.
    pub(super) fn top(&self) -> Vec<Item> {
        let listed = self.listed();
        let place = |t: TrackId| self.structure.iter().position(|id| *id == t);
        let grouped: Vec<TrackId> = listed.iter().flat_map(|g| g.1.clone()).collect();
        let first = grouped.iter().filter_map(|t| place(*t)).min();
        let mut alone: Vec<TrackId> = self
            .rows
            .iter()
            .filter(|r| r.group.is_none() && !grouped.contains(&r.track))
            .map(|r| r.track)
            .collect();
        alone.sort_by_key(|t| place(*t));
        let after =
            alone.split_off(alone.partition_point(|t| first.is_some() && place(*t) < first));
        let usual = alone
            .into_iter()
            .map(Item::Track)
            .chain(listed.iter().map(|g| Item::Bus(g.0)))
            .chain(after.into_iter().map(Item::Track));
        let Some(by_hand) = &self.arranged.top else {
            return usual.collect();
        };
        // What was not there when it was arranged goes last.
        let mut items: Vec<Item> = usual.collect();
        items.sort_by_key(|i| by_hand.iter().position(|h| h == i).unwrap_or(usize::MAX));
        items
    }

    /// The order the project is given; nothing when it is left as it is.
    pub(super) fn order(&self, groups: &Groups) -> Vec<Item> {
        if groups.is_empty() && self.arranged.top.is_none() || !self.grouping {
            return Vec::new();
        }
        self.top()
    }

    /// Puts what was dragged where it was dropped. False when it was there already.
    pub(super) fn arrange(&mut self, dragged: Item, to: Landing) -> bool {
        let mut top = self.top();
        let was = top.iter().position(|i| *i == dragged);
        let stays = |from: usize, to: usize| to == from || to == from + 1;
        match (dragged, to) {
            (_, Landing::Top(at)) => {
                if was.is_some_and(|i| stays(i, at)) {
                    return false;
                }
                let at = at - usize::from(was.is_some_and(|i| i < at));
                top.retain(|i| *i != dragged);
                top.insert(at.min(top.len()), dragged);
                if let (Item::Track(track), None) = (dragged, was) {
                    self.leave_bus(track);
                    self.place(track, None);
                }
            }
            (Item::Track(track), Landing::InBus(key, at)) => {
                let mut tracks = self.members(key);
                let from = tracks.iter().position(|t| *t == track);
                if from.is_some_and(|i| stays(i, at)) {
                    return false;
                }
                if from.is_none() {
                    self.leave_bus(track);
                }
                let at = at - usize::from(from.is_some_and(|i| i < at));
                tracks.retain(|t| *t != track);
                tracks.insert(at.min(tracks.len()), track);
                self.arranged.set_order(key, tracks);
                self.place(track, Some(key));
                top.retain(|i| *i != dragged);
            }
            (Item::Bus(_), Landing::InBus(..)) => return false,
        }
        self.arranged.top = Some(top);
        true
    }

    /// Takes a track out of the bus it goes to, which stays with what is left.
    fn leave_bus(&mut self, track: TrackId) {
        let bus = self.listed().into_iter().find(|g| g.1.contains(&track));
        if let Some((key, mut tracks)) = bus {
            tracks.retain(|t| *t != track);
            self.arranged.set_order(key, tracks);
        }
    }

    fn place(&mut self, track: TrackId, key: Option<&'static str>) {
        self.arranged.placed.retain(|x| x.0 != track);
        self.arranged.placed.push((track, key));
    }

    /// Follows a track or a bus dragged over the list: shows where it would land, scrolls near
    /// the edges, and says where it was dropped.
    pub(super) fn follow_drag(
        &self,
        ui: &Ui,
        p: &Palette,
        zones: &[Zone],
    ) -> Option<(Item, Landing)> {
        let dragged = *egui::DragAndDrop::payload::<Item>(ui.ctx())?;
        let pointer = ui.input(|i| i.pointer.latest_pos())?;
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        match dragged {
            Item::Track(track) => {
                let row = self.rows.iter().find(|r| r.track == track)?;
                carried(ui, p, &row.name, row.color, pointer);
            }
            Item::Bus(key) => carried(ui, p, self.arranged.name(key), p.accent, pointer),
        }
        let area = ui.clip_rect();
        if !area.contains(pointer) {
            return None;
        }
        let edge = 28.0;
        let push = if pointer.y < area.top() + edge {
            1.0
        } else if pointer.y > area.bottom() - edge {
            -1.0
        } else {
            0.0
        };
        if push != 0.0 {
            let step = push * 360.0 * ui.input(|i| i.stable_dt).min(0.05);
            ui.scroll_with_delta_animation(vec2(0.0, step), egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        let zone = zones.iter().min_by(|a, b| {
            let far = |z: &Zone| (pointer.y - z.rect.y_range().clamp(pointer.y)).abs();
            far(a).total_cmp(&far(b))
        })?;
        // A bus lands beside another one, tracks included.
        let rect = match dragged {
            Item::Bus(_) => zones
                .iter()
                .filter(|z| z.on.at() == zone.on.at())
                .fold(Rect::NOTHING, |all, z| all.union(z.rect)),
            Item::Track(_) => zone.rect,
        };
        let above = pointer.y < rect.center().y;
        let (landing, y) = match (dragged, zone.on) {
            (_, Spot::End { at }) => (Landing::Top(at), rect.top() - 1.5),
            // The top of a bus's name is before it, the bottom in it.
            (Item::Track(_), Spot::Header { key, .. }) if !above => {
                (Landing::InBus(key, 0), rect.bottom() + 1.5)
            }
            (Item::Track(_), Spot::Track { key, place, .. }) if above => {
                (Landing::InBus(key, place), rect.top() - 1.5)
            }
            (Item::Track(_), Spot::Track { key, place, .. }) => {
                (Landing::InBus(key, place + 1), rect.bottom() + 1.5)
            }
            (_, spot) if above => (Landing::Top(spot.at()), rect.top() - 1.5),
            (_, spot) => (Landing::Top(spot.at() + 1), rect.bottom() + 1.5),
        };
        let left = match landing {
            Landing::InBus(..) => INDENT,
            Landing::Top(_) => 0.0,
        };
        let across = egui::Rangef::new(area.left() + left, area.right());
        ui.painter().hline(across, y, Stroke::new(2.0, p.accent));
        ui.input(|i| i.pointer.any_released())
            .then_some((dragged, landing))
    }
}

/// The name of what is dragged, beside the pointer.
fn carried(ui: &Ui, p: &Palette, name: &str, color: Color32, pointer: egui::Pos2) {
    let layer = egui::LayerId::new(egui::Order::Tooltip, ui.scope_id().with("list-drag"));
    let painter = ui.ctx().layer_painter(layer);
    let galley = painter.layout_no_wrap(name.to_owned(), theme::strong(12.0), p.text);
    let rect = Rect::from_min_size(pointer + vec2(12.0, 8.0), galley.size() + vec2(20.0, 10.0));
    painter.rect(
        rect,
        radius(p),
        theme::mix(p.surface, color, 0.3),
        Stroke::new(1.0, color),
        StrokeKind::Inside,
    );
    painter.galley(rect.min + vec2(10.0, 5.0), galley, p.text);
}

/// Shown under a list ending with a bus while something is dragged, to land after it.
pub(super) fn loose_strip(ui: &mut Ui, p: &Palette) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, radius(p), theme::mix(bar_fill(p), p.surface, 0.5));
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        tr("Out of the buses"),
        FontId::proportional(11.0),
        p.weak,
    );
    rect
}
