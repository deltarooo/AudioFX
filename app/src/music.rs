//! The music channel. Apps on the music list play into their own output instead of the speakers,
//! and AudioFX passes that output on to the main speaker. OBS records it as "Music", so the desktop
//! sound has no music in it and the stream overlays can react to the music alone.
use crate::engine::Shared;
use crate::speakers::{self, Res};
use std::collections::{HashSet, VecDeque};
use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wasapi::*;
use windows::core::{IInspectable, Interface, BOOL, GUID, HRESULT, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER};

const CHECK: Duration = Duration::from_secs(2);

// the per-app output behind "App volume and device preferences" in Windows' settings. not public
// either; Windows 10 21H2 on uses the first id, 1903 to 21H1 the second, same methods
const POLICY_CLASS: &str = "Windows.Media.Internal.AudioPolicyConfig";
const IAUDIO_POLICY_CONFIG_FACTORY: [GUID; 2] = [GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324), GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258)];
// IInspectable's six, then nineteen this doesn't use
const SET_APP_OUTPUT: usize = 25;
const GET_APP_OUTPUT: usize = 26;
const RELEASE: usize = 2;
const RENDER: i32 = 0;
// console and multimedia, the roles players use
const ROLES: [i32; 2] = [0, 1];
const ID_PREFIX: &str = r"\\?\SWD#MMDEVAPI#";
const ID_SUFFIX: &str = "#{e6327cad-dcec-4949-ae8a-991e976a79d2}";

// the level script expects a steady stream like parec gives, a loopback sends nothing while it's quiet
const PCM_POLL: Duration = Duration::from_millis(10);
const PCM_FILL_BEHIND_MS: usize = 50;

static PROBLEM: Mutex<String> = Mutex::new(String::new());

pub fn problem() -> String {
    PROBLEM.lock().unwrap().clone()
}

fn set_problem(text: String) {
    *PROBLEM.lock().unwrap() = text;
}

/// Clears the problem only if it came from the same part, the player thread reports its own.
fn clear_problem(prefix: &str) {
    let mut problem = PROBLEM.lock().unwrap();
    if problem.starts_with(prefix) {
        problem.clear();
    }
}

struct AppOutputs(*mut c_void);

impl AppOutputs {
    fn open() -> Res<Self> {
        let unsupported = || "this version of Windows can't send single apps to another output";
        let factory: IInspectable = unsafe { RoGetActivationFactory(&HSTRING::from(POLICY_CLASS)) }.map_err(|_| unsupported())?;
        for iid in &IAUDIO_POLICY_CONFIG_FACTORY {
            let mut raw = std::ptr::null_mut();
            if unsafe { factory.query(iid, &mut raw) }.is_ok() {
                return Ok(AppOutputs(raw));
            }
        }
        Err(unsupported().into())
    }

    fn method(&self, slot: usize) -> usize {
        unsafe { *(*(self.0 as *const *const usize)).add(slot) }
    }

    /// Sends a program to `device`, or back to the default speaker with None. Windows remembers
    /// it for the program, not just this process.
    fn set(&self, pid: u32, device: Option<&str>) -> Res<()> {
        let id = device.map_or_else(HSTRING::new, |d| HSTRING::from(format!("{ID_PREFIX}{d}{ID_SUFFIX}")));
        let set: unsafe extern "system" fn(*mut c_void, u32, i32, i32, *mut c_void) -> HRESULT = unsafe { std::mem::transmute(self.method(SET_APP_OUTPUT)) };
        for role in ROLES {
            unsafe { set(self.0, pid, RENDER, role, std::mem::transmute_copy(&id)).ok()? };
        }
        Ok(())
    }

    /// The device id a program is sent to, empty when it plays on the default.
    fn get(&self, pid: u32) -> String {
        let get: unsafe extern "system" fn(*mut c_void, u32, i32, i32, *mut HSTRING) -> HRESULT = unsafe { std::mem::transmute(self.method(GET_APP_OUTPUT)) };
        let mut id = HSTRING::new();
        match unsafe { get(self.0, pid, RENDER, ROLES[0], &mut id) }.ok() {
            Ok(()) => id.to_string(),
            Err(_) => String::new(),
        }
    }
}

impl Drop for AppOutputs {
    fn drop(&mut self) {
        let release: unsafe extern "system" fn(*mut c_void) -> u32 = unsafe { std::mem::transmute(self.method(RELEASE)) };
        unsafe { release(self.0) };
    }
}

/// Every running process as (pid, program name in lower case).
fn processes() -> Vec<(u32, String)> {
    let mut found = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
            let name = std::path::Path::new(&exe).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            found.push((entry.th32ProcessID, name));
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    found
}

/// Programs that have a window open, to pick music apps from.
pub fn window_apps() -> Vec<String> {
    unsafe extern "system" fn add(hwnd: HWND, list: LPARAM) -> BOOL {
        let pids = unsafe { &mut *(list.0 as *mut Vec<u32>) };
        if unsafe { IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).is_err() && GetWindowTextLengthW(hwnd) > 0 } {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            pids.push(pid);
        }
        true.into()
    }
    let mut pids: Vec<u32> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&mut pids as *mut Vec<u32> as isize));
    }
    let own = std::process::id();
    let mut names: Vec<String> = pids.into_iter().filter(|&pid| pid != own).filter_map(crate::share::program_name).collect();
    names.sort();
    names.dedup();
    names
}

