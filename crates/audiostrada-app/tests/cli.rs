//! The command line of the real binary, on every system: help, audio files rendered and
//! compared on the dummy backend, the device list, keys, plugin scans and the MCP server.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use audiostrada_media::{AudioData, write_wav};

fn exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_audiostrada"))
}

/// The program with folders of its own: never the user's preferences.
fn program() -> Command {
    let home = audiostrada_core::scratch::dir("cli-home");
    let mut command = Command::new(exe());
    command
        .env("AUDIOSTRADA_LOG", "warn")
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"));
    command
}

fn run(args: &[&str]) -> Output {
    program().args(args).output().expect("the program runs")
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

fn folder(name: &str) -> PathBuf {
    let dir = audiostrada_core::scratch::dir(&format!("cli-{name}"));
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    dir
}

fn tone(path: &Path, amplitude: f32) {
    let samples: Vec<f32> = (0..24_000)
        .map(|i| (i as f32 * 0.03).sin() * amplitude)
        .collect();
    write_wav(
        path,
        &AudioData::new(vec![samples.clone(), samples], 48_000),
    )
    .expect("written");
}

#[test]
fn help_and_errors() {
    let help = run(&["help"]);
    assert!(help.status.success());
    assert!(text(&help).contains("render"), "{}", text(&help));
    // A word is a file to open; an unknown option is an error.
    let wrong = run(&["--no-such-option"]);
    assert!(!wrong.status.success());
    assert!(
        !run(&["render", "a.wav"]).status.success(),
        "render needs --output"
    );
    assert!(
        !run(&["plugin-scan", "clap"]).status.success(),
        "a file is needed"
    );
}

#[test]
fn files_render_and_compare() {
    let dir = folder("render");
    let (a, b, out) = (dir.join("a.wav"), dir.join("b.wav"), dir.join("mix.wav"));
    tone(&a, 0.3);
    tone(&b, 0.1);
    let render = run(&[
        "render",
        a.to_str().unwrap(),
        b.to_str().unwrap(),
        "--output",
        out.to_str().unwrap(),
    ]);
    assert!(render.status.success(), "{}", text(&render));
    assert!(std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) > 1000);
    let same = run(&["compare", a.to_str().unwrap(), a.to_str().unwrap()]);
    assert!(same.status.success(), "{}", text(&same));
    assert!(text(&same).contains("Identical"));
    let different = run(&["compare", a.to_str().unwrap(), b.to_str().unwrap()]);
    assert!(!text(&different).contains("Identical"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_dummy_devices_are_listed() {
    let devices = run(&["devices", "--backend", "dummy"]);
    assert!(devices.status.success(), "{}", text(&devices));
    assert!(run(&["diagnose"]).status.success());
}

#[test]
fn keys_are_made() {
    let keys = run(&["license", "keygen"]);
    assert!(keys.status.success());
    let out = text(&keys);
    assert!(out.contains("secret ") && out.contains("public "), "{out}");
}

#[test]
fn the_test_plugin_is_scanned_in_its_own_process() {
    let file =
        audiostrada_test_plugin::built_library().expect("the test plugin is built with the tests");
    let scan = run(&["plugin-scan", "clap", file.to_str().unwrap()]);
    assert!(scan.status.success(), "{}", text(&scan));
    assert!(
        text(&scan).contains("com.audiostrada.test-gain"),
        "{}",
        text(&scan)
    );
}

#[test]
fn the_mcp_server_answers_on_stdio() {
    let mut child = program()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the server starts");
    let mut stdin = child.stdin.take().expect("its input");
    for message in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"inspect_project","arguments":{}}}"#,
    ] {
        writeln!(stdin, "{message}").expect("sent");
    }
    drop(stdin);
    let output = child.wait_with_output().expect("it ends with its input");
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        out.contains("\"id\":2") && out.contains("inspect_project"),
        "{out}"
    );
    assert!(out.contains("\"id\":3"), "{out}");
}

