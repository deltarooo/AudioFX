use super::{read_take, Recorder, Shared, CABLE_MIC, CABLE_PLAYBACK};
use crate::state::Settings;
use crate::asio::{self, AsioInput};
use crate::output::Output;
use micfx_dsp::{db, Chain};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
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
const HEALTH_EVERY: Duration = Duration::from_secs(10);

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
    Wasapi { client: AudioClient, event: Handle, capture: AudioCaptureClient, bytes: VecDeque<u8>, decoder: Decoder },
    Asio(AsioInput),
}

/// Turns what a mic delivers into mono at RATE. Usually Windows converts and this only mixes the
/// channels, but some drivers only take their own format and then this does all of it.
struct Decoder {
    channels: usize,
    sample_bytes: usize,
    float: bool,
    /// Device samples per output sample, 1 when the rate already matches.
    step: f64,
    phase: f64,
    last: f32,
}

impl Decoder {
    fn converted() -> Self {
        Decoder { channels: CH, sample_bytes: 4, float: true, step: 1.0, phase: 0.0, last: 0.0 }
    }

    fn native(format: &WaveFormat) -> Res<Self> {
        let channels = format.get_nchannels().max(1) as usize;
        let sample_bytes = format.get_blockalign() as usize / channels;
        let float = matches!(format.get_subformat()?, SampleType::Float);
        if !matches!((float, sample_bytes), (true, 4) | (false, 2..=4)) {
            return Err(format!("{} bit samples aren't supported", sample_bytes * 8).into());
        }
        Ok(Decoder { channels, sample_bytes, float, step: format.get_samplespersec() as f64 / RATE as f64, phase: 0.0, last: 0.0 })
    }

    fn sample(&self, b: &[u8]) -> f32 {
        match (self.float, self.sample_bytes) {
            (true, _) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            (false, 2) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0,
            // 24 bit goes into the top of an i32 so the sign comes along
            (false, 3) => i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0,
            _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.0,
        }
    }

