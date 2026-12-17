//! Installing VB-Cable from inside AudioFX. Its license doesn't allow shipping the driver with
//! us, so the official package is fetched from vb-audio.com and its own setup is run, which
//! Windows asks the user to allow.
use std::sync::{Arc, Mutex};

#[derive(Clone, PartialEq)]
pub enum CableJob {
    Idle,
    Downloading,
    /// VB-Cable's setup is running, or waiting for the user to allow it.
    Installing,
    /// The setup finished but the cable doesn't show up yet, Windows needs a restart.
    #[cfg(windows)]
    NeedsRestart,
    Done,
    Failed(String),
}

#[derive(Clone)]
pub struct CableSetup(Arc<Mutex<CableJob>>);

impl CableSetup {
    pub fn new() -> Self {
        CableSetup(Arc::new(Mutex::new(CableJob::Idle)))
    }

    pub fn job(&self) -> CableJob {
        self.0.lock().unwrap().clone()
    }

    pub fn busy(&self) -> bool {
        matches!(self.job(), CableJob::Downloading | CableJob::Installing)
    }

    pub fn start(&self) {
        if self.busy() {
            return;
        }
        let job = self.0.clone();
        *job.lock().unwrap() = CableJob::Downloading;
        std::thread::spawn(move || {
            let set = |state: CableJob| *job.lock().unwrap() = state;
            set(match imp::install(|| set(CableJob::Installing)) {
                Ok(()) => imp::wait_for_cable(),
                Err(error) => CableJob::Failed(error),
            });
        });
    }
}

#[cfg(windows)]
mod imp {
    use super::CableJob;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    const PAGE: &str = "https://vb-audio.com/Cable/";
    const DOWNLOADS: &str = "https://download.vb-audio.com/Download_CABLE/";
    // the newest pack when this was written, used if the page can't be read
    const KNOWN_PACK: &str = "VBCABLE_Driver_Pack46.zip";
    const SETUP_EXE: &str = "VBCABLE_Setup_x64.exe";
    const NO_WINDOW: u32 = 0x0800_0000;
    // how long the new device gets to show up before asking for a restart
    const APPEAR_CHECKS: u32 = 20;
    const APPEAR_STEP: Duration = Duration::from_millis(500);

    /// curl and tar have come with Windows since 10 1803, so no extra code is needed for either.
    fn run(program: &str, args: &[&str]) -> Result<Vec<u8>, String> {
        let out = Command::new(program).args(args).creation_flags(NO_WINDOW).output().map_err(|e| format!("{program}: {e}"))?;
        if !out.status.success() {
            return Err(format!("{program} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(out.stdout)
    }

    pub fn download(url: &str, to: &Path) -> Result<(), String> {
        run("curl.exe", &["-sSfL", "-A", "AudioFX", "-o", &to.display().to_string(), url]).map(|_| ())
    }

    pub fn fetch_text(url: &str) -> Result<String, String> {
        run("curl.exe", &["-sSfL", "-A", "AudioFX", url]).map(|out| String::from_utf8_lossy(&out).into_owned())
    }

    pub fn post_json(url: &str, body: &Path) -> Result<(), String> {
        let data = format!("@{}", body.display());
        run("curl.exe", &["-sSfL", "-A", "AudioFX", "-H", "Content-Type: application/json", "--data-binary", &data, url]).map(|_| ())
    }

    /// The highest numbered driver pack the download page links to.
    fn newest_pack() -> String {
        let page = fetch_text(PAGE).unwrap_or_default();
        let mut best: Option<(u32, String)> = None;
        for (at, _) in page.match_indices("VBCABLE_Driver_Pack") {
            let rest = &page[at + "VBCABLE_Driver_Pack".len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let (Ok(number), true) = (digits.parse::<u32>(), rest[digits.len()..].starts_with(".zip")) {
                if best.as_ref().is_none_or(|(n, _)| number > *n) {
                    best = Some((number, format!("VBCABLE_Driver_Pack{digits}.zip")));
                }
            }
        }
        best.map_or_else(|| KNOWN_PACK.to_string(), |(_, name)| name)
    }

    fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = find_file(&path, name) {
                    return Some(found);
                }
            } else if path.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
                return Some(path);
            }
        }
        None
    }

    /// Runs VB-Cable's setup as administrator and waits for it. -i -h installs without its own window.
    fn run_elevated(exe: &Path) -> Result<u32, String> {
        let file = HSTRING::from(exe.as_os_str());
        let dir = HSTRING::from(exe.parent().unwrap_or(exe).as_os_str());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: w!("-i -h"),
            lpDirectory: PCWSTR(dir.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe {
            if let Err(error) = ShellExecuteExW(&mut info) {
                return Err(if error.code() == ERROR_CANCELLED.to_hresult() { "Windows asked for permission and it was turned down.".into() } else { error.message() });
            }
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut code = 0;
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
            Ok(code)
        }
    }

    pub fn install(installing: impl FnOnce()) -> Result<(), String> {
        let work = std::env::temp_dir().join("AudioFX-VBCable");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let zip = work.join("pack.zip");
        download(&format!("{DOWNLOADS}{}", newest_pack()), &zip).map_err(|e| format!("Couldn't download VB-Cable. {e}"))?;
        run("tar.exe", &["-xf", &zip.display().to_string(), "-C", &work.display().to_string()]).map_err(|e| format!("Couldn't unpack VB-Cable. {e}"))?;
        let exe = find_file(&work, SETUP_EXE).ok_or("The VB-Cable download didn't contain its setup.")?;
        installing();
        run_elevated(&exe)?;
        Ok(())
    }

    pub fn wait_for_cable() -> CableJob {
        for _ in 0..APPEAR_CHECKS {
            if crate::cable::installed() {
                return CableJob::Done;
            }
            std::thread::sleep(APPEAR_STEP);
        }
        CableJob::NeedsRestart
    }

    pub fn restart_pc() {
        let _ = Command::new("shutdown").args(["/r", "/t", "0"]).creation_flags(NO_WINDOW).spawn();
    }
}

#[cfg(not(windows))]
mod imp {
    use super::CableJob;
    const TIMEOUT_SECONDS: &str = "300";

    pub fn install(_installing: impl FnOnce()) -> Result<(), String> {
        Err("VB-Cable is Windows only".into())
    }
    pub fn wait_for_cable() -> CableJob {
        CableJob::Done
    }

    fn curl(args: &[&std::ffi::OsStr]) -> Result<Vec<u8>, String> {
        let out = std::process::Command::new("curl").args(["-fsSL", "--max-time", TIMEOUT_SECONDS]).args(args).output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(out.stdout)
    }

    pub fn download(url: &str, to: &std::path::Path) -> Result<(), String> {
        curl(&["-o".as_ref(), to.as_os_str(), url.as_ref()]).map(|_| ())
    }

    pub fn fetch_text(url: &str) -> Result<String, String> {
        curl(&[url.as_ref()]).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    pub fn post_json(url: &str, body: &std::path::Path) -> Result<(), String> {
        let data = format!("@{}", body.display());
        curl(&["-H".as_ref(), "Content-Type: application/json".as_ref(), "--data-binary".as_ref(), data.as_ref(), url.as_ref()]).map(|_| ())
    }
}

pub use imp::{download, fetch_text, post_json};
#[cfg(windows)]
pub use imp::restart_pc;
