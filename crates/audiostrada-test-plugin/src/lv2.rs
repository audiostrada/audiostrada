//! The same library as an LV2 plugin: a stereo gain with a latency, a third output playing its
//! left side inverted, and notes heard as their velocity once its worker thread has looked at
//! them. Its window sets the gain to a half and closes when the gain reaches its maximum.
#![allow(
    clippy::undocumented_unsafe_blocks,
    unsafe_op_in_unsafe_fn,
    reason = "a plugin is raw calls from its host, all of the same kind"
)]

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::slice;

pub const URI: &str = "http://audiostrada.com/test-gain";
pub const GAIN: u32 = 4;
pub const STEPS: u32 = 5;
/// The latency reported, in samples.
pub const LATENCY: u32 = 32;
/// The gain that closes the plugin's window, its maximum.
pub const CLOSES: f32 = 4.0;

const PORTS: usize = 10;
const WORKER: &CStr = c"http://lv2plug.in/ns/ext/worker#interface";
const IDLE: &CStr = c"http://lv2plug.in/ns/extensions/ui#idleInterface";

/// The `manifest.ttl` of a bundle holding this library as `binary`.
pub fn manifest(binary: &str) -> String {
    let port = |index: u32, kind: &str, symbol: &str, name: &str, more: &str| {
        format!(
            "[ a {kind} ; lv2:index {index} ; lv2:symbol \"{symbol}\" ; lv2:name \"{name}\" {more} ]"
        )
    };
    let input = |k: &str| format!("lv2:InputPort , {k}");
    let output = |k: &str| format!("lv2:OutputPort , {k}");
    let (audio, control) = ("lv2:AudioPort", "lv2:ControlPort");
    let range = |lo: f32, hi: f32, at: f32| {
        format!("; lv2:minimum {lo:.1} ; lv2:maximum {hi:.1} ; lv2:default {at:.1}")
    };
    let ports = [
        port(0, &input(audio), "in_l", "In L", ""),
        port(1, &input(audio), "in_r", "In R", ""),
        port(2, &output(audio), "out_l", "Out L", ""),
        port(3, &output(audio), "out_r", "Out R", ""),
        port(GAIN, &input(control), "gain", "Gain", &range(0.0, CLOSES, 1.0)),
        port(
            STEPS,
            &input(control),
            "steps",
            "Steps",
            &format!("{} ; lv2:portProperty lv2:integer , pprops:notOnGUI", range(0.0, 3.0, 2.0)),
        ),
        port(
            6,
            &output(control),
            "latency",
            "Latency",
            "; lv2:portProperty lv2:reportsLatency",
        ),
        port(
            7,
            &input("atom:AtomPort"),
            "midi",
            "MIDI",
            "; atom:bufferType atom:Sequence ; atom:supports <http://lv2plug.in/ns/ext/midi#MidiEvent>",
        ),
        port(8, &output(audio), "extra", "Extra", ""),
        port(9, &output("lv2:CVPort"), "cv", "CV", ""),
    ]
    .join(" , ");
    format!(
        "@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix ui: <http://lv2plug.in/ns/extensions/ui#> .
@prefix pprops: <http://lv2plug.in/ns/ext/port-props#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix foaf: <http://xmlns.com/foaf/0.1/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<{URI}> a lv2:Plugin ; lv2:binary <{binary}> ; rdfs:seeAlso <manifest.ttl> ;
  doap:name \"Test Gain\" ; doap:license <http://opensource.org/licenses/isc> ;
  doap:maintainer [ foaf:name \"AudioStrada\" ] ;
  ui:ui <{URI}#ui> ; lv2:port {ports} .
<{URI}#ui> a ui:X11UI ; ui:binary <{binary}> .
"
    )
}

#[repr(C)]
struct Feature {
    uri: *const c_char,
    data: *mut c_void,
}

#[repr(C)]
struct UridMap {
    handle: *mut c_void,
    map: unsafe extern "C" fn(*mut c_void, *const c_char) -> u32,
}

type Respond = unsafe extern "C" fn(*mut c_void, u32, *const c_void) -> u32;

#[repr(C)]
struct Schedule {
    handle: *mut c_void,
    work: Respond,
}

#[repr(C)]
struct WorkerInterface {
    work: unsafe extern "C" fn(*mut c_void, Respond, *mut c_void, u32, *const c_void) -> u32,
    work_response: Respond,
    end_run: Option<unsafe extern "C" fn(*mut c_void) -> u32>,
}

/// The data of the host's feature `uri`.
unsafe fn feature<T>(mut features: *const *const Feature, uri: &CStr) -> Option<*const T> {
    while !(*features).is_null() {
        if CStr::from_ptr((**features).uri) == uri {
            return Some((**features).data as *const T);
        }
        features = features.add(1);
    }
    None
}

struct Plugin {
    ports: [*mut f32; PORTS],
    midi: u32,
    schedule: *const Schedule,
    /// The velocity heard, as the worker answered.
    note: f32,
}

#[repr(C)]
struct Descriptor {
    uri: *const c_char,
    instantiate: unsafe extern "C" fn(
        *const Descriptor,
        f64,
        *const c_char,
        *const *const Feature,
    ) -> *mut c_void,
    connect_port: unsafe extern "C" fn(*mut c_void, u32, *mut c_void),
    activate: Option<unsafe extern "C" fn(*mut c_void)>,
    run: unsafe extern "C" fn(*mut c_void, u32),
    deactivate: Option<unsafe extern "C" fn(*mut c_void)>,
    cleanup: unsafe extern "C" fn(*mut c_void),
    extension_data: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}
unsafe impl Sync for Descriptor {}

unsafe extern "C" fn instantiate(
    _: *const Descriptor,
    rate: f64,
    _: *const c_char,
    features: *const *const Feature,
) -> *mut c_void {
    let map = feature::<UridMap>(features, c"http://lv2plug.in/ns/ext/urid#map");
    let schedule = feature::<Schedule>(features, c"http://lv2plug.in/ns/ext/worker#schedule");
    let (Some(map), Some(schedule), true) = (map, schedule, rate >= 8000.0) else {
        return null_mut();
    };
    let midi = c"http://lv2plug.in/ns/ext/midi#MidiEvent";
    Box::into_raw(Box::new(Plugin {
        ports: [null_mut(); PORTS],
        midi: ((*map).map)((*map).handle, midi.as_ptr()),
        schedule,
        note: 0.0,
    })) as *mut c_void
}

unsafe extern "C" fn connect_port(plugin: *mut c_void, port: u32, data: *mut c_void) {
    (&mut (*(plugin as *mut Plugin)).ports)[port as usize] = data as *mut f32;
}

unsafe extern "C" fn nothing(_: *mut c_void) {}

unsafe extern "C" fn run(plugin: *mut c_void, frames: u32) {
    let plugin = &mut *(plugin as *mut Plugin);
    let frames = frames as usize;
    // The sequence: its size and type, eight bytes, then each event's time, size, type, data.
    let sequence = plugin.ports[7] as *const u32;
    let end = *sequence as usize + 8;
    let mut at = 16;
    while at < end {
        let event = (sequence as *const u8).add(at);
        let (size, kind) = (
            *(event.add(8) as *const u32),
            *(event.add(12) as *const u32),
        );
        let data = slice::from_raw_parts(event.add(16), size as usize);
        if kind == plugin.midi && data[0] & 0xF0 == 0x90 {
            let schedule = &*plugin.schedule;
            (schedule.work)(schedule.handle, 1, &data[2] as *const u8 as *const c_void);
        }
        at += 16 + (size as usize).next_multiple_of(8);
    }
    let gain = *plugin.ports[GAIN as usize];
    for side in 0..2 {
        let input = slice::from_raw_parts(plugin.ports[side], frames);
        let out = slice::from_raw_parts_mut(plugin.ports[2 + side], frames);
        for (out, input) in out.iter_mut().zip(input) {
            *out = input * gain + plugin.note;
        }
    }
    for i in 0..frames {
        *plugin.ports[8].add(i) = -*plugin.ports[2].add(i);
        *plugin.ports[9].add(i) = 0.0;
    }
    *plugin.ports[6] = LATENCY as f32;
}

unsafe extern "C" fn cleanup(plugin: *mut c_void) {
    drop(Box::from_raw(plugin as *mut Plugin));
}

unsafe extern "C" fn work(
    _: *mut c_void,
    respond: Respond,
    handle: *mut c_void,
    size: u32,
    data: *const c_void,
) -> u32 {
    let velocity = f32::from(*(data as *const u8)) / 127.0;
    if size == 1 {
        respond(handle, 4, &velocity as *const f32 as *const c_void)
    } else {
        1
    }
}

unsafe extern "C" fn work_response(plugin: *mut c_void, _: u32, data: *const c_void) -> u32 {
    (*(plugin as *mut Plugin)).note = (data as *const f32).read_unaligned();
    0
}

unsafe extern "C" fn end_run(_: *mut c_void) -> u32 {
    0
}

unsafe extern "C" fn extension_data(uri: *const c_char) -> *const c_void {
    static INTERFACE: WorkerInterface = WorkerInterface {
        work,
        work_response,
        end_run: Some(end_run),
    };
    if CStr::from_ptr(uri) == WORKER {
        &INTERFACE as *const _ as *const c_void
    } else {
        null()
    }
}

static DESCRIPTOR: Descriptor = Descriptor {
    uri: c"http://audiostrada.com/test-gain".as_ptr(),
    instantiate,
    connect_port,
    activate: Some(nothing),
    run,
    deactivate: Some(nothing),
    cleanup,
    extension_data: Some(extension_data),
};

#[unsafe(no_mangle)]
extern "C" fn lv2_descriptor(index: u32) -> *const Descriptor {
    if index == 0 { &DESCRIPTOR } else { null() }
}

type Write = unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const c_void);

