//! Editable keyboard shortcuts, with presets modelled on other DAWs.

use eframe::egui::{Event, InputState, Key, Modifiers};
use serde::{Deserialize, Serialize};

use crate::actions::Action;

/// X keysym of a key (lowercase for letters), for the keys taken from plugin windows.
pub fn keysym(key: Key) -> Option<u32> {
    let name = key.name();
    if name.len() == 1 {
        let c = name.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(u32::from(c.to_ascii_lowercase()));
        }
    }
    let named = match key {
        Key::Space => 0x20,
        Key::Enter => 0xff0d,
        Key::Escape => 0xff1b,
        Key::Tab => 0xff09,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Insert => 0xff63,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::ArrowLeft => 0xff51,
        Key::ArrowUp => 0xff52,
        Key::ArrowRight => 0xff53,
        Key::ArrowDown => 0xff54,
        Key::Comma => 0x2c,
        Key::Period => 0x2e,
        Key::Minus => 0x2d,
        Key::Plus => 0x2b,
        Key::Equals => 0x3d,
        Key::Slash => 0x2f,
        Key::Semicolon => 0x3b,
        Key::OpenBracket => 0x5b,
        Key::CloseBracket => 0x5d,
        Key::F1 => 0xffbe,
        Key::F2 => 0xffbf,
        Key::F3 => 0xffc0,
        Key::F4 => 0xffc1,
        Key::F5 => 0xffc2,
        Key::F6 => 0xffc3,
        Key::F7 => 0xffc4,
        Key::F8 => 0xffc5,
        Key::F9 => 0xffc6,
        Key::F10 => 0xffc7,
        Key::F11 => 0xffc8,
        Key::F12 => 0xffc9,
        _ => return None,
    };
    Some(named)
}

pub fn is_digit(key: Key) -> bool {
    (Key::Num0..=Key::Num9).contains(&key)
}

/// Takes the presses of `key` with these modifiers and no other: egui's `consume_key` lets a
/// Shift or an Alt pass. A digit is known by its key, as in [`Keymap::action_for_press`].
pub fn take_press(i: &mut InputState, modifiers: Modifiers, key: Key) -> bool {
    let before = i.events.len();
    i.events.retain(|e| {
        let Event::Key {
            key: typed,
            physical_key,
            pressed: true,
            modifiers: held,
            ..
        } = e
        else {
            return true;
        };
        let digit = is_digit(key) && *physical_key == Some(key) && *typed != Key::Minus;
        !((*typed == key || digit) && held.matches_exact(modifiers))
    });
    i.events.len() != before
}

/// A sign some keyboards write with Shift.
fn is_sign(key: Key) -> bool {
    matches!(
        key,
        Key::Plus
            | Key::Minus
            | Key::Equals
            | Key::Period
            | Key::Comma
            | Key::Slash
            | Key::Semicolon
            | Key::Quote
            | Key::OpenBracket
            | Key::CloseBracket
    )
}

const MAC: bool = cfg!(target_os = "macos");

/// A key with modifiers. `command` is Ctrl on Linux and Windows, Cmd on macOS; `ctrl` is the
/// Control key of macOS, besides Cmd (never set elsewhere).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Shortcut {
    #[serde(default)]
    pub command: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
    pub key: String,
}

/// The full screen key: F11, or the system's Ctrl+Cmd+F on macOS, where F11 lowers the volume.
pub fn full_screen() -> Shortcut {
    if MAC {
        Shortcut {
            ctrl: true,
            ..Shortcut::new(true, false, false, Key::F)
        }
    } else {
        Shortcut::new(false, false, false, Key::F11)
    }
}

impl Shortcut {
    pub fn new(command: bool, shift: bool, alt: bool, key: Key) -> Self {
        Self {
            command,
            ctrl: false,
            shift,
            alt,
            key: key.name().to_owned(),
        }
    }

    /// A shortcut of the presets. macOS keeps Cmd+H (hide) and Cmd+Tab (change application) for
    /// itself: there, these stay on the Control key.
    fn preset((command, shift, alt, key): (bool, bool, bool, Key)) -> Self {
        let kept = MAC && command && !alt && matches!(key, Key::H | Key::Tab);
        Self {
            ctrl: kept,
            ..Self::new(command && !kept, shift, alt, key)
        }
    }

    pub fn key(&self) -> Option<Key> {
        Key::from_name(&self.key)
    }

