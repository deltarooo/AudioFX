//! The audio side on Linux. Each live mic is read on its own thread, the first one sets the pace,
//! and the mix goes into AudioFX's virtual mic and to the speakers for "hear myself".
use super::{read_take, Recorder, Shared};
use crate::pulse;
use crate::state::Settings;
use libpulse_binding::def::BufferAttr;
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::Direction;
use libpulse_simple_binding::Simple;
use micfx_dsp::{db, Chain};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

type Res<T> = Result<T, String>;

const RATE: usize = 48000;
// 10 ms blocks, the same pace the Windows side ends up at
const BLOCK: usize = RATE / 100;
const READ_WAIT: Duration = Duration::from_millis(500);
// a mic on its own clock keeps this much waiting, its blocks arrive at other times than the lead's
const CUSHION: usize = RATE / 100;
const SLACK: usize = RATE / 50;
// past this the lead mic has fallen behind (a busy PC), old blocks go so the voice catches up
const MAX_BEHIND_BLOCKS: usize = 4;
// what an output may have queued before blocks are skipped, so a slow device can't build up delay
const MAX_OUTPUT: usize = RATE * 60 / 1000;
const OUTPUT_TARGET_MS: u32 = 30;

fn spec() -> Spec {
    Spec { format: Format::FLOAT32NE, channels: 1, rate: RATE as u32 }
}

fn bytes(samples: &[f32]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(samples.as_ptr() as *const u8, std::mem::size_of_val(samples)) }
}

fn open(direction: Direction, device: Option<&str>, what: &str) -> Res<Simple> {
    let ms = |ms: u32| ms * RATE as u32 / 1000 * 4;
    let attr = match direction {
        Direction::Record => BufferAttr { maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: (BLOCK * 4) as u32 },
        _ => BufferAttr { maxlength: u32::MAX, tlength: ms(OUTPUT_TARGET_MS), prebuf: ms(10), minreq: u32::MAX, fragsize: u32::MAX },
    };
    Simple::new(None, "AudioFX", direction, device, what, &spec(), None, Some(&attr)).map_err(|e| format!("{}: {e}", device.unwrap_or("default")))
}

pub fn inputs() -> Vec<String> {
    pulse::mics().into_iter().map(|d| d.description).collect()
}

pub fn outputs() -> Vec<String> {
    pulse::speakers().into_iter().map(|d| d.description).collect()
}

pub fn all_outputs() -> Vec<String> {
    outputs()
}

/// Reads a mic on its own thread and hands over 10 ms blocks.
fn read_mic(device: String) -> Res<Receiver<Vec<f32>>> {
    let mic = open(Direction::Record, Some(&device), "Microphone")?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut block = vec![0.0f32; BLOCK];
        loop {
            let raw = unsafe { std::slice::from_raw_parts_mut(block.as_mut_ptr() as *mut u8, BLOCK * 4) };
            if mic.read(raw).is_err() || send.send(block.clone()).is_err() {
                return;
            }
        }
    });
    Ok(receive)
}

/// One live mic with its own effects.
struct Source {
    name: String,
    blocks: Receiver<Vec<f32>>,
    chain: Chain,
    plugins: Vec<crate::plugins::Runner>,
    volume: f32,
    waiting: VecDeque<f32>,
    primed: bool,
    block: Vec<f32>,
}

impl Source {
    /// The lead mic: waits for its next block and drops what piled up while the PC was busy.
    fn lead(&mut self) -> Res<bool> {
        let first = match self.blocks.recv_timeout(READ_WAIT) {
            Ok(block) => block,
            Err(RecvTimeoutError::Timeout) => return Ok(false),
            Err(RecvTimeoutError::Disconnected) => return Err(format!("{} stopped", self.name)),
        };
        let mut queued: VecDeque<Vec<f32>> = self.blocks.try_iter().collect();
        queued.push_front(first);
        while queued.len() > MAX_BEHIND_BLOCKS {
            queued.pop_front();
        }
        self.block.clear();
        self.block.extend(queued.into_iter().flatten());
        Ok(true)
    }

    /// Another mic, kept a little behind the lead so its blocks are there when they're needed.
    fn follow(&mut self, n: usize) {
        self.waiting.extend(self.blocks.try_iter().flatten());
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
    }
}

/// Somewhere the voice is played: the virtual mic or a speaker. Each one is written on its own
/// thread, a write waits for its device, so writing them one after another can take longer than
/// the audio in them.
struct Output {
    blocks: mpsc::Sender<Vec<f32>>,
}

impl Output {
    fn open(device: Option<&str>, what: &str) -> Res<Self> {
        let stream = open(Direction::Playback, device, what)?;
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || play_blocks(stream, receive));
        Ok(Output { blocks: send })
    }

    fn write(&self, samples: &[f32], volume: f32) -> Res<()> {
        let scaled = samples.iter().map(|s| s * volume).collect();
        self.blocks.send(scaled).map_err(|_| "an output stopped".to_string())
    }
}

