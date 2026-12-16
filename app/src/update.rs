//! Updates come from the GitHub repo's latest release. Its setup file for this system is
//! downloaded into the temp folder and started with --update, which swaps the program and
//! starts it again.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const REPO: &str = "deltarooo/AudioFX";
#[cfg(windows)]
const ASSET: &str = "AudioFX-Setup.exe";
#[cfg(not(windows))]
const ASSET: &str = "AudioFX-Setup-linux";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    url: String,
    size: u64,
    sha256: Option<String>,
}

#[derive(Clone, PartialEq)]
pub enum UpdateState {
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release),
    Ready(Release),
    Failed(String),
}

pub struct Updater {
    state: Arc<Mutex<UpdateState>>,
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn download_path() -> PathBuf {
    std::env::temp_dir().join("AudioFX-update").join(ASSET)
}

/// "v1.2.3" or "1.2" as numbers, so 1.10 comes after 1.9.
fn version_parts(text: &str) -> Vec<u32> {
    text.trim().trim_start_matches(['v', 'V']).split('.').map(|part| part.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0)).collect()
}

fn newer(candidate: &str, current: &str) -> bool {
    let (mut a, mut b) = (version_parts(candidate), version_parts(current));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

fn latest_release() -> Result<Option<Release>, String> {
    let text = crate::setup::fetch_text(&format!("https://api.github.com/repos/{REPO}/releases/latest")).map_err(|_| "Couldn't reach GitHub.".to_string())?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let version = json["tag_name"].as_str().unwrap_or_default().trim_start_matches(['v', 'V']).to_string();
    if version.is_empty() || !newer(&version, current_version()) {
        return Ok(None);
    }
    let asset = json["assets"].as_array().and_then(|assets| assets.iter().find(|a| a["name"].as_str() == Some(ASSET))).ok_or("The newest release has no setup file yet.")?;
    Ok(Some(Release {
        version,
        notes: json["body"].as_str().unwrap_or_default().trim().to_string(),
        page: json["html_url"].as_str().unwrap_or_default().to_string(),
        url: asset["browser_download_url"].as_str().unwrap_or_default().to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
    }))
}

#[cfg(windows)]
fn sha256_of(path: &std::path::Path) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("certutil").args(["-hashfile", &path.display().to_string(), "SHA256"]).creation_flags(NO_WINDOW).output().ok()?;
    // the hash is the second line, older Windows puts spaces between the bytes
    String::from_utf8_lossy(&out.stdout).lines().nth(1).map(|line| line.replace(' ', "").to_lowercase())
}

#[cfg(not(windows))]
fn sha256_of(path: &std::path::Path) -> Option<String> {
    let out = std::process::Command::new("sha256sum").arg(path).output().ok()?;
    String::from_utf8_lossy(&out.stdout).split_whitespace().next().map(str::to_lowercase)
}

fn fetch(release: &Release) -> Result<(), String> {
    let path = download_path();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    crate::setup::download(&release.url, &path).map_err(|_| "The download didn't finish.".to_string())?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let hash_ok = release.sha256.as_ref().is_none_or(|want| sha256_of(&path).as_ref() == Some(want));
    if size != release.size || !hash_ok {
        let _ = std::fs::remove_file(&path);
        return Err("The download came out damaged, try again.".into());
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Asks GitHub and stores the answer. Gives the release when there is one to update to.
fn look(state: &Mutex<UpdateState>) -> Option<Release> {
    {
        let mut current = state.lock().unwrap();
        if matches!(*current, UpdateState::Checking | UpdateState::Downloading(_) | UpdateState::Ready(_)) {
            return None;
        }
        *current = UpdateState::Checking;
    }
    let (next, found) = match latest_release() {
        Ok(Some(release)) => (UpdateState::Available(release.clone()), Some(release)),
        Ok(None) => (UpdateState::UpToDate, None),
        Err(error) => (UpdateState::Failed(error), None),
    };
    *state.lock().unwrap() = next;
    found
}

impl Updater {
    /// Starts looking right away and again every few hours. Runs on its own thread so it also
    /// happens while the window sits in the tray, which is when the Windows notification shows.
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(UpdateState::UpToDate));
        let watched = state.clone();
        std::thread::spawn(move || {
            let mut told = String::new();
            loop {
                if let Some(release) = look(&watched) {
                    if release.version != told && !crate::system::window_shown() {
                        crate::system::notify(&format!("AudioFX {} is out", release.version), "Click to see what's new and update.");
                        told = release.version;
                    }
                }
                std::thread::sleep(CHECK_EVERY);
            }
        });
        Updater { state }
    }

    pub fn state(&self) -> UpdateState {
        self.state.lock().unwrap().clone()
    }

    pub fn check(&self) {
        let state = self.state.clone();
        std::thread::spawn(move || {
            look(&state);
        });
    }

    pub fn download(&self) {
        let UpdateState::Available(release) = self.state() else { return };
        let state = self.state.clone();
        *state.lock().unwrap() = UpdateState::Downloading(release.clone());
        std::thread::spawn(move || {
            *state.lock().unwrap() = match fetch(&release) {
                Ok(()) => UpdateState::Ready(release),
                Err(error) => UpdateState::Failed(error),
            };
        });
    }

    /// How far the download is, 0 to 1.
    pub fn progress(&self) -> f32 {
        let UpdateState::Downloading(release) = self.state() else { return 0.0 };
        let got = std::fs::metadata(download_path()).map(|m| m.len()).unwrap_or(0);
        if release.size == 0 { 0.0 } else { (got as f32 / release.size as f32).min(1.0) }
    }

    /// Hands over to the downloaded setup, which closes this copy and starts the new one.
    pub fn install_and_restart(&self) {
        if !matches!(self.state(), UpdateState::Ready(_)) {
            return;
        }
        if std::process::Command::new(download_path()).arg("--update").spawn().is_ok() {
            std::process::exit(0);
        }
        *self.state.lock().unwrap() = UpdateState::Failed("Couldn't start the update.".into());
    }
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("v0.10.0", "0.9.3"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("v0.1.9", "0.2"));
    }
}
