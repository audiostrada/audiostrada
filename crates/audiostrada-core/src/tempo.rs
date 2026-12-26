//! Tempo and time signature map: conversions between samples, seconds, beats and bars.
//!
//! Beats are quarter notes. Tempo is constant between points (no ramps yet).

use serde::{Deserialize, Serialize};

const TICKS_PER_BEAT: u32 = 960;

/// Two changes closer than this, in beats, are the same one.
const SAME_BEAT: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TempoPoint {
    /// Position in beats where this tempo starts.
    pub beat: f64,
    pub bpm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignature {
    /// First bar (0-based) using this signature.
    pub bar: u32,
    pub numerator: u32,
    pub denominator: u32,
}

impl TimeSignature {
    /// Length of one bar in quarter-note beats.
    pub fn beats_per_bar(&self) -> f64 {
        f64::from(self.numerator) * 4.0 / f64::from(self.denominator)
    }
}

/// Musical position: 1-based bar and beat (in signature units), plus ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarBeatTick {
    pub bar: u32,
    pub beat: u32,
    pub tick: u32,
}

/// A line of the grid: the start of a bar, or a beat in it (in signature units).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLine {
    /// Position in quarter notes.
    pub beat: f64,
    /// Bar and beat, both 1-based.
    pub bar: u32,
    pub count: u32,
    /// Quarter notes to the next beat.
    pub unit: f64,
}

/// Serialized form: only the points; derived tables are rebuilt (and validated) on load.
#[derive(Clone, Serialize, Deserialize)]
struct TempoMapData {
    tempos: Vec<TempoPoint>,
    signatures: Vec<TimeSignature>,
}

impl From<TempoMapData> for TempoMap {
    fn from(data: TempoMapData) -> Self {
        Self::new(data.tempos, data.signatures)
    }
}

impl From<TempoMap> for TempoMapData {
    fn from(map: TempoMap) -> Self {
        Self {
            tempos: map.tempos,
            signatures: map.signatures,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "TempoMapData", into = "TempoMapData")]
pub struct TempoMap {
    tempos: Vec<TempoPoint>,
    /// Seconds at the start of each tempo point.
    seconds: Vec<f64>,
    signatures: Vec<TimeSignature>,
    /// Beat at the start of each signature.
    signature_beats: Vec<f64>,
}

impl Default for TempoMap {
    fn default() -> Self {
        Self::constant(120.0, 4, 4)
    }
}

impl TempoMap {
    pub fn constant(bpm: f64, numerator: u32, denominator: u32) -> Self {
        Self::new(
            vec![TempoPoint { beat: 0.0, bpm }],
            vec![TimeSignature {
                bar: 0,
                numerator,
                denominator,
            }],
        )
    }

    /// Builds a map; points are sorted, and a first point at beat/bar 0 is added if missing.
    pub fn new(mut tempos: Vec<TempoPoint>, mut signatures: Vec<TimeSignature>) -> Self {
        tempos.retain(|t| (1.0..=1000.0).contains(&t.bpm) && t.beat.is_finite() && t.beat >= 0.0);
        tempos.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        tempos.dedup_by(|a, b| a.beat == b.beat);
        if tempos.first().is_none_or(|t| t.beat > 0.0) {
            let bpm = tempos.first().map_or(120.0, |t| t.bpm);
            tempos.insert(0, TempoPoint { beat: 0.0, bpm });
        }
        let mut seconds = Vec::with_capacity(tempos.len());
        let mut acc = 0.0;
        for (i, t) in tempos.iter().enumerate() {
            if i > 0 {
                let prev = &tempos[i - 1];
                acc += (t.beat - prev.beat) * 60.0 / prev.bpm;
            }
            seconds.push(acc);
        }

        signatures.retain(|s| (1..=64).contains(&s.numerator) && (1..=64).contains(&s.denominator));
        signatures.sort_by_key(|s| s.bar);
        signatures.dedup_by_key(|s| s.bar);
        if signatures.first().is_none_or(|s| s.bar > 0) {
            let (numerator, denominator) = signatures
                .first()
                .map_or((4, 4), |s| (s.numerator, s.denominator));
            signatures.insert(
                0,
                TimeSignature {
                    bar: 0,
                    numerator,
                    denominator,
                },
            );
        }
        let mut signature_beats = Vec::with_capacity(signatures.len());
        let mut beat = 0.0;
        for (i, s) in signatures.iter().enumerate() {
            if i > 0 {
                let prev = &signatures[i - 1];
                beat += f64::from(s.bar - prev.bar) * prev.beats_per_bar();
            }
            signature_beats.push(beat);
        }
        Self {
            tempos,
            seconds,
            signatures,
            signature_beats,
        }
    }

