//! Effects that add to the voice instead of cleaning it: radio, echo and reverb.
use crate::{Biquad, Kind, RATE};

// a speaking voice peaks around here, the radio's drive keeps it about as loud as it came in
const TYPICAL_PEAK: f32 = 0.25;

/// A walkie-talkie: a narrow band and some crunch.
pub struct Radio {
    on: bool,
    drive: f32,
    low: [Biquad; 2],
    high: [Biquad; 2],
}

impl Radio {
    pub fn new() -> Self {
        Radio { on: false, drive: 1.0, low: Default::default(), high: Default::default() }
    }

    /// Band edges in Hz, drive from 0 to 1.
    pub fn set(&mut self, on: bool, low: f32, high: f32, drive: f32) {
        self.on = on;
        for f in &mut self.low {
            f.set(Kind::HighPass, low, 0.0, 0.707);
        }
        for f in &mut self.high {
            f.set(Kind::LowPass, high, 0.0, 0.707);
        }
        self.drive = 1.0 + drive.clamp(0.0, 1.0) * 15.0;
    }

    pub fn run(&mut self, x: f32) -> f32 {
        if !self.on {
            return x;
        }
        let mut y = x;
        for f in self.low.iter_mut().chain(self.high.iter_mut()) {
            y = f.run(y);
        }
        (y * self.drive).tanh() * TYPICAL_PEAK / (TYPICAL_PEAK * self.drive).tanh()
    }
}

const ECHO_RING: usize = 1 << 16;
// the repeats lose their top end like a real room or tape would
const ECHO_DARKEN: f32 = 4000.0;

pub struct Echo {
    on: bool,
    delay: usize,
    feedback: f32,
    mix: f32,
    line: Vec<f32>,
    at: usize,
    darken: Biquad,
}

impl Echo {
    pub fn new() -> Self {
        let mut darken = Biquad::default();
        darken.set(Kind::LowPass, ECHO_DARKEN, 0.0, 0.707);
        Echo { on: false, delay: 1, feedback: 0.0, mix: 0.0, line: vec![0.0; ECHO_RING], at: 0, darken }
    }

    /// Time in ms, feedback and mix from 0 to 1.
    pub fn set(&mut self, on: bool, time_ms: f32, feedback: f32, mix: f32) {
        self.on = on;
        self.delay = ((time_ms / 1000.0 * RATE) as usize).clamp(1, ECHO_RING - 1);
        self.feedback = feedback.clamp(0.0, 0.9);
        self.mix = mix.clamp(0.0, 1.0);
    }

    pub fn run(&mut self, x: f32) -> f32 {
        if !self.on {
            return x;
        }
        let back = self.line[(self.at + ECHO_RING - self.delay) % ECHO_RING];
        self.line[self.at] = x + self.darken.run(back) * self.feedback;
        self.at = (self.at + 1) % ECHO_RING;
        x + back * self.mix
    }

    /// How long the repeats take to die away, in samples.
    pub fn tail(&self) -> usize {
        if !self.on || self.feedback <= 0.0 {
            return self.delay;
        }
        // repeats until they are 60 dB down
        let repeats = (0.001f32.ln() / self.feedback.ln()).ceil() as usize;
        self.delay * (repeats + 1)
    }
}

// Freeverb's tunings, made for 44.1 kHz
const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
const ALLPASSES: [usize; 4] = [556, 441, 341, 225];
const TUNED_AT: f32 = 44100.0;
const COMB_INPUT: f32 = 0.015;
const WET_SCALE: f32 = 3.0;
const ALLPASS_FEEDBACK: f32 = 0.5;
/// Longest the reverb rings, in samples.
pub const REVERB_TAIL: usize = 4 * RATE as usize;

struct Comb {
    line: Vec<f32>,
    at: usize,
    stored: f32,
}

struct Allpass {
    line: Vec<f32>,
    at: usize,
}

/// A room around the voice, after Freeverb.
pub struct Reverb {
    on: bool,
    room: f32,
    damp: f32,
    mix: f32,
    combs: Vec<Comb>,
    allpasses: Vec<Allpass>,
}

fn scaled(length: usize) -> usize {
    (length as f32 * RATE / TUNED_AT) as usize
}

impl Reverb {
    pub fn new() -> Self {
        Reverb {
            on: false,
            room: 0.8,
            damp: 0.3,
            mix: 0.0,
            combs: COMBS.iter().map(|&l| Comb { line: vec![0.0; scaled(l)], at: 0, stored: 0.0 }).collect(),
            allpasses: ALLPASSES.iter().map(|&l| Allpass { line: vec![0.0; scaled(l)], at: 0 }).collect(),
        }
    }

    /// Size and mix from 0 to 1.
    pub fn set(&mut self, on: bool, size: f32, mix: f32) {
        self.on = on;
        let size = size.clamp(0.0, 1.0);
        self.room = 0.7 + size * 0.22;
        self.damp = 0.4 - size * 0.2;
        self.mix = mix.clamp(0.0, 1.0);
    }

    pub fn run(&mut self, x: f32) -> f32 {
        if !self.on {
            return x;
        }
        let input = x * COMB_INPUT;
        let mut wet = 0.0;
        for c in &mut self.combs {
            let out = c.line[c.at];
            c.stored = out * (1.0 - self.damp) + c.stored * self.damp;
            c.line[c.at] = input + c.stored * self.room;
            c.at = (c.at + 1) % c.line.len();
            wet += out;
        }
        for a in &mut self.allpasses {
            let back = a.line[a.at];
            a.line[a.at] = wet + back * ALLPASS_FEEDBACK;
            a.at = (a.at + 1) % a.line.len();
            wet = back - wet;
        }
        x + wet * WET_SCALE * self.mix
    }
}
