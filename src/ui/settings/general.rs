//! The General page: launch, permissions, the dictation key, microphones, the model, sounds,
//! and the recording indicator.

use super::{CHECK_CIRCLE, PLAY, RESET, caption, cell, form, line, problem, section, select};
use crate::app::{App, Permission};
use crate::models;
use crate::platform;
use crate::prefs::{BARS_HEIGHT_RANGE, BARS_WIDTH_RANGE, DictationKey, DropColor, IndicatorAnimation, IndicatorStyle, Sound};
use crate::ui::{Page, go};
use rune::color::srgb_decode;
use rune::{Color, El, Shape, ShapeGradient, canvas, col, el, icon, row, text};
use rune_kit::{Button, Checkbox, IconButton, Kit, SegmentedControl, Slider, Switch, glyphs};

const KEYBOARD: &str = "x-apple.systempreferences:com.apple.Keyboard-Settings.extension";
/// Positions as `Prefs::position` numbers them.
const POSITIONS: [&str; 9] = ["Top left", "Top center", "Top right", "Center left", "Center", "Center right", "Bottom left", "Bottom center", "Bottom right"];

pub(super) fn page(app: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let access = (!app.core.status.permissions.all()).then(|| access(app, k));
    let (model, sounds) = (model(app, k, layer), sounds(app, k, layer));
    form(k, [login(app, k)].into_iter().chain(access).chain([keyboard(app, k), live(app, k), microphones(app, k), model, sounds, indicator(app, k)]))
}

fn login(app: &App, k: &Kit) -> El {
    let login = &app.core.login;
    let toggle = Switch::new(login.enabled).label("Launch at login").hide_label().on_toggle(|app: &mut App| app.core.set_launch_at_login(!app.core.login.enabled));
    let (address, list) = platform::LOGIN_ITEMS;
    let approve = Button::new(format!("Open {}…", platform::SETTINGS)).on_press(move |app: &mut App| app.core.open_system_settings(address));
    let rows = [line(k, "Launch at login", toggle.build(k))]
        .into_iter()
        .chain(login.needs_approval.then(|| line(k, &format!("Allow Blah in {list}"), approve.build(k))))
        .chain(login.error.as_ref().map(|error| problem(k, error)));
    section(k, "", rows, "")
}

fn access(app: &App, k: &Kit) -> El {
    let allowed = &app.core.status.permissions;
    let row = |name: &str, allowed: bool, permission: Permission| {
        let control = match allowed {
            true => icon(&CHECK_CIRCLE, 18.0).color(k.c.success.fg).label("Allowed"),
            false => Button::new("Allow…").on_press(move |app: &mut App| app.core.request_permission(permission)).build(k).label(format!("Allow {name}…")),
        };
        line(k, name, control)
    };
    let rows = [
        row("Microphone", allowed.microphone, Permission::Microphone),
        row("Input Monitoring", allowed.input_monitoring, Permission::InputMonitoring),
        row("Accessibility", allowed.accessibility, Permission::Accessibility),
    ];
    section(k, "Allow access", rows, "")
}

fn keyboard(app: &App, k: &Kit) -> El {
    let core = &app.core;
    let key = &core.prefs.key;
    let busy = core.status.busy;
    let recorder = match &core.key_capture {
        Some(capture) => {
            let prompt = capture.candidate.as_ref().map_or("Press a key or combination…".to_owned(), |key| format!("Release {key}…"));
            let cancel = Button::new("Cancel").on_press(|app: &mut App| app.core.cancel_key_capture());
            let controls = row().gap(10.0).center_y().child(text(prompt).font(k.ty.ui).color(k.c.text_muted)).child(cancel.build(k));
            let message = capture.message.as_ref().map(|message| caption(k, message).px(14.0).pb(10.0));
            col().w_full().child(line(k, "Dictation key", controls)).children(message)
        }
        None => {
            let record = Button::new(key.label.clone()).help("Record a dictation key").disabled(busy).on_press(|app: &mut App| app.core.begin_key_capture());
            let standard = DictationKey::standard();
            let reset = (key.code_list() != standard.code_list()).then(|| {
                let reset = IconButton::new(&RESET).label(format!("Reset dictation key to {}", standard.label)).help(format!("Reset to {}", standard.label));
                reset.disabled(busy).on_press(|app: &mut App| app.core.reset_key()).build(k)
            });
            let record = record.build(k).label(format!("Record dictation key: {}", key.label));
            line(k, "Dictation key", row().gap(8.0).center_y().child(record).children(reset))
        }
    };
    // Only the Globe key needs a system setting changed, and only a Mac has one.
    let mac = cfg!(target_os = "macos");
    let settings = mac.then(|| cell(Button::new("Open Keyboard Settings…").on_press(|app: &mut App| app.core.open_system_settings(KEYBOARD)).build(k)));
    let footer = match mac && key.code_list() == DictationKey::standard().code_list() {
        true => "Set Press Globe key to Do Nothing in macOS Keyboard settings.".to_owned(),
        false => format!("{} is reserved for dictation while its full binding is held.", key.label),
    };
    let sounds = Checkbox::new(core.prefs.key_sounds)
        .label("Play a sound on dictation key press and release")
        .disabled(busy)
        .on_toggle(|app: &mut App| {
            app.core.change(|prefs| {
                prefs.key_sounds = !prefs.key_sounds;
                if prefs.key_sounds && prefs.start_sound == Sound::Off && prefs.stop_sound == Sound::Off {
                    prefs.start_sound = Sound::Pop;
                    prefs.stop_sound = Sound::Tink;
                }
            });
        });
    section(k, "Keyboard", [recorder].into_iter().chain(settings).chain([line(k, "Key sounds", sounds.build(k))]), &footer)
}

