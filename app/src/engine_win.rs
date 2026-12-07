use super::{read_take, Recorder, Shared, CABLE_MIC, CABLE_PLAYBACK};
use crate::asio::{self, AsioInput};
use crate::monitor::FastOutput;
use micfx_dsp::{db, Chain};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wasapi::*;

type WasapiRes<T> = Result<T, WasapiError>;
type Res<T> = Result<T, Box<dyn std::error::Error>>;

// an input chosen as "ASIO: <driver name>" is read through that ASIO driver
const ASIO_PREFIX: &str = "ASIO: ";
const READ_WAIT: Duration = Duration::from_millis(500);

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
    let asio = asio::drivers().into_iter().map(|name| format!("{ASIO_PREFIX}{name}"));
    names(Direction::Capture).into_iter().filter(|n| !n.contains(CABLE_MIC)).chain(asio).collect()
}

/// Speakers and headphones, without the cable.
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

/// "Hear myself". Fast when the headphones mix at our rate, the ordinary output otherwise.
enum Monitor {
    Fast(FastOutput),
    Plain(Output),
}

impl Monitor {
    fn open(device: &Device) -> Res<Self> {
        match FastOutput::open(&device.get_id()?, RATE)? {
            Some(fast) => Ok(Monitor::Fast(fast)),
            None => Ok(Monitor::Plain(Output::open(device)?)),
        }
    }

    /// What the status line says about it.
    fn label(&self) -> String {
        match self {
            Monitor::Fast(fast) => format!(", hear myself every {:.1} ms", fast.period_ms()),
            Monitor::Plain(_) => ", hear myself every 10 ms".into(),
        }
    }

    fn write(&mut self, mono: &[f32], volume: f32) -> Res<()> {
        match self {
            Monitor::Fast(fast) => fast.write(mono, volume)?,
            Monitor::Plain(plain) => plain.write(mono, volume)?,
        }
        Ok(())
    }
}

/// Where the voice comes from.
enum Mic {
    Wasapi { client: AudioClient, event: Handle, capture: AudioCaptureClient, bytes: VecDeque<u8> },
    Asio(AsioInput),
}

struct OpenMic {
    mic: Mic,
    /// What the status line shows.
    label: String,
}

impl Mic {
    /// None when the only thing to record from is the cable's own output.
    fn open(input: &str) -> Res<Option<OpenMic>> {
        if let Some(driver) = input.strip_prefix(ASIO_PREFIX) {
            let asio = AsioInput::open(driver, RATE)?;
            let delay = asio.timing.input_latency as f32 * 1000.0 / RATE as f32;
            let label = format!("{driver}, {} samples, {delay:.1} ms in", asio.timing.buffer);
            return Ok(Some(OpenMic { mic: Mic::Asio(asio), label }));
        }
        // "loopback:<output name>" records what an output plays, for testing without a microphone
        let (device, loopback) = match input.strip_prefix("loopback:") {
            Some(name) => (find(Direction::Render, name)?, true),
            None => (find(Direction::Capture, input)?, false),
        };
        let label = device.get_friendlyname()?;
        if !loopback && label.contains(CABLE_MIC) {
            return Ok(None);
        }
        let mut client = device.get_iaudioclient()?;
        let (_, min) = client.get_device_period()?;
        client.initialize_client(&format(), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min })?;
        let event = client.set_get_eventhandle()?;
        let capture = client.get_audiocaptureclient()?;
        Ok(Some(OpenMic { mic: Mic::Wasapi { client, event, capture, bytes: VecDeque::new() }, label }))
    }

    fn start(&self) -> Res<()> {
        match self {
            Mic::Wasapi { client, .. } => client.start_stream()?,
            Mic::Asio(asio) => asio.forget_waiting(),
        }
        Ok(())
    }

    /// Puts what arrived into `mono`. False when nothing came within the wait.
    fn read(&mut self, mono: &mut Vec<f32>) -> Res<bool> {
        mono.clear();
        match self {
            Mic::Asio(asio) => Ok(asio.read(mono, READ_WAIT)),
            Mic::Wasapi { event, capture, bytes, .. } => {
                if event.wait_for_event(READ_WAIT.as_millis() as u32).is_err() {
                    return Ok(false);
                }
                while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
                    capture.read_from_device_to_deque(bytes)?;
                }
                while bytes.len() >= CH * 4 {
                    let mut sum = 0.0;
                    for _ in 0..CH {
                        let b = [bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap(), bytes.pop_front().unwrap()];
                        sum += f32::from_le_bytes(b);
                    }
                    mono.push(sum / CH as f32);
                }
                Ok(true)
            }
        }
    }

    /// True when the driver wants to be closed and opened again.
    fn wants_reset(&self) -> bool {
        match self {
            Mic::Wasapi { .. } => false,
            Mic::Asio(asio) => asio.wants_reset(),
        }
    }
}

