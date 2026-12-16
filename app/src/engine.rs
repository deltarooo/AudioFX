//! The audio side. One thread captures every live mic, runs each through its own effect chain,
//! mixes them and writes the result into the virtual cable, and to the headphones too when
//! monitoring is on.
use crate::state::{self, Settings, Take};
use micfx_dsp::Params;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub const CABLE_PLAYBACK: &str = "CABLE Input";
#[cfg(windows)]
pub const CABLE_MIC: &str = "CABLE Output";
/// The microphone other apps pick to hear the processed voice.
#[cfg(windows)]
pub const VIRTUAL_MIC: &str = CABLE_MIC;
#[cfg(not(windows))]
pub const VIRTUAL_MIC: &str = crate::pulse::MIC_DESCRIPTION;
pub const MAX_TAKE_SECONDS: f32 = 60.0;

/// What the window and the audio thread share.
pub struct Shared {
    pub settings: Mutex<Settings>,
    /// Bumped on every settings change so the audio thread only looks when it has to.
    pub version: AtomicU64,
    /// Levels of the mic being edited, before and after its effects.
    pub in_peak: AtomicU32,
    pub out_peak: AtomicU32,
    /// What each live mic adds to the mix since the window last looked, linear.
    pub mic_peaks: Mutex<BTreeMap<String, f32>>,
    pub running: AtomicBool,
    pub status: Mutex<String>,
    /// Problems with the speakers, empty when there are none.
    pub speaker_status: Mutex<String>,
    pub recording: AtomicBool,
    pub quit: AtomicBool,
    pub take_done: Mutex<Option<Take>>,
    pub rack: crate::plugins::Rack,
}

impl Shared {
    pub fn new(settings: Settings) -> Arc<Self> {
        Arc::new(Shared {
            settings: Mutex::new(settings),
            version: AtomicU64::new(1),
            in_peak: AtomicU32::new(0),
            out_peak: AtomicU32::new(0),
            mic_peaks: Mutex::new(BTreeMap::new()),
            running: AtomicBool::new(false),
            status: Mutex::new(String::new()),
            speaker_status: Mutex::new(String::new()),
            recording: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            take_done: Mutex::new(None),
            rack: crate::plugins::Rack::default(),
        })
    }

    pub fn update(&self, change: impl FnOnce(&mut Settings)) {
        let mut s = self.settings.lock().unwrap();
        change(&mut s);
        s.save();
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn params(&self) -> Params {
        self.settings.lock().unwrap().params.clone()
    }

    pub fn set_status(&self, text: impl Into<String>) {
        *self.status.lock().unwrap() = text.into();
    }

    #[cfg(windows)]
    pub fn set_speaker_status(&self, text: String) {
        *self.speaker_status.lock().unwrap() = text;
    }

    /// Highest level since the last call, as a linear amplitude.
    pub fn take_peak(slot: &AtomicU32) -> f32 {
        f32::from_bits(slot.swap(0, Ordering::Relaxed))
    }

    pub fn note_mic_peak(&self, name: &str, value: f32) {
        let mut peaks = self.mic_peaks.lock().unwrap();
        let peak = peaks.entry(name.to_string()).or_insert(0.0);
        *peak = peak.max(value);
    }

    pub fn take_mic_peaks(&self) -> BTreeMap<String, f32> {
        std::mem::take(&mut *self.mic_peaks.lock().unwrap())
    }

    pub fn note_peak(slot: &AtomicU32, value: f32) {
        if value > f32::from_bits(slot.load(Ordering::Relaxed)) {
            slot.store(value.to_bits(), Ordering::Relaxed);
        }
    }
}

/// Collects a test recording and writes it as a 16 bit mono WAV.
pub struct Recorder {
    samples: Vec<f32>,
    preset: String,
}

impl Recorder {
    pub fn new(preset: String) -> Self {
        Recorder { samples: Vec::with_capacity(48000 * 10), preset }
    }

    pub fn push(&mut self, block: &[f32]) -> bool {
        self.samples.extend_from_slice(block);
        self.samples.len() as f32 / 48000.0 < MAX_TAKE_SECONDS
    }

    pub fn finish(self) -> Option<Take> {
        if self.samples.len() < 48000 / 3 {
            return None;
        }
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        let file = format!("take-{time}.wav");
        let _ = std::fs::create_dir_all(state::takes_dir());
        let peak = self.samples.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let clipped = self.samples.iter().filter(|v| v.abs() >= 1.0).count();
        let mut bytes = Vec::with_capacity(44 + self.samples.len() * 2);
        let data = (self.samples.len() * 2) as u32;
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&48000u32.to_le_bytes());
        bytes.extend_from_slice(&96000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data.to_le_bytes());
        for s in &self.samples {
            bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        std::fs::write(state::takes_dir().join(&file), bytes).ok()?;
        Some(Take { file, time, preset: self.preset, seconds: self.samples.len() as f32 / 48000.0, peak: micfx_dsp::to_db(peak), clipped })
    }
}

/// Reads a take back as mono samples.
pub fn read_take(file: &str) -> Vec<f32> {
    let Ok(bytes) = std::fs::read(state::takes_dir().join(file)) else { return Vec::new() };
    bytes.get(44..).unwrap_or(&[]).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect()
}

#[cfg(windows)]
#[path = "engine_win.rs"]
mod platform;

#[cfg(not(windows))]
#[path = "engine_linux.rs"]
mod platform;

pub use platform::{all_outputs, inputs, outputs, play, start, stop_playback};
