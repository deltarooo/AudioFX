//! Problem reports. What the user wrote, the settings and the end of the log go to the report
//! Worker, which sends them to the developer as a Discord DM. Their home folder is taken out of
//! paths first, it usually holds their name.
use serde::Serialize;

const URL: &str = "https://audiofx-reports.deltawatch.workers.dev/report";
const LOG_LINES: usize = 300;
pub const MAX_TITLE: usize = 100;
pub const MAX_TEXT: usize = 4000;

#[derive(Serialize)]
struct Report {
    title: String,
    text: String,
    version: String,
    system: String,
    settings: String,
    log: String,
}

/// Everything that would be sent, besides what the user wrote, so they can look first.
#[derive(Clone)]
pub struct Attached {
    pub system: String,
    pub settings: String,
    pub log: String,
}

pub fn attached(settings: &crate::state::Settings) -> Attached {
    Attached {
        system: system_name(),
        settings: scrub(&serde_json::to_string_pretty(settings).unwrap_or_default()),
        log: scrub(&crate::log::tail(LOG_LINES)),
    }
}

pub fn send(title: &str, text: &str, attached: &Attached) -> Result<(), String> {
    let report = Report {
        title: title.chars().take(MAX_TITLE).collect(),
        text: text.chars().take(MAX_TEXT).collect(),
        version: crate::update::current_version().to_string(),
        system: attached.system.clone(),
        settings: attached.settings.clone(),
        log: attached.log.clone(),
    };
    // a file rather than an argument, a long log would go past the command line limit
    let body = std::env::temp_dir().join("audiofx-report.json");
    std::fs::write(&body, serde_json::to_vec(&report).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let sent = crate::setup::post_json(URL, &body).map_err(|_| "Couldn't send it. Check the internet connection and try again.".to_string());
    let _ = std::fs::remove_file(&body);
    sent
}

fn home() -> Option<String> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var(name).ok().filter(|h| h.len() > 3)
}

/// Swaps the home folder for a placeholder, with either kind of slash.
fn scrub(text: &str) -> String {
    let Some(home) = home() else { return text.to_string() };
    let placeholder = if cfg!(windows) { "%USERPROFILE%" } else { "~" };
    let escaped = home.replace('\\', "\\\\");
    text.replace(&escaped, placeholder).replace(&home, placeholder).replace(&home.replace('\\', "/"), placeholder)
}

/// "Windows 11 24H2 (build 26100)".
#[cfg(windows)]
pub fn system_name() -> String {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    // ProductName still says Windows 10 on 11, the build number tells them apart
    const FIRST_WINDOWS_11_BUILD: u32 = 22000;
    let Ok(key) = winreg::RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion") else {
        return "Windows".into();
    };
    let build: String = key.get_value("CurrentBuild").unwrap_or_default();
    let release: String = key.get_value("DisplayVersion").unwrap_or_default();
    let major = if build.parse::<u32>().unwrap_or(0) >= FIRST_WINDOWS_11_BUILD { "11" } else { "10" };
    format!("Windows {major} {release} (build {build})")
}

#[cfg(not(windows))]
pub fn system_name() -> String {
    let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = os.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|n| n.trim_matches('"').to_string()).unwrap_or_else(|| "Linux".into());
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    format!("{name}, {desktop} on {session}")
}
