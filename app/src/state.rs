use micfx_dsp::Params;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// the recorder and the window both ask for the takes folder, this is the one Settings::load
// and set_takes_folder keep it in
static TAKES_FOLDER: Mutex<String> = Mutex::new(String::new());

/// Everything that is saved between runs. The effect settings sit flat in the same file,
/// under the same names the Linux plugin uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// The mic the window is editing, by name, empty for the system default.
    pub input: String,
    /// Every mic added to the window, in the order they were added.
    pub mics: Vec<String>,
    /// The mics that are mixed into the voice, any number of them at once.
    pub live_mics: Vec<String>,
    /// How loud each mic goes into the mix, in dB. Missing means 0.
    pub mic_volumes: BTreeMap<String, f32>,
    /// Preset and effect settings each mic had when it was last switched away from.
    pub mic_profiles: BTreeMap<String, MicProfile>,
    /// Speakers by name. The first one is made the Windows default, the others play the same.
    pub outputs: Vec<String>,
    pub monitor: bool,
    pub monitor_volume: f32,
    /// The share key shares the app under the cursor onto the mic.
    pub share_button: bool,
    pub share_key: ShareKey,
    /// Apps that play on the music channel instead of the speakers, by program name.
    pub music_apps: Vec<String>,
    /// The output the music channel plays into, empty when there is no music channel.
    pub music_device: String,
    pub autostart: bool,
    /// The first-start setup was finished or skipped.
    pub setup_done: bool,
    /// Where takes are saved, empty for the folder next to the settings.
    pub takes_folder: String,
    pub preset: String,
    #[serde(flatten)]
    pub params: Params,
}

/// A Windows virtual-key code with MOD_* flags. The mouse buttons have key codes too.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShareKey {
    pub code: u32,
    pub modifiers: u32,
}

// VK_XBUTTON1, the mouse back button
const MOUSE_BACK: u32 = 5;

impl Default for ShareKey {
    fn default() -> Self {
        ShareKey { code: MOUSE_BACK, modifiers: 0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicProfile {
    pub preset: String,
    #[serde(flatten)]
    pub params: Params,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            input: String::new(),
            mics: Vec::new(),
            live_mics: Vec::new(),
            mic_volumes: BTreeMap::new(),
            mic_profiles: BTreeMap::new(),
            outputs: Vec::new(),
            monitor: false,
            monitor_volume: 0.0,
            share_button: true,
            share_key: ShareKey::default(),
            music_apps: Vec::new(),
            music_device: String::new(),
            autostart: false,
            setup_done: false,
            takes_folder: String::new(),
            preset: "Flat".into(),
            params: Params::default(),
        }
    }
}

impl Settings {
    /// Makes `name` the active mic. The one being left keeps its preset and effects, and the
    /// new one gets back what it had. A mic seen for the first time starts from the current sound.
    pub fn switch_mic(&mut self, name: &str) {
        if name == self.input {
            return;
        }
        self.remember_mic();
        self.input = name.to_string();
        self.add_mic(name);
        if let Some(profile) = self.mic_profiles.get(name) {
            self.preset = profile.preset.clone();
            self.params = profile.params.clone();
        }
    }

    pub fn remember_mic(&mut self) {
        let profile = MicProfile { preset: self.preset.clone(), params: self.params.clone() };
        self.mic_profiles.insert(self.input.clone(), profile);
    }

    pub fn add_mic(&mut self, name: &str) {
        if !self.mics.iter().any(|m| m == name) {
            self.mics.push(name.to_string());
        }
    }

    pub fn remove_mic(&mut self, name: &str) {
        self.mics.retain(|m| m != name);
        self.live_mics.retain(|m| m != name);
        self.mic_volumes.remove(name);
        self.mic_profiles.remove(name);
    }

    pub fn is_live(&self, name: &str) -> bool {
        self.live_mics.iter().any(|m| m == name)
    }

    pub fn set_live(&mut self, name: &str, live: bool) {
        self.live_mics.retain(|m| m != name);
        if live {
            self.live_mics.push(name.to_string());
        }
    }

    pub fn mic_volume(&self, name: &str) -> f32 {
        self.mic_volumes.get(name).copied().unwrap_or(0.0)
    }

