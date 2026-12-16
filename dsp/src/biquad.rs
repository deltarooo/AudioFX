use crate::RATE;
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Peaking,
    HighPass,
    LowPass,
    LowShelf,
    HighShelf,
    Notch,
}

impl Kind {
    /// Cuts and notches ignore the gain.
    pub fn has_gain(self) -> bool {
        matches!(self, Kind::Peaking | Kind::LowShelf | Kind::HighShelf)
    }

    /// Shelves have a fixed slope, everything else takes a Q.
    pub fn has_width(self) -> bool {
        !matches!(self, Kind::LowShelf | Kind::HighShelf)
    }
}

/// Second order filter, transposed direct form 2.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
    set: Option<(Kind, f32, f32, f32)>,
}

impl Biquad {
    pub fn set(&mut self, kind: Kind, freq: f32, gain_db: f32, q: f32) {
        // recalculating on every slider tick is fine, clearing the state would click
        if self.set == Some((kind, freq, gain_db, q)) {
            return;
        }
        self.set = Some((kind, freq, gain_db, q));
        let (b, a) = coefficients(kind, freq, gain_db, q);
        self.b = [b[0] / a[0], b[1] / a[0], b[2] / a[0]];
        self.a = [a[1] / a[0], a[2] / a[0]];
    }

    #[inline]
    pub fn run(&mut self, x: f32) -> f32 {
        if self.set.is_none() {
            return x;
        }
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    /// Gain in dB at `freq`, for drawing the curve.
    pub fn response(kind: Kind, freq: f32, gain_db: f32, q: f32, at: f32) -> f32 {
        let (b, a) = coefficients(kind, freq, gain_db, q);
        // in double precision: near 20 Hz the terms cancel almost completely
        let w = 2.0 * std::f64::consts::PI * at as f64 / RATE as f64;
        let (c1, c2) = (w.cos(), (2.0 * w).cos());
        let mag = |c: [f32; 3]| {
            let c = [c[0] as f64, c[1] as f64, c[2] as f64];
            c[0] * c[0] + c[1] * c[1] + c[2] * c[2] + 2.0 * (c[0] * c[1] + c[1] * c[2]) * c1 + 2.0 * c[0] * c[2] * c2
        };
        (10.0 * (mag(b) / mag(a)).max(1e-12).log10()) as f32
    }
}

// same formulas the Linux popup draws its curve with, which matched the running chain to 0.3 dB
fn coefficients(kind: Kind, freq: f32, gain_db: f32, q: f32) -> ([f32; 3], [f32; 3]) {
    let w0 = 2.0 * PI * freq.min(RATE * 0.49) / RATE;
    let (cs, sn) = (w0.cos(), w0.sin());
    let a = 10f32.powf(gain_db / 40.0);
    let q = q.max(0.05);
    match kind {
        Kind::HighPass => {
            let alpha = sn / (2.0 * q);
            ([(1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0], [1.0 + alpha, -2.0 * cs, 1.0 - alpha])
        }
        Kind::LowPass => {
            let alpha = sn / (2.0 * q);
            ([(1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0], [1.0 + alpha, -2.0 * cs, 1.0 - alpha])
        }
        Kind::Notch => {
            let alpha = sn / (2.0 * q);
            ([1.0, -2.0 * cs, 1.0], [1.0 + alpha, -2.0 * cs, 1.0 - alpha])
        }
        Kind::Peaking => {
            let alpha = sn / (2.0 * q);
            ([1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a], [1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a])
        }
        Kind::LowShelf => {
            let sq = 2.0 * a.sqrt() * sn / 2.0 * std::f32::consts::SQRT_2;
            (
                [a * ((a + 1.0) - (a - 1.0) * cs + sq), 2.0 * a * ((a - 1.0) - (a + 1.0) * cs), a * ((a + 1.0) - (a - 1.0) * cs - sq)],
                [(a + 1.0) + (a - 1.0) * cs + sq, -2.0 * ((a - 1.0) + (a + 1.0) * cs), (a + 1.0) + (a - 1.0) * cs - sq],
            )
        }
        Kind::HighShelf => {
            let sq = 2.0 * a.sqrt() * sn / 2.0 * std::f32::consts::SQRT_2;
            (
                [a * ((a + 1.0) + (a - 1.0) * cs + sq), -2.0 * a * ((a - 1.0) + (a + 1.0) * cs), a * ((a + 1.0) + (a - 1.0) * cs - sq)],
                [(a + 1.0) - (a - 1.0) * cs + sq, 2.0 * ((a - 1.0) - (a + 1.0) * cs), (a + 1.0) - (a - 1.0) * cs - sq],
            )
        }
    }
}
