//! What draws the windows on Windows, where some Vulkan or OpenGL drivers fail and may take the
//! whole process down. A marker file is held while the main window opens: found by the next
//! start, it means that the last one failed, and DirectX 12 alone is used from then on.
//! Elsewhere the choice stays with wgpu.

use std::fs::{File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use eframe::wgpu::Backends;
use serde::{Deserialize, Serialize};

/// The passes of the main window after which its first frames were shown.
const FIRST_FRAMES: u32 = 3;

/// Development aid: makes the window fail to open, to try what follows. `crash` or `error` for
/// every choice but DirectX 12, `crash-all` or `error-all` for it too.
const FAIL_ENV: &str = "AUDIOSTRADA_GRAPHICS_FAIL";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Graphics {
    /// wgpu examines Vulkan, DirectX 12 and OpenGL.
    #[default]
    Automatic,
    DirectX12,
    Vulkan,
}

impl Graphics {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::DirectX12, Self::Vulkan];

    /// Its name on the command line and in the marker.
    pub fn id(self) -> &'static str {
        match self {
            Self::Automatic => "auto",
            Self::DirectX12 => "dx12",
            Self::Vulkan => "vulkan",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|g| g.id() == id)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Automatic => crate::i18n::tr("Automatic"),
            Self::DirectX12 => "DirectX 12",
            Self::Vulkan => "Vulkan",
        }
    }

    /// The only backends to load, none to leave the choice to wgpu.
    fn backends(self) -> Option<Backends> {
        match self {
            Self::Automatic => None,
            Self::DirectX12 => Some(Backends::DX12),
            Self::Vulkan => Some(Backends::VULKAN),
        }
    }
}

/// What the last start left to tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastStart {
    Fine,
    /// It failed: DirectX 12 is used from now on.
    FellBack,
    /// It failed with DirectX 12 already.
    Failed,
}

/// The start under way, until its first frames.
#[derive(Debug)]
struct Marker {
    path: PathBuf,
    /// Locked, so that another AudioStrada does not take this start for a failed one.
    file: File,
    graphics: Graphics,
    frames: u32,
}

static MARKER: Mutex<Option<Marker>> = Mutex::new(None);

fn marker() -> MutexGuard<'static, Option<Marker>> {
    MARKER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Chooses what draws this start, from the command line's choice, else the preference and how
/// the last start went. `WGPU_BACKEND` goes before them all. An imposed choice is not watched.
pub fn begin(imposed: Option<Graphics>, preference: Graphics) -> (Graphics, LastStart) {
    if !cfg!(windows) || std::env::var_os("WGPU_BACKEND").is_some() {
        return (Graphics::Automatic, LastStart::Fine);
    }
    if let Some(graphics) = imposed {
        return (graphics, LastStart::Fine);
    }
    let Some(path) = audiostrada_core::profile::state_dir()
        .map(|d| d.join("audiostrada").join("graphics-start"))
    else {
        return (preference, LastStart::Fine);
    };
    let Some((file, failed)) = take(&path) else {
        return (preference, LastStart::Fine);
    };
    let (graphics, last) = decide(preference, failed);
    *marker() = Some(Marker {
        path,
        file,
        graphics,
        frames: 0,
    });
    (graphics, last)
}

fn decide(preference: Graphics, failed: Option<Graphics>) -> (Graphics, LastStart) {
    match failed {
        None => (preference, LastStart::Fine),
        Some(Graphics::DirectX12) => (preference, LastStart::Failed),
        Some(_) => (Graphics::DirectX12, LastStart::FellBack),
    }
}

/// The marker, locked and emptied, and what the start that left it was using; `None` when
/// another AudioStrada is starting, or when it cannot be written.
fn take(path: &Path) -> Option<(File, Option<Graphics>)> {
    std::fs::create_dir_all(path.parent()?).ok()?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .ok()?;
    file.try_lock().ok()?;
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    file.set_len(0).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    Some((file, Graphics::from_id(text.trim())))
}

