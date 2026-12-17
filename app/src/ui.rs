//! The window, laid out the way the voice travels: mics on the left, the sound of the mic being
//! edited in the middle, where everything plays on the right.
use crate::engine::{self, Shared};
use crate::state::{self, Presets, Settings, Take};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, PopupCloseBehavior, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use micfx_dsp::{to_db, Biquad, Kind, Params};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

mod files;
mod help;
mod plugins;
mod report;
use help::Overlay;
use plugins::Tile;

const BG: Color32 = Color32::from_rgb(17, 18, 20);
const CARD: Color32 = Color32::from_rgb(24, 25, 29);
const CARD_HOVER: Color32 = Color32::from_rgb(32, 34, 39);
const PICKED: Color32 = Color32::from_rgb(22, 32, 27);
const LINE: Color32 = Color32::from_rgb(36, 38, 43);
const FAINT: Color32 = Color32::from_rgb(58, 60, 66);
const TEXT: Color32 = Color32::from_rgb(236, 237, 238);
const MUTED: Color32 = Color32::from_rgb(154, 157, 164);
const DIM: Color32 = Color32::from_rgb(125, 128, 136);
const ACCENT: Color32 = Color32::from_rgb(94, 230, 168);
const ACCENT_BG: Color32 = Color32::from_rgb(31, 58, 46);
const AMBER: Color32 = Color32::from_rgb(245, 165, 36);
const HOT: Color32 = Color32::from_rgb(255, 107, 94);
const STAR: Color32 = Color32::from_rgb(245, 196, 81);
const RADIUS: u8 = 12;

const MIC_PANEL_WIDTH: f32 = 292.0;
const OUTPUT_PANEL_WIDTH: f32 = 316.0;
// below this the effect tiles go in two rows of three
const WIDE_TILES_WIDTH: f32 = 600.0;
const WIDE_COLUMNS: usize = 6;
const NARROW_COLUMNS: usize = 3;
const TILE_GAP: f32 = 8.0;
const METER_FLOOR: f32 = -60.0;
// the level readout shows a number down to here
const HEARD_FLOOR: f32 = -90.0;
// redraws while a meter moves, while still, and while the window is in the tray. the slow ones
// still have to run: device changes are picked up in tick
const MOVING_FRAME: Duration = Duration::from_millis(33);
const STILL_FRAME: Duration = Duration::from_millis(500);
const HIDDEN_FRAME: Duration = Duration::from_secs(1);
// speech peaks should land in here
const TARGET_LOW: f32 = -18.0;
const TARGET_HIGH: f32 = -6.0;
const TOO_LOUD: f32 = -3.0;
const MIC_VOLUME: RangeInclusive<f32> = -24.0..=12.0;
const TAKES_SHOWN: usize = 6;

const SHAPES: [(Kind, &str); 6] = [
    (Kind::HighPass, "Low cut"),
    (Kind::LowShelf, "Low shelf"),
    (Kind::Peaking, "Bell"),
    (Kind::Notch, "Notch"),
    (Kind::HighShelf, "High shelf"),
    (Kind::LowPass, "High cut"),
];
const BAND_COLORS: [Color32; 6] = [
    Color32::from_rgb(232, 150, 96),
    Color32::from_rgb(196, 214, 98),
    Color32::from_rgb(110, 214, 150),
    Color32::from_rgb(104, 178, 232),
    Color32::from_rgb(160, 132, 236),
    Color32::from_rgb(232, 120, 196),
];

#[cfg(windows)]
const START_ON_LOGIN: &str = "Start with Windows";
#[cfg(not(windows))]
const START_ON_LOGIN: &str = "Start when I log in";
#[cfg(windows)]
const SPEAKERS_HINT: &str = "Everything on your PC plays on every ticked speaker. The star is the Windows default.";
#[cfg(not(windows))]
const SPEAKERS_HINT: &str = "Hear myself plays on every ticked speaker. The star is the default speaker.";

fn virtual_mic_hint() -> String {
    format!("In Discord or OBS, choose \"{}\" as your microphone", engine::VIRTUAL_MIC)
}

/// The effects in the order the voice goes through them.
#[derive(Clone, Copy, PartialEq)]
enum Effect {
    Denoise,
    Gate,
    Eq,
    Voice,
    Compressor,
    DeEsser,
    Radio,
    Echo,
    Reverb,
    Limiter,
}

/// The effects that keep a voice clear, in the order it goes through them.
const CLEAN_UP: [Effect; 6] = [Effect::Denoise, Effect::Gate, Effect::Eq, Effect::Compressor, Effect::DeEsser, Effect::Limiter];
/// The ones that change how the voice sounds. They run after the clean-up, before the limiter.
const VOICE_EFFECTS: [Effect; 4] = [Effect::Voice, Effect::Radio, Effect::Echo, Effect::Reverb];

/// A ready-made voice: pitch and formant in semitones, tune and metal in percent.
struct Character {
    name: &'static str,
    hint: &'static str,
    pitch: f32,
    formant: f32,
    tune: f32,
    metal: f32,
}

const CHARACTERS: [Character; 5] = [
    Character { name: "Deep", hint: "Lower and bigger", pitch: -4.0, formant: -3.0, tune: 0.0, metal: 0.0 },
    Character { name: "Monster", hint: "Way down, a bit of grit", pitch: -9.0, formant: -5.0, tune: 0.0, metal: 15.0 },
    Character { name: "Chipmunk", hint: "High and tiny", pitch: 7.0, formant: 5.0, tune: 0.0, metal: 0.0 },
    Character { name: "Robot", hint: "Flat robotic notes and a metal ring", pitch: 0.0, formant: 0.0, tune: 100.0, metal: 70.0 },
    Character { name: "AI core", hint: "Cold, auto-tuned computer voice", pitch: 2.0, formant: 2.5, tune: 100.0, metal: 35.0 },
];

impl Effect {
    fn name(self) -> &'static str {
        match self {
            Effect::Denoise => "Denoise",
            Effect::Gate => "Gate",
            Effect::Eq => "EQ",
            Effect::Voice => "Voice",
            Effect::Compressor => "Compressor",
            Effect::DeEsser => "De-esser",
            Effect::Radio => "Radio",
            Effect::Echo => "Echo",
            Effect::Reverb => "Reverb",
            Effect::Limiter => "Limiter",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Effect::Denoise => "Removes fans, hiss and keyboard noise",
            Effect::Gate => "Mutes the mic between sentences",
            Effect::Eq => "Shapes how the voice sounds",
            Effect::Voice => "Changes pitch and character, from deep to robotic",
            Effect::Radio => "Sounds like a walkie-talkie or an old phone",
            Effect::Echo => "Repeats the voice after a short wait",
            Effect::Reverb => "Puts the voice in a room or a hall",
            Effect::Compressor => "Evens out loud and quiet speech",
            Effect::DeEsser => "Tames harsh S and SH sounds",
            Effect::Limiter => "Keeps loud peaks from clipping",
        }
    }

    fn switch(self, p: &mut Params) -> &mut bool {
        match self {
            Effect::Denoise => &mut p.denoise_on,
            Effect::Gate => &mut p.gate_on,
            Effect::Eq => &mut p.eq_on,
            Effect::Voice => &mut p.voice_on,
            Effect::Radio => &mut p.radio_on,
            Effect::Echo => &mut p.echo_on,
            Effect::Reverb => &mut p.reverb_on,
            Effect::Compressor => &mut p.comp_on,
            Effect::DeEsser => &mut p.deess_on,
            Effect::Limiter => &mut p.limit_on,
        }
    }

    /// The one number a tile shows.
    fn summary(self, p: &Params) -> String {
        match self {
            Effect::Denoise => format!("{:.0} %", p.denoise_strength),
            Effect::Gate => format!("{:.0} dB", p.gate_threshold),
            Effect::Eq => if p.advanced() { "Advanced" } else { "Simple" }.to_string(),
            Effect::Voice if p.voice_tune >= 50.0 => format!("{:+.0} st tuned", p.voice_pitch),
            Effect::Voice => format!("{:+.0} st", p.voice_pitch),
            Effect::Radio => format!("{:.1}-{:.1} kHz", p.radio_low / 1000.0, p.radio_high / 1000.0),
            Effect::Echo => format!("{:.0} ms", p.echo_time),
            Effect::Reverb => format!("{:.0} % room", p.reverb_size),
            Effect::Compressor => format!("{:.1}:1", p.comp_ratio),
            Effect::DeEsser => format!("{:.1} kHz", p.deess_freq / 1000.0),
            Effect::Limiter => format!("{:.1} dB", p.limit_ceiling),
        }
    }

    fn reset(self, p: &mut Params) {
        let d = Params::default();
        match self {
            Effect::Denoise => p.denoise_strength = d.denoise_strength,
            Effect::Gate => (p.gate_threshold, p.gate_hold) = (d.gate_threshold, d.gate_hold),
            Effect::Eq => {}
            Effect::Voice => (p.voice_pitch, p.voice_formant, p.voice_tune, p.voice_metal) = (d.voice_pitch, d.voice_formant, d.voice_tune, d.voice_metal),
            Effect::Radio => (p.radio_low, p.radio_high, p.radio_drive) = (d.radio_low, d.radio_high, d.radio_drive),
            Effect::Echo => (p.echo_time, p.echo_feedback, p.echo_mix) = (d.echo_time, d.echo_feedback, d.echo_mix),
            Effect::Reverb => (p.reverb_size, p.reverb_mix) = (d.reverb_size, d.reverb_mix),
            Effect::Compressor => (p.comp_threshold, p.comp_ratio, p.comp_makeup) = (d.comp_threshold, d.comp_ratio, d.comp_makeup),
            Effect::DeEsser => (p.deess_threshold, p.deess_freq) = (d.deess_threshold, d.deess_freq),
            Effect::Limiter => p.limit_ceiling = d.limit_ceiling,
        }
    }
}

