//! The Mackie Control protocol: what a control surface sends, and what lights it up and moves
//! its faders. Only messages here, no port: see [`crate::devices::ControlPort`].

/// Track strips of a unit; the master's fader comes after them.
pub const STRIPS: usize = 8;
/// The master's fader, among the faders.
pub const MASTER: usize = STRIPS;
/// Faders of a unit, the master's included.
pub const FADERS: usize = STRIPS + 1;
/// Characters of a strip on the display, and lines of the display.
pub const CELL: usize = 7;
pub const LINES: usize = 2;
/// Digits of the position display.
pub const DIGITS: usize = 10;
/// Highest step of a meter.
pub const METER_MAX: u8 = 12;
/// Highest position of a fader.
pub const FADER_MAX: u16 = 0x3FFF;

/// The unit answered when it does not say what it is: a Mackie Control Universal.
pub const DEFAULT_DEVICE: u8 = 0x14;

/// Buttons, by note number. Those of the strips are the first of eight.
pub mod button {
    pub const ARM: u8 = 0x00;
    pub const SOLO: u8 = 0x08;
    pub const MUTE: u8 = 0x10;
    pub const SELECT: u8 = 0x18;
    /// An encoder pressed.
    pub const ENCODER: u8 = 0x20;
    pub const BANK_LEFT: u8 = 0x2E;
    pub const BANK_RIGHT: u8 = 0x2F;
    pub const CHANNEL_LEFT: u8 = 0x30;
    pub const CHANNEL_RIGHT: u8 = 0x31;
    /// The position shown in time or in beats.
    pub const TIME_BEATS: u8 = 0x35;
    pub const SHIFT: u8 = 0x46;
    pub const SAVE: u8 = 0x50;
    pub const UNDO: u8 = 0x51;
    pub const MARKER: u8 = 0x54;
    pub const CYCLE: u8 = 0x56;
    pub const CLICK: u8 = 0x59;
    pub const REWIND: u8 = 0x5B;
    pub const FORWARD: u8 = 0x5C;
    pub const STOP: u8 = 0x5D;
    pub const PLAY: u8 = 0x5E;
    pub const RECORD: u8 = 0x5F;
    /// A fader touched, the master's after the strips'.
    pub const TOUCH: u8 = 0x68;
    /// Lights only, beside the position display.
    pub const TIME_LIGHT: u8 = 0x71;
    pub const BEATS_LIGHT: u8 = 0x72;
}

const ENCODER_CC: u8 = 0x10;
const RING_CC: u8 = 0x30;
const JOG_CC: u8 = 0x3C;
/// The last digit of the position; the others follow, leftwards.
const DIGIT_CC: u8 = 0x40;
const HEADER: [u8; 4] = [0xF0, 0x00, 0x00, 0x66];

/// What a surface tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// A fader moved, to 0..=[`FADER_MAX`].
    Fader {
        fader: usize,
        position: u16,
    },
    Touch {
        fader: usize,
        down: bool,
    },
    /// An encoder turned, by this many steps (clockwise is positive).
    Encoder {
        strip: usize,
        steps: i32,
    },
    /// The jog wheel turned, by this many steps.
    Jog {
        steps: i32,
    },
    Button {
        button: u8,
        down: bool,
    },
    /// The unit was switched on, or answers the query: it shows nothing yet.
    Ready {
        device: u8,
    },
}

/// Reads a message; `None` for those AudioStrada does not use.
pub fn decode(message: &[u8]) -> Option<Input> {
    match *message {
        [status @ 0xE0..=0xE8, low, high] => Some(Input::Fader {
            fader: usize::from(status & 0x0F),
            position: u16::from(high & 0x7F) << 7 | u16::from(low & 0x7F),
        }),
        // Pressed at 127, released at 0, as a note on or a note off.
        [status @ (0x80 | 0x90), note, velocity] => {
            let down = status == 0x90 && velocity >= 0x40;
            let touch = button::TOUCH..button::TOUCH + FADERS as u8;
            Some(if touch.contains(&note) {
                Input::Touch {
                    fader: usize::from(note - button::TOUCH),
                    down,
                }
            } else {
                Input::Button { button: note, down }
            })
        }
        [0xB0, cc, value] if (ENCODER_CC..ENCODER_CC + STRIPS as u8).contains(&cc) => {
            Some(Input::Encoder {
                strip: usize::from(cc - ENCODER_CC),
                steps: turned(value),
            })
        }
        [0xB0, JOG_CC, value] => Some(Input::Jog {
            steps: turned(value),
        }),
        // 0x06 is what the X-Touch Compact says when it is ready.
        [0xF0, 0x00, 0x00, 0x66, device, 0x01 | 0x06, ..] => Some(Input::Ready { device }),
        _ => None,
    }
}

