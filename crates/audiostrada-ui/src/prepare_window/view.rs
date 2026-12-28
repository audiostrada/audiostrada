//! The window drawn: the header, the list of tracks, the mix, one track's steps, the footer.

use super::*;

impl PrepareWindow {
    /// The top bar: the logo, what is being done and to which tracks.
    pub(super) fn header(&mut self, ui: &mut Ui, p: &Palette, mode: Mode, width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 58.0), Sense::hover());
        let color = match (self.tab, self.view) {
            (Tab::Tracks, View::Track(k)) => self.rows.get(k).map_or(p.accent, |r| r.color),
            _ => p.accent,
        };
        let painter = ui.painter().clone();
        let bar = paint_top_band(&painter, p, rect, color);
        let (title, detail) = match self.rows.as_slice() {
            [one] => (
                tr("Express Mix").to_owned(),
                format!("{} · {}", mode.title(), one.name),
            ),
            rows => (
                trf!(
                    "Express Mix: {count} tracks",
                    count = rows.iter().filter(|r| r.group.is_none()).count()
                ),
                mode.title().to_owned(),
            ),
        };
        let weak = p.weak;
        paint_title(
            &painter,
            p,
            bar,
            width - 40.0,
            &title,
            &|painter, at| {
                painter.text(
                    at,
                    Align2::LEFT_CENTER,
                    &detail,
                    FontId::proportional(11.5),
                    weak,
                );
            },
            false,
        );
    }

    /// The check of the tracks first; then the tabs: the mix, or the tracks one by one.
    pub(super) fn body(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        doc: &mut Document,
        mode: Mode,
        size: egui::Vec2,
    ) {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let column = |area: Rect| {
            egui::UiBuilder::new()
                .max_rect(area)
                .layout(egui::Layout::top_down(egui::Align::Min))
        };
        if self.view == View::Check {
            let mut all = ui.new_child(column(rect.shrink2(vec2(24.0, 16.0))));
            all.set_clip_rect(rect);
            self.check(&mut all, p, doc, mode);
            return;
        }
        if self.single() {
            if !matches!(self.view, View::Track(_)) {
                self.view = View::Track(0);
            }
            let band = rect.with_max_y(rect.top() + BAND);
            let mut top = ui.new_child(column(band.shrink2(vec2(22.0, 12.0))));
            top.set_clip_rect(band);
            self.band(&mut top, p, mode);
            ui.painter().line_segment(
                [band.left_bottom(), band.right_bottom()],
                Stroke::new(1.0, line_edge(p)),
            );
            let side = rect.with_min_y(band.bottom() + 1.0);
            let mut right = ui.new_child(column(side.shrink2(vec2(22.0, 14.0))));
            right.set_clip_rect(side);
            if let View::Track(k) = self.view {
                self.track(&mut right, p, doc, mode, k);
            }
            return;
        }
        let several = self.rows.len() > 1;
        let tabs = rect.with_max_y(rect.top() + 46.0);
        {
            let mut bar = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(tabs.shrink2(vec2(22.0, 8.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            bar.spacing_mut().item_spacing.x = 0.0;
            for (k, (tab, text)) in [(Tab::Mix, tr("Mix")), (Tab::Tracks, tr("Tracks"))]
                .into_iter()
                .enumerate()
            {
                let face = if self.tab == tab {
                    Face::Lit(theme::mix(p.surface, p.accent, 0.6))
                } else {
                    Face::Plain
                };
                if chip_with(&mut bar, ("tab", k), text, face, segment_corners(p, k, 2)).clicked() {
                    self.tab = tab;
                }
            }
            bar.add_space(16.0);
            let status = self.status();
            bar.label(RichText::new(status).size(11.5).color(p.weak));
        }
        let area = rect.with_min_y(tabs.bottom());
        match self.tab {
            Tab::Mix => {
                let mut mix = ui.new_child(column(area.shrink2(vec2(22.0, 12.0))));
                mix.set_clip_rect(area);
                egui::ScrollArea::vertical()
                    .id_salt("mix")
                    .auto_shrink([false, false])
                    .show(&mut mix, |ui| self.mix_tab(ui, p, mode));
            }
            Tab::Tracks => {
                let list = area.with_max_x(area.left() + LIST);
                let side = if several {
                    area.with_min_x(list.right() + 1.0)
                } else {
                    area
                };
                if several {
                    ui.painter().rect_filled(list, 0.0, bar_fill(p));
                    ui.painter().line_segment(
                        [list.right_top(), list.right_bottom()],
                        Stroke::new(1.0, line_edge(p)),
                    );
                    let mut left = ui.new_child(column(list.shrink(8.0)));
                    left.set_clip_rect(list);
                    self.list(&mut left, p, doc, mode);
                }
                if !matches!(self.view, View::Track(_)) && !self.rows.is_empty() {
                    self.view = View::Track(0);
                }
                let mut right = ui.new_child(column(side.shrink2(vec2(22.0, 16.0))));
                right.set_clip_rect(side);
                if let View::Track(k) = self.view {
                    self.track(&mut right, p, doc, mode, k);
                }
            }
        }
    }

    /// A single track's settings, in a band above its page: the style (its tone and its
    /// dynamics, never the project's console), then a small knob for each part that applies to
    /// one track. The ambience only while the project has no space yet.
    pub(super) fn band(&mut self, ui: &mut Ui, p: &Palette, mode: Mode) {
        let (mut changed, mut settled) = (false, false);
        let ambience = self.spaces_were.is_empty();
        let knobs = usize::from(mode.cleans())
            + usize::from(mode.brings_out()) * (2 + usize::from(ambience));
        let knob_width = 104.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let style_width = ui.available_width() - knobs as f32 * (knob_width + 8.0) - 16.0;
            if mode.brings_out() {
                ui.vertical(|ui| {
                    ui.set_width(style_width);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.label(RichText::new(tr("Style")).font(theme::strong(13.0)));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for c in Character::STYLES {
                            let face = if c == self.flavor.character {
                                Face::Lit(theme::mix(p.surface, style_color(c), 0.55))
                            } else {
                                Face::Plain
                            };
                            if chip(ui, ("band-style", c.name()), tr(c.name()), face)
                                .on_hover_text(tr(c.description()))
                                .clicked()
                                && c != self.flavor.character
                            {
                                self.flavor.character = c;
                                let (depth, place, _) = c.place();
                                self.depth = depth;
                                if ambience {
                                    self.ambience = place;
                                }
                                changed = true;
                                settled = true;
                            }
                        }
                    });
                    let mut intensity = self.flavor.amount * 100.0;
                    let slider = fader(
                        ui,
                        p,
                        ("band-intensity", tr("Intensity")),
                        &mut intensity,
                        style_color(self.flavor.character),
                        true,
                    );
                    if slider.changed() {
                        self.flavor.amount = intensity / 100.0;
                        changed = true;
                        settled |= !slider.dragged();
                    }
                    settled |= slider.drag_stopped();
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut spaced = false;
                if mode.brings_out() && ambience {
                    let (_, s) = small_dose(
                        ui,
                        p,
                        ("band-ambience", tr("Ambience"), AMBIENCE),
                        (&mut self.ambience, self.flavor.character.place().1),
                        knob_width,
                        &ambience_word,
                    );
                    spaced |= s;
                }
                if mode.brings_out() {
                    let (_, s) = small_dose(
                        ui,
                        p,
                        ("band-depth", tr("Space"), SPACE),
                        (&mut self.depth, 0.3),
                        knob_width,
                        &space_word,
                    );
                    spaced |= s;
                    let (c, s) = small_dose(
                        ui,
                        p,
                        ("band-bring", tr("Bring out"), p.accent),
                        (&mut self.bring.0, 0.5),
                        knob_width,
                        &|v| tr(Strength(v).name()),
                    );
                    changed |= c;
                    settled |= s;
                }
                if mode.cleans() {
                    let (c, s) = small_dose(
                        ui,
                        p,
                        ("band-clean", tr("Clean up"), CUT),
                        (&mut self.clean.0, 0.5),
                        knob_width,
                        &|v| tr(Strength(v).name()),
                    );
                    changed |= c;
                    settled |= s;
                }
                settled |= spaced;
            });
        });
        if changed {
            self.repropose(mode);
        }
        self.follow_knobs(ui, settled);
    }

    /// The tracks being listened to, or what the mix is given, in a few words.
    pub(super) fn status(&self) -> String {
        let total = self.rows.iter().filter(|r| r.group.is_none()).count();
        let done = self
            .rows
            .iter()
            .filter(|r| r.group.is_none() && matches!(r.state, State::Ready(_) | State::Failed(_)))
            .count();
        if done < total {
            return trf!(
                "Listening to the tracks: {done} of {total}",
                done = done,
                total = total
            );
        }
        let kept = self
            .rows
            .iter()
            .filter(|r| r.group.is_none() && r.included && matches!(r.state, State::Ready(_)))
            .count();
        let mut parts = vec![trf!(
            "{count} of {total} included",
            count = kept,
            total = total
        )];
        if !self.made_for.is_empty() {
            parts.push(trf!("{count} bus(es)", count = self.made_for.len()));
        }
        parts.join(" · ")
    }

    /// The first screen for several tracks, while they are listened to: each one's instrument
    /// as found, to correct, whether it is included, its mute and solo; then the grouping into
    /// buses. Continue leads to the overview, where all of it can still be changed.
    pub(super) fn check(&mut self, ui: &mut Ui, p: &Palette, doc: &mut Document, mode: Mode) {
        ui.spacing_mut().item_spacing.y = 6.0;
        heading(
            ui,
            p,
            tr("Check the tracks"),
            tr(
                "Each instrument is found from the track's name: correct those that are wrong, \
                leave out those to keep as they are.",
            ),
            |ui| ui.label(""),
        );
        let strengths = (self.clean, self.bring, self.flavor);
        let footer = 118.0;
        let mut changed = false;
        egui::ScrollArea::vertical()
            .id_salt("check")
            .auto_shrink([false, false])
            .max_height((ui.available_height() - footer).max(120.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (k, row) in self.rows.iter_mut().enumerate() {
                    if row.group.is_none() {
                        changed |= check_row(ui, p, doc, row, k, mode, strengths);
                    }
                }
            });
        ui.add_space(8.0);
        let mut grouping = self.grouping;
        let status = self.grouping_status(true);
        let width = ui.available_width();
        if tile(
            ui,
            p,
            width,
            (tr("Group into buses"), p.accent),
            &mut grouping,
            &status,
            tr(
                "Each family of two tracks or more in a bus of its own: drums, guitars, backing \
                vocals...",
            ),
        ) {
            self.grouping = grouping;
            changed = true;
        }
        let listening = self
            .rows
            .iter()
            .any(|r| r.bus.is_none() && !matches!(r.state, State::Ready(_) | State::Failed(_)));
        let unknown = self
            .rows
            .iter()
            .filter(|r| {
                r.included && matches!(&r.state, State::Ready(x) if x.guess == Guess::Unknown)
            })
            .count();
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let face = if listening {
                        Face::Plain
                    } else {
                        Face::Lit(p.accent)
                    };
                    let next = chip(ui, "continue", tr("Continue"), face);
                    if next.clicked() && !listening {
                        self.view = View::Overview;
                    }
                    ui.add_space(10.0);
                    let (text, ink) = if listening {
                        (tr("Listening to the tracks…").to_owned(), p.weak)
                    } else if unknown > 0 {
                        (
                            trf!(
                                "{count} tracks without an instrument will be prepared as \
                                 something else",
                                count = unknown
                            ),
                            WARN,
                        )
                    } else {
                        (tr("Every instrument is known.").to_owned(), p.weak)
                    };
                    ui.label(RichText::new(text).size(11.5).color(ink));
                });
            });
        });
        if changed {
            self.dirty = true;
        }
    }

    /// The overview's entry, then every track: whether it is prepared, its mute and solo, its
    /// instrument; a click shows what is proposed for it. Grouped, the buses proposed head
    /// their tracks; both are dragged to be arranged.
    pub(super) fn list(&mut self, ui: &mut Ui, p: &Palette, doc: &mut Document, mode: Mode) {
        ui.spacing_mut().item_spacing.y = 0.0;
        if mode.brings_out() {
            let mut grouping = self.grouping;
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                if toggle(ui, p, &mut grouping).changed() {
                    self.grouping = grouping;
                    self.dirty = true;
                }
                ui.label(RichText::new(tr("Group into buses")).font(theme::strong(12.0)))
                    .on_hover_text(tr(
                        "Each family of two tracks or more in a bus of its own, shown below: \
                         drag the buses and the tracks to arrange them, double-click a bus to rename it",
                    ));
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(8.0);
                ui.label(
                    RichText::new(self.grouping_status(false))
                        .size(10.5)
                        .color(p.weak),
                );
            });
            ui.add_space(12.0);
        }
        let total = self.rows.iter().filter(|r| r.group.is_none()).count();
        let kept = self
            .rows
            .iter()
            .filter(|r| r.group.is_none() && r.included)
            .count();
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
        let painter = ui.painter();
        painter.text(
            line.left_center() + vec2(8.0, 0.0),
            Align2::LEFT_CENTER,
            tr("Tracks"),
            theme::strong(11.0),
            p.weak,
        );
        painter.text(
            line.right_center() - vec2(8.0, 0.0),
            Align2::RIGHT_CENTER,
            trf!("{count} of {total} included", count = kept, total = total),
            FontId::proportional(10.5),
            p.weak,
        );
        ui.add_space(4.0);
        let strengths = (self.clean, self.bring, self.flavor);
        let groups = self.listed();
        let top = self.top();
        let mut opened = None;
        let mut changed = false;
        let mut dropped = None;
        let mut renamed = None;
        let movable: Vec<bool> = self.rows.iter().map(|r| self.can_move(r)).collect();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let mut zones = Vec::new();
                for (at, item) in top.iter().enumerate() {
                    let key = match *item {
                        Item::Bus(key) => key,
                        Item::Track(track) => {
                            let Some(k) = self.rows.iter().position(|r| r.track == track) else {
                                continue;
                            };
                            let shown = (self.view == View::Track(k), movable[k]);
                            let row = &mut self.rows[k];
                            let line = ui.vertical(|ui| {
                                track_row(ui, p, doc, row, k, shown, mode, strengths)
                            });
                            zones.push(Zone {
                                rect: line.response.rect,
                                on: Spot::Alone { at },
                            });
                            if line.inner.0 {
                                opened = Some(k);
                            }
                            changed |= line.inner.1;
                            continue;
                        }
                    };
                    let tracks = groups
                        .iter()
                        .find(|g| g.0 == key)
                        .map_or(&[][..], |g| g.1.as_slice());
                    let row = self.rows.iter().position(|r| r.group == Some(key));
                    let busy = row.is_some_and(|k| {
                        !matches!(self.rows[k].state, State::Ready(_) | State::Failed(_))
                    });
                    let shown = row.is_some_and(|k| self.view == View::Track(k));
                    let note = if tracks.is_empty() {
                        Some(tr("Empty: drop a track here"))
                    } else {
                        busy.then(|| tr("Listening…"))
                    };
                    let name = self.arranged.name(key);
                    let header = group_header(ui, p, key, name, shown, note);
                    zones.push(Zone {
                        rect: header.rect,
                        on: Spot::Header { key, at },
                    });
                    if header.double_clicked() {
                        self.renaming = Some((key, name.to_owned()));
                    } else if header.clicked() && row.is_some() {
                        opened = row;
                    }
                    if let Some((_, text)) = self.renaming.as_mut().filter(|r| r.0 == key)
                        && let Some(name) = rename_bus(ui, header.rect, key, text)
                    {
                        renamed = Some((key, name));
                    }
                    for (place, t) in tracks.iter().enumerate() {
                        let Some(k) = self.rows.iter().position(|r| r.track == *t) else {
                            continue;
                        };
                        let shown = (self.view == View::Track(k), movable[k]);
                        let row = &mut self.rows[k];
                        let line = ui.horizontal(|ui| {
                            ui.add_space(INDENT);
                            let (open, edit) =
                                track_row(ui, p, doc, row, k, shown, mode, strengths);
                            if open {
                                opened = Some(k);
                            }
                            changed |= edit;
                        });
                        zones.push(Zone {
                            rect: line.response.rect,
                            on: Spot::Track { key, place, at },
                        });
                    }
                    ui.add_space(4.0);
                }
                if matches!(top.last(), Some(Item::Bus(_)))
                    && egui::DragAndDrop::has_payload_of_type::<Item>(ui.ctx())
                {
                    zones.push(Zone {
                        rect: loose_strip(ui, p),
                        on: Spot::End { at: top.len() },
                    });
                }
                dropped = self.follow_drag(ui, p, &zones);
            });
        if let Some((item, to)) = dropped {
            changed |= self.arrange(item, to);
        }
        if let Some((key, name)) = renamed {
            self.renaming = None;
            if let Some(name) = name {
                self.arranged.rename(key, &name);
                if let Some(row) = self.rows.iter_mut().find(|r| r.group == Some(key)) {
                    self.arranged.name(key).clone_into(&mut row.name);
                }
                changed = true;
            }
        }
        if let Some(k) = opened {
            self.view = View::Track(k);
        }
        if changed {
            self.dirty = true;
        }
    }

    /// The console color, the style of the mix, the doses and the grouping into buses, for
    /// every track, and what they propose in all; all of it without scrolling.
    /// What the grouping does now, in a few words; `tracks` names each bus's tracks.
    fn grouping_status(&self, tracks: bool) -> String {
        if !self.grouping {
            return tr("The tracks stay where they are.").to_owned();
        }
        let groups = self.groups();
        if groups.is_empty() {
            return tr("No family has two tracks or more outside a bus yet.").to_owned();
        }
        let names: Vec<String> = groups
            .iter()
            .map(|(key, members)| {
                let name = self.arranged.name(key);
                if !tracks {
                    return name.to_owned();
                }
                let members: Vec<&str> = members
                    .iter()
                    .filter_map(|t| self.rows.iter().find(|r| r.track == *t))
                    .map(|r| r.name.as_str())
                    .collect();
                format!("{name} ({})", members.join(", "))
            })
            .collect();
        trf!(
            "{count} bus(es): {names}",
            count = names.len(),
            names = names.join(if tracks { " · " } else { ", " })
        )
    }

    /// The settings for every track: the style first (it brings its console color), with its
    /// intensity across the window, then one knob for each part.
    fn mix_tab(&mut self, ui: &mut Ui, p: &Palette, mode: Mode) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let (mut changed, mut settled) = (false, false);
        if mode.brings_out() {
            title(
                ui,
                p,
                tr("Style"),
                tr("What the mix should sound like: its tone, its dynamics, its console color"),
            );
            if let Some(c) = style_tiles(ui, p, self.flavor.character) {
                self.flavor.character = c;
                // A style comes with its space and its width, to be turned as one likes.
                (self.depth, self.ambience, self.wide) = c.place();
                changed = true;
                settled = true;
            }
            ui.add_space(4.0);
            let mut intensity = self.flavor.amount * 100.0;
            let slider = fader(
                ui,
                p,
                ("style-amount", tr("Intensity")),
                &mut intensity,
                style_color(self.flavor.character),
                true,
            );
            if slider.changed() {
                self.flavor.amount = intensity / 100.0;
                changed = true;
                settled |= !slider.dragged();
            }
            settled |= slider.drag_stopped();
            ui.add_space(14.0);
        }
        title(
            ui,
            p,
            tr("Processing"),
            tr("For every track at once: each one can then be adjusted in Tracks."),
        );
        let parts = usize::from(mode.cleans()) + 5 * usize::from(mode.brings_out());
        let gap = 8.0;
        let width = (ui.available_width() - gap * (parts as f32 - 1.0)) / parts as f32;
        let mut spaced = false;
        let (ambience, _) = self.space();
        let usual_ambience = self.flavor.character.place().1;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if mode.cleans() {
                let (c, s) = dose(
                    ui,
                    p,
                    ("clean", tr("Clean up"), CUT),
                    tr("Rumble, resonances, plosives, sibilance, bleed"),
                    (&mut self.clean.0, 0.5),
                    width,
                    &|v| tr(Strength(v).name()),
                );
                changed |= c;
                settled |= s;
            }
            if mode.brings_out() {
                let (c, s) = dose(
                    ui,
                    p,
                    ("bring", tr("Bring out"), p.accent),
                    tr("Each instrument's tone, an even level"),
                    (&mut self.bring.0, 0.5),
                    width,
                    &|v| tr(Strength(v).name()),
                );
                changed |= c;
                settled |= s;
                let (_, s) = dose(
                    ui,
                    p,
                    ("balance", tr("Balance"), BALANCE),
                    tr("The faders, toward a balanced mix"),
                    (&mut self.balance, 0.0),
                    width,
                    &balance_word,
                );
                spaced |= s;
                let (_, s) = dose(
                    ui,
                    p,
                    ("depth", tr("Space"), SPACE),
                    tr("How much reverb each instrument gets"),
                    (&mut self.depth, 0.3),
                    width,
                    &space_word,
                );
                spaced |= s;
                let (_, s) = dose(
                    ui,
                    p,
                    ("ambience", tr("Ambience"), AMBIENCE),
                    match ambience {
                        Ambience::Studio => tr("Dry and close, a small room"),
                        Ambience::Natural => tr("A room, a plate and a hall, by instrument"),
                        Ambience::Live => tr("A concert hall, an echo on the lead voice"),
                        Ambience::Space => tr("Vast and floating, an echo on the lead voice"),
                    },
                    (&mut self.ambience, usual_ambience),
                    width,
                    &ambience_word,
                );
                spaced |= s;
                let (_, s) = dose(
                    ui,
                    p,
                    ("wide", tr("Width"), WIDE),
                    tr("Pairs spread around the center"),
                    (&mut self.wide, 0.4),
                    width,
                    &wide_word,
                );
                spaced |= s;
            }
        });
        if self.room_possible && mode.brings_out() {
            ui.add_space(10.0);
            let response = ui
                .checkbox(&mut self.headroom, tr("Keep room on the master"))
                .on_hover_text(tr(
                    "With a Strada-Master, a maximizer or a limiter on the master: the mix is \
                     lowered at the master's input down to -6 dBFS and the effect raised as much, \
                     the loudness staying the same. Without one: the mix is only lowered when it \
                     would clip, to -1 dBFS.",
                ));
            if response.changed() {
                self.master_dirty = true;
            }
        }
        if changed {
            self.repropose(mode);
        }
        self.follow_knobs(ui, settled || spaced);
    }

    /// What is proposed for one track: who it is, its color and its place in the mix, then its
    /// spectrum and the steps of each part.
    pub(super) fn track(&mut self, ui: &mut Ui, p: &Palette, doc: &Document, mode: Mode, k: usize) {
        let several = self.rows.len() > 1;
        let strengths = (self.clean, self.bring, self.flavor);
        let planned = self
            .rows
            .get(k)
            .and_then(|row| self.plan(doc, mode).into_iter().find(|x| x.0 == row.track));
        let shift = self.rows.get(k).map_or(0.0, |row| self.staged(row).1);
        let group = self.rows.get(k).and_then(|row| {
            self.made_for
                .iter()
                .find(|g| g.1.contains(&row.track))
                .map(|g| self.arranged.name(g.0).to_owned())
        });
        let mut changed = false;
        let Some(row) = self.rows.get_mut(k) else {
            return;
        };
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        ui.horizontal(|ui| {
            let (bar, _) = ui.allocate_exact_size(vec2(4.0, 26.0), Sense::hover());
            ui.painter().rect_filled(bar, 2.0, row.color);
            ui.label(RichText::new(&row.name).font(theme::strong(18.0)));
            if row.bus.is_some() {
                ui.label(RichText::new(tr("Bus")).size(10.5).strong().color(p.weak));
            }
            if several && !matches!(row.state, State::Failed(_)) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if toggle(ui, p, &mut row.included)
                        .on_hover_text(tr("Off, this track is left as it is"))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(RichText::new(tr("Include this track")).color(p.weak));
                });
            }
        });
        match &mut row.state {
            State::Queued => waiting(ui, p, 0.0),
            State::Analysing(..) => waiting(ui, p, 1.0),
            State::Measuring(m) => waiting(ui, p, m.progress()),
            State::Failed(e) => {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.colored_label(theme::MUTE, e.as_str()));
            }
            State::Ready(r) => {
                let bus = row.bus.as_ref();
                egui::Frame::new()
                    .fill(field_fill(p))
                    .stroke(Stroke::new(1.0, line_edge(p)))
                    .corner_radius(radius(p))
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.columns(2, |c| {
                            changed |=
                                identity(&mut c[0], p, k, r, (bus, &row.hands), mode, strengths);
                            placement(
                                &mut c[1],
                                p,
                                (planned.as_ref(), shift),
                                group.as_deref(),
                                bus.is_some(),
                            );
                        });
                    });
                egui::ScrollArea::vertical()
                    .id_salt(("steps", k))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 12.0);
                        spectrum(ui, p, r);
                        ui.columns(if mode == Mode::Both { 2 } else { 1 }, |columns| {
                            let mut column = 0;
                            for (brings_out, title, tint) in [
                                (false, tr("Clean up"), CUT),
                                (true, tr("Bring out"), p.accent),
                            ] {
                                if brings_out && !mode.brings_out() || !brings_out && !mode.cleans()
                                {
                                    continue;
                                }
                                changed |=
                                    card(&mut columns[column], p, title, tint, r, brings_out);
                                column += 1;
                            }
                        });
                    });
            }
        }
        if changed {
            self.dirty = true;
        }
    }

    /// Where the song plays, over the outline of the tracks measured, with its markers.
    pub(super) fn playhead(&mut self, ui: &mut Ui, doc: &mut Document, width: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, PLAYHEAD), Sense::hover());
        // The tracks' loudness together, every fifth of a second.
        let mut power: Vec<f32> = Vec::new();
        for row in &self.rows {
            if let State::Ready(r) = &row.state
                && row.included
                && row.bus.is_none()
            {
                if power.len() < r.analysis.levels.len() {
                    power.resize(r.analysis.levels.len(), 0.0);
                }
                for (sum, db) in power.iter_mut().zip(&r.analysis.levels) {
                    *sum += 10f32.powf(db / 10.0);
                }
            }
        }
        let top = power.iter().copied().fold(1e-12, f32::max);
        let step = rules::RIDE_STEP * f64::from(doc.project().sample_rate.max(1));
        crate::song_bar::show(ui, rect, 22.0, doc, |_, heights, per_column| {
            for (k, h) in heights.iter_mut().enumerate() {
                if let Some(v) = power.get((k as f64 * per_column / step) as usize) {
                    *h = ((10.0 * (v / top).log10() + 40.0) / 40.0).clamp(0.0, 1.0);
                }
            }
        });
    }

    /// The bottom bar: listening (play, before and after, the level kept), then the outcome.
    pub(super) fn footer(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        playing: bool,
        width: f32,
        asked: &mut Asked,
    ) {
        let (rect, _) = ui.allocate_exact_size(vec2(width, 54.0), Sense::hover());
        paint_bottom_band(ui.painter(), p, rect);
        let ready = self
            .rows
            .iter()
            .filter(|r| r.group.is_none() && r.included && matches!(r.state, State::Ready(_)))
            .count();
        let mut bar = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(16.0, 0.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let ui = &mut bar;
        ui.spacing_mut().item_spacing.x = 0.0;
        let play = if playing { tr("Pause") } else { tr("Listen") };
        if chip(ui, "play", play, Face::Plain)
            .on_hover_text(tr("Plays the session: solo the track to hear it alone"))
            .clicked()
        {
            asked.play = true;
        }
        ui.add_space(12.0);
        for (k, (after, text)) in [(false, tr("Before")), (true, tr("After"))]
            .into_iter()
            .enumerate()
        {
            let face = if self.after == after {
                Face::Lit(theme::mix(p.surface, p.accent, 0.6))
            } else {
                Face::Plain
            };
            if chip_with(ui, ("ab", k), text, face, segment_corners(p, k, 2))
                .on_hover_text(tr(
                    "What is heard: the track as it was, or prepared as proposed here",
                ))
                .clicked()
                && self.after != after
            {
                self.after = after;
                self.dirty = true;
            }
        }
        if self.off_was.0.is_some() {
            ui.add_space(10.0);
            ui.label(
                RichText::new(tr("Off: Apply switches it back on"))
                    .small()
                    .weak(),
            );
        }
        if let (Tab::Tracks, View::Track(k)) = (self.tab, self.view)
            && let Some(row) = self.rows.get(k)
            && row.included
            && matches!(row.state, State::Ready(_))
        {
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("{:+.1} dB", row.level))
                    .font(FontId::monospace(11.0))
                    .color(p.accent),
            )
            .on_hover_text(tr("The gain that keeps the track as loud as it was"));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let text = if self.rows.len() > 1 {
                trf!("Apply to {count} tracks", count = ready)
            } else {
                tr("Apply").to_owned()
            };
            let face = if ready > 0 {
                Face::Lit(p.accent)
            } else {
                Face::Plain
            };
            if chip(ui, "apply", &text, face).clicked() && ready > 0 {
                asked.apply = true;
            }
            if chip(ui, "cancel", tr("Cancel"), Face::Plain).clicked() {
                asked.close = true;
            }
            // What applying does to the master's level, told before it is done.
            if let Some(db) = self.lowered() {
                let (text, ink) = if self.compensated {
                    (
                        trf!(
                            "Room: the master's input lowered by {db} dB, its processing raised as much",
                            db = format!("{db:.1}")
                        ),
                        p.weak,
                    )
                } else {
                    (
                        trf!(
                            "The mix would clip: it is lowered by {db} dB on the master",
                            db = format!("{db:.1}")
                        ),
                        theme::MUTE,
                    )
                };
                ui.label(RichText::new(text).size(11.5).color(ink));
            }
        });
    }
}

/// What the window's buttons asked for.
#[derive(Default)]
pub(super) struct Asked {
    pub(super) apply: bool,
    pub(super) close: bool,
    pub(super) play: bool,
}