fn live(app: &App, k: &Kit) -> El {
    let on = app.core.prefs.live;
    let toggle = Switch::new(on).label("Live input").hide_label().disabled(app.core.status.busy).on_toggle(|app: &mut App| app.core.change(|prefs| prefs.live = !prefs.live));
    let footer = match cfg!(windows) {
        true => "Types the words into your app as you speak and corrects them as it hears more. Your dictation key is then Blah's alone, even if it is Ctrl or Shift. Off, the whole transcript is pasted when you finish.",
        false => "Types the words into your app as you speak and corrects them as it hears more. Off, the whole transcript is pasted when you finish.",
    };
    section(k, "", [line(k, "Live input", toggle.build(k))], footer)
}

fn microphones(app: &App, k: &Kit) -> El {
    let core = &app.core;
    let list = &core.prefs.microphones;
    let preferred = core.preferred_microphone().map(|microphone| &microphone.id);
    let rows = list.iter().enumerate().map(|(index, microphone)| {
        let state = match () {
            () if preferred == Some(&microphone.id) => "Preferred",
            () if !core.is_connected(microphone) => "Disconnected",
            () => "",
        };
        let step = |up: bool, stuck: bool| {
            let (glyph, way) = if up { (&glyphs::CHEVRON_UP, "up") } else { (&glyphs::CHEVRON_DOWN, "down") };
            let button = IconButton::new(glyph).label(format!("Move {} {way}", microphone.name)).help(format!("Move {way}"));
            button.disabled(stuck || core.status.busy).on_press(move |app: &mut App| app.core.move_microphone(index, up)).build(k)
        };
        row()
            .key(microphone.id.clone())
            .w_full()
            .min_h(44.0)
            .px(14.0)
            .gap(10.0)
            .center_y()
            .child(text((index + 1).to_string()).font(k.ty.ui).color(k.c.text_muted).w(20.0))
            .child(text(microphone.name.clone()).font(k.ty.ui).color(k.c.text_base).truncate().grow(1.0).shrink())
            .child(text(state).font(k.ty.caption()).color(k.c.text_muted))
            .child(step(true, index == 0))
            .child(step(false, index + 1 == list.len()))
    });
    let empty = list.is_empty().then(|| cell(text("No microphones connected").font(k.ty.ui).color(k.c.text_muted)));
    section(k, "Microphone priority", rows.chain(empty), "Uses the first available microphone. Changes apply to the next recording.")
}

fn model(app: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let core = &app.core;
    let pack = core.selected_pack();
    let installed: Vec<&str> = models::CATALOG.iter().filter(|pack| core.installed.contains(&pack.id)).map(|pack| pack.name).collect();
    let name = pack.map_or(core.prefs.model.as_str(), |pack| pack.name);
    let missing = format!("{name} · Not downloaded");
    let current = if installed.contains(&name) { name } else { &missing };
    let options: Vec<&str> = installed.iter().copied().chain((current != name).then_some(current)).collect();
    let picker = select(app, "model", "Transcription", &options, |app, name| {
        if let Some(pack) = models::CATALOG.iter().find(|pack| pack.name == name) {
            app.core.use_model(pack.id, None);
        }
    });
    let languages = pack.map(|pack| {
        let boxes = pack.languages.iter().map(|&(code, name)| {
            let checked = core.prefs.languages.iter().any(|language| language == code);
            Checkbox::new(checked).label(name).disabled(core.locked()).on_toggle(move |app: &mut App| app.core.toggle_language(code)).build(k).key(code)
        });
        let hint = "Check the languages you dictate in. With one, Blah always writes that language. With several, it picks for each sentence, which takes a little longer.";
        let title = text("Languages you speak").font(k.ty.ui).color(k.c.text_base);
        col().w_full().px(14.0).py(12.0).gap(10.0).child(title).child(row().w_full().flex_wrap().gaps(8.0, 20.0).children(boxes)).child(caption(k, hint))
    });
    let status = (!core.status.text.is_empty()).then(|| cell(text(core.status.text.clone()).font(k.ty.ui).color(k.c.text_muted).wrap().w_full()));
    let manage = Button::new("Manage models…").on_press(|app: &mut App| go(app, Page::Models));
    let rows = [line(k, "Transcription", picker.current(Some(current)).menu_width(320.0).disabled(core.locked()).build(k, layer))];
    section(k, "Model", rows.into_iter().chain(languages).chain(status).chain([cell(manage.build(k))]), "")
}

