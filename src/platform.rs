//! What differs between macOS and Windows.

use std::path::PathBuf;

use slint::winit_030::{EventResult, WinitWindowAccessor, winit};

/// Tells when the window is covered, minimised or back in view.
pub fn watch(window: &slint::Window, seen: impl Fn(bool) + 'static) {
    window.on_winit_window_event(move |_, event| {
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

pub fn to_front(window: &slint::Window) {
    window.set_minimized(false);
    window.with_winit_window(|w| {
        w.set_visible(true);
        w.focus_window();
    });
}

/// The window's handle, which Windows wants for the media keys.
pub fn handle(window: &slint::Window) -> Option<*mut std::ffi::c_void> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        window
            .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
                _ => None,
            })
            .flatten()
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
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
            var("HOME").join(".local/share/sotto"),
            var("HOME").join(".cache/sotto"),
        )
    }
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

/// Opens one of Sotto's own links in the browser.
pub fn open_page(url: &'static str) {
    let program = if cfg!(windows) {
        "explorer.exe"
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
    }
    #[cfg(not(target_os = "macos"))]
    a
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
