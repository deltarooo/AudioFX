use crate::engine::{self, Shared};
use crate::state::{self, Presets, Settings, Take};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};
use micfx_dsp::{to_db, Biquad, Kind, Params};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(15, 17, 20);
const CARD: Color32 = Color32::from_rgb(22, 25, 29);
const CARD_HOVER: Color32 = Color32::from_rgb(28, 32, 37);
const LINE: Color32 = Color32::from_rgb(40, 45, 52);
const TEXT: Color32 = Color32::from_rgb(232, 230, 226);
const MUTED: Color32 = Color32::from_rgb(138, 145, 155);
const FAINT: Color32 = Color32::from_rgb(52, 58, 66);
const ACCENT: Color32 = Color32::from_rgb(232, 182, 86);
const HOT: Color32 = Color32::from_rgb(226, 98, 86);
const RADIUS: u8 = 10;

const BAND_NAMES: [&str; 6] = ["Low cut", "Low shelf", "Bell 1", "Bell 2", "Bell 3", "High shelf"];
const BAND_COLORS: [Color32; 6] = [
    Color32::from_rgb(232, 150, 96),
    Color32::from_rgb(196, 214, 98),
    Color32::from_rgb(110, 214, 150),
    Color32::from_rgb(104, 178, 232),
    Color32::from_rgb(160, 132, 236),
    Color32::from_rgb(232, 120, 196),
];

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
    history: VecDeque<f32>,
    history_at: Instant,
    naming: Option<String>,
    selected_band: Option<usize>,
    playing: Option<(String, Arc<AtomicBool>)>,
    record_started: Option<Instant>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Shared>) -> Self {
        style(&cc.egui_ctx);
        let settings = shared.settings.lock().unwrap().clone();
        App {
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
            history: VecDeque::new(),
            history_at: Instant::now(),
            naming: None,
            selected_band: None,
            playing: None,
            record_started: None,
        }
    }

    fn tick(&mut self) {
        let fall = |old: f32, new: f32| new.max(old - 1.5);
        self.in_db = fall(self.in_db, to_db(Shared::take_peak(&self.shared.in_peak)));
        self.out_db = fall(self.out_db, to_db(Shared::take_peak(&self.shared.out_peak)));
        self.held_db = self.out_db.max(self.held_db - 0.35);
        if self.history_at.elapsed() > Duration::from_millis(60) {
            self.history_at = Instant::now();
            self.history.push_back(self.out_db);
            while self.history.len() > 140 {
                self.history.pop_front();
            }
        }
        if self.devices_at.elapsed() > Duration::from_secs(3) {
            self.devices_at = Instant::now();
            self.inputs = engine::inputs();
            self.outputs = engine::outputs();
            self.window_apps = window_apps();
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
        // a mic switch brings its own preset along, that is not an edit
        if self.settings.params != before.params && self.settings.preset == before.preset && self.settings.input == before.input {
            self.settings.preset.clear();
        }
        *self.shared.settings.lock().unwrap() = self.settings.clone();
        self.shared.version.fetch_add(1, Ordering::Release);
        if self.settings.autostart != before.autostart {
            crate::system::set_autostart(self.settings.autostart);
        }
        if self.settings.share_button != before.share_button {
            set_share_button(self.settings.share_button);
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
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(26)).show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.header(ui);
                ui.add_space(14.0);
                divider(ui);
                ui.add_space(18.0);
                let total = ui.available_width();
                let right = (total * 0.36).clamp(330.0, 420.0);
                // the two gaps the row adds on its own, and room for the scroll bar
                let left = total - right - 30.0 - 2.0 * ui.spacing().item_spacing.x - 14.0;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(left, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(left);
                        self.presets_section(ui);
                        ui.add_space(22.0);
                        self.tone_section(ui);
                        ui.add_space(22.0);
                        self.dynamics_section(ui);
                    });
                    ui.add_space(30.0);
                    ui.allocate_ui_with_layout(vec2(right, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(right);
                        self.voice_section(ui);
                        ui.add_space(22.0);
                        self.takes_section(ui);
                        ui.add_space(22.0);
                        self.headphones_section(ui);
                        ui.add_space(22.0);
                        self.music_section(ui);
                    });
                });
                ui.add_space(16.0);
                divider(ui);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    dot(ui, if self.shared.running.load(Ordering::Relaxed) { ACCENT } else { FAINT });
                    ui.label(RichText::new(self.shared.status.lock().unwrap().clone()).color(MUTED).size(12.5));
                    for problem in [self.shared.speaker_status.lock().unwrap().clone(), share_problem(), music_problem()] {
                        if !problem.is_empty() {
                            ui.add_space(10.0);
                            ui.label(RichText::new(problem).color(HOT).size(12.5));
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("In Discord or OBS, choose \"CABLE Output\" as your microphone").color(MUTED).size(12.5));
                    });
                });
            });
        });
        self.commit(&before);
        ctx.request_repaint_after(Duration::from_millis(33));
    }
}

