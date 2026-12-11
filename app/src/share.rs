//! Sharing an app onto the mic. The mouse back button picks the app under the cursor, its
//! sound is captured on its own (Windows can record one program and its children) and mixed
//! into what the others hear. A red frame sits on the shared window while it lasts.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use wasapi::{initialize_mta, AudioClient, Direction, SampleType, StreamMode, WaveFormat};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::*;

const RATE: usize = 48000;
const CH: usize = 2;
// what has to be waiting before mixing starts, and the most kept before old sound is dropped
const PREFILL: usize = RATE * 30 / 1000;
const MAX_WAITING: usize = RATE * 90 / 1000;
const WAIT_MS: u32 = 200;

const WM_TOGGLE: u32 = WM_APP + 1;
const WM_STOP: u32 = WM_APP + 2;
const TIMER: usize = 1;
const TIMER_MS: u32 = 40;

// look of the frame
const GLOW: i32 = 70;
const GLOW_ALPHA: f32 = 0.55;
const BORDER: i32 = 3;
const RED: [f32; 3] = [235.0, 40.0, 40.0];
const TEXT_RED: [f32; 3] = [255.0, 64.0, 64.0];
const LABEL: &str = "ROUTING AUDIO";
const LABEL_SIZE: i32 = 30;
const LABEL_TOP: i32 = 16;
const OUTLINE: i32 = 3;
const PULSE_SECONDS: f32 = 1.6;

// windows that are never shared: the desktop and the taskbar
const SKIP_CLASSES: [&str; 4] = ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
const STORE_FRAME_CLASS: &str = "ApplicationFrameWindow";
const STORE_APP_CLASS: PCWSTR = w!("Windows.UI.Core.CoreWindow");

static BUTTON_ON: AtomicBool = AtomicBool::new(true);
static THREAD: AtomicU32 = AtomicU32::new(0);
static WAITING: Mutex<VecDeque<f32>> = Mutex::new(VecDeque::new());
static MIXING: AtomicBool = AtomicBool::new(false);
static CURRENT: Mutex<Option<String>> = Mutex::new(None);
static PROBLEM: Mutex<String> = Mutex::new(String::new());

/// The app being shared, by name.
pub fn current() -> Option<String> {
    CURRENT.lock().unwrap().clone()
}

/// Why the last share didn't work, empty when it did.
pub fn problem() -> String {
    PROBLEM.lock().unwrap().clone()
}

pub fn set_button(on: bool) {
    BUTTON_ON.store(on, Ordering::Relaxed);
}

pub fn stop() {
    let thread = THREAD.load(Ordering::Relaxed);
    if thread != 0 {
        unsafe {
            let _ = PostThreadMessageW(thread, WM_STOP, WPARAM(0), LPARAM(0));
        }
    }
}

/// Adds the shared app's sound to `block`, when there is some.
pub fn mix_into(block: &mut [f32]) {
    let mut waiting = WAITING.lock().unwrap();
    if !MIXING.load(Ordering::Relaxed) {
        if waiting.len() < PREFILL {
            return;
        }
        MIXING.store(true, Ordering::Relaxed);
    }
    for sample in block.iter_mut() {
        match waiting.pop_front() {
            Some(v) => *sample += v,
            None => {
                // ran out: wait for a fresh cushion instead of crackling on every block
                MIXING.store(false, Ordering::Relaxed);
                break;
            }
        }
    }
}

/// The capture of one app, running until `stop` is set.
struct Capture {
    stop: Arc<AtomicBool>,
}

impl Capture {
    fn start(pid: u32) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        std::thread::spawn(move || {
            if let Err(error) = capture(pid, &flag) {
                *PROBLEM.lock().unwrap() = format!("Couldn't record that app: {error}");
            }
        });
        Capture { stop }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        WAITING.lock().unwrap().clear();
        MIXING.store(false, Ordering::Relaxed);
    }
}

fn capture(pid: u32, stop: &AtomicBool) -> Result<(), Box<dyn std::error::Error>> {
    let _ = initialize_mta();
    let mut client = AudioClient::new_application_loopback_client(pid, true)?;
    let format = WaveFormat::new(32, 32, &SampleType::Float, RATE, CH, None);
    client.initialize_client(&format, &Direction::Capture, &StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 })?;
    let event = client.set_get_eventhandle()?;
    let reader = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let mut bytes = VecDeque::new();
    while !stop.load(Ordering::Relaxed) {
        if event.wait_for_event(WAIT_MS).is_err() {
            continue;
        }
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            reader.read_from_device_to_deque(&mut bytes)?;
        }
        let frames = bytes.len() / (CH * 4);
        let mut waiting = WAITING.lock().unwrap();
        for _ in 0..frames {
            let mut sum = 0.0;
            for _ in 0..CH {
                let b: Vec<u8> = bytes.drain(..4).collect();
                sum += f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            waiting.push_back(sum / CH as f32);
        }
        let extra = waiting.len().saturating_sub(MAX_WAITING);
        waiting.drain(..extra);
    }
    Ok(())
}

