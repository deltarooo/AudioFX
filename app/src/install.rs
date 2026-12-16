//! Installing and removing AudioFX for the current user. No administrator rights needed:
//! everything goes under the user's own folders and registry.
//!
//! The setup file is this same program under another name. Started as "AudioFX-Setup.exe" or
//! "AudioFX-Setup-linux" (or with --install) it copies itself into place instead of opening the window. An update is
//! the new setup file started with --update: it swaps the program quietly and starts it again.

#[cfg(windows)]
mod imp {
    use crate::{state, system};
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;
    use windows::core::{w, Interface, HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO};

    const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\AudioFX";
    const NO_WINDOW: u32 = 0x0800_0000;
    // the copy being replaced may take a moment to let go of its file
    const COPY_TRIES: u32 = 10;

    fn install_dir() -> PathBuf {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("AudioFX")
    }

    fn shortcut() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(r"Microsoft\Windows\Start Menu\Programs\AudioFX.lnk")
    }

    fn ask(text: &str) -> bool {
        unsafe { MessageBoxW(None, &HSTRING::from(text), w!("AudioFX Setup"), MB_YESNO | MB_ICONQUESTION) == IDYES }
    }

    fn tell(text: &str) {
        unsafe {
            MessageBoxW(None, &HSTRING::from(text), w!("AudioFX Setup"), MB_OK | MB_ICONINFORMATION);
        }
    }

    fn stop_running() {
        // every running copy except this one: the uninstaller is itself called AudioFX.exe
        let not_me = format!("PID ne {}", std::process::id());
        let _ = Command::new("taskkill").args(["/IM", "AudioFX.exe", "/FI", &not_me, "/F"]).creation_flags(NO_WINDOW).output();
        std::thread::sleep(std::time::Duration::from_millis(600));
    }

    /// AudioFX replaces Mic FX: its program, autostart, shortcut and Apps entry go. Its settings
    /// were already copied over by state::adopt_old_settings.
    fn remove_mic_fx() {
        let _ = Command::new("taskkill").args(["/IM", "MicFX.exe", "/F"]).creation_flags(NO_WINDOW).output();
        std::thread::sleep(std::time::Duration::from_millis(400));
        let user = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        if let Ok(run) = user.open_subkey_with_flags(r"Software\Microsoft\Windows\CurrentVersion\Run", winreg::enums::KEY_WRITE) {
            let _ = run.delete_value("MicFX");
        }
        let _ = user.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MicFX");
        let _ = std::fs::remove_file(PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(r"Microsoft\Windows\Start Menu\Programs\Mic FX.lnk"));
        let _ = std::fs::remove_dir_all(PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("Mic FX"));
    }

    fn write_shortcut(target: &PathBuf) -> windows::core::Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(target.as_os_str()))?;
            link.SetDescription(w!("Microphone effects"))?;
            if let Some(dir) = target.parent() {
                link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
            }
            let properties: IPropertyStore = link.cast()?;
            properties.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(system::APP_ID))?;
            properties.Commit()?;
            let file: IPersistFile = link.cast()?;
            file.Save(PCWSTR(HSTRING::from(shortcut().as_os_str()).as_ptr()), true)
        }
    }

    fn register(exe: &PathBuf) {
        let Ok((key, _)) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(UNINSTALL_KEY) else { return };
        let exe_text = exe.display().to_string();
        let _ = key.set_value("DisplayName", &"AudioFX");
        let _ = key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"));
        let _ = key.set_value("Publisher", &"Delta");
        let _ = key.set_value("DisplayIcon", &exe_text);
        let _ = key.set_value("InstallLocation", &install_dir().display().to_string());
        let _ = key.set_value("UninstallString", &format!("\"{exe_text}\" --uninstall"));
        let _ = key.set_value("QuietUninstallString", &format!("\"{exe_text}\" --uninstall --silent"));
        let _ = key.set_value("NoModify", &1u32);
        let _ = key.set_value("NoRepair", &1u32);
        let size = std::fs::metadata(exe).map(|m| m.len() / 1024).unwrap_or(0) as u32;
        let _ = key.set_value("EstimatedSize", &size);
    }

    fn copy_into_place(target: &PathBuf) -> std::io::Result<()> {
        std::fs::create_dir_all(target.parent().unwrap())?;
        let mut tries = 0;
        loop {
            match std::fs::copy(std::env::current_exe()?, target) {
                Ok(_) => break,
                Err(_) if tries < COPY_TRIES => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                Err(error) => return Err(error),
            }
        }
        // the copy came from a download, Windows would otherwise warn again on every start
        let _ = std::fs::remove_file(format!("{}:Zone.Identifier", target.display()));
        Ok(())
    }

    /// Returns the process exit code.
    pub fn install(silent: bool, autostart: bool) -> i32 {
        let dir = install_dir();
        if !silent && !ask(&format!("Install AudioFX {} for this Windows account?\n\nIt goes into\n{}\nand gets a Start menu entry. No administrator rights are needed.", env!("CARGO_PKG_VERSION"), dir.display())) {
            return 1;
        }
        let autostart = if silent { autostart } else { ask("Start AudioFX automatically when Windows starts?\n\nIt then sits in the tray with your microphone already processed. You can change this later inside AudioFX.") };

        stop_running();
        state::adopt_old_settings();
        remove_mic_fx();
        let target = dir.join("AudioFX.exe");
        if let Err(error) = copy_into_place(&target) {
            if !silent {
                tell(&format!("Could not install into\n{}\n\n{error}", dir.display()));
            }
            return 3;
        }
        let _ = write_shortcut(&target);
        register(&target);
        system::set_autostart_for(&target, autostart);
        let mut settings = state::Settings::load();
        settings.autostart = autostart;
        settings.save();

        if silent {
            return 0;
        }
        if ask("AudioFX is installed.\n\nStart it now? It walks you through the rest of the setup.") {
            let _ = Command::new(&target).spawn();
        }
        0
    }

    pub fn update() -> i32 {
        stop_running();
        let target = install_dir().join("AudioFX.exe");
        if let Err(error) = copy_into_place(&target) {
            tell(&format!("The update couldn't replace AudioFX.\n\n{error}"));
            return 3;
        }
        let _ = write_shortcut(&target);
        register(&target);
        let _ = Command::new(&target).spawn();
        0
    }

    pub fn uninstall(silent: bool) -> i32 {
        if !silent && !ask("Remove AudioFX from this Windows account?") {
            return 1;
        }
        let wipe = !silent && ask("Also delete your settings, saved presets and test recordings?");
        stop_running();
        system::set_autostart(false);
        let _ = std::fs::remove_file(shortcut());
        let _ = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
        if wipe {
            let _ = std::fs::remove_dir_all(state::dir());
        }
        // a running program cannot delete its own file, so a short-lived helper does it afterwards
        let dir = install_dir();
        if std::env::current_exe().map(|e| e.starts_with(&dir)).unwrap_or(false) {
            // handed over as written: the usual argument quoting is not what cmd expects
            let script = format!("/C ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display());
            let _ = Command::new("cmd").raw_arg(script).current_dir(std::env::temp_dir()).creation_flags(NO_WINDOW).spawn();
        } else {
            let _ = std::fs::remove_dir_all(&dir);
        }
        if !silent {
            tell("AudioFX has been removed.\n\nVB-Cable is a separate program and was left installed.");
        }
        0
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::{state, system};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    fn install_dir() -> PathBuf {
        system::data_home().join("AudioFX")
    }

    fn program() -> PathBuf {
        install_dir().join("audiofx")
    }

    // a running program can't be written over, but a new file can be renamed over it
    fn copy_into_place(target: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(install_dir())?;
        let fresh = target.with_extension("new");
        std::fs::copy(std::env::current_exe()?, &fresh)?;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&fresh, target)
    }

    /// Starts AudioFX on its own, so closing the terminal the setup ran in doesn't take it along.
    fn start(target: &Path) {
        let _ = Command::new(target).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn();
    }

    /// Returns the process exit code. There are no questions here like on Windows: autostart is
    /// on unless the install is silent, the switch in AudioFX turns it off.
    pub fn install(silent: bool, autostart: bool) -> i32 {
        system::stop_running();
        let target = program();
        if let Err(error) = copy_into_place(&target) {
            eprintln!("Could not install into {}: {error}", install_dir().display());
            return 3;
        }
        system::write_launcher(&target);
        let autostart = autostart || !silent;
        system::set_autostart_for(&target, autostart);
        let mut settings = state::Settings::load();
        settings.autostart = autostart;
        settings.save();
        if !silent {
            println!("AudioFX {} is installed. It's in your app launcher and starts when you log in.", env!("CARGO_PKG_VERSION"));
            start(&target);
        }
        0
    }

    pub fn update() -> i32 {
        system::stop_running();
        let target = program();
        if let Err(error) = copy_into_place(&target) {
            eprintln!("The update couldn't replace AudioFX: {error}");
            return 3;
        }
        system::write_launcher(&target);
        start(&target);
        0
    }

    pub fn uninstall(silent: bool) -> i32 {
        system::stop_running();
        system::remove_launcher();
        crate::pulse::remove_mic();
        let _ = std::fs::remove_dir_all(install_dir());
        if !silent {
            println!("AudioFX is removed. Your settings, presets and takes are still in {}", state::dir().display());
        }
        0
    }
}

pub use imp::{install, uninstall, update};

pub fn is_setup_file() -> bool {
    std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase())).map_or(false, |name| name.contains("setup"))
}
