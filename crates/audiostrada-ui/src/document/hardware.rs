//! Hardware inserts: the interface lent to the renders that go through them, and the round
//! trip measured.

use std::thread::JoinHandle;

use audiostrada_core::{InsertId, Project, routing};
use audiostrada_dsp::hardware::{ID, Route, route};
use audiostrada_engine::hardware::{self, Bridge, Broken, RoundTrip};

use super::Document;
use crate::i18n::tr;
use crate::trf;

/// What the running audio stream offers; all zero without one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StreamShape {
    pub inputs: usize,
    pub outputs: usize,
    /// Length of its buffer, in milliseconds.
    pub buffer_ms: f32,
}

#[derive(Debug)]
struct Measure {
    channel: routing::Channel,
    insert: InsertId,
    rate: u32,
    handle: JoinHandle<Result<Option<RoundTrip>, Broken>>,
}

#[derive(Debug, Default)]
pub(super) struct Hardware {
    stream: StreamShape,
    measure: Option<Measure>,
    /// A render has the interface.
    lent: bool,
}

pub(super) fn broken_message() -> String {
    tr(
        "The hardware inserts lost the audio device: it stopped, or the computer could not keep \
        up in real time. Try again, with a larger buffer if needed.",
    )
    .into()
}

impl Document {
    pub fn set_stream(&mut self, shape: StreamShape) {
        self.hardware.stream = shape;
    }

    pub fn stream(&self) -> StreamShape {
        self.hardware.stream
    }

    /// The interface plays a render or a measurement: nothing else can play.
    pub fn hardware_busy(&self) -> bool {
        self.hardware.lent || self.hardware.measure.is_some()
    }

    fn lend(&mut self, routes: &[Route]) -> Result<Bridge, String> {
        let stream = self.hardware.stream;
        if stream.outputs == 0 {
            return Err(tr(
                "Hardware inserts need the audio device: none is running. Start it, or bypass them.",
            )
            .into());
        }
        if self.recording().is_some() {
            return Err(
                tr("Stop the recording first: hardware inserts need the audio device.").into(),
            );
        }
        if self.hardware_busy() {
            return Err(tr("wait for the current export to finish").into());
        }
        for r in routes {
            let wide = if r.mono { 1 } else { 2 };
            if r.output + wide > stream.outputs || r.input + wide > stream.inputs {
                return Err(tr(
                    "A hardware insert uses outputs or inputs the audio device does not have now. \
                     Enable more in Preferences › Audio.",
                )
                .into());
            }
        }
        self.player.engine_mut().open_bridge(routes)
    }

    /// The interface for a render of `project`, when hardware inserts are heard in it.
    pub(super) fn bridge_for(&mut self, project: &Project) -> Result<Option<Bridge>, String> {
        let routes = hardware::routes(project);
        if routes.is_empty() {
            return Ok(None);
        }
        let bridge = self.lend(&routes)?;
        self.hardware.lent = true;
        Ok(Some(bridge))
    }

    /// Takes the interface back from a render.
    pub(super) fn end_bridge(&mut self) {
        if std::mem::take(&mut self.hardware.lent) {
            self.player.engine_mut().close_bridge();
        }
    }

    pub fn measuring_hardware(&self, insert: InsertId) -> bool {
        self.hardware
            .measure
            .as_ref()
            .is_some_and(|m| m.insert == insert)
    }

    /// Sends a short noise to the gear of a hardware insert to find its round trip.
    pub fn measure_hardware(
        &mut self,
        channel: routing::Channel,
        insert: InsertId,
    ) -> Result<(), String> {
        let values = routing::find_insert(self.project(), channel, insert)
            .filter(|i| i.effect == ID)
            .zip(audiostrada_dsp::info(ID))
            .map(|(i, info)| {
                info.params
                    .iter()
                    .map(|p| i.params.get(p.id).copied().unwrap_or(p.default))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let route = route(&values).ok_or(tr("Choose an output and an input first."))?;
        let bridge = self.lend(&[route])?;
        let rate = self.player.engine().sample_rate();
        let handle = std::thread::spawn(move || hardware::measure(bridge, rate));
        self.hardware.measure = Some(Measure {
            channel,
            insert,
            rate,
            handle,
        });
        Ok(())
    }

    pub(super) fn poll_hardware(&mut self) {
        let Some(m) = self.hardware.measure.take_if(|m| m.handle.is_finished()) else {
            return;
        };
        self.player.engine_mut().close_bridge();
        let message = match m.handle.join() {
            Ok(Ok(Some(found))) => {
                let ms = found.samples as f32 * 1000.0 / m.rate.max(1) as f32;
                let buffer = self.hardware.stream.buffer_ms;
                self.history.edit(tr("Measure the round trip"), |p| {
                    routing::set_insert_param(p, m.channel, m.insert, "delay", ms);
                    routing::set_insert_param(p, m.channel, m.insert, "buffer", buffer);
                });
                trf!(
                    "Round trip measured: {ms} ms ({samples} samples)",
                    ms = format!("{ms:.2}"),
                    samples = found.samples
                )
            }
            Ok(Ok(None)) => tr(
                "Nothing came back from the gear: check the cables, the levels, and the output and \
                 input chosen.",
            )
            .into(),
            Ok(Err(Broken)) => broken_message(),
            Err(_) => tr("The analysis failed").into(),
        };
        self.notify(message);
    }
}
