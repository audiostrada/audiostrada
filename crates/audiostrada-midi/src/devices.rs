//! MIDI input devices (ALSA, CoreMIDI, WinMM through midir), feeding the live ring.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use audiostrada_core::tempo::TempoMap;
use midir::{MidiInput, MidiInputConnection};

use crate::follow::Follower;
use crate::live::LiveMidi;
use crate::sync::{FrameRate, Leader, Port, SyncFeed};

const CLIENT: &str = "AudioStrada";

/// The system can have MIDI ports. Linux needs the ALSA sequencer, missing from containers and
/// CI machines; without it, ALSA prints an error at every attempt.
fn available() -> bool {
    !cfg!(target_os = "linux") || std::path::Path::new("/dev/snd/seq").exists()
}

/// Names of the MIDI inputs present now.
pub fn input_names() -> Vec<String> {
    if !available() {
        return Vec::new();
    }
    let Ok(input) = MidiInput::new(CLIENT) else {
        return Vec::new();
    };
    input
        .ports()
        .iter()
        .filter_map(|p| input.port_name(p).ok())
        .filter(|n| !own_port(n))
        .collect()
}

/// Ports AudioStrada itself creates (ALSA lists them as "AudioStrada:..."), never offered as devices.
fn own_port(name: &str) -> bool {
    name.strip_prefix(CLIENT)
        .is_some_and(|rest| rest.starts_with(':'))
}

/// A port's name without the numbers ALSA ends it with, which change from one start to the next.
fn lasting(name: &str) -> &str {
    let numbers = |s: &str| {
        s.split_once(':').is_some_and(|(a, b)| {
            [a, b]
                .iter()
                .all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        })
    };
    match name.rsplit_once(' ') {
        Some((rest, end)) if cfg!(target_os = "linux") && numbers(end) => rest,
        _ => name,
    }
}

/// Whether a port named `now` is the one that was `saved`.
pub fn same_port(saved: &str, now: &str) -> bool {
    lasting(saved) == lasting(now)
}

/// Open input connections.
pub struct MidiInputs {
    connections: Vec<(String, MidiInputConnection<()>)>,
}

impl std::fmt::Debug for MidiInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.connections.iter().map(|c| &c.0))
            .finish()
    }
}

impl MidiInputs {
    /// Opens every input `wanted` accepts; messages are published with the engine position
    /// given by `position`. The input named in `leader` is opened in any case, its clock and
    /// timecode going to the follower. Returns the inputs and the errors met.
    pub fn open(
        wanted: impl Fn(&str) -> bool,
        live: &LiveMidi,
        position: impl Fn() -> u64 + Send + Sync + Clone + 'static,
        leader: Option<(&str, &Arc<Follower>)>,
    ) -> (Self, Vec<String>) {
        let mut connections = Vec::new();
        let mut errors = Vec::new();
        let count = if available() {
            MidiInput::new(CLIENT).map_or(0, |i| i.port_count())
        } else {
            0
        };
        for index in 0..count {
            let Ok(input) = MidiInput::new(CLIENT) else {
                continue;
            };
            let Some(port) = input.ports().into_iter().nth(index) else {
                continue;
            };
            let Ok(name) = input.port_name(&port) else {
                continue;
            };
            let notes = wanted(&name);
            let follower = leader
                .filter(|l| same_port(l.0, &name))
                .map(|l| Arc::clone(l.1));
            if own_port(&name) || !(notes || follower.is_some()) {
                continue;
            }
            let live = live.clone();
            let position = position.clone();
            let callback = move |_stamp: u64, message: &[u8], _: &mut ()| {
                if let Some(data) = channel_message(message) {
                    if notes {
                        live.push(data, position());
                    }
                } else if let Some(follower) = &follower {
                    follower.message(message, Instant::now());
                }
            };
            // midir panics when the system has no MIDI resources left (ALSA queues): an
            // error for this input rather than a crash.
            let connected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                input.connect(&port, "AudioStrada input", callback, ())
            }));
            match connected {
                Ok(Ok(connection)) => connections.push((name, connection)),
                Ok(Err(e)) => errors.push(format!("{name}: {e}")),
                Err(_) => errors.push(format!("{name}: the MIDI system has no room left")),
            }
        }
        (Self { connections }, errors)
    }

    pub fn names(&self) -> Vec<String> {
        self.connections.iter().map(|c| c.0.clone()).collect()
    }
}

