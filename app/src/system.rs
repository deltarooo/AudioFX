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

/// Ties the window, the Start menu shortcut and notifications together. Windows only shows
/// notifications from a desktop app whose shortcut carries this id.
pub const APP_ID: &str = "Delta.AudioFX";

/// Pixels of the icon given to the window and the tray, Windows scales it from there.
pub const ICON_SIZE: u32 = 64;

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
    use std::sync::Mutex;
    use windows::core::HSTRING;
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::Win32::UI::Shell::{SetCurrentProcessExplicitAppUserModelID, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOWNORMAL};

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    static TRAY: OnceLock<usize> = OnceLock::new();
    // the click handler only fires while the notification is still alive
    static LAST_TOAST: Mutex<Option<ToastNotification>> = Mutex::new(None);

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

    pub fn set_app_id() {
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(super::APP_ID));
        }
    }

    fn escape(text: &str) -> String {
        text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    }

    fn show_toast(title: &str, body: &str) -> windows::core::Result<()> {
        let xml = XmlDocument::new()?;
        xml.LoadXml(&HSTRING::from(format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
            escape(title),
            escape(body)
        )))?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.Activated(&TypedEventHandler::new(|_, _| {
            show_window();
            Ok(())
        }))?;
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(super::APP_ID))?.Show(&toast)?;
        *LAST_TOAST.lock().unwrap() = Some(toast);
        Ok(())
    }

    /// A Windows notification. Clicking it brings the window back.
    pub fn notify(title: &str, body: &str) {
        let _ = show_toast(title, body);
    }

    /// False while the window is in the tray or minimized.
    pub fn window_shown() -> bool {
        window().is_none_or(|hwnd| unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() })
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

    /// A folder, or a web page in the default browser.
    pub fn open(target: &str) {
        let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            ShellExecuteW(None, w!("open"), windows::core::PCWSTR(wide.as_ptr()), None, None, SW_SHOWNORMAL);
        }
    }

    fn icon() -> Icon {
        let size = super::ICON_SIZE;
        Icon::from_rgba(crate::icon::draw(size), size, size).unwrap()
    }

    /// Windows' own folder picker. Blocks until it closes, so call it off the window thread.
    pub fn pick_folder(start: &Path) -> Option<std::path::PathBuf> {
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            dialog.SetOptions(dialog.GetOptions().ok()? | FOS_PICKFOLDERS).ok()?;
            let _ = dialog.SetTitle(w!("Where should takes be saved?"));
            if let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start.as_os_str()), None) {
                let _ = dialog.SetFolder(&folder);
            }
            dialog.Show(window()).ok()?;
            let raw = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = raw.to_string().ok();
            CoTaskMemFree(Some(raw.0 as *const _));
            path.map(std::path::PathBuf::from)
        }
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
    pub fn window_shown() -> bool {
        true
    }
    pub fn set_app_id() {}
    pub fn notify(_title: &str, _body: &str) {}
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
    pub fn open(_target: &str) {}
    pub fn pick_folder(_start: &Path) -> Option<std::path::PathBuf> {
        None
    }
    pub fn start_tray() {}
}

pub use imp::{autostart_enabled, first_instance, hide_to_tray, notify, pick_folder, set_app_id, set_autostart, set_autostart_for, start_tray, window_shown};
use imp::offset_seconds;

pub fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    imp::open(&path.to_string_lossy())
}

pub fn open_url(url: &str) {
    imp::open(url)
}