    pub fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        self.key() == Some(key)
            && modifiers.command == self.command
            && self.ctrl == (MAC && modifiers.ctrl)
            && modifiers.shift == self.shift
            && modifiers.alt == self.alt
    }

    /// The modifiers held for this shortcut, as egui reports them.
    pub fn modifiers(&self) -> Modifiers {
        Modifiers {
            alt: self.alt,
            ctrl: self.ctrl || (self.command && !MAC),
            shift: self.shift,
            mac_cmd: self.command && MAC,
            command: self.command,
        }
    }

    /// Takes a press of this shortcut from the input, true if there was one.
    pub fn consume(&self, input: &mut eframe::egui::InputState) -> bool {
        let mut found = false;
        input.events.retain(|e| match e {
            eframe::egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if self.matches(*key, *modifiers) => {
                found = true;
                false
            }
            _ => true,
        });
        found
    }

    /// Human readable form, e.g. "Ctrl+Shift+S" (or "⌘⇧S" on macOS).
    pub fn label(&self, mac: bool) -> String {
        let key = self
            .key()
            .map_or(self.key.clone(), |k| k.symbol_or_name().to_owned());
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push(if mac { "⌃" } else { "Ctrl" });
        }
        if self.command {
            parts.push(if mac { "⌘" } else { "Ctrl" });
        }
        if self.alt {
            parts.push(if mac { "⌥" } else { "Alt" });
        }
        if self.shift {
            parts.push(if mac { "⇧" } else { "Shift" });
        }
        if mac {
            format!("{}{key}", parts.concat())
        } else {
            parts.push(&key);
            parts.join("+")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preset {
    AudioStrada,
    ProTools,
    Logic,
    Reaper,
}

impl Preset {
    pub const ALL: [Preset; 4] = [
        Preset::AudioStrada,
        Preset::ProTools,
        Preset::Logic,
        Preset::Reaper,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Preset::AudioStrada => "AudioStrada",
            Preset::ProTools => "Pro Tools",
            Preset::Logic => "Logic Pro",
            Preset::Reaper => "Reaper",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keymap {
    pub preset: Preset,
    #[serde(deserialize_with = "crate::ui_prefs::known")]
    pub bindings: Vec<(Shortcut, Action)>,
    /// Defaults version the bindings were made from (0 when saved before versions existed).
    #[serde(default)]
    pub version: u32,
}

/// Bumped when default bindings are added, so saved keymaps get them; 19 is macOS's alone.
const VERSION: u32 = if MAC { 19 } else { 18 };

impl Default for Keymap {
    fn default() -> Self {
        Self::preset(Preset::AudioStrada)
    }
}

const fn k(command: bool, shift: bool, alt: bool, key: Key) -> (bool, bool, bool, Key) {
    (command, shift, alt, key)
}

/// (command, shift, alt, key) and the bound action.
type Binding = ((bool, bool, bool, Key), Action);

const PLAIN: bool = false;
const CMD: bool = true;

/// Bindings shared by every preset (file, undo, view, palette).
const COMMON: &[Binding] = &[
    (k(CMD, false, false, Key::N), Action::NewProject),
    (k(CMD, false, false, Key::O), Action::OpenProject),
    (k(CMD, false, false, Key::S), Action::Save),
    (k(CMD, true, false, Key::S), Action::SaveAs),
    (k(CMD, false, false, Key::I), Action::ImportAudio),
    (k(CMD, true, false, Key::E), Action::Export),
    (k(CMD, false, false, Key::Q), Action::Quit),
    (k(CMD, false, false, Key::Z), Action::Undo),
    (k(CMD, true, false, Key::Z), Action::Redo),
    (k(CMD, false, false, Key::A), Action::SelectAll),
    (k(CMD, false, false, Key::C), Action::Copy),
    (k(CMD, false, false, Key::X), Action::Cut),
    (k(CMD, false, false, Key::V), Action::Paste),
    (k(PLAIN, false, false, Key::Escape), Action::Deselect),
    (k(PLAIN, false, false, Key::Delete), Action::Delete),
    (k(PLAIN, false, false, Key::Backspace), Action::Delete),
    (k(PLAIN, false, false, Key::Space), Action::PlayPause),
    (k(PLAIN, false, false, Key::ArrowLeft), Action::NudgeLeft),
    (k(PLAIN, false, false, Key::ArrowRight), Action::NudgeRight),
    (k(CMD, true, false, Key::P), Action::CommandPalette),
    (k(CMD, false, false, Key::Comma), Action::Preferences),
    (k(CMD, true, false, Key::T), Action::AddTrack),
    (k(CMD, true, false, Key::N), Action::AddTracks),
    (k(CMD, true, false, Key::G), Action::ToggleGroups),
    (k(CMD, true, false, Key::D), Action::DuplicateTracks),
    (k(CMD, false, false, Key::Delete), Action::DeleteTracks),
    (k(CMD, false, false, Key::Backspace), Action::DeleteTracks),
    (
        k(CMD, false, false, Key::ArrowUp),
        Action::SelectPreviousTrack,
    ),
    (
        k(CMD, false, false, Key::ArrowDown),
        Action::SelectNextTrack,
    ),
    (k(PLAIN, false, true, Key::ArrowUp), Action::MoveTrackUp),
    (k(PLAIN, false, true, Key::ArrowDown), Action::MoveTrackDown),
    (k(PLAIN, true, true, Key::M), Action::MuteTracks),
    (k(PLAIN, true, true, Key::S), Action::SoloTracks),
    (k(PLAIN, true, true, Key::R), Action::ArmTracks),
    (k(CMD, false, false, Key::M), Action::DetachMixer),
    (k(CMD, false, false, Key::P), Action::DetachPianoRoll),
];

/// Panels: Alt and a number shows or hides them (added in version 1). Vertical zoom (added
/// in version 2): Ctrl+Shift arrows for the track height, Alt+Shift arrows for the waveforms.
const PANELS: &[Binding] = &[
    (k(CMD, false, true, Key::N), Action::NewProjectTab),
    (k(CMD, false, true, Key::O), Action::OpenProjectInTab),
    (k(CMD, false, false, Key::W), Action::CloseTab),
    (k(CMD, false, false, Key::Tab), Action::NextTab),
    (k(CMD, true, false, Key::Tab), Action::PreviousTab),
    (k(PLAIN, false, true, Key::Num1), Action::ShowMixer),
    (k(PLAIN, false, true, Key::Num2), Action::ShowPianoRoll),
    (k(PLAIN, false, true, Key::Num3), Action::ShowBrowser),
    (k(PLAIN, false, true, Key::Num4), Action::ShowInspector),
    (k(PLAIN, false, true, Key::Num5), Action::ShowMarkers),
    // The rack (added in version 12).
    (k(PLAIN, false, true, Key::Num6), Action::ShowRack),
    // Compact mixer (added in version 11).
    (k(PLAIN, true, true, Key::C), Action::CompactMixer),
    (k(CMD, true, false, Key::ArrowUp), Action::TallerTracks),
    (k(CMD, true, false, Key::ArrowDown), Action::ShorterTracks),
    (k(PLAIN, true, true, Key::ArrowUp), Action::WaveformZoomIn),
    (
        k(PLAIN, true, true, Key::ArrowDown),
        Action::WaveformZoomOut,
    ),
    // Clip processing (added in version 3).
    (k(CMD, false, false, Key::H), Action::Heal),
    (k(CMD, false, false, Key::U), Action::StripSilence),
    (k(CMD, true, false, Key::C), Action::Consolidate),
    // Editing, transport and windows (added in version 7).
    (k(PLAIN, false, false, Key::P), Action::TogglePunch),
    (k(PLAIN, true, false, Key::K), Action::MetronomeSettings),
    (k(PLAIN, false, true, Key::R), Action::ListenToReference),
    (k(PLAIN, false, false, Key::Q), Action::Quantize),
    (k(PLAIN, false, true, Key::P), Action::ProcessClips),
    (k(PLAIN, true, false, Key::R), Action::RangeFromClips),
    (k(CMD, true, false, Key::R), Action::CropToSelection),
    (k(CMD, true, false, Key::Delete), Action::RemoveSection),
    (k(PLAIN, true, false, Key::Delete), Action::ClearSection),
    (k(CMD, true, false, Key::Equals), Action::GridFiner),
    (k(CMD, true, false, Key::Minus), Action::GridCoarser),
    (k(CMD, false, true, Key::T), Action::AddStereoTrack),
    (k(CMD, true, false, Key::I), Action::AddInstrumentTrack),
    (k(CMD, true, false, Key::M), Action::NewMidiClip),
    (k(CMD, false, true, Key::I), Action::ImportMidi),
    (k(PLAIN, false, true, Key::Num0), Action::ShowTimeline),
    (k(PLAIN, true, true, Key::Num0), Action::WaveformZoomReset),
    (k(CMD, false, false, Key::Slash), Action::KeyboardShortcuts),
    // Timeline tools and zoom to the selection (added in version 13).
    (k(PLAIN, false, false, Key::Num1), Action::ToolSmart),
    (k(PLAIN, false, false, Key::Num2), Action::ToolRange),
    (k(PLAIN, false, false, Key::Num3), Action::ToolSplit),
    (k(PLAIN, false, false, Key::Num4), Action::ToolErase),
    (k(PLAIN, false, false, Key::Num5), Action::ToolMute),
    (k(PLAIN, false, false, Key::Z), Action::ZoomToSelection),
    // Fades (added in version 14).
    (k(CMD, false, false, Key::F), Action::Fades),
    (k(PLAIN, false, false, Key::Tab), Action::NextTransient),
    (k(PLAIN, true, false, Key::Tab), Action::PreviousTransient),
    // Route the selection to a new bus (added in version 17).
    (k(CMD, true, false, Key::B), Action::RouteToNewBus),
];

const AUDIOSTRADA: &[Binding] = &[
    (k(CMD, false, false, Key::G), Action::GroupTracks),
    (k(CMD, false, false, Key::Y), Action::Redo),
    (k(PLAIN, false, false, Key::S), Action::Split),
    (k(CMD, false, false, Key::D), Action::Duplicate),
    (k(PLAIN, false, false, Key::R), Action::Record),
    (k(PLAIN, false, false, Key::Home), Action::GoToStart),
    (k(PLAIN, false, false, Key::End), Action::GoToEnd),
    (k(PLAIN, false, false, Key::L), Action::ToggleLoop),
    (k(PLAIN, true, false, Key::L), Action::LoopSelection),
    (k(PLAIN, false, false, Key::K), Action::ToggleMetronome),
    (k(PLAIN, false, false, Key::M), Action::AddMarker),
    (k(PLAIN, false, false, Key::Period), Action::NextMarker),
    (k(PLAIN, false, false, Key::Comma), Action::PreviousMarker),
    (k(PLAIN, false, false, Key::Plus), Action::ZoomIn),
    (k(PLAIN, false, false, Key::Equals), Action::ZoomIn),
    (k(PLAIN, false, false, Key::Minus), Action::ZoomOut),
    (k(PLAIN, false, false, Key::F), Action::ZoomToFit),
    (k(PLAIN, false, false, Key::G), Action::ToggleSnap),
    (k(PLAIN, false, false, Key::F1), Action::ModeShuffle),
    (k(PLAIN, false, false, Key::F2), Action::ModeSlip),
    (k(PLAIN, false, false, Key::F4), Action::ModeGrid),
];

/// Pro Tools: Cmd+E separate, Cmd+D duplicate, Return to start, Cmd+Space record,
/// Cmd+[ / Cmd+] zoom, Enter adds a marker, F1/F2/F4 edit modes.
const PRO_TOOLS: &[Binding] = &[
    (k(CMD, false, false, Key::E), Action::Split),
    (k(CMD, false, false, Key::D), Action::Duplicate),
    (k(CMD, false, false, Key::Space), Action::Record),
    (k(PLAIN, false, false, Key::F12), Action::Record),
    (k(PLAIN, false, false, Key::Enter), Action::GoToStart),
    (k(PLAIN, false, false, Key::End), Action::GoToEnd),
    (k(CMD, true, false, Key::L), Action::ToggleLoop),
    (k(PLAIN, false, false, Key::Insert), Action::AddMarker),
    (k(CMD, false, false, Key::CloseBracket), Action::ZoomIn),
    (k(CMD, false, false, Key::OpenBracket), Action::ZoomOut),
    (k(CMD, false, true, Key::OpenBracket), Action::ZoomToFit),
    (k(PLAIN, false, false, Key::F1), Action::ModeShuffle),
    (k(PLAIN, false, false, Key::F2), Action::ModeSlip),
    (k(PLAIN, false, false, Key::F4), Action::ModeGrid),
];

/// Logic Pro: Cmd+T split at playhead, Cmd+D duplicate, R record, C cycle, Return to start,
/// Alt+' create marker, Cmd+arrows zoom, Z zoom to fit.
const LOGIC: &[Binding] = &[
    (k(CMD, false, false, Key::T), Action::Split),
    (k(CMD, false, false, Key::D), Action::Duplicate),
    (k(PLAIN, false, false, Key::R), Action::Record),
    (k(PLAIN, false, false, Key::Enter), Action::GoToStart),
    (k(PLAIN, false, false, Key::C), Action::ToggleLoop),
    (k(PLAIN, false, false, Key::K), Action::ToggleMetronome),
    (k(PLAIN, false, true, Key::Quote), Action::AddMarker),
    (k(PLAIN, false, true, Key::Period), Action::NextMarker),
    (k(PLAIN, false, true, Key::Comma), Action::PreviousMarker),
    (k(CMD, false, false, Key::ArrowRight), Action::ZoomIn),
    (k(CMD, false, false, Key::ArrowLeft), Action::ZoomOut),
    (k(CMD, false, false, Key::G), Action::ToggleSnap),
];

/// Reaper: S split, Ctrl+D duplicate, Ctrl+R record, R loop, M marker, Home/End,
/// +/- zoom, Alt+S snap.
const REAPER: &[Binding] = &[
    (k(CMD, false, false, Key::G), Action::GroupTracks),
    (k(PLAIN, false, false, Key::S), Action::Split),
    (k(CMD, false, false, Key::D), Action::Duplicate),
    (k(CMD, false, false, Key::R), Action::Record),
    (k(PLAIN, false, false, Key::Home), Action::GoToStart),
    (k(PLAIN, false, false, Key::End), Action::GoToEnd),
    (k(PLAIN, false, false, Key::R), Action::ToggleLoop),
    (k(PLAIN, false, false, Key::M), Action::AddMarker),
    (
        k(PLAIN, false, false, Key::CloseBracket),
        Action::NextMarker,
    ),
    (
        k(PLAIN, false, false, Key::OpenBracket),
        Action::PreviousMarker,
    ),
    (k(PLAIN, false, false, Key::Plus), Action::ZoomIn),
    (k(PLAIN, false, false, Key::Equals), Action::ZoomIn),
    (k(PLAIN, false, false, Key::Minus), Action::ZoomOut),
    (k(PLAIN, false, false, Key::Backtick), Action::ZoomToFit),
    (k(PLAIN, false, true, Key::S), Action::ToggleSnap),
];

impl Keymap {
    pub fn preset(preset: Preset) -> Self {
        let specific = match preset {
            Preset::AudioStrada => AUDIOSTRADA,
            Preset::ProTools => PRO_TOOLS,
            Preset::Logic => LOGIC,
            Preset::Reaper => REAPER,
        };
        let bindings = COMMON
            .iter()
            .chain(PANELS)
            .chain(specific)
            .map(|&(keys, action)| (Shortcut::preset(keys), action))
            .chain([(full_screen(), Action::ToggleFullscreen)])
            .collect();
        Self {
            preset,
            bindings,
            version: VERSION,
        }
    }

    /// Adds the default bindings that appeared since this keymap was saved, where their keys
    /// are still free.
    pub fn upgrade(&mut self) {
        if self.version < 5 {
            // Ctrl+M showed the mixer panel; it now puts the mixer in its window, Ctrl+P the
            // piano roll, wherever these keys are free.
            let ctrl_m = Shortcut::new(true, false, false, Key::M);
            for (shortcut, action) in &mut self.bindings {
                if *shortcut == ctrl_m && *action == Action::ShowMixer {
                    *action = Action::DetachMixer;
                }
            }
            for (key, action) in [
                (Key::M, Action::DetachMixer),
                (Key::P, Action::DetachPianoRoll),
            ] {
                let shortcut = Shortcut::new(true, false, false, key);
                if !self.bindings.iter().any(|(s, _)| *s == shortcut) {
                    self.bindings.push((shortcut, action));
                }
            }
        }
        if self.version < 8 {
            let key = full_screen();
            if !self.bindings.iter().any(|(s, _)| *s == key) {
                self.bindings.push((key, Action::ToggleFullscreen));
            }
        }
        if self.version < 18 && MAC {
            // Full screen leaves F11, the volume key of Mac keyboards, for Ctrl+Cmd+F.
            let f11 = Shortcut::new(false, false, false, Key::F11);
            let key = full_screen();
            if !self.bindings.iter().any(|(s, _)| *s == key) {
                for (shortcut, action) in &mut self.bindings {
                    if *shortcut == f11 && *action == Action::ToggleFullscreen {
                        *shortcut = key.clone();
                    }
                }
            }
        }
        if self.version < 19 && MAC {
            // The keys macOS keeps for itself never came (see `Shortcut::preset`).
            for &(keys, action) in PANELS {
                let (command, shift, alt, key) = keys;
                let (never, instead) = (
                    Shortcut::new(command, shift, alt, key),
                    Shortcut::preset(keys),
                );
                if never != instead && !self.bindings.iter().any(|(s, _)| *s == instead) {
                    for (shortcut, bound) in &mut self.bindings {
                        if *shortcut == never && *bound == action {
                            *shortcut = instead.clone();
                        }
                    }
                }
            }
        }
        for (version, key, action) in [
            (9, Key::N, Action::AddTracks),
            (10, Key::G, Action::ToggleGroups),
        ] {
            let shortcut = Shortcut::new(true, true, false, key);
            if self.version < version && !self.bindings.iter().any(|(s, _)| *s == shortcut) {
                self.bindings.push((shortcut, action));
            }
        }
        if self.version < VERSION {
            for &(keys, action) in PANELS {
                let shortcut = Shortcut::preset(keys);
                if !self.bindings.iter().any(|(s, _)| *s == shortcut) {
                    self.bindings.push((shortcut, action));
                }
            }
        }
        self.version = VERSION;
    }

    /// The transport's shortcuts as X keysyms and modifier masks (Shift 1, Ctrl 4, Alt 8),
    /// for plugin windows to hand them back.
    pub fn transport_keys(&self) -> Vec<(u32, u16)> {
        self.bindings
            .iter()
            .filter(|(s, a)| a.category() == "Transport" && !s.ctrl)
            .filter_map(|(s, _)| {
                let sym = keysym(s.key()?)?;
                let mods = u16::from(s.shift) | u16::from(s.command) << 2 | u16::from(s.alt) << 3;
                Some((sym, mods))
            })
            .collect()
    }

    /// Action bound to a key pressed in a plugin window (X keysym and modifier mask).
    pub fn action_for_keysym(&self, sym: u32, mods: u16) -> Option<Action> {
        let key = Key::ALL.iter().copied().find(|&k| keysym(k) == Some(sym))?;
        let modifiers = Modifiers {
            shift: mods & 1 != 0,
            ctrl: mods & 4 != 0 && !MAC,
            mac_cmd: mods & 4 != 0 && MAC,
            command: mods & 4 != 0,
            alt: mods & 8 != 0,
        };
        self.action_for(key, modifiers)
    }

    /// Action bound to a key press, if any.
    pub fn action_for(&self, key: Key, modifiers: Modifiers) -> Option<Action> {
        self.bindings
            .iter()
            .find(|(s, _)| s.matches(key, modifiers))
            .map(|(_, a)| *a)
    }

    /// Action bound to a key pressed on any keyboard: `key` is what it types, `physical` the key
    /// itself as a US keyboard names it. On an AZERTY keyboard the 4 types an apostrophe and the
    /// dot needs Shift: a digit's key is that digit, and a sign is itself however it is typed.
    pub fn action_for_press(
        &self,
        key: Key,
        physical: Option<Key>,
        modifiers: Modifiers,
    ) -> Option<Action> {
        self.action_for(key, modifiers)
            .or_else(|| {
                let place = physical.filter(|k| is_digit(*k) || *k == Key::Equals)?;
                self.action_for(place, modifiers)
            })
            .or_else(|| {
                let typed = modifiers.shift && is_sign(key) && physical.is_some_and(|k| k != key);
                let without = Modifiers {
                    shift: false,
                    ..modifiers
                };
                typed.then(|| self.action_for(key, without))?
            })
    }

    pub fn shortcuts_for(&self, action: Action) -> impl Iterator<Item = &Shortcut> {
        self.bindings
            .iter()
            .filter(move |(_, a)| *a == action)
            .map(|(s, _)| s)
    }

    /// First shortcut label of an action, for menus.
    pub fn label(&self, action: Action, mac: bool) -> Option<String> {
        self.shortcuts_for(action).next().map(|s| s.label(mac))
    }

    /// Binds `shortcut` to `action`, removing any other action it was bound to. Returns the
    /// action that lost the shortcut.
    pub fn bind(&mut self, shortcut: Shortcut, action: Action) -> Option<Action> {
        let previous = self
            .bindings
            .iter()
            .find(|(s, a)| *s == shortcut && *a != action)
            .map(|(_, a)| *a);
        self.bindings.retain(|(s, _)| *s != shortcut);
        self.bindings.push((shortcut, action));
        previous
    }

    pub fn clear(&mut self, action: Action) {
        self.bindings.retain(|(_, a)| *a != action);
    }

    /// Restores the preset bindings of one action.
    pub fn reset(&mut self, action: Action) {
        self.clear(action);
        for (shortcut, a) in Keymap::preset(self.preset).bindings {
            if a == action {
                self.bind(shortcut, a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(command: bool, shift: bool, alt: bool) -> Modifiers {
        Modifiers {
            alt,
            ctrl: command && !MAC,
            shift,
            mac_cmd: command && MAC,
            command,
        }
    }

    #[test]
    fn transport_keys_come_back_from_plugin_windows() {
        let keymap = Keymap::default();
        let keys = keymap.transport_keys();
        assert!(keys.contains(&(0x20, 0)), "Space plays");
        for (sym, mods) in keys {
            let action = keymap.action_for_keysym(sym, mods).unwrap();
            assert_eq!(action.category(), "Transport", "{sym:#x} {mods}");
        }
        assert_eq!(keymap.action_for_keysym(0x20, 0), Some(Action::PlayPause));
    }

    #[test]
    fn digits_and_signs_work_on_every_keyboard() {
        let keymap = Keymap::default();
        let press = |key, physical, (command, shift, alt)| {
            keymap.action_for_press(key, Some(physical), mods(command, shift, alt))
        };
        let (plain, alt, shift) = (
            (false, false, false),
            (false, false, true),
            (false, true, false),
        );
        // AZERTY: the 4 types an apostrophe, the 6 a dash.
        let erase = Some(Action::ToolErase);
        assert_eq!(press(Key::Quote, Key::Num4, plain), erase);
        assert_eq!(press(Key::Num4, Key::Num4, plain), erase);
        let inspector = Some(Action::ShowInspector);
        assert_eq!(press(Key::Quote, Key::Num4, alt), inspector);
        assert_eq!(press(Key::Minus, Key::Num6, alt), Some(Action::ShowRack));
        let out = Some(Action::ZoomOut);
        assert_eq!(press(Key::Minus, Key::Num6, plain), out, "typed as such");
        let next = Some(Action::NextMarker);
        assert_eq!(press(Key::Period, Key::Comma, shift), next);
        let help = Some(Action::KeyboardShortcuts);
        assert_eq!(press(Key::Slash, Key::Period, (true, true, false)), help);
        // QWERTY: plus is Shift and the equals key.
        assert_eq!(press(Key::Plus, Key::Equals, shift), Some(Action::ZoomIn));
        let finer = Some(Action::GridFiner);
        assert_eq!(press(Key::Plus, Key::Equals, (true, true, false)), finer);
        assert_eq!(press(Key::Period, Key::Period, shift), None);
        // Letters are those typed, never those of another keyboard.
        assert_eq!(
            press(Key::Q, Key::A, (true, false, false)),
            Some(Action::Quit)
        );
        assert_eq!(press(Key::W, Key::Z, plain), None);
    }

    #[test]
    fn a_press_is_taken_with_its_own_modifiers_only() {
        let press = |key, physical, modifiers| Event::Key {
            key,
            physical_key: Some(physical),
            pressed: true,
            repeat: false,
            modifiers,
        };
        let mut input = InputState::default();
        input.events = vec![
            press(Key::ArrowDown, Key::ArrowDown, Modifiers::SHIFT),
            press(Key::S, Key::S, Modifiers::ALT),
            press(Key::Quote, Key::Num4, Modifiers::NONE),
        ];
        let mut taken = |modifiers, key| take_press(&mut input, modifiers, key);
        assert!(!taken(Modifiers::NONE, Key::ArrowDown));
        assert!(taken(Modifiers::SHIFT, Key::ArrowDown));
        assert!(!taken(Modifiers::NONE, Key::S));
        assert!(taken(Modifiers::NONE, Key::Num4), "on an AZERTY keyboard");
        assert_eq!(input.events.len(), 1);
    }

    #[test]
    fn ctrl_m_and_ctrl_p_open_the_mixer_and_piano_roll_windows() {
        let ctrl = mods(true, false, false);
        let map = Keymap::preset(Preset::AudioStrada);
        assert_eq!(map.action_for(Key::M, ctrl), Some(Action::DetachMixer));
        assert_eq!(map.action_for(Key::P, ctrl), Some(Action::DetachPianoRoll));
        let mut saved = Keymap::preset(Preset::Reaper);
        saved.bindings.retain(|(s, _)| !s.matches(Key::P, ctrl));
        for (shortcut, action) in &mut saved.bindings {
            if shortcut.matches(Key::M, ctrl) {
                *action = Action::ShowMixer;
            }
        }
        saved.version = 3;
        saved.upgrade();
        assert_eq!(saved.action_for(Key::M, ctrl), Some(Action::DetachMixer));
        // A keymap saved without Ctrl+M gets it too.
        let mut without = Keymap::preset(Preset::AudioStrada);
        without.bindings.retain(|(s, _)| !s.matches(Key::M, ctrl));
        without.version = 4;
        without.upgrade();
        assert_eq!(without.action_for(Key::M, ctrl), Some(Action::DetachMixer));
        assert_eq!(
            saved.action_for(Key::P, ctrl),
            Some(Action::DetachPianoRoll)
        );
    }

    #[test]
    fn saved_keymaps_get_new_defaults_on_free_keys() {
        let mut keymap = Keymap::preset(Preset::AudioStrada);
        keymap
            .bindings
            .retain(|(s, _)| !s.matches(Key::Num1, mods(false, false, true)));
        keymap.bindings.retain(|(_, a)| *a != Action::ShowPianoRoll);
        keymap.bind(Shortcut::new(false, false, true, Key::Num2), Action::Undo);
        keymap.version = 0;
        keymap.upgrade();
        let alt = mods(false, false, true);
        assert_eq!(keymap.action_for(Key::Num1, alt), Some(Action::ShowMixer));
        assert_eq!(keymap.action_for(Key::Num2, alt), Some(Action::Undo));
        assert_eq!(keymap.version, VERSION);
    }

    #[test]
    fn saved_keymaps_get_the_full_screen_key() {
        let mut keymap = Keymap::preset(Preset::AudioStrada);
        keymap
            .bindings
            .retain(|(_, a)| *a != Action::ToggleFullscreen);
        keymap.version = 7;
        keymap.upgrade();
        assert_eq!(
            keymap.shortcuts_for(Action::ToggleFullscreen).next(),
            Some(&full_screen())
        );
    }

    #[test]
    fn full_screen_takes_ctrl_cmd_f_on_macos_and_f11_elsewhere() {
        let f11 = Shortcut::new(false, false, false, Key::F11);
        let mut saved = Keymap::preset(Preset::Logic);
        saved
            .bindings
            .retain(|(_, a)| *a != Action::ToggleFullscreen);
        saved.bindings.push((f11.clone(), Action::ToggleFullscreen));
        saved.version = 17;
        saved.upgrade();
        let fresh = Keymap::preset(Preset::Logic);
        for map in [&saved, &fresh] {
            assert_eq!(
                map.shortcuts_for(Action::ToggleFullscreen)
                    .collect::<Vec<_>>(),
                vec![&full_screen()]
            );
        }
        if MAC {
            assert_eq!(full_screen().label(true), "⌃⌘F");
            let cmd = mods(true, false, false);
            let ctrl_cmd = Modifiers { ctrl: true, ..cmd };
            assert_eq!(
                fresh.action_for(Key::F, ctrl_cmd),
                Some(Action::ToggleFullscreen)
            );
            assert_eq!(fresh.action_for(Key::F, cmd), Some(Action::Fades));
            assert_eq!(fresh.action_for(Key::F11, Modifiers::NONE), None);
        } else {
            assert_eq!(full_screen(), f11);
        }
    }

    #[test]
    fn the_keys_macos_keeps_for_itself_stay_on_control() {
        let moved = [
            (Key::H, false, Action::Heal),
            (Key::Tab, false, Action::NextTab),
            (Key::Tab, true, Action::PreviousTab),
        ];
        let mut saved = Keymap::preset(Preset::ProTools);
        for (key, shift, action) in moved {
            saved.clear(action);
            saved.bind(Shortcut::new(true, shift, false, key), action);
        }
        saved.version = 18;
        saved.upgrade();
        let control = |shift| Modifiers {
            ctrl: true,
            ..mods(!MAC, shift, false)
        };
        for map in [saved, Keymap::preset(Preset::ProTools)] {
            for (key, shift, action) in moved {
                assert_eq!(map.action_for(key, control(shift)), Some(action));
                assert_eq!(map.shortcuts_for(action).count(), 1, "{action:?}");
            }
            let label = if MAC { "⌃⇧Tab" } else { "Ctrl+Shift+Tab" };
            assert_eq!(map.label(Action::PreviousTab, MAC).as_deref(), Some(label));
        }
    }

    #[test]
    fn presets_have_no_conflicts() {
        for preset in Preset::ALL {
            let map = Keymap::preset(preset);
            let mut seen = std::collections::HashSet::new();
            for (shortcut, action) in &map.bindings {
                assert!(
                    shortcut.key().is_some(),
                    "{preset:?}: unknown key {}",
                    shortcut.key
                );
                assert!(
                    seen.insert(shortcut.clone()),
                    "{preset:?}: {} bound twice ({action:?})",
                    shortcut.label(false)
                );
            }
        }
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let map = Keymap::preset(Preset::AudioStrada);
        assert_eq!(
            map.action_for(Key::Z, mods(true, false, false)),
            Some(Action::Undo)
        );
        assert_eq!(
            map.action_for(Key::Z, mods(true, true, false)),
            Some(Action::Redo)
        );
        assert_eq!(
            map.action_for(Key::S, mods(false, false, false)),
            Some(Action::Split)
        );
        assert_eq!(map.action_for(Key::S, mods(false, false, true)), None);
    }

    #[test]
    fn presets_differ_where_daws_differ() {
        let split = |p| Keymap::preset(p).label(Action::Split, false);
        assert_eq!(split(Preset::ProTools).as_deref(), Some("Ctrl+E"));
        assert_eq!(split(Preset::Logic).as_deref(), Some("Ctrl+T"));
        assert_eq!(split(Preset::Reaper).as_deref(), Some("S"));
    }

    #[test]
    fn rebinding_steals_and_reset_restores() {
        let mut map = Keymap::preset(Preset::AudioStrada);
        let shortcut = Shortcut::new(false, false, false, Key::S);
        assert_eq!(
            map.bind(shortcut.clone(), Action::AddMarker),
            Some(Action::Split)
        );
        assert_eq!(
            map.action_for(Key::S, mods(false, false, false)),
            Some(Action::AddMarker)
        );
        assert_eq!(map.label(Action::Split, false), None);
        map.reset(Action::Split);
        assert_eq!(
            map.action_for(Key::S, mods(false, false, false)),
            Some(Action::Split)
        );
        assert_eq!(Shortcut::new(true, true, false, Key::S).label(true), "⌘⇧S");
    }

    #[test]
    fn keymap_round_trips_through_json() {
        let map = Keymap::preset(Preset::Reaper);
        let back: Keymap = serde_json::from_str(&serde_json::to_string(&map).unwrap()).unwrap();
        assert_eq!(back, map);
    }
}