fn sounds(app: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let prefs = &app.core.prefs;
    let mut rows = Vec::new();
    for (start, name, sound, volume) in [(true, "Start", prefs.start_sound, prefs.start_volume), (false, "Stop", prefs.stop_sound, prefs.stop_volume)] {
        let (title, lower) = (format!("{name} sound"), name.to_lowercase());
        let picker = select(app, if start { "start-sound" } else { "stop-sound" }, &title, &Sound::ALL.map(Sound::name), move |app, name| {
            let Some(&sound) = Sound::ALL.iter().find(|sound| sound.name() == name) else { return };
            app.core.change(|prefs| *(if start { &mut prefs.start_sound } else { &mut prefs.stop_sound }) = sound);
        });
        let preview = IconButton::new(&PLAY).label(format!("Preview {lower} sound")).help(format!("Preview {lower} sound"));
        let preview = preview.disabled(sound == Sound::Off || app.core.status.busy).on_press(move |app: &mut App| app.core.preview_sound(start));
        rows.push(line(k, &title, row().gap(8.0).center_y().child(picker.current(Some(sound.name())).build(k, layer)).child(preview.build(k))));
        let percent = format!("{:.0}%", volume * 100.0);
        let slider = Slider::new(format!("{lower}-volume"), volume).step(0.01).label(format!("{name} volume")).hide_label().value_text(percent.clone());
        let slider = slider.disabled(sound == Sound::Off).on_change(move |app: &mut App, value, _| {
            app.core.change(|prefs| *(if start { &mut prefs.start_volume } else { &mut prefs.stop_volume }) = value);
        });
        let readout = row().w(42.0).justify_end().child(text(percent).font(k.ty.ui).color(k.c.text_muted));
        rows.push(line(k, &format!("{name} volume"), row().gap(8.0).center_y().child(slider.build(k)).child(readout)));
    }
    let footer = match cfg!(windows) {
        true => "Windows sounds when recording starts and stops. Volume is relative to your PC's output level.",
        false => "macOS sounds when recording starts and stops. Volume is relative to your Mac's output level.",
    };
    section(k, "Recording sounds", rows, footer)
}

fn indicator(app: &App, k: &Kit) -> El {
    let prefs = &app.core.prefs;
    let floating = prefs.indicator != IndicatorStyle::Notch;
    let names = IndicatorStyle::ALL.map(|(_, name)| name);
    let current = IndicatorStyle::ALL.iter().position(|(style, _)| *style == prefs.indicator);
    let style = SegmentedControl::new(&names, current).label("Style").on_pick(|app: &mut App, index, _| {
        let style = IndicatorStyle::ALL[index].0;
        if app.core.prefs.indicator != style {
            app.core.change(|prefs| prefs.indicator = style);
            app.core.preview_indicator();
        }
    });
    let anim_names = IndicatorAnimation::ALL.map(|(_, name)| name);
    let anim_current = IndicatorAnimation::ALL.iter().position(|(animation, _)| *animation == prefs.indicator_animation);
    let animation = SegmentedControl::new(&anim_names, anim_current).label("Animation").on_pick(|app: &mut App, index, _| {
        let animation = IndicatorAnimation::ALL[index].0;
        if app.core.prefs.indicator_animation != animation {
            app.core.change(|prefs| prefs.indicator_animation = animation);
            app.core.preview_indicator();
        }
    });
    let preview = Button::new("Preview").on_press(|app: &mut App| app.core.preview_indicator()).build(k);
    let (detail, footer) = if floating {
        let position = usize::from(prefs.position).min(8);
        let name = col().gap(6.0).items_start().grow(1.0).child(text("Position").font(k.ty.ui).color(k.c.text_base));
        let name = name.child(text(POSITIONS[position]).font(k.ty.caption()).color(k.c.text_muted)).child(preview);
        (row().w_full().px(14.0).py(12.0).gap(16.0).center_y().child(name).child(position_picker(k, position)), "Appears on your active display.")
    } else {
        let footer = "Appears on your active display. Displays without a notch show it at the top center.";
        (line(k, "Grows out of the notch, with a word for what Blah is doing.", preview), footer)
    };
    let mut rows = vec![line(k, "Style", style.build(k))];
    match prefs.indicator {
        IndicatorStyle::Bars => {
            rows.push(size_slider(k, "bars-width", "Width", prefs.bars_width, BARS_WIDTH_RANGE, 2.0, |prefs, v| prefs.bars_width = v));
            rows.push(size_slider(k, "bars-height", "Height", prefs.bars_height, BARS_HEIGHT_RANGE, 1.0, |prefs, v| prefs.bars_height = v));
        }
        IndicatorStyle::Drop => rows.push(line(k, "Color", color_picker(k, prefs.drop_color))),
        IndicatorStyle::Notch => {}
    }
    rows.push(line(k, "Animation", animation.build(k)));
    rows.push(detail);
    section(k, "Recording indicator", rows, footer)
}

