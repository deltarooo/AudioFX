//! The Linux desktop side: launcher entry, autostart, tray icon and single instance. Wayland
//! has no way to hide a window, so the close button closes it and the tray opens a new one
//! while the audio keeps running.
use eframe::egui;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// Name of the desktop file and the icon, and the window's Wayland app id, which is how the
/// compositor finds the icon.
pub const DESKTOP_ID: &str = "audiofx";
const ICON_PIXELS: u32 = 256;
const SHOW: &str = "show";
const QUIT: &str = "quit";
// the bar may still be starting when AudioFX autostarts
const TRAY_TRIES: u32 = 30;
const TRAY_RETRY: Duration = Duration::from_secs(2);
const QUIT_WAIT_TRIES: u32 = 50;

static WINDOW: Mutex<Option<egui::Context>> = Mutex::new(None);
static OPEN_WANTED: Mutex<bool> = Mutex::new(false);
static OPEN_SIGNAL: Condvar = Condvar::new();
static TRAY_UP: AtomicBool = AtomicBool::new(false);

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

fn xdg(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(fallback))
}

pub fn data_home() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

fn launcher_file() -> PathBuf {
    data_home().join("applications").join(format!("{DESKTOP_ID}.desktop"))
}

fn icon_file() -> PathBuf {
    data_home().join(format!("icons/hicolor/{ICON_PIXELS}x{ICON_PIXELS}/apps/{DESKTOP_ID}.png"))
}

fn autostart_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("autostart").join(format!("{DESKTOP_ID}.desktop"))
}

fn socket_path() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("audiofx.sock")
}

/// Tells the running AudioFX something. False when none is running.
fn send(message: &str) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket_path()) else { return false };
    let _ = writeln!(stream, "{message}");
    true
}

/// False when AudioFX is already running, after bringing that one to the front.
pub fn first_instance() -> bool {
    if send(SHOW) {
        return false;
    }
    // left behind by a run that didn't get to clean up
    let _ = std::fs::remove_file(socket_path());
    let Ok(listener) = UnixListener::bind(socket_path()) else { return true };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(stream).read_line(&mut line);
            match line.trim() {
                SHOW => show_window(),
                QUIT => std::process::exit(0),
                _ => {}
            }
        }
    });
    true
}

/// Closes the AudioFX that is running and waits until it's gone.
pub fn stop_running() {
    if !send(QUIT) {
        return;
    }
    for _ in 0..QUIT_WAIT_TRIES {
        if UnixStream::connect(socket_path()).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn show_window() {
    if let Some(ctx) = WINDOW.lock().unwrap().as_ref() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        ctx.request_repaint();
        return;
    }
    *OPEN_WANTED.lock().unwrap() = true;
    OPEN_SIGNAL.notify_all();
}

pub fn window_opened(ctx: &egui::Context) {
    *WINDOW.lock().unwrap() = Some(ctx.clone());
}

pub fn window_closed() {
    *WINDOW.lock().unwrap() = None;
}

/// Blocks while the window is closed, until the tray or a second start asks for it.
pub fn wait_for_open() {
    let mut wanted = OPEN_WANTED.lock().unwrap();
    while !*wanted {
        wanted = OPEN_SIGNAL.wait(wanted).unwrap();
    }
    *wanted = false;
}

/// Without a tray to come back from, closing the window quits.
pub fn tray_up() -> bool {
    TRAY_UP.load(Ordering::Relaxed)
}

pub fn window_shown() -> bool {
    WINDOW.lock().unwrap().is_some()
}

/// The window closes for real here, see the top of this file.
pub fn hide_to_tray() -> bool {
    false
}

pub fn set_app_id() {}

/// A desktop notification. Clicking it opens the window, if the notification daemon does actions.
pub fn notify(title: &str, body: &str) {
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let Ok(out) = Command::new("notify-send").args(["-a", "AudioFX", "-i", DESKTOP_ID, "-A", "default=Open", &title, &body]).output() else { return };
        if String::from_utf8_lossy(&out.stdout).trim() == "default" {
            show_window();
        }
    });
}

pub fn offset_seconds() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        // "+0130"
        let out = Command::new("date").arg("+%z").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        let (sign, digits) = if let Some(rest) = out.strip_prefix('-') { (-1, rest) } else { (1, out.trim_start_matches('+')) };
        let hours: i64 = digits.get(..2).and_then(|h| h.parse().ok()).unwrap_or(0);
        let minutes: i64 = digits.get(2..4).and_then(|m| m.parse().ok()).unwrap_or(0);
        sign * (hours * 3600 + minutes * 60)
    })
}

fn desktop_entry(exe: &Path, args: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=AudioFX\nGenericName=Microphone effects\nComment=Effects for your microphone\nExec=\"{}\"{args}\nIcon={DESKTOP_ID}\nTerminal=false\nCategories=AudioVideo;Audio;\nStartupWMClass={DESKTOP_ID}\n",
        exe.display()
    )
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, bytes);
}

fn icon_png() -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, ICON_PIXELS, ICON_PIXELS);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if let Ok(mut writer) = encoder.write_header() {
        let _ = writer.write_image_data(&crate::icon::draw(ICON_PIXELS));
    }
    bytes
}

/// The app launcher entry and its icon.
pub fn write_launcher(exe: &Path) {
    write_file(&icon_file(), &icon_png());
    write_file(&launcher_file(), desktop_entry(exe, "").as_bytes());
}

pub fn remove_launcher() {
    let _ = std::fs::remove_file(launcher_file());
    let _ = std::fs::remove_file(icon_file());
    let _ = std::fs::remove_file(autostart_file());
}

pub fn set_autostart(on: bool) {
    if let Ok(exe) = std::env::current_exe() {
        set_autostart_for(&exe, on);
    }
}

pub fn set_autostart_for(exe: &Path, on: bool) {
    if on {
        write_file(&autostart_file(), desktop_entry(exe, " --hidden").as_bytes());
    } else {
        let _ = std::fs::remove_file(autostart_file());
    }
}

pub fn autostart_enabled() -> bool {
    autostart_file().exists()
}

/// A folder, or a web page in the default browser.
pub fn open(target: &str) {
    let _ = Command::new("xdg-open").arg(target).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

/// The desktop's own folder picker. Blocks until it closes, so call it off the window thread.
pub fn pick_folder(start: &Path) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title("Where should takes be saved?").set_directory(start).pick_folder()
}

struct Tray;

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        DESKTOP_ID.into()
    }

    fn title(&self) -> String {
        "AudioFX".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let size = super::ICON_SIZE;
        // the tray wants ARGB
        let data = crate::icon::draw(size).chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
        vec![ksni::Icon { width: size as i32, height: size as i32, data }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        show_window();
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem { label: "Open AudioFX".into(), activate: Box::new(|_| show_window()), ..Default::default() }.into(),
            StandardItem { label: "Quit".into(), activate: Box::new(|_| std::process::exit(0)), ..Default::default() }.into(),
        ]
    }
}

pub fn start_tray() {
    use ksni::blocking::TrayMethods;
    std::thread::spawn(|| {
        for _ in 0..TRAY_TRIES {
            if let Ok(handle) = Tray.spawn() {
                // it has to stay alive for as long as the program runs
                Box::leak(Box::new(handle));
                TRAY_UP.store(true, Ordering::Relaxed);
                return;
            }
            std::thread::sleep(TRAY_RETRY);
        }
    });
}