enum MicClick {
    Edit,
    Remove,
}

#[derive(Default)]
struct SpeakerClick {
    toggled: bool,
    starred: bool,
}

pub struct App {
    shared: Arc<Shared>,
    settings: Settings,
    saved: Settings,
    last_save: Instant,
    presets: Presets,
    takes: Vec<Take>,
    inputs: Vec<String>,
    outputs: Vec<String>,
    window_apps: Vec<String>,
    devices_at: Instant,
    in_db: f32,
    out_db: f32,
    held_db: f32,
    mic_db: BTreeMap<String, f32>,
    effect: Effect,
    naming: Option<String>,
    selected_band: Option<usize>,
    playing: Option<(String, Arc<AtomicBool>)>,
    record_started: Option<Instant>,
    logo: egui::TextureHandle,
    overlay: Option<Overlay>,
    cable_found: bool,
    cable: crate::setup::CableSetup,
    updater: crate::update::Updater,
    /// The newest version the update screen has already opened for by itself.
    announced: String,
    plugin_host: crate::plugins::Host,
    plugins_synced: bool,
    /// The folder picker for takes, while it is open.
    folder_pick: Option<std::sync::mpsc::Receiver<Option<std::path::PathBuf>>>,
    takes_folder_problem: String,
    plugin_search: String,
    file_job: Option<std::sync::mpsc::Receiver<files::FileDone>>,
    /// What the last file save or open did, and whether it went wrong.
    file_note: (String, bool),
    /// Waiting for the key or mouse button that becomes the share key.
    share_key_wait: bool,
    report: report::ReportForm,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Shared>) -> Self {
        style(&cc.egui_ctx);
        let logo = logo(&cc.egui_ctx);
        let settings = shared.settings.lock().unwrap().clone();
        let cable_found = crate::cable::installed();
        App {
            overlay: (!settings.setup_done || !cable_found).then_some(Overlay::Setup),
            cable_found,
            cable: crate::setup::CableSetup::new(),
            updater: crate::update::Updater::new(),
            announced: String::new(),
            plugin_host: crate::plugins::Host::new(),
            plugins_synced: false,
            folder_pick: None,
            takes_folder_problem: String::new(),
            plugin_search: String::new(),
            file_job: None,
            file_note: (String::new(), false),
            share_key_wait: false,
            report: report::ReportForm::default(),
            shared,
            saved: settings.clone(),
            settings,
            last_save: Instant::now(),
            presets: state::load_presets(),
            takes: state::load_takes(),
            inputs: engine::inputs(),
            outputs: engine::outputs(),
            window_apps: window_apps(),
            devices_at: Instant::now(),
            in_db: -120.0,
            out_db: -120.0,
            held_db: -120.0,
            mic_db: BTreeMap::new(),
            effect: Effect::Eq,
            naming: None,
            selected_band: None,
            playing: None,
            record_started: None,
            logo,
        }
    }

    fn next_frame(&self) -> Duration {
        if !crate::system::window_shown() {
            return HIDDEN_FRAME;
        }
        let moving = self.overlay.is_some()
            || self.plugin_host.editors_open()
            || self.out_db > METER_FLOOR
            || self.held_db > HEARD_FLOOR
            || self.mic_db.values().any(|&db| db > METER_FLOOR)
            || self.playing.is_some()
            || self.share_key_wait
            || self.shared.recording.load(Ordering::Relaxed);
        if moving { MOVING_FRAME } else { STILL_FRAME }
    }

    fn tick(&mut self) {
        self.announce_update();
        let fall = |old: f32, new: f32| new.max(old - 1.5);
        self.in_db = fall(self.in_db, to_db(Shared::take_peak(&self.shared.in_peak)));
        self.out_db = fall(self.out_db, to_db(Shared::take_peak(&self.shared.out_peak)));
        self.held_db = self.out_db.max(self.held_db - 0.35);
        let peaks = self.shared.take_mic_peaks();
        for level in self.mic_db.values_mut() {
            *level -= 1.5;
        }
        for (name, peak) in peaks {
            let level = self.mic_db.entry(name).or_insert(-120.0);
            *level = level.max(to_db(peak));
        }
        if self.devices_at.elapsed() > Duration::from_secs(3) {
            self.devices_at = Instant::now();
            let inputs = engine::inputs();
            if inputs != self.inputs {
                // a live mic that was missing may be back, the audio thread looks again
                self.inputs = inputs;
                self.shared.version.fetch_add(1, Ordering::Release);
            }
            self.outputs = engine::outputs();
            self.window_apps = window_apps();
            self.cable_found = crate::cable::installed();
        }
        if let Some(take) = self.shared.take_done.lock().unwrap().take() {
            self.takes.insert(0, take);
            state::save_takes(&self.takes);
        }
        if !self.shared.recording.load(Ordering::Relaxed) {
            self.record_started = None;
        }
        if self.playing.as_ref().map_or(false, |(_, done)| done.load(Ordering::Relaxed)) {
            self.playing = None;
        }
    }

    // hands changes to the audio thread at once, writes the file at most a few times a second
    fn commit(&mut self, before: &Settings) {
        if self.settings == *before {
            if self.settings != self.saved && self.last_save.elapsed() > Duration::from_millis(400) {
                self.settings.save();
                self.saved = self.settings.clone();
            }
            return;
        }
        // a mic switch brings its own preset along and gain or gate aren't part of one, neither is an edit
        if !self.settings.params.same_tone(&before.params) && self.settings.preset == before.preset && self.settings.input == before.input {
            self.settings.preset.clear();
        }
        *self.shared.settings.lock().unwrap() = self.settings.clone();
        self.shared.version.fetch_add(1, Ordering::Release);
        self.sync_plugins();
        if self.settings.autostart != before.autostart {
            crate::system::set_autostart(self.settings.autostart);
        }
        if self.settings.share_button != before.share_button || self.settings.share_key != before.share_key {
            set_share_key(self.settings.share_button, self.settings.share_key);
        }
        #[cfg(not(windows))]
        if self.settings.main_output() != before.main_output() {
            crate::pulse::set_default_speaker(self.settings.main_output());
        }
        self.last_save = Instant::now();
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // the close button sends it to the tray, Quit lives in the tray menu
        if ctx.input(|i| i.viewport().close_requested()) && crate::system::hide_to_tray() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        self.tick();
        let before = self.settings.clone();
        self.plugin_tick();
        self.takes_folder_picked();
        self.file_tick(ctx);
        let panel = |x: i8, y: i8| egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(x, y));
        egui::TopBottomPanel::top("header").exact_height(60.0).frame(panel(20, 0)).show(ctx, |ui| self.header(ui));
        egui::SidePanel::left("mics").exact_width(MIC_PANEL_WIDTH).resizable(false).frame(panel(16, 20)).show(ctx, |ui| {
            egui::ScrollArea::vertical().id_salt("mics").auto_shrink([false, false]).show(ui, |ui| self.mics_panel(ui));
        });
        egui::SidePanel::right("outputs").exact_width(OUTPUT_PANEL_WIDTH).resizable(false).frame(panel(16, 20)).show(ctx, |ui| {
            egui::ScrollArea::vertical().id_salt("outputs").auto_shrink([false, false]).show(ui, |ui| self.outputs_panel(ui));
        });
        egui::CentralPanel::default().frame(panel(24, 20)).show(ctx, |ui| {
            egui::ScrollArea::vertical().id_salt("sound").auto_shrink([false, false]).show(ui, |ui| self.sound_panel(ui));
        });
        self.overlays(ctx);
        self.take_share_key(ctx);
        self.commit(&before);
        ctx.request_repaint_after(self.next_frame());
    }
}

