//! The Mic FX effect chain: low cut, gain, denoise, gate, EQ, compressor, de-esser, limiter.
//! Mono, 48 kHz, processed in place. Parameters use the same names as the Linux plugin's
//! state file so presets move between the two.

mod biquad;
mod denoise;
mod dynamics;
mod params;

pub use biquad::{Biquad, Kind};
pub use params::{Params, PluginSlot};

use denoise::Denoiser;
use dynamics::{Compressor, Gate, Limiter};

pub const RATE: f32 = 48000.0;
// how long the gate has to sit shut on a quiet mic before the chain stops running for it
const IDLE_AFTER: usize = RATE as usize / 2;

pub struct Chain {
    params: Params,
    low_cut: Biquad,
    gain: f32,
    denoiser: Denoiser,
    gate: Gate,
    eq: [Biquad; 5],
    comp: Compressor,
    ds_low: Biquad,
    ds_high: Biquad,
    ds_comp: Compressor,
    limiter: Limiter,
    /// Samples in a row that came in too quiet to open the shut gate.
    quiet: usize,
}

impl Chain {
    pub fn new(params: &Params) -> Self {
        let mut chain = Chain {
            params: params.clone(),
            low_cut: Biquad::default(),
            gain: 1.0,
            denoiser: Denoiser::new(),
            gate: Gate::new(),
            eq: Default::default(),
            // values the Linux chain fixes on its compressor plugin
            comp: Compressor::new(0.0, 8.0, 160.0, 6.0),
            ds_low: Biquad::default(),
            ds_high: Biquad::default(),
            ds_comp: Compressor::new(0.5, 1.5, 60.0, 3.0),
            limiter: Limiter::new(0.15),
            quiet: 0,
        };
        chain.set(params);
        chain
    }

    pub fn set(&mut self, p: &Params) {
        self.params = p.clone();
        let bands = p.bands();
        // with the EQ off only a 10 Hz cut stays, which keeps DC out
        let (kind, freq, gain, q) = if p.eq_on { bands[0] } else { (Kind::HighPass, 10.0, 0.0, 0.707) };
        self.low_cut.set(kind, freq, gain, q);
        for (slot, &(kind, freq, gain, q)) in self.eq.iter_mut().zip(bands[1..].iter()) {
            let (kind, gain) = if p.eq_on { (kind, gain) } else { (Kind::Peaking, 0.0) };
            slot.set(kind, freq, gain, q);
        }
        self.gain = db(p.gain);
        self.denoiser.set(p.denoise_on, p.denoise_strength / 100.0);
        self.gate.set(p.gate_on, p.gate_threshold, p.gate_hold);
        self.comp.set(p.comp_threshold.max(-30.0), if p.comp_on { p.comp_ratio } else { 1.0 }, if p.comp_on { p.comp_makeup } else { 0.0 });
        // both halves at Q 0.5 with the high one inverted add back up flat
        self.ds_low.set(Kind::LowPass, p.deess_freq, 0.0, 0.5);
        self.ds_high.set(Kind::HighPass, p.deess_freq, 0.0, 0.5);
        self.ds_comp.set(p.deess_threshold.max(-30.0), if p.deess_on { 8.0 } else { 1.0 }, 0.0);
        self.limiter.set(if p.limit_on { p.limit_ceiling } else { 0.0 });
    }

    pub fn params(&self) -> &Params {
        &self.params
    }

    /// Samples of delay the chain adds with the current settings.
    pub fn latency(&self) -> usize {
        self.denoiser.latency() + self.limiter.latency()
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if self.idle(buf) {
            buf.fill(0.0);
            return;
        }
        for s in buf.iter_mut() {
            *s = self.low_cut.run(*s) * self.gain;
        }
        self.denoiser.process(buf);
        for s in buf.iter_mut() {
            let mut x = self.gate.run(*s);
            for band in self.eq.iter_mut() {
                x = band.run(x);
            }
            x = self.comp.run(x);
            let low = self.ds_low.run(x);
            let high = self.ds_high.run(x);
            x = low - self.ds_comp.run(high);
            *s = self.limiter.run(x);
        }
    }

    /// A mic behind a shut gate puts out silence anyway, so once it has been quiet for a while the
    /// chain is skipped. The check is on the sound before denoise, which only makes it quieter.
    fn idle(&mut self, buf: &[f32]) -> bool {
        let peak = buf.iter().fold(0.0f32, |m, s| m.max(s.abs())) * self.gain;
        if !self.gate.stays_shut(peak) {
            self.quiet = 0;
            return false;
        }
        self.quiet = self.quiet.saturating_add(buf.len());
        self.quiet > IDLE_AFTER
    }
}

pub fn db(value: f32) -> f32 {
    10f32.powf(value / 20.0)
}

pub fn to_db(value: f32) -> f32 {
    20.0 * value.max(1e-9).log10()
}