    /// The same map with another tempo and signature where `beat` is: the tempo and the signature
    /// playing there change, the others stay.
    pub fn with_playing(&self, beat: f64, bpm: f64, numerator: u32, denominator: u32) -> Self {
        let mut tempos = self.tempos.clone();
        tempos[self.tempo_index_at_beat(beat)].bpm = bpm;
        let mut signatures = self.signatures.clone();
        let playing = &mut signatures[self.signature_index_at_beat(beat)];
        playing.numerator = numerator;
        playing.denominator = denominator;
        Self::new(tempos, signatures)
    }

    /// The same map with `bpm` from `beat` on, in place of a change already there.
    pub fn with_tempo(&self, beat: f64, bpm: f64) -> Self {
        let mut tempos = self.tempos.clone();
        tempos.retain(|t| (t.beat - beat).abs() >= SAME_BEAT);
        tempos.push(TempoPoint { beat, bpm });
        Self::new(tempos, self.signatures.clone())
    }

    /// The same map without the tempo change at `beat`; the first tempo stays.
    pub fn without_tempo(&self, beat: f64) -> Self {
        let mut tempos = self.tempos.clone();
        tempos.retain(|t| t.beat == 0.0 || (t.beat - beat).abs() >= SAME_BEAT);
        Self::new(tempos, self.signatures.clone())
    }

    /// The same map with a signature from `bar` (0-based) on, in place of a change already there.
    pub fn with_signature(&self, bar: u32, numerator: u32, denominator: u32) -> Self {
        let mut signatures = self.signatures.clone();
        signatures.retain(|s| s.bar != bar);
        signatures.push(TimeSignature {
            bar,
            numerator,
            denominator,
        });
        Self::new(self.tempos.clone(), signatures)
    }

    /// The same map without the signature change at `bar`; the first signature stays.
    pub fn without_signature(&self, bar: u32) -> Self {
        let mut signatures = self.signatures.clone();
        signatures.retain(|s| s.bar == 0 || s.bar != bar);
        Self::new(self.tempos.clone(), signatures)
    }

    /// Where a bar (0-based) starts, in beats.
    pub fn bar_start(&self, bar: u32) -> f64 {
        self.bbt_to_beat(BarBeatTick {
            bar: bar.saturating_add(1),
            beat: 1,
            tick: 0,
        })
    }

    /// The bar (0-based) starting nearest to `beat`.
    pub fn nearest_bar(&self, beat: f64) -> u32 {
        let bar = self.beat_to_bbt(beat).bar - 1;
        let (start, next) = (self.bar_start(bar), self.bar_start(bar.saturating_add(1)));
        bar.saturating_add(u32::from(beat - start >= next - beat))
    }

    /// The nearest place of a grid of `step` quarter notes counted from each bar, or of whole
    /// bars for `None`.
    pub fn snap_beat(&self, beat: f64, step: Option<f64>) -> f64 {
        let Some(step) = step.filter(|s| *s > 0.0) else {
            return self.bar_start(self.nearest_bar(beat));
        };
        let bar = self.beat_to_bbt(beat).bar - 1;
        let start = self.bar_start(bar);
        let next = self.bar_start(bar.saturating_add(1));
        let place = start + ((beat - start) / step).round() * step;
        if next - beat < (place - beat).abs() || place > next {
            next
        } else {
            place
        }
    }