impl App {
    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("AudioFX").size(24.0).strong().color(TEXT));
            ui.add_space(10.0);
            dot(ui, if self.shared.running.load(Ordering::Relaxed) { ACCENT } else { FAINT });
            ui.add_space(6.0);
            let mut pick = self.settings.input.clone();
            let shown = if pick.is_empty() { "System default microphone".to_string() } else { pick.clone() };
            egui::ComboBox::from_id_salt("input").width(300.0).selected_text(RichText::new(shown).color(TEXT)).show_ui(ui, |ui| {
                ui.selectable_value(&mut pick, String::new(), "System default microphone");
                for name in self.inputs.clone() {
                    ui.selectable_value(&mut pick, name.clone(), name);
                }
            });
            if pick != self.settings.input {
                self.settings.switch_mic(&pick);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                toggle(ui, &mut self.settings.enabled, true);
                ui.add_space(8.0);
                ui.label(RichText::new(if self.settings.enabled { "Processing" } else { "Off" }).color(MUTED));
                ui.add_space(18.0);
                self.speaker_picker(ui);
                if let Some(app) = sharing() {
                    ui.add_space(12.0);
                    if share_pill(ui, &app) {
                        stop_sharing();
                    }
                }
            });
        });
        if !self.settings.mics.is_empty() {
            ui.add_space(10.0);
            self.mic_buttons(ui);
        }
    }

    /// One button per mic, so switching is one click. Each keeps its own preset.
    fn mic_buttons(&mut self, ui: &mut Ui) {
        let mut switch = None;
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for name in self.settings.mics.clone() {
                let active = name == self.settings.input;
                let connected = name.is_empty() || self.inputs.contains(&name);
                let (clicked, removed) = mic_button(ui, &short_name(&name), &self.settings.mic_preset(&name), active, connected);
                if removed {
                    remove = Some(name);
                } else if clicked && !active {
                    switch = Some(name);
                }
            }
        });
        if let Some(name) = switch {
            self.settings.switch_mic(&name);
        }
        if let Some(name) = remove {
            self.settings.remove_mic(&name);
        }
    }

    /// The main speaker becomes the Windows default, ticked extras play the same sound.
    fn speaker_picker(&mut self, ui: &mut Ui) {
        let main = self.settings.main_output().to_string();
        let extras = self.settings.outputs.len().saturating_sub(1);
        let mut shown = if main.is_empty() { "Pick a speaker".to_string() } else { short_name(&main) };
        if extras > 0 {
            shown = format!("{shown}  +{extras}");
        }
        let mut outputs = self.settings.outputs.clone();
        egui::ComboBox::from_id_salt("speakers").width(250.0).selected_text(RichText::new(shown).color(TEXT)).show_ui(ui, |ui| {
            ui.set_min_width(320.0);
            ui.label(RichText::new("PLAYS EVERYTHING").size(11.0).strong().color(MUTED));
            for name in &self.outputs {
                if ui.selectable_label(*name == main, short_name(name)).clicked() {
                    outputs.retain(|o| o != name);
                    outputs.insert(0, name.clone());
                }
            }
            ui.add_space(6.0);
            ui.label(RichText::new("ALSO PLAYS ON").size(11.0).strong().color(MUTED));
            for name in self.outputs.iter().filter(|n| **n != main) {
                let mut on = outputs.contains(name);
                if ui.checkbox(&mut on, short_name(name)).changed() {
                    if on {
                        outputs.push(name.clone());
                    } else {
                        outputs.retain(|o| o != name);
                    }
                }
            }
        });
        self.settings.outputs = outputs;
    }

    fn presets_section(&mut self, ui: &mut Ui) {
        let label = if self.naming.is_some() { "Cancel" } else { "Save current..." };
        if section_title(ui, "PRESETS", Some(label)) {
            self.naming = if self.naming.is_some() { None } else { Some(String::new()) };
        }
        ui.add_space(10.0);
        let mut save = None;
        if let Some(name) = &mut self.naming {
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(name).hint_text("Preset name").char_limit(24).desired_width(ui.available_width() - 90.0));
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Save").clicked() || enter) && !name.trim().is_empty() {
                    save = Some(name.trim().to_string());
                }
                if !field.has_focus() && name.is_empty() {
                    field.request_focus();
                }
            });
            ui.add_space(10.0);
        }
        if let Some(name) = save {
            if !Params::factory().iter().any(|(n, _)| *n == name) {
                self.presets.insert(name.clone(), self.settings.params.clone());
                state::save_presets(&self.presets);
                self.settings.preset = name;
            }
            self.naming = None;
        }

        let mut pick: Option<(String, Params, bool)> = None;
        let mut remove = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            for (name, preset) in Params::factory() {
                if preset_card(ui, name, "Factory", &preset, self.settings.preset == name, false).0 {
                    pick = Some((name.to_string(), preset, true));
                }
            }
            for (name, preset) in &self.presets {
                let (clicked, removed) = preset_card(ui, name, "Saved", preset, self.settings.preset == *name, true);
                if removed {
                    remove = Some(name.clone());
                } else if clicked {
                    pick = Some((name.clone(), preset.clone(), false));
                }
            }
        });
        if let Some((name, preset, factory)) = pick {
            if factory {
                self.settings.params.apply_factory(&preset);
            } else {
                self.settings.params = preset;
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

    fn tone_section(&mut self, ui: &mut Ui) {
        section_title(ui, "TONE", None);
        ui.add_space(10.0);
        card(ui, |ui| {
            let p = &mut self.settings.params;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Equalizer").size(15.0).strong().color(TEXT));
                    let hint = if p.advanced() { "Drag the points, scroll on a bell to set its width" } else { "Shapes how the voice sounds" };
                    ui.label(RichText::new(hint).size(12.5).color(MUTED));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    toggle(ui, &mut p.eq_on, false);
                    ui.add_space(12.0);
                    let mut advanced = p.advanced();
                    segmented(ui, &mut advanced, "Simple", "Advanced");
                    p.eq_mode = if advanced { "advanced".into() } else { "simple".into() };
                });
            });
            ui.add_space(10.0);
            divider(ui);
            ui.add_space(8.0);
            let on = p.eq_on;
            if p.advanced() {
                eq_graph(ui, p, &mut self.selected_band, on);
            } else {
                slider(ui, "Low cut", "Removes rumble", &mut p.eq_lowcut, 40.0..=200.0, 5.0, |v| format!("{v:.0} Hz"), on, true);
                for (label, hint, value) in [
                    ("Body", "Low-end weight", &mut p.eq_body),
                    ("Mud", "Boxy low mids", &mut p.eq_mud),
                    ("Presence", "Clarity of speech", &mut p.eq_presence),
                    ("Air", "Top-end shine", &mut p.eq_air),
                ] {
                    slider(ui, label, hint, value, -9.0..=9.0, 0.5, |v| format!("{v:+.1} dB"), on, true);
                }
            }
        });
    }

    fn dynamics_section(&mut self, ui: &mut Ui) {
        section_title(ui, "DYNAMICS", None);
        ui.add_space(10.0);
        let d = Params::default();
        card(ui, |ui| {
            let p = &mut self.settings.params;

            if stage(ui, "Denoise", "Removes fans, hiss and keyboard noise", &mut p.denoise_on, p.denoise_strength != d.denoise_strength) {
                p.denoise_strength = d.denoise_strength;
            }
            slider(ui, "Strength", "", &mut p.denoise_strength, 0.0..=95.0, 5.0, |v| format!("{v:.0} %"), p.denoise_on, false);
            stage_gap(ui);

            if stage(ui, "Gate", "Mutes the mic between sentences", &mut p.gate_on, p.gate_threshold != d.gate_threshold) {
                p.gate_threshold = d.gate_threshold;
            }
            slider(ui, "Threshold", "", &mut p.gate_threshold, -70.0..=-10.0, 1.0, |v| format!("{v:.0} dB"), p.gate_on, false);
            stage_gap(ui);

            let changed = p.comp_threshold != d.comp_threshold || p.comp_ratio != d.comp_ratio || p.comp_makeup != d.comp_makeup;
            if stage(ui, "Compressor", "Evens out loud and quiet speech", &mut p.comp_on, changed) {
                (p.comp_threshold, p.comp_ratio, p.comp_makeup) = (d.comp_threshold, d.comp_ratio, d.comp_makeup);
            }
            slider(ui, "Threshold", "", &mut p.comp_threshold, -30.0..=0.0, 1.0, |v| format!("{v:.0} dB"), p.comp_on, false);
            slider(ui, "Ratio", "", &mut p.comp_ratio, 1.0..=10.0, 0.5, |v| format!("{v:.1}:1"), p.comp_on, false);
            slider(ui, "Makeup", "", &mut p.comp_makeup, 0.0..=18.0, 0.5, |v| format!("{v:+.1} dB"), p.comp_on, false);
            stage_gap(ui);

            if stage(ui, "De-esser", "Tames harsh S and SH sounds", &mut p.deess_on, p.deess_threshold != d.deess_threshold || p.deess_freq != d.deess_freq) {
                (p.deess_threshold, p.deess_freq) = (d.deess_threshold, d.deess_freq);
            }
            slider(ui, "Threshold", "", &mut p.deess_threshold, -30.0..=0.0, 1.0, |v| format!("{v:.0} dB"), p.deess_on, false);
            slider(ui, "Frequency", "", &mut p.deess_freq, 3000.0..=10000.0, 250.0, |v| format!("{v:.0} Hz"), p.deess_on, false);
            stage_gap(ui);

            if stage(ui, "Limiter", "Keeps loud peaks from clipping", &mut p.limit_on, p.limit_ceiling != d.limit_ceiling) {
                p.limit_ceiling = d.limit_ceiling;
            }
            slider(ui, "Ceiling", "", &mut p.limit_ceiling, -12.0..=0.0, 0.5, |v| format!("{v:.1} dB"), p.limit_on, false);
        });
    }

    fn voice_section(&mut self, ui: &mut Ui) {
        section_title(ui, "VOICE TEST", None);
        ui.add_space(10.0);
        let running = self.shared.running.load(Ordering::Relaxed);
        let live = running && self.held_db > -90.0;
        card(ui, |ui| {
            let verdict = if !running { ("Off", FAINT) } else if !live { ("Silent", FAINT) } else if self.held_db > -3.0 { ("Too hot", HOT) } else if self.held_db >= -18.0 { ("In target range", ACCENT) } else { ("Too quiet", MUTED) };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Peak").size(12.5).color(MUTED));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let number = if live { format!("{:.1}", self.held_db) } else { "--.-".into() };
                        ui.label(RichText::new(number).font(FontId::monospace(34.0)).color(TEXT));
                        ui.label(RichText::new("dBFS").size(12.5).color(MUTED));
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.label(RichText::new(verdict.0).size(13.0).strong().color(if verdict.1 == HOT { HOT } else { TEXT }));
                    dot(ui, verdict.1);
                });
            });
            ui.add_space(8.0);
            history_plot(ui, &self.history);
            ui.add_space(10.0);
            meter(ui, "IN", self.in_db, running);
            ui.add_space(4.0);
            meter(ui, "OUT", self.out_db, running);
        });
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Input gain").size(15.0).strong().color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{:+.1} dB", self.settings.params.gain)).color(MUTED));
            });
        });
        plain_slider(ui, &mut self.settings.params.gain, -12.0..=40.0, 0.5, true);
        ui.label(RichText::new("Aim for speech peaks inside the shaded band").size(12.5).color(MUTED));
        ui.add_space(12.0);

        let recording = self.shared.recording.load(Ordering::Relaxed);
        let text = if recording {
            let secs = self.record_started.map_or(0, |t| t.elapsed().as_secs());
            format!("Stop   0:{secs:02}")
        } else {
            "Record test".to_string()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        let fill = if !running { FAINT } else if recording { Color32::from_rgb(92, 40, 36) } else if response.hovered() { Color32::from_rgb(242, 196, 110) } else { ACCENT };
        ui.painter().rect_filled(rect, CornerRadius::same(RADIUS), fill);
        let ink = if recording { TEXT } else { BG };
        let label = ui.painter().text(rect.center() + vec2(10.0, 0.0), Align2::CENTER_CENTER, text, FontId::proportional(15.0), ink);
        let mark = pos2(label.left() - 16.0, rect.center().y);
        if recording {
            ui.painter().rect_filled(Rect::from_center_size(mark, Vec2::splat(10.0)), 2, ink);
        } else {
            ui.painter().circle_filled(mark, 5.5, ink);
        }
        if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && running {
            self.shared.recording.store(!recording, Ordering::Relaxed);
            self.record_started = if recording { None } else { Some(Instant::now()) };
        }
    }

    fn takes_section(&mut self, ui: &mut Ui) {
        if section_title(ui, &format!("TAKES   {}", self.takes.len()), Some("Open folder")) {
            crate::system::open_folder(&state::takes_dir());
        }
        ui.add_space(8.0);
        if self.takes.is_empty() {
            ui.label(RichText::new(format!("Record a short test to hear what others will hear. Takes stop at {:.0} seconds.", engine::MAX_TAKE_SECONDS)).size(12.5).color(MUTED));
            return;
        }
        let mut trash = None;
        {
            // the newest few, the rest are in the folder
            for (i, take) in self.takes.iter().enumerate().take(6) {
                let current = self.playing.as_ref().map_or(false, |(f, _)| *f == take.file);
                ui.horizontal(|ui| {
                    let (rect, response) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
                    let color = if current { ACCENT } else { LINE };
                    ui.painter().circle(rect.center(), 16.0, if response.hovered() || current { CARD_HOVER } else { Color32::TRANSPARENT }, Stroke::new(1.0, color));
                    let c = rect.center();
                    if current {
                        ui.painter().rect_filled(Rect::from_center_size(c, Vec2::splat(10.0)), 2, ACCENT);
                    } else {
                        ui.painter().add(egui::Shape::convex_polygon(vec![c + vec2(-4.0, -6.0), c + vec2(7.0, 0.0), c + vec2(-4.0, 6.0)], TEXT, Stroke::NONE));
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
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(crate::system::clock(take.time)).size(14.0).color(TEXT));
                            chip(ui, &take.preset);
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.label(RichText::new(format!("{:.1} s \u{00B7} peak {:.1} dBFS \u{00B7} ", take.seconds, take.peak)).size(12.0).color(MUTED));
                            let (text, color) = if take.clipped > 0 { (format!("{} clipped samples", take.clipped), HOT) } else { ("no clipping".to_string(), MUTED) };
                            ui.label(RichText::new(text).size(12.0).color(color));
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link(ui, "Trash", HOT) {
                            trash = Some(i);
                        }
                    });
                });
                ui.add_space(6.0);
            }
        }
        if let Some(i) = trash {
            let take = self.takes.remove(i);
            let _ = std::fs::remove_file(state::takes_dir().join(&take.file));
            state::save_takes(&self.takes);
        }
    }

    fn headphones_section(&mut self, ui: &mut Ui) {
        section_title(ui, "HEADPHONES", None);
        ui.add_space(10.0);
        card(ui, |ui| {
            let s = &mut self.settings;
            setting_row(ui, "Hear myself", "Plays the processed mic in your headphones", &mut s.monitor);
            ui.add_space(6.0);
            slider(ui, "Volume", "", &mut s.monitor_volume, -30.0..=12.0, 1.0, |v| format!("{v:+.0} dB"), s.monitor, false);
            ui.add_enabled_ui(s.monitor, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(96.0);
                        ui.label(RichText::new("Output").size(14.0).color(TEXT));
                    });
                    let shown = if s.monitor_output.is_empty() { "Main speaker".to_string() } else { s.monitor_output.clone() };
                    egui::ComboBox::from_id_salt("monitor").width(ui.available_width() - 8.0).selected_text(shown).show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.monitor_output, String::new(), "Main speaker");
                        for name in self.outputs.clone() {
                            ui.selectable_value(&mut s.monitor_output, name.clone(), name);
                        }
                    });
                });
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Only changes what you hear. Discord, OBS and recordings are not affected.").size(12.5).color(MUTED));
            stage_gap(ui);
            setting_row(ui, "Share an app", "Mouse back button on a window puts its sound on your mic", &mut s.share_button);
            stage_gap(ui);
            setting_row(ui, "Start with Windows", "Runs in the tray, ready when you are", &mut s.autostart);
        });
    }

    /// Apps on the list play into the music device, AudioFX plays that on the main speaker.
    fn music_section(&mut self, ui: &mut Ui) {
        section_title(ui, "MUSIC", None);
        ui.add_space(10.0);
        card(ui, |ui| {
            let s = &mut self.settings;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(96.0);
                    ui.label(RichText::new("Channel").size(14.0).color(TEXT));
                });
                let main = s.main_output().to_string();
                let shown = if s.music_device.is_empty() { "Off".to_string() } else { s.music_device.clone() };
                egui::ComboBox::from_id_salt("music").width(ui.available_width() - 8.0).selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.music_device, String::new(), "Off");
                    for name in self.outputs.iter().filter(|n| **n != main) {
                        ui.selectable_value(&mut s.music_device, name.clone(), name);
                    }
                });
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Pick an output nothing else uses. The apps below play into it, you still hear them on your main speaker.").size(12.5).color(MUTED));
            if s.music_device.is_empty() {
                return;
            }
            stage_gap(ui);
            let mut remove = None;
            for app in &s.music_apps {
                ui.horizontal(|ui| {
                    dot(ui, ACCENT);
                    ui.label(RichText::new(app).size(14.0).color(TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link(ui, "Remove", HOT) {
                            remove = Some(app.clone());
                        }
                    });
                });
            }
            if let Some(app) = remove {
                s.music_apps.retain(|a| *a != app);
            }
            let mut add = None;
            egui::ComboBox::from_id_salt("music_add").width(ui.available_width() - 8.0).selected_text(RichText::new("Add an app...").color(MUTED)).show_ui(ui, |ui| {
                for app in self.window_apps.iter().filter(|a| !s.music_apps.iter().any(|m| m.eq_ignore_ascii_case(a))) {
                    if ui.selectable_label(false, app).clicked() {
                        add = Some(app.clone());
                    }
                }
            });
            if let Some(app) = add {
                s.music_apps.push(app);
            }
            ui.add_space(6.0);
            ui.label(RichText::new(format!("In OBS, record \"{}\" as Music.", short_name(&s.music_device))).size(12.5).color(MUTED));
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
fn set_share_button(on: bool) {
    crate::share::set_button(on)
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
fn set_share_button(_on: bool) {}

/// "Arctis Nova Pro Wireless" for "Headphones (Arctis Nova Pro Wireless)".
fn short_name(name: &str) -> String {
    if name.is_empty() {
        return "System default".into();
    }
    if let Some(driver) = name.strip_prefix("ASIO: ") {
        return driver.to_string();
    }
    match (name.find('('), name.rfind(')')) {
        (Some(open), Some(close)) if close > open + 1 => name[open + 1..close].to_string(),
        _ => name.to_string(),
    }
}

/// Returns (clicked, remove clicked).
fn mic_button(ui: &mut Ui, name: &str, preset: &str, active: bool, connected: bool) -> (bool, bool) {
    let title = FontId::proportional(14.0);
    let width = ui.fonts(|f| f.layout_no_wrap(name.to_string(), title.clone(), TEXT).size().x).max(90.0) + 52.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
    let painter = ui.painter();
    let fill = if active { Color32::from_rgb(40, 34, 22) } else if response.hovered() { CARD_HOVER } else { CARD };
    painter.rect(rect, CornerRadius::same(RADIUS), fill, Stroke::new(if active { 1.5f32 } else { 1.0 }, if active { ACCENT } else { LINE }), StrokeKind::Inside);
    let fade = if connected { 1.0 } else { 0.45 };
    painter.circle_filled(rect.left_center() + vec2(16.0, 0.0), 4.0, if active { ACCENT } else { FAINT });
    painter.text(rect.min + vec2(28.0, 8.0), Align2::LEFT_TOP, name, title, TEXT.gamma_multiply(fade));
    let under = if connected { preset.to_string() } else { format!("{preset} \u{00B7} not connected") };
    painter.text(rect.min + vec2(28.0, 27.0), Align2::LEFT_TOP, under, FontId::proportional(12.0), if active { ACCENT } else { MUTED });
    let mut removed = false;
    if !active && response.hovered() {
        let x = Rect::from_center_size(rect.right_top() + vec2(-12.0, 12.0), Vec2::splat(16.0));
        let over = ui.rect_contains_pointer(x);
        let (c, ink) = (x.center(), Stroke::new(1.5f32, if over { HOT } else { MUTED }));
        painter.line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], ink);
        painter.line_segment([c + vec2(-3.5, 3.5), c + vec2(3.5, -3.5)], ink);
        removed = over && response.clicked();
    }
    (response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !removed, removed)
}

