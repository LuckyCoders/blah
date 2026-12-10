//! Blah: hold a key, speak, and the transcript is pasted into the app in front.
//!
//! The app lives in the menu bar, or the notification area on Windows. `dictation` does the
//! work on its own thread, `ui` draws the settings window and the recording indicator, and
//! `app` is the state between them. `platform` is what each system does in its own way.

// A release build opens no console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod clipboard;
mod dictation;
mod engine;
mod history;
mod keys;
mod models;
#[cfg_attr(target_os = "macos", path = "mac.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;
mod prefs;
mod replacements;
mod ui;

use app::App;
use dictation::{Event, Permissions};
use rune::{AppSpec, Key, KeyEvent, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx};

fn main() {
    // Rune's tooling flags render the window without a display. Nothing may listen, record, or
    // touch the menu bar then.
    let headless = std::env::args()
        .skip(1)
        .any(|argument| argument.starts_with("--"));
    // Opening Blah again on Windows starts a second copy. It hands over to the first, which
    // shows Settings, so two copies never listen for the key at once.
    #[cfg(windows)]
    if !headless && !rune::single_instance("com.dk.blah") {
        return;
    }
    // The exe's own icon, which `build.rs` puts there, is the window's and the taskbar's too.
    #[cfg(windows)]
    rune::set_app_icon_resource(1);
    let mut app = rune::App::new(AppSpec::<App> {
        min_size: Some(ui::settings::MIN_SIZE),
        scenes: ui::SCENES,
        on_key: Some(on_key),
        ..AppSpec::new(
            "Blah Settings",
            ui::settings::SIZE,
            App::new,
            ui::settings::view,
        )
    })
    .chrome(ui::settings::CHROME)
    .accessory()
    .standard_menus()
    .keep_running()
    .release_gpu_when_closed()
    .on_focus(ui::on_focus)
    .on_key_capture(capture_key)
    .on_reopen(|app, _, _| {
        app.core.show_settings();
        true
    });
    let indicator = ui::indicator::Indicator::install(&mut app);
    if headless {
        return app.run();
    }
    #[cfg(windows)]
    {
        app = app
            .on_window(platform::install_settings_input)
            .on_window_released(platform::remove_settings_input);
        platform::prepare();
    }

    // Settings opens by itself only while something is left to set up.
    let ready = Permissions::read().all() && !models::installed().is_empty();
    if ready {
        app = app.windowless();
    }
    let handle = app.handle();
    let events = dictation::spawn(handle.clone(), indicator, prefs::Prefs::load());
    let connect = (events.clone(), handle.clone());
    handle.update(move |app, _| {
        app.core.connect(connect.0, connect.1);
        if !ready {
            // A menu bar app does not come to the front by itself.
            app.core.show_settings();
        }
    });

    let menu = vec![
        TrayItem::action("paste", "Paste last transcription"),
        TrayItem::action("settings", "Settings…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Blah"),
    ];
    let (tray_events, tray_handle) = (events.clone(), handle.clone());
    #[cfg(windows)]
    let last_tray_click = std::sync::Mutex::new(None::<std::time::Instant>);
    let tray = Tray::new(
        TraySpec::new("com.dk.blah", "Blah", menu_bar_icon())
            .tooltip("Blah")
            .menu(menu),
        move |event| match event {
            #[cfg(windows)]
            TrayEvent::Activate { .. } => {
                let mut previous = last_tray_click
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let now = std::time::Instant::now();
                // Rune delivers each left-button release as Activate. Pair releases within
                // Windows' double-click interval, leaving single clicks alone.
                let interval = std::time::Duration::from_millis(unsafe {
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime()
                } as u64);
                if previous
                    .take()
                    .is_some_and(|at| now.duration_since(at) <= interval)
                {
                    tray_handle.update(|app, _| app.core.toggle_settings());
                } else {
                    *previous = Some(now);
                }
            }
            TrayEvent::Menu(item) => match item.as_str() {
                // The app in front when the menu opened is where the transcript goes.
                "paste" => drop(tray_events.send(Event::PasteLast(platform::frontmost_app()))),
                "settings" => tray_handle.update(|app, _| app.core.show_settings()),
                "quit" => tray_handle.quit(),
                _ => {}
            },
            _ => {}
        },
    );
    if let Err(error) = &tray {
        eprintln!("Blah could not add its menu bar icon: {error}");
    }
    app.run();
    let _ = events.send(Event::Quit);
    #[cfg(windows)]
    platform::shutdown();
}

/// Command-Q quits from the settings window, as the old app menu did.
fn on_key(_: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Command('q') {
        tx.quit();
        return true;
    }
    false
}

