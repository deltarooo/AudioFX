//! One input channel from an ASIO driver. The driver calls back on a thread of the driver's
//! own, the samples wait in a queue until the audio thread picks them up.
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::GUID;
use winreg::enums::HKEY_LOCAL_MACHINE;
use winreg::RegKey;

const DRIVERS_KEY: &str = "SOFTWARE\\ASIO";

// where the methods sit in the driver's table, the three COM ones come first
const RELEASE: usize = 2;
const INIT: usize = 3;
const GET_ERROR_MESSAGE: usize = 6;
const START: usize = 7;
const STOP: usize = 8;
const GET_LATENCIES: usize = 10;
const GET_BUFFER_SIZE: usize = 11;
const SET_SAMPLE_RATE: usize = 14;
const GET_CHANNEL_INFO: usize = 18;
const CREATE_BUFFERS: usize = 19;
const DISPOSE_BUFFERS: usize = 20;

const ASE_OK: i32 = 0;
const ERROR_MESSAGE_SIZE: usize = 124;

const INT16: i32 = 16;
const INT24: i32 = 17;
const INT32: i32 = 18;
const FLOAT32: i32 = 19;

// ASIOChannelInfo is five 32 bit numbers and a 32 byte name
const CHANNEL_INFO_WORDS: usize = 13;
const CHANNEL_INFO_IS_INPUT: usize = 1;
const CHANNEL_INFO_TYPE: usize = 4;

const SELECTOR_SUPPORTED: i32 = 1;
const ENGINE_VERSION: i32 = 2;
const RESET_REQUEST: i32 = 3;

const CLSCTX_INPROC_SERVER: u32 = 1;
const COINIT_APARTMENTTHREADED: u32 = 2;

// the Scarlett's microphone socket is the first input
const CHANNEL: usize = 0;
// small enough to add little delay, big enough that an ordinary PC keeps up
const WANTED_BUFFER_MS: f64 = 2.0;
// samples nobody picked up for this long are thrown away
const MAX_WAITING_MS: usize = 100;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, model: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(class: *const GUID, outer: *mut c_void, context: u32, interface: *const GUID, object: *mut *mut c_void) -> i32;
}

type Object = *mut c_void;

/// ASIOBufferInfo: is it an input and which channel, then the two halves the driver fills in turn.
#[repr(C)]
struct BufferInfo {
    is_input: i32,
    channel: i32,
    halves: [*mut c_void; 2],
}

/// What the callbacks need. ASIO callbacks carry no pointer of ours, so the running stream
/// is found through `STREAM`.
struct Stream {
    halves: [*mut c_void; 2],
    frames: usize,
    sample_type: i32,
    max_waiting: usize,
    waiting: Mutex<VecDeque<f32>>,
    arrived: Condvar,
    wants_reset: AtomicBool,
}

// the buffer halves are only touched inside the driver's callback
unsafe impl Send for Stream {}
unsafe impl Sync for Stream {}

static STREAM: AtomicPtr<Stream> = AtomicPtr::new(null_mut());

unsafe fn method<F: Copy>(driver: Object, slot: usize) -> F {
    let table = *(driver as *const *const usize);
    std::mem::transmute_copy(&*table.add(slot))
}

unsafe fn error_text(driver: Object) -> String {
    let mut text = [0u8; ERROR_MESSAGE_SIZE];
    let get: unsafe extern "system" fn(Object, *mut u8) = method(driver, GET_ERROR_MESSAGE);
    get(driver, text.as_mut_ptr());
    let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
    String::from_utf8_lossy(&text[..end]).into_owned()
}

unsafe fn decode(sample_type: i32, data: *const u8, frames: usize, out: &mut VecDeque<f32>) {
    match sample_type {
        INT16 => out.extend(std::slice::from_raw_parts(data as *const i16, frames).iter().map(|v| *v as f32 / 32768.0)),
        INT24 => out.extend(std::slice::from_raw_parts(data, frames * 3).chunks_exact(3).map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0)),
        INT32 => out.extend(std::slice::from_raw_parts(data as *const i32, frames).iter().map(|v| *v as f32 / 2147483648.0)),
        FLOAT32 => out.extend(std::slice::from_raw_parts(data as *const f32, frames).iter().copied()),
        _ => {}
    }
}

unsafe extern "system" fn buffer_switch(half: i32, _direct: i32) {
    let stream = STREAM.load(Ordering::Acquire);
    if stream.is_null() {
        return;
    }
    let stream = &*stream;
    let mut waiting = stream.waiting.lock().unwrap();
    decode(stream.sample_type, stream.halves[half as usize & 1] as *const u8, stream.frames, &mut waiting);
    let extra = waiting.len().saturating_sub(stream.max_waiting);
    waiting.drain(..extra);
    drop(waiting);
    stream.arrived.notify_one();
}

unsafe extern "system" fn sample_rate_changed(_rate: f64) {}