/// Steps of an encoder or of the wheel: bit 6 is the direction, and some units send no step where
/// they mean one.
fn turned(value: u8) -> i32 {
    let steps = i32::from(value & 0x3F).max(1);
    if value & 0x40 == 0 { steps } else { -steps }
}

/// Moves a fader.
pub fn fader(fader: usize, position: u16) -> Vec<u8> {
    let position = position.min(FADER_MAX);
    vec![
        0xE0 | (fader as u8 & 0x0F),
        (position & 0x7F) as u8,
        (position >> 7) as u8,
    ]
}

pub fn light(button: u8, on: bool) -> Vec<u8> {
    vec![0x90, button, if on { 0x7F } else { 0 }]
}

/// The lights around an encoder, for a pan of -1 to 1 shown from the center; `None` is dark.
pub fn ring(strip: usize, pan: Option<f32>) -> Vec<u8> {
    const FROM_CENTER: u8 = 1 << 4;
    const CENTER_LIGHT: u8 = 1 << 6;
    let value = pan.map_or(0, |pan| {
        let place = 1 + ((pan.clamp(-1.0, 1.0) + 1.0) * 5.0).round() as u8;
        let center = if pan.abs() < 0.005 { CENTER_LIGHT } else { 0 };
        FROM_CENTER | center | place
    });
    vec![0xB0, RING_CC + strip as u8, value]
}

/// A whole line of the display, `cells` being the strips' texts.
pub fn display(device: u8, line: usize, cells: &[String; STRIPS]) -> Vec<u8> {
    let mut message = HEADER.to_vec();
    message.extend([device, 0x12, (line * STRIPS * CELL) as u8]);
    for cell in cells {
        // The last character separates the strips.
        let text = cell.chars().map(ascii).chain(std::iter::repeat(b' '));
        message.extend(text.take(CELL - 1));
        message.push(b' ');
    }
    message.push(0xF7);
    message
}

/// Has a strip show its level: its signal light, its peaks and its meter on the display.
pub fn meter_on(device: u8, strip: usize) -> Vec<u8> {
    let mut message = HEADER.to_vec();
    message.extend([device, 0x20, strip as u8, 0x07, 0xF7]);
    message
}

/// Has the display draw the meters upright beside the names, not over its second line.
pub fn upright_meters(device: u8) -> Vec<u8> {
    let mut message = HEADER.to_vec();
    message.extend([device, 0x21, 0x01, 0xF7]);
    message
}

/// The level of a strip, 0 to [`METER_MAX`].
pub fn meter(strip: usize, step: u8) -> Vec<u8> {
    vec![0xD0, (strip as u8) << 4 | step.min(METER_MAX)]
}

/// The overload light of a strip.
pub fn overload(strip: usize, on: bool) -> Vec<u8> {
    vec![0xD0, (strip as u8) << 4 | if on { 0x0E } else { 0x0F }]
}

/// A digit of the position display, counted from the left: a figure or a space.
pub fn digit(place: usize, figure: u8) -> Vec<u8> {
    let figure = if figure.is_ascii_digit() {
        figure
    } else {
        b' '
    };
    vec![0xB0, DIGIT_CC + (DIGITS - 1 - place) as u8, figure]
}

/// Asks the unit whether it is there; it answers [`Input::Ready`].
pub fn query(device: u8) -> Vec<u8> {
    let mut message = HEADER.to_vec();
    message.extend([device, 0x00, 0xF7]);
    message
}

