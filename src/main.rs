//! Blah: hold a key, speak, and the transcript is pasted into the app in front.
//!
//! The app lives in the menu bar. `dictation` does the work on its own thread, `ui` draws the
//! settings window and the recording indicator, and `app` is the state between them.

mod app;
mod dictation;
mod engine;
mod history;
mod mac;
mod models;
mod prefs;
mod replacements;
mod ui;

use app::App;
use dictation::{Event, Permissions};
use rune::{AppSpec, Key, KeyEvent, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx};

fn main() {
    // Rune's tooling flags render the window without a display. Nothing may listen, record, or
    // touch the menu bar then.
    let headless = std::env::args().skip(1).any(|argument| argument.starts_with("--"));
    let mut app = rune::App::new(AppSpec::<App> {
        min_size: Some(ui::settings::MIN_SIZE),
        scenes: ui::SCENES,
        on_key: Some(on_key),
        ..AppSpec::new("Blah Settings", ui::settings::SIZE, App::new, ui::settings::view)
    })
    .chrome(ui::settings::CHROME)
    .accessory()
    .standard_menus()
    .keep_running()
    .release_gpu_when_closed()
    .on_focus(ui::on_focus)
    .on_reopen(|app, _, _| {
        app.core.show_settings();
        true
    });
    let indicator = ui::indicator::Indicator::install(&mut app);
    if headless {
        return app.run();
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
    let tray = Tray::new(TraySpec::new("com.dk.blah", "Blah", menu_bar_icon()).tooltip("Blah").menu(menu), move |event| match event {
        TrayEvent::Menu(item) => match item.as_str() {
            // The app in front when the menu opened is where the transcript goes.
            "paste" => drop(tray_events.send(Event::PasteLast(mac::frontmost_app()))),
            "settings" => tray_handle.update(|app, _| app.core.show_settings()),
            "quit" => tray_handle.quit(),
            _ => {}
        },
        _ => {}
    });
    if let Err(error) = &tray {
        eprintln!("Blah could not add its menu bar icon: {error}");
    }
    app.run();
    let _ = events.send(Event::Quit);
}

/// Command-Q quits from the settings window, as the old app menu did.
fn on_key(_: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Command('q') {
        tx.quit();
        return true;
    }
    false
}

/// A face speaking sound waves, 22 by 18 points, drawn at twice that for sharp displays.
/// macOS tints template images for light and dark menu bars.
fn menu_bar_icon() -> TrayIcon {
    const SCALE: f32 = 2.0;
    const SAMPLES: u32 = 4;
    // Rune stretches the image to the menu bar's height, so the image is that tall and the
    // drawing sits in its middle at its own size.
    let thickness = mac::menu_bar_thickness().max(18.0);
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
            let (x, y) = ((column as f32 + offset(sample % SAMPLES)) / SCALE, (row as f32 + offset(sample / SAMPLES)) / SCALE);
            hits += covered(x, y) as u32;
        }
        pixel[3] = (hits * 255 / (SAMPLES * SAMPLES)) as u8;
    }
    TrayIcon::rgba(width, height, pixels).template(true)
}