unsafe extern "system" fn message(selector: i32, value: i32, _message: *mut c_void, _opt: *mut f64) -> i32 {
    match selector {
        SELECTOR_SUPPORTED => (value == ENGINE_VERSION || value == RESET_REQUEST) as i32,
        ENGINE_VERSION => 2,
        RESET_REQUEST => {
            let stream = STREAM.load(Ordering::Acquire);
            if !stream.is_null() {
                (*stream).wants_reset.store(true, Ordering::Relaxed);
            }
            1
        }
        _ => 0,
    }
}

unsafe extern "system" fn buffer_switch_time_info(_time: *mut c_void, half: i32, direct: i32) -> *mut c_void {
    buffer_switch(half, direct);
    null_mut()
}

#[repr(C)]
struct Callbacks {
    buffer_switch: unsafe extern "system" fn(i32, i32),
    sample_rate_changed: unsafe extern "system" fn(f64),
    message: unsafe extern "system" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    buffer_switch_time_info: unsafe extern "system" fn(*mut c_void, i32, i32) -> *mut c_void,
}

static CALLBACKS: Callbacks = Callbacks { buffer_switch, sample_rate_changed, message, buffer_switch_time_info };

fn class_id(name: &str) -> Result<GUID, String> {
    let key = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(format!("{DRIVERS_KEY}\\{name}")).map_err(|_| format!("ASIO driver {name} is not installed"))?;
    let text: String = key.get_value("CLSID").map_err(|_| format!("ASIO driver {name} has no class id"))?;
    GUID::try_from(text.trim_matches(['{', '}'])).map_err(|_| format!("ASIO driver {name} has a broken class id"))
}

/// Installed ASIO drivers by name.
pub fn drivers() -> Vec<String> {
    match RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(DRIVERS_KEY) {
        Ok(key) => key.enum_keys().flatten().collect(),
        Err(_) => Vec::new(),
    }
}

/// The driver's buffer and what the driver says the way in costs, both in frames.
#[derive(Clone, Copy)]
pub struct Timing {
    pub buffer: usize,
    pub input_latency: usize,
}

struct Opened {
    driver: Object,
    stream: Arc<Stream>,
    timing: Timing,
}

unsafe fn open_driver(name: &str, rate: f64) -> Result<Opened, String> {
    let class = class_id(name)?;
    let mut driver: Object = null_mut();
    // ASIO drivers are asked for by class id, they have no interface id of their own
    if CoCreateInstance(&class, null_mut(), CLSCTX_INPROC_SERVER, &class, &mut driver) < 0 || driver.is_null() {
        return Err(format!("Could not load the ASIO driver {name}"));
    }
    match start_driver(driver, rate) {
        Ok((stream, timing)) => Ok(Opened { driver, stream, timing }),
        Err(error) => {
            close_driver(driver);
            Err(error)
        }
    }
}

unsafe fn start_driver(driver: Object, rate: f64) -> Result<(Arc<Stream>, Timing), String> {
    let init: unsafe extern "system" fn(Object, *mut c_void) -> i32 = method(driver, INIT);
    if init(driver, null_mut()) == 0 {
        return Err(format!("ASIO driver would not start: {}", error_text(driver)));
    }
    let set_rate: unsafe extern "system" fn(Object, f64) -> i32 = method(driver, SET_SAMPLE_RATE);
    if set_rate(driver, rate) != ASE_OK {
        return Err(format!("ASIO driver refuses {rate} Hz, is another program holding it at a different rate?"));
    }

    let mut range = BufferRange { min: 0, max: 0, preferred: 0, step: 0 };
    let buffer_size: unsafe extern "system" fn(Object, *mut i32, *mut i32, *mut i32, *mut i32) -> i32 = method(driver, GET_BUFFER_SIZE);
    if buffer_size(driver, &mut range.min, &mut range.max, &mut range.preferred, &mut range.step) != ASE_OK || range.preferred <= 0 {
        return Err("ASIO driver gave no buffer size".into());
    }
    let mut info = [0i32; CHANNEL_INFO_WORDS];
    info[0] = CHANNEL as i32;
    info[CHANNEL_INFO_IS_INPUT] = 1;
    let channel_info: unsafe extern "system" fn(Object, *mut i32) -> i32 = method(driver, GET_CHANNEL_INFO);
    if channel_info(driver, info.as_mut_ptr()) != ASE_OK {
        return Err("ASIO driver has no input".into());
    }
    let sample_type = info[CHANNEL_INFO_TYPE];
    if ![INT16, INT24, INT32, FLOAT32].contains(&sample_type) {
        return Err(format!("ASIO sample format {sample_type} is not supported"));
    }

    let mut buffer = BufferInfo { is_input: 1, channel: CHANNEL as i32, halves: [null_mut(); 2] };
    let create: unsafe extern "system" fn(Object, *mut BufferInfo, i32, i32, *const Callbacks) -> i32 = method(driver, CREATE_BUFFERS);
    // a driver another program already runs may only take the size that program chose
    let mut frames = range.nearest((rate * WANTED_BUFFER_MS / 1000.0) as i32);
    if create(driver, &mut buffer, 1, frames, &CALLBACKS) != ASE_OK {
        frames = range.preferred;
        if create(driver, &mut buffer, 1, frames, &CALLBACKS) != ASE_OK {
            return Err(format!("ASIO driver gave no buffers: {}", error_text(driver)));
        }
    }

    let (mut input_latency, mut output_latency) = (0i32, 0i32);
    let latencies: unsafe extern "system" fn(Object, *mut i32, *mut i32) -> i32 = method(driver, GET_LATENCIES);
    latencies(driver, &mut input_latency, &mut output_latency);

    let stream = Arc::new(Stream {
        halves: buffer.halves,
        frames: frames as usize,
        sample_type,
        max_waiting: rate as usize * MAX_WAITING_MS / 1000,
        waiting: Mutex::new(VecDeque::with_capacity(rate as usize)),
        arrived: Condvar::new(),
        wants_reset: AtomicBool::new(false),
    });
    STREAM.store(Arc::as_ptr(&stream) as *mut Stream, Ordering::Release);
    let start: unsafe extern "system" fn(Object) -> i32 = method(driver, START);
    if start(driver) != ASE_OK {
        STREAM.store(null_mut(), Ordering::Release);
        return Err(format!("ASIO driver would not run: {}", error_text(driver)));
    }
    Ok((stream, Timing { buffer: frames as usize, input_latency: input_latency.max(0) as usize }))
}

