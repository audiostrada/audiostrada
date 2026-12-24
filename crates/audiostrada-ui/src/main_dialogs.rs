//! The dialogs and assistants shown over the main window.

use super::*;

impl AudioStradaApp {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        if let Ok(mut doc) = self.doc.try_borrow_mut() {
            mixer::save_chain_dialog(ctx, &mut doc);
            add_tracks::dialog(ctx, &mut doc);
        }
        self.template_window(ctx);
        if let Some(pending) = self.pending.clone() {
            let title = self.doc.borrow().title();
            let mut choice = None;
            let mut open = true;
            let project = title.trim_end_matches(" *").to_owned();
            dialog::Dialog::new("unsaved", tr("Unsaved changes"))
                .detail(project.clone())
                .width(460.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        ui.label(trf!(
                            "Save the changes to \"{project}\" first?",
                            project = project.as_str()
                        ));
                        dialog::hint(
                            ui,
                            tr("Without saving, the changes made since the last save are lost."),
                        );
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Don't save")).clicked() {
                            choice = Some(1);
                        }
                        dialog::buttons(ui, |ui| {
                            if dialog::primary(ui, tr("Save"), true).clicked() {
                                choice = Some(0);
                            }
                            if dialog::secondary(ui, tr("Cancel")).clicked() {
                                choice = Some(2);
                            }
                        });
                    }
                });
            if !open {
                choice = choice.or(Some(2));
            }
            match choice {
                Some(0) => {
                    self.pending = None;
                    self.save_then(ctx, AfterSave::Perform(pending));
                }
                Some(1) => {
                    self.pending = None;
                    self.perform(ctx, pending);
                }
                Some(_) => {
                    self.pending = None;
                    self.tabs_noted = false;
                }
                None => {}
            }
        }

        if let Some(offer) = self.recovery.clone() {
            let mut choice = None;
            let mut open = true;
            let what = offer.project.as_ref().map_or_else(
                || tr("an untitled project").to_owned(),
                |p| {
                    format!(
                        "\"{}\"",
                        p.file_stem().unwrap_or_default().to_string_lossy()
                    )
                },
            );
            let saved = std::fs::metadata(&offer.autosave)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map(|d| match d.as_secs() {
                    s if s < 60 => trf!("{n} s ago", n = s),
                    s if s < 3600 => trf!("{n} min ago", n = s / 60),
                    s if s < 86_400 => trf!("{n} h ago", n = s / 3600),
                    s => trf!("{n} days ago", n = s / 86_400),
                });
            dialog::Dialog::new("recovery", tr("Recover unsaved work?"))
                .detail(tr("Changes kept by the autosave"))
                .width(500.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        ui.label(trf!(
                            "AudioStrada has an autosave of {what} with changes that were never \
                             saved, probably because it closed unexpectedly.",
                            what = what.as_str()
                        ));
                        if let Some(saved) = &saved {
                            dialog::field(ui, tr("Autosaved"), |ui| ui.label(saved.as_str()));
                        }
                        dialog::hint(
                            ui,
                            tr(
                                "Discard deletes the autosave. Closing this window keeps it, to \
                                decide the next time the project opens.",
                            ),
                        );
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Discard")).clicked() {
                            choice = Some(false);
                        }
                        dialog::buttons(ui, |ui| {
                            if dialog::primary(ui, tr("Recover"), true).clicked() {
                                choice = Some(true);
                            }
                        });
                    }
                });
            let untitled = offer.project.is_none();
            if !open && choice.is_none() {
                self.recovery = None;
                if untitled {
                    self.start_from_default();
                }
            }
            if let Some(recover) = choice {
                self.recovery = None;
                if recover {
                    match Document::recover(
                        &offer.autosave,
                        offer.project.as_deref(),
                        self.dirs.clone(),
                    ) {
                        Ok(doc) => self.show(doc, self.recovery_tab),
                        Err(e) => self.error = Some(trf!("Cannot recover: {error}", error = e)),
                    }
                } else {
                    autosave::discard(&offer.autosave);
                    if let Some(file) = offer.project {
                        self.perform(ctx, Pending::Open(file, self.recovery_tab));
                    } else {
                        self.start_from_default();
                    }
                }
            }
        }

        if self.about {
            let mut open = true;
            let mut close = false;
            let version = env!("CARGO_PKG_VERSION");
            dialog::Dialog::new("about", "AudioStrada")
                .detail(tr("A free digital audio workstation, written in Rust."))
                .width(600.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        dialog::section(ui, tr("This copy"), |ui| {
                            dialog::field(ui, tr("Version"), |ui| ui.label(version));
                            dialog::field(ui, tr("License"), |ui| {
                                ui.label(tr("GNU General Public License, version 3"))
                            });
                            dialog::field(ui, tr("Build"), |ui| match &self.license {
                                audiostrada_license::Status::Unofficial => {
                                    ui.label(tr("Unofficial build, compiled from source"));
                                }
                                audiostrada_license::Status::Evaluation => {
                                    ui.colored_label(theme::RECORD, tr("Evaluation"));
                                }
                                audiostrada_license::Status::Licensed(license)
                                | audiostrada_license::Status::Lapsed(license) => {
                                    ui.label(trf!(
                                        "{plan} of {name}",
                                        plan = license_window::plan_name(license.plan),
                                        name = license.name
                                    ));
                                }
                            });
                        });
                        dialog::section(ui, tr("Credits"), |ui| {
                            dialog::well(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 3.0;
                                for (k, (title, lines)) in CREDITS.iter().enumerate() {
                                    if k > 0 {
                                        ui.add_space(6.0);
                                    }
                                    ui.label(egui::RichText::new(tr(title)).strong());
                                    for line in *lines {
                                        ui.weak(*line);
                                    }
                                }
                            });
                        });
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Source code")).clicked() {
                            let link = audiostrada_license::link("source");
                            ctx.open_url(egui::OpenUrl::new_tab(link));
                        }
                        if dialog::secondary(ui, tr("Copy the version"))
                            .on_hover_text(tr("For a bug report: the version and the system"))
                            .clicked()
                        {
                            ctx.copy_text(format!(
                                "AudioStrada {version} ({} {})",
                                std::env::consts::OS,
                                std::env::consts::ARCH
                            ));
                        }
                        dialog::buttons(ui, |ui| {
                            close = dialog::primary(ui, tr("Close"), true).clicked();
                        });
                    }
                });
            if close || !open {
                self.about = false;
            }
        }

        if let Some(error) = self.error.clone() {
            let mut open = true;
            let mut close = false;
            dialog::Dialog::new("error", tr("Error"))
                .detail(tr("AudioStrada could not do what was asked"))
                .color(theme::RECORD)
                .width(500.0)
                .modal()
                .show(ctx, &mut open, |ui, part| match part {
                    dialog::Part::Body => {
                        ui.label(&error);
                    }
                    dialog::Part::Actions => {
                        if dialog::secondary(ui, tr("Copy the message")).clicked() {
                            ctx.copy_text(error.clone());
                        }
                        dialog::buttons(ui, |ui| {
                            close = dialog::primary(ui, tr("OK"), true).clicked();
                        });
                    }
                });
            if close || !open {
                self.error = None;
            }
        }
    }
}

/// Whose sounds AudioStrada ships, shown in About.
const CREDITS: [(&str, &[&str]); 2] = [
    (
        "Strada-Trigger drum samples",
        &[
            "Karoryfer Samples: Unruly, Big Rusty and Swirly Drums (CC0 1.0)",
            "SM Drums: Scott McLean, Tod Stillwell, Suleiman Ali",
            "DrumGizmo team: MuldjordKit and DRSKit (CC BY 4.0)",
        ],
    ),
    (
        "Strada-Amp captures and cabinets",
        &[
            "Neural Amp Modeler community captures (GPL v3): Tim R, Phillipe P, George B, \
             Sascha S, Roman A",
            "Guitarix cabinet impulse responses (GPL v2 or later)",
        ],
    ),
];
