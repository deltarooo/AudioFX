use super::{read_take, Recorder, Shared, CABLE_MIC, CABLE_PLAYBACK};
use crate::state::Settings;
use crate::asio::{self, AsioInput};
use crate::output::Output;
use micfx_dsp::{db, Chain};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wasapi::*;
use windows::core::w;
use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;

type WasapiRes<T> = Result<T, WasapiError>;
type Res<T> = Result<T, Box<dyn std::error::Error>>;

// an input chosen as "ASIO: <driver name>" is read through that ASIO driver
const ASIO_PREFIX: &str = "ASIO: ";
const READ_WAIT: Duration = Duration::from_millis(500);

const RATE: usize = 48000;
const CH: usize = 2;
// a mic on its own clock keeps this much waiting, its blocks arrive at other times than the lead's
const CUSHION: usize = RATE / 100;
// and past this much more the oldest part is dropped, so its delay can't grow
const SLACK: usize = RATE / 50;

/// Puts the device's name in front of an error, so the window says which one failed.
fn named<T, E: std::fmt::Display>(device: &str, result: Result<T, E>) -> Res<T> {
    result.map_err(|error| format!("{device}: {error}").into())
}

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

/// A mic by name, None when it isn't connected. Unlike outputs a missing mic is not swapped
/// for the default one: with several live that would record the same mic twice.
fn find_mic(wanted: &str) -> WasapiRes<Option<Device>> {
    if wanted.is_empty() {
        return get_default_device(&Direction::Capture).map(Some);
    }
    for device in &DeviceCollection::new(&Direction::Capture)? {
        let device = device?;
        if device.get_friendlyname().map(|n| n.contains(wanted)).unwrap_or(false) {
            return Ok(Some(device));
        }
    }
    Ok(None)
}