/// Names of the MIDI outputs present now.
pub fn output_names() -> Vec<String> {
    if !available() {
        return Vec::new();
    }
    let Ok(output) = midir::MidiOutput::new(CLIENT) else {
        return Vec::new();
    };
    output
        .ports()
        .iter()
        .filter_map(|p| output.port_name(p).ok())
        .filter(|n| !own_port(n))
        .collect()
}

/// Rings to forward and the output port each one goes to.
pub type Routes = Vec<(String, crate::live::LiveReader)>;

#[derive(Default)]
struct Orders {
    routes: Routes,
    /// Ports that failed are tried again, those no longer used are closed.
    changed: bool,
    /// Every port is opened again: devices came or went.
    reopen: bool,
    led: Option<(Vec<Port>, FrameRate)>,
    feed: Option<SyncFeed>,
    tempo: Option<Arc<TempoMap>>,
}

/// Forwards MIDI from the engine to output ports, and keeps those chosen in time with it, on
/// its own thread, opening ports as needed.
pub struct MidiOutputs {
    orders: Arc<Mutex<Orders>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for MidiOutputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MidiOutputs").finish_non_exhaustive()
    }
}

/// The ports opened, and those that would not.
#[derive(Default)]
struct Opened {
    open: Vec<(String, midir::MidiOutputConnection)>,
    failed: Vec<String>,
}

impl Opened {
    fn send(&mut self, port: &str, message: &[u8]) {
        if !self.open.iter().any(|o| o.0 == port) && !self.failed.iter().any(|f| f == port) {
            match connect(port) {
                Some(c) => self.open.push((port.to_owned(), c)),
                None => self.failed.push(port.to_owned()),
            }
        }
        if let Some((_, c)) = self.open.iter_mut().find(|o| o.0 == port) {
            let _ = c.send(message);
        }
    }
}

