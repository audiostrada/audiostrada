//! MIDI devices (ALSA, CoreMIDI, WinMM through midir): inputs feeding the live ring, outputs, and
//! control surfaces.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use std::sync::atomic::{AtomicBool, Ordering};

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

/// The port among `names` that was `saved`: by its whole name first, since two devices of a
/// kind differ only by their numbers.
pub fn find_port<'a>(saved: &str, names: &'a [String]) -> Option<&'a str> {
    let whole = names.iter().find(|n| *n == saved);
    whole
        .or_else(|| names.iter().find(|n| lasting(n) == lasting(saved)))
        .map(String::as_str)
}

/// Open input connections.
pub struct MidiInputs {
    connections: Vec<Input>,
}

struct Input {
    name: String,
    /// Its notes are played; the follower its clock goes to.
    notes: bool,
    follower: Option<Arc<Follower>>,
    _connection: MidiInputConnection<()>,
}

impl Input {
    fn serves(&self, name: &str, notes: bool, follower: Option<&Arc<Follower>>) -> bool {
        self.name == name
            && self.notes == notes
            && self.follower.as_ref().map(Arc::as_ptr) == follower.map(Arc::as_ptr)
    }
}

impl std::fmt::Debug for MidiInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.connections.iter().map(|c| &c.name))
            .finish()
    }
}

impl MidiInputs {
    /// Opens every input `wanted` accepts; messages are published with the engine position
    /// given by `position`. The input named in `leader` is opened in any case, its clock and
    /// timecode going to the follower. The inputs of `kept`, feeding the same engine, go on
    /// without a gap where nothing changed. Returns the inputs and the errors met.
    pub fn open(
        kept: Option<Self>,
        wanted: impl Fn(&str) -> bool,
        live: &LiveMidi,
        position: impl Fn() -> u64 + Send + Sync + Clone + 'static,
        leader: Option<(&str, &Arc<Follower>)>,
    ) -> (Self, Vec<String>) {
        let mut old = kept.map(|k| k.connections).unwrap_or_default();
        let mut connections = Vec::new();
        let mut errors = Vec::new();
        let names = input_names();
        let led = leader.and_then(|l| Some((find_port(l.0, &names)?, l.1)));
        // Gone or changed: closed first, for a port to be opened again.
        old.retain(|c| {
            let follower = led.filter(|l| l.0 == c.name).map(|l| l.1);
            names.contains(&c.name) && c.serves(&c.name, wanted(&c.name), follower)
        });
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
            let follower = led.filter(|l| l.0 == name).map(|l| Arc::clone(l.1));
            if own_port(&name) || !(notes || follower.is_some()) {
                continue;
            }
            if let Some(i) = old
                .iter()
                .position(|c| c.serves(&name, notes, follower.as_ref()))
            {
                connections.push(old.swap_remove(i));
                continue;
            }
            let live = live.clone();
            let position = position.clone();
            let heard = follower.clone();
            let callback = move |_stamp: u64, message: &[u8], _: &mut ()| {
                if let Some(data) = channel_message(message) {
                    if notes {
                        live.push(data, position());
                    }
                } else if let Some(follower) = &heard {
                    follower.message(message, Instant::now());
                }
            };
            match listen(input, &port, callback) {
                Ok(connection) => connections.push(Input {
                    name,
                    notes,
                    follower,
                    _connection: connection,
                }),
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }
        (Self { connections }, errors)
    }

    pub fn names(&self) -> Vec<String> {
        self.connections.iter().map(|c| c.name.clone()).collect()
    }
}

/// Connects to an input. midir panics when the system has no MIDI resources left (ALSA
/// queues): an error rather than a crash.
fn listen(
    input: MidiInput,
    port: &midir::MidiInputPort,
    callback: impl FnMut(u64, &[u8], &mut ()) + Send + 'static,
) -> Result<MidiInputConnection<()>, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        input.connect(port, "AudioStrada input", callback, ())
    }))
    .map_err(|_| "the MIDI system has no room left".to_owned())?
    .map_err(|e| e.to_string())
}

/// Messages kept to tell what a control surface and AudioStrada said to each other.
const LOG: usize = 4000;

type ControlLog = Arc<Mutex<VecDeque<(Instant, bool, Vec<u8>)>>>;

fn note(log: &ControlLog, sent: bool, message: &[u8]) {
    let Ok(mut log) = log.lock() else {
        return;
    };
    if log.len() == LOG {
        log.pop_front();
    }
    log.push_back((Instant::now(), sent, message.to_vec()));
}

/// A control surface: every message both ways, system exclusive ones included.
pub struct ControlPort {
    input: Option<MidiInputConnection<()>>,
    received: Receiver<Vec<u8>>,
    /// Sending may wait for the device: a thread does it.
    sender: Option<Sender<Vec<u8>>>,
    thread: Option<std::thread::JoinHandle<()>>,
    log: ControlLog,
    opened: Instant,
}

impl std::fmt::Debug for ControlPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlPort").finish_non_exhaustive()
    }
}