#[repr(C)]
struct Resize {
    handle: *mut c_void,
    resize: unsafe extern "C" fn(*mut c_void, i32, i32) -> i32,
}

struct Window {
    write: Write,
    controller: *mut c_void,
    resize: *const Resize,
    shown: u32,
    gain: f32,
}

#[repr(C)]
struct UiDescriptor {
    uri: *const c_char,
    instantiate: unsafe extern "C" fn(
        *const UiDescriptor,
        *const c_char,
        *const c_char,
        Write,
        *mut c_void,
        *mut *mut c_void,
        *const *const Feature,
    ) -> *mut c_void,
    cleanup: unsafe extern "C" fn(*mut c_void),
    port_event: unsafe extern "C" fn(*mut c_void, u32, u32, u32, *const c_void),
    extension_data: unsafe extern "C" fn(*const c_char) -> *const c_void,
}
unsafe impl Sync for UiDescriptor {}

unsafe extern "C" fn ui_instantiate(
    _: *const UiDescriptor,
    _: *const c_char,
    _: *const c_char,
    write: Write,
    controller: *mut c_void,
    _: *mut *mut c_void,
    features: *const *const Feature,
) -> *mut c_void {
    let resize = feature::<Resize>(features, c"http://lv2plug.in/ns/extensions/ui#resize");
    let Some(resize) = resize else {
        return null_mut();
    };
    ((*resize).resize)((*resize).handle, 320, 200);
    Box::into_raw(Box::new(Window {
        write,
        controller,
        resize,
        shown: 0,
        gain: 0.0,
    })) as *mut c_void
}

