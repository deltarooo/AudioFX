//! The screens that sit on top of the window: the first-start setup, the guide and updates.
use super::*;
use crate::setup::CableJob;
use crate::update::UpdateState;

const SETUP_WIDTH: f32 = 560.0;
const GUIDE_WIDTH: f32 = 680.0;
const UPDATE_WIDTH: f32 = 460.0;
const NOTES_HEIGHT: f32 = 220.0;
const CABLE_PAGE: &str = "https://vb-audio.com/Cable/";
#[cfg(windows)]
const VIRTUAL_MIC_READY: &str = "VB-Cable is installed. CABLE Output is ready to pick in your apps.";
#[cfg(not(windows))]
const VIRTUAL_MIC_READY: &str = "AudioFX makes its own virtual microphone, AudioFX Microphone. Nothing to install.";

#[derive(Clone, Copy, PartialEq)]
pub enum Overlay {
    Setup,
    Guide,
    Update,
    Plugins,
    Report,
}

struct Section {
    title: &'static str,
    lines: &'static [&'static str],
}

#[cfg(windows)]
const GUIDE: [Section; 9] = [
    Section {
        title: "How it works",
        lines: &[
            "Your mic goes into AudioFX, gets cleaned up, and comes out of a virtual microphone called CABLE Output.",
            "Apps never see your real mic. They listen to CABLE Output, so everything you change here applies everywhere at once.",
            "The virtual microphone comes from VB-Cable, a free driver. The setup installs it for you.",
        ],
    },
    Section {
        title: "Discord",
        lines: &[
            "User Settings, Voice & Video, Input Device: choose CABLE Output (VB-Audio Virtual Cable).",
            "Turn off Noise Suppression, Echo Cancellation and Automatic Gain Control there. AudioFX already does that job and doing it twice makes your voice sound hollow.",
            "Turn off \"Automatically determine input sensitivity\" and drag the slider all the way left. The gate in AudioFX decides when you're talking.",
        ],
    },
    Section {
        title: "OBS",
        lines: &[
            "Settings, Audio, Mic/Auxiliary Audio: choose CABLE Output. Or add an Audio Input Capture source and pick CABLE Output.",
            "Leave out OBS's own noise suppression, gate and compressor filters on that source.",
            "Don't capture CABLE Input as desktop audio, or your voice ends up on the stream twice.",
        ],
    },
    Section {
        title: "Games and VR",
        lines: &[
            "In the game's voice settings, choose CABLE Output as the microphone. Games that only use the Windows default follow the tip below.",
            "VRChat: Settings, Audio, Microphone: CABLE Output.",
            "SteamVR switches the Windows microphone to the headset when it starts. In SteamVR's audio settings, set the microphone to CABLE Output instead.",
            "Going in and out of VR: add both your desk mic and the headset mic on the left and make both live. A mic that's unplugged drops out on its own and comes back when it's plugged in.",
        ],
    },
    Section {
        title: "Windows default microphone",
        lines: &[
            "Settings, System, Sound, Input: choose CABLE Output. Every app that uses the default mic then gets your processed voice.",
            "Never make CABLE Input your default speaker. Everything would play into the cable and you'd hear nothing.",
        ],
    },
    Section {
        title: "Speakers and hearing yourself",
        lines: &[
            "Tick every speaker or headset you want sound on. They all play at once, so a VR headset and your desk speakers both work without switching.",
            "The star makes that speaker the Windows default.",
            "Hear myself plays your processed voice back on every ticked speaker. Use headphones for it, speakers would feed back into the mic.",
        ],
    },
    Section {
        title: "Music channel and sharing apps",
        lines: &[
            "The music channel moves chosen apps, like Spotify, onto a spare output. Stream tools can then capture music on its own.",
            "With sharing on, the share key over any window (the mouse back button, unless you pick another in Settings) sends that app's sound to the people you're talking to. A red frame shows what's shared, click the pill at the top to stop.",
        ],
    },
    Section {
        title: "When something's off",
        lines: &[
            "Nobody hears you: check the app's microphone is CABLE Output, the pill at the top says Live, and your mic is live on the left.",
            "Cut off or choppy: the gate is set too high. Click Gate and lower the threshold until the meter stays steady while you talk.",
            "Crackling: close other programs that grab the mic for themselves, and set the mic to 48000 Hz in the Windows sound control panel.",
            "CABLE Output missing after installing VB-Cable: restart the PC once.",
            "Echo for others: turn off Hear myself, or use headphones.",
        ],
    },
    Section {
        title: "Updates",
        lines: &[
            "AudioFX checks for a new version every few hours. When one is out, a pill shows up at the top. One click downloads it, a second installs it and restarts AudioFX.",
            "Your settings, presets and recordings stay as they are.",
        ],
    },
];

