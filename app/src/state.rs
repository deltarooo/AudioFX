use micfx_dsp::Params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Everything that is saved between runs. The effect settings sit flat in the same file,
/// under the same names the Linux plugin uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Microphone by name, empty for the system default.
    pub input: String,
    pub monitor: bool,
    pub monitor_volume: f32,
    /// Where "hear myself" plays, empty for the system default output.
    pub monitor_output: String,
    pub autostart: bool,
    pub preset: String,
    #[serde(flatten)]
    pub params: Params,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { enabled: true, input: String::new(), monitor: false, monitor_volume: 0.0, monitor_output: String::new(), autostart: false, preset: "Flat".into(), params: Params::default() }
    }
}

pub fn dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MicFX")
}

pub fn takes_dir() -> PathBuf {
    dir().join("takes")
}

fn read<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    std::fs::read_to_string(dir().join(name)).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn write<T: Serialize>(name: &str, value: &T) {
    let _ = std::fs::create_dir_all(dir());
    let tmp = dir().join(format!("{name}.tmp"));
    if let Ok(text) = serde_json::to_string_pretty(value) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, dir().join(name));
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        read("state.json")
    }

    pub fn save(&self) {
        write("state.json", self);
    }
}

/// Presets the user saved, by name.
pub type Presets = BTreeMap<String, Params>;

pub fn load_presets() -> Presets {
    read("presets.json")
}

pub fn save_presets(presets: &Presets) {
    write("presets.json", presets);
}

/// One test recording.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Take {
    pub file: String,
    pub time: u64,
    pub preset: String,
    pub seconds: f32,
    pub peak: f32,
    pub clipped: usize,
}

pub fn load_takes() -> Vec<Take> {
    read("takes.json")
}

pub fn save_takes(takes: &Vec<Take>) {
    write("takes.json", takes);
}
