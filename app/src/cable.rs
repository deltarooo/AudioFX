use crate::engine::CABLE_PLAYBACK;

/// Whether the virtual cable is installed. What we write to its playback side comes out of
/// "CABLE Output", which is the microphone other apps pick.
pub fn installed() -> bool {
    cfg!(not(windows)) || crate::engine::all_outputs().iter().any(|name| name.contains(CABLE_PLAYBACK))
}

/// Tells the user VB-Cable is needed and offers to open its download page.
#[cfg(windows)]
pub fn ask_to_install() {
    use windows::core::{w, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONINFORMATION, MB_YESNO, SW_SHOWNORMAL};
    let text = w!(
        "AudioFX needs VB-Cable to create its virtual microphone, and it is not installed on this PC.\n\n\
         1. Download VB-Cable (free) from vb-audio.com/Cable\n\
         2. Unzip it, right-click VBCABLE_Setup_x64.exe and choose \"Run as administrator\"\n\
         3. Restart the PC, then start AudioFX again\n\n\
         Open the download page now?"
    );
    let answer = unsafe { MessageBoxW(None, text, w!("AudioFX"), MB_YESNO | MB_ICONINFORMATION) };
    if answer == IDYES {
        unsafe {
            ShellExecuteW(None, w!("open"), w!("https://vb-audio.com/Cable/"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

#[cfg(not(windows))]
pub fn ask_to_install() {}