impl App {
    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(Vec2::splat(26.0)));
            ui.label(RichText::new("AudioFX").size(17.0).strong().color(TEXT));
            ui.add_space(8.0);
            self.status_pill(ui);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                toggle(ui, &mut self.settings.enabled, true).on_hover_text("Turns AudioFX off, nothing reaches the cable then");
                ui.add_space(4.0);
                self.settings_menu(ui);
                self.help_button(ui);
                self.update_pill(ui);
                if let Some(app) = sharing() {
                    ui.add_space(8.0);
                    if share_pill(ui, &app).on_hover_text(format!("{} shares the app under the cursor. Click to stop.", share_key_label(self.settings.share_key))).clicked() {
                        stop_sharing();
                    }
                }
            });
        });
    }

    /// "Live" when all is well, otherwise the first problem. The details are in the hover.
    fn status_pill(&self, ui: &mut Ui) {
        let running = self.shared.running.load(Ordering::Relaxed);
        let status = self.shared.status.lock().unwrap().clone();
        let problems: Vec<String> = [self.shared.speaker_status.lock().unwrap().clone(), share_problem(), music_problem()].into_iter().filter(|p| !p.is_empty()).collect();
        let (text, color) = if let Some(problem) = problems.first() {
            (problem.clone(), HOT)
        } else if !self.settings.enabled {
            ("Off".to_string(), MUTED)
        } else if running {
            ("Live".to_string(), ACCENT)
        } else {
            (status.clone(), AMBER)
        };
        let mut hover = vec![status];
        hover.extend(problems);
        hover.push(virtual_mic_hint());
        pill(ui, &text, color).on_hover_text(hover.join("\n\n"));
    }

    #[cfg(windows)]
    fn share_key_row(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Share key").size(13.5).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = if self.share_key_wait { "Press a key or mouse button".to_string() } else { share_key_label(self.settings.share_key) };
                let hover = "Click, then press the key, key combo or mouse button that shares the app under the cursor. Escape cancels.";
                if ui.button(RichText::new(text).size(12.5)).on_hover_text(hover).clicked() && !self.share_key_wait {
                    crate::share::listen();
                    self.share_key_wait = true;
                }
            });
        });
    }

    #[cfg(windows)]
    fn take_share_key(&mut self, ctx: &egui::Context) {
        if self.share_key_wait && crate::share::listening() {
            let pressed = ctx.input(|i| i.events.iter().find_map(|e| match e {
                egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } => Some((physical_key.unwrap_or(*key), *modifiers)),
                _ => None,
            }));
            match pressed {
                Some((egui::Key::Escape, _)) => crate::share::hear(None),
                Some((key, modifiers)) => {
                    if let Some(code) = virtual_key(key) {
                        crate::share::hear(Some(state::ShareKey { code, modifiers: hotkey_modifiers(modifiers) }));
                    }
                }
                None => {}
            }
        }
        if self.share_key_wait && !crate::share::listening() {
            self.share_key_wait = false;
            if let Some(key) = crate::share::heard() {
                self.settings.share_key = key;
            }
        }
    }

    #[cfg(not(windows))]
    fn take_share_key(&mut self, _ctx: &egui::Context) {}

    fn settings_menu(&mut self, ui: &mut Ui) {
        let response = menu_icon_button(ui).on_hover_text("Settings");
        let id = ui.make_persistent_id("settings_menu");
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        egui::popup_below_widget(ui, id, &response, PopupCloseBehavior::CloseOnClickOutside, |ui| {
            ui.set_min_width(280.0);
            let s = &mut self.settings;
            menu_toggle(ui, START_ON_LOGIN, &mut s.autostart);
            #[cfg(windows)]
            {
                menu_toggle(ui, "Share apps with a hotkey", &mut s.share_button);
                self.share_key_row(ui);
            }
            ui.add_space(4.0);
            if link(ui, "Open the takes folder", TEXT) {
                crate::system::open_folder(&state::takes_dir());
            }
            ui.add_space(4.0);
            self.takes_folder_row(ui);
            ui.add_space(4.0);
            if link(ui, "Report a problem", TEXT) {
                self.open_report();
            }
            ui.add_space(4.0);
            if link(ui, &format!("Version {}, check for updates", crate::update::current_version()), TEXT) {
                self.updater.check();
                self.overlay = Some(Overlay::Update);
            }
        });
    }

    fn takes_folder_row(&mut self, ui: &mut Ui) {
        let folder = state::takes_dir();
        ui.label(RichText::new("Takes are saved in").size(12.0).color(FAINT));
        let path = folder.display().to_string();
        ui.add(egui::Label::new(RichText::new(&path).size(12.0).color(MUTED)).truncate()).on_hover_text(&path);
        ui.horizontal(|ui| {
            if self.folder_pick.is_some() {
                ui.label(RichText::new("Picking a folder...").size(12.5).color(MUTED));
            } else if link(ui, "Change folder", TEXT) {
                let (send, receive) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = send.send(crate::system::pick_folder(&folder));
                });
                self.folder_pick = Some(receive);
            }
            if !self.settings.takes_folder.is_empty() {
                ui.add_space(10.0);
                if link(ui, "Back to the default", TEXT) {
                    self.use_takes_folder(String::new());
                }
            }
        });
        if !self.takes_folder_problem.is_empty() {
            ui.label(RichText::new(&self.takes_folder_problem).size(12.0).color(HOT));
        }
    }

    fn takes_folder_picked(&mut self) {
        let Some(receive) = &self.folder_pick else { return };
        match receive.try_recv() {
            Ok(Some(folder)) => {
                self.folder_pick = None;
                self.use_takes_folder(folder.display().to_string());
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => self.folder_pick = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Moves the takes over and saves new ones there. Empty for the default folder.
    fn use_takes_folder(&mut self, folder: String) {
        let files: Vec<String> = self.takes.iter().map(|t| t.file.clone()).collect();
        match state::set_takes_folder(&folder, &files) {
            Ok(()) => {
                self.settings.takes_folder = folder;
                self.takes_folder_problem.clear();
            }
            Err(problem) => self.takes_folder_problem = problem,
        }
    }

    fn mics_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            section_label(ui, "MICS");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} live", self.settings.live_mics.len())).size(12.0).color(MUTED))
                    .on_hover_text("Every live mic is mixed into your voice. Click a mic to change its sound.");
            });
        });
        ui.add_space(10.0);
        let mut edit = None;
        let mut remove = None;
        for name in self.settings.mics.clone() {
            match self.mic_card(ui, &name) {
                Some(MicClick::Edit) => edit = Some(name),
                Some(MicClick::Remove) => remove = Some(name),
                None => {}
            }
            ui.add_space(8.0);
        }
        if let Some(name) = edit {
            self.settings.switch_mic(&name);
        }
        if let Some(name) = remove {
            self.settings.remove_mic(&name);
        }
        self.add_mic_button(ui);
    }

    /// Click to edit its sound, Live puts it in the mix, the slider sets how loud it is in there.
    fn mic_card(&mut self, ui: &mut Ui, name: &str) -> Option<MicClick> {
        let editing = name == self.settings.input;
        let connected = name.is_empty() || self.inputs.iter().any(|i| i == name);
        let live = self.settings.is_live(name);
        let level = if live { self.mic_db.get(name).copied().unwrap_or(-120.0) } else { -120.0 };
        let mut click = None;
        egui::Frame::new()
            .fill(if editing { PICKED } else { CARD })
            .stroke(Stroke::new(1.0f32, if editing { ACCENT } else { LINE }))
            .corner_radius(CornerRadius::same(RADIUS))
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                let painter = ui.painter().clone();
                let fade = if connected { 1.0 } else { 0.45 };
                let icon = Rect::from_min_size(rect.min, Vec2::splat(32.0));
                painter.rect_filled(icon, 9, LINE);
                mic_glyph(&painter, icon.center(), if live && connected { ACCENT } else { DIM });
                let names = painter.with_clip_rect(rect.with_max_x(rect.right() - 22.0));
                names.text(rect.min + vec2(44.0, 0.0), Align2::LEFT_TOP, short_name(name), FontId::proportional(14.5), TEXT.gamma_multiply(fade));
                let under = if connected { self.settings.mic_preset(name) } else { "Not connected".into() };
                names.text(rect.min + vec2(44.0, 19.0), Align2::LEFT_TOP, under, FontId::proportional(12.0), MUTED);
                level_bar(&painter, Rect::from_min_size(pos2(rect.left(), rect.bottom() - 6.0), vec2(rect.width(), 6.0)), level);

                let mut removed = false;
                if !editing && response.hovered() {
                    let x = Rect::from_center_size(rect.right_top() + vec2(-8.0, 8.0), Vec2::splat(16.0));
                    let over = ui.rect_contains_pointer(x);
                    cross(&painter, x.center(), 3.5, if over { HOT } else { MUTED });
                    removed = over && response.clicked();
                }
                if removed {
                    click = Some(MicClick::Remove);
                } else if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !editing {
                    click = Some(MicClick::Edit);
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let hint = if live { "Take out of the mix" } else { "Put in the mix" };
                    if live_pill(ui, live).on_hover_text(hint).clicked() {
                        self.settings.set_live(name, !live);
                    }
                    if live {
                        let mut volume = self.settings.mic_volume(name);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_sized([52.0, 20.0], egui::Label::new(RichText::new(format!("{volume:+.0} dB")).font(FontId::monospace(11.5)).color(MUTED)).halign(Align::Max));
                            if plain_slider(ui, &mut volume, MIC_VOLUME, 0.5, true) {
                                self.settings.mic_volumes.insert(name.to_string(), volume);
                            }
                        });
                    }
                });
            });
        click
    }

    fn add_mic_button(&mut self, ui: &mut Ui) {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        let ink = if response.hovered() { TEXT } else { MUTED };
        dashed_rect(ui.painter(), rect, if response.hovered() { MUTED } else { FAINT });
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "+   Add mic", FontId::proportional(13.0), ink);
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        let id = ui.make_persistent_id("add_mic");
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        egui::popup_below_widget(ui, id, &response, PopupCloseBehavior::CloseOnClickOutside, |ui| {
            ui.set_min_width(rect.width());
            let candidates: Vec<String> = std::iter::once(String::new()).chain(self.inputs.iter().cloned()).filter(|n| !self.settings.mics.contains(n)).collect();
            if candidates.is_empty() {
                ui.label(RichText::new("Every connected mic is added").color(MUTED));
            }
            for name in candidates {
                let label = if name.is_empty() { "System default mic".to_string() } else { name.clone() };
                if ui.selectable_label(false, label).clicked() {
                    self.settings.switch_mic(&name);
                    self.settings.set_live(&name, true);
                    ui.memory_mut(|m| m.close_popup());
                }
            }
        });
    }

    fn sound_panel(&mut self, ui: &mut Ui) {
        let name = self.settings.input.clone();
        let connected = name.is_empty() || self.inputs.contains(&name);
        ui.horizontal(|ui| {
            ui.label(RichText::new(short_name(&name)).size(20.0).strong().color(TEXT));
            let note = if !connected { "Not connected" } else if !self.settings.is_live(&name) { "Not live, nobody hears it" } else { "" };
            if !note.is_empty() {
                ui.label(RichText::new(note).size(12.5).color(AMBER));
            }
        });
        ui.add_space(12.0);
        self.preset_row(ui);
        ui.add_space(16.0);
        self.level_card(ui);
        ui.add_space(20.0);
        self.effect_tiles(ui);
        ui.add_space(4.0);
        self.effect_detail(ui);
    }

    fn preset_row(&mut self, ui: &mut Ui) {
        let mut pick: Option<(String, Params, bool)> = None;
        let mut remove = None;
        let mut start_naming = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (name, preset) in Params::factory() {
                if chip_button(ui, name, self.settings.preset == name).on_hover_text("Built in").clicked() {
                    pick = Some((name.to_string(), preset, true));
                }
            }
            for (name, preset) in &self.presets {
                let response = chip_button(ui, name, self.settings.preset == *name).on_hover_text("Yours. Right-click to delete.");
                if response.clicked() {
                    pick = Some((name.clone(), preset.clone(), false));
                }
                response.context_menu(|ui| {
                    if ui.button("Delete").clicked() {
                        remove = Some(name.clone());
                        ui.close_menu();
                    }
                });
            }
            if self.naming.is_none() && round_add_button(ui).on_hover_text("Save the current sound as a preset").clicked() {
                start_naming = true;
            }
            self.files_button(ui);
        });
        if start_naming {
            self.naming = Some(String::new());
        }
        self.preset_name_field(ui);
        self.file_note(ui);
        if let Some((name, preset, factory)) = pick {
            if factory {
                self.settings.params.apply_factory(&preset);
            } else {
                self.settings.params.apply_preset(&preset);
            }
            self.settings.preset = name;
        }
        if let Some(name) = remove {
            self.presets.remove(&name);
            state::save_presets(&self.presets);
            if self.settings.preset == name {
                self.settings.preset.clear();
            }
        }
    }

    fn preset_name_field(&mut self, ui: &mut Ui) {
        let Some(name) = &mut self.naming else { return };
        let mut save = None;
        let mut cancel = false;
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(name).hint_text("Preset name").char_limit(24).desired_width(220.0));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Save").clicked() || enter) && !name.trim().is_empty() {
                save = Some(name.trim().to_string());
            }
            cancel = link(ui, "Cancel", TEXT) || ui.input(|i| i.key_pressed(egui::Key::Escape));
            if !field.has_focus() && name.is_empty() {
                field.request_focus();
            }
        });
        if let Some(name) = save {
            if !Params::factory().iter().any(|(n, _)| *n == name) {
                self.presets.insert(name.clone(), self.settings.params.tone());
                state::save_presets(&self.presets);
                self.settings.preset = name;
            }
            self.naming = None;
        } else if cancel {
            self.naming = None;
        }
    }

    fn level_card(&mut self, ui: &mut Ui) {
        let running = self.shared.running.load(Ordering::Relaxed);
        let heard = running && self.held_db > HEARD_FLOOR;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Level").size(13.5).strong().color(TEXT)).on_hover_text("Talk normally. Your loudest words should land in the green band.");
                ui.add_space(4.0);
                let (verdict, color) = if !heard {
                    ("", MUTED)
                } else if self.held_db > TOO_LOUD {
                    ("Too loud", HOT)
                } else if self.held_db >= TARGET_LOW {
                    ("Good", ACCENT)
                } else {
                    ("Quiet", AMBER)
                };
                let number = if heard { format!("{:.1} dB", self.held_db) } else { "--".into() };
                ui.label(RichText::new(number).font(FontId::monospace(13.0)).color(color));
                ui.label(RichText::new(verdict).size(12.5).color(color));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.takes_button(ui);
                    self.test_button(ui, running);
                });
            });
            ui.add_space(10.0);
            level_meter(ui, self.out_db, running);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_sized([40.0, 20.0], egui::Label::new(RichText::new("Gain").size(12.5).color(MUTED)).halign(Align::Min))
                    .on_hover_text("How loud the mic comes in, before any effect");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_sized([70.0, 20.0], egui::Label::new(RichText::new(format!("{:+.1} dB", self.settings.params.gain)).font(FontId::monospace(12.0)).color(MUTED)).halign(Align::Max));
                    plain_slider(ui, &mut self.settings.params.gain, -12.0..=40.0, 0.5, true);
                });
            });
        });
    }

    fn test_button(&mut self, ui: &mut Ui, running: bool) {
        let recording = self.shared.recording.load(Ordering::Relaxed);
        let text = if recording { format!("Stop  0:{:02}", self.record_started.map_or(0, |t| t.elapsed().as_secs())) } else { "Test".to_string() };
        let width = ui.fonts(|f| f.layout_no_wrap(text.clone(), FontId::proportional(12.5), TEXT).size().x) + 40.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
        let fill = if recording { Color32::from_rgb(58, 31, 28) } else if response.hovered() { CARD_HOVER } else { Color32::TRANSPARENT };
        ui.painter().rect(rect, CornerRadius::same(15), fill, Stroke::new(1.0f32, if recording { HOT } else { FAINT }), StrokeKind::Inside);
        let mark = rect.left_center() + vec2(16.0, 0.0);
        if recording {
            ui.painter().rect_filled(Rect::from_center_size(mark, Vec2::splat(8.0)), 2, HOT);
        } else {
            ui.painter().circle_filled(mark, 4.5, HOT);
        }
        ui.painter().text(rect.left_center() + vec2(28.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.5), if running { TEXT } else { DIM });
        let hint = format!("Records what others hear, up to {:.0} seconds", engine::MAX_TAKE_SECONDS);
        if response.on_hover_text(hint).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && running {
            self.shared.recording.store(!recording, Ordering::Relaxed);
            self.record_started = if recording { None } else { Some(Instant::now()) };
        }
    }

    fn takes_button(&mut self, ui: &mut Ui) {
        let text = self.takes.len().to_string();
        let width = ui.fonts(|f| f.layout_no_wrap(text.clone(), FontId::proportional(12.5), TEXT).size().x) + 36.0;
        let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
        ui.painter().rect(rect, CornerRadius::same(15), if response.hovered() { CARD_HOVER } else { Color32::TRANSPARENT }, Stroke::new(1.0f32, FAINT), StrokeKind::Inside);
        play_glyph(ui.painter(), rect.left_center() + vec2(15.0, 0.0), 4.5, MUTED);
        ui.painter().text(rect.left_center() + vec2(25.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.5), MUTED);
        let response = response.on_hover_text("Your test takes").on_hover_cursor(egui::CursorIcon::PointingHand);
        let id = ui.make_persistent_id("takes");
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        egui::popup_below_widget(ui, id, &response, PopupCloseBehavior::CloseOnClickOutside, |ui| {
            ui.set_min_width(380.0);
            self.takes_list(ui);
        });
    }

    fn takes_list(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            section_label(ui, "TAKES");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link(ui, "Open folder", TEXT) {
                    crate::system::open_folder(&state::takes_dir());
                }
            });
        });
        ui.add_space(6.0);
        if self.takes.is_empty() {
            ui.label(RichText::new("No takes yet. Press Test and say something.").size(12.5).color(MUTED));
            return;
        }
        let mut trash = None;
        // the newest few, the rest are in the folder
        for (i, take) in self.takes.iter().enumerate().take(TAKES_SHOWN) {
            let current = self.playing.as_ref().map_or(false, |(f, _)| *f == take.file);
            ui.horizontal(|ui| {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                let c = rect.center();
                ui.painter().circle(c, 15.0, if response.hovered() || current { CARD_HOVER } else { Color32::TRANSPARENT }, Stroke::new(1.0f32, if current { ACCENT } else { LINE }));
                if current {
                    ui.painter().rect_filled(Rect::from_center_size(c, Vec2::splat(9.0)), 2, ACCENT);
                } else {
                    play_glyph(ui.painter(), c + vec2(1.0, 0.0), 5.5, TEXT);
                }
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    engine::stop_playback();
                    if current {
                        self.playing = None;
                    } else {
                        let done = Arc::new(AtomicBool::new(false));
                        engine::play(&take.file, done.clone());
                        self.playing = Some((take.file.clone(), done));
                    }
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::system::clock(take.time)).size(13.5).color(TEXT));
                        chip(ui, &take.preset);
                    });
                    let (text, color) = if take.clipped > 0 { (format!("{:.1} s, {} clipped samples", take.seconds, take.clipped), HOT) } else { (format!("{:.1} s, peak {:.1} dB", take.seconds, take.peak), MUTED) };
                    ui.label(RichText::new(text).size(12.0).color(color));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if link(ui, "Trash", HOT) {
                        trash = Some(i);
                    }
                });
            });
            ui.add_space(4.0);
        }
        if let Some(i) = trash {
            let take = self.takes.remove(i);
            let _ = std::fs::remove_file(state::takes_dir().join(&take.file));
            state::save_takes(&self.takes);
        }
    }

    fn effect_tiles(&mut self, ui: &mut Ui) {
        let clean_up: Vec<Tile> = CLEAN_UP.iter().map(|&e| Tile::Effect(e)).collect();
        self.tile_section(ui, "CLEAN UP", "keeps your voice clear, click one to adjust", &clean_up);
        ui.add_space(10.0);
        let plugins = self.settings.params.plugins.iter().map(|p| Tile::Plugin(p.id));
        let voice: Vec<Tile> = VOICE_EFFECTS.iter().map(|&e| Tile::Effect(e)).chain(plugins).chain([Tile::AddPlugin]).collect();
        self.tile_section(ui, "VOICE EFFECTS", "change how you sound, for fun or for a character", &voice);
        if !self.plugin_host.problem.is_empty() {
            ui.label(RichText::new(&self.plugin_host.problem).size(12.5).color(HOT));
        }
    }

    fn tile_section(&mut self, ui: &mut Ui, title: &str, hint: &str, tiles: &[Tile]) {
        ui.horizontal(|ui| {
            section_label(ui, title);
            ui.label(RichText::new(hint).size(12.0).color(DIM));
        });
        ui.add_space(8.0);
        let columns = if ui.available_width() >= WIDE_TILES_WIDTH { WIDE_COLUMNS } else { NARROW_COLUMNS };
        let width = (ui.available_width() - TILE_GAP * (columns - 1) as f32) / columns as f32;
        for row in tiles.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = TILE_GAP;
                for tile in row {
                    match *tile {
                        Tile::Effect(effect) => self.effect_tile(ui, effect, width),
                        Tile::Plugin(id) => self.plugin_tile(ui, id, width),
                        Tile::AddPlugin => self.add_plugin_tile(ui, width),
                    }
                }
            });
            ui.add_space(TILE_GAP);
        }
    }

    fn effect_tile(&mut self, ui: &mut Ui, effect: Effect, width: f32) {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 80.0), Sense::click());
        let switch_rect = Rect::from_min_size(rect.left_bottom() + vec2(10.0, -30.0), vec2(34.0, 20.0));
        let switch = ui.interact(switch_rect, ui.id().with(("effect", effect.name())), Sense::click());
        let p = &mut self.settings.params;
        if switch.clicked() {
            let on = effect.switch(p);
            *on = !*on;
        }
        let on = *effect.switch(p) && self.settings.enabled;
        let summary = effect.summary(p);
        let picked = self.effect == effect;
        let painter = ui.painter();
        let fill = if picked { PICKED } else if response.hovered() { CARD_HOVER } else { CARD };
        painter.rect(rect, CornerRadius::same(RADIUS), fill, Stroke::new(1.0f32, if picked { ACCENT } else { LINE }), StrokeKind::Inside);
        let clip = painter.with_clip_rect(rect.shrink(4.0));
        clip.text(rect.min + vec2(10.0, 11.0), Align2::LEFT_TOP, effect.name(), FontId::proportional(13.0), if on { TEXT } else { DIM });
        clip.text(rect.min + vec2(10.0, 30.0), Align2::LEFT_TOP, summary, FontId::monospace(11.5), if on { MUTED } else { FAINT });
        paint_switch(painter, switch_rect, ui.ctx().animate_bool_with_time(switch.id, on, 0.12), on);
        switch.on_hover_text(if on { "Turn off" } else { "Turn on" }).on_hover_cursor(egui::CursorIcon::PointingHand);
        let hover = if effect == Effect::Eq { format!("{}. Right-click to save it to a file or open one.", effect.hint()) } else { effect.hint().to_string() };
        let response = response.on_hover_text(hover).on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            self.effect = effect;
        }
        if effect == Effect::Eq {
            response.context_menu(|ui| self.eq_file_menu(ui));
        }
    }

    fn effect_detail(&mut self, ui: &mut Ui) {
        let effect = self.effect;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(effect.name()).size(15.0).strong().color(TEXT));
                ui.label(RichText::new(effect.hint()).size(12.5).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let p = &mut self.settings.params;
                    if effect == Effect::Eq {
                        let mut advanced = p.advanced();
                        segmented(ui, &mut advanced, "Simple", "Advanced");
                        p.eq_mode = if advanced { "advanced".into() } else { "simple".into() };
                    } else if link(ui, "Reset", TEXT) {
                        effect.reset(p);
                    }
                });
            });
            ui.add_space(12.0);
            let p = &mut self.settings.params;
            let on = *effect.switch(p);
            let db = |v: f32| format!("{v:.0} dB");
            match effect {
                Effect::Denoise => {
                    slider(ui, "Strength", &mut p.denoise_strength, 0.0..=95.0, 5.0, |v| format!("{v:.0} %"), on);
                }
                Effect::Gate => {
                    slider(ui, "Threshold", &mut p.gate_threshold, -70.0..=-10.0, 1.0, db, on);
                    slider(ui, "Close after", &mut p.gate_hold, 0.0..=600.0, 10.0, |v| format!("{v:.0} ms"), on);
                }
                Effect::Eq if p.advanced() => eq_graph(ui, p, &mut self.selected_band, on),
                Effect::Eq => {
                    slider(ui, "Low cut", &mut p.eq_lowcut, 40.0..=200.0, 5.0, |v| format!("{v:.0} Hz"), on);
                    for (label, value) in [("Body", &mut p.eq_body), ("Mud", &mut p.eq_mud), ("Presence", &mut p.eq_presence), ("Air", &mut p.eq_air)] {
                        slider(ui, label, value, -9.0..=9.0, 0.5, |v| format!("{v:+.1} dB"), on);
                    }
                }
                Effect::Compressor => {
                    slider(ui, "Threshold", &mut p.comp_threshold, -30.0..=0.0, 1.0, db, on);
                    slider(ui, "Ratio", &mut p.comp_ratio, 1.0..=10.0, 0.5, |v| format!("{v:.1}:1"), on);
                    slider(ui, "Makeup", &mut p.comp_makeup, 0.0..=18.0, 0.5, |v| format!("{v:+.1} dB"), on);
                }
                Effect::DeEsser => {
                    slider(ui, "Threshold", &mut p.deess_threshold, -30.0..=0.0, 1.0, db, on);
                    slider(ui, "Frequency", &mut p.deess_freq, 3000.0..=10000.0, 250.0, |v| format!("{v:.0} Hz"), on);
                }
                Effect::Limiter => {
                    slider(ui, "Ceiling", &mut p.limit_ceiling, -12.0..=0.0, 0.5, |v| format!("{v:.1} dB"), on);
                }
                Effect::Voice => voice_controls(ui, p, on),
                Effect::Radio => {
                    slider(ui, "Low edge", &mut p.radio_low, 150.0..=1200.0, 25.0, |v| format!("{v:.0} Hz"), on);
                    slider(ui, "High edge", &mut p.radio_high, 1800.0..=6000.0, 100.0, |v| format!("{v:.0} Hz"), on);
                    slider(ui, "Crunch", &mut p.radio_drive, 0.0..=100.0, 5.0, percent, on);
                }
                Effect::Echo => {
                    slider(ui, "Time", &mut p.echo_time, 40.0..=800.0, 10.0, |v| format!("{v:.0} ms"), on);
                    slider(ui, "Repeats", &mut p.echo_feedback, 0.0..=85.0, 5.0, percent, on);
                    slider(ui, "Amount", &mut p.echo_mix, 0.0..=100.0, 5.0, percent, on);
                }
                Effect::Reverb => {
                    slider(ui, "Room size", &mut p.reverb_size, 0.0..=100.0, 5.0, percent, on);
                    slider(ui, "Amount", &mut p.reverb_mix, 0.0..=100.0, 5.0, percent, on);
                }
            }
        });
    }

    fn outputs_panel(&mut self, ui: &mut Ui) {
        section_label(ui, "YOUR VOICE GOES TO");
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                dot(ui, ACCENT);
                ui.label(RichText::new(engine::VIRTUAL_MIC).size(14.0).strong().color(TEXT)).on_hover_text(virtual_mic_hint());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new("Discord, OBS").size(12.0).color(MUTED));
                });
            });
        });
        ui.add_space(20.0);
        self.speakers(ui);
        ui.add_space(18.0);
        self.hear_myself(ui);
        ui.add_space(12.0);
        // the music channel moves apps between outputs, only the Windows side can do that
        #[cfg(windows)]
        self.music_channel(ui);
    }

    /// Everything on the PC plays on every ticked speaker, the starred one becomes the Windows
    /// default. A ticked speaker that is unplugged stays on the list, it comes back by itself.
    fn speakers(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            section_label(ui, "SPEAKERS");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{} on", self.settings.outputs.len())).size(12.0).color(MUTED))
                    .on_hover_text(SPEAKERS_HINT);
            });
        });
        ui.add_space(6.0);
        let mut list = self.outputs.clone();
        list.extend(self.settings.outputs.iter().filter(|o| !self.outputs.contains(o)).cloned());
        let main = self.settings.main_output().to_string();
        let mut outputs = self.settings.outputs.clone();
        for name in &list {
            let on = outputs.contains(name);
            let click = speaker_row(ui, name, on, *name == main, self.outputs.contains(name));
            if click.toggled {
                if on {
                    outputs.retain(|o| o != name);
                } else {
                    outputs.push(name.clone());
                }
            }
            if click.starred {
                outputs.retain(|o| o != name);
                outputs.insert(0, name.clone());
            }
        }
        self.settings.outputs = outputs;
    }

    fn hear_myself(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            let s = &mut self.settings;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Hear myself").size(14.0).strong().color(TEXT)).on_hover_text("Plays on every speaker that is on. Only you hear this, Discord, OBS and recordings are not affected.");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| toggle(ui, &mut s.monitor, false));
            });
            if !s.monitor {
                return;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Volume").size(12.5).color(MUTED));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_sized([52.0, 20.0], egui::Label::new(RichText::new(format!("{:+.0} dB", s.monitor_volume)).font(FontId::monospace(12.0)).color(MUTED)).halign(Align::Max));
                    plain_slider(ui, &mut s.monitor_volume, -30.0..=12.0, 1.0, true);
                });
            });
        });
    }

    #[cfg(windows)]
    /// Apps on the list play into the music device, AudioFX plays that on the main speaker.
    fn music_channel(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            let s = &mut self.settings;
            let obs = if s.music_device.is_empty() { String::new() } else { format!(" In OBS, record \"{}\" as Music.", short_name(&s.music_device)) };
            ui.label(RichText::new("Music channel").size(14.0).strong().color(TEXT))
                .on_hover_text(format!("These apps get their own track for OBS, you still hear them on your speakers.{obs}"));
            ui.add_space(8.0);
            let main = s.main_output().to_string();
            let shown = if s.music_device.is_empty() { "Off".to_string() } else { short_name(&s.music_device) };
            egui::ComboBox::from_id_salt("music").width(ui.available_width()).selected_text(shown).show_ui(ui, |ui| {
                ui.selectable_value(&mut s.music_device, String::new(), "Off");
                for name in self.outputs.iter().filter(|n| **n != main) {
                    ui.selectable_value(&mut s.music_device, name.clone(), short_name(name));
                }
            })
            .response
            .on_hover_text("Pick an output nothing else uses");
            if s.music_device.is_empty() {
                return;
            }
            ui.add_space(10.0);
            let mut remove = None;
            if !s.music_apps.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for app in &s.music_apps {
                        if app_chip(ui, app) {
                            remove = Some(app.clone());
                        }
                    }
                });
                ui.add_space(6.0);
            }
            if let Some(app) = remove {
                s.music_apps.retain(|a| *a != app);
            }
            let mut add = None;
            egui::ComboBox::from_id_salt("music_add").width(ui.available_width()).selected_text(RichText::new("+ App").color(MUTED)).show_ui(ui, |ui| {
                for app in self.window_apps.iter().filter(|a| !s.music_apps.iter().any(|m| m.eq_ignore_ascii_case(a))) {
                    if ui.selectable_label(false, app).clicked() {
                        add = Some(app.clone());
                    }
                }
            });
            if let Some(app) = add {
                s.music_apps.push(app);
            }
        });
    }
}