    /// The bars from the one holding `from` to `to`, with their beats if `every_beat`.
    pub fn grid(&self, from: f64, to: f64, every_beat: bool) -> impl Iterator<Item = GridLine> {
        let mut bar = self.beat_to_bbt(from).bar - 1;
        let mut count = 0;
        std::iter::from_fn(move || {
            let start = self.bar_start(bar);
            let signature = self.signature_at_bar(bar);
            let unit = 4.0 / f64::from(signature.denominator);
            let line = GridLine {
                beat: start + f64::from(count) * unit,
                bar: bar.saturating_add(1),
                count: count + 1,
                unit,
            };
            count += 1;
            if !every_beat || count >= signature.numerator {
                count = 0;
                bar = bar.checked_add(1)?;
            }
            (line.beat <= to).then_some(line)
        })
    }

    pub fn tempos(&self) -> &[TempoPoint] {
        &self.tempos
    }

    pub fn signatures(&self) -> &[TimeSignature] {
        &self.signatures
    }

    fn tempo_index_at_beat(&self, beat: f64) -> usize {
        self.tempos
            .partition_point(|t| t.beat <= beat)
            .saturating_sub(1)
    }

    fn tempo_index_at_seconds(&self, seconds: f64) -> usize {
        self.seconds
            .partition_point(|&s| s <= seconds)
            .saturating_sub(1)
    }

    pub fn bpm_at_beat(&self, beat: f64) -> f64 {
        self.tempos[self.tempo_index_at_beat(beat)].bpm
    }

    pub fn beat_to_seconds(&self, beat: f64) -> f64 {
        let i = self.tempo_index_at_beat(beat);
        let t = &self.tempos[i];
        self.seconds[i] + (beat - t.beat) * 60.0 / t.bpm
    }

    pub fn seconds_to_beat(&self, seconds: f64) -> f64 {
        let i = self.tempo_index_at_seconds(seconds);
        let t = &self.tempos[i];
        t.beat + (seconds - self.seconds[i]) * t.bpm / 60.0
    }

    pub fn sample_to_beat(&self, sample: u64, sample_rate: u32) -> f64 {
        self.seconds_to_beat(sample as f64 / f64::from(sample_rate))
    }

    /// The beat at `sample`, that of a tempo or signature change starting within it: a place
    /// between two samples is rounded, maybe before the change.
    pub fn beat_playing(&self, sample: u64, sample_rate: u32) -> f64 {
        let beat = self.sample_to_beat(sample, sample_rate);
        let next = self.sample_to_beat(sample + 1, sample_rate);
        let changes = self.tempos.iter().map(|t| &t.beat);
        changes
            .chain(&self.signature_beats)
            .copied()
            .find(|&b| b > beat && b < next)
            .unwrap_or(beat)
    }

    pub fn beat_to_sample(&self, beat: f64, sample_rate: u32) -> u64 {
        (self.beat_to_seconds(beat) * f64::from(sample_rate))
            .round()
            .max(0.0) as u64
    }

    fn signature_index_at_beat(&self, beat: f64) -> usize {
        self.signature_beats
            .partition_point(|&b| b <= beat)
            .saturating_sub(1)
    }

    pub fn signature_at_beat(&self, beat: f64) -> TimeSignature {
        self.signatures[self.signature_index_at_beat(beat)]
    }

    /// The signature of a bar (0-based).
    pub fn signature_at_bar(&self, bar: u32) -> TimeSignature {
        let next = self.signatures.partition_point(|s| s.bar <= bar);
        self.signatures[next.saturating_sub(1)]
    }

