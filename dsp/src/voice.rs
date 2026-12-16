//! Voice changer: pitch, formant and a pitch snap that makes a voice sound tuned or robotic.
//!
//! TD-PSOLA: the voice is cut into grains two periods long at the pitch it was sung at, and the
//! grains are laid down again closer together or further apart. That changes the pitch and
//! keeps the formants. Stretching each grain on its way shifts the formants on their own.
use crate::{Biquad, Kind, RATE};
use std::collections::VecDeque;

const RING: usize = 8192;
const MASK: usize = RING - 1;
const MIN_FREQ: f32 = 80.0;
const MAX_FREQ: f32 = 900.0;
const MAX_PERIOD: f32 = RATE / MIN_FREQ;
const MIN_PERIOD: f32 = RATE / MAX_FREQ;
/// How far the formants go either way, in semitones.
pub const FORMANT_RANGE: f32 = 6.0;
// widest grain half laid down: the longest period stretched by the lowest formant
const MAX_HALF: f32 = MAX_PERIOD * 1.415;
/// Samples the voice comes out late. A grain needs its whole second period before it can go.
pub const LATENCY: usize = (MAX_HALF + MAX_PERIOD) as usize + 16;
// grain spacing for breath and S sounds, which have no pitch
const NOISE_PERIOD: f32 = 240.0;

// pitch detection runs at half rate on the last few periods
const DETECT_EVERY: usize = 256;
const DETECT_LAGS: usize = (MAX_PERIOD / 2.0) as usize;
const DETECT_LEN: usize = DETECT_LAGS * 2;
// YIN's dip threshold, lower is stricter about calling something voiced
const VOICED_DIP: f32 = 0.15;
const SILENT: f32 = 1e-3;

// the metallic ring: a short comb with feedback
const METAL_DELAY: usize = 192;
const METAL_FEEDBACK: f32 = 0.65;

#[derive(Clone, Copy)]
struct Mark {
    pos: i64,
    period: f32,
    voiced: bool,
}

pub struct Voice {
    on: bool,
    pitch: f32,
    formant: f32,
    tune: f32,
    metal: f32,
    input: Vec<f32>,
    out: Vec<f32>,
    weight: Vec<f32>,
    // samples written so far, the input time of the next one
    n: i64,
    marks: VecDeque<Mark>,
    next_mark: i64,
    next_grain: f64,
    period: f32,
    voiced: bool,
    half_rate: Biquad,
    detect: Vec<f32>,
    detect_at: usize,
    comb: Vec<f32>,
    comb_at: usize,
}

impl Voice {
    pub fn new() -> Self {
        let mut half_rate = Biquad::default();
        half_rate.set(Kind::LowPass, 4000.0, 0.0, 0.707);
        Voice {
            on: false,
            pitch: 0.0,
            formant: 0.0,
            tune: 0.0,
            metal: 0.0,
            input: vec![0.0; RING],
            out: vec![0.0; RING],
            weight: vec![0.0; RING],
            n: 0,
            marks: VecDeque::new(),
            next_mark: 0,
            next_grain: LATENCY as f64,
            period: NOISE_PERIOD,
            voiced: false,
            half_rate,
            detect: Vec::with_capacity(DETECT_LEN * 2),
            detect_at: 0,
            comb: vec![0.0; METAL_DELAY],
            comb_at: 0,
        }
    }

    /// Pitch and formant in semitones, tune and metal from 0 to 1.
    pub fn set(&mut self, on: bool, pitch: f32, formant: f32, tune: f32, metal: f32) {
        self.on = on;
        self.pitch = pitch;
        self.formant = formant.clamp(-FORMANT_RANGE, FORMANT_RANGE);
        self.tune = tune.clamp(0.0, 1.0);
        self.metal = metal.clamp(0.0, 1.0);
    }

    pub fn latency(&self) -> usize {
        if self.on { LATENCY } else { 0 }
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.on {
            return;
        }
        for s in buf.iter_mut() {
            *s = self.run(*s);
        }
    }

    fn run(&mut self, x: f32) -> f32 {
        self.input[self.n as usize & MASK] = x;
        self.listen(x);
        self.n += 1;
        self.add_marks();
        let now = self.n - 1;
        // a grain reaches MAX_HALF back from its centre, so everything that touches `now` is down
        while self.next_grain <= (now as f64) + MAX_HALF as f64 {
            self.lay_grain();
        }
        let i = now as usize & MASK;
        // overlapping grains are scaled back, but the quiet gaps between pulses of a lowered voice
        // stay quiet: dividing there would blow the window tails up into crackle
        let y = self.out[i] / self.weight[i].max(1.0);
        self.out[i] = 0.0;
        self.weight[i] = 0.0;
        self.ring(y)
    }

