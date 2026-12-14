//! Audio workgroups (macOS): real-time threads the system schedules together with the audio
//! device's own. Apple silicon may otherwise run them on efficiency cores or at a low clock.
//! Elsewhere these types do nothing.

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

static DEVICE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Publishes the workgroup of the device running the engine (`os_workgroup_t`) for
/// [`DeviceMember`]s to join. It is retained for good: a thread may still be joined to it.
///
/// # Safety
/// `workgroup` is null or a live `os_workgroup_t`.
pub unsafe fn set_device_workgroup(workgroup: *mut c_void) {
    #[cfg(target_os = "macos")]
    if !workgroup.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { ffi::os_retain(workgroup) };
    }
    DEVICE.store(workgroup, Ordering::Release);
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Withdraws `workgroup` if it is still the one published (its stream stops).
pub fn clear_device_workgroup(workgroup: *mut c_void) {
    if !workgroup.is_null()
        && DEVICE
            .compare_exchange(
                workgroup,
                std::ptr::null_mut(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
    {
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
#[repr(C)]
struct Token {
    sig: u32,
    opaque: [u8; 36],
}

/// A thread's membership of the device's workgroup, following it as streams open and close.
/// Created, used and dropped on the same thread, and never moved once joined.
#[derive(Debug)]
pub struct DeviceMember {
    seen: u64,
    #[cfg(target_os = "macos")]
    joined: *mut c_void,
    #[cfg(target_os = "macos")]
    token: Token,
}

impl Default for DeviceMember {
    fn default() -> Self {
        Self::new()
    }
}

impl DeviceMember {
    pub const fn new() -> Self {
        Self {
            seen: 0,
            #[cfg(target_os = "macos")]
            joined: std::ptr::null_mut(),
            #[cfg(target_os = "macos")]
            token: Token {
                sig: 0,
                opaque: [0; 36],
            },
        }
    }

    /// Joins the device's current workgroup, leaving the previous one; cheap when unchanged.
    pub fn follow(&mut self) {
        let generation = GENERATION.load(Ordering::Acquire);
        if generation == self.seen {
            return;
        }
        self.seen = generation;
        #[cfg(target_os = "macos")]
        {
            self.leave();
            let workgroup = DEVICE.load(Ordering::Acquire);
            // SAFETY: published workgroups are never released; the token stays in place.
            if !workgroup.is_null()
                && unsafe { ffi::os_workgroup_join(workgroup, &mut self.token) } == 0
            {
                self.joined = workgroup;
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn leave(&mut self) {
        if !self.joined.is_null() {
            // SAFETY: joined on this thread with this token.
            unsafe { ffi::os_workgroup_leave(self.joined, &mut self.token) };
            self.joined = std::ptr::null_mut();
        }
    }
}

impl Drop for DeviceMember {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        self.leave();
    }
}

/// A workgroup of its own for a real-time thread of another process (a plugin host), told the
/// deadline of every block it serves.
#[derive(Debug)]
pub struct Interval {
    #[cfg(target_os = "macos")]
    workgroup: *mut c_void,
    #[cfg(target_os = "macos")]
    token: Token,
    #[cfg(target_os = "macos")]
    timebase: (u32, u32),
}

impl Interval {
    /// Creates a workgroup and joins it from the current thread, which must keep it and drop
    /// it; `None` where there is none.
    #[cfg_attr(
        target_os = "macos",
        allow(
            deprecated,
            reason = "libc's mach timebase rather than the mach2 crate"
        )
    )]
    pub fn join_new(name: &std::ffi::CStr) -> Option<Box<Self>> {
        #[cfg(target_os = "macos")]
        {
            let mut timebase = libc::mach_timebase_info { numer: 0, denom: 0 };
            // SAFETY: fills a valid struct.
            #[allow(
                deprecated,
                reason = "libc's mach timebase rather than the mach2 crate"
            )]
            unsafe {
                libc::mach_timebase_info(&mut timebase)
            };
            if timebase.numer == 0 {
                return None;
            }
            // SAFETY: a valid C string, the mach clock, default attributes.
            let workgroup = unsafe {
                ffi::AudioWorkIntervalCreate(
                    name.as_ptr(),
                    ffi::OS_CLOCK_MACH_ABSOLUTE_TIME,
                    std::ptr::null_mut(),
                )
            };
            if workgroup.is_null() {
                return None;
            }
            let mut interval = Box::new(Self {
                workgroup,
                token: Token {
                    sig: 0,
                    opaque: [0; 36],
                },
                timebase: (timebase.numer, timebase.denom),
            });
            // SAFETY: a workgroup just created; the token lives in the box.
            if unsafe { ffi::os_workgroup_join(workgroup, &mut interval.token) } != 0 {
                // SAFETY: created above, never joined.
                unsafe { ffi::os_release(workgroup) };
                std::mem::forget(interval);
                return None;
            }
            Some(interval)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = name;
            None
        }
    }

    /// Starts a block of work due within `budget` from now.
    #[cfg_attr(
        target_os = "macos",
        allow(deprecated, reason = "libc's mach clock rather than the mach2 crate")
    )]
    pub fn start(&self, budget: std::time::Duration) {
        #[cfg(target_os = "macos")]
        {
            let (numer, denom) = self.timebase;
            let ticks = (budget.as_nanos() * u128::from(denom) / u128::from(numer)) as u64;
            // SAFETY: a mach clock reading.
            let now = unsafe { libc::mach_absolute_time() };
            // SAFETY: joined on this thread.
            let _ = unsafe {
                ffi::os_workgroup_interval_start(
                    self.workgroup,
                    now,
                    now + ticks,
                    std::ptr::null_mut(),
                )
            };
        }
        #[cfg(not(target_os = "macos"))]
        let _ = budget;
    }

    /// Ends the block started last.
    pub fn finish(&self) {
        // SAFETY: joined on this thread.
        #[cfg(target_os = "macos")]
        let _ = unsafe { ffi::os_workgroup_interval_finish(self.workgroup, std::ptr::null_mut()) };
    }
}