/// What is shared right now: the window, its capture and the frame on it.
struct Sharing {
    target: HWND,
    frame: Frame,
    _capture: Capture,
}

thread_local! {
    static SHARING: RefCell<Option<Sharing>> = const { RefCell::new(None) };
}

pub fn start() {
    std::thread::spawn(|| unsafe {
        THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSW { lpfnWndProc: Some(frame_proc), hInstance: instance.into(), lpszClassName: w!("AudioFXShareFrame"), ..Default::default() };
        RegisterClassW(&class);
        let Ok(_hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(instance.into()), 0) else { return };
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_TOGGLE => toggle(POINT { x: msg.wParam.0 as i32, y: msg.lParam.0 as i32 }),
                WM_STOP => end(),
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    });
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && BUTTON_ON.load(Ordering::Relaxed) {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let button = (info.mouseData >> 16) as u16;
        let message = wparam.0 as u32;
        if button == XBUTTON1 && (message == WM_XBUTTONDOWN || message == WM_XBUTTONUP) {
            if message == WM_XBUTTONDOWN {
                let _ = PostThreadMessageW(THREAD.load(Ordering::Relaxed), WM_TOGGLE, WPARAM(info.pt.x as usize), LPARAM(info.pt.y as isize));
            }
            // swallowed, so the app under the cursor doesn't also go back a page
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}


fn toggle(at: POINT) {
    if SHARING.with(|s| s.borrow().is_some()) {
        end();
        return;
    }
    let target = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    let pid = sound_pid(target);
    if pid == 0 || pid == std::process::id() || SKIP_CLASSES.contains(&class_name(target).as_str()) {
        return;
    }
    PROBLEM.lock().unwrap().clear();
    let Some(frame) = Frame::open(target) else { return };
    *CURRENT.lock().unwrap() = Some(app_name(pid));
    let sharing = Sharing { target, frame, _capture: Capture::start(pid) };
    SHARING.with(|s| *s.borrow_mut() = Some(sharing));
}

fn end() {
    // dropping it stops the capture and closes the frame
    SHARING.with(|s| s.borrow_mut().take());
    *CURRENT.lock().unwrap() = None;
}

/// The process that plays the window's sound. Store apps like Media Player sit inside a frame
/// window owned by ApplicationFrameHost, the app itself owns the CoreWindow child.
fn sound_pid(window: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    if class_name(window) == STORE_FRAME_CLASS {
        if let Ok(app) = unsafe { FindWindowExW(Some(window), None, STORE_APP_CLASS, PCWSTR::null()) } {
            unsafe { GetWindowThreadProcessId(app, Some(&mut pid)) };
        }
    }
    pid
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// "Spotify" for Spotify.exe.
fn app_name(pid: u32) -> String {
    program_name(pid).unwrap_or_else(|| "App".into())
}

/// "Spotify" for Spotify.exe. None when the process can't be looked at, e.g. one running as admin.
pub fn program_name(pid: u32) -> Option<String> {
    let path = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok().and_then(|process| {
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
            let _ = CloseHandle(process);
            ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
        })
    };
    let stem = std::path::Path::new(&path?).file_stem()?.to_string_lossy().into_owned();
    let mut chars = stem.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect())
}

fn window_rect(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // the visible edges: the plain window rect includes an invisible resize border
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut rect as *mut _ as *mut c_void, size_of::<RECT>() as u32).ok()? };
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

/// The red frame: a click-through window over the shared one, drawn with real transparency.
struct Frame {
    hwnd: HWND,
    image: Option<Image>,
    started: Instant,
}

impl Frame {
    fn open(target: HWND) -> Option<Self> {
        let rect = window_rect(target)?;
        unsafe {
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let instance = GetModuleHandleW(None).ok()?;
            let hwnd = CreateWindowExW(style, w!("AudioFXShareFrame"), w!("AudioFX share"), WS_POPUP, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, None, None, Some(instance.into()), None).ok()?;
            // for the user only, a stream or a screenshot shouldn't show it
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            SetTimer(Some(hwnd), TIMER, TIMER_MS, None);
            let mut frame = Frame { hwnd, image: None, started: Instant::now() };
            frame.follow(target);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(frame)
        }
    }

