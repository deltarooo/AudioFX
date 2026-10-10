use crate::{db, to_db, Biquad, Kind, RATE};
use std::collections::VecDeque;

fn coef(ms: f32) -> f32 {
    (-1.0 / (RATE * ms / 1000.0)).exp()
}

#[derive(PartialEq)]
enum Stage {
    Closed,
    Opening,
    Open,
    Holding(usize),
    Closing,
}

/// Noise gate keyed on the 100 Hz to 8 kHz band, so rumble and hiss do not hold it open.
pub struct Gate {
    on: bool,
    threshold: f32,
    key_low: Biquad,
    key_high: Biquad,
    env: f32,
    gain: f32,
    stage: Stage,
}

const ATTACK_MS: f32 = 5.0;
const HOLD_MS: f32 = 250.0;
const DECAY_MS: f32 = 200.0;

impl Gate {
    pub fn new() -> Self {
        let mut gate = Gate { on: true, threshold: 0.0, key_low: Biquad::default(), key_high: Biquad::default(), env: 0.0, gain: 0.0, stage: Stage::Closed };
        gate.key_low.set(Kind::HighPass, 100.0, 0.0, 0.707);
        gate.key_high.set(Kind::LowPass, 8000.0, 0.0, 0.707);
        gate
    }

    pub fn set(&mut self, on: bool, threshold_db: f32) {
        self.on = on;
        self.threshold = db(threshold_db);
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let key = self.key_high.run(self.key_low.run(x)).abs();
        self.env = key.max(self.env * coef(5.0));
        if !self.on {
            return x;
        }
        let loud = self.env > self.threshold;
        self.stage = match std::mem::replace(&mut self.stage, Stage::Closed) {
            Stage::Closed if loud => Stage::Opening,
            Stage::Opening => {
                self.gain += 1000.0 / (ATTACK_MS * RATE);
                if self.gain >= 1.0 {
                    self.gain = 1.0;
                    Stage::Open
                } else {
                    Stage::Opening
                }
            }
            Stage::Open if !loud => Stage::Holding((HOLD_MS * RATE / 1000.0) as usize),
            Stage::Holding(_) if loud => Stage::Open,
            Stage::Holding(0) => Stage::Closing,
            Stage::Holding(n) => Stage::Holding(n - 1),
            Stage::Closing if loud => Stage::Opening,
            Stage::Closing => {
                self.gain -= 1000.0 / (DECAY_MS * RATE);
                if self.gain <= 0.0 {
                    self.gain = 0.0;
                    Stage::Closed
                } else {
                    Stage::Closing
                }
            }
            other => other,
        };
        x * self.gain
    }
}

/// Feed-forward compressor with a soft knee.
pub struct Compressor {
    // 0 = follows loudness (RMS), 1 = follows peaks
    peakiness: f32,
    attack: f32,
    release: f32,
    knee: f32,
    threshold: f32,
    ratio: f32,
    makeup: f32,
    mean_square: f32,
    env: f32,
    pub reduction_db: f32,
}

impl Compressor {
    pub fn new(peakiness: f32, attack_ms: f32, release_ms: f32, knee_radius_db: f32) -> Self {
        Compressor { peakiness, attack: coef(attack_ms), release: coef(release_ms), knee: knee_radius_db, threshold: 0.0, ratio: 1.0, makeup: 1.0, mean_square: 0.0, env: 0.0, reduction_db: 0.0 }
    }

    pub fn set(&mut self, threshold_db: f32, ratio: f32, makeup_db: f32) {
        self.threshold = threshold_db;
        self.ratio = ratio.max(1.0);
        self.makeup = db(makeup_db);
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let rms_coef = coef(10.0);
        self.mean_square = x * x + rms_coef * (self.mean_square - x * x);
        let level = self.mean_square.sqrt() * (1.0 - self.peakiness) + x.abs() * self.peakiness;
        let c = if level > self.env { self.attack } else { self.release };
        self.env = level + c * (self.env - level);

        let over = to_db(self.env) - self.threshold;
        let slope = 1.0 - 1.0 / self.ratio;
        self.reduction_db = if over <= -self.knee {
            0.0
        } else if over >= self.knee {
            slope * over
        } else {
            slope * (over + self.knee) * (over + self.knee) / (4.0 * self.knee)
        };
        x * db(-self.reduction_db) * self.makeup
    }
}

/// Brickwall limiter that looks 5 ms ahead, so peaks are turned down before they arrive
/// instead of being clipped.
pub struct Limiter {
    ceiling: f32,
    release: f32,
    delay: VecDeque<f32>,
    // required gains still inside the lookahead window, smallest at the front
    needs: VecDeque<(usize, f32)>,
    env: f32,
    window: VecDeque<f32>,
    sum: f32,
    n: usize,
}

const LOOKAHEAD: usize = 240;

impl Limiter {
    pub fn new(release_s: f32) -> Self {
        Limiter {
            ceiling: 1.0,
            release: coef(release_s * 1000.0),
            delay: std::iter::repeat(0.0).take(LOOKAHEAD).collect(),
            needs: VecDeque::new(),
            env: 1.0,
            window: std::iter::repeat(1.0).take(LOOKAHEAD).collect(),
            sum: LOOKAHEAD as f32,
            n: 0,
        }
    }

    pub fn set(&mut self, ceiling_db: f32) {
        self.ceiling = db(ceiling_db);
    }

    pub fn latency(&self) -> usize {
        LOOKAHEAD
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        let need = if x.abs() > self.ceiling { self.ceiling / x.abs() } else { 1.0 };
        while self.needs.back().map_or(false, |&(_, g)| g >= need) {
            self.needs.pop_back();
        }
        self.needs.push_back((self.n, need));
        while self.needs.front().map_or(false, |&(i, _)| i + LOOKAHEAD < self.n) {
            self.needs.pop_front();
        }
        self.n += 1;
        let lowest = self.needs.front().unwrap().1;

        // recover slowly, drop at once; averaging over the lookahead turns that drop into a ramp
        self.env = lowest.min(1.0 + self.release * (self.env - 1.0));
        self.sum += self.env - self.window.pop_front().unwrap();
        self.window.push_back(self.env);

        self.delay.push_back(x);
        let delayed = self.delay.pop_front().unwrap();
        delayed * (self.sum / LOOKAHEAD as f32).min(1.0)
    }
}
