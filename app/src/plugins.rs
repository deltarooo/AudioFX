//! VST3 plugins in a mic's chain, after the built-in effects. Plugins are loaded on the window
//! thread, which VST3 wants for everything but processing, and run on the audio thread through
//! the rack. Each plugin's editor gets a small window of its own.
use base64::Engine;
use micfx_dsp::PluginSlot;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vst3_host::plugin::ControlLink;
use vst3_host::prelude::{Plugin, Vst3Host};

const RATE: f64 = 48000.0;
// the most samples handed over at once, longer blocks are split by the host
const MAX_BLOCK: usize = 1024;
// plugins that never say they changed still get their state saved this often while open
const SAVE_EVERY: Duration = Duration::from_secs(3);

pub type Instance = Arc<Mutex<Plugin>>;

/// Which mic a plugin belongs to and which of its slots.
pub type Key = (String, u32);

struct Loaded {
    plugin: Instance,
    link: Option<ControlLink>,
    path: String,
    /// The state the settings hold, as last loaded into or saved from the plugin.
    state: String,
}

/// The running plugins, shared with the audio thread. Only the window thread changes it.
#[derive(Default)]
pub struct Rack {
    loaded: Mutex<BTreeMap<Key, Loaded>>,
    generation: AtomicU64,
}

impl Rack {
    /// Changes whenever a plugin is loaded or dropped, so the audio thread knows to look again.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The switched-on plugins of one mic, in chain order.
    pub fn chain(&self, mic: &str, slots: &[PluginSlot]) -> Vec<Instance> {
        let loaded = self.loaded.lock().unwrap();
        slots.iter().filter(|s| s.on).filter_map(|s| loaded.get(&(mic.to_string(), s.id))).map(|l| l.plugin.clone()).collect()
    }

    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::Release);
    }
}

/// Runs one plugin over a mono block on the audio thread. Plugins get the voice on both sides
/// of a stereo pair and the left side comes back.
pub struct Runner {
    plugin: Instance,
    buffers: vst3_host::audio::AudioBuffers,
}

impl Runner {
    pub fn new(plugin: Instance) -> Self {
        let mut buffers = vst3_host::audio::AudioBuffers::new(2, 2, MAX_BLOCK, RATE);
        buffers.inputs.iter_mut().chain(buffers.outputs.iter_mut()).for_each(Vec::clear);
        Runner { plugin, buffers }
    }

    pub fn process(&mut self, block: &mut [f32]) {
        // the window thread holds the plugin for a moment when it saves its state, the voice
        // goes through untouched for that block rather than waiting
        let Ok(mut plugin) = self.plugin.try_lock() else { return };
        for channel in self.buffers.inputs.iter_mut() {
            channel.clear();
            channel.extend_from_slice(block);
        }
        for channel in self.buffers.outputs.iter_mut() {
            channel.clear();
            channel.resize(block.len(), 0.0);
        }
        if plugin.process_audio(&mut self.buffers).is_ok() {
            block.copy_from_slice(&self.buffers.outputs[0]);
        }
    }
}

/// A VST3 found in one of the usual folders.
#[derive(Clone)]
pub struct Available {
    pub name: String,
    pub path: PathBuf,
}

fn plugin_folders() -> Vec<PathBuf> {
    let mut folders = vst3_host::discovery::scan_standard_paths();
    // the per-user folder from the VST3 spec
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        folders.push(PathBuf::from(local).join(r"Programs\Common\VST3"));
    }
    folders
}

/// Bundles by name only: loading each one to ask would run every plugin's code at start.
fn find_plugins() -> Vec<Available> {
    let mut found = Vec::new();
    let mut folders = plugin_folders();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("vst3")) {
                let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                found.push(Available { name, path });
            } else if path.is_dir() {
                folders.push(path);
            }
        }
    }
    found.sort_by_key(|a| a.name.to_lowercase());
    found.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    found
}

pub fn decode(state: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(state).unwrap_or_default()
}

fn encode(state: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(state)
}

/// The window thread's side: loads and drops plugins and owns their editor windows.
pub struct Host {
    vst: Option<Vst3Host>,
    available: Arc<Mutex<Vec<Available>>>,
    editors: BTreeMap<Key, editor::Window>,
    /// Removed plugins the audio thread may still be running. VST3 wants them shut down on this
    /// thread, so they wait here until nothing else holds them.
    retired: Vec<Loaded>,
    saved_at: Instant,
    /// Why the last plugin that failed didn't load, for the window to show.
    pub problem: String,
}

