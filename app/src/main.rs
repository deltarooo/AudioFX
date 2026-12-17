// no console window when started by double click
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod asio;
mod cable;
mod engine;
mod icon;
mod install;
mod log;
#[cfg(windows)]
mod music;
#[cfg(windows)]
mod output;
mod plugins;
#[cfg(not(windows))]
mod pulse;
mod report;
mod setup;
mod sound_file;
#[cfg(windows)]
mod share;
#[cfg(windows)]
mod speakers;
mod state;
mod system;
mod ui;
mod update;

use std::sync::atomic::Ordering;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();

    if flag("--update") {
        std::process::exit(install::update());
    }
    if flag("--uninstall") {
        std::process::exit(install::uninstall(flag("--silent")));
    }
    if flag("--install") || install::is_setup_file() {
        std::process::exit(install::install(flag("--silent"), flag("--autostart")));
    }

    // the stream overlays' level script reads the music channel through this
    #[cfg(windows)]
    if let Some(rate) = value("--music-pcm").and_then(|r| r.parse().ok()) {
        std::process::exit(music::print_pcm(rate));
    }

    // for scripts and for testing over ssh, where a dialog would never be seen
    if flag("--check") {
        let found = cable::installed();
        println!("cable: {}", if found { "installed" } else { "missing" });
        std::process::exit(if found { 0 } else { 2 });
    }
    if !flag("--headless") && !system::first_instance() {
        return;
    }

    system::set_app_id();
    state::adopt_old_settings();
    log::start();
    log::line(format!("AudioFX {} on {}", update::current_version(), report::system_name()));
    let mut settings = state::Settings::load();
    // the switch shows what Windows will really do, the installer or the user may have changed it
    settings.autostart = system::autostart_enabled();
    if let Some(input) = value("--input") {
        settings.input = input;
    }
    #[cfg(windows)]
    {
        if settings.outputs.is_empty() {
            settings.outputs.extend(speakers::current_default());
        }
        share::set_key(settings.share_button, settings.share_key);
    }
    #[cfg(not(windows))]
    if settings.outputs.is_empty() {
        settings.outputs.extend(pulse::default_speaker());
    }
    let shared = engine::Shared::new(settings);
    engine::start(shared.clone());
    #[cfg(windows)]
    {
        speakers::start(shared.clone());
        music::start(shared.clone());
        share::start();
    }

    // runs the audio without a window and prints levels, for testing over ssh
    if let Some(seconds) = value("--headless").and_then(|s| s.parse::<u64>().ok()) {
        for _ in 0..seconds * 2 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let (i, o) = (engine::Shared::take_peak(&shared.in_peak), engine::Shared::take_peak(&shared.out_peak));
            #[cfg(windows)]
            let sharing = format!("  sharing: {}{}", share::current().unwrap_or_else(|| "-".into()), share::problem());
            #[cfg(not(windows))]
            let sharing = String::new();
            println!("in {:6.1} dB  out {:6.1} dB  {}{sharing}", micfx_dsp::to_db(i), micfx_dsp::to_db(o), shared.status.lock().unwrap());
        }
        shared.quit.store(true, Ordering::Relaxed);
        return;
    }

    run_window(shared.clone(), flag("--hidden"));
    shared.quit.store(true, Ordering::Relaxed);
}

fn window_options(visible: bool) -> eframe::NativeOptions {
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("AudioFX")
        .with_inner_size([1280.0, 840.0])
        .with_min_inner_size([1080.0, 620.0])
        .with_icon(std::sync::Arc::new({
            let size = system::ICON_SIZE;
            eframe::egui::IconData { rgba: icon::draw(size), width: size, height: size }
        }))
        .with_visible(visible);
    #[cfg(not(windows))]
    let viewport = viewport.with_app_id(system::DESKTOP_ID);
    eframe::NativeOptions { viewport, ..Default::default() }
}

/// The close button hides the window into the tray, Quit lives in the tray menu.
#[cfg(windows)]
fn run_window(shared: std::sync::Arc<engine::Shared>, hidden: bool) {
    let _ = eframe::run_native(
        "AudioFX",
        window_options(!hidden),
        Box::new(move |cc| {
            system::start_tray();
            Ok(Box::new(ui::App::new(cc, shared)))
        }),
    );
}

/// The close button closes the window and the tray opens a new one, Wayland can't hide a
/// window. Without a tray, closing quits.
#[cfg(not(windows))]
fn run_window(shared: std::sync::Arc<engine::Shared>, hidden: bool) {
    system::start_tray();
    let app = ui::Kept::default();
    if hidden {
        system::wait_for_open();
    }
    loop {
        let (app, shared) = (app.clone(), shared.clone());
        let _ = eframe::run_native(
            "AudioFX",
            window_options(true),
            Box::new(move |cc| {
                system::window_opened(&cc.egui_ctx);
                Ok(Box::new(app.open(cc, shared)))
            }),
        );
        system::window_closed();
        // winit sends a closed window's destroy on the loop's next turn, which never comes once
        // run_native has returned. A run that stops before it draws anything gives it that turn.
        let _ = eframe::run_native("AudioFX", window_options(false), Box::new(|_| Err("only here to finish closing".into())));
        if !system::tray_up() {
            return;
        }
        system::wait_for_open();
    }
}
