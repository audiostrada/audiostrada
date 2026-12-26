//! The same library as a VST3 plugin: a stereo gain in two objects, as most are, that talk
//! through the host. Its key is added to its output, a second output plays it inverted, a note
//! held adds its velocity. Choosing its sound two halves its gain and gives it a latency, from
//! its controller only, as a preset chosen in a plugin's window does.
#![allow(
    non_snake_case,
    clippy::unnecessary_cast,
    clippy::undocumented_unsafe_blocks,
    clippy::missing_safety_doc,
    unsafe_op_in_unsafe_fn,
    reason = "a plugin is raw calls from its host, all of the same kind"
)]

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::ptr::null_mut;
use std::slice;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use ::vst3::Steinberg::Linux::IRunLoopTrait as _;
use ::vst3::Steinberg::Vst::*;
use ::vst3::Steinberg::*;
use ::vst3::{Class, ComPtr, ComRef, ComWrapper, uid};

pub const GAIN: u32 = 10;
/// The sound chosen: one, or two past the middle.
pub const SOUND: u32 = 11;
/// What the processor last played, for display only.
pub const METER: u32 = 12;
/// The latency of the second sound, in samples.
pub const LATENCY: u32 = 64;
/// The editor's size when opened, then once its timer has run.
pub const SIZES: [(i32, i32); 2] = [(320, 200), (400, 240)];

const PROCESSOR: TUID = uid(0x41535450, 0x54224A00, 0xAA69301A, 0x00000001);
const CONTROLLER: TUID = uid(0x41535443, 0x54224A00, 0xAA69301A, 0x00000002);
/// A plugin whose processor refuses to start.
const BROKEN: TUID = uid(0x41535442, 0x54224A00, 0xAA69301A, 0x00000003);

fn text(from: &str, to: &mut [c_char]) {
    for (to, from) in to.iter_mut().zip(from.bytes().chain([0])) {
        *to = from as c_char;
    }
}

fn wide(from: &str, to: &mut [TChar]) {
    for (to, from) in to.iter_mut().zip(from.encode_utf16().chain([0])) {
        *to = from as TChar;
    }
}

unsafe fn read(state: *mut IBStream, to: &mut [u8]) -> bool {
    let mut n = 0;
    ComRef::from_raw(state).is_some_and(|s| {
        s.read(to.as_mut_ptr().cast(), to.len() as i32, &mut n) == kResultOk
            && n as usize == to.len()
    })
}

unsafe fn write(state: *mut IBStream, from: &[u8]) -> tresult {
    match ComRef::from_raw(state) {
        Some(s) => s.write(from.as_ptr() as *mut c_void, from.len() as i32, null_mut()),
        None => kInvalidArgument,
    }
}

#[derive(Default)]
struct Processor {
    broken: bool,
    gain: AtomicU64,
    note: AtomicU32,
    latency: AtomicU32,
    second_output: AtomicBool,
}

impl Class for Processor {
    type Interfaces = (IComponent, IAudioProcessor, IConnectionPoint);
}

impl IPluginBaseTrait for Processor {
    unsafe fn initialize(&self, host: *mut FUnknown) -> tresult {
        self.gain.store(1f64.to_bits(), Ordering::Relaxed);
        let named = ComRef::from_raw(host)
            .and_then(|h| h.cast::<IHostApplication>())
            .is_some_and(|h| {
                let mut name: String128 = [0; 128];
                h.getName(&mut name) == kResultOk && name[0] == TChar::from(b'A')
            });
        if named && !self.broken {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IConnectionPointTrait for Processor {
    unsafe fn connect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }

    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        kResultOk
    }

    /// The controller tells the latency of the sound chosen.
    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        let mut latency = 0;
        if let Some(m) = ComRef::from_raw(message)
            && let Some(a) = ComRef::from_raw(m.getAttributes())
            && a.getInt(c"latency".as_ptr(), &mut latency) == kResultOk
        {
            self.latency.store(latency as u32, Ordering::Relaxed);
            return kResultOk;
        }
        kResultFalse
    }
}

impl IComponentTrait for Processor {
    unsafe fn getControllerClassId(&self, id: *mut TUID) -> tresult {
        *id = CONTROLLER;
        kResultOk
    }

