//! Files imported at another sample rate than the audio interface's: said once per import, with
//! an offer to switch the interface when the project had no audio yet.

use std::time::{Duration, Instant};

use audiostrada_io::{BackendKind, StreamConfig};
use eframe::egui;

use crate::i18n::tr;
use crate::trf;

/// The rates an interface can be switched to.
const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
/// How long an offer stays.
const OFFERED: Duration = Duration::from_secs(45);
/// PipeWire only tells the rate it settled on once it runs.
const SETTLING: Duration = Duration::from_millis(1200);

/// A file imported.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Imported {
    pub(crate) name: String,
    pub(crate) rate: u32,
    pub(crate) seconds: f64,
}

/// An import with files at another rate than the interface's.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RateReport {
    /// The interface's rate.
    pub(crate) current: u32,
    /// The rate to offer, with how many files are at the rate it comes from.
    pub(crate) offer: Option<(u32, usize)>,
    /// The files converted, and in all.
    pub(crate) converted: usize,
    pub(crate) total: usize,
    /// The first file converted and its rate.
    pub(crate) first: (String, u32),
    /// The rate of most of the audio converted.
    pub(crate) source: u32,
}

/// What to say of `files`, played at `current`: nothing when none is converted. A rate is
/// offered for the first audio of a project (`fresh`): the one of most of its duration.
pub(crate) fn report(files: &[Imported], current: u32, fresh: bool) -> Option<RateReport> {
    let converted: Vec<&Imported> = files.iter().filter(|f| f.rate != current).collect();
    let first = converted.first()?;
    let lasting = |rate: u32| -> f64 {
        let at = files.iter().filter(|f| f.rate == rate);
        at.map(|f| f.seconds).sum()
    };
    let most = converted
        .iter()
        .map(|f| f.rate)
        .max_by(|a, b| lasting(*a).total_cmp(&lasting(*b)).then(b.cmp(a)))?;
    // As much at the interface's rate: it stays.
    let offer = (fresh && lasting(most) > lasting(current) * 1.001)
        .then(|| choices(most, current).first().copied())
        .flatten()
        .map(|rate| (rate, files.iter().filter(|f| f.rate == most).count()));
    Some(RateReport {
        current,
        offer,
        converted: converted.len(),
        total: files.len(),
        first: (first.name.clone(), first.rate),
        source: most,
    })
}

/// The rates to try for files at `rate`: itself, then its halves down to the current one, the
/// conversion to a half being the cleanest.
fn choices(rate: u32, current: u32) -> Vec<u32> {
    let halves = std::iter::successors(Some(rate), |r| r.is_multiple_of(2).then_some(r / 2));
    halves
        .take_while(|r| *r == rate || *r > current)
        .filter(|r| RATES.contains(r) && *r != current)
        .collect()
}

/// `88200` as "88.2 kHz".
pub(crate) fn khz(rate: u32) -> String {
    format!("{} kHz", f64::from(rate) / 1000.0)
}

impl RateReport {
    /// The files converted, for a message that asks nothing.
    fn told(&self) -> String {
        if self.converted == 1 {
            trf!(
                "{name} is at {rate}: converted to {current} while playing, the original kept",
                name = self.first.0,
                rate = khz(self.first.1),
                current = khz(self.current)
            )
        } else {
            trf!(
                "{count} of {total} files are at another sample rate: converted to {current} \
                 while playing, the originals kept",
                count = self.converted,
                total = self.total,
                current = khz(self.current)
            )
        }
    }
}

/// The interface being switched to another rate.
struct Switch {
    before: StreamConfig,
    /// The rates left to try, the one being tried first.
    rates: Vec<u32>,
    since: Instant,
}

/// The offer shown and the switch under way.
#[derive(Default)]
pub(crate) struct ImportRates {
    offer: Option<(RateReport, Instant)>,
    switch: Option<Switch>,
}

impl ImportRates {
    pub(crate) fn offering(&self) -> bool {
        self.offer.is_some()
    }

