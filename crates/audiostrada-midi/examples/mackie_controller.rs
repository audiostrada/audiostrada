//! A Mackie Control surface without the hardware, on virtual MIDI ports (Linux and macOS): plays
//! the moves typed and shows what AudioStrada answers.
//!
//! `cargo run -p audiostrada-midi --example mackie_controller`, then choose "Simulated MCU" in
//! Preferences, MIDI. With `-- extension` it is an extension unit, "Simulated XT", to run beside.

#[cfg(not(unix))]
fn main() {
    eprintln!("Virtual MIDI ports need Linux or macOS.");
}

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    unix::run()
}

#[cfg(unix)]
mod unix {
    use std::io::BufRead;
    use std::sync::{Arc, Mutex};

    use audiostrada_midi::mackie::{
        self, CELL, DIGITS, FADER_MAX, FADERS, LINES, MASTER, STRIPS, button,
    };
    use midir::os::unix::{VirtualInput, VirtualOutput};
    use midir::{MidiInput, MidiOutput};

    fn name() -> &'static str {
        match std::env::args().any(|a| a == "extension") {
            true => "Simulated XT",
            false => "Simulated MCU",
        }
    }

    const HELP: &str = "\
touch N, release N   a hand on fader N (1 to 8, 9 for the master)
fader N P            fader N to P percent of its travel
turn N S             encoder N by S steps (negative: left)
arm, solo, mute, select or push N   a button of strip N
play stop record rewind forward cycle click marker save undo bank+ bank- channel+ channel-
pan sends plugins eq instrument   what the encoders set
flip                 faders and encoders trade places
up down left right zoom scrub f1 ... f8
read write trim touch-mode latch
all midi inputs audio instruments aux buses user   the tracks shown
hold B, let B        a button kept down, such as shift, then let go
time                 the position in time or in beats
jog S, shift-jog S   the wheel by S steps
show, quit";

    const STRIP_BUTTONS: [(&str, u8); 5] = [
        ("arm", button::ARM),
        ("solo", button::SOLO),
        ("mute", button::MUTE),
        ("select", button::SELECT),
        ("push", button::ENCODER),
    ];
    const BUTTONS: [(&str, u8); 49] = [
        ("time", button::TIME_BEATS),
        ("play", button::PLAY),
        ("stop", button::STOP),
        ("record", button::RECORD),
        ("rewind", button::REWIND),
        ("forward", button::FORWARD),
        ("cycle", button::CYCLE),
        ("click", button::CLICK),
        ("marker", button::MARKER),
        ("save", button::SAVE),
        ("undo", button::UNDO),
        ("bank+", button::BANK_RIGHT),
        ("bank-", button::BANK_LEFT),
        ("channel+", button::CHANNEL_RIGHT),
        ("channel-", button::CHANNEL_LEFT),
        ("shift", button::SHIFT),
        ("pan", button::PAN),
        ("sends", button::SENDS),
        ("plugins", button::PLUGINS),
        ("eq", button::EQ),
        ("instrument", button::INSTRUMENT),
        ("flip", button::FLIP),
        ("up", button::UP),
        ("down", button::DOWN),
        ("left", button::LEFT),
        ("right", button::RIGHT),
        ("zoom", button::ZOOM),
        ("scrub", button::SCRUB),
        ("read", button::READ),
        ("write", button::WRITE),
        ("trim", button::TRIM),
        ("touch-mode", button::TOUCH_MODE),
        ("latch", button::LATCH),
        ("all", button::VIEW_ALL),
        ("midi", button::VIEW_MIDI),
        ("inputs", button::VIEW_INPUTS),
        ("audio", button::VIEW_AUDIO),
        ("instruments", button::VIEW_INSTRUMENTS),
        ("aux", button::VIEW_AUX),
        ("buses", button::VIEW_BUSES),
        ("user", button::VIEW_USER),
        ("f1", button::F1),
        ("f2", button::F1 + 1),
        ("f3", button::F1 + 2),
        ("f4", button::F1 + 3),
        ("f5", button::F1 + 4),
        ("f6", button::F1 + 5),
        ("f7", button::F1 + 6),
        ("f8", button::F1 + 7),
    ];

    /// The surface as a user would see it.
    struct Panel {
        faders: [u16; FADERS],
        lights: [bool; 128],
        rings: [u8; STRIPS],
        text: [u8; LINES * STRIPS * CELL],
        /// Highest since shown last: they fall fast.
        meters: [u8; STRIPS],
        overloads: [bool; STRIPS],
        digits: [u8; DIGITS],
        assignment: [u8; 2],
        connected: bool,
    }

    impl Panel {
        fn receive(&mut self, message: &[u8]) {
            self.connected = true;
            match *message {
                [status @ 0xE0..=0xE8, low, high] => {
                    self.faders[usize::from(status & 0x0F)] = u16::from(high) << 7 | u16::from(low);
                }
                [0x90, note, velocity] => self.lights[usize::from(note & 0x7F)] = velocity > 0,
                [0xB0, cc @ 0x30..=0x37, value] => self.rings[usize::from(cc - 0x30)] = value,
                [0xB0, cc @ 0x40..=0x49, figure] => {
                    self.digits[DIGITS - 1 - usize::from(cc - 0x40)] = figure;
                }
                [0xB0, cc @ 0x4A..=0x4B, shape] => {
                    let letter = if shape < 0x20 { shape + b'@' } else { shape };
                    self.assignment[usize::from(0x4B - cc)] = letter;
                }
                [0xD0, value] => {
                    let strip = usize::from(value >> 4) % STRIPS;
                    match value & 0x0F {
                        0x0E => self.overloads[strip] = true,
                        0x0F => self.overloads[strip] = false,
                        step => self.meters[strip] = self.meters[strip].max(step),
                    }
                }
                [0xF0, 0, 0, 0x66, _, 0x12, at, ref text @ .., 0xF7] => {
                    for (to, from) in self.text.iter_mut().skip(usize::from(at)).zip(text) {
                        *to = *from;
                    }
                }
                _ => {}
            }
        }

        fn show(&mut self) {
            if !self.connected {
                println!(
                    "  Nothing received yet: start AudioStrada, then choose \"{}\" in \
                     Preferences, MIDI, Control surface.",
                    name()
                );
                return;
            }
            println!(
                "  [{}] position {}",
                String::from_utf8_lossy(&self.assignment),
                String::from_utf8_lossy(&self.digits)
            );
            for line in self.text.chunks(STRIPS * CELL) {
                println!("  {}", String::from_utf8_lossy(line));
            }
            let row = |cell: &dyn Fn(usize) -> String| {
                let cells: String = (0..STRIPS).map(|i| format!("{:<7}", cell(i))).collect();
                println!("  {cells}");
            };
            row(&|i| format!("({})", self.rings[i] & 0x0F));
            row(&|i| {
                let marks = [(0, 'R'), (1, 'S'), (2, 'M'), (3, '*')];
                let lit = |&(b, mark): &(usize, char)| {
                    let button = usize::from(STRIP_BUTTONS[b].1) + i;
                    if self.lights[button] { mark } else { '.' }
                };
                marks.iter().map(lit).collect()
            });
            let percent = |i: usize| {
                let part = f32::from(self.faders[i]) / f32::from(FADER_MAX);
                format!("{:.1}%", part * 100.0)
            };
            row(&percent);
            row(&|i| {
                let over = if self.overloads[i] { "!" } else { "" };
                format!("|{}{over}", self.meters[i])
            });
            let lit = BUTTONS.iter().filter(|b| self.lights[usize::from(b.1)]);
            let lit: Vec<&str> = lit.map(|b| b.0).collect();
            println!("  master {}, lit: {}", percent(MASTER), lit.join(" "));
            self.meters = [0; STRIPS];
        }
    }

    fn turn(steps: i32) -> u8 {
        let sign = if steps < 0 { 0x40 } else { 0 };
        sign | steps.unsigned_abs().min(63) as u8
    }

    /// The messages of a move typed; `None` when it is not one.
    fn moves(words: &[&str]) -> Option<Vec<Vec<u8>>> {
        let press = |b: u8| vec![vec![0x90, b, 0x7F], vec![0x90, b, 0]];
        let name = *words.first()?;
        if let Some((_, b)) = BUTTONS.iter().find(|b| b.0 == name) {
            return Some(press(*b));
        }
        if let "hold" | "let" = name {
            let button = BUTTONS.iter().find(|b| Some(&b.0) == words.get(1))?.1;
            return Some(vec![vec![
                0x90,
                button,
                if name == "hold" { 0x7F } else { 0 },
            ]]);
        }
        if let "jog" | "shift-jog" = name {
            let wheel = vec![0xB0, 0x3C, turn(words.get(1)?.parse().ok()?)];
            let shift = |down| vec![0x90, button::SHIFT, if down { 0x7F } else { 0 }];
            return Some(match name {
                "jog" => vec![wheel],
                _ => vec![shift(true), wheel, shift(false)],
            });
        }
        let place = words.get(1)?.parse::<u8>().ok()?.checked_sub(1)?;
        if usize::from(place) >= FADERS {
            return None;
        }
        let amount = words.get(2).and_then(|w| w.parse::<f32>().ok());
        match name {
            "touch" => return Some(vec![vec![0x90, button::TOUCH + place, 0x7F]]),
            "release" => return Some(vec![vec![0x90, button::TOUCH + place, 0]]),
            "fader" => {
                let position = (amount? / 100.0).clamp(0.0, 1.0) * f32::from(FADER_MAX);
                return Some(vec![mackie::fader(usize::from(place), position as u16)]);
            }
            _ if usize::from(place) >= STRIPS => return None,
            _ => {}
        }
        if name == "turn" {
            return Some(vec![vec![0xB0, 0x10 + place, turn(amount? as i32)]]);
        }
        let row = STRIP_BUTTONS.iter().find(|b| b.0 == name)?.1;
        Some(press(row + place))
    }

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let panel = Arc::new(Mutex::new(Panel {
            faders: [0; FADERS],
            lights: [false; 128],
            rings: [0; STRIPS],
            text: [b' '; LINES * STRIPS * CELL],
            meters: [0; STRIPS],
            overloads: [false; STRIPS],
            digits: [b' '; DIGITS],
            assignment: [b' '; 2],
            connected: false,
        }));
        let shown = Arc::clone(&panel);
        let receive = move |_, message: &[u8], _: &mut ()| {
            if let Ok(mut panel) = shown.lock() {
                panel.receive(message);
            }
        };
        let _input = MidiInput::new(name())?
            .create_virtual("port", receive, ())
            .map_err(|e| e.to_string())?;
        let mut out = MidiOutput::new(name())?
            .create_virtual("port")
            .map_err(|e| e.to_string())?;
        println!("{HELP}");
        for line in std::io::stdin().lock().lines() {
            let line = line?;
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.first() {
                Some(&"quit") => break,
                None | Some(&"show") => {}
                _ => match moves(&words) {
                    Some(messages) => {
                        for message in messages {
                            out.send(&message)?;
                        }
                    }
                    None => println!("{HELP}"),
                },
            }
            // The time for AudioStrada to answer.
            std::thread::sleep(std::time::Duration::from_millis(400));
            if let Ok(mut panel) = panel.lock() {
                panel.show();
            }
        }
        Ok(())
    }
}