/// The red "Sharing Spotify" pill in the header. True when Stop was clicked.
fn share_pill(ui: &mut Ui, app: &str) -> bool {
    let text = format!("Sharing {app}   Stop");
    let width = ui.fonts(|f| f.layout_no_wrap(text.clone(), FontId::proportional(13.0), TEXT).size().x) + 34.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    let fill = if response.hovered() { Color32::from_rgb(120, 36, 32) } else { Color32::from_rgb(92, 30, 28) };
    ui.painter().rect(rect, CornerRadius::same(15), fill, Stroke::new(1.0f32, HOT), StrokeKind::Inside);
    ui.painter().circle_filled(rect.left_center() + vec2(14.0, 0.0), 4.0, HOT);
    ui.painter().text(rect.left_center() + vec2(24.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(13.0), TEXT);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn style(ctx: &egui::Context) {
    // always dark, whatever Windows is set to: everything here is drawn for a dark background
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = CARD;
    style.visuals.extreme_bg_color = Color32::from_rgb(11, 12, 14);
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.selection.bg_fill = Color32::from_rgb(94, 74, 34);
    style.visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    for w in [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active, &mut style.visuals.widgets.open, &mut style.visuals.widgets.noninteractive] {
        w.corner_radius = CornerRadius::same(7);
    }
    style.visuals.widgets.inactive.bg_fill = CARD_HOVER;
    style.visuals.widgets.inactive.weak_bg_fill = CARD_HOVER;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, MUTED);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.scroll.bar_width = 8.0;
    for (_, font) in style.text_styles.iter_mut() {
        font.size = (font.size * 1.08).round();
    }
    ctx.set_style(style);
}

fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, LINE);
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn card<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(18)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