impl Host {
    pub fn new() -> Self {
        let available = Arc::new(Mutex::new(Vec::new()));
        let filled = available.clone();
        std::thread::spawn(move || *filled.lock().unwrap() = find_plugins());
        let vst = Vst3Host::builder().sample_rate(RATE).block_size(MAX_BLOCK).input_channels(2).output_channels(2).with_process_isolation(false).build().ok();
        Host { vst, available, editors: BTreeMap::new(), retired: Vec::new(), saved_at: Instant::now(), problem: String::new() }
    }

    pub fn available(&self) -> Vec<Available> {
        self.available.lock().unwrap().clone()
    }

    pub fn rescan(&self) {
        let filled = self.available.clone();
        std::thread::spawn(move || *filled.lock().unwrap() = find_plugins());
    }

    fn load(&mut self, slot: &PluginSlot) -> Result<Plugin, String> {
        let vst = self.vst.as_mut().ok_or("The plugin host couldn't start.")?;
        let mut plugin = if slot.class_id.is_empty() { vst.load_plugin(&slot.path) } else { vst.load_plugin_class(&slot.path, &slot.class_id) }.map_err(|e| e.to_string())?;
        let state = decode(&slot.state);
        if !state.is_empty() {
            let _ = plugin.load_state(&state);
        }
        plugin.start_processing().map_err(|e| e.to_string())?;
        Ok(plugin)
    }

    /// Loads a new plugin for a mic and gives back its slot, ready to go into the settings.
    pub fn add(&mut self, rack: &Rack, mic: &str, path: &PathBuf, id: u32) -> Option<PluginSlot> {
        let mut slot = PluginSlot { id, path: path.display().to_string(), on: true, ..Default::default() };
        match self.load(&slot) {
            Ok(plugin) => {
                slot.class_id = plugin.info().uid.clone();
                slot.name = plugin.info().name.clone();
                let link = plugin.control_link();
                rack.loaded.lock().unwrap().insert((mic.to_string(), id), Loaded { plugin: Arc::new(Mutex::new(plugin)), link, path: slot.path.clone(), state: String::new() });
                rack.changed();
                self.problem.clear();
                Some(slot)
            }
            Err(error) => {
                self.problem = format!("{} didn't load: {error}", path.file_stem().unwrap_or_default().to_string_lossy());
                None
            }
        }
    }

    /// Brings the rack in line with the live mics' chains: loads what is missing, hands new
    /// state to plugins whose preset changed, and drops what nothing uses any more.
    pub fn sync(&mut self, rack: &Rack, chains: &[(String, Vec<PluginSlot>)]) {
        let wanted: BTreeMap<Key, &PluginSlot> = chains.iter().flat_map(|(mic, slots)| slots.iter().map(move |s| ((mic.clone(), s.id), s))).collect();
        let mut changed = false;
        let stale: Vec<Key> = {
            let loaded = rack.loaded.lock().unwrap();
            loaded.iter().filter(|(key, l)| wanted.get(*key).is_none_or(|s| s.path != l.path)).map(|(key, _)| key.clone()).collect()
        };
        for key in stale {
            self.editors.remove(&key);
            self.retired.extend(rack.loaded.lock().unwrap().remove(&key));
            changed = true;
        }
        for (key, slot) in &wanted {
            let current = rack.loaded.lock().unwrap().get(key).map(|l| (l.plugin.clone(), l.state.clone()));
            match current {
                Some((plugin, state)) if state != slot.state => {
                    let _ = plugin.lock().unwrap().load_state(&decode(&slot.state));
                    if let Some(l) = rack.loaded.lock().unwrap().get_mut(key) {
                        l.state = slot.state.clone();
                    }
                }
                Some(_) => {}
                None => match self.load(slot) {
                    Ok(plugin) => {
                        let link = plugin.control_link();
                        rack.loaded.lock().unwrap().insert(key.clone(), Loaded { plugin: Arc::new(Mutex::new(plugin)), link, path: slot.path.clone(), state: slot.state.clone() });
                        changed = true;
                    }
                    // a plugin that was uninstalled stays in the chain and is skipped
                    Err(error) => self.problem = format!("{} didn't load: {error}", slot.name),
                },
            }
        }
        if changed {
            rack.changed();
        }
    }

    pub fn open_editor(&mut self, rack: &Rack, key: &Key, title: &str) {
        if let Some(window) = self.editors.get(key) {
            window.bring_forward();
            return;
        }
        let link = rack.loaded.lock().unwrap().get(key).and_then(|l| l.link.clone());
        match link.map(|link| editor::Window::open(link, title)) {
            Some(Ok(window)) => {
                self.editors.insert(key.clone(), window);
            }
            Some(Err(error)) => self.problem = format!("{title} has no window to show: {error}"),
            None => self.problem = format!("{title} isn't loaded."),
        }
    }