    /// Moves onto the target, redraws when its size changed, pulses.
    fn follow(&mut self, target: HWND) {
        unsafe {
            if IsIconic(target).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                return;
            }
            let Some(rect) = window_rect(target) else { return };
            let size = SIZE { cx: rect.right - rect.left, cy: rect.bottom - rect.top };
            if self.image.as_ref().map_or(true, |i| i.size.cx != size.cx || i.size.cy != size.cy) {
                self.image = Image::draw(size);
            }
            let Some(image) = &self.image else { return };
            let phase = self.started.elapsed().as_secs_f32() / PULSE_SECONDS * std::f32::consts::TAU;
            let alpha = (255.0 * (0.78 + 0.22 * phase.cos())) as u8;
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
            let at = POINT { x: rect.left, y: rect.top };
            let _ = UpdateLayeredWindow(self.hwnd, None, Some(&at), Some(&size), Some(image.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn frame_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_TIMER {
        let gone = SHARING.with(|s| match s.borrow_mut().as_mut() {
            Some(sharing) if sharing.frame.hwnd == hwnd => {
                if IsWindow(Some(sharing.target)).as_bool() {
                    let target = sharing.target;
                    sharing.frame.follow(target);
                    false
                } else {
                    true
                }
            }
            _ => false,
        });
        if gone {
            end();
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// A premultiplied BGRA picture held in a memory DC, ready for UpdateLayeredWindow.
struct Image {
    dc: HDC,
    bitmap: HBITMAP,
    size: SIZE,
}

impl Image {
    fn new(size: SIZE) -> Option<(Self, &'static mut [u32])> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                // negative: rows from the top
                biHeight: -size.cy,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            SelectObject(dc, bitmap.into());
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size.cx * size.cy) as usize);
            Some((Image { dc, bitmap, size }, pixels))
        }
    }

    fn draw(size: SIZE) -> Option<Self> {
        let (image, pixels) = Image::new(size)?;
        pixels.fill(0);
        let (w, h) = (size.cx, size.cy);
        for y in 0..h {
            let edge_y = y.min(h - 1 - y);
            if edge_y >= GLOW {
                // only the left and right glow on these rows
                for x in (0..GLOW.min(w)).chain((w - GLOW).max(0)..w) {
                    put(pixels, w, x, y, edge_alpha(x.min(w - 1 - x)), RED);
                }
                continue;
            }
            for x in 0..w {
                put(pixels, w, x, y, edge_alpha(edge_y.min(x.min(w - 1 - x))), RED);
            }
        }
        label(pixels, size);
        Some(image)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

fn edge_alpha(distance: i32) -> f32 {
    if distance < BORDER {
        1.0
    } else if distance < GLOW {
        let t = 1.0 - distance as f32 / GLOW as f32;
        GLOW_ALPHA * t * t
    } else {
        0.0
    }
}

/// Lays `color` at `alpha` over what is already there.
fn put(pixels: &mut [u32], width: i32, x: i32, y: i32, alpha: f32, color: [f32; 3]) {
    if alpha <= 0.0 {
        return;
    }
    let i = (y * width + x) as usize;
    let old = pixels[i];
    let keep = 1.0 - alpha;
    let channel = |shift: u32, new: f32| ((((old >> shift) & 0xff) as f32) * keep + new * alpha).round() as u32;
    pixels[i] = channel(24, 255.0) << 24 | channel(16, color[0]) << 16 | channel(8, color[1]) << 8 | channel(0, color[2]);
}

/// "ROUTING AUDIO" at the top middle, with a dark outline so it reads on anything.
fn label(pixels: &mut [u32], size: SIZE) {
    let (tw, th) = (LABEL_SIZE * 12, LABEL_SIZE * 2);
    let Some(coverage) = text_coverage(tw, th) else { return };
    let at = |x: i32, y: i32| coverage[(y.clamp(0, th - 1) * tw + x.clamp(0, tw - 1)) as usize];
    let left = (size.cx - tw) / 2;
    for y in 0..th {
        for x in 0..tw {
            let (px, py) = (left + x, LABEL_TOP + y);
            if px < 0 || px >= size.cx || py >= size.cy {
                continue;
            }
            let mut outline = 0.0f32;
            for dy in -OUTLINE..=OUTLINE {
                for dx in -OUTLINE..=OUTLINE {
                    if dx * dx + dy * dy <= OUTLINE * OUTLINE {
                        outline = outline.max(at(x + dx, y + dy));
                    }
                }
            }
            put(pixels, size.cx, px, py, outline * 0.85, [12.0, 0.0, 0.0]);
            put(pixels, size.cx, px, py, at(x, y), TEXT_RED);
        }
    }
}

/// How much of each pixel the label covers, 0 to 1. GDI only draws opaque text, so it is
/// drawn white on black and the brightness is used.
fn text_coverage(w: i32, h: i32) -> Option<Vec<f32>> {
    let (image, pixels) = Image::new(SIZE { cx: w, cy: h })?;
    pixels.fill(0);
    unsafe {
        let font = CreateFontW(-LABEL_SIZE, 0, 0, 0, FW_HEAVY.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Segoe UI"));
        let old = SelectObject(image.dc, font.into());
        SetTextColor(image.dc, COLORREF(0x00ff_ffff));
        SetBkMode(image.dc, TRANSPARENT);
        // a little letter spacing, like the Linux one
        SetTextCharacterExtra(image.dc, 3);
        let mut text: Vec<u16> = LABEL.encode_utf16().collect();
        let mut rect = RECT { left: 0, top: 0, right: w, bottom: h };
        DrawTextW(image.dc, &mut text, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        SelectObject(image.dc, old);
        let _ = DeleteObject(font.into());
        let _ = GdiFlush();
    }
    Some(pixels.iter().map(|p| ((p >> 16) & 0xff) as f32 / 255.0).collect())
}