#[cfg(not(windows))]
const GUIDE: [Section; 8] = [
    Section {
        title: "How it works",
        lines: &[
            "Your mic goes into AudioFX, gets cleaned up, and comes out of a virtual microphone called AudioFX Microphone.",
            "Apps never see your real mic. They listen to AudioFX Microphone, so everything you change here applies everywhere at once.",
            "AudioFX makes the virtual microphone itself when it starts, there is nothing else to install.",
            "Closing the window keeps AudioFX running in the tray. Quit it from the tray icon.",
        ],
    },
    Section {
        title: "Discord",
        lines: &[
            "User Settings, Voice & Video, Input Device: choose AudioFX Microphone.",
            "Turn off Noise Suppression, Echo Cancellation and Automatic Gain Control there. AudioFX already does that job and doing it twice makes your voice sound hollow.",
            "Turn off \"Automatically determine input sensitivity\" and drag the slider all the way left. The gate in AudioFX decides when you're talking.",
        ],
    },
    Section {
        title: "OBS",
        lines: &[
            "Settings, Audio, Mic/Auxiliary Audio: choose AudioFX Microphone. Or add an Audio Input Capture source and pick AudioFX Microphone.",
            "Leave out OBS's own noise suppression, gate and compressor filters on that source.",
            "Don't capture AudioFX Voice as desktop audio, or your voice ends up on the stream twice.",
        ],
    },
    Section {
        title: "Games",
        lines: &[
            "In the game's voice settings, choose AudioFX Microphone. Games that only use the default mic follow the tip below.",
            "Two mics: add both on the left and make both live. A mic that's unplugged drops out on its own and comes back when it's plugged in.",
        ],
    },
    Section {
        title: "Default microphone",
        lines: &[
            "Make AudioFX Microphone the default input in your sound settings, or run: pactl set-default-source audiofx_mic. Every app that uses the default mic then gets your processed voice.",
            "Never make AudioFX Voice your default speaker. Everything would play into it and you'd hear nothing.",
        ],
    },
    Section {
        title: "Speakers and hearing yourself",
        lines: &[
            "Hear myself plays your processed voice back on every ticked speaker. Use headphones for it, speakers would feed back into the mic.",
            "The star makes that speaker the default.",
        ],
    },
    Section {
        title: "When something's off",
        lines: &[
            "Nobody hears you: check the app's microphone is AudioFX Microphone, the pill at the top says Live, and your mic is live on the left.",
            "Cut off or choppy: the gate is set too high. Click Gate and lower the threshold until the meter stays steady while you talk.",
            "AudioFX Microphone missing: start AudioFX, it makes the microphone again after a restart of the PC.",
            "Echo for others: turn off Hear myself, or use headphones.",
        ],
    },
    Section {
        title: "Updates",
        lines: &[
            "AudioFX checks for a new version every few hours. When one is out, a pill shows up at the top. One click downloads it, a second installs it and restarts AudioFX.",
            "Your settings, presets and recordings stay as they are.",
        ],
    },
];

pub(super) fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let font = FontId::proportional(13.5);
    let width = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font.clone(), BG).size().x) + 36.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), if enabled { Sense::click() } else { Sense::hover() });
    let fill = if !enabled {
        FAINT
    } else if response.hovered() {
        ACCENT.gamma_multiply(0.85)
    } else {
        ACCENT
    };
    ui.painter().rect_filled(rect, 17, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, BG);
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

fn open_page(url: &str) {
    crate::system::open_url(url);
}

pub(super) fn modal(ctx: &egui::Context, id: &str, width: f32, content: impl FnOnce(&mut Ui)) -> bool {
    let frame = egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0f32, LINE)).corner_radius(CornerRadius::same(16)).inner_margin(Margin::same(24));
    let response = egui::Modal::new(egui::Id::new(id)).frame(frame).backdrop_color(Color32::from_black_alpha(170)).show(ctx, |ui| {
        ui.set_width(width);
        content(ui);
    });
    response.should_close()
}

pub(super) fn title(ui: &mut Ui, text: &str, sub: &str) {
    ui.label(RichText::new(text).size(20.0).strong().color(TEXT));
    if !sub.is_empty() {
        ui.add_space(2.0);
        ui.label(RichText::new(sub).size(13.0).color(MUTED));
    }
    ui.add_space(16.0);
}

