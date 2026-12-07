//! Speakers. The main one is made the Windows default output, so every app that plays on
//! "default" moves with it. Extra speakers play a copy of what the main one plays.
use crate::engine::Shared;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use wasapi::*;
use windows::core::{Interface, GUID, HRESULT, HSTRING, IUnknown, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

const RATE: usize = 48000;
const CH: usize = 2;
const FRAME_BYTES: usize = CH * 4;
const POLL: Duration = Duration::from_millis(5);
// queued on an extra speaker before it starts, and the most it may hold before blocks are dropped
const START_QUEUE: usize = RATE * 20 / 1000;
const MAX_QUEUE: usize = RATE * 60 / 1000;

// Windows has no public call for changing the default device. This is the interface the
// Sound control panel itself uses, the same one every audio switcher tool relies on
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
// IUnknown's three, then GetMixFormat .. SetPropertyValue, then SetDefaultEndpoint
const SET_DEFAULT_ENDPOINT: usize = 13;
const RELEASE: usize = 2;
// console, multimedia and communications: all three, or calls would stay on the old one
const ROLES: [i32; 3] = [0, 1, 2];

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn format() -> WaveFormat {
    WaveFormat::new(32, 32, &SampleType::Float, RATE, CH, None)
}

pub fn device(name: &str) -> Res<Device> {
    let all = DeviceCollection::new(&Direction::Render)?;
    for device in &all {
        let device = device?;
        if device.get_friendlyname()? == name {
            return Ok(device);
        }
    }
    Err(format!("{name} is not connected").into())
}

fn make_default(name: &str) -> Res<()> {
    let id = HSTRING::from(device(name)?.get_id()?);
    unsafe {
        let unknown: IUnknown = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        let mut raw: *mut c_void = std::ptr::null_mut();
        unknown.query(&IPOLICY_CONFIG, &mut raw).ok()?;
        let vtable = *(raw as *const *const usize);
        let set: unsafe extern "system" fn(*mut c_void, PCWSTR, i32) -> HRESULT = std::mem::transmute(*vtable.add(SET_DEFAULT_ENDPOINT));
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(*vtable.add(RELEASE));
        let result = ROLES.iter().try_for_each(|&role| set(raw, PCWSTR(id.as_ptr()), role).ok());
        release(raw);
        result?;
    }
    Ok(())
}

/// What Windows plays on now, the speaker list starts with it on the first run. Asked on a
/// helper thread, the window's thread must not be switched to the threading mode audio wants.
pub fn current_default() -> Option<String> {
    std::thread::spawn(|| {
        let _ = initialize_mta();
        get_default_device(&Direction::Render).and_then(|d| d.get_friendlyname()).ok()
    })
    .join()
    .ok()
    .flatten()
}

/// One extra speaker that gets a copy of the main one.
struct Copy {
    client: AudioClient,
    render: AudioRenderClient,
}

impl Copy {
    fn open(name: &str) -> Res<Self> {
        let mut client = device(name)?.get_iaudioclient()?;
        client.initialize_client(&format(), &Direction::Render, &StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 })?;
        let render = client.get_audiorenderclient()?;
        client.start_stream()?;
        Ok(Copy { client, render })
    }

    fn write(&self, bytes: &[u8]) -> Res<()> {
        let queued = self.client.get_current_padding()? as usize;
        if queued > MAX_QUEUE {
            return Ok(());
        }
        if queued == 0 {
            // ran dry: start again with a little waiting, so small hiccups don't click
            self.render.write_to_device(START_QUEUE, &vec![0u8; START_QUEUE * FRAME_BYTES], None)?;
        }
        let frames = (bytes.len() / FRAME_BYTES).min(self.client.get_available_space_in_frames()? as usize);
        self.render.write_to_device(frames, &bytes[..frames * FRAME_BYTES], None)?;
        Ok(())
    }
}

fn speakers_changed(shared: &Shared, outputs: &[String]) -> bool {
    shared.quit.load(Ordering::Relaxed) || shared.settings.lock().unwrap().outputs != outputs
}

/// Plays what `from` plays on each of `to`, for as long as `go_on` says so.
pub fn relay(from: &str, to: &[String], go_on: impl Fn() -> bool) -> Res<()> {
    let copies: Vec<Copy> = to.iter().filter_map(|name| Copy::open(name).ok()).collect();
    if copies.is_empty() {
        return Err(format!("{} is not connected", to.join(", ")).into());
    }
    let mut listen = device(from)?.get_iaudioclient()?;
    // a capture on a playback device hears what it plays
    listen.initialize_client(&format(), &Direction::Capture, &StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 })?;
    let capture = listen.get_audiocaptureclient()?;
    listen.start_stream()?;
    let mut bytes = VecDeque::new();
    let mut block = Vec::new();
    while go_on() {
        std::thread::sleep(POLL);
        while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
            capture.read_from_device_to_deque(&mut bytes)?;
        }
        let whole = bytes.len() / FRAME_BYTES * FRAME_BYTES;
        if whole == 0 {
            continue;
        }
        block.clear();
        block.extend(bytes.drain(..whole));
        for copy in &copies {
            copy.write(&block)?;
        }
    }
    Ok(())
}

pub fn start(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let _ = initialize_mta();
        let mut made_default = String::new();
        while !shared.quit.load(Ordering::Relaxed) {
            let outputs = shared.settings.lock().unwrap().outputs.clone();
            let Some(main) = outputs.first().cloned() else {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            };
            if main != made_default {
                match make_default(&main) {
                    Ok(()) => made_default = main.clone(),
                    Err(error) => shared.set_speaker_status(format!("{main}: {error}")),
                }
            }
            let extras: Vec<String> = outputs[1..].iter().filter(|n| **n != main).cloned().collect();
            if extras.is_empty() {
                shared.set_speaker_status(String::new());
                while !speakers_changed(&shared, &outputs) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                continue;
            }
            shared.set_speaker_status(String::new());
            if let Err(error) = relay(&main, &extras, || !speakers_changed(&shared, &outputs)) {
                // unplugged or busy, try again shortly
                shared.set_speaker_status(format!("Copying to other speakers stopped: {error}"));
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    });
}
