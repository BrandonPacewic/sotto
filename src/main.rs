#![cfg_attr(windows, windows_subsystem = "windows")]

mod api;
mod app;
#[cfg(target_os = "linux")]
mod bus;
#[cfg(feature = "demo")]
mod demo;
#[cfg_attr(feature = "demo", allow(dead_code))]
mod engine;
mod images;
mod list;
#[cfg(not(target_os = "linux"))]
mod media;
mod model;
mod platform;
mod settings;
mod soloist;
#[cfg_attr(feature = "demo", allow(dead_code))]
mod update;
mod web;

use std::sync::Arc;

slint::include_modules!();

fn main() {
    env_logger::init();
    #[cfg(target_os = "linux")]
    use bus::first;
    #[cfg(windows)]
    use platform::first;
    #[cfg(not(target_os = "macos"))]
    if !first() {
        return;
    }
    #[cfg(target_os = "linux")]
    platform::add_to_apps();
    let (data, cache) = platform::dirs();
    platform::on_crash(data.join("crash.txt"));
    let settings_file = data.join("settings.json");
    let settings = settings::Settings::load(&settings_file);

    let backend = slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_window_attributes_hook(platform::attributes)
        .select();
    if let Err(e) = backend {
        log::error!("no window system: {e}");
        std::process::exit(1);
    }

    let emit: engine::Emit = Arc::new(|event| {
        let _ = slint::invoke_from_event_loop(move || app::with(move |a| a.event(event)));
    });
    #[cfg(feature = "demo")]
    use demo::spawn;
    #[cfg(not(feature = "demo"))]
    use engine::spawn;
    let updates = cache.clone();
    let (tx, engine) = spawn(engine::Dirs { data, cache }, settings.clone(), emit);

    #[cfg(not(target_os = "macos"))]
    let _tray = tray(tx.clone());
    app::start(tx, engine, settings, settings_file, updates);
    #[cfg(target_os = "macos")]
    platform::on_reopen_and_quit();

    if let Err(e) = slint::run_event_loop_until_quit() {
        log::error!("{e}");
    }
    app::finish();
}

#[cfg(not(target_os = "macos"))]
fn tray(tx: tokio::sync::mpsc::UnboundedSender<engine::Cmd>) -> Option<Tray> {
    let tray = Tray::new()
        .inspect_err(|e| log::warn!("no tray icon: {e}"))
        .ok()?;
    let picture = slint::SharedPixelBuffer::clone_from_slice(&platform::bars(), 32, 32);
    tray.set_picture(slint::Image::from_rgba8_premultiplied(picture));
    tray.on_show(|| app::with(app::App::show));
    tray.on_toggle(move || {
        let _ = tx.send(engine::Cmd::Toggle);
    });
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
    Some(tray)
}