fn link(ui: &mut Ui, text: &str, hover: Color32) -> bool {
    let response = ui.add(egui::Label::new(RichText::new(text).size(12.5).color(MUTED)).sense(Sense::click()));
    if response.hovered() {
        ui.painter().text(response.rect.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(13.5), hover);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn section_title(ui: &mut Ui, text: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).size(11.5).strong().color(MUTED).extra_letter_spacing(1.4));
        if let Some(action) = action {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| clicked = link(ui, action, TEXT));
        }
    });
    clicked
}

fn chip(ui: &mut Ui, text: &str) {
    egui::Frame::new().stroke(Stroke::new(1.0, LINE)).corner_radius(CornerRadius::same(9)).inner_margin(egui::Margin::symmetric(7, 1)).show(ui, |ui| {
        ui.label(RichText::new(text).size(11.0).color(MUTED));
    });
}

fn toggle(ui: &mut Ui, on: &mut bool, large: bool) -> bool {
    let size = if large { vec2(46.0, 24.0) } else { vec2(38.0, 20.0) };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let track = Color32::from_rgb((52.0 + 180.0 * t) as u8, (58.0 + 124.0 * t) as u8, (66.0 + 20.0 * t) as u8);
    ui.painter().rect_filled(rect, CornerRadius::same((size.y / 2.0) as u8), track);
    let r = size.y / 2.0 - 3.0;
    let x = egui::lerp((rect.left() + r + 3.0)..=(rect.right() - r - 3.0), t);
    ui.painter().circle_filled(pos2(x, rect.center().y), r, if *on { BG } else { MUTED });
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn segmented(ui: &mut Ui, second: &mut bool, a: &str, b: &str) {
    // laid out right to left by the caller, so the second option goes first
    for (label, value) in [(b, true), (a, false)] {
        let active = *second == value;
        let text = RichText::new(label).size(12.5).color(if active { BG } else { MUTED });
        let button = egui::Button::new(text).fill(if active { ACCENT } else { CARD_HOVER }).stroke(Stroke::new(1.0, if active { ACCENT } else { LINE }));
        if ui.add(button).clicked() {
            *second = value;
        }
    }
}

fn plain_slider(ui: &mut Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32, enabled: bool) -> bool {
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
    ui.painter().line_segment([pos2(x0, y), pos2(x1, y)], Stroke::new(4.0, FAINT.gamma_multiply(fade)));
    ui.painter().line_segment([pos2(x0, y), pos2(x, y)], Stroke::new(4.0, ACCENT.gamma_multiply(fade)));
    let grab = if response.dragged() || response.hovered() && enabled { 8.5 } else { 7.0 };
    ui.painter().circle(pos2(x, y), grab, TEXT.gamma_multiply(fade), Stroke::new(2.0, CARD));
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    changed
}

#[allow(clippy::too_many_arguments)]
fn slider(ui: &mut Ui, label: &str, hint: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32, show: impl Fn(f32) -> String, enabled: bool, big: bool) -> bool {
    let mut changed = false;
    let fade = if enabled { 1.0 } else { 0.4 };
    ui.horizontal(|ui| {
        ui.set_height(if big { 46.0 } else { 30.0 });
        let label_width = if big { 150.0 } else { 96.0 };
        ui.vertical(|ui| {
            ui.set_width(label_width);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(label).size(if big { 15.0 } else { 14.0 }).color(TEXT.gamma_multiply(fade)));
            if !hint.is_empty() {
                ui.label(RichText::new(hint).size(12.0).color(MUTED.gamma_multiply(fade)));
            }
        });
        let value_width = if big { 86.0 } else { 70.0 };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = RichText::new(show(*value)).font(FontId::monospace(if big { 15.0 } else { 12.5 })).color(if big { TEXT } else { MUTED }.gamma_multiply(fade));
            ui.add_sized([value_width, 20.0], egui::Label::new(text).halign(Align::Max));
            changed = plain_slider(ui, value, range, step, enabled);
        });
    });
    changed
}

