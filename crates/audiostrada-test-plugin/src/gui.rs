//! The CLAP plugin's window: nothing drawn, but the calls a real one makes to its host. While it
//! is open, a timer, a file descriptor and a callback each lower the gain once, by 1, 2 and 4 dB,
//! which tells the tests that the host served them.

use std::ffi::{CStr, c_char};
use std::sync::Mutex;

use clap_sys::ext::gui::{
    CLAP_EXT_GUI, CLAP_WINDOW_API_COCOA, CLAP_WINDOW_API_WIN32, CLAP_WINDOW_API_X11, clap_host_gui,
    clap_plugin_gui, clap_window,
};
use clap_sys::ext::latency::{CLAP_EXT_LATENCY, clap_host_latency};
use clap_sys::ext::params::{CLAP_EXT_PARAMS, CLAP_PARAM_RESCAN_VALUES, clap_host_params};
use clap_sys::ext::timer_support::{
    CLAP_EXT_TIMER_SUPPORT, clap_host_timer_support, clap_plugin_timer_support,
};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;
use clap_sys::plugin::clap_plugin;

use crate::{Gain, MAX_DB, MIN_DB};

/// What the window asked of the host.
#[derive(Default)]
pub(crate) struct Window {
    timer: Option<clap_id>,
    floating: bool,
    #[cfg(unix)]
    pipe: Option<(std::io::PipeReader, std::io::PipeWriter)>,
}

pub(crate) type Slot = Mutex<Window>;

/// The host's side of an extension.
///
/// # Safety
/// `T` must be the host structure of `id`.
unsafe fn of_host<T>(host: *const clap_host, id: &CStr) -> Option<&'static T> {
    // SAFETY: the host outlives the plugin, and so do its extensions.
    unsafe { ((*host).get_extension?(host, id.as_ptr()) as *const T).as_ref() }
}

/// # Safety
/// `plugin` must be one this library created.
unsafe fn lower(plugin: *const clap_plugin, db: f64) {
    // SAFETY: as above.
    let gain = unsafe { Gain::of(plugin) };
    gain.set_db(gain.db() - db);
}

/// Its window is one of its own at the lowest gain, else one put in the host's.
unsafe extern "C" fn is_api_supported(
    plugin: *const clap_plugin,
    api: *const c_char,
    floating: bool,
) -> bool {
    let wanted = if cfg!(windows) {
        CLAP_WINDOW_API_WIN32
    } else if cfg!(target_os = "macos") {
        CLAP_WINDOW_API_COCOA
    } else {
        CLAP_WINDOW_API_X11
    };
    // SAFETY: a plugin of this library and a C string of the host.
    unsafe { CStr::from_ptr(api) == wanted && floating == (Gain::of(plugin).db() == MIN_DB) }
}

/// Refused at the highest gain.
unsafe extern "C" fn create(plugin: *const clap_plugin, _: *const c_char, floating: bool) -> bool {
    // SAFETY: a plugin of this library, and its host's functions.
    unsafe {
        let gain = Gain::of(plugin);
        if gain.db() == MAX_DB {
            return false;
        }
        let host = gain.host;
        let mut window = gain.window.lock().expect("not poisoned");
        window.floating = floating;
        if let Some(timers) = of_host::<clap_host_timer_support>(host, CLAP_EXT_TIMER_SUPPORT)
            && let Some(register) = timers.register_timer
        {
            let mut id = 0;
            window.timer = register(host, 15, &mut id).then_some(id);
        }
        #[cfg(unix)]
        fds::register(host, &mut window);
        if let Some(callback) = (*host).request_callback {
            callback(host);
        }
    }
    true
}

unsafe extern "C" fn destroy(plugin: *const clap_plugin) {
    // SAFETY: as in `create`.
    unsafe {
        let gain = Gain::of(plugin);
        stop_timer(gain);
        #[cfg(unix)]
        fds::unregister(gain.host, &mut gain.window.lock().expect("not poisoned"));
    }
}

/// # Safety
/// The host of `gain` must be alive.
unsafe fn stop_timer(gain: &Gain) {
    let timer = gain.window.lock().expect("not poisoned").timer.take();
    // SAFETY: as above.
    unsafe {
        if let Some(id) = timer
            && let Some(timers) =
                of_host::<clap_host_timer_support>(gain.host, CLAP_EXT_TIMER_SUPPORT)
            && let Some(unregister) = timers.unregister_timer
        {
            unregister(gain.host, id);
        }
    }
}

unsafe extern "C" fn get_size(_: *const clap_plugin, width: *mut u32, height: *mut u32) -> bool {
    // SAFETY: the host gives where to write.
    unsafe { (*width, *height) = (320, 200) };
    true
}

unsafe extern "C" fn set_window(_: *const clap_plugin, window: *const clap_window) -> bool {
    !window.is_null()
}

unsafe extern "C" fn suggest_title(_: *const clap_plugin, _: *const c_char) {}