    /// The effect settings a mic runs with. The one being edited has them in `params`.
    pub fn mic_params(&self, name: &str) -> &Params {
        if name == self.input { &self.params } else { self.mic_profiles.get(name).map_or(&self.params, |p| &p.params) }
    }

    pub fn mic_params_mut(&mut self, name: &str) -> Option<&mut Params> {
        if name == self.input { Some(&mut self.params) } else { self.mic_profiles.get_mut(name).map(|p| &mut p.params) }
    }

    /// The preset name shown on a mic's button.
    pub fn mic_preset(&self, name: &str) -> String {
        let preset = if name == self.input { &self.preset } else { self.mic_profiles.get(name).map_or(&self.preset, |p| &p.preset) };
        if preset.is_empty() { "Custom".into() } else { preset.clone() }
    }

    pub fn main_output(&self) -> &str {
        self.outputs.first().map_or("", |s| s.as_str())
    }
}

pub fn dir() -> PathBuf {
    base_dir().join("AudioFX")
}

fn base_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Settings, presets and takes from the old Mic FX move over the first time AudioFX runs.
pub fn adopt_old_settings() {
    let old = base_dir().join("MicFX");
    if dir().exists() || !old.exists() {
        return;
    }
    let _ = copy_dir(&old, &dir());
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

pub fn default_takes_dir() -> PathBuf {
    dir().join("takes")
}

pub fn takes_dir() -> PathBuf {
    let folder = TAKES_FOLDER.lock().unwrap();
    if folder.is_empty() { default_takes_dir() } else { PathBuf::from(&*folder) }
}

/// Moves the takes into `folder` and saves new ones there from now on. An empty folder means
/// the default one.
pub fn set_takes_folder(folder: &str, files: &[String]) -> Result<(), String> {
    let from = takes_dir();
    let to = if folder.is_empty() { default_takes_dir() } else { PathBuf::from(folder) };
    if to == from {
        return Ok(());
    }
    std::fs::create_dir_all(&to).map_err(|e| format!("Can't use {}: {e}", to.display()))?;
    for file in files {
        move_file(&from.join(file), &to.join(file)).map_err(|e| format!("Couldn't move {file}: {e}"))?;
    }
    *TAKES_FOLDER.lock().unwrap() = folder.to_string();
    Ok(())
}

fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.exists() {
        return Ok(());
    }
    // renaming fails across drives, copying works everywhere
    if std::fs::rename(from, to).is_err() {
        std::fs::copy(from, to)?;
        std::fs::remove_file(from)?;
    }
    Ok(())
}

fn read<T: serde::de::DeserializeOwned + Default>(name: &str) -> T {
    // Notepad and PowerShell like to start the file with a byte order mark
    std::fs::read_to_string(dir().join(name)).ok().and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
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
        let raw: serde_json::Value = read("state.json");
        let mut s: Settings = serde_json::from_value(raw.clone()).unwrap_or_default();
        // settings from before mic buttons existed
        if s.mics.is_empty() && !s.input.is_empty() {
            let input = s.input.clone();
            s.add_mic(&input);
        }
        // from before several mics could be live, the one that was in use stays live
        if raw.get("live_mics").is_none() {
            let input = s.input.clone();
            s.add_mic(&input);
            s.set_live(&input, true);
        }
        // someone who already had settings got AudioFX going without the setup
        if raw.get("setup_done").is_none() && raw.is_object() {
            s.setup_done = true;
        }
        *TAKES_FOLDER.lock().unwrap() = s.takes_folder.clone();
        s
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_move_with_their_folder() {
        let root = std::env::temp_dir().join(format!("audiofx-takes-{}", std::process::id()));
        let (first, second) = (root.join("first"), root.join("second"));
        set_takes_folder(&first.display().to_string(), &[]).unwrap();
        std::fs::write(first.join("take-1.wav"), b"x").unwrap();
        set_takes_folder(&second.display().to_string(), &["take-1.wav".into(), "gone.wav".into()]).unwrap();
        assert_eq!(takes_dir(), second);
        assert!(second.join("take-1.wav").exists() && !first.join("take-1.wav").exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
