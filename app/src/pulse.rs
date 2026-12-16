//! Devices on Linux, through pactl. PipeWire answers it the same way PulseAudio does. AudioFX
//! makes its own virtual mic here: a null sink the voice is played into, and a source on top of
//! its monitor that Discord and OBS list as a microphone. It stays when AudioFX quits, so apps
//! hear silence instead of falling back to the raw mic.
use std::process::Command;

/// What the voice is played into, hidden from the speaker list.
pub const SINK: &str = "audiofx_voice";
/// The microphone other apps pick.
pub const MIC: &str = "audiofx_mic";
pub const MIC_DESCRIPTION: &str = "AudioFX Microphone";
const SINK_DESCRIPTION: &str = "AudioFX Voice";

/// A sound device: pactl's name for it and the one people see.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub name: String,
    pub description: String,
}

fn pactl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("pactl").args(args).output().map_err(|e| format!("pactl didn't run: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn list(kind: &str) -> Vec<(Device, bool)> {
    let Ok(text) = pactl(&["-f", "json", "list", kind]) else { return Vec::new() };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let description = item.get("description").and_then(|d| d.as_str()).unwrap_or(&name).to_string();
            // a source that only listens to an output is not a mic. pactl names the output it
            // listens to under monitor_source, the class says so too
            let class = item.pointer("/properties/device.class").and_then(|c| c.as_str());
            let listens_to = item.get("monitor_source").and_then(|m| m.as_str()).unwrap_or("");
            let monitor = class == Some("monitor") || !(listens_to.is_empty() || listens_to == "n/a");
            Some((Device { name, description }, monitor))
        })
        .collect()
}

/// Real microphones, without output monitors and without AudioFX's own.
pub fn mics() -> Vec<Device> {
    list("sources").into_iter().filter(|(d, monitor)| !monitor && d.name != MIC).map(|(d, _)| d).collect()
}

/// Speakers and headphones, without the sink the voice goes into.
pub fn speakers() -> Vec<Device> {
    list("sinks").into_iter().map(|(d, _)| d).filter(|d| d.name != SINK).collect()
}

/// pactl's name for a device the settings know by its description.
pub fn name_of(devices: &[Device], description: &str) -> Option<String> {
    devices.iter().find(|d| d.description == description).map(|d| d.name.clone())
}

/// Loads a module with a description people see. The value is parsed twice, once as a module
/// argument and once as a property list, so the space needs both quotes. If the server reads
/// quotes differently the description goes without its space.
fn load_described(module: &str, args: &[String], key: &str, description: &str) -> Result<(), String> {
    let with = |properties: String| {
        let mut all: Vec<&str> = vec!["load-module", module];
        all.extend(args.iter().map(|a| a.as_str()));
        all.push(&properties);
        pactl(&all).map(|_| ())
    };
    with(format!("{key}='device.description=\"{description}\"'")).or_else(|_| with(format!("{key}=device.description={}", description.replace(' ', "-"))))
}

fn default_sink() -> String {
    pactl(&["get-default-sink"]).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Makes the virtual mic unless an earlier run already did. It is gone after a reboot.
pub fn ensure_mic() -> Result<(), String> {
    if !list("sinks").iter().any(|(d, _)| d.name == SINK) {
        let before = default_sink();
        load_described("module-null-sink", &[format!("sink_name={SINK}")], "sink_properties", SINK_DESCRIPTION)?;
        // PipeWire may make the new sink the default, and then nobody hears anything
        if default_sink() == SINK && !before.is_empty() {
            let _ = pactl(&["set-default-sink", &before]);
        }
    }
    if !list("sources").iter().any(|(d, _)| d.name == MIC) {
        load_described("module-remap-source", &[format!("master={SINK}.monitor"), format!("source_name={MIC}")], "source_properties", MIC_DESCRIPTION)?;
    }
    Ok(())
}

/// Takes the virtual mic away, for uninstalling.
pub fn remove_mic() {
    // the json list of modules leaves out their index, the short one starts every line with it
    let Ok(text) = pactl(&["list", "short", "modules"]) else { return };
    let ours = |line: &&str| line.contains(&format!("sink_name={SINK}")) || line.contains(&format!("source_name={MIC}"));
    // the mic sits on top of the sink, so it goes first
    for line in text.lines().filter(ours).collect::<Vec<_>>().into_iter().rev() {
        if let Some(id) = line.split('\t').next() {
            let _ = pactl(&["unload-module", id]);
        }
    }
}

/// The description of the default speaker.
pub fn default_speaker() -> Option<String> {
    let name = default_sink();
    speakers().into_iter().find(|d| d.name == name).map(|d| d.description)
}

pub fn set_default_speaker(description: &str) {
    if let Some(name) = name_of(&speakers(), description) {
        let _ = pactl(&["set-default-sink", &name]);
    }
}