fn step(ui: &mut Ui, number: usize, done: bool, heading: &str, content: impl FnOnce(&mut Ui)) {
    card(ui, |ui| {
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
            if done {
                ui.painter().circle_filled(rect.center(), 13.0, ACCENT);
                let c = rect.center();
                ui.painter().line(vec![c + vec2(-5.0, 0.0), c + vec2(-1.5, 4.0), c + vec2(5.5, -4.0)], Stroke::new(2.0f32, BG));
            } else {
                ui.painter().circle_stroke(rect.center(), 12.5, Stroke::new(1.0f32, FAINT));
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, number.to_string(), FontId::proportional(13.0), MUTED);
            }
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.add_space(3.0);
                ui.label(RichText::new(heading).size(14.5).strong().color(TEXT));
                ui.add_space(4.0);
                content(ui);
            });
        });
    });
    ui.add_space(10.0);
}

pub(super) fn note(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(MUTED));
}

impl App {
    pub(super) fn overlays(&mut self, ctx: &egui::Context) {
        let close = match self.overlay {
            Some(Overlay::Setup) => self.setup_screen(ctx),
            Some(Overlay::Guide) => modal(ctx, "guide", GUIDE_WIDTH, |ui| self.guide(ui)),
            Some(Overlay::Update) => modal(ctx, "update", UPDATE_WIDTH, |ui| self.update_screen(ui)),
            Some(Overlay::Plugins) => self.plugin_picker(ctx),
            Some(Overlay::Report) => self.report_screen(ctx),
            None => false,
        };
        if close {
            if self.overlay == Some(Overlay::Setup) {
                self.settings.setup_done = true;
            }
            self.overlay = None;
        }
    }