/// Where a voice comes from.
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
    /// None when the mic isn't connected, or the only thing to record from is the cable's own output.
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
            None => match find_mic(input)? {
                Some(device) => (device, false),
                None => return Ok(None),
            },
        };
        let label = device.get_friendlyname()?;
        if !loopback && label.contains(CABLE_MIC) {
            return Ok(None);
        }
        let mut client = named(&label, device.get_iaudioclient())?;
        let (_, min) = named(&label, client.get_device_period())?;
        named(&label, client.initialize_client(&format(), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min }))?;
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

    /// Waits for the next block and puts it into `mono`. False when nothing came within the wait.
    fn read(&mut self, mono: &mut Vec<f32>) -> Res<bool> {
        self.take(mono, READ_WAIT)
    }

    /// Puts whatever arrived since the last call into `mono`, without waiting.
    fn drain(&mut self, mono: &mut Vec<f32>) -> Res<()> {
        self.take(mono, Duration::ZERO).map(|_| ())
    }

    fn take(&mut self, mono: &mut Vec<f32>, wait: Duration) -> Res<bool> {
        mono.clear();
        match self {
            Mic::Asio(asio) => Ok(asio.read(mono, wait)),
            Mic::Wasapi { event, capture, bytes, .. } => {
                if !wait.is_zero() && event.wait_for_event(wait.as_millis() as u32).is_err() {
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

fn output_id(name: &str) -> Res<String> {
    Ok(find(Direction::Render, name)?.get_id()?)
}

/// "Hear myself" plays on every speaker that is on, the default one when none is picked. An
/// unplugged speaker is left out rather than swapped for the default, which would play it twice.
fn open_monitors(settings: &Settings) -> Res<Vec<Output>> {
    if settings.outputs.is_empty() {
        let device = get_default_device(&Direction::Render)?;
        return Ok(vec![named(&device.get_friendlyname()?, Output::open_fast(&device.get_id()?, RATE))?]);
    }
    let all = DeviceCollection::new(&Direction::Render)?;
    let mut monitors = Vec::new();
    for device in &all {
        let device = device?;
        let name = device.get_friendlyname()?;
        if settings.outputs.iter().any(|o| *o == name) {
            monitors.push(named(&name, Output::open_fast(&device.get_id()?, RATE))?);
        }
    }
    Ok(monitors)
}

/// One live mic with its own effects.
struct Source {
    name: String,
    mic: Mic,
    label: String,
    chain: Chain,
    volume: f32,
    /// What a mic on its own clock captured that the mix hasn't used yet.
    waiting: VecDeque<f32>,
    primed: bool,
    block: Vec<f32>,
}

impl Source {
    /// Fills `block` with `n` samples from a mic that isn't the one setting the pace. It only
    /// starts once a cushion has built up, and after running dry it waits for one again.
    fn follow(&mut self, n: usize, scratch: &mut Vec<f32>) -> Res<()> {
        self.mic.drain(scratch)?;
        self.waiting.extend(scratch.iter());
        if self.waiting.len() > n + CUSHION + SLACK {
            let extra = self.waiting.len() - n - CUSHION;
            self.waiting.drain(..extra);
        }
        if !self.primed && self.waiting.len() >= n + CUSHION {
            self.primed = true;
        }
        self.block.clear();
        if self.primed {
            let take = n.min(self.waiting.len());
            self.block.extend(self.waiting.drain(..take));
            self.primed = take == n;
        }
        self.block.resize(n, 0.0);
        Ok(())
    }
}

/// Opens every live mic that is connected. The second value is true when some live mic wasn't.
fn open_live_mics(settings: &Settings) -> Res<(Vec<Source>, bool)> {
    let mut sources = Vec::new();
    let mut missing = false;
    for name in &settings.live_mics {
        match Mic::open(name)? {
            Some(OpenMic { mic, label }) => sources.push(Source {
                name: name.clone(),
                mic,
                label,
                chain: Chain::new(settings.mic_params(name)),
                volume: db(settings.mic_volume(name)),
                waiting: VecDeque::new(),
                primed: false,
                block: Vec::with_capacity(RATE / 50),
            }),
            None => missing = true,
        }
    }
    Ok((sources, missing))
}

fn peak(block: &[f32]) -> f32 {
    block.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

/// One run of the audio path, until a setting changes that needs the devices reopened. The first
/// live mic sets the pace, the others are read in between and mixed in.
fn session(shared: &Arc<Shared>) -> Res<()> {
    let mut settings = shared.settings.lock().unwrap().clone();
    let seen = shared.version.load(Ordering::Acquire);

    let (mut sources, missing) = open_live_mics(&settings)?;
    if sources.is_empty() {
        shared.set_status(if settings.live_mics.is_empty() { "No mic is live" } else { "No live mic is connected" });
        std::thread::sleep(Duration::from_secs(2));
        return Ok(());
    }

    let mut cable = named("VB-Cable", Output::open_steady(&output_id(CABLE_PLAYBACK)?, RATE))?;
    let mut monitors = if settings.monitor { open_monitors(&settings)? } else { Vec::new() };
    let mut monitor_volume = db(settings.monitor_volume);

    let mut recorder: Option<Recorder> = None;
    for source in &sources {
        source.mic.start()?;
    }
    shared.running.store(true, Ordering::Relaxed);
    let monitor_label = monitors.first().map(|out| format!(", hear myself every {:.1} ms", out.period_ms())).unwrap_or_default();
    let labels: Vec<&str> = sources.iter().map(|s| s.label.as_str()).collect();
    shared.set_status(format!("Processing {}{monitor_label}", labels.join(" + ")));

    let mut lead = Vec::with_capacity(RATE / 50);
    let mut scratch = Vec::with_capacity(RATE / 50);
    let mut mix = Vec::with_capacity(RATE / 50);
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
            // a missing mic may have been plugged in, the window bumps the version when devices change
            if !s.enabled || s.live_mics != settings.live_mics || missing || s.monitor != settings.monitor || (s.monitor && s.outputs != settings.outputs) {
                return Ok(());
            }
            for source in &mut sources {
                source.chain.set(s.mic_params(&source.name));
                source.volume = db(s.mic_volume(&source.name));
            }
            monitor_volume = db(s.monitor_volume);
            settings = s;
        }
        if sources.iter().any(|s| s.mic.wants_reset()) {
            return Ok(());
        }
        if !sources[0].mic.read(&mut lead)? {
            continue;
        }
        let n = lead.len();
        mix.clear();
        mix.resize(n, 0.0);
        for (i, source) in sources.iter_mut().enumerate() {
            if i == 0 {
                source.block.clear();
                source.block.extend_from_slice(&lead);
            } else {
                source.follow(n, &mut scratch)?;
            }
            let edited = source.name == settings.input;
            if edited {
                Shared::note_peak(&shared.in_peak, peak(&source.block));
            }
            source.chain.process(&mut source.block);
            if edited {
                Shared::note_peak(&shared.out_peak, peak(&source.block));
            }
            shared.note_mic_peak(&source.name, peak(&source.block) * source.volume);
            for (m, v) in mix.iter_mut().zip(&source.block) {
                *m += v * source.volume;
            }
        }

        // a shared app goes to the others only: it already plays on the speakers
        to_cable.clear();
        to_cable.extend_from_slice(&mix);
        crate::share::mix_into(&mut to_cable);
        cable.write(&to_cable, 1.0)?;
        for out in &mut monitors {
            out.write(&mix, monitor_volume)?;
        }

        let want = shared.recording.load(Ordering::Relaxed);
        if want && recorder.is_none() {
            let preset = shared.settings.lock().unwrap().preset.clone();
            recorder = Some(Recorder::new(if preset.is_empty() { "Custom".into() } else { preset }));
        }
        let full = recorder.as_mut().map_or(false, |r| !r.push(&mix));
        if recorder.is_some() && (!want || full) {
            shared.recording.store(false, Ordering::Relaxed);
            *shared.take_done.lock().unwrap() = recorder.take().and_then(Recorder::finish);
        }
    }
}

pub fn start(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let _ = initialize_mta();
        // without this a game or a build takes the processor for longer than the outputs have sound waiting
        let mut task = 0;
        let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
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