fn device_id(name: &str) -> Res<String> {
    Ok(speakers::device(name)?.get_id()?)
}

/// Keeps listed programs on the music device and everything else off it. Each process is looked at
/// once, Windows remembers the choice for the program after that.
struct Router {
    seen: HashSet<u32>,
    // every music device this run has used, a program left on one of them gets sent back
    used: HashSet<String>,
    apps: Vec<String>,
    device: String,
}

impl Router {
    fn check(&mut self, apps: &[String], device: &str) -> Res<()> {
        if apps != self.apps || device != self.device {
            self.seen.clear();
            self.apps = apps.to_vec();
            self.device = device.to_string();
        }
        let id = if device.is_empty() { None } else { Some(device_id(device)?) };
        self.used.extend(id.clone());
        let wanted: HashSet<String> = apps.iter().map(|a| a.to_lowercase()).collect();
        // nothing to send and nothing to bring back
        if wanted.is_empty() && self.used.is_empty() {
            return Ok(());
        }
        let running = processes();
        let alive: HashSet<u32> = running.iter().map(|(pid, _)| *pid).collect();
        self.seen.retain(|pid| alive.contains(pid));
        let outputs = AppOutputs::open()?;
        for (pid, name) in running {
            if !self.seen.insert(pid) {
                continue;
            }
            if wanted.contains(&name) && id.is_some() {
                // system processes refuse, that's fine
                let _ = outputs.set(pid, id.as_deref());
            } else if !self.used.is_empty() {
                let now = outputs.get(pid);
                if self.used.iter().any(|used| now.contains(used.as_str())) {
                    let _ = outputs.set(pid, None);
                }
            }
        }
        Ok(())
    }
}

fn music_changed(shared: &Shared, device: &str, main: &str) -> bool {
    let s = shared.settings.lock().unwrap();
    shared.quit.load(Ordering::Relaxed) || s.music_device != device || s.main_output() != main || s.music_apps.is_empty()
}

/// Plays the music device on the main speaker while there are music apps.
fn play(shared: Arc<Shared>) {
    let _ = initialize_mta();
    while !shared.quit.load(Ordering::Relaxed) {
        let (device, main, apps) = {
            let s = shared.settings.lock().unwrap();
            (s.music_device.clone(), s.main_output().to_string(), s.music_apps.len())
        };
        if device.is_empty() || main.is_empty() || device == main || apps == 0 {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        if let Err(error) = speakers::relay(&device, &[main.clone()], || !music_changed(&shared, &device, &main)) {
            set_problem(format!("Music channel stopped: {error}"));
            std::thread::sleep(Duration::from_secs(2));
        } else {
            clear_problem("Music channel stopped: ");
        }
    }
}

pub fn start(shared: Arc<Shared>) {
    let for_play = shared.clone();
    std::thread::spawn(move || play(for_play));
    std::thread::spawn(move || {
        let _ = initialize_mta();
        let mut router = Router { seen: HashSet::new(), used: HashSet::new(), apps: Vec::new(), device: String::new() };
        while !shared.quit.load(Ordering::Relaxed) {
            let (apps, device) = {
                let s = shared.settings.lock().unwrap();
                (s.music_apps.clone(), s.music_device.clone())
            };
            match router.check(&apps, &device) {
                Ok(()) => clear_problem("Music apps: "),
                Err(error) => set_problem(format!("Music apps: {error}")),
            }
            std::thread::sleep(CHECK);
        }
    });
}

/// Writes the music channel to stdout as raw 16 bit mono, the format the stream overlays' level
/// script reads. Ends when the music device setting changes, the script starts it again.
pub fn print_pcm(rate: usize) -> i32 {
    let _ = initialize_mta();
    let device = crate::state::Settings::load().music_device;
    match pcm(&device, rate) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

fn pcm(device: &str, rate: usize) -> Res<()> {
    let format = WaveFormat::new(16, 16, &SampleType::Int, rate, 1, None);
    let mut client = speakers::device(device)?.get_iaudioclient()?;
    client.initialize_client(&format, &Direction::Capture, &StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 1_000_000 })?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let mut out = std::io::stdout().lock();
    let mut bytes = VecDeque::new();
    let started = Instant::now();
    let mut checked = Instant::now();
    let mut written = 0usize;
    loop {
        std::thread::sleep(PCM_POLL);
        while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
            capture.read_from_device_to_deque(&mut bytes)?;
        }
        let due = started.elapsed().as_millis() as usize * rate / 1000;
        let behind = rate * PCM_FILL_BEHIND_MS / 1000;
        if bytes.is_empty() && written + behind < due {
            bytes.resize((due - written) * 2, 0);
        }
        let (a, b) = bytes.as_slices();
        out.write_all(a)?;
        out.write_all(b)?;
        out.flush()?;
        written += bytes.len() / 2;
        bytes.clear();
        if checked.elapsed() > CHECK {
            checked = Instant::now();
            if crate::state::Settings::load().music_device != device {
                return Ok(());
            }
        }
    }
}