impl ControlPort {
    /// Opens a surface by the names of its two ports; `wake` is called, on another thread, when
    /// a message arrives.
    pub fn open(
        input: &str,
        output: &str,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let (_, mut out) = connect(output).ok_or_else(|| format!("{output}: cannot be opened"))?;
        let client = MidiInput::new(CLIENT).map_err(|e| e.to_string())?;
        let port = client
            .ports()
            .into_iter()
            .find(|p| client.port_name(p).ok().as_deref() == Some(input))
            .ok_or_else(|| format!("{input}: not found"))?;
        let log = ControlLog::default();
        let (arrived, received) = channel();
        let heard = Arc::clone(&log);
        let input = listen(client, &port, move |_, message, _| {
            note(&heard, false, message);
            if arrived.send(message.to_vec()).is_ok() {
                wake();
            }
        })
        .map_err(|e| format!("{input}: {e}"))?;
        let (sender, to_send) = channel::<Vec<u8>>();
        let said = Arc::clone(&log);
        let thread = std::thread::Builder::new()
            .name("midi-control".into())
            .spawn(move || {
                for message in to_send {
                    if out.send(&message).is_ok() {
                        note(&said, true, &message);
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            input: Some(input),
            received,
            sender: Some(sender),
            thread: Some(thread),
            log,
            opened: Instant::now(),
        })
    }

    /// The next message received, if any.
    pub fn receive(&self) -> Option<Vec<u8>> {
        self.received.try_recv().ok()
    }

    pub fn send(&self, message: Vec<u8>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(message);
        }
    }

    /// The last messages both ways, one per line: seconds, direction, bytes.
    pub fn log(&self) -> String {
        use std::fmt::Write as _;
        let mut text = String::new();
        for (at, sent, message) in self.log.lock().iter().flat_map(|l| l.iter()) {
            let at = at.duration_since(self.opened).as_secs_f64();
            let _ = write!(text, "{at:10.3} {}", if *sent { "->" } else { "<-" });
            for byte in message {
                let _ = write!(text, " {byte:02X}");
            }
            text.push('\n');
        }
        text
    }
}

impl Drop for ControlPort {
    fn drop(&mut self) {
        self.input = None;
        // The thread sends what is left, then ends.
        self.sender = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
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
    /// Devices came or went: the names there are now.
    present: Option<Vec<String>>,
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
    /// The name asked for, the port's own, and the connection.
    open: Vec<(String, String, midir::MidiOutputConnection)>,
    failed: Vec<String>,
}

impl Opened {
    fn send(&mut self, port: &str, message: &[u8]) {
        if !self.open.iter().any(|o| o.0 == port) && !self.failed.iter().any(|f| f == port) {
            match connect(port) {
                Some((name, c)) => self.open.push((port.to_owned(), name, c)),
                None => self.failed.push(port.to_owned()),
            }
        }
        if let Some((_, _, c)) = self.open.iter_mut().find(|o| o.0 == port) {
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
            if let Some(present) = orders.present.take() {
                ports.open.retain(|o| present.contains(&o.1));
                ports.failed.clear();
                leader.rejoin(|name| ports.open.iter().any(|o| o.0 == name));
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

    /// Devices came or went: opens those back, the others going on untouched.
    pub fn devices_changed(&self, present: Vec<String>) {
        self.order(|o| o.present = Some(present));
    }
}

fn connect(port: &str) -> Option<(String, midir::MidiOutputConnection)> {
    if !available() {
        return None;
    }
    let output = midir::MidiOutput::new(CLIENT).ok()?;
    let mut ports = output.ports();
    ports.retain(|p| output.port_name(p).is_ok());
    let names: Vec<String> = ports
        .iter()
        .filter_map(|p| output.port_name(p).ok())
        .collect();
    let name = find_port(port, &names)?.to_owned();
    let found = ports.swap_remove(names.iter().position(|n| *n == name)?);
    let connection = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        output.connect(&found, "AudioStrada output")
    }))
    .ok()?
    .ok()?;
    Some((name, connection))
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
        let names = [
            "Box:Box MIDI 2 24:1",
            "Box:Box MIDI 1 24:0",
            "Box:Box MIDI 1 28:0",
        ]
        .map(String::from);
        let found = |saved| find_port(saved, &names);
        assert_eq!(found("Box:Box MIDI 1 16:0"), Some("Box:Box MIDI 1 24:0"));
        assert_eq!(found("Box:Box MIDI 3 16:0"), None);
        // Two of a kind are told apart by their numbers.
        assert_eq!(found("Box:Box MIDI 1 28:0"), Some("Box:Box MIDI 1 28:0"));
        assert_eq!(lasting("Synth 12"), "Synth 12");
    }

    #[test]
    fn a_port_is_found_again_at_another_address() {
        let names = ["Keys:Keys MIDI 1 20:0", "X-Touch:X-Touch MIDI 1 28:0"].map(str::to_owned);
        let find = |wanted| find_port(wanted, &names);
        assert_eq!(find("X-Touch:X-Touch MIDI 1 24:0"), Some(&*names[1]));
        assert_eq!(find("Keys:Keys MIDI 1 20:0"), Some(&*names[0]));
        assert_eq!(find("X-Touch:X-Touch MIDI 2 24:0"), None);
        assert_eq!(find(""), None);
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