#[test]
fn a_license_issued_checks_against_its_key_alone() {
    let dir = folder("license");
    let keys = |out: &str, name: &str| {
        let line = out.lines().find_map(|l| l.strip_prefix(name));
        line.expect("a key").trim().to_owned()
    };
    let (ours, other) = (
        text(&run(&["license", "keygen"])),
        text(&run(&["license", "keygen"])),
    );
    let secret = dir.join("secret");
    std::fs::write(&secret, keys(&ours, "secret ")).expect("written");
    let issued = program()
        .args(["license", "issue", "--secret-file"])
        .arg(&secret)
        .args(["--name", "Ada", "--email", "ada@example.com"])
        .args(["--until", "2027-11-01", "--commercial"])
        .output()
        .expect("the program runs");
    assert!(issued.status.success(), "{}", text(&issued));
    let file = dir.join("license");
    std::fs::write(&file, &issued.stdout).expect("written");
    let file = file.to_str().unwrap();
    let checked = run(&["license", "check", file, "--key", &keys(&ours, "public ")]);
    assert!(checked.status.success(), "{}", text(&checked));
    for held in ["Ada", "ada@example.com", "2027-11-01", "Commercial"] {
        assert!(text(&checked).contains(held), "{held}: {}", text(&checked));
    }
    let refused = run(&["license", "check", file, "--key", &keys(&other, "public ")]);
    assert!(!refused.status.success());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_project_renders_with_its_mix_and_says_what_is_missing() {
    let dir = folder("project");
    let (wav, song, out) = (
        dir.join("a.wav"),
        dir.join("song.strada"),
        dir.join("mix.wav"),
    );
    tone(&wav, 0.4);
    let mut child = program()
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the server starts");
    let mut input = child.stdin.take().expect("its input");
    for (id, (name, arguments)) in [
        ("import_audio", format!(r#"{{"paths":[{wav:?}]}}"#)),
        ("set_track", r#"{"track":"a","gain_db":-6.0}"#.to_owned()),
        ("save_project", format!(r#"{{"path":{song:?}}}"#)),
    ]
    .iter()
    .enumerate()
    {
        writeln!(
            input,
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{name}","arguments":{arguments}}}}}"#
        )
        .expect("sent");
    }
    drop(input);
    let said = child.wait_with_output().expect("it ends");
    assert!(song.exists(), "{}", text(&said));
    let render = || {
        run(&[
            "render",
            song.to_str().unwrap(),
            "--output",
            out.to_str().unwrap(),
        ])
    };
    let done = render();
    assert!(done.status.success(), "{}", text(&done));
    let mix = audiostrada_media::load(&out).expect("the mix");
    let peak = mix.channel(0).iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!((peak - 0.2).abs() < 0.01, "{peak}");

    // The same song without its sound.
    for entry in walk(&dir) {
        if entry.extension().is_some_and(|e| e == "wav") {
            std::fs::remove_file(entry).expect("removed");
        }
    }
    let missing = text(&render());
    assert!(missing.contains("Missing media"), "{missing}");
    std::fs::write(&song, "not a project").expect("written");
    let broken = render();
    assert!(!broken.status.success());
    assert!(text(&broken).contains("cannot open"), "{}", text(&broken));
    let _ = std::fs::remove_dir_all(dir);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).expect("a folder").flatten();
    let (dirs, mut files): (Vec<_>, Vec<_>) = entries.map(|e| e.path()).partition(|p| p.is_dir());
    files.extend(dirs.iter().flat_map(|d| walk(d)));
    files
}

#[test]
fn sound_commands_run_on_the_dummy_backend() {
    let dir = folder("sound");
    let wav = dir.join("a.wav");
    tone(&wav, 0.4);
    let on_dummy = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["--backend", "dummy", "--seconds", "0.4"]);
        let output = run(&all);
        assert!(output.status.success(), "{args:?}: {}", text(&output));
        text(&output)
    };
    let played = on_dummy(&["play", wav.to_str().unwrap(), "--loop"]);
    assert!(played.contains("/ 00:00.500"), "{played}");
    on_dummy(&["tone", "--freq", "1000"]);
    on_dummy(&["monitor"]);
    // Nothing plugged from the output to the input.
    let heard = on_dummy(&["latency"]);
    assert!(heard.contains("No impulse detected"), "{heard}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preferences_that_cannot_be_read_are_replaced_by_the_defaults() {
    let dir = folder("prefs");
    let config = dir.join("config/audiostrada");
    std::fs::create_dir_all(&config).expect("a folder");
    std::fs::write(config.join("preferences.toml"), "not = [toml").expect("written");
    let wav = dir.join("a.wav");
    tone(&wav, 0.4);
    let done = program()
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .args(["render", "a.wav", "--output", "mix.wav"])
        .current_dir(&dir)
        .output()
        .expect("the program runs");
    assert!(done.status.success(), "{}", text(&done));
    if cfg!(target_os = "linux") {
        assert!(
            text(&done).contains("invalid preferences"),
            "{}",
            text(&done)
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
