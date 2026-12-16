use crate::Kind;
use serde::{Deserialize, Serialize};

/// Everything a preset stores. Field names and defaults match the Linux plugin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Params {
    pub gain: f32,
    pub gate_on: bool,
    pub gate_threshold: f32,
    // ms the gate stays open after the voice drops under the close level
    pub gate_hold: f32,
    pub denoise_on: bool,
    pub denoise_strength: f32,
    pub eq_on: bool,
    pub eq_mode: String,
    pub eq_lowcut: f32,
    pub eq_body: f32,
    pub eq_mud: f32,
    pub eq_presence: f32,
    pub eq_air: f32,
    pub eq_hp_f: f32,
    pub eq_ls_f: f32,
    pub eq_ls_g: f32,
    pub eq_p1_f: f32,
    pub eq_p1_g: f32,
    pub eq_p1_q: f32,
    pub eq_p2_f: f32,
    pub eq_p2_g: f32,
    pub eq_p2_q: f32,
    pub eq_p3_f: f32,
    pub eq_p3_g: f32,
    pub eq_p3_q: f32,
    pub eq_hs_f: f32,
    pub eq_hs_g: f32,
    pub deess_on: bool,
    pub deess_threshold: f32,
    pub deess_freq: f32,
    pub comp_on: bool,
    pub comp_threshold: f32,
    pub comp_ratio: f32,
    pub comp_makeup: f32,
    pub limit_on: bool,
    pub limit_ceiling: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            gain: 0.0,
            gate_on: true,
            gate_threshold: -50.0,
            gate_hold: 120.0,
            denoise_on: false,
            denoise_strength: 50.0,
            eq_on: true,
            eq_mode: "simple".into(),
            eq_lowcut: 80.0,
            eq_body: 0.0,
            eq_mud: 0.0,
            eq_presence: 0.0,
            eq_air: 0.0,
            eq_hp_f: 80.0,
            eq_ls_f: 120.0,
            eq_ls_g: 0.0,
            eq_p1_f: 320.0,
            eq_p1_g: 0.0,
            eq_p1_q: 1.0,
            eq_p2_f: 1200.0,
            eq_p2_g: 0.0,
            eq_p2_q: 1.0,
            eq_p3_f: 4200.0,
            eq_p3_g: 0.0,
            eq_p3_q: 0.9,
            eq_hs_f: 9000.0,
            eq_hs_g: 0.0,
            deess_on: false,
            deess_threshold: -24.0,
            deess_freq: 6000.0,
            comp_on: true,
            comp_threshold: -20.0,
            comp_ratio: 3.0,
            comp_makeup: 0.0,
            limit_on: true,
            limit_ceiling: -1.0,
        }
    }
}

impl Params {
    pub fn advanced(&self) -> bool {
        self.eq_mode == "advanced"
    }

    /// The six EQ bands as (kind, freq, gain dB, q), whichever mode is active.
    pub fn bands(&self) -> [(Kind, f32, f32, f32); 6] {
        if self.advanced() {
            [
                (Kind::HighPass, self.eq_hp_f, 0.0, 0.707),
                (Kind::LowShelf, self.eq_ls_f, self.eq_ls_g, 0.707),
                (Kind::Peaking, self.eq_p1_f, self.eq_p1_g, self.eq_p1_q),
                (Kind::Peaking, self.eq_p2_f, self.eq_p2_g, self.eq_p2_q),
                (Kind::Peaking, self.eq_p3_f, self.eq_p3_g, self.eq_p3_q),
                (Kind::HighShelf, self.eq_hs_f, self.eq_hs_g, 0.707),
            ]
        } else {
            [
                (Kind::HighPass, self.eq_lowcut, 0.0, 0.707),
                (Kind::LowShelf, 200.0, self.eq_body, 0.707),
                (Kind::Peaking, 320.0, self.eq_mud, 1.0),
                (Kind::Peaking, 1200.0, 0.0, 1.0),
                (Kind::Peaking, 4200.0, self.eq_presence, 0.9),
                (Kind::HighShelf, 9000.0, self.eq_air, 0.707),
            ]
        }
    }

    /// The four built-in presets. They only shape EQ and compressor, like on Linux.
    pub fn factory() -> Vec<(&'static str, Params)> {
        let make = |lowcut, body, mud, presence, air, threshold, ratio, makeup| Params {
            eq_lowcut: lowcut,
            eq_body: body,
            eq_mud: mud,
            eq_presence: presence,
            eq_air: air,
            comp_threshold: threshold,
            comp_ratio: ratio,
            comp_makeup: makeup,
            ..Params::default()
        };
        vec![
            ("Flat", make(80.0, 0.0, 0.0, 0.0, 0.0, -20.0, 3.0, 0.0)),
            ("Broadcast", make(90.0, 3.0, -3.0, 3.0, 2.0, -24.0, 4.0, 5.0)),
            ("Calls", make(120.0, -2.0, -4.0, 5.0, 1.0, -26.0, 5.0, 6.0)),
            ("Stream", make(85.0, 2.0, -2.0, 4.0, 3.0, -28.0, 6.0, 7.0)),
        ]
    }

    /// Gain and gate depend on the mic, not the tone, so presets leave them alone (the Linux
    /// plugin's MIC_KEYS).
    fn keep_mic_of(&mut self, mic: &Params) {
        self.gain = mic.gain;
        self.gate_on = mic.gate_on;
        self.gate_threshold = mic.gate_threshold;
        self.gate_hold = mic.gate_hold;
    }

    pub fn apply_preset(&mut self, preset: &Params) {
        let mut next = preset.clone();
        next.keep_mic_of(self);
        *self = next;
    }

    /// The same sound apart from the mic settings.
    pub fn same_tone(&self, other: &Params) -> bool {
        let mut other = other.clone();
        other.keep_mic_of(self);
        other == *self
    }

    /// What a saved preset stores: the mic settings are left at their defaults.
    pub fn tone(&self) -> Params {
        let mut tone = self.clone();
        tone.keep_mic_of(&Params::default());
        tone
    }

    /// Takes over only what a factory preset defines.
    pub fn apply_factory(&mut self, preset: &Params) {
        self.eq_mode = "simple".into();
        self.eq_lowcut = preset.eq_lowcut;
        self.eq_body = preset.eq_body;
        self.eq_mud = preset.eq_mud;
        self.eq_presence = preset.eq_presence;
        self.eq_air = preset.eq_air;
        self.comp_threshold = preset.comp_threshold;
        self.comp_ratio = preset.comp_ratio;
        self.comp_makeup = preset.comp_makeup;
    }
}