/// Asks for all a real window may ask for once shown.
unsafe extern "C" fn show(plugin: *const clap_plugin) -> bool {
    // SAFETY: as in `create`.
    unsafe {
        let host = Gain::of(plugin).host;
        if let Some(gui) = of_host::<clap_host_gui>(host, CLAP_EXT_GUI)
            && let (Some(resize), Some(show)) = (gui.request_resize, gui.request_show)
        {
            show(host);
            resize(host, 400, 300);
        }
        if let Some(latency) = of_host::<clap_host_latency>(host, CLAP_EXT_LATENCY)
            && let Some(changed) = latency.changed
        {
            changed(host);
        }
        if let Some(params) = of_host::<clap_host_params>(host, CLAP_EXT_PARAMS)
            && let Some(rescan) = params.rescan
        {
            rescan(host, CLAP_PARAM_RESCAN_VALUES);
        }
        if let Some(restart) = (*host).request_restart {
            restart(host);
        }
    }
    true
}

unsafe extern "C" fn hide(_: *const clap_plugin) -> bool {
    true
}

pub(crate) static GUI: clap_plugin_gui = clap_plugin_gui {
    is_api_supported: Some(is_api_supported),
    get_preferred_api: None,
    create: Some(create),
    destroy: Some(destroy),
    set_scale: None,
    get_size: Some(get_size),
    can_resize: None,
    get_resize_hints: None,
    adjust_size: None,
    set_size: None,
    set_parent: Some(set_window),
    set_transient: Some(set_window),
    suggest_title: Some(suggest_title),
    show: Some(show),
    hide: Some(hide),
};

/// Once; a window of its own then closes by itself, as if clicked away.
unsafe extern "C" fn on_timer(plugin: *const clap_plugin, _: clap_id) {
    // SAFETY: as in `create`.
    unsafe {
        lower(plugin, 1.0);
        let gain = Gain::of(plugin);
        stop_timer(gain);
        if gain.window.lock().expect("not poisoned").floating
            && let Some(gui) = of_host::<clap_host_gui>(gain.host, CLAP_EXT_GUI)
            && let Some(closed) = gui.closed
        {
            closed(gain.host, true);
        }
    }
}

pub(crate) static TIMER: clap_plugin_timer_support = clap_plugin_timer_support {
    on_timer: Some(on_timer),
};

pub(crate) unsafe extern "C" fn on_main_thread(plugin: *const clap_plugin) {
    // SAFETY: a plugin of this library.
    unsafe { lower(plugin, 4.0) };
}

#[cfg(unix)]
pub(crate) mod fds {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;

    use clap_sys::ext::posix_fd_support::{
        CLAP_EXT_POSIX_FD_SUPPORT, CLAP_POSIX_FD_READ, clap_host_posix_fd_support,
        clap_plugin_posix_fd_support, clap_posix_fd_flags,
    };

    use super::*;

    /// A pipe with a byte waiting.
    pub(super) unsafe fn register(host: *const clap_host, window: &mut Window) {
        let Ok((reader, mut writer)) = std::io::pipe() else {
            return;
        };
        let _ = writer.write_all(&[1]);
        // SAFETY: the host's own functions.
        unsafe {
            if let Some(fds) =
                of_host::<clap_host_posix_fd_support>(host, CLAP_EXT_POSIX_FD_SUPPORT)
                && let (Some(register), Some(modify)) = (fds.register_fd, fds.modify_fd)
            {
                register(host, reader.as_raw_fd(), 0);
                modify(host, reader.as_raw_fd(), CLAP_POSIX_FD_READ);
            }
        }
        window.pipe = Some((reader, writer));
    }

    pub(super) unsafe fn unregister(host: *const clap_host, window: &mut Window) {
        let Some((reader, _)) = window.pipe.take() else {
            return;
        };
        // SAFETY: the host's own functions.
        unsafe {
            if let Some(fds) =
                of_host::<clap_host_posix_fd_support>(host, CLAP_EXT_POSIX_FD_SUPPORT)
                && let Some(unregister) = fds.unregister_fd
            {
                unregister(host, reader.as_raw_fd());
            }
        }
    }

    unsafe extern "C" fn on_fd(plugin: *const clap_plugin, fd: i32, flags: clap_posix_fd_flags) {
        // SAFETY: a plugin of this library.
        let gain = unsafe { Gain::of(plugin) };
        let mut window = gain.window.lock().expect("not poisoned");
        if let Some((reader, _)) = &mut window.pipe
            && reader.as_raw_fd() == fd
            && flags & CLAP_POSIX_FD_READ != 0
            && reader.read_exact(&mut [0]).is_ok()
        {
            drop(window);
            // SAFETY: as above.
            unsafe { lower(plugin, 2.0) };
        }
    }

    pub(crate) static FD: clap_plugin_posix_fd_support =
        clap_plugin_posix_fd_support { on_fd: Some(on_fd) };
}