/// Keys being assigned belong to the recorder, before Space/Enter can activate the focused
/// settings button. The Windows poller may observe input that bypasses the low-level hook.
fn capture_key(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if app.core.key_capture.is_none() {
        return false;
    }
    if event.key == Key::Escape {
        app.core.cancel_key_capture();
    }
    true
}

#[cfg(test)]
mod capture_ui_tests {
    use super::*;
    use crate::app::KeyCapture;
    use rune::{Cx, El, Env, Mods};
    use rune_kit::{Button, Kit};

    fn capturing_app() -> App {
        let mut app = App::new();
        app.core.key_capture = Some(KeyCapture {
            session: 42,
            ..KeyCapture::default()
        });
        app.core.status.notice = None;
        app
    }

    fn cancel_button(_: &App, _: &mut Cx<App>) -> El {
        Button::new("Cancel")
            .on_press(|app: &mut App| {
                app.core.status.notice = Some("Button activated".into());
                app.core.cancel_key_capture();
            })
            .build(&Kit::neutral(false))
            .key("cancel")
    }

    #[test]
    fn assigning_space_or_enter_does_not_activate_the_focused_cancel_button() {
        let size = (240.0, 100.0);
        let mut runtime = rune::App::new(AppSpec::new(
            "Capture test",
            size,
            capturing_app,
            cancel_button,
        ))
        .on_key_capture(capture_key)
        .headless_runtime(size, Env::new(false, 1.0));
        runtime.frame(0.0);
        runtime.update(|_, tx| tx.focus("cancel", true));
        runtime.frame(0.0);
        for (key, mods) in [
            (Key::Text(" ".into()), Mods::default()),
            (
                Key::Text(" ".into()),
                Mods {
                    alt: true,
                    ..Mods::default()
                },
            ),
            (Key::Enter, Mods::default()),
            (Key::Tab, Mods::default()),
        ] {
            runtime.key(KeyEvent { key, mods });
            runtime.frame(0.0);
            assert!(runtime.state.core.key_capture.is_some());
            assert!(runtime.state.core.status.notice.is_none());
        }
        runtime.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        runtime.frame(0.0);
        assert!(runtime.state.core.key_capture.is_none());
        assert!(runtime.state.core.status.notice.is_none());
        // Ordinary keyboard activation still works after capture has ended.
        runtime.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        runtime.frame(0.0);
        assert_eq!(
            runtime.state.core.status.notice.as_deref(),
            Some("Button activated")
        );
    }
}

/// A face speaking sound waves, 22 by 18 points, drawn at twice that for sharp displays.
/// macOS tints template images for light and dark menu bars. Windows shows the color given.
fn menu_bar_icon() -> TrayIcon {
    const SCALE: f32 = 2.0;
    const SAMPLES: u32 = 4;
    // Rune stretches the image to the menu bar's height, so the image is that tall and the
    // drawing sits in its middle at its own size.
    let thickness = platform::tray_icon_height().max(18.0);
    let (width, height) = (44u32, (thickness * SCALE).round() as u32);
    let top = (thickness - 18.0) / 2.0;
    let covered = |x: f32, y: f32| {
        let (dx, dy) = (x - 7.0, y - top - 9.0);
        let (distance, angle) = (dx.hypot(dy), dy.atan2(dx).to_degrees().abs());
        // The head, with an open mouth toward the waves and a hole for the eye.
        let head = distance <= 5.7 && angle >= 30.0 && (dx - 0.45).hypot(dy + 2.65) > 0.85;
        let wave = [8.0f32, 10.5, 13.0].iter().any(|radius| {
            let (sin, cos) = 23f32.to_radians().sin_cos();
            let on_arc = (distance - radius).abs() <= 0.7 && angle <= 23.0;
            // Round ends.
            on_arc || (dx - radius * cos).hypot(dy.abs() - radius * sin) <= 0.7
        });
        head || wave
    };
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    for (index, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let (column, row) = (index as u32 % width, index as u32 / width);
        let mut hits = 0;
        for sample in 0..SAMPLES * SAMPLES {
            let offset = |step: u32| (step as f32 + 0.5) / SAMPLES as f32;
            let (x, y) = (
                (column as f32 + offset(sample % SAMPLES)) / SCALE,
                (row as f32 + offset(sample / SAMPLES)) / SCALE,
            );
            hits += covered(x, y) as u32;
        }
        let [red, green, blue] = platform::TRAY_COLOR;
        pixel.copy_from_slice(&[red, green, blue, (hits * 255 / (SAMPLES * SAMPLES)) as u8]);
    }
    TrayIcon::rgba(width, height, pixels).template(true)
}
