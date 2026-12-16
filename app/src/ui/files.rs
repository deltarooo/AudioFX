//! Saving the sound to a file and opening one, from the Files menu or by dropping the file on
//! the window. The EQ tile's right-click menu does the same for just the EQ.
use super::*;
use crate::sound_file::{self, Kind, EXTENSION};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};

pub(super) enum FileDone {
    Saved(PathBuf),
    /// A file to open, and whether only its EQ is wanted.
    Picked(PathBuf, bool),
    Failed(String),
    Cancelled,
}

const FILTER_NAME: &str = "AudioFX sound or EQ";

impl App {
    pub(super) fn files_button(&mut self, ui: &mut Ui) {
        let response = chip_button(ui, "Files", false).on_hover_text("Save this sound to a file, or open one someone gave you");
        let id = ui.make_persistent_id("files_menu");
        if response.clicked() {
            ui.memory_mut(|m| m.toggle_popup(id));
        }
        egui::popup_below_widget(ui, id, &response, PopupCloseBehavior::CloseOnClickOutside, |ui| {
            ui.set_min_width(240.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            if self.file_job.is_some() {
                ui.label(RichText::new("A file window is open...").size(12.5).color(MUTED));
                return;
            }
            if link(ui, "Save this sound to a file", TEXT) {
                self.save_dialog(Kind::Sound);
                ui.memory_mut(|m| m.close_popup());
            }
            if link(ui, "Open a sound file", TEXT) {
                self.open_dialog(false);
                ui.memory_mut(|m| m.close_popup());
            }
            ui.label(RichText::new("You can also drop a file on the window.").size(11.5).color(FAINT));
        });
    }

    pub(super) fn eq_file_menu(&mut self, ui: &mut Ui) {
        if self.file_job.is_some() {
            ui.label(RichText::new("A file window is open...").size(12.5).color(MUTED));
            return;
        }
        if ui.button("Save the EQ to a file").clicked() {
            self.save_dialog(Kind::Eq);
            ui.close_menu();
        }
        if ui.button("Open an EQ file").on_hover_text("A whole sound file works too, only its EQ is taken").clicked() {
            self.open_dialog(true);
            ui.close_menu();
        }
    }

    fn save_dialog(&mut self, kind: Kind) {
        let name = if self.settings.preset.is_empty() { "My sound".to_string() } else { self.settings.preset.clone() };
        let suggested = match kind {
            Kind::Sound => format!("{name}.{EXTENSION}"),
            Kind::Eq => format!("{name} EQ.{EXTENSION}"),
        };
        let params = self.settings.params.tone();
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new().add_filter(FILTER_NAME, &[EXTENSION]).set_file_name(&suggested).save_file();
            let done = match picked {
                None => FileDone::Cancelled,
                Some(path) => {
                    let path = path.with_extension(EXTENSION);
                    match sound_file::save(&path, kind, &name, &params) {
                        Ok(()) => FileDone::Saved(path),
                        Err(error) => FileDone::Failed(error),
                    }
                }
            };
            let _ = send.send(done);
        });
        self.file_job = Some(receive);
    }

    fn open_dialog(&mut self, eq_only: bool) {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new().add_filter(FILTER_NAME, &[EXTENSION]).pick_file();
            let _ = send.send(picked.map_or(FileDone::Cancelled, |path| FileDone::Picked(path, eq_only)));
        });
        self.file_job = Some(receive);
    }

    pub(super) fn file_tick(&mut self, ctx: &egui::Context) {
        if let Some(receive) = &self.file_job {
            match receive.try_recv() {
                Ok(done) => {
                    self.file_job = None;
                    match done {
                        FileDone::Saved(path) => self.file_note = (format!("Saved {}", path.display()), false),
                        FileDone::Picked(path, eq_only) => self.open_sound_file(&path, eq_only),
                        FileDone::Failed(error) => self.file_note = (error, true),
                        FileDone::Cancelled => {}
                    }
                }
                Err(TryRecvError::Disconnected) => self.file_job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        for path in dropped {
            self.open_sound_file(&path, false);
        }
    }

    /// A sound becomes a preset named after it and goes on the mic being edited. An EQ file, or
    /// any file opened from the EQ's menu, only replaces that mic's EQ.
    fn open_sound_file(&mut self, path: &Path, eq_only: bool) {
        let opened = match sound_file::open(path) {
            Ok(opened) => opened,
            Err(error) => {
                self.file_note = (error, true);
                return;
            }
        };
        let kind = if eq_only { Kind::Eq } else { opened.kind };
        match kind {
            Kind::Sound => {
                let mut name = opened.name;
                if Params::factory().iter().any(|(n, _)| *n == name) {
                    name.push_str(" (file)");
                }
                self.presets.insert(name.clone(), opened.params.clone());
                state::save_presets(&self.presets);
                self.settings.params.apply_preset(&opened.params);
                self.settings.preset = name.clone();
                self.file_note = (format!("{name} is on and saved with your presets"), false);
            }
            Kind::Eq => {
                self.settings.params.apply_eq(&opened.params);
                self.effect = Effect::Eq;
                self.file_note = (format!("The EQ from {} is on", opened.name), false);
            }
        }
    }

    pub(super) fn file_note(&self, ui: &mut Ui) {
        let (text, problem) = &self.file_note;
        if !text.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new(text).size(12.0).color(if *problem { HOT } else { MUTED }));
        }
    }
}