    unsafe fn setIoMode(&self, _: IoMode) -> tresult {
        kResultOk
    }

    unsafe fn getBusCount(&self, media: MediaType, dir: BusDirection) -> i32 {
        if media == MediaTypes_::kAudio as MediaType {
            2
        } else {
            i32::from(dir == BusDirections_::kInput as BusDirection)
        }
    }

    unsafe fn getBusInfo(
        &self,
        media: MediaType,
        dir: BusDirection,
        index: i32,
        bus: *mut BusInfo,
    ) -> tresult {
        if media != MediaTypes_::kAudio as MediaType || !(0..2).contains(&index) {
            return kInvalidArgument;
        }
        let input = dir == BusDirections_::kInput as BusDirection;
        let bus = &mut *bus;
        (bus.mediaType, bus.direction, bus.channelCount) = (media, dir, 2);
        bus.busType = if index == 0 {
            BusTypes_::kMain
        } else {
            BusTypes_::kAux
        } as BusType;
        let names = if input {
            ["Input", "Key"]
        } else {
            ["Output", "Inverted"]
        };
        wide(names[index as usize], &mut bus.name);
        kResultOk
    }

    unsafe fn getRoutingInfo(&self, _: *mut RoutingInfo, _: *mut RoutingInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn activateBus(
        &self,
        media: MediaType,
        dir: BusDirection,
        index: i32,
        on: TBool,
    ) -> tresult {
        if media == MediaTypes_::kAudio as MediaType
            && dir == BusDirections_::kOutput as BusDirection
            && index == 1
        {
            self.second_output.store(on != 0, Ordering::Relaxed);
        }
        kResultOk
    }

    unsafe fn setActive(&self, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let mut gain = [0; 8];
        if !read(state, &mut gain) {
            return kResultFalse;
        }
        self.gain.store(u64::from_le_bytes(gain), Ordering::Relaxed);
        kResultOk
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        write(state, &self.gain.load(Ordering::Relaxed).to_le_bytes())
    }
}

impl IAudioProcessorTrait for Processor {
    unsafe fn setBusArrangements(
        &self,
        _: *mut SpeakerArrangement,
        ins: i32,
        _: *mut SpeakerArrangement,
        outs: i32,
    ) -> tresult {
        if (ins, outs) == (2, 2) {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getBusArrangement(
        &self,
        _: BusDirection,
        index: i32,
        to: *mut SpeakerArrangement,
    ) -> tresult {
        if index > 1 {
            return kInvalidArgument;
        }
        *to = SpeakerArr::kStereo;
        kResultOk
    }

    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as i32 {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn getLatencySamples(&self) -> u32 {
        self.latency.load(Ordering::Relaxed)
    }

    /// Refuses the rates it does not know, as some plugins do.
    unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
        if (*setup).sampleRate >= 8000.0 {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn setProcessing(&self, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let data = &*data;
        if let Some(changes) = ComRef::from_raw(data.inputParameterChanges) {
            for i in 0..changes.getParameterCount() {
                let Some(queue) = ComRef::from_raw(changes.getParameterData(i)) else {
                    continue;
                };
                let (mut at, mut value) = (0, 0.0);
                let last = queue.getPointCount() - 1;
                if queue.getParameterId() == GAIN
                    && queue.getPoint(last, &mut at, &mut value) == kResultOk
                {
                    self.gain.store(value.to_bits(), Ordering::Relaxed);
                }
            }
        }
        if let Some(events) = ComRef::from_raw(data.inputEvents) {
            for i in 0..events.getEventCount() {
                let mut event: Event = std::mem::zeroed();
                if events.getEvent(i, &mut event) != kResultOk {
                    continue;
                }
                let kind = u32::from(event.r#type);
                if kind == Event_::EventTypes_::kNoteOnEvent as u32 {
                    let velocity = event.__field0.noteOn.velocity;
                    self.note.store(velocity.to_bits(), Ordering::Relaxed);
                } else if kind == Event_::EventTypes_::kNoteOffEvent as u32 {
                    self.note.store(0, Ordering::Relaxed);
                }
            }
        }
        if (data.numInputs, data.numOutputs == 0) != (2, false) {
            return kResultFalse;
        }
        let frames = data.numSamples as usize;
        let ins = slice::from_raw_parts(data.inputs, 2);
        let outs = slice::from_raw_parts(data.outputs, data.numOutputs as usize);
        let gain = f64::from_bits(self.gain.load(Ordering::Relaxed)) as f32;
        let note = f32::from_bits(self.note.load(Ordering::Relaxed));
        let mut peak = 0f32;
        for c in 0..2 {
            let from = |bus: &AudioBusBuffers| *bus.__field0.channelBuffers32.add(c);
            let input = slice::from_raw_parts(from(&ins[0]), frames);
            let key = slice::from_raw_parts(from(&ins[1]), frames);
            let out = slice::from_raw_parts_mut(from(&outs[0]), frames);
            for ((out, input), key) in out.iter_mut().zip(input).zip(key) {
                *out = input * gain + key + note;
                peak = peak.max(out.abs());
            }
            if outs.len() > 1 && self.second_output.load(Ordering::Relaxed) {
                let other = slice::from_raw_parts_mut(from(&outs[1]), frames);
                for (other, out) in other.iter_mut().zip(out) {
                    *other = -*out;
                }
            }
        }
        if let Some(changes) = ComRef::from_raw(data.outputParameterChanges) {
            let queue = changes.addParameterData(&METER, null_mut());
            if let Some(queue) = ComRef::from_raw(queue) {
                queue.addPoint(0, f64::from(peak.min(1.0)), null_mut());
            }
        }
        kResultOk
    }

    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

struct Controller {
    values: [Cell<f64>; 3],
    host: RefCell<Option<ComPtr<IHostApplication>>>,
    peer: RefCell<Option<ComPtr<IConnectionPoint>>>,
    handler: RefCell<Option<ComPtr<IComponentHandler>>>,
}

impl Class for Controller {
    type Interfaces = (IEditController, IConnectionPoint, IMidiMapping);
}

impl Controller {
    fn new() -> Self {
        Self {
            values: [1.0, 0.0, 0.0].map(Cell::new),
            host: RefCell::default(),
            peer: RefCell::default(),
            handler: RefCell::default(),
        }
    }

    fn value(&self, id: u32) -> Option<&Cell<f64>> {
        self.values.get(id.checked_sub(GAIN)? as usize)
    }

    /// Applies a sound: its gain is known here only, its latency is sent to the processor.
    unsafe fn choose(&self, second: bool) {
        self.values[0].set(if second { 0.5 } else { 1.0 });
        let (host, peer) = (self.host.borrow(), self.peer.borrow());
        if let (Some(host), Some(peer)) = (&*host, &*peer) {
            let mut made: *mut c_void = null_mut();
            let mut iid: TUID = [0; 16];
            for (to, from) in iid.iter_mut().zip(IMessage_iid) {
                *to = from as _;
            }
            let mut cid = iid;
            if host.createInstance(&mut cid, &mut iid, &mut made) == kResultOk
                && let Some(message) = ComPtr::from_raw(made as *mut IMessage)
            {
                message.setMessageID(c"sound".as_ptr());
                if let Some(a) = ComRef::from_raw(message.getAttributes()) {
                    a.setInt(c"latency".as_ptr(), if second { LATENCY.into() } else { 0 });
                }
                peer.notify(message.as_ptr());
            }
        }
        if let Some(h) = &*self.handler.borrow() {
            h.beginEdit(SOUND);
            h.performEdit(SOUND, self.values[1].get());
            h.endEdit(SOUND);
            let flags = RestartFlags_::kParamValuesChanged | RestartFlags_::kLatencyChanged;
            h.restartComponent(flags as i32);
        }
    }
}

impl IPluginBaseTrait for Controller {
    unsafe fn initialize(&self, host: *mut FUnknown) -> tresult {
        *self.host.borrow_mut() = ComRef::from_raw(host).and_then(|h| h.cast());
        kResultOk
    }

    unsafe fn terminate(&self) -> tresult {
        self.host.take();
        kResultOk
    }
}

impl IConnectionPointTrait for Controller {
    unsafe fn connect(&self, other: *mut IConnectionPoint) -> tresult {
        *self.peer.borrow_mut() = ComRef::from_raw(other).map(|o| o.to_com_ptr());
        kResultOk
    }

    unsafe fn disconnect(&self, _: *mut IConnectionPoint) -> tresult {
        self.peer.take();
        kResultOk
    }

    unsafe fn notify(&self, _: *mut IMessage) -> tresult {
        kResultOk
    }
}

impl IMidiMappingTrait for Controller {
    /// The volume controller and the pitch wheel of the first channel move the gain.
    unsafe fn getMidiControllerAssignment(
        &self,
        _: i32,
        channel: i16,
        controller: CtrlNumber,
        id: *mut ParamID,
    ) -> tresult {
        if channel != 0 || ![7, 129].contains(&controller) {
            return kResultFalse;
        }
        *id = GAIN;
        kResultOk
    }
}

impl IEditControllerTrait for Controller {
    unsafe fn setComponentState(&self, state: *mut IBStream) -> tresult {
        let mut gain = [0; 8];
        if !read(state, &mut gain) {
            return kResultFalse;
        }
        self.values[0].set(f64::from_le_bytes(gain));
        kResultOk
    }

    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let mut sound = [0; 8];
        if !read(state, &mut sound) {
            return kResultFalse;
        }
        self.values[1].set(f64::from_le_bytes(sound));
        kResultOk
    }

    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        write(state, &self.values[1].get().to_le_bytes())
    }

    unsafe fn getParameterCount(&self) -> i32 {
        // One more than it describes: hosts skip it.
        4
    }

    unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
        use ParameterInfo_::ParameterFlags_ as F;
        let (name, flags) = match index {
            0 => ("Gain", F::kCanAutomate as i32),
            1 => ("Sound", F::kCanAutomate as i32),
            2 => ("Meter", F::kIsReadOnly as i32 | F::kIsHidden as i32),
            _ => return kInvalidArgument,
        };
        let info = &mut *info;
        info.id = GAIN + index as u32;
        wide(name, &mut info.title);
        wide(if index == 0 { "%" } else { "" }, &mut info.units);
        info.stepCount = i32::from(index == 1);
        info.defaultNormalizedValue = f64::from(u8::from(index == 0));
        info.flags = flags;
        kResultOk
    }

    unsafe fn getParamStringByValue(&self, id: u32, value: f64, to: *mut String128) -> tresult {
        if id != GAIN {
            return kResultFalse;
        }
        wide(&format!("{:.0} %", value * 100.0), &mut *to);
        kResultOk
    }

    unsafe fn getParamValueByString(&self, _: u32, _: *mut TChar, _: *mut f64) -> tresult {
        kNotImplemented
    }

    unsafe fn normalizedParamToPlain(&self, _: u32, value: f64) -> f64 {
        value
    }

    unsafe fn plainParamToNormalized(&self, _: u32, value: f64) -> f64 {
        value
    }

    unsafe fn getParamNormalized(&self, id: u32) -> f64 {
        self.value(id).map_or(0.0, Cell::get)
    }

    unsafe fn setParamNormalized(&self, id: u32, value: f64) -> tresult {
        let Some(to) = self.value(id) else {
            return kInvalidArgument;
        };
        let was = to.replace(value);
        if id == SOUND && (was >= 0.5) != (value >= 0.5) {
            self.choose(value >= 0.5);
        }
        kResultOk
    }

    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        *self.handler.borrow_mut() = ComRef::from_raw(handler).map(|h| h.to_com_ptr());
        kResultOk
    }

    unsafe fn createView(&self, _: FIDString) -> *mut IPlugView {
        let view = ComWrapper::new(View::default());
        *view.me.borrow_mut() = view.to_com_ptr::<Linux::ITimerHandler>();
        view.to_com_ptr::<IPlugView>()
            .map_or(null_mut(), ComPtr::into_raw)
    }
}

/// An editor showing nothing, that grows once its timer has run.
#[derive(Default)]
struct View {
    size: Cell<usize>,
    frame: RefCell<Option<ComPtr<IPlugFrame>>>,
    me: RefCell<Option<ComPtr<Linux::ITimerHandler>>>,
}

impl Class for View {
    type Interfaces = (IPlugView, Linux::ITimerHandler);
}

impl View {
    fn rect(&self) -> ViewRect {
        let (right, bottom) = SIZES[self.size.get()];
        ViewRect {
            left: 0,
            top: 0,
            right,
            bottom,
        }
    }
}

impl Linux::ITimerHandlerTrait for View {
    unsafe fn onTimer(&self) {
        if self.size.replace(1) == 0
            && let Some(frame) = &*self.frame.borrow()
        {
            frame.resizeView(null_mut(), &mut self.rect());
        }
    }
}

impl IPlugViewTrait for View {
    unsafe fn isPlatformTypeSupported(&self, _: FIDString) -> tresult {
        kResultOk
    }

    unsafe fn attached(&self, parent: *mut c_void, _: FIDString) -> tresult {
        if parent.is_null() {
            return kInvalidArgument;
        }
        if let Some(run) = (self.frame.borrow().as_ref()).and_then(|f| f.cast::<Linux::IRunLoop>())
            && let Some(me) = &*self.me.borrow()
        {
            run.registerTimer(me.as_ptr(), 10);
        }
        kResultOk
    }

    unsafe fn removed(&self) -> tresult {
        if let Some(run) = (self.frame.borrow().as_ref()).and_then(|f| f.cast::<Linux::IRunLoop>())
            && let Some(me) = self.me.take()
        {
            run.unregisterTimer(me.as_ptr());
        }
        kResultOk
    }

    unsafe fn onWheel(&self, _: f32) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyDown(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }

    unsafe fn onKeyUp(&self, _: char16, _: int16, _: int16) -> tresult {
        kResultFalse
    }

    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        *size = self.rect();
        kResultOk
    }

    unsafe fn onSize(&self, _: *mut ViewRect) -> tresult {
        kResultOk
    }

    unsafe fn onFocus(&self, _: TBool) -> tresult {
        kResultOk
    }

    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        *self.frame.borrow_mut() = ComRef::from_raw(frame).map(|f| f.to_com_ptr());
        kResultOk
    }