fn stage_gap(ui: &mut Ui) {
    ui.add_space(6.0);
    divider(ui);
    ui.add_space(10.0);
}

/// Header of one dynamics stage. Returns true when its Default link was clicked.
fn stage(ui: &mut Ui, title: &str, hint: &str, on: &mut bool, changed: bool) -> bool {
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
            ui.label(RichText::new(hint).size(12.5).color(MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            toggle(ui, on, false);
            ui.add_space(10.0);
            if changed {
                reset = link(ui, "Default", TEXT);
            } else {
                ui.label(RichText::new("Default").size(12.5).color(FAINT));
            }
        });
    });
    reset
}

fn setting_row(ui: &mut Ui, title: &str, hint: &str, on: &mut bool) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(title).size(15.0).strong().color(TEXT));
            ui.label(RichText::new(hint).size(12.5).color(MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| toggle(ui, on, false));
    });
}

fn meter(ui: &mut Ui, label: &str, level_db: f32, live: bool) {
    ui.horizontal(|ui| {
        ui.add_sized([30.0, 14.0], egui::Label::new(RichText::new(label).size(11.0).strong().color(MUTED)).halign(Align::Min));
        let text = if live && level_db > -90.0 { format!("{level_db:.0} dB") } else { "--".into() };
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_sized([46.0, 14.0], egui::Label::new(RichText::new(text).size(11.5).color(MUTED)).halign(Align::Max));
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            let segments = 40;
            let lit = if live { (((level_db + 60.0) / 60.0).clamp(0.0, 1.0) * segments as f32).round() as usize } else { 0 };
            let width = (rect.width() - (segments - 1) as f32 * 2.0) / segments as f32;
            for i in 0..segments {
                let x = rect.left() + i as f32 * (width + 2.0);
                let color = if i >= lit { FAINT } else if i >= segments - 3 { HOT } else { ACCENT };
                ui.painter().rect_filled(Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height())), 1, color);
            }
        });
    });
}

