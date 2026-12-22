//! Effect chains in the mixer: adding one to a channel, saving a channel's under a name.

use super::*;

/// Adds the inserts of `chain` at the end of a channel's list; returns their ids.
pub(super) fn apply_chain(
    doc: &mut Document,
    (channel, monitor): (Channel, bool),
    chain: &crate::chains::Chain,
) -> Vec<InsertId> {
    let mut added = Vec::new();
    doc.history_mut()
        .edit(&trf!("Add chain {name}", name = chain.name), |p| {
            for insert in &chain.inserts {
                let mut insert = insert.clone();
                insert.monitor = monitor;
                added.extend(routing::add_insert_copy(p, channel, &insert));
            }
        });
    if added.is_empty() {
        doc.notify(tr("This track cannot hold effects").into());
    }
    added
}

/// "Save as a chain" submenu: names the effects of a channel's list and saves them, with
/// their files as absolute paths.
pub(crate) fn save_chain_menu(
    ui: &mut Ui,
    doc: &mut Document,
    (channel, monitor): (Channel, bool),
    suggested: &str,
) {
    let inserts: Vec<audiostrada_core::Insert> = routing::inserts(doc.project(), channel)
        .iter()
        .filter(|i| i.monitor == monitor)
        .cloned()
        .map(|mut i| {
            i.for_each_mut(&mut |i| {
                for file in i.files.values_mut() {
                    *file = doc.resolve(file);
                }
            });
            i
        })
        .collect();
    let button = ui.add_enabled(
        !inserts.is_empty(),
        egui::Button::new(tr("Save effects as a chain…")),
    );
    if button.clicked() {
        let dialog = ChainDialog {
            viewport: ui.ctx().viewport_id(),
            name: suggested.to_owned(),
            inserts,
            focused: false,
        };
        ui.ctx()
            .data_mut(|d| d.insert_temp(chain_dialog_id(), dialog));
        ui.close();
    }
}

/// The "Save as a chain" dialog, while open.
#[derive(Clone)]
pub(super) struct ChainDialog {
    /// The window it shows in: the one whose menu opened it.
    pub(super) viewport: egui::ViewportId,
    pub(super) name: String,
    pub(super) inserts: Vec<audiostrada_core::Insert>,
    pub(super) focused: bool,
}

pub(super) fn chain_dialog_id() -> egui::Id {
    egui::Id::unique("save-chain-dialog")
}

/// Shows the "Save as a chain" dialog when it was opened from the window being drawn.
pub(crate) fn save_chain_dialog(ctx: &egui::Context, doc: &mut Document) {
    let id = chain_dialog_id();
    let Some(mut dialog) = ctx.data(|d| d.get_temp::<ChainDialog>(id)) else {
        return;
    };
    if dialog.viewport != ctx.viewport_id() {
        return;
    }
    // The user's chains, read once, to tell when a name replaces one.
    let existing_id = id.with("existing");
    let existing = ctx
        .data(|d| d.get_temp::<Vec<String>>(existing_id))
        .unwrap_or_else(|| {
            let names: Vec<String> = crate::chains::list(crate::chains::root().as_deref())
                .into_iter()
                .map(|c| c.name.to_lowercase())
                .collect();
            ctx.data_mut(|d| d.insert_temp(existing_id, names.clone()));
            names
        });
    let names: Vec<String> = dialog
        .inserts
        .iter()
        .map(|i| effect_name(doc, &i.effect))
        .collect();
    let (mut open, mut save, mut cancel) = (true, false, false);
    dialog::Dialog::new("save-chain", tr("Save effects as a chain"))
        .detail(tr(
            "To add the same effects, with their settings, to any track",
        ))
        .width(460.0)
        .modal()
        .show(ctx, &mut open, |ui, part| {
            let named = !dialog.name.trim().is_empty();
            match part {
                dialog::Part::Body => {
                    dialog::section(ui, tr("Name"), |ui| {
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut dialog.name)
                                .hint_text(tr("Chain name"))
                                .margin(vec2(8.0, 6.0))
                                .desired_width(f32::INFINITY),
                        );
                        if !dialog.focused {
                            field.request_focus();
                            dialog.focused = true;
                        }
                        save |= field.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            && named;
                        let lower = dialog.name.trim().to_lowercase();
                        if named && existing.contains(&lower) {
                            ui.colored_label(
                                WARN,
                                tr("A chain of this name exists: saving replaces it."),
                            );
                        }
                    });
                    dialog::section(ui, &trf!("{count} effect(s)", count = names.len()), |ui| {
                        dialog::well(ui, |ui| {
                            for (k, name) in names.iter().enumerate() {
                                ui.label(format!("{}. {name}", k + 1));
                            }
                        });
                        dialog::hint(ui, tr("Then add it to any track from + insert › Chains."));
                    });
                }
                dialog::Part::Actions => {
                    dialog::buttons(ui, |ui| {
                        save |= dialog::primary(ui, tr("Save"), named).clicked() && named;
                        cancel = dialog::secondary(ui, tr("Cancel")).clicked();
                    });
                }
            }
        });
    if save {
        let result = crate::chains::root()
            .ok_or_else(|| tr("no configuration folder").to_owned())
            .and_then(|root| crate::chains::save(&root, &dialog.name, &dialog.inserts));
        match result {
            Ok(()) => doc.notify(trf!("Chain \"{name}\" saved", name = dialog.name.trim())),
            Err(e) => doc.notify(trf!("Cannot save the chain: {e}", e = e)),
        }
    }
    if save || cancel || !open {
        ctx.data_mut(|d| {
            d.remove::<ChainDialog>(id);
            d.remove::<Vec<String>>(existing_id);
        });
    } else {
        ctx.data_mut(|d| d.insert_temp(id, dialog));
    }
}