    pub fn beat_to_bbt(&self, beat: f64) -> BarBeatTick {
        let beat = beat.max(0.0);
        let i = self.signature_index_at_beat(beat);
        let sig = &self.signatures[i];
        let into_sig = beat - self.signature_beats[i];
        let per_bar = sig.beats_per_bar();
        let bars = (into_sig / per_bar).floor();
        let into_bar = into_sig - bars * per_bar;
        // Beats within a bar count in signature units (e.g. eighths in 6/8).
        let unit = 4.0 / f64::from(sig.denominator);
        let beat_in_bar = (into_bar / unit).floor();
        let tick = ((into_bar - beat_in_bar * unit) / unit * f64::from(TICKS_PER_BEAT)).floor();
        BarBeatTick {
            bar: sig.bar.saturating_add(bars as u32).saturating_add(1),
            beat: (beat_in_bar as u32).saturating_add(1),
            tick: (tick as u32).min(TICKS_PER_BEAT - 1),
        }
    }

    pub fn bbt_to_beat(&self, bbt: BarBeatTick) -> f64 {
        let bar = bbt.bar.saturating_sub(1);
        let i = self
            .signatures
            .partition_point(|s| s.bar <= bar)
            .saturating_sub(1);
        let sig = &self.signatures[i];
        let unit = 4.0 / f64::from(sig.denominator);
        self.signature_beats[i]
            + f64::from(bar - sig.bar) * sig.beats_per_bar()
            + f64::from(bbt.beat.saturating_sub(1)) * unit
            + f64::from(bbt.tick) / f64::from(TICKS_PER_BEAT) * unit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn constant_tempo_conversions() {
        let map = TempoMap::constant(120.0, 4, 4);
        assert!(close(map.beat_to_seconds(4.0), 2.0));
        assert!(close(map.seconds_to_beat(3.0), 6.0));
        assert_eq!(map.beat_to_sample(1.0, 48_000), 24_000);
        assert!(close(map.sample_to_beat(96_000, 48_000), 4.0));
    }

    #[test]
    fn tempo_changes_accumulate() {
        let map = TempoMap::new(
            vec![
                TempoPoint {
                    beat: 0.0,
                    bpm: 120.0,
                },
                TempoPoint {
                    beat: 8.0,
                    bpm: 60.0,
                },
            ],
            vec![],
        );
        assert!(close(map.beat_to_seconds(8.0), 4.0));
        assert!(close(map.beat_to_seconds(10.0), 6.0));
        assert!(close(map.seconds_to_beat(6.0), 10.0));
        assert!(close(map.bpm_at_beat(7.99), 120.0));
        assert!(close(map.bpm_at_beat(8.0), 60.0));
        for beat in [0.0, 3.3, 8.0, 12.7] {
            assert!(close(map.seconds_to_beat(map.beat_to_seconds(beat)), beat));
        }
    }

    #[test]
    fn changing_the_tempo_playing_keeps_the_other_changes() {
        let map = TempoMap::new(
            vec![
                TempoPoint {
                    beat: 0.0,
                    bpm: 120.0,
                },
                TempoPoint {
                    beat: 16.0,
                    bpm: 90.0,
                },
            ],
            vec![
                TimeSignature {
                    bar: 0,
                    numerator: 4,
                    denominator: 4,
                },
                TimeSignature {
                    bar: 4,
                    numerator: 7,
                    denominator: 8,
                },
            ],
        )
        .with_playing(2.0, 100.0, 3, 4);
        assert!(close(map.bpm_at_beat(0.0), 100.0));
        assert!(close(map.bpm_at_beat(16.0), 90.0));
        assert_eq!(
            (
                map.signatures()[0].numerator,
                map.signatures()[0].denominator
            ),
            (3, 4)
        );
        assert_eq!(map.signatures()[1].numerator, 7);
        assert!(close(map.beat_to_seconds(16.0), 16.0 * 0.6));
    }

    #[test]
    fn changes_are_added_replaced_and_removed_but_never_the_first() {
        let map = TempoMap::constant(120.0, 4, 4)
            .with_tempo(16.0, 90.0)
            .with_signature(2, 7, 8);
        let map = map.with_tempo(16.0, 80.0).with_signature(2, 3, 4);
        assert_eq!(map.tempos().len(), 2);
        assert_eq!(map.signatures().len(), 2);
        assert!(close(map.bpm_at_beat(16.0), 80.0));
        assert_eq!(map.signature_at_bar(2).numerator, 3);
        assert_eq!(map.signature_at_bar(1).numerator, 4);
        let playing = map.with_playing(20.0, 70.0, 5, 4);
        assert!(close(playing.bpm_at_beat(0.0), 120.0));
        assert!(close(playing.bpm_at_beat(16.0), 70.0));
        assert_eq!(playing.signature_at_bar(0).numerator, 4);
        assert_eq!(playing.signature_at_bar(3).numerator, 5);
        let back = map.without_tempo(16.0).without_signature(2);
        assert_eq!(back, TempoMap::constant(120.0, 4, 4));
        assert_eq!(back.without_tempo(0.0).without_signature(0), back);
    }

    #[test]
    fn the_grid_starts_again_at_each_bar() {
        // Two bars of 7/8 (3.5 quarter notes), then 3/4.
        let map = TempoMap::constant(120.0, 7, 8).with_signature(2, 3, 4);
        let bars: Vec<(f64, u32)> = map
            .grid(0.0, 10.0, false)
            .map(|l| (l.beat, l.bar))
            .collect();
        assert_eq!(bars, [(0.0, 1), (3.5, 2), (7.0, 3), (10.0, 4)]);
        let beats: Vec<(f64, u32, u32)> = map
            .grid(6.0, 9.0, true)
            .map(|l| (l.beat, l.bar, l.count))
            .collect();
        assert_eq!(beats[0], (3.5, 2, 1), "from the start of the bar");
        assert_eq!(
            beats[6..],
            [(6.5, 2, 7), (7.0, 3, 1), (8.0, 3, 2), (9.0, 3, 3)]
        );
        assert!(close(map.snap_beat(4.4, Some(1.0)), 4.5));
        assert!(close(map.snap_beat(6.9, Some(1.0)), 7.0), "the next bar");
        assert!(close(map.snap_beat(5.0, None), 3.5));
        assert!(close(map.snap_beat(6.0, None), 7.0));
        assert_eq!(map.nearest_bar(8.0), 2);
    }

    #[test]
    fn missing_first_point_is_added() {
        let map = TempoMap::new(
            vec![TempoPoint {
                beat: 4.0,
                bpm: 90.0,
            }],
            vec![],
        );
        assert_eq!(
            map.tempos()[0],
            TempoPoint {
                beat: 0.0,
                bpm: 90.0
            }
        );
        assert_eq!(map.signatures()[0].numerator, 4);
    }

    #[test]
    fn bars_beats_ticks() {
        let map = TempoMap::new(
            vec![],
            vec![
                TimeSignature {
                    bar: 0,
                    numerator: 4,
                    denominator: 4,
                },
                TimeSignature {
                    bar: 2,
                    numerator: 6,
                    denominator: 8,
                },
            ],
        );
        assert_eq!(
            map.beat_to_bbt(0.0),
            BarBeatTick {
                bar: 1,
                beat: 1,
                tick: 0
            }
        );
        assert_eq!(
            map.beat_to_bbt(5.5),
            BarBeatTick {
                bar: 2,
                beat: 2,
                tick: 480
            }
        );
        // Bar 3 starts at beat 8 in 6/8: each eighth note is half a quarter.
        assert_eq!(
            map.beat_to_bbt(8.0),
            BarBeatTick {
                bar: 3,
                beat: 1,
                tick: 0
            }
        );
        assert_eq!(
            map.beat_to_bbt(9.5),
            BarBeatTick {
                bar: 3,
                beat: 4,
                tick: 0
            }
        );
        assert_eq!(
            map.beat_to_bbt(11.0),
            BarBeatTick {
                bar: 4,
                beat: 1,
                tick: 0
            }
        );
        for beat in [0.0, 1.25, 7.5, 8.0, 9.75, 20.0] {
            assert!(
                close(map.bbt_to_beat(map.beat_to_bbt(beat)), beat),
                "{beat}"
            );
        }
    }
}
