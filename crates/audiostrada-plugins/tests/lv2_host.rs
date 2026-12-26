//! The LV2 host against a real plugin built with the tests (audiostrada-test-plugin, put in a
//! bundle with its description). Skipped where the lilv library is not installed.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use audiostrada_plugins::{Format, MidiEvent, PluginDescriptor, PluginInstance, PluginProcessor};
use audiostrada_test_plugin::lv2::{CLOSES, GAIN, LATENCY, STEPS, URI, manifest};

/// The plugin's bundle, made once for the tests of this process.
fn bundle() -> &'static Path {
    static BUNDLE: OnceLock<PathBuf> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        let file = audiostrada_test_plugin::built_library()
            .expect("the test plugin is built with the tests");
        let bundle = audiostrada_core::scratch::dir("lv2-host").join("gain.lv2");
        std::fs::create_dir_all(&bundle).unwrap();
        let binary = format!("gain{}", std::env::consts::DLL_SUFFIX);
        std::fs::copy(file, bundle.join(&binary)).unwrap();
        std::fs::write(bundle.join("manifest.ttl"), manifest(&binary)).unwrap();
        bundle
    })
}

fn plugin() -> Option<PluginDescriptor> {
    match audiostrada_plugins::scan_file(Format::Lv2, bundle()) {
        Ok(found) => {
            assert_eq!(found.len(), 1);
            found.into_iter().next()
        }
        Err(e) if e.contains("not installed") => {
            eprintln!("{e}, skipping");
            None
        }
        Err(e) => panic!("{e}"),
    }
}

fn instance() -> Option<Box<dyn PluginInstance>> {
    Some(audiostrada_plugins::instantiate_in_process(&plugin()?).expect("loaded"))
}

/// The last value of each side of 64 frames of 0.5 and -0.5.
fn play(
    audio: &mut Box<dyn PluginProcessor>,
    params: &[(u32, f64)],
    midi: &[MidiEvent],
) -> [f32; 2] {
    let (mut left, mut right) = (vec![0.5f32; 64], vec![-0.5f32; 64]);
    audio.process(&mut left, &mut right, params, midi, &mut |_, _| {});
    [left[63], right[63]]
}

#[test]
fn the_scan_describes_the_plugin() {
    let Some(d) = plugin() else { return };
    assert_eq!((d.id.as_str(), d.format), (URI, Format::Lv2));
    assert_eq!(
        (d.name.as_str(), d.vendor.as_str()),
        ("Test Gain", "AudioStrada")
    );
    assert!(!d.instrument);
    let mut unknown = d;
    unknown.id = "http://audiostrada.com/none".into();
    assert!(audiostrada_plugins::instantiate_in_process(&unknown).is_err());
}

#[test]
fn control_ports_are_its_parameters_and_its_state() {
    let Some(mut p) = instance() else { return };
    let params = p.params();
    let read: Vec<_> = params
        .iter()
        .map(|p| (p.id, p.name.as_str(), p.max, p.default, p.stepped, p.hidden))
        .collect();
    let max = f64::from(CLOSES);
    assert_eq!(
        read,
        [
            (GAIN, "Gain", max, 1.0, false, false),
            (STEPS, "Steps", 3.0, 2.0, true, true)
        ]
    );
    assert_eq!(p.value_text(GAIN, 0.5).as_deref(), Some("0.500"));
    assert_eq!(p.value_text(STEPS, 2.0).as_deref(), Some("2"));
    assert_eq!((p.value_text(99, 0.0), p.param_value(99)), (None, None));
    p.set_param(GAIN, 0.25);
    let state = p.save_state().expect("a state");
    let mut other = instance().unwrap();
    assert_eq!(other.param_value(GAIN), Some(1.0));
    assert!(other.load_state(&state) && !other.load_state(b"nothing"));
    assert_eq!(other.param_value(GAIN), Some(0.25));
    assert!(other.poll().is_empty());
}

#[test]
fn sound_goes_through_with_its_latency_and_its_third_output() {
    let Some(mut p) = instance() else { return };
    let refused = p.activate(4000, 64).map(|_| ());
    assert!(refused.is_err(), "a rate it refuses");
    let outputs = p.outputs();
    let told: Vec<_> = outputs
        .iter()
        .map(|o| (o.name.as_str(), o.channel, o.stereo))
        .collect();
    assert_eq!(told, [("Extra", 0, false)]);
    let mut audio = p.activate(48_000, 64).expect("activated");
    assert!(p.activate(48_000, 64).is_err(), "still running");
    assert_eq!(play(&mut audio, &[], &[]), [0.5, -0.5]);
    assert_eq!(p.latency(), LATENCY);
    assert_eq!(play(&mut audio, &[(GAIN, 0.5)], &[]), [0.25, -0.25]);
    let mut extra = [0.0f32; 64];
    assert!(audio.read_output(0, &mut extra) && !audio.read_output(1, &mut extra));
    assert_eq!(extra, [-0.25; 64]);
    audio.reset();
    assert!(!p.try_deactivate(), "its audio side is still alive");
    drop(audio);
    assert!(p.try_deactivate());
    let mut audio = p.activate(44_100, 64).expect("activated again");
    assert_eq!(play(&mut audio, &[], &[]), [0.25, -0.25], "its gain kept");
    // Closed while its audio side still plays: nothing is freed under it.
    drop(p);
    assert_eq!(play(&mut audio, &[], &[]), [0.25, -0.25]);
}

#[test]
fn its_worker_answers_what_the_audio_side_asked() {
    let Some(mut p) = instance() else { return };
    let mut audio = p.activate(48_000, 64).expect("activated");
    let note = MidiEvent::note_on(5, 0, 60, 127);
    assert_eq!(play(&mut audio, &[(GAIN, 0.0)], &[note]), [0.0, 0.0]);
    let heard = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(2));
        play(&mut audio, &[], &[]) == [1.0, 1.0]
    });
    assert!(heard, "the velocity, from the worker");
}

/// Needs a display, and AUDIOSTRADA_TEST_X11_KEYS as the other tests opening windows.
#[test]
#[cfg(all(unix, not(target_os = "macos")))]
fn its_window_opens_moves_the_gain_and_closes_itself() {
    let Some(mut p) = instance() else { return };
    assert!(p.has_gui() && !p.gui_open());
    if std::env::var_os("AUDIOSTRADA_TEST_X11_KEYS").is_none() {
        eprintln!("AUDIOSTRADA_TEST_X11_KEYS not set, skipping");
        return;
    }
    let audio = p.activate(48_000, 64).expect("activated");
    p.open_gui("Test Gain").expect("opened");
    p.open_gui("Test Gain").expect("already open");
    p.raise_gui();
    let mut told = Vec::new();
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(10));
        told.extend(p.poll());
    }
    assert_eq!(
        told,
        [audiostrada_plugins::PluginRequest::ParamChanged(GAIN, 0.5)]
    );
    assert_eq!(p.param_value(GAIN), Some(0.5));
    p.set_param(GAIN, f64::from(CLOSES));
    p.poll();
    assert_eq!(p.poll(), [audiostrada_plugins::PluginRequest::GuiClosed]);
    assert!(!p.gui_open());
    p.open_gui("Test Gain").expect("opened again");
    p.close_gui();
    assert!(!p.gui_open());
    drop(audio);
    assert!(p.try_deactivate());
}