#[cfg(windows)]
fn sharing() -> Option<String> {
    crate::share::current()
}
#[cfg(windows)]
fn share_problem() -> String {
    crate::share::problem()
}
#[cfg(windows)]
fn stop_sharing() {
    crate::share::stop()
}
#[cfg(windows)]
fn set_share_key(on: bool, key: state::ShareKey) {
    crate::share::set_key(on, key)
}
/// The Windows key code for a key the window saw. None for keys a hotkey can't use.
#[cfg(windows)]
fn virtual_key(key: egui::Key) -> Option<u32> {
    use egui::Key;
    let name = key.name();
    if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphanumeric()) {
        // letters and digits have their own ASCII code
        return Some(name.as_bytes()[0] as u32);
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x6F + n);
    }
    let code = match key {
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::ArrowLeft => 0x25,
        Key::ArrowUp => 0x26,
        Key::ArrowRight => 0x27,
        Key::ArrowDown => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Tab => 0x09,
        Key::Enter => 0x0D,
        Key::Backspace => 0x08,
        Key::Semicolon => 0xBA,
        Key::Equals | Key::Plus => 0xBB,
        Key::Comma => 0xBC,
        Key::Minus => 0xBD,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Backtick => 0xC0,
        Key::OpenBracket => 0xDB,
        Key::Backslash => 0xDC,
        Key::CloseBracket => 0xDD,
        Key::Quote => 0xDE,
        _ => return None,
    };
    Some(code)
}

