//! The VST3 host against a real plugin built with the tests (audiostrada-test-plugin, put in a
//! bundle as plugins are installed), whose processor and controller are two objects.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use audiostrada_plugins::{
    Format, MidiEvent, PluginDescriptor, PluginInstance, PluginProcessor, PluginRequest, Transport,
};
use audiostrada_test_plugin::vst3::{GAIN, LATENCY, METER, SOUND};

/// The plugin's bundle, made once for the tests of this process.
fn bundle() -> &'static Path {
    static BUNDLE: OnceLock<PathBuf> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        let file = audiostrada_test_plugin::built_library()
            .expect("the test plugin is built with the tests");
        let bundle = audiostrada_core::scratch::dir("vst3-host").join("Test Gain.vst3");
        let inside = if cfg!(windows) {
            "Contents/x86_64-win/Test Gain.vst3".to_owned()
        } else if cfg!(target_os = "macos") {
            "Contents/MacOS/Test Gain".to_owned()
        } else {
            format!("Contents/{}-linux/Test Gain.so", std::env::consts::ARCH)
        };
        let library = bundle.join(inside);
        std::fs::create_dir_all(library.parent().unwrap()).unwrap();
        std::fs::copy(file, library).unwrap();
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Test Gain</string>
<key>CFBundleIdentifier</key><string>com.audiostrada.test-gain</string>
<key>CFBundlePackageType</key><string>BNDL</string></dict></plist>"#;
        std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
        bundle
    })
}

fn plugins() -> Vec<PluginDescriptor> {
    audiostrada_plugins::scan_file(Format::Vst3, bundle()).expect("scanned")
}

fn instance() -> Box<dyn PluginInstance> {
    audiostrada_plugins::instantiate_in_process(&plugins()[0]).expect("loaded")
}

/// What 64 frames of 0.5 become, the last value of each side, and what the plugin reports.
fn play(
    audio: &mut Box<dyn PluginProcessor>,
    params: &[(u32, f64)],
    midi: &[MidiEvent],
) -> ([f32; 2], Vec<(u32, f64)>) {
    let (mut left, mut right) = (vec![0.5f32; 64], vec![-0.5f32; 64]);
    let mut told = Vec::new();
    audio.process(&mut left, &mut right, params, midi, &mut |id, v| {
        told.push((id, v));
    });
    ([left[63], right[63]], told)
}

#[test]
fn the_scan_describes_the_effects_of_the_bundle() {
    let found = plugins();
    let names: Vec<_> = found.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["Test Gain", "Test Broken"], "not its controller");
    let d = &found[0];
    assert_eq!(
        (d.vendor.as_str(), d.version.as_str()),
        ("AudioStrada", "1.2.3")
    );
    assert_eq!(d.tags, ["Fx", "Dynamics"]);
    assert!(!d.instrument && d.key().starts_with("vst3:") && d.id.len() == 32);
}

#[test]
fn a_plugin_that_does_not_start_or_does_not_exist_is_refused() {
    let broken = &plugins()[1];
    assert!(audiostrada_plugins::instantiate_in_process(broken).is_err());
    let mut unknown = broken.clone();
    unknown.id = "0".repeat(32);
    assert!(audiostrada_plugins::instantiate_in_process(&unknown).is_err());
    unknown.id = "short".into();
    assert!(audiostrada_plugins::instantiate_in_process(&unknown).is_err());
    let dir = audiostrada_core::scratch::dir("vst3-empty").join("Empty.vst3");
    std::fs::create_dir_all(dir.join("Contents/x86_64-win")).unwrap();
    assert!(audiostrada_plugins::scan_file(Format::Vst3, &dir).is_err());
}

#[test]
fn parameters_are_listed_read_and_shown() {
    let mut p = instance();
    let params = p.params();
    let ids: Vec<_> = params.iter().map(|p| (p.id, p.name.as_str())).collect();
    assert_eq!(ids, [(GAIN, "Gain"), (SOUND, "Sound"), (METER, "Meter")]);
    assert!(!params[0].stepped && params[1].stepped);
    assert!(params[2].read_only && params[2].hidden && !params[0].hidden);
    assert_eq!((params[0].default, params[0].max), (1.0, 1.0));
    assert_eq!(p.param_value(GAIN), Some(1.0), "as its processor says");
    p.set_param(GAIN, 0.25);
    assert_eq!(p.param_value(GAIN), Some(0.25));
    assert_eq!(p.value_text(GAIN, 0.25).as_deref(), Some("25 %"));
    assert_eq!(p.value_text(SOUND, 0.25), None);
    assert_eq!(p.latency(), 0);
    assert!(p.poll().is_empty());
}