    /// The offer, among the messages; the rate accepted.
    pub(crate) fn show(&mut self, ui: &mut egui::Ui, can_switch: bool) -> Option<u32> {
        let (report, _) = self.offer.as_ref()?;
        let (rate, count) = report.offer?;
        let (mut accepted, mut closed) = (None, false);
        ui.vertical(|ui| {
            let current = khz(report.current);
            let files = khz(report.source);
            ui.label(if report.total == 1 {
                trf!(
                    "{name} is at {rate}, the audio interface at {current}.",
                    name = report.first.0,
                    rate = files,
                    current = current
                )
            } else {
                trf!(
                    "{count} of {total} files are at {rate}, the audio interface at {current}.",
                    count = count,
                    total = report.total,
                    rate = files,
                    current = current
                )
            });
            ui.weak(tr(
                "Files at another rate are converted while playing, the originals kept.",
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let switch = egui::Button::new(trf!("Switch to {rate}", rate = khz(rate)));
                let switch = ui
                    .add_enabled(can_switch, switch)
                    .on_hover_text(tr("For every project; Preferences › Audio changes it back"))
                    .on_disabled_hover_text(tr("Not while recording"));
                if switch.clicked() {
                    accepted = Some(report.source);
                }
                closed = ui.button(trf!("Stay at {rate}", rate = current)).clicked();
            });
        });
        if closed || accepted.is_some() {
            self.offer = None;
        }
        accepted
    }
}

impl crate::AudioStradaApp {
    /// Takes what the last import says of its rates, and follows an interface being switched.
    pub(crate) fn follow_import_rates(&mut self) {
        let (report, current) = {
            let mut doc = self.doc.borrow_mut();
            let current = doc.player().engine().sample_rate();
            (doc.take_rate_report(), current)
        };
        if let Some(report) = report {
            if report.offer.is_some() && self.can_change_rate() {
                self.import_rates.offer = Some((report, Instant::now()));
            } else {
                self.doc.borrow_mut().notify(report.told());
            }
        }
        // Too old, or the rate was changed elsewhere meanwhile.
        self.import_rates
            .offer
            .take_if(|(r, at)| at.elapsed() > OFFERED || r.current != current);
        self.follow_switch();
    }

    /// JACK's server and Windows' mixer have a rate of their own, set outside AudioStrada.
    fn can_change_rate(&self) -> bool {
        let fixed = [Some(BackendKind::Jack), Some(BackendKind::Wasapi), None];
        !fixed.contains(&self.host.kind()) && self.host.stream().is_some()
    }

    /// Switches the interface to the rate of the files, or to the closest it takes.
    pub(crate) fn switch_rate(&mut self, rate: u32) {
        let current = self.doc.borrow().player().engine().sample_rate();
        let switch = Switch {
            before: self.host.config().clone(),
            rates: choices(rate, current),
            since: Instant::now(),
        };
        self.try_rate(switch);
    }

    fn try_rate(&mut self, mut switch: Switch) {
        let Some(&rate) = switch.rates.first() else {
            let before = switch.before;
            self.host.apply(before);
            let current = self.doc.borrow().player().engine().sample_rate();
            self.doc.borrow_mut().notify(trf!(
                "The audio interface does not take this rate: it stays at {rate}",
                rate = khz(current)
            ));
            return;
        };
        self.host.apply(StreamConfig {
            sample_rate: Some(rate),
            ..switch.before.clone()
        });
        switch.since = Instant::now();
        self.import_rates.switch = Some(switch);
    }