fn size_slider(
    k: &Kit,
    key: &'static str,
    title: &'static str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    write: fn(&mut crate::prefs::Prefs, f32),
) -> El {
    let label = format!("{:.0} px", value);
    let slider = Slider::new(key, value).range(range).step(step).label(title).hide_label().value_text(label.clone()).on_change(move |app: &mut App, value, _| {
        app.core.change(|prefs| write(prefs, value));
        app.core.preview_indicator();
    });
    let readout = row().w(44.0).justify_end().child(text(label).font(k.ty.ui).color(k.c.text_muted));
    line(k, title, row().gap(8.0).center_y().child(slider.build(k)).child(readout))
}

/// Three circular dye swatches for the Drop style.
fn color_picker(k: &Kit, selected: DropColor) -> El {
    let swatch = |color: DropColor, name: &'static str| {
        let on = color == selected;
        let (a, b) = match color {
            DropColor::Sky => ([0.22, 0.52, 0.98], [0.82, 0.93, 1.00]),
            DropColor::Sunset => ([1.00, 0.50, 0.14], [0.68, 0.58, 0.94]),
            DropColor::Emerald => ([0.06, 0.44, 0.40], [0.34, 0.94, 0.58]),
        };
        let to_color = |[r, g, b]: [f32; 3]| Color { r: srgb_decode(r), g: srgb_decode(g), b: srgb_decode(b), a: 1.0 };
        let grad = ShapeGradient::linear([0.0, 0.0], [18.0, 18.0], [(0.0, to_color(a)), (1.0, to_color(b))]);
        let shape = Shape::new().rounded_rect_gradient([0.0, 0.0, 18.0, 18.0], 9.0, grad);
        let dot = el().size(18.0, 18.0).radius(9.0).clip_rounded(9.0).border(1.0, Color::WHITE.alpha(0.25)).child(canvas(shape).size(18.0, 18.0));
        let ring = if on { k.c.bg_accent } else { Color::TRANSPARENT };
        let target = el().size(24.0, 24.0).radius(12.0).border(1.5, ring).center().child(dot);
        let target = target.key(name).role("radio").label(name).help(name).checked(on).focusable(true);
        k.focus_ring(target, 2.0, 0.0).radius(12.0).on_press(move |app: &mut App| {
            if app.core.prefs.drop_color != color {
                app.core.change(|prefs| prefs.drop_color = color);
            }
            app.core.preview_indicator();
        })
    };
    row().gap(8.0).center_y().role("radiogroup").label("Color").children(DropColor::ALL.into_iter().map(|(color, name)| swatch(color, name)))
}

/// Nine places on a display, laid out as they are on it.
fn position_picker(k: &Kit, selected: usize) -> El {
    let dot = |position: usize| {
        let on = position == selected;
        let (ring, halo) = if on { (k.c.bg_accent, k.alpha(k.c.bg_accent, 0.2)) } else { (k.c.border_strong, rune::Color::TRANSPARENT) };
        let mark = on.then(|| el().size(8.0, 8.0).radius(4.0).fill(k.c.bg_accent));
        let ring = el().size(14.0, 14.0).radius(7.0).border(1.5, ring).center().children(mark);
        let target = el().size(30.0, 26.0).center().child(el().size(24.0, 24.0).radius(12.0).fill(halo).center().child(ring));
        let target = target.key(POSITIONS[position]).role("radio").label(POSITIONS[position]).help(POSITIONS[position]).checked(on).focusable(true);
        k.focus_ring(target, 2.0, 0.0).radius(8.0).on_press(move |app: &mut App| {
            app.core.change(|prefs| prefs.position = position as u8);
            app.core.preview_indicator();
        })
    };
    let rows = (0..3).map(|line| row().gap(29.0).children((0..3).map(|column| dot(line * 3 + column))));
    col().gap(5.0).padding(9.0).radius(12.0).fill(k.c.layer_02).border(1.0, k.c.border_muted).role("radiogroup").label("Position").children(rows)
}
