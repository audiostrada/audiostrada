//! MIDI devices for real, on virtual ports the tests make: no device of this computer is
//! opened. Skipped where the system has no MIDI (containers, CI machines).

#![allow(clippy::unwrap_used)]
#![cfg(unix)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use audiostrada_midi::devices::{
    ControlPort, MidiInputs, MidiOutputs, find_port, input_names, output_names,
};
use audiostrada_midi::follow::{Follower, Source};
use audiostrada_midi::live::LiveMidi;
use audiostrada_midi::sync::{self, FrameRate, Port};
use midir::os::unix::{VirtualInput, VirtualOutput};
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn unique(name: &str) -> String {
    format!("Test {} {name}", std::process::id())
}

/// The device's name as the system lists it.
fn listed(names: impl Fn() -> Vec<String>, name: &str) -> String {
    let mut found = None;
    wait("the device is listed", || {
        found = names().into_iter().find(|n| n.contains(name));
        found.is_some()
    });
    found.unwrap()
}

/// A device sending: its connection and its name.
fn keyboard(name: &str) -> Option<(MidiOutputConnection, String)> {
    let name = unique(name);
    let made = MidiOutput::new(&name).ok()?.create_virtual(&name).ok();
    let Some(made) = made else {
        eprintln!("no MIDI on this system, skipping");
        return None;
    };
    let listed = listed(input_names, &name);
    Some((made, listed))
}

type Heard = Arc<Mutex<Vec<Vec<u8>>>>;

/// A device receiving: its connection, its name and what it heard.
fn synth(name: &str) -> Option<(MidiInputConnection<()>, String, Heard)> {
    let name = unique(name);
    let heard = Heard::default();
    let to = Arc::clone(&heard);
    let hear = move |_: u64, m: &[u8], _: &mut ()| to.lock().unwrap().push(m.to_vec());
    let mut input = MidiInput::new(&name).ok()?;
    input.ignore(midir::Ignore::None);
    let made = input.create_virtual(&name, hear, ()).ok();
    let Some(made) = made else {
        eprintln!("no MIDI on this system, skipping");
        return None;
    };
    let listed = listed(output_names, &name);
    Some((made, listed, heard))
}

fn has(heard: &Heard, message: &[u8]) -> bool {
    heard.lock().unwrap().iter().any(|m| m == message)
}

#[test]
fn notes_and_the_clock_of_devices_go_where_they_are_wanted() {
    let Some((mut keys, keys_name)) = keyboard("keys") else {
        return;
    };
    let (mut clock, clock_name) = keyboard("clock").expect("a second one");
    let live = LiveMidi::default();
    let mut reader = live.reader();
    let follower = Arc::new(Follower::new(Source::Clock));
    let leader = Some((clock_name.as_str(), &follower));
    let wanted = |name: &str| name == keys_name;
    let (inputs, errors) = MidiInputs::open(None, wanted, &live, || 7, leader);
    assert!(errors.is_empty(), "{errors:?}");
    let mut names = inputs.names();
    names.sort();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&keys_name) && names.contains(&clock_name));

    let mut got = Vec::new();
    clock.send(&[0x90, 1, 1]).unwrap();
    clock.send(&[0xFA]).unwrap();
    for _ in 0..48 {
        clock.send(&[0xF8]).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    }
    wait("the clock is followed", || {
        follower.status(Instant::now()).bpm.is_some()
    });
    keys.send(&[0x90, 60, 100]).unwrap();
    keys.send(&[0xF8]).unwrap();
    keys.send(&[0xC0, 5]).unwrap();
    wait("the notes arrive", || {
        reader.drain(|data, at| got.push((data, at)));
        got.len() >= 2
    });
    assert_eq!(
        got,
        [([0x90, 60, 100], 7), ([0xC0, 5, 0], 7)],
        "of the keyboard only"
    );

    // Opened again, what did not change goes on; what is no longer wanted closes.
    let (inputs, errors) = MidiInputs::open(Some(inputs), wanted, &live, || 8, None);
    assert!(errors.is_empty());
    assert_eq!(inputs.names(), [keys_name.as_str()]);
    keys.send(&[0x80, 60, 0]).unwrap();
    wait("still heard", || {
        reader.drain(|data, at| got.push((data, at)));
        got.len() == 3
    });
    assert_eq!(got[2], ([0x80, 60, 0], 7), "by the connection it had");
    assert!(format!("{inputs:?}").contains("keys"));
}

