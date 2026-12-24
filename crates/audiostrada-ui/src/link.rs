//! Playing with other programs and devices of the local network through Ableton Link: the
//! tempo, the beat and, as an option, starts and stops are everyone's.

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::sync::Light;
use crate::{AudioStradaApp, trf};

#[cfg(feature = "link")]
mod session;

/// Whether this build has Link.
pub(crate) const AVAILABLE: bool = cfg!(feature = "link");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkPrefs {
    pub on: bool,
    /// Starts and stops are shared.
    pub transport: bool,
    /// The button of the transport, shown once Link has been used.
    pub button: bool,
}

impl Default for LinkPrefs {
    fn default() -> Self {
        Self {
            on: false,
            transport: true,
            button: false,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Link {
    #[cfg(feature = "link")]
    session: Option<session::Session>,
    peers: u64,
}

pub(crate) fn describe(on: bool, peers: u64) -> String {
    match (on, peers) {
        (false, _) => tr("Ableton Link: click to play in time with the network").to_owned(),
        (true, 0) => tr("Ableton Link: nobody else on the network yet").to_owned(),
        (true, 1) => tr("Ableton Link: in time with 1 other").to_owned(),
        (true, n) => trf!("Ableton Link: in time with {n} others", n = n),
    }
}

impl AudioStradaApp {
    /// Joins or leaves; a MIDI device is no longer followed meanwhile.
    pub(crate) fn toggle_link(&mut self) {
        let link = &mut self.prefs.link;
        link.on = !link.on;
        if link.on {
            link.button = true;
            self.prefs.sync.following = false;
        }
        self.ui_changed();
    }

    pub(crate) fn link_text(&self) -> String {
        describe(self.prefs.link.on, self.link.peers)
    }

    pub(crate) fn link_light(&self) -> Option<Light> {
        let prefs = self.prefs.link;
        (AVAILABLE && (prefs.button || prefs.on)).then(|| Light {
            on: prefs.on,
            alive: self.link.peers > 0,
            count: self.link.peers,
            text: self.link_text(),
        })
    }

    #[cfg(not(feature = "link"))]
    pub(crate) fn play_with_others(&mut self, _ctx: &eframe::egui::Context) {}

    /// Keeps the document in time with the Link session.
    #[cfg(feature = "link")]
    pub(crate) fn play_with_others(&mut self, ctx: &eframe::egui::Context) {
        let mut doc = self.doc.borrow_mut();
        // Nothing goes on the network in tests.
        if !self.prefs.link.on || cfg!(test) {
            if self.link.session.take().is_some() {
                doc.stop_following();
                doc.player_mut().engine_mut().set_held(false);
            }
            self.link.peers = 0;
            return;
        }
        let session = self.link.session.get_or_insert_with(|| {
            let bpm = doc.project().tempo.tempos()[0].bpm;
            session::Session::join(bpm, ctx.clone())
        });
        self.link.peers = session.step(&mut doc, self.prefs.link.transport);
    }
}
