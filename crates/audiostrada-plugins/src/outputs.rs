//! The outputs of a plugin besides its main one, whatever its format: named, in stereo pairs or
//! mono, their channels numbered in one row.

use serde::{Deserialize, Serialize};

/// Channels of the other outputs a plugin is heard on, at most.
pub const MAX_CHANNELS: usize = 64;

/// An output of a plugin besides its main one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDesc {
    pub name: String,
    /// Its first channel among those of all the other outputs.
    pub channel: u32,
    /// It takes the next channel too, for the right side.
    pub stereo: bool,
}

/// Channels `outputs` go up to.
pub fn channels(outputs: &[OutputDesc]) -> usize {
    outputs
        .last()
        .map_or(0, |o| o.channel as usize + 1 + usize::from(o.stereo))
}

/// The outputs of `buses` (name and channels each): a bus of more than two channels makes a
/// pair for each two.
pub(crate) fn of_buses(buses: impl Iterator<Item = (String, usize)>) -> Vec<OutputDesc> {
    let mut outputs = Vec::new();
    let mut channel = 0;
    for (index, (name, count)) in buses.enumerate() {
        let name = match name.trim() {
            "" => format!("Output {}", index + 2),
            name => name.to_owned(),
        };
        for first in (0..count).step_by(2) {
            let stereo = first + 1 < count;
            if channel + first + usize::from(stereo) >= MAX_CHANNELS {
                return outputs;
            }
            outputs.push(OutputDesc {
                name: match (count > 2, stereo) {
                    (false, _) => name.clone(),
                    (true, true) => format!("{name} {}-{}", first + 1, first + 2),
                    (true, false) => format!("{name} {}", first + 1),
                },
                channel: (channel + first) as u32,
                stereo,
            });
        }
        channel += count;
    }
    outputs
}

/// The outputs of a format giving one name per channel: those that read as the two sides of
/// one output are paired, and those the plugin says start a pair (`paired`).
pub(crate) fn of_channels(names: &[String], paired: impl Fn(usize) -> bool) -> Vec<OutputDesc> {
    let mut outputs = Vec::new();
    let mut at = 0;
    while at < names.len().min(MAX_CHANNELS) {
        let name = names[at].trim();
        let common = names.get(at + 1).and_then(|next| pair_name(name, next));
        let stereo = at + 1 < names.len().min(MAX_CHANNELS) && (common.is_some() || paired(at));
        outputs.push(OutputDesc {
            name: match common {
                Some(common) if stereo && !common.is_empty() => common,
                _ if !name.is_empty() => name.to_owned(),
                // Counted from the main pair, as plugins number them.
                _ if stereo => format!("Output {}-{}", at + 3, at + 4),
                _ => format!("Output {}", at + 3),
            },
            channel: at as u32,
            stereo,
        });
        at += 1 + usize::from(stereo);
    }
    outputs
}

/// Copies the block an output channel holds; false without one.
pub(crate) fn copy(buffer: Option<&Vec<f32>>, to: &mut [f32]) -> bool {
    let Some(from) = buffer.and_then(|b| b.get(..to.len())) else {
        return false;
    };
    to.copy_from_slice(from);
    true
}

/// What two channel names share when they are the two sides of one output: `Kick` for `Kick L`
/// and `Kick R`, `Out 3-4` for `Out 3` and `Out 4`.
fn pair_name(left: &str, right: &str) -> Option<String> {
    let words = |s: &str| -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (mut words, other) = (words(left), words(right));
    if words.len() != other.len() {
        return None;
    }
    let mut differing = (0..words.len()).filter(|&i| words[i] != other[i]);
    let (at, None) = (differing.next()?, differing.next()) else {
        return None;
    };
    let (l, r) = (words[at].to_lowercase(), other[at].to_lowercase());
    if (l == "l" && r == "r") || (l == "left" && r == "right") {
        words.remove(at);
        return Some(words.join(" "));
    }
    if let (Ok(a), Ok(b)) = (l.parse::<u32>(), r.parse::<u32>()) {
        if a % 2 == 1 && b == a + 1 {
            words[at] = format!("{a}-{b}");
            return Some(words.join(" "));
        }
        return None;
    }
    // `3L` and `3R`.
    let (a, b) = (l.strip_suffix('l')?, r.strip_suffix('r')?);
    if a == b && a.ends_with(|c: char| c.is_ascii_digit()) {
        words[at].pop();
        return Some(words.join(" "));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(outputs: &[OutputDesc]) -> Vec<(&str, u32, bool)> {
        outputs
            .iter()
            .map(|o| (o.name.as_str(), o.channel, o.stereo))
            .collect()
    }

    #[test]
    fn buses_become_pairs_and_mono_outputs() {
        let buses = [("Kick", 1), ("", 2), ("Room", 4), ("Odd", 3)];
        let outputs = of_buses(buses.into_iter().map(|(n, c)| (n.to_owned(), c)));
        assert_eq!(
            told(&outputs),
            [
                ("Kick", 0, false),
                ("Output 3", 1, true),
                ("Room 1-2", 3, true),
                ("Room 3-4", 5, true),
                ("Odd 1-2", 7, true),
                ("Odd 3", 9, false),
            ]
        );
        assert_eq!(channels(&outputs), 10);
        assert_eq!(channels(&[]), 0);
        let many = of_buses((0..100).map(|_| ("Out".to_owned(), 2)));
        assert_eq!(channels(&many), MAX_CHANNELS);
    }

    #[test]
    fn channels_are_paired_by_their_names() {
        let names = [
            "Kick L", "Kick R", "Snare", "Out 3", "Out 4", "Aux 1L", "Aux 1R", "Out 6", "Out 7",
            "Left", "Right",
        ];
        let names: Vec<String> = names.map(str::to_owned).into();
        assert_eq!(
            told(&of_channels(&names, |_| false)),
            [
                ("Kick", 0, true),
                ("Snare", 2, false),
                ("Out 3-4", 3, true),
                ("Aux 1", 5, true),
                ("Out 6", 7, false),
                ("Out 7", 8, false),
                ("Left", 9, true),
            ]
        );
        // Nameless channels: as the plugin pairs them.
        let names = vec![String::new(); 3];
        assert_eq!(
            told(&of_channels(&names, |i| i == 0)),
            [("Output 3-4", 0, true), ("Output 5", 2, false)]
        );
    }
}
