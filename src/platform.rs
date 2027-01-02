//! What differs between macOS, Windows and Linux.

use std::path::PathBuf;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};

/// Tells when the window is covered, minimised or back in view.
pub fn watch(window: &slint::Window, seen: impl Fn(bool) + 'static) {
    window.on_winit_window_event(move |_window, event| {
        #[cfg(target_os = "linux")]
        dark(_window, event);
        match event {
            winit::event::WindowEvent::Occluded(hidden) => seen(!hidden),
            // Windows doesn't report occlusion, only a minimised window's empty size
            winit::event::WindowEvent::Resized(size) if cfg!(windows) => {
                seen(size.width > 0 && size.height > 0);
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

/// Keeps the title bar as dark as the rest, which otherwise follows the system.
#[cfg(target_os = "linux")]
fn dark(window: &slint::Window, event: &winit::event::WindowEvent) {
    use winit::{
        event::WindowEvent::{Focused, Resized},
        window::Theme,
    };
    if matches!(event, Focused(_) | Resized(_)) {
        window.with_winit_window(|w| {
            if w.theme() != Some(Theme::Dark) {
                w.set_theme(Some(Theme::Dark));
            }
        });
    }
}

pub fn to_front(window: &slint::Window) {
    window.set_minimized(false);
    window.with_winit_window(|w| {
        w.set_visible(true);
        w.focus_window();
    });
}

/// Brings a window back whose title bar is on no screen.
pub fn on_screen(window: &slint::Window) {
    window.with_winit_window(|w| {
        let (Ok(at), size) = (w.outer_position(), w.outer_size()) else {
            return;
        };
        // The middle of the title bar, where it is taken hold of
        let (x, y) = (at.x + size.width as i32 / 2, at.y + 12);
        let mut screens = w.available_monitors().peekable();
        if screens.peek().is_none() {
            return;
        }
        let seen = screens.any(|m| {
            let (from, size) = (m.position(), m.size());
            (from.x..from.x + size.width as i32).contains(&x)
                && (from.y..from.y + size.height as i32).contains(&y)
        });
        if !seen
            && let Some(m) = w
                .primary_monitor()
                .or_else(|| w.available_monitors().next())
        {
            let from = m.position();
            w.set_outer_position(winit::dpi::PhysicalPosition::new(from.x + 80, from.y + 80));
        }
    });
}

/// The window Windows ties the media keys to. Sotto's own comes and goes, so this is one that
/// never shows and lasts as long as the program.
#[cfg(not(target_os = "linux"))]
pub fn media_window() -> Option<*mut std::ffi::c_void> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_OVERLAPPED};
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "Sotto\0".encode_utf16().collect();
        // SAFETY: a window of a class Windows provides, with valid, terminated names
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        (!window.is_null()).then_some(window)
    }
    #[cfg(not(windows))]
    None
}

/// Leaves a note when Sotto crashes, and on Windows says so: there it would just be gone.
pub fn on_crash(file: PathBuf) {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        let what = format!("Sotto {}: {info}\n", env!("CARGO_PKG_VERSION"));
        let _ = std::fs::write(&file, &what);
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
            let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
            let text = wide(&format!(
                "Sotto ran into a problem and has to close.\n\n{what}\nThis is also in {}",
                file.display()
            ));
            let title = wide("Sotto");
            // SAFETY: valid, terminated texts
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    title.as_ptr(),
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }));
}

/// Where the sign-in and settings live, and what can be thrown away.
pub fn dirs() -> (PathBuf, PathBuf) {
    if let Some(dir) = std::env::var_os("SOTTO_DATA") {
        let dir = PathBuf::from(dir);
        return (dir.clone(), dir.join("cache"));
    }
    let var = |name: &str| PathBuf::from(std::env::var_os(name).unwrap_or_default());
    if cfg!(windows) {
        let local = var("LOCALAPPDATA").join("Sotto");
        (local.clone(), local.join("cache"))
    } else if cfg!(target_os = "macos") {
        let library = var("HOME").join("Library");
        (
            library.join("Application Support/sotto"),
            library.join("Caches/sotto"),
        )
    } else {
        (
            xdg("XDG_DATA_HOME", ".local/share").join("sotto"),
            xdg("XDG_CACHE_HOME", ".cache").join("sotto"),
        )
    }
}

/// A folder of the user's that may have been moved, and where it is otherwise.
fn xdg(name: &str, usual: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(usual))
}

/// Runs something that lets go of system objects, and has them gone when it returns.
pub fn pool(f: impl FnOnce()) {
    #[cfg(target_os = "macos")]
    objc2::rc::autoreleasepool(|_| f());
    #[cfg(not(target_os = "macos"))]
    f();
}