/// MOD_ALT, MOD_CONTROL and MOD_SHIFT as RegisterHotKey wants them.
#[cfg(windows)]
fn hotkey_modifiers(modifiers: egui::Modifiers) -> u32 {
    [(modifiers.alt, 1), (modifiers.ctrl, 2), (modifiers.shift, 4)].iter().filter(|(on, _)| *on).fold(0, |all, (_, m)| all | m)
}

#[cfg(windows)]
fn share_key_label(key: state::ShareKey) -> String {
    crate::share::key_label(key)
}
#[cfg(windows)]
fn window_apps() -> Vec<String> {
    crate::music::window_apps()
}
#[cfg(windows)]
fn music_problem() -> String {
    crate::music::problem()
}
#[cfg(not(windows))]
fn window_apps() -> Vec<String> {
    Vec::new()
}
#[cfg(not(windows))]
fn music_problem() -> String {
    String::new()
}
#[cfg(not(windows))]
fn sharing() -> Option<String> {
    None
}
#[cfg(not(windows))]
fn share_problem() -> String {
    String::new()
}
#[cfg(not(windows))]
fn stop_sharing() {}
#[cfg(not(windows))]
fn set_share_key(_on: bool, _key: state::ShareKey) {}
#[cfg(not(windows))]
fn share_key_label(_key: state::ShareKey) -> String {
    String::new()
}

