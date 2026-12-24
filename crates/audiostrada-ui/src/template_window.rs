//! The windows of the templates: choosing one to start a project from or to add tracks from,
//! and saving the project or the selected tracks as one.

use std::collections::HashMap;

use eframe::egui::{self, Align2, FontId, RichText, Sense, vec2};

use crate::dialog;
use crate::document::Document;
use crate::i18n::tr;
use crate::settings::WARN;
use crate::templates::{self, Entry, Kind};
use crate::theme;
use crate::trf;

#[derive(Clone)]
enum State {
    Choose {
        kind: Kind,
        entries: Vec<Entry>,
        /// "8 tracks, 2 buses", by key.
        summaries: HashMap<String, String>,
        chosen: Option<String>,
        /// Asked to delete the chosen one, not confirmed yet.
        deleting: bool,
    },
    Save {
        kind: Kind,
        name: String,
        existing: Vec<Entry>,
        focused: bool,
    },
}

fn id() -> egui::Id {
    egui::Id::unique("template-window")
}

pub(crate) fn choose(ctx: &egui::Context, kind: Kind) {
    let root = templates::root();
    let entries = templates::list(root.as_deref(), kind);
    let summaries = entries
        .iter()
        .filter_map(|e| {
            let text = templates::load(root.as_deref(), kind, &e.key)
                .map_or_else(|e| e, |p| templates::summary(kind, &p));
            (!e.builtin).then(|| (e.key.clone(), text))
        })
        .collect();
    let chosen = entries.first().map(|e| e.key.clone());
    set(
        ctx,
        State::Choose {
            kind,
            entries,
            summaries,
            chosen,
            deleting: false,
        },
    );
}

pub(crate) fn save(ctx: &egui::Context, kind: Kind, doc: &mut Document) {
    let project = doc.project();
    let name = match (kind, doc.selected_tracks()) {
        (Kind::Tracks, []) => {
            doc.notify(tr("Select the tracks to save first").into());
            return;
        }
        (Kind::Tracks, [first, ..]) => project.track(*first).map(|t| t.name.clone()),
        (Kind::Project, _) => doc.paths().map(|_| project.name.clone()),
    };
    let mut existing = templates::list(templates::root().as_deref(), kind);
    existing.retain(|e| !e.builtin);
    set(
        ctx,
        State::Save {
            kind,
            name: name.unwrap_or_default(),
            existing,
            focused: false,
        },
    );
}

fn set(ctx: &egui::Context, state: State) {
    ctx.data_mut(|d| d.insert_temp(id(), state));
}

/// Shows the window open, if any. Returns the template chosen to start a project or to add
/// tracks from. `default` is the one every new project starts from; `used`, a project open may
/// use the files of one.
pub(crate) fn show(
    ctx: &egui::Context,
    doc: &mut Document,
    default: &mut Option<String>,
    used: bool,
) -> Option<(Kind, String)> {
    let mut state = ctx.data(|d| d.get_temp::<State>(id()))?;
    let (keep, chosen) = match &mut state {
        State::Choose { .. } => choose_window(ctx, &mut state, default, used),
        State::Save { .. } => (save_window(ctx, &mut state, doc), None),
    };
    if keep {
        set(ctx, state);
    } else {
        ctx.data_mut(|d| d.remove::<State>(id()));
    }
    chosen
}

fn choose_window(
    ctx: &egui::Context,
    state: &mut State,
    default: &mut Option<String>,
    used: bool,
) -> (bool, Option<(Kind, String)>) {
    let State::Choose {
        kind,
        entries,
        summaries,
        chosen,
        deleting,
    } = state
    else {
        return (false, None);
    };
    let kind = *kind;
    let (title, detail, action) = match kind {
        Kind::Project => (
            tr("New project from a template"),
            tr("Tracks, effects and routing ready, nothing recorded"),
            tr("Create"),
        ),
        Kind::Tracks => (
            tr("Add tracks from a template"),
            tr("Below the selected track, with their effects, sends and routing"),
            tr("Add"),
        ),
    };
    let (mut open, mut close, mut take, mut delete) = (true, false, false, false);
    dialog::Dialog::new("templates", title)
        .detail(detail)
        .width(560.0)
        .modal()
        .show(ctx, &mut open, |ui, part| match part {
            dialog::Part::Body => {
                dialog::section(ui, tr("Templates"), |ui| {
                    dialog::well(ui, |ui| {
                        if entries.is_empty() {
                            ui.label(tr("No template yet: select tracks, then Track › Save the \
                                         selected tracks as a template."));
                            return;
                        }
                        egui::ScrollArea::vertical()
                            .max_height(340.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for entry in entries.iter() {
                                    let picked = chosen.as_ref() == Some(&entry.key);
                                    let about = summaries
                                        .get(&entry.key)
                                        .map_or(entry.detail, String::as_str);
                                    let row = row(ui, &entry.name, about, picked);
                                    if row.clicked() {
                                        *chosen = Some(entry.key.clone());
                                        *deleting = false;
                                    }
                                    take |= row.double_clicked();
                                }
                            });
                    });
                    match kind {
                        Kind::Project => {
                            let now = default.as_deref().unwrap_or(templates::EMPTY);
                            let mut on = chosen.as_deref() == Some(now);
                            let every = tr("Start every new project from it");
                            if ui.checkbox(&mut on, every).changed() {
                                *default = chosen.clone().filter(|c| on && c != templates::EMPTY);
                            }
                        }
                        Kind::Tracks => dialog::hint(
                            ui,
                            tr("The buses they use are those of the project with the same \
                                names. The missing ones are added."),
                        ),
                    }
                });
            }
            dialog::Part::Actions => {
                let of_user = entries
                    .iter()
                    .any(|e| !e.builtin && chosen.as_ref() == Some(&e.key));
                if of_user {
                    let text = if *deleting {
                        tr("Delete it for good")
                    } else {
                        tr("Delete")
                    };
                    if dialog::secondary(ui, text).clicked() {
                        delete = *deleting;
                        *deleting = true;
                    }
                }
                dialog::buttons(ui, |ui| {
                    take |= dialog::primary(ui, action, chosen.is_some()).clicked();
                    close = dialog::secondary(ui, tr("Cancel")).clicked();
                });
            }
        });
    if delete && let (Some(root), Some(key)) = (templates::root(), chosen.clone()) {
        let gone = templates::remove(&root, kind, &key, used).is_ok();
        // Templates of tracks may have the same key as one of projects.
        if gone && kind == Kind::Project && default.as_ref() == Some(&key) {
            *default = None;
        }
        *entries = templates::list(Some(&root), kind);
        *chosen = entries.first().map(|e| e.key.clone());
        *deleting = false;
    }
    let taken = chosen.clone().filter(|_| take).map(|key| (kind, key));
    (open && !close && taken.is_none(), taken)
}