fn forward(orders: &Mutex<Orders>, stop: &AtomicBool) {
    let mut ports = Opened::default();
    let mut leader = Leader::default();
    while !stop.load(Ordering::Relaxed) {
        let mut pending: Vec<(String, [u8; 3])> = Vec::new();
        if let Ok(mut orders) = orders.lock() {
            if let Some(feed) = orders.feed.take() {
                leader.set_feed(feed);
            }
            if let Some(tempo) = orders.tempo.take() {
                leader.set_tempo(tempo);
            }
            if std::mem::take(&mut orders.reopen) {
                ports = Opened::default();
            }
            if let Some((led, frames)) = orders.led.take() {
                leader.set_ports(&led, frames, &mut |port, m| ports.send(port, m));
            }
            if std::mem::take(&mut orders.changed) {
                ports.failed.clear();
                ports.open.retain(|o| {
                    orders.routes.iter().any(|r| r.0 == o.0) || leader.names().any(|n| n == o.0)
                });
            }
            for (port, reader) in &mut orders.routes {
                reader.drain(|data, _| pending.push((port.clone(), data)));
            }
        }
        leader.step(Instant::now(), &mut |port, m| ports.send(port, m));
        for (port, data) in pending {
            ports.send(&port, &data[..message_len(data[0])]);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    leader.finish(&mut |port, m| ports.send(port, m));
}

impl MidiOutputs {
    pub fn start() -> Self {
        let orders: Arc<Mutex<Orders>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (o, s) = (Arc::clone(&orders), Arc::clone(&stop));
        let thread = std::thread::Builder::new()
            .name("midi-out".into())
            .spawn(move || forward(&o, &s))
            .ok();
        Self {
            orders,
            stop,
            thread,
        }
    }

    fn order(&self, change: impl FnOnce(&mut Orders)) {
        if let Ok(mut orders) = self.orders.lock() {
            change(&mut orders);
        }
    }

    /// Replaces what is forwarded; ports that failed to open are retried.
    pub fn set_routes(&self, routes: Routes) {
        self.order(|o| {
            o.routes = routes;
            o.changed = true;
        });
    }

    /// The outputs kept in time with the song, and the rate of their timecode.
    pub fn lead(&self, ports: Vec<Port>, frames: FrameRate) {
        self.order(|o| {
            o.led = Some((ports, frames));
            o.changed = true;
        });
    }

    /// Where the song is, from the stream just started.
    pub fn set_feed(&self, feed: SyncFeed) {
        self.order(|o| o.feed = Some(feed));
    }

    pub fn set_tempo(&self, tempo: Arc<TempoMap>) {
        self.order(|o| o.tempo = Some(tempo));
    }

    /// Opens the ports again, devices having come or gone.
    pub fn reopen(&self) {
        self.order(|o| o.reopen = true);
    }
}

fn connect(port: &str) -> Option<midir::MidiOutputConnection> {
    if !available() {
        return None;
    }
    let output = midir::MidiOutput::new(CLIENT).ok()?;
    let named = |same: &dyn Fn(&str) -> bool| {
        let mut ports = output.ports().into_iter();
        ports.find(|p| output.port_name(p).is_ok_and(|n| same(&n)))
    };
    let found = named(&|n| n == port).or_else(|| named(&|n| same_port(port, n)))?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        output.connect(&found, "AudioStrada output")
    }))
    .ok()?
    .ok()
}

impl Drop for MidiOutputs {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A channel message from a device as three bytes; system messages are ignored.
fn channel_message(message: &[u8]) -> Option<[u8; 3]> {
    let &status = message.first()?;
    (0x80..0xF0).contains(&status).then(|| {
        [
            status,
            message.get(1).copied().unwrap_or(0),
            message.get(2).copied().unwrap_or(0),
        ]
    })
}

/// Bytes of a channel message: program change and channel pressure have one data byte.
fn message_len(status: u8) -> usize {
    match status & 0xF0 {
        0xC0 | 0xD0 => 2,
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_ports_are_hidden() {
        assert!(own_port("AudioStrada:AudioStrada input 128:0"));
        assert!(!own_port("AudioStrada"));
        assert!(!own_port("AudioStradas:in"));
        assert!(!own_port("Midi Through:Port-0"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_port_is_found_again_under_another_number() {
        assert!(same_port(
            "SSL 2+:SSL 2+ MIDI 1 16:0",
            "SSL 2+:SSL 2+ MIDI 1 24:0"
        ));
        assert!(!same_port(
            "SSL 2+:SSL 2+ MIDI 1 16:0",
            "SSL 2+:SSL 2+ MIDI 2 16:1"
        ));
        assert_eq!(lasting("Synth 12"), "Synth 12");
    }

    #[test]
    fn only_channel_messages_are_kept() {
        assert_eq!(channel_message(&[0x91, 60, 100]), Some([0x91, 60, 100]));
        assert_eq!(channel_message(&[0xC0, 5]), Some([0xC0, 5, 0]));
        assert_eq!(channel_message(&[0xF8]), None, "clock");
        assert_eq!(channel_message(&[0xF0, 1, 2, 0xF7]), None, "sysex");
        assert_eq!(channel_message(&[0x40, 1]), None, "running status data");
        assert_eq!(channel_message(&[]), None);
    }

    #[test]
    fn message_lengths() {
        assert_eq!(message_len(0x93), 3);
        assert_eq!(message_len(0xB0), 3);
        assert_eq!(message_len(0xC5), 2);
        assert_eq!(message_len(0xDF), 2);
        assert_eq!(message_len(0xE0), 3);
    }
}
