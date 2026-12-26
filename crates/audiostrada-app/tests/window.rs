//! The application's window, on a screen of its own: set `AUDIOSTRADA_TEST_X11_KEYS`, on a
//! display with nobody in front (Xvfb, a headless GNOME Shell).
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use audiostrada_media::{AudioData, write_wav};

/// The user's folders for one test, its preferences on the backend without a sound card.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Option<Self> {
        if std::env::var_os("AUDIOSTRADA_TEST_X11_KEYS").is_none() {
            eprintln!("skipped: no display for the tests");
            return None;
        }
        let dir = audiostrada_core::scratch::dir(&format!("window-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        let config = dir.join("config/audiostrada");
        std::fs::create_dir_all(&config).expect("a temporary folder");
        let settings = "[audio]\nbackend = \"dummy\"\n\n[ui]\ncheck_updates = false\n";
        std::fs::write(config.join("preferences.toml"), settings).expect("written");
        let tone = (0..48_000).map(|i| (i as f32 * 0.03).sin() * 0.4).collect();
        write_wav(&dir.join("tone.wav"), &AudioData::new(vec![tone], 48_000)).expect("written");
        Some(Self(dir))
    }

    /// Runs the window with `env` until it closes by itself; what it prints.
    fn shows(&self, args: &[&str], env: &[(&str, &str)]) -> String {
        let mut window = self
            .program(args)
            .envs(env.iter().copied())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the window opens");
        assert!(finished(&mut window));
        let said = window.wait_with_output().expect("what it says").stderr;
        String::from_utf8_lossy(&said).into_owned()
    }

    fn picture(&self) -> (usize, usize, usize) {
        picture(&self.0.join("out.ppm"))
    }

    fn program(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_audiostrada"));
        command
            .args(args)
            .current_dir(&self.0)
            .env("AUDIOSTRADA_LOG", "warn")
            .env("AUDIOSTRADA_NO_REALTIME", "1")
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("XDG_STATE_HOME", self.0.join("state"));
        command
    }
}

fn finished(child: &mut Child) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if let Some(status) = child.try_wait().expect("the program") {
            return status.success();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    panic!("the window stays open");
}

/// The picture's size and how many colors it holds.
fn picture(path: &std::path::Path) -> (usize, usize, usize) {
    let bytes = std::fs::read(path).expect("the picture");
    let header: Vec<&[u8]> = bytes.splitn(4, |b| b.is_ascii_whitespace()).collect();
    assert_eq!(header[0], b"P6");
    let size = |b: &[u8]| -> usize {
        let text = std::str::from_utf8(b).expect("a number");
        text.parse().expect("a number")
    };
    let (width, height) = (size(header[1]), size(header[2]));
    let pixels = &bytes[bytes.len() - width * height * 3..];
    let colors: std::collections::HashSet<&[u8]> = pixels.chunks(3).collect();
    (width, height, colors.len())
}

#[test]
fn the_window_draws_a_song_then_closes() {
    let Some(home) = Home::new("picture") else {
        return;
    };
    let mut window = home.program(&["tone.wav"]);
    let mut window = window
        .env("AUDIOSTRADA_SCREENSHOT", home.0.join("out.ppm"))
        .spawn()
        .expect("the window opens");
    assert!(finished(&mut window));
    let (width, height, colors) = picture(&home.0.join("out.ppm"));
    assert!(width > 600 && height > 400, "{width} x {height}");
    assert!(colors > 100, "{colors} colors");
    let _ = std::fs::remove_dir_all(&home.0);
}

#[test]
fn a_window_over_the_main_one_is_pictured_alone() {
    let Some(home) = Home::new("dialog") else {
        return;
    };
    let shot = [
        ("AUDIOSTRADA_SCREENSHOT", "out.ppm"),
        ("AUDIOSTRADA_SCREENSHOT_ACTION", "Preferences"),
        ("AUDIOSTRADA_SCREENSHOT_WINDOW", "1"),
        ("AUDIOSTRADA_SCREENSHOT_FRAME", "60"),
        ("AUDIOSTRADA_WINDOW_SIZE", "1400x900"),
    ];
    home.shows(&["tone.wav"], &shot);
    let (width, height, colors) = home.picture();
    assert!(width < 1300 && height < 900, "{width} x {height}");
    assert!(width > 300 && colors > 20, "{width}, {colors} colors");
    // A click opens the menu under it, on top of everything.
    let menu = [
        ("AUDIOSTRADA_SCREENSHOT", "out.ppm"),
        ("AUDIOSTRADA_SCREENSHOT_WINDOW", "1"),
        ("AUDIOSTRADA_SCREENSHOT_FRAME", "60"),
        ("AUDIOSTRADA_SCREENSHOT_CLICK", "5, 5"),
    ];
    home.shows(&["tone.wav"], &menu);
    assert!(home.picture().0 < width);
    let _ = std::fs::remove_dir_all(&home.0);
}