/// What the driver may be asked for, as ASIO reports it. A step of -1 means powers of two.
struct BufferRange {
    min: i32,
    max: i32,
    preferred: i32,
    step: i32,
}

impl BufferRange {
    fn nearest(&self, wanted: i32) -> i32 {
        let size = match self.step {
            step if step > 0 => self.min + ((wanted - self.min).max(0) + step - 1) / step * step,
            -1 => (wanted.max(1) as u32).next_power_of_two() as i32,
            _ => self.preferred,
        };
        size.clamp(self.min, self.max)
    }
}

unsafe fn close_driver(driver: Object) {
    let stop: unsafe extern "system" fn(Object) -> i32 = method(driver, STOP);
    stop(driver);
    STREAM.store(null_mut(), Ordering::Release);
    let dispose: unsafe extern "system" fn(Object) -> i32 = method(driver, DISPOSE_BUFFERS);
    dispose(driver);
    let release: unsafe extern "system" fn(Object) -> u32 = method(driver, RELEASE);
    release(driver);
}

pub struct AsioInput {
    stream: Arc<Stream>,
    pub timing: Timing,
    close: Arc<AtomicBool>,
    owner: Option<JoinHandle<()>>,
}

impl AsioInput {
    /// Only one can be open at a time.
    pub fn open(name: &str, rate: usize) -> Result<Self, String> {
        let close = Arc::new(AtomicBool::new(false));
        let (opened, result) = mpsc::channel();
        let (name, asked_to_close) = (name.to_string(), close.clone());
        // ASIO drivers want a thread in the single threaded COM mode, and the same thread
        // from start to end. The audio thread is in the other mode.
        let owner = std::thread::spawn(move || unsafe {
            CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
            let outcome = open_driver(&name, rate as f64);
            let driver = outcome.as_ref().ok().map(|o| o.driver);
            let delivered = opened.send(outcome.map(|o| (o.stream, o.timing))).is_ok();
            if let Some(driver) = driver {
                while delivered && !asked_to_close.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                }
                close_driver(driver);
            }
            CoUninitialize();
        });
        let (stream, timing) = result.recv().map_err(|_| "ASIO thread ended early".to_string())??;
        Ok(AsioInput { stream, timing, close, owner: Some(owner) })
    }

    /// Waits for new samples and appends them. False when none came in time.
    pub fn read(&self, into: &mut Vec<f32>, patience: Duration) -> bool {
        let waiting = self.stream.waiting.lock().unwrap();
        let (mut waiting, _) = self.stream.arrived.wait_timeout_while(waiting, patience, |w| w.is_empty()).unwrap();
        into.extend(waiting.drain(..));
        !into.is_empty()
    }

    /// Drops what piled up before anyone was reading.
    pub fn forget_waiting(&self) {
        self.stream.waiting.lock().unwrap().clear();
    }

    /// The driver asks for this when its buffer size or rate was changed in its panel.
    pub fn wants_reset(&self) -> bool {
        self.stream.wants_reset.load(Ordering::Relaxed)
    }
}

impl Drop for AsioInput {
    fn drop(&mut self) {
        self.close.store(true, Ordering::Relaxed);
        if let Some(owner) = self.owner.take() {
            if owner.join().is_err() {
                STREAM.store(null_mut(), Ordering::Release);
            }
        }
    }
}
