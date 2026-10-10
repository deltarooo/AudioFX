//! Stand-in used when the window is run on Linux to work on the layout. No audio.
use super::Shared;
use std::sync::atomic::Ordering;
use std::sync::Arc;

pub fn inputs() -> Vec<String> {
    vec!["Microphone (USB Audio Device)".into(), "Headset Microphone (Arctis Nova Pro)".into()]
}

pub fn outputs() -> Vec<String> {
    vec!["Speakers (Realtek Audio)".into(), "Headphones (Arctis Nova Pro)".into()]
}

pub fn all_outputs() -> Vec<String> {
    outputs()
}

pub fn start(shared: Arc<Shared>) {
    std::thread::spawn(move || {
        let mut t = 0.0f32;
        while !shared.quit.load(Ordering::Relaxed) {
            let on = shared.settings.lock().unwrap().enabled;
            shared.running.store(on, Ordering::Relaxed);
            t += 0.05;
            let voice = (0.5 + 0.5 * (t * 1.3).sin()) * (0.6 + 0.4 * (t * 7.0).sin().abs());
            Shared::note_peak(&shared.in_peak, 0.02 + 0.05 * voice);
            Shared::note_peak(&shared.out_peak, if on { 0.05 + 0.45 * voice } else { 0.0 });
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    });
}

pub fn play(_file: &str, _done: Arc<std::sync::atomic::AtomicBool>) {}

pub fn stop_playback() {}