    unsafe fn canResize(&self) -> tresult {
        kResultFalse
    }

    unsafe fn checkSizeConstraint(&self, _: *mut ViewRect) -> tresult {
        kResultOk
    }
}

struct Factory;

impl Class for Factory {
    type Interfaces = (IPluginFactory2,);
}

const CLASSES: [(TUID, &str, &str); 3] = [
    (PROCESSOR, "Audio Module Class", "Test Gain"),
    (CONTROLLER, "Component Controller Class", "Test Gain"),
    (BROKEN, "Audio Module Class", "Test Broken"),
];

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        text("AudioStrada", &mut (*info).vendor);
        kResultOk
    }

    unsafe fn countClasses(&self) -> i32 {
        CLASSES.len() as i32
    }

    unsafe fn getClassInfo(&self, _: i32, _: *mut PClassInfo) -> tresult {
        kNotImplemented
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        to: *mut *mut c_void,
    ) -> tresult {
        let made = match *(cid as *const TUID) {
            CONTROLLER => ComWrapper::new(Controller::new()).to_com_ptr::<FUnknown>(),
            cid @ (PROCESSOR | BROKEN) => ComWrapper::new(Processor {
                broken: cid == BROKEN,
                ..Processor::default()
            })
            .to_com_ptr::<FUnknown>(),
            _ => None,
        };
        match made {
            Some(made) => {
                let made = made.as_ptr();
                ((*(*made).vtbl).queryInterface)(made, iid as *const TUID, to)
            }
            None => kInvalidArgument,
        }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: i32, info: *mut PClassInfo2) -> tresult {
        let Some((cid, category, name)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        let info = &mut *info;
        info.cid = *cid;
        text(category, &mut info.category);
        text(name, &mut info.name);
        text("Fx|Dynamics", &mut info.subCategories);
        text("1.2.3", &mut info.version);
        kResultOk
    }
}

#[cfg(windows)]
#[unsafe(no_mangle)]
extern "system" fn InitDll() -> bool {
    true
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
extern "C" fn bundleEntry(_: *mut c_void) -> bool {
    true
}

#[cfg(all(unix, not(target_os = "macos")))]
#[unsafe(no_mangle)]
extern "C" fn ModuleEntry(_: *mut c_void) -> bool {
    true
}

#[unsafe(no_mangle)]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .map_or(null_mut(), ComPtr::into_raw)
}