    /// Feeds the pitch detector and runs it every few hundred samples.
    fn listen(&mut self, x: f32) {
        let low = self.half_rate.run(x);
        if self.n % 2 == 0 {
            self.detect.push(low);
            if self.detect.len() > DETECT_LEN * 2 {
                self.detect.drain(..DETECT_LEN);
            }
        }
        self.detect_at += 1;
        if self.detect_at >= DETECT_EVERY && self.detect.len() >= DETECT_LEN {
            self.detect_at = 0;
            let window = &self.detect[self.detect.len() - DETECT_LEN..];
            match detect_period(window) {
                Some(half_period) => {
                    self.period = (half_period * 2.0).clamp(MIN_PERIOD, MAX_PERIOD);
                    self.voiced = true;
                }
                None => {
                    self.period = NOISE_PERIOD;
                    self.voiced = false;
                }
            }
        }
    }

    /// Analysis marks one period apart, each once its second period is in.
    fn add_marks(&mut self) {
        while self.next_mark + (self.period.ceil() as i64) < self.n {
            self.marks.push_back(Mark { pos: self.next_mark, period: self.period, voiced: self.voiced });
            self.next_mark += self.period.round().max(1.0) as i64;
        }
        let oldest = self.n - (RING as i64) / 2;
        while self.marks.len() > 2 && self.marks[1].pos < oldest {
            self.marks.pop_front();
        }
    }

    fn lay_grain(&mut self) {
        let centre = self.next_grain.round() as i64;
        let source = centre - LATENCY as i64;
        let Some(mark) = self.marks.iter().min_by_key(|m| (m.pos - source).abs()).copied() else {
            self.next_grain += NOISE_PERIOD as f64;
            return;
        };
        let ratio = self.ratio(mark);
        let stretch = 2f32.powf(self.formant / 12.0);
        let half = (mark.period / stretch).round().max(1.0) as i64;
        for k in -half..=half {
            let at = mark.pos as f32 + k as f32 * stretch;
            let w = 0.5 + 0.5 * (std::f32::consts::PI * k as f32 / half as f32).cos();
            let i = (centre + k) as usize & MASK;
            self.out[i] += w * self.read(at);
            self.weight[i] += w;
        }
        self.next_grain += (mark.period / ratio).max(1.0) as f64;
    }

    /// How much higher a grain is laid down: the pitch shift, then pulled toward the nearest note.
    fn ratio(&self, mark: Mark) -> f32 {
        let shift = 2f32.powf(self.pitch / 12.0);
        if !mark.voiced || self.tune == 0.0 {
            return shift;
        }
        let note = 12.0 * (RATE / mark.period * shift / 440.0).log2();
        let target = note + (note.round() - note) * self.tune;
        shift * 2f32.powf((target - note) / 12.0)
    }

    fn read(&self, at: f32) -> f32 {
        let i = at.floor();
        let frac = at - i;
        let a = self.input[i as i64 as usize & MASK];
        let b = self.input[(i as i64 + 1) as usize & MASK];
        a + (b - a) * frac
    }

    fn ring(&mut self, x: f32) -> f32 {
        if self.metal == 0.0 {
            return x;
        }
        let delayed = self.comb[self.comb_at];
        let y = x + delayed * METAL_FEEDBACK;
        self.comb[self.comb_at] = y;
        self.comb_at = (self.comb_at + 1) % METAL_DELAY;
        x * (1.0 - self.metal * 0.5) + y * self.metal * 0.5 * (1.0 - METAL_FEEDBACK)
    }
}

/// YIN on a half-rate window. The period in half-rate samples, or None when nothing is sung.
fn detect_period(window: &[f32]) -> Option<f32> {
    let energy = window.iter().map(|v| v * v).sum::<f32>() / window.len() as f32;
    if energy.sqrt() < SILENT {
        return None;
    }
    let len = window.len() - DETECT_LAGS;
    let mut dip = vec![1.0f32; DETECT_LAGS + 1];
    let mut total = 0.0;
    for lag in 1..=DETECT_LAGS {
        let d: f32 = (0..len).map(|j| (window[j] - window[j + lag]).powi(2)).sum();
        total += d;
        dip[lag] = if total > 0.0 { d * lag as f32 / total } else { 1.0 };
    }
    let shortest = (MIN_PERIOD / 2.0) as usize;
    let mut lag = (shortest..DETECT_LAGS).find(|&l| dip[l] < VOICED_DIP)?;
    while lag + 1 < DETECT_LAGS && dip[lag + 1] < dip[lag] {
        lag += 1;
    }
    // the dip lies between samples, a parabola through three points finds it
    let (a, b, c) = (dip[lag - 1], dip[lag], dip[lag + 1]);
    let bend = a - 2.0 * b + c;
    let offset = if bend.abs() > 1e-9 { 0.5 * (a - c) / bend } else { 0.0 };
    Some(lag as f32 + offset.clamp(-1.0, 1.0))
}