fn history_plot(ui: &mut Ui, history: &VecDeque<f32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
    let plot = Rect::from_min_max(rect.min, pos2(rect.right() - 26.0, rect.bottom()));
    let y = |level: f32| plot.bottom() - ((level + 60.0) / 60.0).clamp(0.0, 1.0) * plot.height();
    let painter = ui.painter();
    // where speech peaks should land
    painter.rect_filled(Rect::from_min_max(pos2(plot.left(), y(-6.0)), pos2(plot.right(), y(-18.0))), 2, Color32::from_rgb(27, 30, 35));
    painter.line_segment([plot.left_bottom(), plot.right_bottom()], Stroke::new(1.0, LINE));
    let slots = 140.0;
    let step = plot.width() / slots;
    for (i, level) in history.iter().enumerate() {
        let top = y(*level);
        if top >= plot.bottom() - 1.0 {
            continue;
        }
        let x = plot.left() + (slots - history.len() as f32 + i as f32) * step;
        painter.rect_filled(Rect::from_min_max(pos2(x, top), pos2(x + (step - 1.0).max(1.0), plot.bottom())), 0, if *level > -3.0 { HOT } else { ACCENT });
    }
    for mark in [-6.0, -18.0] {
        painter.text(pos2(rect.right(), y(mark)), Align2::RIGHT_CENTER, format!("{mark:.0}"), FontId::proportional(11.0), MUTED);
    }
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

/// Returns (clicked, remove clicked).
fn preset_card(ui: &mut Ui, name: &str, kind: &str, preset: &Params, current: bool, removable: bool) -> (bool, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(134.0, 104.0), Sense::click());
    let painter = ui.painter();
    let fill = if current { Color32::from_rgb(40, 34, 22) } else if response.hovered() { CARD_HOVER } else { CARD };
    painter.rect(rect, CornerRadius::same(RADIUS), fill, Stroke::new(if current { 1.5 } else { 1.0 }, if current { ACCENT } else { LINE }), StrokeKind::Inside);
    let clip = painter.with_clip_rect(rect.shrink2(vec2(26.0, 0.0)).translate(vec2(-14.0, 0.0)));
    clip.text(rect.min + vec2(12.0, 10.0), Align2::LEFT_TOP, name, FontId::proportional(14.5), TEXT);
    painter.text(rect.min + vec2(12.0, 30.0), Align2::LEFT_TOP, if current { "Active" } else { kind }, FontId::proportional(12.0), if current { ACCENT } else { MUTED });
    let graph = Rect::from_min_max(pos2(rect.left() + 12.0, rect.bottom() - 46.0), pos2(rect.right() - 12.0, rect.bottom() - 10.0));
    painter.line_segment([graph.left_center(), graph.right_center()], Stroke::new(1.0, LINE));
    draw_curve(painter, graph, &preset.bands(), if current { ACCENT } else { MUTED }, 1.5, current);
    let mut removed = false;
    if removable && response.hovered() {
        let x = Rect::from_center_size(rect.right_top() + vec2(-14.0, 14.0), Vec2::splat(18.0));
        let over = ui.rect_contains_pointer(x);
        let (c, ink) = (x.center(), Stroke::new(1.5, if over { HOT } else { MUTED }));
        painter.line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], ink);
        painter.line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], ink);
        removed = over && response.clicked();
    }
    (response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !removed, removed)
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
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, Color32::from_rgb(30, 34, 39)));
        painter.text(pos2(x, outer.bottom()), Align2::CENTER_BOTTOM, label, FontId::proportional(11.0), MUTED);
    }
    for gain in [-12.0, -6.0, 6.0, 12.0f32] {
        let y = g_to_y(gain);
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, Color32::from_rgb(30, 34, 39)));
        painter.text(pos2(outer.right(), y), Align2::RIGHT_CENTER, format!("{gain:+.0}"), FontId::proportional(11.0), MUTED);
    }
    painter.line_segment([rect.left_center(), rect.right_center()], Stroke::new(1.0, FAINT));
    draw_curve(&painter.with_clip_rect(rect), rect, &p.bands(), if on { ACCENT } else { MUTED }, 2.0, on);

    let bands = p.bands();
    for (i, &(kind, freq, gain, q)) in bands.iter().enumerate() {
        let at = pos2(f_to_x(freq), g_to_y(if kind == Kind::HighPass { 0.0 } else { gain }));
        let response = ui.interact(Rect::from_center_size(at, Vec2::splat(26.0)), ui.id().with(("band", i)), Sense::click_and_drag());
        if response.dragged() || response.clicked() {
            *selected = Some(i);
        }
        let mut next = (freq, gain, q);
        if let (true, Some(pointer)) = (response.dragged(), response.interact_pointer_pos()) {
            next.0 = x_to_f(pointer.x).clamp(20.0, 18000.0).round();
            if kind != Kind::HighPass {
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
            if scroll != 0.0 && kind == Kind::Peaking {
                *selected = Some(i);
                next.2 = ((q * if scroll > 0.0 { 1.15 } else { 1.0 / 1.15 }).clamp(0.3, 8.0) * 100.0).round() / 100.0;
            }
        }
        match i {
            0 => p.eq_hp_f = next.0,
            1 => (p.eq_ls_f, p.eq_ls_g) = (next.0, next.1),
            2 => (p.eq_p1_f, p.eq_p1_g, p.eq_p1_q) = next,
            3 => (p.eq_p2_f, p.eq_p2_g, p.eq_p2_q) = next,
            4 => (p.eq_p3_f, p.eq_p3_g, p.eq_p3_q) = next,
            _ => (p.eq_hs_f, p.eq_hs_g) = (next.0, next.1),
        }
        let hot = response.hovered() || response.dragged() || *selected == Some(i);
        painter.circle(at, if hot { 8.5 } else { 7.0 }, BAND_COLORS[i].gamma_multiply(if on { 1.0 } else { 0.45 }), Stroke::new(2.0, if hot { TEXT } else { CARD }));
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    ui.add_space(4.0);
    let text = match *selected {
        Some(i) => {
            let (kind, freq, gain, q) = p.bands()[i];
            let mut parts = vec![BAND_NAMES[i].to_string(), format!("{freq:.0} Hz")];
            if kind != Kind::HighPass {
                parts.push(format!("{gain:+.1} dB"));
            }
            if kind == Kind::Peaking {
                parts.push(format!("Q {q:.2}"));
            }
            RichText::new(parts.join("   \u{00B7}   ")).size(12.5).color(BAND_COLORS[i])
        }
        None => RichText::new("Select a point to see its values").size(12.5).color(MUTED),
    };
    ui.label(text);
}