unsafe extern "C" fn ui_cleanup(window: *mut c_void) {
    drop(Box::from_raw(window as *mut Window));
}

unsafe extern "C" fn ui_port_event(
    window: *mut c_void,
    port: u32,
    _: u32,
    _: u32,
    data: *const c_void,
) {
    if port == GAIN {
        (*(window as *mut Window)).gain = *(data as *const f32);
    }
}

unsafe extern "C" fn ui_idle(window: *mut c_void) -> i32 {
    let window = &mut *(window as *mut Window);
    window.shown += 1;
    if window.shown == 2 {
        let half = 0.5f32;
        let value = &half as *const f32 as *const c_void;
        (window.write)(window.controller, GAIN, 4, 0, value);
        // Of another protocol: the host leaves it.
        (window.write)(window.controller, GAIN, 8, 7, value);
        ((*window.resize).resize)((*window.resize).handle, 400, 240);
    }
    i32::from(window.gain >= CLOSES)
}

unsafe extern "C" fn ui_extension(uri: *const c_char) -> *const c_void {
    static INTERFACE: unsafe extern "C" fn(*mut c_void) -> i32 = ui_idle;
    if CStr::from_ptr(uri) == IDLE {
        &INTERFACE as *const _ as *const c_void
    } else {
        null()
    }
}

static UI: UiDescriptor = UiDescriptor {
    uri: c"http://audiostrada.com/test-gain#ui".as_ptr(),
    instantiate: ui_instantiate,
    cleanup: ui_cleanup,
    port_event: ui_port_event,
    extension_data: ui_extension,
};

#[unsafe(no_mangle)]
extern "C" fn lv2ui_descriptor(index: u32) -> *const UiDescriptor {
    if index == 0 { &UI } else { null() }
}