    pub fn editors_open(&self) -> bool {
        !self.editors.is_empty()
    }

    /// Keeps open editors running and collects plugin states that changed, for the settings.
    pub fn tick(&mut self, rack: &Rack) -> Vec<(Key, String)> {
        // the audio thread lets go once it has seen the rack change
        self.retired.retain(|l| Arc::strong_count(&l.plugin) > 1);
        let closed: Vec<Key> = self.editors.iter_mut().filter_map(|(key, window)| (!window.tick()).then(|| key.clone())).collect();
        let due = self.saved_at.elapsed() > SAVE_EVERY;
        if due {
            self.saved_at = Instant::now();
        }
        let mut loaded = rack.loaded.lock().unwrap();
        let mut changes = Vec::new();
        for (key, l) in loaded.iter_mut() {
            let dirty = l.link.as_ref().is_some_and(|link| link.take_dirty());
            let save = dirty || closed.contains(key) || (due && self.editors.contains_key(key));
            if !save {
                continue;
            }
            let Ok(state) = l.plugin.lock().unwrap().save_state() else { continue };
            let state = encode(&state);
            if state != l.state {
                l.state = state.clone();
                changes.push((key.clone(), state));
            }
        }
        drop(loaded);
        for key in closed {
            self.editors.remove(&key);
        }
        changes
    }
}

#[cfg(windows)]
mod editor {
    use std::sync::Mutex;
    use vst3_host::plugin::ControlLink;
    use vst3_host::plugin::WindowHandle;
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, LoadCursorW, RegisterClassW, SetForegroundWindow, SetWindowPos, ShowWindow, CW_USEDEFAULT,
        HWND_TOP, IDC_ARROW, SWP_NOMOVE, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE, WM_CLOSE, WNDCLASSW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    };

    const CLASS: windows::core::PCWSTR = w!("AudioFXPlugin");
    // the size is the plugin's, so the user can't drag the edges
    const STYLE: windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE = windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
    // closing only marks the window, the editor is detached before it goes
    static CLOSED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

    unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if message == WM_CLOSE {
            CLOSED.lock().unwrap().push(hwnd.0 as isize);
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn register() {
        static DONE: std::sync::Once = std::sync::Once::new();
        DONE.call_once(|| unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&class);
        });
    }

    pub struct Window {
        hwnd: HWND,
        link: ControlLink,
    }

    impl Window {
        pub fn open(link: ControlLink, title: &str) -> Result<Window, String> {
            register();
            unsafe {
                // owned by the AudioFX window, so it stays above it and leaves with it
                let owner = FindWindowW(None, w!("AudioFX")).ok();
                let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, &HSTRING::from(title), STYLE, CW_USEDEFAULT, CW_USEDEFAULT, 400, 300, owner, None, None, None).map_err(|e| e.message())?;
                let window = Window { hwnd, link };
                window.link.open_editor(WindowHandle::from_raw(hwnd.0)).map_err(|e| e.to_string())?;
                if let Some(Ok(size)) = window.link.editor_size() {
                    window.fit(size);
                }
                let _ = ShowWindow(hwnd, SW_SHOW);
                Ok(window)
            }
        }

        fn fit(&self, (width, height): (i32, i32)) {
            let mut rect = RECT { left: 0, top: 0, right: width, bottom: height };
            unsafe {
                let _ = AdjustWindowRectEx(&mut rect, STYLE, false, WINDOW_EX_STYLE(0));
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), 0, 0, rect.right - rect.left, rect.bottom - rect.top, SWP_NOMOVE | SWP_NOZORDER);
            }
        }

        pub fn bring_forward(&self) {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.hwnd);
            }
        }

        /// False once the window was closed.
        pub fn tick(&mut self) -> bool {
            if CLOSED.lock().unwrap().contains(&(self.hwnd.0 as isize)) {
                return false;
            }
            self.link.service();
            if let Some(size) = self.link.take_editor_resize_request() {
                self.fit(size);
            }
            true
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            let _ = self.link.close_editor();
            CLOSED.lock().unwrap().retain(|h| *h != self.hwnd.0 as isize);
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

#[cfg(not(windows))]
mod editor {
    use vst3_host::plugin::ControlLink;

    pub struct Window;

    impl Window {
        pub fn open(_link: ControlLink, _title: &str) -> Result<Window, String> {
            Err("plugin windows are Windows only for now".into())
        }
        pub fn bring_forward(&self) {}
        pub fn tick(&mut self) -> bool {
            false
        }
    }
}