/// "Arctis Nova Pro Wireless" for "Headphones (Arctis Nova Pro Wireless)", but "PL3480WQ" for
/// "PL3480WQ (NVIDIA High Definition Audio)": the generic driver name would be the same for every monitor.
fn short_name(name: &str) -> String {
    if name.is_empty() {
        return "System default".into();
    }
    if let Some(driver) = name.strip_prefix("ASIO: ") {
        return driver.to_string();
    }
    match (name.find('('), name.rfind(')')) {
        (Some(open), Some(close)) if close > open + 1 => {
            let inside = &name[open + 1..close];
            if inside.contains("High Definition Audio") { name[..open].trim().to_string() } else { inside.to_string() }
        }
        _ => name.to_string(),
    }
}

fn logo(ctx: &egui::Context) -> egui::TextureHandle {
    let size = crate::system::ICON_SIZE as usize;
    ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([size, size], &crate::icon::draw(size as u32)), egui::TextureOptions::LINEAR)
}

/// Keeps the app while its window is closed. On Linux the tray closes and reopens the window
/// instead of hiding it.
#[cfg(not(windows))]
#[derive(Clone, Default)]
pub struct Kept(std::rc::Rc<std::cell::RefCell<Option<App>>>);

#[cfg(not(windows))]
impl Kept {
    pub fn open(self, cc: &eframe::CreationContext<'_>, shared: Arc<Shared>) -> Self {
        let mut slot = self.0.borrow_mut();
        match slot.as_mut() {
            // a new window comes with a new context, it needs the look and the logo again
            Some(app) => {
                style(&cc.egui_ctx);
                app.logo = logo(&cc.egui_ctx);
            }
            None => *slot = Some(App::new(cc, shared)),
        }
        drop(slot);
        self
    }
}

#[cfg(not(windows))]
impl eframe::App for Kept {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(app) = self.0.borrow_mut().as_mut() {
            app.update(ctx, frame);
        }
    }
}

fn style(ctx: &egui::Context) {
    // always dark, whatever Windows is set to: everything here is drawn for a dark background
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = CARD;
    style.visuals.window_stroke = Stroke::new(1.0f32, LINE);
    style.visuals.extreme_bg_color = BG;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.selection.bg_fill = ACCENT_BG;
    style.visuals.selection.stroke = Stroke::new(1.0f32, ACCENT);
    for w in [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active, &mut style.visuals.widgets.open, &mut style.visuals.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(9);
    }
    style.visuals.widgets.inactive.bg_fill = BG;
    style.visuals.widgets.inactive.weak_bg_fill = BG;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0f32, FAINT);
    style.visuals.widgets.hovered.weak_bg_fill = CARD_HOVER;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0f32, MUTED);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, LINE);
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.scroll.bar_width = 8.0;
    for (_, font) in style.text_styles.iter_mut() {
        font.size = (font.size * 1.08).round();
    }
    ctx.set_style(style);
}

fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let font = FontId::proportional(13.0);
    let shown = if text.chars().count() > 48 { format!("{}...", text.chars().take(45).collect::<String>()) } else { text.to_string() };
    let width = ui.fonts(|f| f.layout_no_wrap(shown.clone(), font.clone(), color).size().x) + 34.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    ui.painter().rect_filled(rect, 15, color.gamma_multiply(0.12));
    ui.painter().circle_filled(rect.left_center() + vec2(14.0, 0.0), 4.0, color);
    ui.painter().text(rect.left_center() + vec2(24.0, 0.0), Align2::LEFT_CENTER, shown, font, color);
    response
}

/// The amber "Sharing Spotify" pill in the header.
fn share_pill(ui: &mut Ui, app: &str) -> Response {
    let text = format!("Sharing {app}");
    let width = ui.fonts(|f| f.layout_no_wrap(text.clone(), FontId::proportional(13.0), STAR).size().x) + 50.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let fill = if response.hovered() { Color32::from_rgb(46, 40, 22) } else { Color32::from_rgb(30, 27, 18) };
    ui.painter().rect(rect, CornerRadius::same(15), fill, Stroke::new(1.0f32, Color32::from_rgb(58, 51, 32)), StrokeKind::Inside);
    ui.painter().text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(13.0), STAR);
    cross(ui.painter(), rect.right_center() - vec2(16.0, 0.0), 3.5, STAR);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn menu_icon_button(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 10, CARD_HOVER);
    }
    for dy in [-5.0, 0.0, 5.0] {
        let y = rect.center().y + dy;
        ui.painter().line_segment([pos2(rect.center().x - 7.0, y), pos2(rect.center().x + 7.0, y)], Stroke::new(1.8f32, MUTED));
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn menu_toggle(ui: &mut Ui, text: &str, on: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).size(13.5).color(TEXT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| toggle(ui, on, false));
    });
}

