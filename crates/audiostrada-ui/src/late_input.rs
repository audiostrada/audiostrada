//! What the main window gets while its redraw is late stays its own.
//!
//! eframe then runs it logic only, and gives its input to the next window drawn, whichever it is:
//! a click on the timeline was played in the detached mixer, at the same place.

use eframe::egui::{RawInput, ViewportId};

#[derive(Default)]
pub(crate) struct LateInput {
    /// The events, the files hovering and the files dropped of the main window's last pass, which
    /// eframe holds unless it was drawn.
    held: [usize; 3],
    /// Taken back from another window, for the main one's next pass.
    aside: RawInput,
}

impl LateInput {
    /// Leaves `input` with what its own window got, first thing in a pass.
    pub(crate) fn sort(&mut self, input: &mut RawInput) {
        let aside = &mut self.aside;
        if input.viewport_id == ViewportId::ROOT {
            input.events.splice(0..0, aside.events.drain(..));
            let (hovered, dropped) = (&mut input.hovered_files, &mut input.dropped_files);
            hovered.splice(0..0, aside.hovered_files.drain(..));
            dropped.splice(0..0, aside.dropped_files.drain(..));
            return;
        }
        let [events, hovered, dropped] = std::mem::take(&mut self.held);
        aside.events.extend(first(&mut input.events, events));
        let files = first(&mut input.hovered_files, hovered);
        aside.hovered_files.extend(files);
        let files = first(&mut input.dropped_files, dropped);
        aside.dropped_files.extend(files);
    }

    /// Notes `input` as the main window's pass gets it.
    pub(crate) fn note(&mut self, input: &RawInput) {
        if input.viewport_id == ViewportId::ROOT {
            self.held = [
                input.events.len(),
                input.hovered_files.len(),
                input.dropped_files.len(),
            ];
        }
    }

    /// The main window is drawn: its input went to it.
    pub(crate) fn drawn(&mut self) {
        self.held = [0; 3];
    }
}

fn first<T>(from: &mut Vec<T>, count: usize) -> std::vec::Drain<'_, T> {
    from.drain(..count.min(from.len()))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, pos2};

    use super::*;

    /// eframe's way with the input (`EpiIntegration::prepare_raw_input`).
    #[derive(Default)]
    struct Eframe {
        pending: RawInput,
        late: LateInput,
    }

    impl Eframe {
        /// What the pass of `window` gets when `events` came to it.
        fn pass(&mut self, window: ViewportId, events: &[Event], logic_only: bool) -> Vec<Event> {
            let mut input = std::mem::take(&mut self.pending);
            input.append(RawInput {
                viewport_id: window,
                events: events.to_vec(),
                ..Default::default()
            });
            self.late.sort(&mut input);
            self.late.note(&input);
            let got = input.events.clone();
            if logic_only {
                self.pending = input;
            } else if window == ViewportId::ROOT {
                self.late.drawn();
            }
            got
        }
    }

    #[test]
    fn a_click_on_the_main_window_late_to_redraw_is_never_played_in_another() {
        let (main, mixer) = (ViewportId::ROOT, ViewportId::from_hash_of("mixer"));
        let at = |x| Event::PointerMoved(pos2(x, 15.0));
        let mut eframe = Eframe::default();
        eframe.pass(main, &[at(1.0)], true);
        eframe.pass(main, &[at(2.0)], true);
        assert_eq!(eframe.pass(mixer, &[at(9.0)], false), [at(9.0)]);
        eframe.pass(main, &[at(3.0)], true);
        assert_eq!(eframe.pass(mixer, &[], false), []);
        let all = [at(1.0), at(2.0), at(3.0), at(4.0)];
        assert_eq!(eframe.pass(main, &[at(4.0)], false), all);
        // Drawn since: nothing is held any more.
        assert_eq!(eframe.pass(mixer, &[at(9.0)], false), [at(9.0)]);
        assert_eq!(eframe.pass(main, &[], false), []);
    }
}
