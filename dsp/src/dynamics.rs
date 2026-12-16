use crate::{db, to_db, RATE};
use std::collections::VecDeque;
use std::f32::consts::PI;

fn coef(ms: f32) -> f32 {
    (-1.0 / (RATE * ms / 1000.0)).exp()
}

// the key only listens between these, so a bump on the desk or a keyboard click doesn't open it
const KEY_HP_HZ: f32 = 100.0;
const KEY_LP_HZ: f32 = 8000.0;
// the level is the key's power averaged over about this long: a 2 ms click doesn't count,
// the end of a word shows within a few ms
const FOLLOW_MS: f32 = 10.0;
// closes this far under where it opens, so a voice hovering at the threshold doesn't flutter it
const CLOSE_BELOW_DB: f32 = 6.0;
const ATTACK_MS: f32 = 5.0;
const RELEASE_MS: f32 = 120.0;
const MAX_HOLD_MS: f32 = 2000.0;
const DENORMAL: f32 = 1e-20;
// the key's filters can ring a little above the input's own peak
const KEY_OVERSHOOT: f32 = 2.0;

fn samples(ms: f32) -> f32 {
    ms * 0.001 * RATE
}

/// The Linux plugin's own gate (gate.c), sample for sample. Opens when the voice gets above the
/// threshold, stays open while it is above the close level, closes `hold` ms after the last time
/// it was, then fades out over the release.
pub struct Gate {
    on: bool,
    open: f32,
    close: f32,
    hold: f32,
    up: f32,
    down: f32,
    follow: f32,
    hp_a: f32,
    lp_b: f32,
    hp_x: f32,
    hp_y: f32,
    lp1: f32,
    lp2: f32,
    level: f32,
    gain: f32,
    held: f32,
}

impl Gate {
    pub fn new() -> Self {
        Gate {
            on: true,
            open: 0.0,
            close: 0.0,
            hold: 0.0,
            up: 1.0 / samples(ATTACK_MS).max(1.0),
            down: 1.0 / samples(RELEASE_MS).max(1.0),
            follow: (-1.0 / samples(FOLLOW_MS)).exp(),
            hp_a: (-2.0 * PI * KEY_HP_HZ / RATE).exp(),
            lp_b: 1.0 - (-2.0 * PI * KEY_LP_HZ / RATE).exp(),
            hp_x: 0.0,
            hp_y: 0.0,
            lp1: 0.0,
            lp2: 0.0,
            level: 0.0,
            gain: 0.0,
            held: 0.0,
        }
    }

    pub fn set(&mut self, on: bool, threshold_db: f32, hold_ms: f32) {
        self.on = on;
        // compared with power, so dB / 10
        self.open = 10f32.powf(threshold_db / 10.0);
        self.close = 10f32.powf((threshold_db - CLOSE_BELOW_DB) / 10.0);
        self.hold = samples(hold_ms.clamp(0.0, MAX_HOLD_MS));
    }

    /// True when the gate is fully shut and a block peaking at `peak` can't open it.
    pub fn stays_shut(&self, peak: f32) -> bool {
        // the level is 2 x power, see run
        self.on && self.gain == 0.0 && 2.0 * peak * peak * KEY_OVERSHOOT < self.open
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        if !self.on {
            self.gain = 1.0;
            return x;
        }
        self.hp_y = self.hp_a * (self.hp_y + x - self.hp_x);
        self.hp_x = x;
        self.lp1 += self.lp_b * (self.hp_y - self.lp1);
        self.lp2 += self.lp_b * (self.lp1 - self.lp2);
        // times two so a steady tone reads at its peak
        self.level = self.follow * self.level + (1.0 - self.follow) * 2.0 * self.lp2 * self.lp2;
        if self.level >= self.open || (self.gain > 0.0 && self.level >= self.close) {
            self.held = self.hold;
            self.gain = (self.gain + self.up).min(1.0);
        } else if self.held > 0.0 {
            self.held -= 1.0;
        } else if self.gain > 0.0 {
            self.gain = (self.gain - self.down).max(0.0);
        }
        self.flush_denormals();
        // a squared fade sounds even, a straight one drops off at the very end
        x * self.gain * self.gain
    }

    fn flush_denormals(&mut self) {
        for v in [&mut self.hp_y, &mut self.lp1, &mut self.lp2, &mut self.level] {
            if v.abs() < DENORMAL {
                *v = 0.0;
            }
        }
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
