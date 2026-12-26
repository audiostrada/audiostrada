//! The helper as AudioStrada runs it: samples on its input, an MP3 on its output.

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn encode(args: &[&str], pcm: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_audiostrada-mp3"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the helper starts");
    // It may end without reading them, on a wrong rate.
    let _ = child.stdin.take().expect("its input").write_all(pcm);
    child.wait_with_output().expect("it ends")
}

fn second_of_tone() -> Vec<u8> {
    let sample = |i: u32| ((i as f32 * 0.05).sin() * 9000.0) as i16;
    (0..44_100)
        .flat_map(|i| [sample(i), sample(i)])
        .flat_map(i16::to_le_bytes)
        .collect()
}

#[test]
fn samples_come_out_as_an_mp3_at_320_kbps() {
    let output = encode(&["44100"], &second_of_tone());
    assert!(output.status.success());
    // A frame's sync word, then a second at 320 kbps.
    assert_eq!(output.stdout[0], 0xff);
    assert_eq!(output.stdout[1] & 0xe0, 0xe0);
    let kbps = output.stdout.len() * 8 / 1000;
    assert!((300..340).contains(&kbps), "{kbps}");
}

#[test]
fn a_missing_or_unknown_rate_is_an_error() {
    let usage = encode(&[], &[]);
    assert_eq!(usage.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&usage.stderr).contains("usage"));
    assert_eq!(encode(&["often"], &[]).status.code(), Some(2));
    let refused = encode(&["12345"], &second_of_tone());
    assert!(!refused.status.success() && !refused.stderr.is_empty());
}
