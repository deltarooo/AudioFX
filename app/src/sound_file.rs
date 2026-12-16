//! Sounds and EQs as files, to hand a tuned voice to someone else. A sound is everything a
//! preset stores, an EQ file only the EQ. Both are JSON with a .audiofx name.
use micfx_dsp::Params;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const EXTENSION: &str = "audiofx";

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Sound,
    Eq,
}

#[derive(Serialize, Deserialize)]
struct File {
    kind: Kind,
    name: String,
    // EQ files only carry the eq_ fields, Params fills in the rest when it is read
    params: serde_json::Value,
}

pub struct Opened {
    pub kind: Kind,
    pub name: String,
    pub params: Params,
}

pub fn save(path: &Path, kind: Kind, name: &str, params: &Params) -> Result<(), String> {
    let mut value = serde_json::to_value(params).map_err(|e| e.to_string())?;
    if kind == Kind::Eq {
        if let serde_json::Value::Object(fields) = &mut value {
            fields.retain(|key, _| key.starts_with("eq_"));
        }
    }
    let text = serde_json::to_string_pretty(&File { kind, name: name.to_string(), params: value }).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("Couldn't save {}: {e}", path.display()))
}

pub fn open(path: &Path) -> Result<Opened, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    let file: File = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| format!("{} isn't an AudioFX sound or EQ", file_name(path)))?;
    let mut params: Params = serde_json::from_value(file.params).map_err(|_| format!("{} is damaged", file_name(path)))?;
    // plugins sit in different places on another PC, the ones missing here are left out
    params.plugins.retain(|slot| Path::new(&slot.path).exists());
    let name = if file.name.trim().is_empty() { file_stem(path) } else { file.name };
    Ok(Opened { kind: file.kind, name, params })
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_files_carry_only_the_eq() {
        let path = std::env::temp_dir().join("audiofx-eq-test.audiofx");
        let mine = Params { eq_mode: "advanced".into(), eq_p2_g: 4.5, comp_ratio: 9.0, voice_on: true, ..Params::default() };
        save(&path, Kind::Eq, "Mine", &mine).unwrap();
        let opened = open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(opened.kind, Kind::Eq);
        let mut theirs = Params::default();
        theirs.apply_eq(&opened.params);
        assert_eq!(theirs.eq_p2_g, 4.5);
        assert!(theirs.advanced());
        assert_eq!(theirs.comp_ratio, Params::default().comp_ratio);
        assert!(!theirs.voice_on);
    }

    #[test]
    fn sounds_come_back_whole() {
        let path = std::env::temp_dir().join("audiofx-sound-test.audiofx");
        let sound = Params { voice_on: true, voice_pitch: -4.0, reverb_on: true, eq_body: 2.0, ..Params::default() };
        save(&path, Kind::Sound, "Deep room", &sound).unwrap();
        let opened = open(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(opened.kind, Kind::Sound);
        assert_eq!(opened.name, "Deep room");
        assert_eq!(opened.params, sound);
    }
}