/// The displays only have ASCII.
fn ascii(c: char) -> u8 {
    match c {
        ' '..='~' => c as u8,
        'À'..='Å' => b'A',
        'Ç' => b'C',
        'È'..='Ë' => b'E',
        'Ì'..='Ï' => b'I',
        'Ñ' => b'N',
        'Ò'..='Ö' => b'O',
        'Ù'..='Ü' => b'U',
        'à'..='å' => b'a',
        'ç' => b'c',
        'è'..='ë' => b'e',
        'ì'..='ï' => b'i',
        'ñ' => b'n',
        'ò'..='ö' => b'o',
        'ù'..='ü' => b'u',
        'ÿ' => b'y',
        'œ' => b'o',
        '\u{2018}' | '\u{2019}' => b'\'',
        '\u{2013}' | '\u{2014}' => b'-',
        _ => b'_',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_surface_is_understood() {
        let fader = |fader, position| Some(Input::Fader { fader, position });
        assert_eq!(decode(&[0xE0, 0, 0]), fader(0, 0));
        assert_eq!(decode(&[0xE8, 0x7F, 0x7F]), fader(MASTER, FADER_MAX));
        let touch = |fader, down| Some(Input::Touch { fader, down });
        assert_eq!(decode(&[0x90, 0x68, 0x7F]), touch(0, true));
        assert_eq!(decode(&[0x90, 0x70, 0]), touch(MASTER, false));
        let press = |button, down| Some(Input::Button { button, down });
        assert_eq!(decode(&[0x90, 0x5E, 0x7F]), press(button::PLAY, true));
        assert_eq!(decode(&[0x80, 0x5E, 0x40]), press(button::PLAY, false));
        let turn = |strip, steps| Some(Input::Encoder { strip, steps });
        assert_eq!(decode(&[0xB0, 0x10, 0x03]), turn(0, 3));
        assert_eq!(decode(&[0xB0, 0x17, 0x42]), turn(7, -2));
        assert_eq!(decode(&[0xB0, 0x10, 0x40]), turn(0, -1));
        assert_eq!(decode(&[0xB0, 0x3C, 0x01]), Some(Input::Jog { steps: 1 }));
        assert_eq!(decode(&[0xB0, 0x3C, 0x43]), Some(Input::Jog { steps: -3 }));
        let ready = [0xF0, 0, 0, 0x66, 0x15, 0x01, 1, 2, 3, 0xF7];
        assert_eq!(decode(&ready), Some(Input::Ready { device: 0x15 }));
    }

    #[test]
    fn other_messages_are_left_alone() {
        for message in [
            &[][..],
            &[0xE9, 0, 0],
            &[0xB0, 0x07, 100],
            &[0x91, 0x5E, 0x7F],
            &[0xF0, 0, 0, 0x66, 0x14],
            &[0xF0, 0, 0x20, 0x32, 0x14, 0x01, 0xF7],
            &[0xF8],
        ] {
            assert_eq!(decode(message), None, "{message:02X?}");
        }
    }

    #[test]
    fn a_fader_position_comes_back_whole() {
        for position in [0, 1, 127, 128, 9_000, FADER_MAX] {
            assert_eq!(
                decode(&fader(3, position)),
                Some(Input::Fader { fader: 3, position })
            );
        }
    }

    #[test]
    fn meters_and_digits_have_their_own_place() {
        let upright = [0xF0, 0, 0, 0x66, 0x14, 0x21, 1, 0xF7];
        assert_eq!(upright_meters(0x14), upright);
        assert_eq!(meter(2, 5), [0xD0, 0x25]);
        assert_eq!(meter(7, 200), [0xD0, 0x7C]);
        assert_eq!(overload(1, true), [0xD0, 0x1E]);
        assert_eq!(overload(1, false), [0xD0, 0x1F]);
        assert_eq!(digit(0, b'7'), [0xB0, 0x49, 0x37]);
        assert_eq!(digit(9, b' '), [0xB0, 0x40, 0x20]);
    }

    #[test]
    fn the_ring_lights_from_the_center() {
        assert_eq!(ring(0, Some(-1.0)), [0xB0, 0x30, 0x11]);
        assert_eq!(ring(7, Some(1.0)), [0xB0, 0x37, 0x1B]);
        assert_eq!(ring(0, Some(0.0)), [0xB0, 0x30, 0x56]);
        assert_eq!(ring(0, None), [0xB0, 0x30, 0]);
    }

    #[test]
    fn a_line_of_the_display_holds_eight_names_in_ascii() {
        let mut cells: [String; STRIPS] = Default::default();
        cells[0] = "Réverbération".into();
        cells[7] = "鼓".into();
        let message = display(DEFAULT_DEVICE, 1, &cells);
        assert_eq!(message[..7], [0xF0, 0, 0, 0x66, 0x14, 0x12, 0x38]);
        let text = std::str::from_utf8(&message[7..message.len() - 1]).unwrap();
        assert_eq!(text.len(), 56);
        assert_eq!(&text[..7], "Reverb ");
        assert_eq!(&text[49..], "_      ");
        assert!(message[1..message.len() - 1].iter().all(|b| *b < 0x80));
    }
}
