//! Editor of the hardware insert: where it is plugged, its levels, and its round trip.

use audiostrada_core::routing::Channel;
use audiostrada_dsp::hardware::FIRST_OUTPUT;
use audiostrada_editors::controls::section_frame;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Ui, vec2};

use crate::effect_editors::{EditorParams, Params, pill_switch, wide_knob};
use crate::i18n::tr;
use crate::mixer::input_label;
use crate::{theme, trf};

fn output_label(first: usize, stereo: bool) -> String {
    if stereo {
        trf!(
            "Out {first}-{second}",
            first = first + 1,
            second = first + 2
        )
    } else {
        trf!("Out {output}", output = first + 1)
    }
}

/// The channels to choose from: all of them in mono, by pairs in stereo, and the current one
/// even when the device has fewer now.
fn choices(from: usize, count: usize, stereo: bool, current: Option<usize>) -> Vec<usize> {
    let mut list: Vec<usize> = if stereo {
        (from..count.saturating_sub(1)).step_by(2).collect()
    } else {
        (from..count).collect()
    };
    if let Some(c) = current.filter(|c| !list.contains(c)) {
        list.push(c);
    }
    list
}

/// The name of a row, the rows' controls lined up after it.
fn row_name(ui: &mut Ui, name: &str, width: f32) {
    let weak = theme::current(ui).weak;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
    ui.painter().text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(12.0),
        weak,
    );
}

fn channel_box(
    ui: &mut Ui,
    params: &mut Params,
    (id, title): (&str, &str),
    list: &[usize],
    label: impl Fn(usize) -> String,
) {
    let value = params.get(id);
    let current = (value >= 0.5).then(|| value.round() as usize - 1);
    let mut chosen = None;
    ui.horizontal(|ui| {
        row_name(ui, title, 82.0);
        let response = egui::ComboBox::from_id_salt(("hardware", id, params.insert.0))
            .width(120.0)
            .selected_text(current.map_or_else(|| tr("None").to_owned(), &label))
            .show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), tr("None")).clicked() {
                    chosen = Some(0.0);
                }
                for &c in list {
                    if ui.selectable_label(current == Some(c), label(c)).clicked() {
                        chosen = Some((c + 1) as f32);
                    }
                }
            })
            .response;
        params.set(id, chosen, &response);
        if chosen.is_some() {
            params.end_gesture();
        }
    });
}

fn level(ui: &mut Ui, title: &str, db: f32, tint: Color32) {
    let p = theme::current(ui);
    ui.horizontal(|ui| {
        row_name(ui, title, 60.0);
        let (rect, _) = ui.allocate_exact_size(vec2(170.0, 8.0), Sense::hover());
        ui.painter().rect_filled(rect, 3.0, p.surface);
        let mut lit = rect;
        lit.set_width(rect.width() * ((db + 60.0) / 60.0).clamp(0.0, 1.0));
        let color = if db > -0.1 { theme::RECORD } else { tint };
        ui.painter().rect_filled(lit, 3.0, color);
    });
}

pub fn show(ui: &mut Ui, params: &mut Params, meters: &[f32]) {
    let p = theme::current(ui);
    let stream = params.doc.stream();
    let stereo = params.get("mono") < 0.5;
    let channel = |v: f32| (v >= 0.5).then(|| v.round() as usize - 1);
    let output = channel(params.get("output"));
    let input = channel(params.get("input"));
    let wide = if stereo { 2 } else { 1 };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        section_frame(ui, tr("Connections"), p.weak, 118.0, |ui| {
            let list = choices(FIRST_OUTPUT, stream.outputs, stereo, output);
            channel_box(ui, params, ("output", tr("Send to")), &list, |c| {
                output_label(c, stereo)
            });
            let list = choices(0, stream.inputs, stereo, input);
            channel_box(ui, params, ("input", tr("Return from")), &list, |c| {
                input_label(c as u16, stereo)
            });
            ui.add_space(4.0);
            params.toggle(ui, "mono", |ui, on| {
                let response = pill_switch(ui, *on, tr("Mono"));
                if response.clicked() {
                    *on = !*on;
                }
                response
            });
        });
        section_frame(ui, tr("Levels"), p.weak, 118.0, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                wide_knob(ui, params, "send", tr("Send"), 44.0, p.accent);
                wide_knob(ui, params, "return", tr("Return"), 44.0, p.accent);
                wide_knob(ui, params, "mix", tr("Mix"), 44.0, p.accent);
            });
            ui.add_space(4.0);
            let at = |i: usize| meters.get(i).copied().unwrap_or(-100.0);
            level(ui, tr("Sent"), at(0), p.accent);
            level(ui, tr("Returned"), at(1), p.accent);
        });
        section_frame(ui, tr("Round trip"), p.weak, 118.0, |ui| {
            wide_knob(ui, params, "delay", tr("Time"), 44.0, p.accent);
            ui.add_space(4.0);
            let measuring = params.doc.measuring_hardware(params.insert);
            let text = if measuring {
                tr("Measuring…")
            } else {
                tr("Measure")
            };
            let ready = output.is_some() && input.is_some() && !params.doc.hardware_busy();
            let button = ui
                .add_enabled(ready, egui::Button::new(text))
                .on_hover_text(tr(
                    "Sends a short noise to the gear and times its return. Playback stops meanwhile.",
                ));
            if button.clicked()
                && let Err(error) = params.doc.measure_hardware(params.channel, params.insert)
            {
                params.doc.notify(error);
            }
            if measuring {
                ui.ctx().request_repaint();
            }
        });
    });
    ui.add_space(6.0);
    let measured = params.get("buffer");
    let short = |first: Option<usize>, count: usize| first.is_some_and(|f| f + wide > count);
    let (note, warn) = if stream.outputs == 0 {
        (tr("No audio device is running."), true)
    } else if stream.outputs <= FIRST_OUTPUT || stream.inputs == 0 {
        (
            tr(
                "Outputs 1-2 play the mix: set more outputs, and the inputs to return from, in \
                 Preferences › Audio.",
            ),
            true,
        )
    } else if short(output, stream.outputs) || short(input, stream.inputs) {
        (
            tr("The audio device does not have these outputs or inputs now."),
            true,
        )
    } else if output.is_none() || input.is_none() {
        (
            tr("Choose where the gear is plugged; until then the sound goes through unchanged."),
            false,
        )
    } else if matches!(params.channel, Channel::Clip(_)) {
        (
            tr("External gear works on a track, a bus or the master, not on a clip."),
            true,
        )
    } else if params.doc.hardware_left_out(params.insert) {
        (
            tr(
                "Another insert already uses these outputs or inputs: the sound goes through \
                 unchanged. Freeze or bypass the other one.",
            ),
            true,
        )
    } else if measured > 0.0 && (measured - stream.buffer_ms).abs() > 0.05 {
        (
            tr(
                "The audio buffer or rate changed since the round trip was measured: measure again.",
            ),
            true,
        )
    } else if params.get("delay") == 0.0 {
        (
            tr("Measure the round trip to keep this track in time with the others."),
            true,
        )
    } else {
        (
            tr(
                "Exports and freezing go through the gear in real time. Freeze the track to keep \
                 its sound without it.",
            ),
            false,
        )
    };
    let color = if warn { theme::SOLO } else { p.weak };
    ui.label(RichText::new(note).size(12.0).color(color));
}