    fn setup_screen(&mut self, ctx: &egui::Context) -> bool {
        let mut finished = false;
        let closed = modal(ctx, "setup", SETUP_WIDTH, |ui| {
            title(ui, "Set up AudioFX", "Three steps and your voice sounds better everywhere.");
            self.cable_step(ui);
            self.mic_step(ui);
            step(ui, 3, false, &format!("Pick {} in your apps", engine::VIRTUAL_MIC), |ui| {
                note(ui, &format!("In Discord, OBS, games or VRChat, choose {} as the microphone.", engine::VIRTUAL_MIC));
                ui.add_space(4.0);
                if link(ui, "Show me how for each app", ACCENT) {
                    self.overlay = Some(Overlay::Guide);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if link(ui, "Skip for now", TEXT) {
                    finished = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, "Done", self.cable_found).clicked() {
                        finished = true;
                    }
                });
            });
        });
        closed || finished
    }

    fn cable_step(&mut self, ui: &mut Ui) {
        step(ui, 1, self.cable_found, "Install the virtual microphone", |ui| {
            if self.cable_found {
                note(ui, VIRTUAL_MIC_READY);
                return;
            }
            note(ui, "AudioFX sends your voice into VB-Cable, a free virtual cable. Windows asks you to allow it once.");
            ui.add_space(8.0);
            match self.cable.job() {
                CableJob::Idle | CableJob::Done => {
                    if primary_button(ui, "Install VB-Cable", true).clicked() {
                        self.cable.start();
                    }
                }
                CableJob::Downloading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        note(ui, "Downloading VB-Cable from vb-audio.com...");
                    });
                }
                CableJob::Installing => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        note(ui, "Installing. Click Yes when Windows asks for permission.");
                    });
                }
                #[cfg(windows)]
                CableJob::NeedsRestart => {
                    note(ui, "VB-Cable is installed, Windows needs a restart before it shows up.");
                    ui.add_space(6.0);
                    if primary_button(ui, "Restart PC now", true).clicked() {
                        crate::setup::restart_pc();
                    }
                }
                CableJob::Failed(error) => {
                    ui.label(RichText::new(error).size(12.5).color(HOT));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if primary_button(ui, "Try again", true).clicked() {
                            self.cable.start();
                        }
                        ui.add_space(8.0);
                        if link(ui, "Install it by hand", TEXT) {
                            open_page(CABLE_PAGE);
                        }
                    });
                }
            }
        });
    }

    fn mic_step(&mut self, ui: &mut Ui) {
        let live: Vec<String> = self.settings.live_mics.clone();
        step(ui, 2, !live.is_empty(), "Choose your mic", |ui| {
            let shown = if live.is_empty() { "Pick a mic".to_string() } else { live.iter().map(|m| short_name(m)).collect::<Vec<_>>().join(", ") };
            let mut picked = None;
            egui::ComboBox::from_id_salt("setup_mic").width(320.0).selected_text(shown).show_ui(ui, |ui| {
                for name in std::iter::once(String::new()).chain(self.inputs.iter().cloned()) {
                    if ui.selectable_label(live.contains(&name), short_name(&name)).clicked() {
                        picked = Some(name);
                    }
                }
            });
            if let Some(name) = picked {
                self.settings.add_mic(&name);
                self.settings.set_live(&name, true);
                self.settings.switch_mic(&name);
            }
            ui.add_space(4.0);
            note(ui, "You can make more mics live later, they all mix together.");
        });
    }

    fn guide(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Guide").size(20.0).strong().color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link(ui, "Close", TEXT) {
                    self.overlay = None;
                }
                ui.add_space(12.0);
                if link(ui, "Run the setup again", ACCENT) {
                    self.overlay = Some(Overlay::Setup);
                }
            });
        });
        ui.add_space(12.0);
        let height = (ui.ctx().screen_rect().height() - 180.0).max(240.0);
        egui::ScrollArea::vertical().max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            for section in &GUIDE {
                section_label(ui, &section.title.to_uppercase());
                ui.add_space(4.0);
                for line in section.lines {
                    ui.horizontal_top(|ui| {
                        ui.label(RichText::new("•").color(ACCENT));
                        ui.label(RichText::new(*line).size(13.5).color(TEXT));
                    });
                    ui.add_space(2.0);
                }
                ui.add_space(14.0);
            }
            note(ui, &format!("AudioFX {}", crate::update::current_version()));
        });
    }

    fn update_screen(&mut self, ui: &mut Ui) {
        let state = self.updater.state();
        let release = match &state {
            UpdateState::Available(r) | UpdateState::Downloading(r) | UpdateState::Ready(r) => Some(r.clone()),
            _ => None,
        };
        match &release {
            Some(r) => title(ui, &format!("AudioFX {} is out", r.version), &format!("You have {}.", crate::update::current_version())),
            None => title(ui, "Updates", &format!("You have AudioFX {}.", crate::update::current_version())),
        }
        if let Some(r) = &release {
            if !r.notes.is_empty() {
                card(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(NOTES_HEIGHT).show(ui, |ui| {
                        ui.label(RichText::new(&r.notes).size(13.0).color(TEXT));
                    });
                });
                ui.add_space(14.0);
            }
        }
        ui.horizontal(|ui| {
            match &state {
                UpdateState::Checking => {
                    ui.spinner();
                    note(ui, "Looking for a new version...");
                }
                UpdateState::UpToDate => note(ui, "This is the newest version."),
                UpdateState::Failed(error) => {
                    ui.label(RichText::new(error).size(12.5).color(HOT));
                }
                UpdateState::Available(_) => {
                    if primary_button(ui, "Download and install", true).clicked() {
                        self.updater.download();
                    }
                }
                UpdateState::Downloading(_) => {
                    ui.add(egui::ProgressBar::new(self.updater.progress()).desired_width(260.0).fill(ACCENT).show_percentage());
                }
                UpdateState::Ready(_) => {
                    if primary_button(ui, "Restart AudioFX now", true).clicked() {
                        self.settings.save();
                        self.updater.install_and_restart();
                    }
                    ui.add_space(6.0);
                    note(ui, "Downloaded. AudioFX closes for a moment while it updates.");
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link(ui, if release.is_some() { "Later" } else { "Close" }, TEXT) {
                    self.overlay = None;
                }
                if matches!(state, UpdateState::UpToDate | UpdateState::Failed(_)) {
                    ui.add_space(12.0);
                    if link(ui, "Check again", ACCENT) {
                        self.updater.check();
                    }
                }
                if let Some(r) = &release {
                    ui.add_space(12.0);
                    if link(ui, "Release page", TEXT) {
                        open_page(&r.page);
                    }
                }
            });
        });
    }

    /// Opens the update screen once per new version. Closing it leaves the pill in the header.
    pub(super) fn announce_update(&mut self) {
        if let UpdateState::Available(release) = self.updater.state() {
            if release.version != self.announced && self.overlay.is_none() {
                self.announced = release.version;
                self.overlay = Some(Overlay::Update);
            }
        }
    }

    /// Shown in the header when there is something to update to.
    pub(super) fn update_pill(&mut self, ui: &mut Ui) {
        let text = match self.updater.state() {
            UpdateState::Available(r) => format!("Update {}", r.version),
            UpdateState::Downloading(_) => format!("Downloading {:.0}%", self.updater.progress() * 100.0),
            UpdateState::Ready(_) => "Restart to update".to_string(),
            _ => return,
        };
        ui.add_space(8.0);
        let response = pill(ui, &text, ACCENT).interact(Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            self.overlay = Some(Overlay::Update);
        }
    }

    pub(super) fn help_button(&mut self, ui: &mut Ui) {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
        if response.hovered() {
            ui.painter().rect_filled(rect, 10, CARD_HOVER);
        }
        ui.painter().circle_stroke(rect.center(), 9.0, Stroke::new(1.6f32, MUTED));
        ui.painter().text(rect.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, "?", FontId::proportional(12.5), MUTED);
        if response.on_hover_text("Guide and setup").on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            self.overlay = Some(Overlay::Guide);
        }
    }
}
