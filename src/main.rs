#![cfg_attr(windows, windows_subsystem = "windows")]

mod api;
mod app;
#[cfg(feature = "demo")]
mod demo;
#[cfg_attr(feature = "demo", allow(dead_code))]
mod engine;
mod images;
mod list;
mod media;
mod model;
mod platform;
mod settings;
mod soloist;
#[cfg_attr(feature = "demo", allow(dead_code))]
mod update;

use std::sync::Arc;

slint::include_modules!();

fn main() {
    env_logger::init();
    #[cfg(windows)]
    if !platform::first() {
        return;
    }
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

    #[cfg(windows)]
    let _tray = tray(tx.clone());
    app::start(tx, engine, settings, settings_file, updates);
    #[cfg(target_os = "macos")]
    platform::on_reopen_and_quit();

    if let Err(e) = slint::run_event_loop_until_quit() {
        log::error!("{e}");
    }
    app::finish();
}

#[cfg(windows)]
fn tray(tx: tokio::sync::mpsc::UnboundedSender<engine::Cmd>) -> Option<Tray> {
    let tray = Tray::new()
        .inspect_err(|e| log::warn!("no tray icon: {e}"))
        .ok()?;
    tray.set_picture(icon());
    tray.on_show(|| app::with(app::App::show));
    tray.on_toggle(move || {
        let _ = tx.send(engine::Cmd::Toggle);
    });
    tray.on_quit(|| {
        let _ = slint::quit_event_loop();
    });
    Some(tray)
}

/// Three bars, like the app's icon.
#[cfg(windows)]
fn icon() -> slint::Image {
    let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(32, 32);
    for (i, p) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i % 32, i / 32);
        let bar = [(4..10, 12..20), (13..19, 5..27), (22..28, 9..23)];
        if bar.iter().any(|(w, h)| w.contains(&x) && h.contains(&y)) {
            *p = slint::Rgba8Pixel {
                r: 0xf2,
                g: 0xb8,
                b: 0x4b,
                a: 0xff,
            };
        }
    }
    slint::Image::from_rgba8_premultiplied(pixels)
}