    /// Keeps the rate once the interface runs at it, else tries the next.
    fn follow_switch(&mut self) {
        let Some(switch) = &self.import_rates.switch else {
            return;
        };
        let wanted = switch.rates.first().copied();
        if self.host.config().sample_rate != wanted {
            // Changed in the preferences meanwhile.
            self.import_rates.switch = None;
            return;
        }
        let failed = self.host.stream().is_none() || self.host.status().is_some_and(|s| s.failed());
        if !failed && switch.since.elapsed() < SETTLING {
            return;
        }
        let running = self
            .host
            .status()
            .map(|s| s.current_sample_rate())
            .filter(|r| *r != 0 && !failed);
        let Some(mut switch) = self.import_rates.switch.take() else {
            return;
        };
        if running.is_some() && running == wanted {
            (self.hooks.audio_changed)(&self.host);
            self.doc.borrow_mut().notify(trf!(
                "The audio interface runs at {rate}",
                rate = khz(wanted.unwrap_or_default())
            ));
        } else {
            switch.rates.remove(0);
            self.try_rate(switch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[(u32, usize, f64)]) -> Vec<Imported> {
        let each = list.iter().flat_map(|&(rate, count, seconds)| {
            (0..count).map(move |i| Imported {
                name: format!("{rate}-{i}"),
                rate,
                seconds,
            })
        });
        each.collect()
    }

    fn offered(list: &[(u32, usize, f64)], current: u32) -> Option<(u32, usize)> {
        report(&files(list), current, true).and_then(|r| r.offer)
    }

    #[test]
    fn the_rate_of_most_of_the_audio_is_offered() {
        assert_eq!(offered(&[(88_200, 12, 200.0)], 48_000), Some((88_200, 12)));
        let one_shots = [(44_100, 50, 1.0), (96_000, 8, 240.0)];
        assert_eq!(offered(&one_shots, 48_000), Some((96_000, 8)));
        assert_eq!(
            offered(&[(48_000, 20, 200.0), (96_000, 2, 200.0)], 48_000),
            None
        );
        let even = [(44_100, 5, 200.0), (48_000, 5, 200.0)];
        assert_eq!(offered(&even, 48_000), None, "as much: it stays");
        assert_eq!(offered(&even, 44_100), None);
        assert_eq!(
            offered(&[(22_050, 3, 10.0)], 48_000),
            None,
            "not an interface's"
        );
        assert_eq!(offered(&[(384_000, 3, 10.0)], 48_000), Some((192_000, 3)));
    }

    #[test]
    fn nothing_is_offered_once_the_project_has_audio_nor_said_of_files_at_its_rate() {
        let list = files(&[(96_000, 2, 60.0), (48_000, 1, 1.0)]);
        let told = report(&list, 48_000, false).unwrap();
        assert_eq!((told.offer, told.converted, told.total), (None, 2, 3));
        assert!(told.told().starts_with("2 of 3 files"));
        assert_eq!(report(&files(&[(48_000, 3, 60.0)]), 48_000, true), None);
        assert_eq!(report(&[], 48_000, true), None);
    }

    use crate::app_tests::Harness;

    /// A file of a second at `rate`, imported and its messages shown.
    fn import(h: &mut Harness, name: &str, rate: u32) {
        let dir = audiostrada_core::scratch::dir("import-rates");
        std::fs::create_dir_all(&dir).unwrap();
        // Two tests may write at once: a folder for each rate.
        let dir = dir.join(rate.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.wav"));
        let audio = audiostrada_media::AudioData::new(vec![vec![0.1; rate as usize]], rate);
        audiostrada_media::write_wav(&path, &audio).unwrap();
        h.app.doc.borrow_mut().import(&[path]);
        h.settle();
    }

    fn running(h: &Harness) -> u32 {
        h.app.host.status().unwrap().current_sample_rate()
    }

    #[test]
    fn the_first_import_offers_its_rate_and_switches_the_interface() {
        let mut h = Harness::new("rates-offer");
        import(&mut h, "Voice", 88_200);
        assert!(
            h.find("Voice is at 88.2 kHz, the audio interface at 48 kHz.")
                .is_some()
        );
        h.click("Switch to 88.2 kHz");
        h.wait("the rate", |h| h.app.import_rates.switch.is_none());
        h.settle();
        assert_eq!(h.app.host.config().sample_rate, Some(88_200));
        assert_eq!(running(&h), 88_200);
        assert!(h.find("The audio interface runs at 88.2 kHz").is_some());
        assert!(h.find("Switch to 88.2 kHz").is_none());

        // The project has audio now: said, not offered.
        import(&mut h, "Guitar", 44_100);
        assert!(h.app.import_rates.offer.is_none());
        let told = "Guitar is at 44.1 kHz: converted to 88.2 kHz while playing, the original kept";
        assert!(h.find(told).is_some());
    }

    #[test]
    fn an_offer_refused_changes_nothing() {
        let mut h = Harness::new("rates-stay");
        let before = h.app.host.config().clone();
        import(&mut h, "Voice", 96_000);
        h.click("Stay at 48 kHz");
        h.settle();
        assert!(h.find("Switch to 96 kHz").is_none());
        assert_eq!(*h.app.host.config(), before);
    }

    #[test]
    fn a_rate_refused_gives_way_to_the_next_then_to_the_one_before() {
        let mut h = Harness::new("rates-refused");
        h.settle();
        let before = h.app.host.config().clone();
        // The dummy interface refuses a rate of 0.
        for (rates, ends) in [
            (vec![0, 96_000], Some(96_000)),
            (vec![0], before.sample_rate),
        ] {
            h.app.try_rate(Switch {
                before: before.clone(),
                rates,
                since: Instant::now(),
            });
            h.wait("the rate", |h| h.app.import_rates.switch.is_none());
            assert_eq!(h.app.host.config().sample_rate, ends);
            assert!(h.app.host.stream().is_some(), "it plays again");
        }
    }

    #[test]
    fn an_interface_refusing_a_rate_is_offered_its_halves() {
        assert_eq!(choices(192_000, 48_000), [192_000, 96_000]);
        assert_eq!(choices(176_400, 48_000), [176_400, 88_200]);
        assert_eq!(choices(44_100, 48_000), [44_100]);
        assert_eq!(
            (khz(88_200), khz(48_000)),
            ("88.2 kHz".into(), "48 kHz".into())
        );
    }
}
