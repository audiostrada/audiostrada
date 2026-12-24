//! MIDI devices (ALSA, CoreMIDI, WinMM through midir): inputs feeding the live ring, outputs, and
//! control surfaces.

use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use midir::{MidiInput, MidiInputConnection};

use crate::live::LiveMidi;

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
    /// given by `position`. Returns the inputs and the errors met.
    pub fn open(
        wanted: impl Fn(&str) -> bool,
        live: &LiveMidi,
        position: impl Fn() -> u64 + Send + Sync + Clone + 'static,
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
            if own_port(&name) || !wanted(&name) {
                continue;
            }
            let live = live.clone();
            let position = position.clone();
            let callback = move |_stamp: u64, message: &[u8], _: &mut ()| {
                if let Some(data) = channel_message(message) {
                    live.push(data, position());
                }
            };
            match listen(input, &port, callback) {
                Ok(connection) => connections.push((name, connection)),
                Err(e) => errors.push(format!("{name}: {e}")),
            }
        }
        (Self { connections }, errors)
    }

    pub fn names(&self) -> Vec<String> {
        self.connections.iter().map(|c| c.0.clone()).collect()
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

/// The port of `names` that `wanted` was chosen as: ALSA ends the names with the port's address
/// (`24:0`), which changes when a device is plugged in again.
pub fn find_port<'a>(names: &'a [String], wanted: &str) -> Option<&'a String> {
    fn device(name: &str) -> &str {
        match name.rsplit_once(' ') {
            Some((device, address))
                if address.split_once(':').is_some_and(|(client, port)| {
                    client.parse::<u16>().is_ok() && port.parse::<u16>().is_ok()
                }) =>
            {
                device
            }
            _ => name,
        }
    }
    names
        .iter()
        .find(|n| *n == wanted)
        .or_else(|| names.iter().find(|n| device(n) == device(wanted)))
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
        let mut out = connect(output).ok_or_else(|| format!("{output}: cannot be opened"))?;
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

/// Forwards MIDI from the engine to output ports on its own thread, opening ports as needed.
pub struct MidiOutputs {
    routes: std::sync::Arc<std::sync::Mutex<(Routes, bool)>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for MidiOutputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MidiOutputs").finish_non_exhaustive()
    }
}

impl MidiOutputs {
    pub fn start() -> Self {
        use std::sync::atomic::Ordering;
        let routes: std::sync::Arc<std::sync::Mutex<(Routes, bool)>> = Default::default();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (r, s) = (std::sync::Arc::clone(&routes), std::sync::Arc::clone(&stop));
        let thread = std::thread::Builder::new()
            .name("midi-out".into())
            .spawn(move || {
                let mut open: Vec<(String, midir::MidiOutputConnection)> = Vec::new();
                let mut failed: Vec<String> = Vec::new();
                while !s.load(Ordering::Relaxed) {
                    let mut pending: Vec<(String, [u8; 3])> = Vec::new();
                    if let Ok(mut guard) = r.lock() {
                        let (routes, changed) = &mut *guard;
                        if std::mem::take(changed) {
                            failed.clear();
                            open.retain(|o| routes.iter().any(|r| r.0 == o.0));
                        }
                        for (port, reader) in routes.iter_mut() {
                            reader.drain(|data, _| pending.push((port.clone(), data)));
                        }
                    }
                    for (port, data) in pending {
                        if !open.iter().any(|o| o.0 == port) && !failed.contains(&port) {
                            match connect(&port) {
                                Some(c) => open.push((port.clone(), c)),
                                None => failed.push(port.clone()),
                            }
                        }
                        if let Some((_, c)) = open.iter_mut().find(|o| o.0 == port) {
                            let _ = c.send(&data[..message_len(data[0])]);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            })
            .ok();
        Self {
            routes,
            stop,
            thread,
        }
    }

    /// Replaces what is forwarded; ports that failed to open are retried.
    pub fn set_routes(&self, routes: Routes) {
        if let Ok(mut r) = self.routes.lock() {
            *r = (routes, true);
        }
    }
}

fn connect(port: &str) -> Option<midir::MidiOutputConnection> {
    if !available() {
        return None;
    }
    let output = midir::MidiOutput::new(CLIENT).ok()?;
    let found = output
        .ports()
        .into_iter()
        .find(|p| output.port_name(p).ok().as_deref() == Some(port))?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        output.connect(&found, "AudioStrada output")
    }))
    .ok()?
    .ok()
}

impl Drop for MidiOutputs {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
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

    #[test]
    fn a_port_is_found_again_at_another_address() {
        let names = ["Keys:Keys MIDI 1 20:0", "X-Touch:X-Touch MIDI 1 28:0"].map(str::to_owned);
        let find = |wanted| find_port(&names, wanted).map(String::as_str);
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