/// AppKit empties its pool of objects to release between events only, and a quiet app gets none.
#[cfg(target_os = "macos")]
fn drain() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::NSPoint;
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let event = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
        NSEventType::ApplicationDefined, NSPoint::ZERO, NSEventModifierFlags::empty(), 0.0, 0, None, 0, 0, 0,
    );
    if let Some(event) = event {
        NSApplication::sharedApplication(main).postEvent_atStart(&event, false);
    }
}

/// Hands freed memory back to the system, which allocators otherwise keep for later.
pub fn release_memory() {
    #[cfg(target_os = "macos")]
    {
        drain();
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means all of them, a goal of 0 as much as possible
        let freed = unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
        log::debug!("gave back {} KB", freed / 1024);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: a plain call
    unsafe {
        libc::malloc_trim(0);
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            Memory::{HeapOptimizeResources, HeapSetInformation},
            SystemServices::{
                HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
            },
        };
        let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
            Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
            Flags: 0,
        };
        // SAFETY: the documented way to have all heaps decommit what they cache
        unsafe {
            HeapSetInformation(
                std::ptr::null_mut(),
                HeapOptimizeResources,
                (&raw const info).cast(),
                size_of_val(&info),
            );
        }
    }
}

/// What Sotto is called on a Linux desktop.
#[cfg(target_os = "linux")]
pub const APP_ID: &str = "app.sotto.Sotto";

/// The AppImage this runs from. Programs started from another one inherit its variables.
#[cfg(target_os = "linux")]
pub fn app_image() -> Option<PathBuf> {
    let inside = PathBuf::from(std::env::var_os("APPDIR")?);
    let program = std::env::current_exe().ok()?;
    program
        .starts_with(inside)
        .then(|| std::env::var_os("APPIMAGE").map(PathBuf::from))?
}

/// Puts an AppImage among the user's apps, as nothing else does that. Follows it when it moves.
#[cfg(target_os = "linux")]
pub fn add_to_apps() {
    let Some(image) = app_image() else { return };
    // SAFETY: a valid, terminated name. Lists of what runs would have "AppRun" otherwise.
    unsafe { libc::prctl(libc::PR_SET_NAME, c"sotto".as_ptr()) };
    let share = xdg("XDG_DATA_HOME", ".local/share");
    let put = |file: PathBuf, content: &[u8]| {
        if std::fs::read(&file).is_ok_and(|old| old == content) {
            return Ok(());
        }
        std::fs::create_dir_all(file.parent().unwrap_or(&share))?;
        std::fs::write(file, content)
    };
    let entry = include_str!("../packaging/linux/app.sotto.Sotto.desktop").replace(
        "Exec=sotto",
        &format!("TryExec={}\nExec={}", image.display(), exec(&image)),
    );
    let icon = include_bytes!("../packaging/linux/app.sotto.Sotto.png");
    let done = put(
        share.join(format!("icons/hicolor/256x256/apps/{APP_ID}.png")),
        icon,
    )
    .and_then(|()| {
        put(
            share.join(format!("applications/{APP_ID}.desktop")),
            entry.as_bytes(),
        )
    });
    if let Err(e) = done {
        log::warn!("not added to the apps: {e}");
    }
}

/// A path as the `Exec` of a desktop entry wants it: quoted, and then escaped as all its values.
#[cfg(target_os = "linux")]
fn exec(path: &std::path::Path) -> String {
    let mut quoted = String::from("\"");
    for c in path.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    quoted + "\""
}

/// Has a program end when Sotto does, however that comes about, and finds it a library that not
/// every system has.
#[cfg(target_os = "linux")]
pub fn tie(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    if app_image().is_some()
        && let Some(inside) = std::env::var_os("APPDIR")
    {
        let mut path = std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
        if !path.is_empty() {
            path.push(":");
        }
        path.push(PathBuf::from(inside).join("usr/lib"));
        command.env("LD_LIBRARY_PATH", path);
    }
    // SAFETY: a plain system call, as is allowed between fork and exec
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

/// Only one Sotto runs at a time. A second one has the first show its window, and is told `false`.
/// macOS sees to this itself.
#[cfg(windows)]
pub fn first() -> bool {
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForSingleObject},
    };
    let name: Vec<u16> = "Local\\Sotto.Show\0".encode_utf16().collect();
    // SAFETY: a valid, terminated name. The handle stays open for as long as the program runs.
    let (event, existed) = unsafe {
        let event = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        (event, GetLastError() == ERROR_ALREADY_EXISTS)
    };
    if event.is_null() {
        return true;
    }
    if existed {
        // SAFETY: a valid handle
        unsafe { SetEvent(event) };
        return false;
    }
    let event = event as usize;
    std::thread::spawn(move || {
        // SAFETY: as above. Waiting costs nothing.
        while unsafe { WaitForSingleObject(event as _, INFINITE) } == WAIT_OBJECT_0 {
            let _ = slint::invoke_from_event_loop(|| crate::app::with(crate::app::App::show));
        }
    });
    true
}