fn mic_glyph(painter: &egui::Painter, c: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.8f32, color);
    painter.rect_stroke(Rect::from_center_size(c - vec2(0.0, 2.5), vec2(6.0, 10.0)), 3, stroke, StrokeKind::Middle);
    let arc: Vec<egui::Pos2> = (0..=12).map(|i| {
        let a = std::f32::consts::PI * i as f32 / 12.0;
        c + vec2(-6.0 * a.cos(), 6.0 * a.sin() - 3.0)
    }).collect();
    painter.add(egui::Shape::line(arc, stroke));
    painter.line_segment([c + vec2(0.0, 3.0), c + vec2(0.0, 6.5)], stroke);
}

fn play_glyph(painter: &egui::Painter, c: egui::Pos2, size: f32, color: Color32) {
    painter.add(egui::Shape::convex_polygon(vec![c + vec2(-size * 0.7, -size), c + vec2(size, 0.0), c + vec2(-size * 0.7, size)], color, Stroke::NONE));
}

fn cross(painter: &egui::Painter, c: egui::Pos2, half: f32, color: Color32) {
    let ink = Stroke::new(1.5f32, color);
    painter.line_segment([c + vec2(-half, -half), c + vec2(half, half)], ink);
    painter.line_segment([c + vec2(-half, half), c + vec2(half, -half)], ink);
}

fn level_x(rect: Rect, level_db: f32) -> f32 {
    rect.left() + ((level_db - METER_FLOOR) / -METER_FLOOR).clamp(0.0, 1.0) * rect.width()
}

fn level_bar(painter: &egui::Painter, rect: Rect, level_db: f32) {
    painter.rect_filled(rect, 3, LINE);
    let fill = rect.with_max_x(level_x(rect, level_db));
    if fill.width() > 1.0 {
        painter.rect_filled(fill, 3, if level_db > TOO_LOUD { HOT } else { ACCENT });
    }
}

/// The edited mic's level over the band speech peaks should land in.
fn level_meter(ui: &mut Ui, level_db: f32, live: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 6, LINE);
    painter.rect_filled(Rect::from_x_y_ranges(level_x(rect, TARGET_LOW)..=level_x(rect, TARGET_HIGH), rect.y_range()), 0, ACCENT_BG);
    let fill = Rect::from_min_max(pos2(rect.left(), rect.top() + 5.0), pos2(level_x(rect, if live { level_db } else { METER_FLOOR }), rect.bottom() - 5.0));
    if fill.width() > 1.0 {
        painter.rect_filled(fill, 3, if level_db > TOO_LOUD { HOT } else { ACCENT });
    }
}

fn dashed_rect(painter: &egui::Painter, rect: Rect, color: Color32) {
    let r = rect.shrink(0.5);
    let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    painter.extend(egui::Shape::dashed_line(&corners, Stroke::new(1.0f32, color), 5.0, 4.0));
}

fn chip_button(ui: &mut Ui, text: &str, active: bool) -> Response {
    let font = FontId::proportional(13.0);
    let width = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font.clone(), TEXT).size().x) + 28.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    let (fill, stroke, ink) = if active {
        (ACCENT, ACCENT, BG)
    } else if response.hovered() {
        (CARD_HOVER, MUTED, TEXT)
    } else {
        (Color32::TRANSPARENT, FAINT, TEXT)
    };
    ui.painter().rect(rect, CornerRadius::same(16), fill, Stroke::new(1.0f32, stroke), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, ink);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn round_add_button(ui: &mut Ui) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    let ink = if response.hovered() { TEXT } else { MUTED };
    ui.painter().circle_stroke(rect.center(), 15.5, Stroke::new(1.0f32, if response.hovered() { MUTED } else { FAINT }));
    ui.painter().line_segment([rect.center() - vec2(5.0, 0.0), rect.center() + vec2(5.0, 0.0)], Stroke::new(1.5f32, ink));
    ui.painter().line_segment([rect.center() - vec2(0.0, 5.0), rect.center() + vec2(0.0, 5.0)], Stroke::new(1.5f32, ink));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn live_pill(ui: &mut Ui, live: bool) -> Response {
    let text = if live { "Live" } else { "Off" };
    let (rect, response) = ui.allocate_exact_size(vec2(48.0, 26.0), Sense::click());
    let (fill, ink) = if live { (ACCENT_BG, ACCENT) } else if response.hovered() { (CARD_HOVER, TEXT) } else { (Color32::TRANSPARENT, MUTED) };
    ui.painter().rect(rect, CornerRadius::same(13), fill, Stroke::new(1.0f32, FAINT), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), ink);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A whole row toggles the speaker, the star on the right makes it the default.
fn speaker_row(ui: &mut Ui, name: &str, on: bool, main: bool, connected: bool) -> SpeakerClick {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let star_rect = Rect::from_center_size(rect.right_center() - vec2(16.0, 0.0), Vec2::splat(28.0));
    let star = ui.interact(star_rect, ui.id().with(("star", name)), Sense::click());
    let painter = ui.painter();
    if response.hovered() || star.hovered() {
        painter.rect_filled(rect, 10, CARD_HOVER);
    }
    let check = Rect::from_center_size(rect.left_center() + vec2(20.0, 0.0), Vec2::splat(18.0));
    if on {
        painter.rect_filled(check, 5, ACCENT);
        let c = check.center();
        painter.add(egui::Shape::line(vec![c + vec2(-4.0, 0.0), c + vec2(-1.0, 3.0), c + vec2(4.5, -3.5)], Stroke::new(2.0f32, BG)));
    } else {
        painter.rect_stroke(check, 5, Stroke::new(1.5f32, FAINT), StrokeKind::Inside);
    }
    let label = if connected { short_name(name) } else { format!("{}  (not connected)", short_name(name)) };
    let clip = painter.with_clip_rect(rect.with_max_x(star_rect.left()));
    clip.text(rect.left_center() + vec2(40.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(13.5), if on && connected { TEXT } else { MUTED });
    star_glyph(painter, star_rect.center(), if main { Some(STAR) } else { None });
    let starred = star.on_hover_text(if main { "Default speaker" } else { "Make this the default speaker" }).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    let toggled = response.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    SpeakerClick { toggled, starred }
}

fn star_glyph(painter: &egui::Painter, c: egui::Pos2, filled: Option<Color32>) {
    let points: Vec<egui::Pos2> = (0..10).map(|i| {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 5.0;
        let r = if i % 2 == 0 { 7.5 } else { 3.3 };
        c + vec2(r * a.cos(), r * a.sin())
    }).collect();
    match filled {
        Some(color) => {
            // the star isn't convex, so it is drawn as triangles around its middle
            for i in 0..10 {
                painter.add(egui::Shape::convex_polygon(vec![c, points[i], points[(i + 1) % 10]], color, Stroke::NONE));
            }
        }
        None => {
            painter.add(egui::Shape::closed_line(points, Stroke::new(1.4f32, FAINT)));
        }
    }
}

#[cfg(windows)]
/// True when its remove cross was clicked.
fn app_chip(ui: &mut Ui, app: &str) -> bool {
    let font = FontId::proportional(12.5);
    let width = ui.fonts(|f| f.layout_no_wrap(app.to_string(), font.clone(), TEXT).size().x) + 38.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    ui.painter().rect_filled(rect, 14, LINE);
    ui.painter().text(rect.left_center() + vec2(11.0, 0.0), Align2::LEFT_CENTER, app, font, TEXT);
    cross(ui.painter(), rect.right_center() - vec2(13.0, 0.0), 3.0, if response.hovered() { HOT } else { MUTED });
    response.on_hover_text("Remove").on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0f32, LINE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(16, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

fn link(ui: &mut Ui, text: &str, hover: Color32) -> bool {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.5), MUTED);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    let color = if response.hovered() { hover } else { MUTED };
    ui.painter().galley_with_override_text_color(rect.min, galley, color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn section_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).strong().color(MUTED).extra_letter_spacing(1.4));
}

fn chip(ui: &mut Ui, text: &str) {
    egui::Frame::new().stroke(Stroke::new(1.0f32, LINE)).corner_radius(CornerRadius::same(9)).inner_margin(Margin::symmetric(7, 1)).show(ui, |ui| {
        ui.label(RichText::new(text).size(11.0).color(MUTED));
    });
}

fn paint_switch(painter: &egui::Painter, rect: Rect, t: f32, on: bool) {
    let track = Color32::from_rgb(egui::lerp(51.0..=94.0, t) as u8, egui::lerp(53.0..=230.0, t) as u8, egui::lerp(59.0..=168.0, t) as u8);
    painter.rect_filled(rect, CornerRadius::same((rect.height() / 2.0) as u8), track);
    let r = rect.height() / 2.0 - 3.0;
    let x = egui::lerp((rect.left() + r + 3.0)..=(rect.right() - r - 3.0), t);
    painter.circle_filled(pos2(x, rect.center().y), r, if on { BG } else { MUTED });
}

fn toggle(ui: &mut Ui, on: &mut bool, large: bool) -> Response {
    let size = if large { vec2(50.0, 28.0) } else { vec2(40.0, 24.0) };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    paint_switch(ui.painter(), rect, t, *on);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn segmented(ui: &mut Ui, second: &mut bool, a: &str, b: &str) {
    // laid out right to left by the caller, so the second option goes first
    for (label, value) in [(b, true), (a, false)] {
        let active = *second == value;
        let text = RichText::new(label).size(12.5).color(if active { BG } else { MUTED });
        let button = egui::Button::new(text).fill(if active { ACCENT } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0f32, if active { ACCENT } else { FAINT }));
        if ui.add(button).clicked() {
            *second = value;
        }
    }
}