/// Just before the window opens: what fails from here on may come from the graphics.
pub(crate) fn opening(graphics: Graphics, options: &mut eframe::NativeOptions) {
    if let Some(backends) = graphics.backends()
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup
    {
        setup.instance_descriptor.backends = backends;
    }
    if cfg!(windows) {
        tracing::info!("opening the window, graphics: {}", graphics.id());
    }
    if let Some(marker) = marker().as_mut() {
        let written = marker
            .file
            .write_all(marker.graphics.id().as_bytes())
            // A driver may take the whole system down.
            .and_then(|()| marker.file.sync_all());
        if let Err(e) = written {
            tracing::warn!("cannot note the start in {}: {e}", marker.path.display());
        }
    }
}

/// The failure asked for by `AUDIOSTRADA_GRAPHICS_FAIL`.
pub(crate) fn simulated_failure(graphics: Graphics) -> Result<(), String> {
    let Ok(kind) = std::env::var(FAIL_ENV) else {
        return Ok(());
    };
    let kind = match kind.strip_suffix("-all") {
        Some(kind) => kind,
        None if graphics == Graphics::DirectX12 => return Ok(()),
        None => &kind,
    };
    match kind {
        "crash" => std::process::abort(),
        "error" => Err(format!("simulated by {FAIL_ENV}")),
        _ => Ok(()),
    }
}

/// A pass of the main window: past the first ones, the start went well.
pub(crate) fn frame() {
    let mut marker = marker();
    if let Some(start) = marker.as_mut() {
        start.frames += 1;
        if start.frames >= FIRST_FRAMES
            && let Some(start) = marker.take()
        {
            remove(start);
        }
    }
}

/// The window was closed normally, however soon.
pub(crate) fn closed() {
    if let Some(start) = marker().take() {
        remove(start);
    }
}

fn remove(start: Marker) {
    // Still locked, so that no other start reads it meanwhile.
    if let Err(e) = std::fs::remove_file(&start.path) {
        tracing::warn!("cannot remove {}: {e}", start.path.display());
        let _ = start.file.set_len(0);
    }
}

/// After an error: whether AudioStrada should start again, on DirectX 12. The marker is then left
/// to the next start, which falls back as after a crash.
pub fn start_again() -> bool {
    match marker().take() {
        Some(start) if start.graphics == Graphics::DirectX12 => {
            remove(start);
            false
        }
        Some(_) => true,
        // The window had opened, or the choice was imposed.
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_start_falls_back_on_directx_12() {
        use Graphics::{Automatic, DirectX12, Vulkan};
        assert_eq!(decide(Automatic, None), (Automatic, LastStart::Fine));
        assert_eq!(decide(Vulkan, None), (Vulkan, LastStart::Fine));
        for failed in [Automatic, Vulkan] {
            assert_eq!(
                decide(failed, Some(failed)),
                (DirectX12, LastStart::FellBack)
            );
        }
        assert_eq!(
            decide(DirectX12, Some(DirectX12)),
            (DirectX12, LastStart::Failed)
        );
    }

    #[test]
    fn a_marker_tells_a_failed_start_from_one_under_way() {
        let path = audiostrada_core::scratch::dir("graphics-marker").join("graphics-start");
        let (mut file, failed) = take(&path).unwrap();
        assert_eq!(failed, None, "nothing left by an earlier start");
        file.write_all(Graphics::Vulkan.id().as_bytes()).unwrap();
        assert!(take(&path).is_none(), "a start is under way");
        // The process ends without removing it.
        drop(file);
        let (file, failed) = take(&path).unwrap();
        assert_eq!(failed, Some(Graphics::Vulkan));
        // Ended before the window opened: not the graphics.
        drop(file);
        assert_eq!(take(&path).unwrap().1, None);
    }

    #[test]
    fn every_choice_is_found_by_its_id() {
        for graphics in Graphics::ALL {
            assert_eq!(Graphics::from_id(graphics.id()), Some(graphics));
        }
        assert_eq!(Graphics::from_id(""), None);
    }
}