#[test]
fn what_the_song_plays_reaches_its_outputs_and_the_clock_too() {
    let Some((_synth, synth_name, heard)) = synth("synth") else {
        return;
    };
    let (_drums, drums_name, beats) = synth("drums").expect("a second one");
    let live = LiveMidi::default();
    let outputs = MidiOutputs::start();
    outputs.set_routes(vec![
        (synth_name.clone(), live.reader()),
        ("Not there".into(), live.reader()),
    ]);
    live.push([0x91, 64, 90], 0);
    live.push([0xD1, 33, 99], 0);
    wait("the synth hears them", || {
        has(&heard, &[0x91, 64, 90]) && has(&heard, &[0xD1, 33])
    });

    let (mut tap, feed) = sync::feed(48_000);
    outputs.set_feed(feed);
    outputs.set_tempo(Arc::new(audiostrada_core::tempo::TempoMap::constant(
        120.0, 4, 4,
    )));
    outputs.lead(
        vec![Port {
            name: drums_name.clone(),
            clock: true,
            timecode: false,
            offset_ms: 0.0,
        }],
        FrameRate::Pal,
    );
    let mut at = 0u64;
    wait("the drums hear the clock", || {
        tap.block(Instant::now(), 480, 0);
        tap.stretch(0, at, true, None);
        at += 480;
        std::thread::sleep(Duration::from_millis(8));
        has(&beats, &[0xF8])
    });
    assert!(!has(&heard, &[0xF8]), "the synth was not asked to follow");

    // Unplugged, then plugged in again: the notes come back.
    outputs.devices_changed(vec![drums_name.clone()]);
    std::thread::sleep(Duration::from_millis(20));
    outputs.devices_changed(output_names());
    live.push([0x91, 65, 90], 0);
    wait("heard again", || has(&heard, &[0x91, 65, 90]));
    drop(outputs);
    assert!(
        find_port(&synth_name, &output_names()).is_some(),
        "the device is still there"
    );
}

#[test]
fn a_control_surface_talks_both_ways_and_keeps_a_log() {
    let Some((mut buttons, buttons_name)) = keyboard("surface out") else {
        return;
    };
    let (_faders, faders_name, heard) = synth("surface in").expect("its other port");
    let woken = Arc::new(AtomicU32::new(0));
    let wake = Arc::clone(&woken);
    let port = ControlPort::open(&buttons_name, &faders_name, move || {
        wake.fetch_add(1, Ordering::Relaxed);
    })
    .expect("opened");
    let sysex = vec![0xF0, 0, 0, 0x66, 0x14, 0, 0xF7];
    port.send(sysex.clone());
    port.send(vec![0xE0, 0, 64]);
    wait("the surface is told", || {
        has(&heard, &sysex) && has(&heard, &[0xE0, 0, 64])
    });
    buttons.send(&[0x90, 94, 127]).unwrap();
    let mut got = None;
    wait("the button is heard", || {
        got = port.receive();
        got.is_some()
    });
    assert_eq!(got, Some(vec![0x90, 94, 127]));
    wait("and wakes the application", || {
        woken.load(Ordering::Relaxed) == 1
    });
    let log = port.log();
    assert!(
        log.contains("-> F0 00 00 66 14 00 F7") && log.contains("<- 90 5E 7F"),
        "{log}"
    );
    assert!(ControlPort::open("Nothing", &faders_name, || ()).is_err());
    assert!(ControlPort::open(&buttons_name, "Nothing", || ()).is_err());
}
