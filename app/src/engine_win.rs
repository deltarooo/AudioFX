use super::{read_take, Recorder, Shared, CABLE_MIC, CABLE_PLAYBACK};
use micfx_dsp::{db, Chain};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wasapi::*;

type WasapiRes<T> = Result<T, WasapiError>;

const RATE: usize = 48000;
const CH: usize = 2;
// more than this waiting in an output is pure delay, so the block is dropped instead
const MAX_QUEUE: usize = RATE * 12 / 1000;

fn format() -> WaveFormat {
    WaveFormat::new(32, 32, &SampleType::Float, RATE, CH, None)
}

// Device lists are asked for from the window's thread, which must not be switched to the
// threading mode audio wants: the window refuses to open after that. So ask on a helper thread.
fn names(direction: Direction) -> Vec<String> {
    std::thread::spawn(move || {
        let _ = initialize_mta();
        let mut list = Vec::new();
        if let Ok(all) = DeviceCollection::new(&direction) {
            for device in &all {
                if let Ok(name) = device.and_then(|d| d.get_friendlyname()) {
                    list.push(name);
                }
            }
        }
        list
    })
    .join()
    .unwrap_or_default()
}

/// Every playback device, cable included.
pub fn all_outputs() -> Vec<String> {
    names(Direction::Render)
}

/// Microphones, without the cable's own output: feeding that back in would loop.
pub fn inputs() -> Vec<String> {
    names(Direction::Capture).into_iter().filter(|n| !n.contains(CABLE_MIC)).collect()
}

/// Outputs for "hear myself", without the cable.
pub fn outputs() -> Vec<String> {
    names(Direction::Render).into_iter().filter(|n| !n.contains("VB-Audio")).collect()
}

fn find(direction: Direction, wanted: &str) -> WasapiRes<Device> {
    if wanted.is_empty() {
        return get_default_device(&direction);
    }
    let all = DeviceCollection::new(&direction)?;
    for device in &all {
        let device = device?;
        if device.get_friendlyname().map(|n| n.contains(wanted)).unwrap_or(false) {
            return Ok(device);
        }
    }
    get_default_device(&direction)
}

struct Output {
    client: AudioClient,
    render: AudioRenderClient,
}

impl Output {
    fn open(device: &Device) -> WasapiRes<Self> {
        let mut client = device.get_iaudioclient()?;
        client.initialize_client(&format(), &Direction::Render, &StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 100_000 })?;
        let render = client.get_audiorenderclient()?;
        client.start_stream()?;
        Ok(Output { client, render })
    }

    fn write(&self, mono: &[f32], volume: f32) -> WasapiRes<()> {
        if self.client.get_current_padding()? as usize > MAX_QUEUE {
            return Ok(());
        }
        let n = mono.len().min(self.client.get_available_space_in_frames()? as usize);
        let mut bytes = Vec::with_capacity(n * CH * 4);
        for s in &mono[..n] {
            let v = (s * volume).to_le_bytes();
            for _ in 0..CH {
                bytes.extend_from_slice(&v);
            }
        }
        self.render.write_to_device(n, &bytes, None)
    }
}

