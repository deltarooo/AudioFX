//! The parts that touch Windows itself: tray icon, start with Windows, single instance.
use std::path::Path;

/// "Fri 12:28:06" for a unix time, in local time.
pub fn clock(unix: u64) -> String {
    let local = unix as i64 + offset_seconds();
    let days = local.div_euclid(86400);
    let secs = local.rem_euclid(86400);
    let name = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    format!("{name} {:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// The app icon: an amber disc with a dark microphone, drawn here so no image file is needed.
pub fn icon_rgba() -> (Vec<u8>, u32) {
    let n = 64i32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = ((x as f32 - 31.5) / 2.0, (y as f32 - 31.5) / 2.0);
            let inside = dx * dx + dy * dy <= 15.5 * 15.5;
            let capsule = dx.abs() <= 3.5 && (-8.0..=3.0).contains(&dy) || (dx * dx + (dy + 8.0) * (dy + 8.0)).sqrt() <= 3.5 || (dx * dx + (dy - 3.0) * (dy - 3.0)).sqrt() <= 3.5;
            let arc = (dx * dx + (dy - 1.5) * (dy - 1.5)).sqrt();
            let cup = dy >= 1.5 && (6.2..=7.9).contains(&arc);
            let stem = dx.abs() <= 0.9 && (8.5..=11.5).contains(&dy) || dx.abs() <= 3.5 && (11.0..=12.6).contains(&dy);
            let i = ((y * n + x) * 4) as usize;
            if inside {
                let dark = capsule || cup || stem;
                rgba[i..i + 4].copy_from_slice(if dark { &[20, 22, 26, 255] } else { &[232, 182, 86, 255] });
            }
        }
    }
    (rgba, n as u32)
}

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use std::sync::OnceLock;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows::core::w;
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    static TRAY: OnceLock<usize> = OnceLock::new();

    fn window() -> Option<HWND> {
        unsafe { FindWindowW(None, w!("AudioFX")).ok() }
    }

    pub fn show_window() {
        if let Some(hwnd) = window() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn hide_to_tray() -> bool {
        if TRAY.get().is_none() {
            return false;
        }
        if let Some(hwnd) = window() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        true
    }

    /// False when AudioFX is already running, after bringing that one to the front.
    pub fn first_instance() -> bool {
        unsafe {
            let _ = CreateMutexW(None, true, w!("AudioFX-single-instance"));
            if GetLastError() == ERROR_ALREADY_EXISTS {
                show_window();
                return false;
            }
        }
        true
    }

    pub fn offset_seconds() -> i64 {
        let mut info = TIME_ZONE_INFORMATION::default();
        let kind = unsafe { GetTimeZoneInformation(&mut info) };
        let bias = info.Bias + if kind == 2 { info.DaylightBias } else { info.StandardBias };
        -(bias as i64) * 60
    }

    pub fn set_autostart(on: bool) {
        if let Ok(exe) = std::env::current_exe() {
            set_autostart_for(&exe, on);
        }
    }

    pub fn set_autostart_for(exe: &Path, on: bool) {
        let Ok((key, _)) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(RUN_KEY) else { return };
        if on {
            let _ = key.set_value("AudioFX", &format!("\"{}\" --hidden", exe.display()));
        } else {
            let _ = key.delete_value("AudioFX");
        }
    }

    pub fn autostart_enabled() -> bool {
        winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(RUN_KEY).and_then(|k| k.get_value::<String, _>("AudioFX")).is_ok()
    }

    pub fn open_folder(path: &Path) {
        let _ = std::fs::create_dir_all(path);
        let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(None, w!("open"), windows::core::PCWSTR(wide.as_ptr()), None, None, SW_SHOWNORMAL);
        }
    }

    fn icon() -> Icon {
        let (rgba, size) = super::icon_rgba();
        Icon::from_rgba(rgba, size, size).unwrap()
    }

    /// Has to be called on the thread that runs the window.
    pub fn start_tray() {
        let menu = Menu::new();
        let open = MenuItem::new("Open AudioFX", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let _ = menu.append_items(&[&open, &quit]);
        let quit_id = quit.id().clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id == quit_id {
                std::process::exit(0);
            }
            show_window();
        }));
        TrayIconEvent::set_event_handler(Some(|event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, .. } = event {
                show_window();
            }
        }));
        let tray: Option<TrayIcon> = TrayIconBuilder::new().with_tooltip("AudioFX").with_icon(icon()).with_menu(Box::new(menu)).with_menu_on_left_click(false).build().ok();
        if let Some(tray) = tray {
            // it has to stay alive for as long as the program runs
            let _ = TRAY.set(Box::into_raw(Box::new(tray)) as usize);
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;
    pub fn hide_to_tray() -> bool {
        false
    }
    pub fn first_instance() -> bool {
        true
    }
    pub fn offset_seconds() -> i64 {
        0
    }
    pub fn set_autostart(_on: bool) {}
    pub fn set_autostart_for(_exe: &Path, _on: bool) {}
    pub fn autostart_enabled() -> bool {
        false
    }
    pub fn open_folder(_path: &Path) {}
    pub fn start_tray() {}
}

pub use imp::{autostart_enabled, first_instance, hide_to_tray, set_autostart, set_autostart_for, start_tray};
use imp::offset_seconds;

pub fn open_folder(path: &Path) {
    imp::open_folder(path)
}