#[test]
fn sound_notes_and_controllers_reach_the_plugin() {
    let mut p = instance();
    assert!(p.activate(4000, 64).is_err(), "a rate it refuses");
    let mut audio = p.activate(48_000, 64).expect("activated");
    audio.set_transport(&Transport {
        playing: true,
        ..Transport::default()
    });
    let (heard, told) = play(&mut audio, &[], &[]);
    assert_eq!((heard, told), ([0.5, -0.5], vec![(METER, 0.5)]));
    assert_eq!(play(&mut audio, &[(GAIN, 0.5)], &[]).0, [0.25, -0.25]);
    let on = MidiEvent::note_on(0, 0, 60, 127);
    assert_eq!(play(&mut audio, &[(GAIN, 0.0)], &[on]).0, [1.0, 1.0]);
    let off = MidiEvent::note_off(0, 0, 60);
    assert_eq!(play(&mut audio, &[], &[off]).0, [0.0, 0.0]);
    // Volume and the wheel are given as the parameter the plugin ties to them.
    let send = |data| {
        let mut e = MidiEvent::note_on(0, 0, 0, 1);
        e.data = data;
        e
    };
    assert_eq!(
        play(&mut audio, &[], &[send([0xB0, 7, 127])]).0,
        [0.5, -0.5]
    );
    assert_eq!(play(&mut audio, &[], &[send([0xE0, 0, 0])]).0, [0.0, 0.0]);
    for ignored in [[0xB1, 7, 127], [0xB0, 8, 127], [0xD0, 127, 0], [0xC0, 1, 0]] {
        assert_eq!(play(&mut audio, &[], &[send(ignored)]).0, [0.0, 0.0]);
    }
    audio.reset();
    assert!(!p.try_deactivate(), "its audio side is still alive");
    drop(audio);
    assert!(p.try_deactivate());
}

#[test]
fn its_sidechain_and_other_outputs_are_heard_once_activated() {
    let mut p = instance();
    assert!(p.has_sidechain());
    let outputs = p.outputs();
    let told: Vec<_> = outputs
        .iter()
        .map(|o| (o.name.as_str(), o.channel, o.stereo))
        .collect();
    assert_eq!(told, [("Inverted", 0, true)]);
    let mut audio = p.activate(48_000, 64).expect("activated");
    play(&mut audio, &[], &[]);
    let mut other = [0.0f32; 64];
    assert!(!audio.read_output(0, &mut other), "not asked for");
    drop(audio);
    assert!(p.try_deactivate());

    p.set_outputs_active(true);
    p.set_sidechain_active(true);
    let mut audio = p.activate(48_000, 64).expect("activated again");
    let (mut left, mut right) = (vec![0.5f32; 64], vec![-0.5f32; 64]);
    let key = (&[0.25f32; 64][..], &[0.125f32; 64][..]);
    audio.process_keyed(&mut left, &mut right, key, &[], &[], &mut |_, _| {});
    assert_eq!((left[10], right[10]), (0.75, -0.375));
    assert!(audio.read_output(0, &mut other));
    assert_eq!(other, [-0.75; 64]);
    assert!(!audio.read_output(2, &mut other));
    // Without a key, none is left from the last block.
    assert_eq!(play(&mut audio, &[], &[]).0, [0.5, -0.5]);
}

#[test]
fn a_sound_chosen_in_the_plugin_reaches_its_processor_and_restarts_it() {
    let mut p = instance();
    p.set_param(SOUND, 1.0);
    assert_eq!(p.latency(), LATENCY, "its two sides talk through the host");
    let requests = p.poll();
    for wanted in [
        PluginRequest::ParamChanged(SOUND, 1.0),
        PluginRequest::ParamChanged(GAIN, 0.5),
        PluginRequest::Restart,
        PluginRequest::RescanParams,
    ] {
        assert!(requests.contains(&wanted), "{wanted:?} in {requests:?}");
    }
    assert!(p.poll().is_empty(), "told once");
}

#[test]
fn the_state_of_both_sides_comes_back() {
    let mut p = instance();
    p.set_param(SOUND, 1.0);
    let mut audio = p.activate(48_000, 64).expect("activated");
    play(&mut audio, &[(GAIN, 0.25)], &[]);
    let state = p.save_state().expect("a state");
    let mut other = instance();
    assert!(other.load_state(&state));
    assert_eq!(other.param_value(GAIN), Some(0.25));
    assert_eq!(other.param_value(SOUND), Some(1.0));
    for damaged in [
        &b"nothing"[..],
        b"SV3\0",
        b"SV3\0\xFF\0\0\0a",
        b"SV3\0\0\0\0\0",
    ] {
        assert!(!other.load_state(damaged), "{damaged:?}");
    }
    // Closed while its audio side still plays: nothing is freed under it.
    drop(p);
    assert_eq!(play(&mut audio, &[], &[]).0, [0.125, -0.125]);
}

/// Needs a display, and AUDIOSTRADA_TEST_X11_KEYS as the other tests opening windows.
#[test]
fn its_editor_opens_grows_as_asked_and_closes() {
    let mut p = instance();
    assert!(p.has_gui() && !p.gui_open());
    if std::env::var_os("AUDIOSTRADA_TEST_X11_KEYS").is_none() {
        eprintln!("AUDIOSTRADA_TEST_X11_KEYS not set, skipping");
        return;
    }
    p.open_gui("Test Gain").expect("opened");
    p.open_gui("Test Gain").expect("already open");
    assert!(p.gui_open() && p.has_gui());
    p.raise_gui();
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        assert!(!p.poll().contains(&PluginRequest::GuiClosed));
    }
    p.close_gui();
    assert!(!p.gui_open());
}