/// Plays what the voice loop hands over, at the pace of the device.
fn play_blocks(stream: Simple, blocks: Receiver<Vec<f32>>) {
    let mut pending: VecDeque<Vec<f32>> = VecDeque::new();
    while let Ok(block) = blocks.recv() {
        pending.push_back(block);
        pending.extend(blocks.try_iter());
        // a device that plays slower than the mic sends would otherwise hold on to more and more
        while pending.iter().map(Vec::len).sum::<usize>() > MAX_OUTPUT {
            pending.pop_front();
        }
        for block in pending.drain(..) {
            if stream.write(bytes(&block)).is_err() {
                return;
            }
        }
    }
}

fn open_live_mics(settings: &Settings) -> (Vec<Source>, bool) {
    let mics = pulse::mics();
    let mut sources = Vec::new();
    let mut missing = false;
    for name in &settings.live_mics {
        match pulse::name_of(&mics, name).and_then(|device| read_mic(device).ok()) {
            Some(blocks) => sources.push(Source {
                name: name.clone(),
                blocks,
                chain: Chain::new(settings.mic_params(name)),
                plugins: Vec::new(),
                volume: db(settings.mic_volume(name)),
                waiting: VecDeque::new(),
                primed: false,
                block: Vec::with_capacity(BLOCK * MAX_BEHIND_BLOCKS),
            }),
            None => missing = true,
        }
    }
    (sources, missing)
}

/// "Hear myself" plays on every speaker that is on, the default one when none is picked.
fn open_monitors(settings: &Settings) -> Res<Vec<Output>> {
    if settings.outputs.is_empty() {
        return Ok(vec![Output::open(None, "Hear myself")?]);
    }
    let speakers = pulse::speakers();
    settings.outputs.iter().filter_map(|o| pulse::name_of(&speakers, o)).map(|name| Output::open(Some(&name), "Hear myself")).collect()
}

fn peak(block: &[f32]) -> f32 {
    block.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

/// One run of the audio path, until a setting changes that needs the devices reopened.
fn session(shared: &Arc<Shared>) -> Res<()> {
    let mut settings = shared.settings.lock().unwrap().clone();
    let seen = shared.version.load(Ordering::Acquire);

    pulse::ensure_mic()?;
    let (mut sources, missing) = open_live_mics(&settings);
    if sources.is_empty() {
        shared.set_status(if settings.live_mics.is_empty() { "No mic is live" } else { "No live mic is connected" });
        std::thread::sleep(Duration::from_secs(2));
        return Ok(());
    }
    let voice = Output::open(Some(pulse::SINK), "Voice")?;
    let monitors = if settings.monitor { open_monitors(&settings)? } else { Vec::new() };
    let mut monitor_volume = db(settings.monitor_volume);
    let mut recorder: Option<Recorder> = None;

    shared.running.store(true, Ordering::Relaxed);
    let names: Vec<&str> = sources.iter().map(|s| s.name.as_str()).collect();
    shared.set_status(format!("Processing {}", names.join(" + ")));
    crate::log::line(format!("started with {}", names.join(" + ")));

    let mut mix = Vec::with_capacity(BLOCK * MAX_BEHIND_BLOCKS);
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
        if !sources[0].lead()? {
            continue;
        }
        let n = sources[0].block.len();
        mix.clear();
        mix.resize(n, 0.0);
        for (i, source) in sources.iter_mut().enumerate() {
            if i > 0 {
                source.follow(n);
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

        voice.write(&mix, 1.0)?;
        for out in &monitors {
            out.write(&mix, monitor_volume)?;
        }

        let want = shared.recording.load(Ordering::Relaxed);
        if want && recorder.is_none() {
            let preset = shared.settings.lock().unwrap().preset.clone();
            recorder = Some(Recorder::new(if preset.is_empty() { "Custom".into() } else { preset }));
        }
        let full = recorder.as_mut().is_some_and(|r| !r.push(&mix));
        if recorder.is_some() && (!want || full) {
            shared.recording.store(false, Ordering::Relaxed);
            *shared.take_done.lock().unwrap() = recorder.take().and_then(Recorder::finish);
        }
    }
}

pub fn start(shared: Arc<Shared>) {
    std::thread::spawn(move || {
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

/// Plays a take on the default speaker.
pub fn play(file: &str, done: Arc<AtomicBool>) {
    let samples = read_take(file);
    PLAYING.store(false, Ordering::Relaxed);
    std::thread::spawn(move || {
        // lets a take that was already playing see the flag and stop first
        std::thread::sleep(Duration::from_millis(60));
        PLAYING.store(true, Ordering::Relaxed);
        if let Ok(out) = open(Direction::Playback, None, "Take") {
            for chunk in samples.chunks(BLOCK) {
                if !PLAYING.load(Ordering::Relaxed) || out.write(bytes(chunk)).is_err() {
                    break;
                }
            }
            if PLAYING.load(Ordering::Relaxed) {
                let _ = out.drain();
            }
        }
        done.store(true, Ordering::Relaxed);
    });
}
