//! The "Report a problem" screen.
use super::help::{modal, note, primary_button, title};
use super::*;
use crate::report::{self, Attached};
use std::sync::mpsc::Receiver;

const REPORT_WIDTH: f32 = 520.0;
const TEXT_ROWS: usize = 7;
const DETAILS_HEIGHT: f32 = 180.0;

#[derive(Default)]
pub struct ReportForm {
    title: String,
    text: String,
    /// Read when the screen opens, so what is shown is what gets sent.
    attached: Option<Attached>,
    sending: Option<Receiver<Result<(), String>>>,
    /// What the last send did, and whether it went wrong.
    outcome: Option<(String, bool)>,
}

impl App {
    pub(super) fn open_report(&mut self) {
        self.report = ReportForm { attached: Some(report::attached(&self.settings)), ..Default::default() };
        self.overlay = Some(Overlay::Report);
    }

    pub(super) fn report_screen(&mut self, ctx: &egui::Context) -> bool {
        if let Some(done) = self.report.sending.as_ref().and_then(|r| r.try_recv().ok()) {
            self.report.sending = None;
            self.report.outcome = Some(match done {
                Ok(()) => ("Sent, thanks! We'll have a look.".into(), false),
                Err(error) => (error, true),
            });
        }
        modal(ctx, "report", REPORT_WIDTH, |ui| self.report_form(ui))
    }

    fn report_form(&mut self, ui: &mut Ui) {
        title(ui, "Report a problem", "Say what happened and when. The log helps us see what AudioFX was doing.");
        let form = &mut self.report;
        ui.add(egui::TextEdit::singleline(&mut form.title).hint_text("Short title, like \"Hear myself lags behind\"").char_limit(report::MAX_TITLE).desired_width(f32::INFINITY));
        ui.add_space(8.0);
        ui.add(egui::TextEdit::multiline(&mut form.text).hint_text("What happened? What were you doing when it started?").char_limit(report::MAX_TEXT).desired_rows(TEXT_ROWS).desired_width(f32::INFINITY));
        ui.add_space(10.0);
        if let Some(attached) = &form.attached {
            egui::CollapsingHeader::new(RichText::new("What else gets sent").size(12.5).color(MUTED)).show(ui, |ui| {
                note(ui, &format!("AudioFX {}, {}. Your settings and the last part of the log, your user folder taken out of paths.", crate::update::current_version(), attached.system));
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(DETAILS_HEIGHT).show(ui, |ui| {
                    ui.label(RichText::new(&attached.log).size(11.0).monospace().color(MUTED));
                });
            });
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let ready = !form.title.trim().is_empty() && form.sending.is_none() && form.outcome.as_ref().is_none_or(|(_, failed)| *failed);
            if primary_button(ui, "Send", ready).clicked() {
                if let Some(attached) = form.attached.clone() {
                    let (title, text) = (form.title.trim().to_string(), form.text.trim().to_string());
                    let (sender, receiver) = std::sync::mpsc::channel();
                    form.sending = Some(receiver);
                    form.outcome = None;
                    std::thread::spawn(move || {
                        let result = report::send(&title, &text, &attached);
                        let _ = sender.send(result);
                    });
                }
            }
            ui.add_space(8.0);
            if form.sending.is_some() {
                ui.spinner();
                note(ui, "Sending...");
            } else if let Some((text, failed)) = &form.outcome {
                ui.label(RichText::new(text).size(12.5).color(if *failed { HOT } else { ACCENT }));
            }
        });
    }
}