impl Drop for Interval {
    fn drop(&mut self) {
        // SAFETY: joined on this thread with this token, created by us.
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::os_workgroup_leave(self.workgroup, &mut self.token);
            ffi::os_release(self.workgroup);
        }
    }
}

#[cfg(target_os = "macos")]
mod ffi {
    use super::Token;
    use std::ffi::{c_char, c_int, c_void};

    pub const OS_CLOCK_MACH_ABSOLUTE_TIME: u32 = 32;

    unsafe extern "C" {
        pub fn os_retain(object: *mut c_void) -> *mut c_void;
        pub fn os_release(object: *mut c_void);
        pub fn os_workgroup_join(wg: *mut c_void, token: *mut Token) -> c_int;
        pub fn os_workgroup_leave(wg: *mut c_void, token: *mut Token);
        pub fn os_workgroup_interval_start(
            wg: *mut c_void,
            start: u64,
            deadline: u64,
            data: *mut c_void,
        ) -> c_int;
        pub fn os_workgroup_interval_finish(wg: *mut c_void, data: *mut c_void) -> c_int;
    }

    #[link(name = "AudioToolbox", kind = "framework")]
    unsafe extern "C" {
        pub fn AudioWorkIntervalCreate(
            name: *const c_char,
            clock: u32,
            attr: *mut c_void,
        ) -> *mut c_void;
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn a_thread_joins_an_interval_of_its_own_and_reports_blocks() {
        let joined = std::thread::spawn(|| {
            let interval = super::Interval::join_new(c"test interval");
            if let Some(interval) = &interval {
                interval.start(std::time::Duration::from_millis(3));
                interval.finish();
            }
            interval.is_some()
        })
        .join()
        .unwrap();
        assert!(joined);
    }

    #[test]
    fn a_member_without_a_device_joins_nothing() {
        let mut member = super::DeviceMember::new();
        member.follow();
        assert!(member.joined.is_null());
    }
}