#[test]
fn the_instruments_are_pictured_as_asked() {
    let Some(home) = Home::new("instruments") else {
        return;
    };
    let drums = [
        ("AUDIOSTRADA_SCREENSHOT_DRUMS", "out.ppm"),
        ("AUDIOSTRADA_SCREENSHOT_VIEW", "pattern"),
        ("AUDIOSTRADA_WINDOW_SIZE", "1600x1000"),
    ];
    home.shows(&[], &drums);
    let (width, _, colors) = home.picture();
    assert!(width > 600 && colors > 100, "{width}, {colors} colors");
    // The synth has a window of its own, which the main one's picture does not show.
    let synth = [
        ("AUDIOSTRADA_SCREENSHOT_SYNTH", "1"),
        ("AUDIOSTRADA_SCREENSHOT_VIEW", "filter"),
        ("AUDIOSTRADA_SCREENSHOT", "out.ppm"),
        ("AUDIOSTRADA_SCREENSHOT_FRAME", "80"),
    ];
    home.shows(&[], &synth);
    assert!(home.picture().2 > 100);
    let _ = std::fs::remove_dir_all(&home.0);
}

#[test]
fn a_script_is_played_and_filmed_with_the_panels_in_their_windows() {
    let Some(home) = Home::new("film") else {
        return;
    };
    let script = r#"[
        {"t": 0.0, "action": "DetachMixer"},
        {"t": 0.4, "to": [300, 300], "dur": 0.3},
        {"t": 0.8, "click": true, "mods": "ctrl"},
        {"t": 1.0, "action": "Preferences"},
        {"t": 1.6, "down": true}, {"t": 1.7, "up": true, "double": true}
    ]"#;
    std::fs::write(home.0.join("script.json"), script).expect("written");
    let film = [
        ("AUDIOSTRADA_RECORD", "out.ppm"),
        ("AUDIOSTRADA_RECORD_SCRIPT", "script.json"),
        ("AUDIOSTRADA_RECORD_AFTER", "1.5"),
        ("AUDIOSTRADA_RECORD_SECONDS", "2.5"),
        ("AUDIOSTRADA_RECORD_FPS", "10"),
        ("AUDIOSTRADA_RECORD_RECT", "0,0,320,200"),
        ("AUDIOSTRADA_FRAME_STATS", "1"),
    ];
    let said = home.shows(&["tone.wav"], &film);
    assert!(
        said.contains("frames ") && said.contains("asked by"),
        "{said}"
    );
    let film = std::fs::read(home.0.join("out.ppm")).expect("the film");
    let frame = 320 * 200 * 3 + b"P6\n320 200\n255\n".len();
    assert_eq!(film.len() % frame, 0, "whole frames");
    assert!(
        (15..=27).contains(&(film.len() / frame)),
        "{}",
        film.len() / frame
    );
    let _ = std::fs::remove_dir_all(&home.0);
}

/// A free port for the window to listen on.
fn free_port() -> String {
    let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr());
    port.expect("a free port").port().to_string()
}

/// Sends `calls` to the window listening on `port`, as an agent does; the answers.
fn agent(home: &Home, port: &str, calls: &[&str]) -> String {
    let start = Instant::now();
    while std::net::TcpStream::connect(format!("127.0.0.1:{port}")).is_err() {
        assert!(start.elapsed() < Duration::from_secs(60), "no window");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut agent = home
        .program(&["mcp", "--connect", port])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the agent starts");
    let mut input = agent.stdin.take().expect("its input");
    for (id, call) in calls.iter().enumerate() {
        let method = r#""method":"tools/call""#;
        writeln!(
            input,
            r#"{{"jsonrpc":"2.0","id":{id},{method},"params":{call}}}"#
        )
        .expect("sent");
    }
    drop(input);
    let output = agent.wait_with_output().expect("the agent ends");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn an_agent_drives_the_window_through_its_port() {
    let Some(home) = Home::new("control") else {
        return;
    };
    let port = free_port();
    let mut window = home
        .program(&["--control", &port, "tone.wav"])
        .spawn()
        .expect("the window opens");
    let save = format!(
        r#"{{"name":"save_project","arguments":{{"path":{:?}}}}}"#,
        home.0.join("Song.strada")
    );
    let calls = [
        r#"{"name":"set_track","arguments":{"track":"tone","name":"Driven"}}"#,
        r#"{"name":"inspect_project","arguments":{}}"#,
        &save,
        r#"{"name":"run_action","arguments":{"name":"Quit"}}"#,
    ];
    let said = agent(&home, &port, &calls);
    assert!(said.contains("Driven"), "{said}");
    assert!(finished(&mut window));
    let _ = std::fs::remove_dir_all(&home.0);
}

#[test]
fn the_editor_of_an_effect_an_agent_adds_is_pictured() {
    let Some(home) = Home::new("effect") else {
        return;
    };
    let port = free_port();
    let mut window = home
        .program(&["--control", &port, "tone.wav"])
        .env("AUDIOSTRADA_SCREENSHOT_EFFECT", "out.ppm")
        .env("AUDIOSTRADA_SCREENSHOT_ID", "reverb")
        .env("AUDIOSTRADA_SCREENSHOT_TRACK", "tone")
        .env("AUDIOSTRADA_WINDOW_SIZE", "1600x1000")
        .spawn()
        .expect("the window opens");
    // Only an effect added once the window is drawn is pictured.
    agent(&home, &port, &[]);
    std::thread::sleep(Duration::from_secs(2));
    let add = r#"{"name":"add_insert","arguments":{"track":"tone","effect":"reverb"}}"#;
    let said = agent(&home, &port, &[add]);
    assert!(said.contains(r#""isError":false"#), "{said}");
    assert!(finished(&mut window));
    let (width, height, colors) = home.picture();
    assert!(width > 300 && width < 1500, "{width} x {height}");
    assert!(colors > 100, "{colors} colors");
    let _ = std::fs::remove_dir_all(&home.0);
}
