use crate::Kind;
use serde::{Deserialize, Serialize};

/// What the six advanced EQ bands were before their shape could be changed. Presets without
/// shapes get these, so they sound the same.
pub const DEFAULT_SHAPES: [Kind; 6] = [Kind::HighPass, Kind::LowShelf, Kind::Peaking, Kind::Peaking, Kind::Peaking, Kind::HighShelf];
// Butterworth, the flattest cut without a bump
const FLAT_Q: f32 = 0.707;

/// A VST3 plugin in the chain, after the built-in effects. AudioFX hosts it, this only holds
/// what is needed to bring it back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginSlot {
    /// Tells the slots of one chain apart, so a plugin keeps running while others are added
    /// or removed around it.
    pub id: u32,
    pub path: String,
    pub class_id: String,
    pub name: String,
    pub on: bool,
    /// The plugin's own saved state, base64.
    pub state: String,
}

/// Everything a preset stores. Field names and defaults match the Linux plugin, apart from the
/// EQ shapes, the plugins and the voice, radio, echo and reverb effects, which only AudioFX has.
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
    pub eq_hp_g: f32,
    pub eq_hp_q: f32,
    pub eq_ls_f: f32,
    pub eq_ls_g: f32,
    pub eq_ls_q: f32,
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
    pub eq_hs_q: f32,
    /// The shape of each advanced band. Only AudioFX has these, the Linux plugin's bands are fixed.
    pub eq_shapes: [Kind; 6],
    pub deess_on: bool,
    pub deess_threshold: f32,
    pub deess_freq: f32,
    pub comp_on: bool,
    pub comp_threshold: f32,
    pub comp_ratio: f32,
    pub comp_makeup: f32,
    pub limit_on: bool,
    pub limit_ceiling: f32,
    pub voice_on: bool,
    /// Semitones.
    pub voice_pitch: f32,
    /// Semitones.
    pub voice_formant: f32,
    /// Percent the pitch is pulled to the nearest note, 100 is the hard robotic snap.
    pub voice_tune: f32,
    pub voice_metal: f32,
    pub radio_on: bool,
    pub radio_low: f32,
    pub radio_high: f32,
    pub radio_drive: f32,
    pub echo_on: bool,
    /// ms
    pub echo_time: f32,
    pub echo_feedback: f32,
    pub echo_mix: f32,
    pub reverb_on: bool,
    pub reverb_size: f32,
    pub reverb_mix: f32,
    pub plugins: Vec<PluginSlot>,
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
            eq_hp_g: 0.0,
            eq_hp_q: FLAT_Q,
            eq_ls_f: 120.0,
            eq_ls_g: 0.0,
            eq_ls_q: FLAT_Q,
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
            eq_hs_q: FLAT_Q,
            eq_shapes: DEFAULT_SHAPES,
            deess_on: false,
            deess_threshold: -24.0,
            deess_freq: 6000.0,
            comp_on: true,
            comp_threshold: -20.0,
            comp_ratio: 3.0,
            comp_makeup: 0.0,
            limit_on: true,
            limit_ceiling: -1.0,
            voice_on: false,
            voice_pitch: 0.0,
            voice_formant: 0.0,
            voice_tune: 0.0,
            voice_metal: 0.0,
            radio_on: false,
            radio_low: 400.0,
            radio_high: 3200.0,
            radio_drive: 40.0,
            echo_on: false,
            echo_time: 280.0,
            echo_feedback: 35.0,
            echo_mix: 30.0,
            reverb_on: false,
            reverb_size: 50.0,
            reverb_mix: 25.0,
            plugins: Vec::new(),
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
            self.advanced_bands()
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

    /// The six advanced bands, also while the simple EQ is showing.
    fn advanced_bands(&self) -> [(Kind, f32, f32, f32); 6] {
        let s = self.eq_shapes;
        [
            (s[0], self.eq_hp_f, self.eq_hp_g, self.eq_hp_q),
            (s[1], self.eq_ls_f, self.eq_ls_g, self.eq_ls_q),
            (s[2], self.eq_p1_f, self.eq_p1_g, self.eq_p1_q),
            (s[3], self.eq_p2_f, self.eq_p2_g, self.eq_p2_q),
            (s[4], self.eq_p3_f, self.eq_p3_g, self.eq_p3_q),
            (s[5], self.eq_hs_f, self.eq_hs_g, self.eq_hs_q),
        ]
    }

    /// Writes back one advanced band's frequency, gain and Q.
    pub fn set_band(&mut self, band: usize, freq: f32, gain: f32, q: f32) {
        let fields = match band {
            0 => (&mut self.eq_hp_f, &mut self.eq_hp_g, &mut self.eq_hp_q),
            1 => (&mut self.eq_ls_f, &mut self.eq_ls_g, &mut self.eq_ls_q),
            2 => (&mut self.eq_p1_f, &mut self.eq_p1_g, &mut self.eq_p1_q),
            3 => (&mut self.eq_p2_f, &mut self.eq_p2_g, &mut self.eq_p2_q),
            4 => (&mut self.eq_p3_f, &mut self.eq_p3_g, &mut self.eq_p3_q),
            _ => (&mut self.eq_hs_f, &mut self.eq_hs_g, &mut self.eq_hs_q),
        };
        (*fields.0, *fields.1, *fields.2) = (freq, gain, q);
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

    /// A preset saved without plugins leaves the plugins that are in the chain now.
    fn keep_plugins_of(&mut self, current: &Params) {
        if self.plugins.is_empty() {
            self.plugins = current.plugins.clone();
        }
    }

    pub fn apply_preset(&mut self, preset: &Params) {
        let mut next = preset.clone();
        next.keep_mic_of(self);
        next.keep_plugins_of(self);
        *self = next;
    }

    /// The same sound apart from the mic settings.
    pub fn same_tone(&self, other: &Params) -> bool {
        let mut other = other.clone();
        other.keep_mic_of(self);
        other.keep_plugins_of(self);
        other == *self
    }

    /// What a saved preset stores: the mic settings are left at their defaults.
    pub fn tone(&self) -> Params {
        let mut tone = self.clone();
        tone.keep_mic_of(&Params::default());
        tone
    }

    /// Takes over the EQ and nothing else, for EQ files.
    pub fn apply_eq(&mut self, other: &Params) {
        self.eq_on = other.eq_on;
        self.eq_mode = other.eq_mode.clone();
        self.eq_shapes = other.eq_shapes;
        self.eq_lowcut = other.eq_lowcut;
        self.eq_body = other.eq_body;
        self.eq_mud = other.eq_mud;
        self.eq_presence = other.eq_presence;
        self.eq_air = other.eq_air;
        for (band, (_, freq, gain, q)) in other.advanced_bands().into_iter().enumerate() {
            self.set_band(band, freq, gain, q);
        }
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