/// "Hear myself" plays on its own output, or on the main speaker when none is picked.
fn monitor_target(settings: &crate::state::Settings) -> &str {
    if settings.monitor_output.is_empty() { settings.main_output() } else { &settings.monitor_output }
}

/// One run of the audio path, until a setting changes that needs the outputs reopened.
/// Switching mics only swaps the microphone, so the voice is back within a few blocks.
fn session(shared: &Arc<Shared>) -> Res<()> {
    let mut settings = shared.settings.lock().unwrap().clone();
    let seen = shared.version.load(Ordering::Acquire);

    let Some(OpenMic { mut mic, mut label }) = Mic::open(&settings.input)? else {
        shared.set_status("No microphone found");
        std::thread::sleep(Duration::from_secs(2));
        return Ok(());
    };

    let cable = Output::open(&find(Direction::Render, CABLE_PLAYBACK)?)?;
    let mut monitor = if settings.monitor { Some(Monitor::open(&find(Direction::Render, monitor_target(&settings))?)?) } else { None };
    let mut monitor_volume = db(settings.monitor_volume);

    let mut chain = Chain::new(&settings.params);
    let mut recorder: Option<Recorder> = None;
    mic.start()?;
    shared.running.store(true, Ordering::Relaxed);
    let monitor_label = monitor.as_ref().map(Monitor::label).unwrap_or_default();
    shared.set_status(format!("Processing {label}{monitor_label}"));

    let mut mono = Vec::with_capacity(RATE / 50);
    let mut to_cable = Vec::with_capacity(RATE / 50);
    let mut current = seen;
    loop {
        if shared.quit.load(Ordering::Relaxed) {
            return Ok(());
        }
        let now = shared.version.load(Ordering::Acquire);
        if now != current {
            current = now;
            let s = shared.settings.lock().unwrap().clone();
            if !s.enabled || s.monitor != settings.monitor || monitor_target(&s) != monitor_target(&settings) {
                return Ok(());
            }
            if s.input != settings.input {
                // the old mic is closed before the new one opens, ASIO drivers allow only one
                drop(mic);
                let Some(next) = Mic::open(&s.input)? else { return Ok(()) };
                (mic, label) = (next.mic, next.label);
                mic.start()?;
                shared.set_status(format!("Processing {label}{monitor_label}"));
            }
            chain.set(&s.params);
            monitor_volume = db(s.monitor_volume);
            settings = s;
        }
        if mic.wants_reset() {
            return Ok(());
        }
        if !mic.read(&mut mono)? {
            continue;
        }
        Shared::note_peak(&shared.in_peak, mono.iter().fold(0.0f32, |m, v| m.max(v.abs())));
        chain.process(&mut mono);
        Shared::note_peak(&shared.out_peak, mono.iter().fold(0.0f32, |m, v| m.max(v.abs())));

        // a shared app goes to the others only: it already plays on the speakers
        to_cable.clear();
        to_cable.extend_from_slice(&mono);
        crate::share::mix_into(&mut to_cable);
        cable.write(&to_cable, 1.0)?;
        if let Some(out) = &mut monitor {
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