/// One run of the audio path, until a setting changes that needs the devices reopened.
fn session(shared: &Arc<Shared>) -> WasapiRes<()> {
    let settings = shared.settings.lock().unwrap().clone();
    let seen = shared.version.load(Ordering::Acquire);

    // "loopback:<output name>" records what an output plays, for testing without a microphone
    let (mic_device, loopback) = match settings.input.strip_prefix("loopback:") {
        Some(name) => (find(Direction::Render, name)?, true),
        None => (find(Direction::Capture, &settings.input)?, false),
    };
    if !loopback && mic_device.get_friendlyname()?.contains(CABLE_MIC) {
        shared.set_status("No microphone found");
        std::thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    let mut mic = mic_device.get_iaudioclient()?;
    let (_, min) = mic.get_device_period()?;
    mic.initialize_client(&format(), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min })?;
    let event = mic.set_get_eventhandle()?;
    let capture = mic.get_audiocaptureclient()?;

    let cable = Output::open(&find(Direction::Render, CABLE_PLAYBACK)?)?;
    let monitor = if settings.monitor { Some(Output::open(&find(Direction::Render, &settings.monitor_output)?)?) } else { None };
    let mut monitor_volume = db(settings.monitor_volume);

    let mut chain = Chain::new(&settings.params);
    let mut recorder: Option<Recorder> = None;
    mic.start_stream()?;
    shared.running.store(true, Ordering::Relaxed);
    shared.set_status(format!("Processing {}", mic_device.get_friendlyname()?));

    let mut bytes = VecDeque::new();
    let mut mono = Vec::with_capacity(RATE / 50);
    let mut current = seen;
    loop {
        if shared.quit.load(Ordering::Relaxed) {
            return Ok(());
        }
        let now = shared.version.load(Ordering::Acquire);
        if now != current {
            current = now;
            let s = shared.settings.lock().unwrap().clone();
            if !s.enabled || s.input != settings.input || s.monitor != settings.monitor || s.monitor_output != settings.monitor_output {
                return Ok(());
            }
            chain.set(&s.params);
            monitor_volume = db(s.monitor_volume);
        }
        if event.wait_for_event(500).is_err() {
            continue;
        }
        while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
            capture.read_from_device_to_deque(&mut bytes)?;
        }
        mono.clear();
        while bytes.len() >= CH * 4 {
            let mut sum = 0.0;
            for _ in 0..CH {
                let b = [bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap()];
                sum += f32::from_le_bytes(b);
            }
            mono.push(sum / CH as f32);
        }
        Shared::note_peak(&shared.in_peak, mono.iter().fold(0.0f32, |m, v| m.max(v.abs())));
        chain.process(&mut mono);
        Shared::note_peak(&shared.out_peak, mono.iter().fold(0.0f32, |m, v| m.max(v.abs())));

        cable.write(&mono, 1.0)?;
        if let Some(out) = &monitor {
            out.write(&mono, monitor_volume)?;
        }

        let want = shared.recording.load(Ordering::Relaxed);
        if want && recorder.is_none() {
            let preset = shared.settings.lock().unwrap().preset.clone();
            recorder = Some(Recorder::new(if preset.is_empty() { "Custom".into() } else { preset }));
        }
        let full = recorder.as_mut().map_or(false, |r| !r.push(&mono));
        if recorder.is_some() && (!want || full) {
            shared.recording.store(false, Ordering::Relaxed);
            *shared.take_done.lock().unwrap() = recorder.take().and_then(Recorder::finish);
        }
    }
}

pub fn start(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let _ = initialize_mta();
        while !shared.quit.load(Ordering::Relaxed) {
            if !shared.settings.lock().unwrap().enabled {
                shared.running.store(false, Ordering::Relaxed);
                shared.set_status("Off");
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            if let Err(error) = session(&shared) {
                // a device was unplugged or is busy, try again shortly
                shared.set_status(format!("Audio problem: {error}"));
                shared.running.store(false, Ordering::Relaxed);
                std::thread::sleep(Duration::from_secs(1));
            }
            shared.running.store(false, Ordering::Relaxed);
        }
    });
}

static PLAYING: AtomicBool = AtomicBool::new(false);

pub fn stop_playback() {
    PLAYING.store(false, Ordering::Relaxed);
}

/// Plays a take on the default output. `done` is set when it ends or is stopped.
pub fn play(file: &str, done: Arc<AtomicBool>) {
    let samples = read_take(file);
    PLAYING.store(false, Ordering::Relaxed);
    std::thread::spawn(move || {
        // let a take that is still playing notice it was stopped
        std::thread::sleep(Duration::from_millis(60));
        PLAYING.store(true, Ordering::Relaxed);
        let _ = initialize_mta();
        let result = (|| -> WasapiRes<()> {
            let mut client = get_default_device(&Direction::Render)?.get_iaudioclient()?;
            client.initialize_client(&format(), &Direction::Render, &StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 })?;
            let render = client.get_audiorenderclient()?;
            client.start_stream()?;
            let mut at = 0;
            while at < samples.len() && PLAYING.load(Ordering::Relaxed) {
                let n = (samples.len() - at).min(client.get_available_space_in_frames()? as usize);
                let bytes: Vec<u8> = samples[at..at + n].iter().flat_map(|s| { let v = s.to_le_bytes(); [v, v].concat() }).collect();
                render.write_to_device(n, &bytes, None)?;
                at += n;
                std::thread::sleep(Duration::from_millis(20));
            }
            std::thread::sleep(Duration::from_millis(150));
            Ok(())
        })();
        let _ = result;
        done.store(true, Ordering::Relaxed);
    });
}