/// What the user calls this computer.
pub fn computer() -> String {
    let name = if cfg!(windows) {
        std::env::var("COMPUTERNAME").ok()
    } else if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/sys/kernel/hostname").ok()
    } else {
        let asked = std::process::Command::new("/usr/sbin/scutil")
            .args(["--get", "ComputerName"])
            .output();
        asked.ok().and_then(|o| String::from_utf8(o.stdout).ok())
    };
    name.map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "this computer".into())
}

/// Whether Spotify's own app is here to link the player with.
pub fn has_spotify() -> bool {
    let mut look = if cfg!(windows) {
        let mut c = std::process::Command::new("reg.exe");
        c.args(["query", r"HKCR\spotify"]);
        c
    } else if cfg!(target_os = "linux") {
        let mut c = std::process::Command::new("sh");
        c.args([
            "-c",
            "xdg-mime query default x-scheme-handler/spotify | grep .",
        ]);
        c
    } else {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.args(["-Ra", "Spotify"]);
        c
    };
    crate::soloist::quiet(&mut look)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Opens one of Sotto's own links in the browser.
pub fn open_page(url: &'static str) {
    let program = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "linux") {
        "xdg-open"
    } else {
        "/usr/bin/open"
    };
    if let Err(e) = std::process::Command::new(program).arg(url).spawn() {
        log::warn!("{url}: {e}");
    }
}

/// Window looks: on macOS the content reaches under the title bar.
pub fn attributes(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowAttributesExtMacOS;
        a.with_titlebar_transparent(true)
            .with_title_hidden(true)
            .with_fullsize_content_view(true)
            // Rows of an even number of points need no copy on their way to the screen
            .with_resize_increments(winit::dpi::LogicalSize::new(2.0, 1.0))
    }
    #[cfg(windows)]
    {
        use winit::{
            dpi::PhysicalSize,
            platform::windows::{IconExtWindows, WindowAttributesExtWindows},
            window::Icon,
        };
        // The program's own icon, number 1 in sotto.rc
        let icon = |size| Icon::from_resource(1, Some(PhysicalSize::new(size, size))).ok();
        a.with_window_icon(icon(32)).with_taskbar_icon(icon(256))
    }
    #[cfg(target_os = "linux")]
    {
        use winit::{platform::wayland::WindowAttributesExtWayland, window::Icon};
        let icon = Icon::from_rgba(bars().to_vec(), 32, 32).ok();
        a.with_name(APP_ID, "sotto").with_window_icon(icon)
    }
}

/// Three bars, like the app's icon: 32 by 32 pixels of red, green, blue and alpha.
#[cfg(not(target_os = "macos"))]
pub fn bars() -> [u8; 32 * 32 * 4] {
    let mut pixels = [0; 32 * 32 * 4];
    for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % 32, i / 32);
        let bar = [(4..10, 12..20), (13..19, 5..27), (22..28, 9..23)];
        if bar.iter().any(|(w, h)| w.contains(&x) && h.contains(&y)) {
            p.copy_from_slice(&[0xf2, 0xb8, 0x4b, 0xff]);
        }
    }
    pixels
}

/// Has a click on the Dock icon open the window again, and the app end properly when it is quit
/// from the menu or the system shuts down. winit has no events for these, so the methods AppKit
/// calls are added to its delegate.
#[cfg(target_os = "macos")]
pub fn on_reopen_and_quit() {
    use objc2::{
        MainThreadMarker, ffi,
        runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
        sel,
    };
    use objc2_app_kit::NSApplication;

    extern "C-unwind" fn reopen(
        _: *mut AnyObject,
        _: Sel,
        _: *mut AnyObject,
        _visible: Bool,
    ) -> Bool {
        crate::app::with(crate::app::App::show);
        Bool::YES
    }
    extern "C-unwind" fn quit(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
        crate::app::finish();
        1 // NSTerminateNow
    }
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    // SAFETY: the functions have the signatures of the delegate methods they are added as,
    // and the delegate is set again for AppKit to look at its methods anew
    unsafe {
        let Some(delegate) = app.delegate() else {
            return;
        };
        let object: &AnyObject = (*delegate).as_ref();
        let class: *const AnyClass = object.class();
        let imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool) -> Bool,
            Imp,
        >(reopen);
        ffi::class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldHandleReopen:hasVisibleWindows:),
            imp,
            c"B@:@B".as_ptr(),
        );
        let imp: Imp = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(quit);
        ffi::class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            imp,
            c"Q@:@".as_ptr(),
        );
        app.setDelegate(None);
        app.setDelegate(Some(&delegate));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::exec;

    #[test]
    fn any_path_can_be_started() {
        let of = |p: &str| exec(p.as_ref());
        assert_eq!(of("/a b/Sotto.AppImage"), r#""/a b/Sotto.AppImage""#);
        assert_eq!(of(r#"/100%/$x`"\"#), r#""/100%%/\\$x\\`\\"\\\\""#);
    }
}
