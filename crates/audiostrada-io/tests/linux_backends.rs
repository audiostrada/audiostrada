//! PipeWire, JACK and ALSA for real, away from this computer's sound: each test runs again in a
//! process of its own, on a PipeWire server started for it with devices that make no sound (its
//! JACK library too), or on an ALSA configuration writing to a file. Skipped where the server is
//! not installed.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use audiostrada_io::{
    AudioBuffers, AudioCallback, AudioStream, BackendKind, CallbackTime, IoError, StreamConfig,
    backend, open_stream,
};

const ALONE: &str = "AUDIOSTRADA_TEST_ALONE";
const LEVEL: f32 = 0.25;

/// Killed with the test that started it.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("as-io-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    dir
}

/// Runs the test `name` of this file alone, in the environment `set`.
fn alone(name: &str, set: impl FnOnce(&mut Command)) {
    let mut command = Command::new(std::env::current_exe().expect("this test"));
    command.args([name, "--exact", "--nocapture"]);
    command.env(ALONE, "1").env("AUDIOSTRADA_NO_REALTIME", "1");
    set(&mut command);
    let output = command.output().expect("run again");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn is_alone() -> bool {
    std::env::var_os(ALONE).is_some()
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Plays a level on every output, and keeps the highest one heard on the inputs.
fn playing(heard: &Arc<AtomicU32>) -> Box<dyn AudioCallback> {
    let heard = Arc::clone(heard);
    Box::new(move |b: &mut AudioBuffers<'_>, _: &CallbackTime| {
        for c in 0..b.input_channels() {
            let peak = b.input(c).iter().fold(0f32, |p, s| p.max(s.abs()));
            let before = f32::from_bits(heard.load(Ordering::Relaxed));
            heard.store(before.max(peak).to_bits(), Ordering::Relaxed);
        }
        for c in 0..b.output_channels() {
            b.output(c).fill(LEVEL);
        }
    })
}

fn runs(stream: &dyn AudioStream) {
    let status = stream.status();
    let from = status.cycles();
    wait("the stream runs", || status.cycles() > from + 5);
    assert!(!status.panicked() && !status.failed());
}

const SERVER: &str = r#"
context.properties = { core.daemon = true core.name = pipewire-0 default.clock.rate = 48000 }
context.spa-libs = { audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }
context.modules = [
  { name = libpipewire-module-protocol-native }
  { name = libpipewire-module-metadata }
  { name = libpipewire-module-spa-node-factory }
  { name = libpipewire-module-client-node }
  { name = libpipewire-module-access }
  { name = libpipewire-module-adapter }
  { name = libpipewire-module-link-factory }
]
context.objects = [
  { factory = spa-node-factory args = { factory.name = support.node.driver node.name = Dummy-Driver
      node.group = pipewire.dummy priority.driver = 20000 } }
  { factory = adapter args = { factory.name = support.null-audio-sink node.name = speakers
      node.description = "Speakers" media.class = Audio/Sink audio.position = [ FL FR ]
      node.physical = true
      adapter.auto-port-config = { mode = dsp monitor = true position = preserve } } }
  { factory = adapter args = { factory.name = support.null-audio-sink node.name = loop
      node.description = "Loop" media.class = Audio/Source/Virtual audio.position = [ FL FR ]
      node.physical = true
      adapter.auto-port-config = { mode = dsp monitor = true position = preserve } } }
]
"#;

/// A PipeWire server of its own in `dir`; `None` where PipeWire is not installed.
fn server(dir: &Path) -> Option<Running> {
    let conf = dir.join("server.conf");
    std::fs::write(&conf, SERVER).expect("written");
    let started = Command::new("pipewire")
        .arg("-c")
        .arg(&conf)
        .env("XDG_RUNTIME_DIR", dir)
        .env("PIPEWIRE_RUNTIME_DIR", dir)
        .stdin(Stdio::null())
        .spawn();
    let Ok(child) = started else {
        eprintln!("PipeWire is not installed, skipping");
        return None;
    };
    let server = Running(child);
    wait("the server starts", || dir.join("pipewire-0").exists());
    Some(server)
}

/// The PipeWire libraries of this computer's JACK, when it has them.
fn jack_libraries() -> Option<PathBuf> {
    [
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib64",
        "/usr/lib",
        "/usr/lib/aarch64-linux-gnu",
    ]
    .iter()
    .map(|d| Path::new(d).join("pipewire-0.3/jack"))
    .find(|d| d.join("libjack.so.0").exists())
}

fn config(input: &str, output: &str) -> StreamConfig {
    StreamConfig {
        input_device: Some(input.into()),
        output_device: Some(output.into()),
        buffer_size: 256,
        ..StreamConfig::default()
    }
}

/// What the server's own tool does to its devices, as another program would.
fn pw_cli(args: &[&str]) {
    let status = Command::new("pw-cli")
        .args(args)
        .stdout(Stdio::null())
        .status();
    assert!(status.is_ok_and(|s| s.success()), "pw-cli {args:?}");
}

#[test]
fn pipewire_plays_records_and_follows_the_devices() {
    if !is_alone() {
        let dir = folder("pw");
        if let Some(_server) = server(&dir) {
            alone("pipewire_plays_records_and_follows_the_devices", |c| {
                c.env("XDG_RUNTIME_DIR", &dir)
                    .env("PIPEWIRE_RUNTIME_DIR", &dir);
                c.env_remove("PIPEWIRE_REMOTE");
            });
        }
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    let pipewire = backend(BackendKind::PipeWire).expect("connected");
    assert_eq!(pipewire.kind(), BackendKind::PipeWire);
    let ids = || -> Vec<String> {
        let mut ids: Vec<_> = pipewire
            .devices()
            .expect("devices")
            .into_iter()
            .map(|d| d.id)
            .collect();
        ids.sort();
        ids
    };
    wait("both devices are seen", || ids() == ["loop", "speakers"]);
    wait("with their channels", || {
        let devices = pipewire.devices().expect("devices");
        devices
            .iter()
            .any(|d| d.id == "speakers" && d.name == "Speakers" && d.outputs == 2)
            && devices.iter().any(|d| d.id == "loop" && d.inputs == 2)
    });

    let heard = Arc::new(AtomicU32::new(0));
    let level = || f32::from_bits(heard.load(Ordering::Relaxed));
    let stream =
        open_stream(pipewire.as_ref(), &config("loop", "loop"), playing(&heard)).expect("opened");
    let info = stream.info();
    assert_eq!(
        (info.sample_rate, info.inputs, info.outputs),
        (48_000, 2, 2)
    );
    assert_eq!(info.device, "in: Loop, out: Loop");
    runs(stream.as_ref());
    wait("what it plays comes back", || {
        (level() - LEVEL).abs() < 1e-3
    });
    drop(stream);

    // Without a device named, it follows the default one.
    let defaults = StreamConfig {
        sample_rate: Some(48_000),
        inputs: 0,
        ..StreamConfig::default()
    };
    let stream = open_stream(pipewire.as_ref(), &defaults, playing(&heard)).expect("opened");
    runs(stream.as_ref());
    let seen = pipewire.device_generation();
    pw_cli(&[
        "create-node",
        "adapter",
        "{ factory.name=support.null-audio-sink node.name=late media.class=Audio/Sink \
           object.linger=true audio.position=[ FL FR ] \
           adapter.auto-port-config={ mode=dsp monitor=true position=preserve } }",
    ]);
    wait("a device plugged in is listed", || {
        ids().iter().any(|d| d == "late")
    });
    assert!(pipewire.device_generation() > seen);
    pw_cli(&["destroy", "speakers"]);
    wait("then unplugged", || ids() == ["late", "loop"]);
    runs(stream.as_ref());
    drop(stream);

    let missing = open_stream(
        pipewire.as_ref(),
        &config("nowhere", "loop"),
        playing(&heard),
    );
    assert!(matches!(missing, Err(IoError::DeviceNotFound(name)) if name == "nowhere"));
}

#[test]
fn jack_plays_records_and_lists_its_ports() {
    if !is_alone() {
        let Some(libraries) = jack_libraries() else {
            eprintln!("no JACK library of PipeWire, skipping");
            return;
        };
        let dir = folder("jack");
        if let Some(_server) = server(&dir) {
            alone("jack_plays_records_and_lists_its_ports", |c| {
                c.env("XDG_RUNTIME_DIR", &dir)
                    .env("PIPEWIRE_RUNTIME_DIR", &dir);
                c.env_remove("PIPEWIRE_REMOTE")
                    .env("LD_LIBRARY_PATH", libraries);
            });
        }
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    let jack = backend(BackendKind::Jack).expect("connected");
    assert_eq!(jack.kind(), BackendKind::Jack);
    wait("both devices are seen", || {
        jack.devices().is_ok_and(|d| d.len() == 2)
    });
    let devices = jack.devices().expect("devices");
    let device = |name: &str| devices.iter().find(|d| d.id == name).expect(name);
    assert_eq!(
        (device("Speakers").outputs, device("Speakers").inputs),
        (2, 0)
    );
    assert!(
        device("Loop").is_default_output,
        "the first one, without a `system`"
    );

    let heard = Arc::new(AtomicU32::new(0));
    let speakers = StreamConfig {
        input_device: None,
        ..config("", "Speakers")
    };
    let stream = open_stream(jack.as_ref(), &speakers, playing(&heard)).expect("opened");
    assert_eq!(stream.info().sample_rate, 48_000);
    assert_eq!(stream.info().device, "in: none, out: Speakers");
    runs(stream.as_ref());
    // Its ports are there for the others, wired to the speakers.
    let links = Command::new("pw-link").arg("-l").output();
    if let Ok(links) = links {
        let links = String::from_utf8_lossy(&links.stdout).into_owned();
        assert!(links.contains("AudioStrada:out_1"), "{links}");
        assert!(links.contains("speakers:playback_FL"), "{links}");
    }
    drop(stream);
    let missing = open_stream(jack.as_ref(), &config("nowhere", "Loop"), playing(&heard));
    assert!(matches!(missing, Err(IoError::DeviceNotFound(name)) if name == "nowhere"));
    let many = StreamConfig {
        outputs: 65,
        ..StreamConfig::default()
    };
    let refused = open_stream(jack.as_ref(), &many, playing(&heard));
    assert!(matches!(refused, Err(IoError::UnsupportedConfig(_))));
}

#[test]
fn a_jack_server_that_does_not_start_is_told() {
    if !is_alone() {
        let dir = folder("nojack");
        alone("a_jack_server_that_does_not_start_is_told", |c| {
            c.env("XDG_RUNTIME_DIR", &dir)
                .env("PIPEWIRE_RUNTIME_DIR", &dir);
            c.env("JACK_DEFAULT_SERVER", "audiostrada-test");
        });
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    assert!(audiostrada_io::start_jack("false").is_err());
    for kind in [BackendKind::Jack, BackendKind::PipeWire] {
        assert!(matches!(backend(kind), Err(IoError::BackendUnavailable(k)) if k == kind));
    }
}

#[test]
fn alsa_plays_records_and_lists_its_devices() {
    if !is_alone() {
        let dir = folder("alsa");
        let conf = dir.join("alsa.conf");
        let text = format!(
            r#"ctl.hw {{ @args [ CARD ] @args.CARD {{ type string }} type hw card $CARD }}
pcm.!default {{ type null hint {{ show on description "Nothing" }} }}
pcm.disk {{ type file slave.pcm {{ type null }} file "{}" format "raw" }}
"#,
            dir.join("played.raw").display()
        );
        std::fs::write(&conf, text).expect("written");
        alone("alsa_plays_records_and_lists_its_devices", |c| {
            c.env("ALSA_CONFIG_PATH", &conf)
                .env("TEST_PLAYED", dir.join("played.raw"));
        });
        let _ = std::fs::remove_dir_all(dir);
        return;
    }
    let alsa = backend(BackendKind::Alsa).expect("connected");
    assert_eq!(alsa.kind(), BackendKind::Alsa);
    let devices = alsa.devices().expect("devices");
    let default = devices
        .iter()
        .find(|d| d.id == "default")
        .expect("the default device");
    assert!(default.is_default_input && default.is_default_output && default.outputs >= 2);

    let heard = Arc::new(AtomicU32::new(0));
    let both = StreamConfig {
        buffer_size: 128,
        ..StreamConfig::default()
    };
    let stream = open_stream(alsa.as_ref(), &both, playing(&heard)).expect("opened");
    assert_eq!(stream.info().device, "in: default, out: default");
    assert_eq!(
        (stream.info().sample_rate, stream.info().buffer_size),
        (48_000, 128)
    );
    runs(stream.as_ref());
    drop(stream);
    assert_eq!(heard.load(Ordering::Relaxed), 0, "nothing to record there");

    let disk = StreamConfig {
        output_device: Some("disk".into()),
        inputs: 0,
        ..both
    };
    let stream = open_stream(alsa.as_ref(), &disk, playing(&heard)).expect("opened");
    runs(stream.as_ref());
    drop(stream);
    let played = std::fs::read(std::env::var_os("TEST_PLAYED").expect("its path")).expect("played");
    let samples: Vec<f32> = played
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    let first = samples
        .iter()
        .position(|s| *s != 0.0)
        .expect("not only silence");
    assert_eq!(first, 2 * 2 * 128, "after two periods of silence");
    assert!(
        samples[first..].iter().all(|s| *s == LEVEL),
        "the level played, whole"
    );

    let missing = StreamConfig {
        output_device: Some("nowhere".into()),
        ..StreamConfig::default()
    };
    assert!(open_stream(alsa.as_ref(), &missing, playing(&heard)).is_err());
    let none = StreamConfig {
        buffer_size: 0,
        ..StreamConfig::default()
    };
    let refused = open_stream(alsa.as_ref(), &none, playing(&heard));
    assert!(matches!(refused, Err(IoError::UnsupportedConfig(_))));
}