    fn decode(&mut self, bytes: &mut VecDeque<u8>, mono: &mut Vec<f32>) {
        let frame_bytes = self.channels * self.sample_bytes;
        let mut frame = vec![0u8; frame_bytes];
        while bytes.len() >= frame_bytes {
            frame.iter_mut().for_each(|b| *b = bytes.pop_front().unwrap());
            let value = frame.chunks_exact(self.sample_bytes).map(|b| self.sample(b)).sum::<f32>() / self.channels as f32;
            if self.step == 1.0 {
                mono.push(value);
                continue;
            }
            // straight lines between device samples, plenty for a voice
            while self.phase < 1.0 {
                mono.push(self.last + (value - self.last) * self.phase as f32);
                self.phase += self.step;
            }
            self.phase -= 1.0;
            self.last = value;
        }
    }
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
        let decoder = match client.initialize_client(&format(), &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min }) {
            Ok(()) => Decoder::converted(),
            // the driver won't let Windows convert, so take its own format, which it can't refuse
            Err(_) => {
                client = named(&label, device.get_iaudioclient())?;
                let native = named(&label, client.get_mixformat())?;
                named(&label, client.initialize_client(&native, &Direction::Capture, &StreamMode::EventsShared { autoconvert: false, buffer_duration_hns: min }))?;
                named(&label, Decoder::native(&native))?
            }
        };
        let event = client.set_get_eventhandle()?;
        let capture = client.get_audiocaptureclient()?;
        Ok(Some(OpenMic { mic: Mic::Wasapi { client, event, capture, bytes: VecDeque::new(), decoder }, label }))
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
            Mic::Wasapi { event, capture, bytes, decoder, .. } => {
                if !wait.is_zero() && event.wait_for_event(wait.as_millis() as u32).is_err() {
                    return Ok(false);
                }
                while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
                    capture.read_from_device_to_deque(bytes)?;
                }
                decoder.decode(bytes, mono);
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
        let name = device.get_friendlyname()?;
        let out = named(&name, Output::open_fast(&device.get_id()?, RATE))?;
        crate::log::line(format!("hear myself on {name} (the default): {}", out.describe()));
        return Ok(vec![out]);
    }
    let all = DeviceCollection::new(&Direction::Render)?;
    let mut monitors = Vec::new();
    for device in &all {
        let device = device?;
        let name = device.get_friendlyname()?;
        if settings.outputs.iter().any(|o| *o == name) {
            let out = named(&name, Output::open_fast(&device.get_id()?, RATE))?;
            crate::log::line(format!("hear myself on {name}: {}", out.describe()));
            monitors.push(out);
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
    plugins: Vec<crate::plugins::Runner>,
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
                plugins: Vec::new(),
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

/// How the audio loop is keeping up, written to the log every HEALTH_EVERY.
struct Health {
    since: Instant,
    slowest: Duration,
    largest_block: usize,
}

impl Health {
    fn new() -> Self {
        Health { since: Instant::now(), slowest: Duration::ZERO, largest_block: 0 }
    }

    fn note(&mut self, block: usize, took: Duration) {
        self.largest_block = self.largest_block.max(block);
        self.slowest = self.slowest.max(took);
    }

    fn report_when_due(&mut self, cable: &mut Output, monitors: &mut [Output]) {
        if self.since.elapsed() < HEALTH_EVERY {
            return;
        }
        let block_ms = self.largest_block as f32 * 1000.0 / RATE as f32;
        let mut text = format!("mic blocks up to {block_ms:.1} ms, effects took up to {:.2} ms; cable: {}", self.slowest.as_secs_f32() * 1000.0, cable.take_stats());
        for (i, out) in monitors.iter_mut().enumerate() {
            text += &format!("; hear myself {}: {}", i + 1, out.take_stats());
        }
        crate::log::line(text);
        *self = Health::new();
    }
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
    crate::log::line(format!("cable: {}", cable.describe()));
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
    crate::log::line(format!("started with {}", labels.join(" + ")));
    let mut health = Health::new();

    let mut lead = Vec::with_capacity(RATE / 50);
    let mut scratch = Vec::with_capacity(RATE / 50);
    let mut mix = Vec::with_capacity(RATE / 50);
    let mut to_cable = Vec::with_capacity(RATE / 50);
    let mut current = seen;
    // the plugins are picked up on the first block
    let mut rack_seen = None;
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
                crate::log::line("settings or devices changed, reopening");
                return Ok(());
            }
            for source in &mut sources {
                source.chain.set(s.mic_params(&source.name));
                source.volume = db(s.mic_volume(&source.name));
            }
            monitor_volume = db(s.monitor_volume);
            settings = s;
            rack_seen = None;
        }
        let rack_now = shared.rack.generation();
        if rack_seen != Some(rack_now) {
            rack_seen = Some(rack_now);
            for source in &mut sources {
                source.plugins = shared.rack.chain(&source.name, &settings.mic_params(&source.name).plugins).into_iter().map(crate::plugins::Runner::new).collect();
            }
        }
        if sources.iter().any(|s| s.mic.wants_reset()) {
            crate::log::line("the ASIO driver asked to be reopened");
            return Ok(());
        }
        if !sources[0].mic.read(&mut lead)? {
            continue;
        }
        let n = lead.len();
        let work_started = Instant::now();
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
            for plugin in &mut source.plugins {
                plugin.process(&mut source.block);
            }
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
        health.note(n, work_started.elapsed());
        cable.write(&to_cable, 1.0)?;
        for out in &mut monitors {
            out.write(&mix, monitor_volume)?;
        }
        health.report_when_due(&mut cable, &mut monitors);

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
        // a missing device fails every second, the log only needs it once
        let mut last_error = String::new();
        while !shared.quit.load(Ordering::Relaxed) {
            if !shared.settings.lock().unwrap().enabled {
                shared.running.store(false, Ordering::Relaxed);
                shared.set_status("Off");
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            if let Err(error) = session(&shared) {
                // a device was unplugged or is busy, try again shortly
                let text = error.to_string();
                if text != last_error {
                    crate::log::line(format!("audio problem: {text}"));
                    last_error = text;
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn decoder(channels: usize, sample_bytes: usize, float: bool, rate: f64) -> Decoder {
        Decoder { channels, sample_bytes, float, step: rate / RATE as f64, phase: 0.0, last: 0.0 }
    }

    #[test]
    fn ints_keep_their_sign_and_size() {
        let mut mono = Vec::new();
        let mut bytes: VecDeque<u8> = [0x00, 0x00, 0xC0, 0x00, 0x00, 0x40].into_iter().collect();
        decoder(2, 3, false, 48000.0).decode(&mut bytes, &mut mono);
        assert_eq!(mono, [0.0]);
        let mut bytes: VecDeque<u8> = (-16384i16).to_le_bytes().into_iter().collect();
        decoder(1, 2, false, 48000.0).decode(&mut bytes, &mut mono);
        assert_eq!(mono, [0.0, -0.5]);
    }

    #[test]
    fn other_rates_come_out_at_ours() {
        let mut d = decoder(1, 4, true, 44100.0);
        let mut mono = Vec::new();
        for _ in 0..100 {
            let mut bytes: VecDeque<u8> = std::iter::repeat_n(0.5f32.to_le_bytes(), 441).flatten().collect();
            d.decode(&mut bytes, &mut mono);
        }
        assert!((mono.len() as i64 - 48000).abs() <= 1, "{}", mono.len());
        assert!(mono[10..].iter().all(|v| (v - 0.5).abs() < 1e-6));
    }
}