/// A template in the list: its name and what it holds; lit when chosen.
fn row(ui: &mut egui::Ui, name: &str, about: &str, picked: bool) -> egui::Response {
    let p = theme::current(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if picked {
        painter.rect_filled(rect, 4.0, theme::mix(p.surface, p.accent, 0.35));
    } else if response.hovered() {
        painter.rect_filled(rect, 4.0, p.surface);
    }
    let left = rect.left() + 10.0;
    painter.text(
        egui::pos2(left, rect.top() + 12.0),
        Align2::LEFT_CENTER,
        name,
        theme::strong(13.0),
        p.text,
    );
    painter.text(
        egui::pos2(left, rect.top() + 28.0),
        Align2::LEFT_CENTER,
        about,
        FontId::proportional(11.5),
        if picked { p.text } else { p.weak },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Returns whether the window stays open.
fn save_window(ctx: &egui::Context, state: &mut State, doc: &mut Document) -> bool {
    let State::Save {
        kind,
        name,
        existing,
        focused,
    } = state
    else {
        return false;
    };
    let (title, hint) = match kind {
        Kind::Project => (
            tr("Save as a template"),
            tr(
                "Keeps the tracks, effects, routing, inputs, colors, tempo and settings of the \
                project, without its recordings, MIDI, automation or markers. Then: File › New \
                project from a template.",
            ),
        ),
        Kind::Tracks => (
            tr("Save the selected tracks as a template"),
            tr(
                "Keeps the effects, sends, routing, inputs and colors of the tracks, and the \
                buses they use, without their recordings, MIDI or automation. Then: Track › Add \
                › Add tracks from a template.",
            ),
        ),
    };
    let (mut open, mut save, mut cancel) = (true, false, false);
    dialog::Dialog::new("save-template", title)
        .width(480.0)
        .modal()
        .show(ctx, &mut open, |ui, part| {
            let named = !audiostrada_core::names::clean(name).is_empty();
            match part {
                dialog::Part::Body => dialog::section(ui, tr("Name"), |ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(tr("Template name"))
                            .margin(vec2(8.0, 6.0))
                            .desired_width(f32::INFINITY),
                    );
                    if !*focused {
                        field.request_focus();
                        *focused = true;
                    }
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    save |= field.lost_focus() && enter && named;
                    let clean = audiostrada_core::names::clean(name).to_lowercase();
                    if existing.iter().any(|e| e.name.to_lowercase() == clean) {
                        let text = tr("A template of this name exists: saving replaces it.");
                        ui.colored_label(WARN, RichText::new(text));
                    }
                    dialog::hint(ui, hint);
                }),
                dialog::Part::Actions => dialog::buttons(ui, |ui| {
                    save |= dialog::primary(ui, tr("Save"), named).clicked() && named;
                    cancel = dialog::secondary(ui, tr("Cancel")).clicked();
                }),
            }
        });
    if save && let Some(root) = templates::root() {
        let tracks = doc.selected_tracks().to_vec();
        let tracks = (*kind == Kind::Tracks).then_some(tracks.as_slice());
        match doc.save_template(&root, name, tracks) {
            Ok(name) => doc.notify(trf!("Template {name} saved", name = name)),
            Err(e) => doc.notify(trf!("Cannot save the template: {error}", error = e)),
        }
    }
    open && !save && !cancel
}