fn plain_slider(ui: &mut Ui, value: &mut f32, range: RangeInclusive<f32>, step: f32, enabled: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let (lo, hi) = (*range.start(), *range.end());
    let mut changed = false;
    if enabled {
        if let Some(p) = response.interact_pointer_pos() {
            let t = ((p.x - rect.left() - 8.0) / (rect.width() - 16.0)).clamp(0.0, 1.0);
            let next = ((lo + t * (hi - lo)) / step).round() * step;
            changed = next != *value;
            *value = next;
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll != 0.0 && ui.input(|i| i.modifiers.shift) {
                *value = (*value + step * scroll.signum()).clamp(lo, hi);
                changed = true;
            }
        }
    }
    let t = ((*value - lo) / (hi - lo)).clamp(0.0, 1.0);
    let y = rect.center().y;
    let (x0, x1) = (rect.left() + 8.0, rect.right() - 8.0);
    let x = egui::lerp(x0..=x1, t);
    let fade = if enabled { 1.0 } else { 0.4 };
    ui.painter().line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(4.0f32, FAINT.gamma_multiply(fade)));
    ui.painter().line_segment([pos2(x0, y), pos2(x, y)], Stroke::new(4.0f32, ACCENT.gamma_multiply(fade)));
    let grab = if response.dragged() || response.hovered() && enabled { 8.5 } else { 7.0 };
    ui.painter().circle(pos2(x, y), grab, TEXT.gamma_multiply(fade), Stroke::new(2.5f32, BG));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

fn percent(v: f32) -> String {
    format!("{v:.0} %")
}

/// Ready-made characters on top, the four knobs under them.
fn voice_controls(ui: &mut Ui, p: &mut Params, on: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for c in &CHARACTERS {
            let active = p.voice_on && (p.voice_pitch, p.voice_formant, p.voice_tune, p.voice_metal) == (c.pitch, c.formant, c.tune, c.metal);
            if chip_button(ui, c.name, active).on_hover_text(c.hint).clicked() {
                (p.voice_pitch, p.voice_formant, p.voice_tune, p.voice_metal) = (c.pitch, c.formant, c.tune, c.metal);
                p.voice_on = true;
            }
        }
    });
    ui.add_space(10.0);
    let semitones = |v: f32| format!("{v:+.1} st");
    slider(ui, "Pitch", &mut p.voice_pitch, -12.0..=12.0, 0.5, semitones, on);
    slider(ui, "Formant", &mut p.voice_formant, -6.0..=6.0, 0.5, semitones, on);
    slider(ui, "Tune", &mut p.voice_tune, 0.0..=100.0, 5.0, percent, on);
    slider(ui, "Metal", &mut p.voice_metal, 0.0..=100.0, 5.0, percent, on);
}

fn slider(ui: &mut Ui, label: &str, value: &mut f32, range: RangeInclusive<f32>, step: f32, show: impl Fn(f32) -> String, enabled: bool) -> bool {
    let mut changed = false;
    let fade = if enabled { 1.0 } else { 0.4 };
    ui.horizontal(|ui| {
        ui.set_height(32.0);
        ui.add_sized([96.0, 20.0], egui::Label::new(RichText::new(label).size(13.5).color(TEXT.gamma_multiply(fade))).halign(Align::Min));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = RichText::new(show(*value)).font(FontId::monospace(12.5)).color(MUTED.gamma_multiply(fade));
            ui.add_sized([70.0, 20.0], egui::Label::new(text).halign(Align::Max));
            changed = plain_slider(ui, value, range, step, enabled);
        });
    });
    changed
}

fn curve_db(bands: &[(Kind, f32, f32, f32)], freq: f32) -> f32 {
    bands.iter().map(|&(kind, f, g, q)| Biquad::response(kind, f, g, q, freq)).sum()
}

fn draw_curve(painter: &egui::Painter, rect: Rect, bands: &[(Kind, f32, f32, f32)], color: Color32, width: f32, fill: bool) {
    let x_to_f = |x: f32| 20.0 * 1000f32.powf((x - rect.left()) / rect.width());
    let y_of = |g: f32| (rect.center().y - g / 15.0 * rect.height() / 2.0).clamp(rect.top(), rect.bottom());
    let points: Vec<egui::Pos2> = (0..=(rect.width() as usize / 2)).map(|i| {
        let x = rect.left() + i as f32 * 2.0;
        pos2(x, y_of(curve_db(bands, x_to_f(x))))
    }).collect();
    if fill {
        for pair in points.windows(2) {
            let zero = rect.center().y;
            painter.add(egui::Shape::convex_polygon(vec![pos2(pair[0].x, zero), pair[0], pair[1], pos2(pair[1].x, zero)], color.gamma_multiply(0.16), Stroke::NONE));
        }
    }
    painter.add(egui::Shape::line(points, Stroke::new(width, color)));
}

fn eq_graph(ui: &mut Ui, p: &mut Params, selected: &mut Option<usize>, on: bool) {
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 250.0), Sense::hover());
    let rect = Rect::from_min_max(outer.min, pos2(outer.right() - 30.0, outer.bottom() - 20.0));
    let painter = ui.painter().clone();
    let f_to_x = |f: f32| rect.left() + (f / 20.0).log(1000.0) * rect.width();
    let x_to_f = |x: f32| 20.0 * 1000f32.powf(((x - rect.left()) / rect.width()).clamp(0.0, 1.0));
    let g_to_y = |g: f32| rect.center().y - g / 15.0 * rect.height() / 2.0;
    let y_to_g = |y: f32| (rect.center().y - y) / (rect.height() / 2.0) * 15.0;

    for (freq, label) in [(50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"), (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k")] {
        let x = f_to_x(freq);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0f32, LINE));
        painter.text(pos2(x, outer.bottom()), Align2::CENTER_BOTTOM, label, FontId::proportional(11.0), MUTED);
    }
    for gain in [-12.0, -6.0, 6.0, 12.0f32] {
        let y = g_to_y(gain);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0f32, LINE));
        painter.text(pos2(outer.right(), y), Align2::RIGHT_CENTER, format!("{gain:+.0}"), FontId::proportional(11.0), MUTED);
    }
    painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0f32, FAINT));
    draw_curve(&painter.with_clip_rect(rect), rect, &p.bands(), if on { ACCENT } else { MUTED }, 2.0, on);

    let bands = p.bands();
    for (i, &(kind, freq, gain, q)) in bands.iter().enumerate() {
        let at = pos2(f_to_x(freq), g_to_y(if kind.has_gain() { gain } else { 0.0 }));
        let response = ui.interact(Rect::from_center_size(at, Vec2::splat(26.0)), ui.id().with(("band", i)), Sense::click_and_drag());
        if response.dragged() || response.clicked() {
            *selected = Some(i);
        }
        let mut next = (freq, gain, q);
        if let (true, Some(pointer)) = (response.dragged(), response.interact_pointer_pos()) {
            next.0 = x_to_f(pointer.x).clamp(20.0, 18000.0).round();
            if kind.has_gain() {
                next.1 = (y_to_g(pointer.y) * 2.0).round().clamp(-24.0, 24.0) / 2.0;
            }
        }
        if response.hovered() || response.dragged() {
            // take the wheel away from the page while the pointer is on a point, otherwise the
            // whole window scrolls instead. One step per notch, the smoothed tail is dropped too
            let scroll = ui.input_mut(|i| {
                let notch = i.raw_scroll_delta.y;
                i.raw_scroll_delta = Vec2::ZERO;
                i.smooth_scroll_delta = Vec2::ZERO;
                notch
            });
            if scroll != 0.0 && kind.has_width() {
                *selected = Some(i);
                next.2 = ((q * if scroll > 0.0 { 1.15 } else { 1.0 / 1.15 }).clamp(0.3, 8.0) * 100.0).round() / 100.0;
            }
        }
        p.set_band(i, next.0, next.1, next.2);
        response.context_menu(|ui| {
            *selected = Some(i);
            for (shape, name) in SHAPES {
                if ui.selectable_label(p.eq_shapes[i] == shape, name).clicked() {
                    p.eq_shapes[i] = shape;
                    ui.close_menu();
                }
            }
        });
        let hot = response.hovered() || response.dragged() || *selected == Some(i);
        painter.circle(at, if hot { 8.5 } else { 7.0 }, BAND_COLORS[i].gamma_multiply(if on { 1.0 } else { 0.45 }), Stroke::new(2.0f32, if hot { TEXT } else { CARD }));
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    ui.add_space(4.0);
    let Some(i) = *selected else {
        ui.label(RichText::new("Drag the points, scroll on one to set its width, click one to change its shape").size(12.5).color(MUTED));
        return;
    };
    let (kind, freq, gain, q) = p.bands()[i];
    let mut parts = vec![shape_name(kind).to_string(), format!("{freq:.0} Hz")];
    if kind.has_gain() {
        parts.push(format!("{gain:+.1} dB"));
    }
    if kind.has_width() {
        parts.push(format!("Q {q:.2}"));
    }
    ui.label(RichText::new(parts.join("   \u{00B7}   ")).size(12.5).color(BAND_COLORS[i]));
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (shape, name) in SHAPES {
            if chip_button(ui, name, kind == shape).clicked() {
                p.eq_shapes[i] = shape;
            }
        }
    });
}

fn shape_name(kind: Kind) -> &'static str {
    SHAPES.iter().find(|(shape, _)| *shape == kind).map_or("Bell", |(_, name)| name)
}
