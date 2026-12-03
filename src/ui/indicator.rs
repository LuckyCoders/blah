//! The recording indicator, floating over other apps: a small pill of bars that jump with
//! the voice, or a shape grown out of the notch.

mod bars;
mod drop;

use crate::app::App;
use crate::prefs::{DEFAULT_BARS_HEIGHT, DEFAULT_BARS_WIDTH, DropColor, IndicatorStyle};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEvent, NSScreen};
use rune::color::srgb_decode;
use rune::{
    AppSpec, Color, Cx, El, Live, OverlayHandle, OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec, Path, Shape, Spring,
    TextStyle, Tx, WindowSpec, canvas, canvas_with, col, el, row, text,
};
use std::cell::Cell;

/// What dictation is doing, as the indicator shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Listening,
    /// Recording after a double tap, until the key is tapped again.
    HandsFree,
    Transcribing,
    Pasting,
    /// Something went wrong, or nothing was heard. The text is in `Look::notice`.
    Notice,
    /// Shown from Settings, with a made-up voice level.
    Preview,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub style: IndicatorStyle,
    pub drop_color: DropColor,
    pub bars_size: (f32, f32),
    /// Orb position: 0 is top left, 4 the center, 8 bottom right.
    pub position: u8,
    pub phase: Phase,
    pub notice: Option<String>,
}

/// The indicator, shown and hidden from the dictation thread.
#[derive(Clone)]
pub struct Indicator {
    level: Live<f32>,
    overlay: OverlayHandle<Hud>,
}

impl Indicator {
    /// Adds the overlay to the app. Call once, before the app runs.
    pub fn install(app: &mut rune::App<App>) -> Indicator {
        let level = Live::new(0.0);
        let spec = OverlaySpec::new("Blah indicator", WINDOW, view).options(OverlayOptions { input: OverlayInput::None, ..Default::default() }).poll(poll);
        let overlay = app.overlay(spec, Hud { level: level.clone(), ..Hud::new() });
        // Headless runs draw no overlays, so snapshots draw the same view in a window:
        // `--window indicator --scene notch-listening --snap out.png --at 1`.
        if rune::is_headless() {
            app.window(WindowSpec::new("indicator", AppSpec { scenes: SCENES, poll: Some(poll), ..AppSpec::new("Indicator", (420.0, 240.0), Hud::new, backdrop) }));
        }
        Indicator { level, overlay }
    }

    /// The voice level from 0 to 1, set from the audio thread while listening.
    pub fn level(&self) -> &Live<f32> {
        &self.level
    }

    /// Shows the indicator, or updates it while shown. It stays on the display it first
    /// appeared on until hidden.
    pub fn show(&self, look: Look) {
        let overlay = self.overlay.clone();
        self.overlay.update(move |hud, tx| hud.show(look, &overlay, tx));
    }

    pub fn hide(&self) {
        // Queued behind any `show`, so a quick show and hide end hidden.
        let overlay = self.overlay.clone();
        self.overlay.update(move |hud, _| {
            hud.look = None;
            overlay.hide();
        });
    }
}

/// The bars' window. It is larger than the pill so a notice fits without moving the window:
/// the pill sits in the corner or on the edge that `Look::position` names.
const WINDOW: (f32, f32) = (NOTICE_WIDTH, 76.0 + 6.0 + 6.0 * NOTICE_LINE + 20.0);
const NOTICE_WIDTH: f32 = 280.0;
const NOTICE_LINE: f32 = 16.0;
/// How far the notch shape curves outward where it meets the top of the display.
const EAR: f32 = 8.0;
const NO_SPEECH: &str = "No speech was detected.";
/// `NSWindow.Level.floating`, and two above `.mainMenu` so the notch shape covers the menu bar.
const FLOATING: isize = 3;
const ABOVE_MENU_BAR: isize = 26;
/// Seconds between steps of the animation.
const FRAME: f64 = 1.0 / 60.0;

/// The overlay's state. It changes on the UI thread only.
struct Hud {
    /// What is shown. Nothing while hidden.
    look: Option<Look>,
    level: Live<f32>,
    screen: Screen,
    /// The frame clock at the last step of the animation, in seconds.
    clock: f64,
    /// Seconds since the indicator appeared.
    age: f32,
    /// The voice level, eased so the ripple does not jump with every block of audio.
    voice: f32,
    /// 0 while recording and 1 while transcribing or pasting, eased between the two.
    processing: f32,
    /// The colors the sphere is fading from, and how far it is into the phase's own.
    from: Palette,
    fade: f32,
    /// Reduce Motion is on. Rune tells only the view, which notes it here for `poll`.
    still: Cell<bool>,
    /// Continuous fluid drift time for the Drop indicator.
    flow: f32,
    /// Integrated rotational stir angle for the Drop indicator; speaking stirs it faster.
    stir: f32,
    /// Rotational fluid velocity for the Drop, giving speech stirring smooth liquid inertia.
    stir_vel: f32,
    /// Smoothed voice energy for the Drop's turbulence, with fast attack and liquid decay.
    turbulence: f32,
    /// Rolling radial voice energy trail for the Liquid Glass Bars indicator (index 0 = center).
    wave: [f32; 24],
    /// Current interpolated Drop fluid palette, easing smoothly between phases.
    drop_colors: drop::FluidPalette,
}

impl Hud {
    fn new() -> Hud {
        // A notched display, for snapshots. A real one replaces it when the indicator shows.
        let screen = Screen { frame: [0.0, 0.0, 1512.0, 982.0], visible: [0.0, 32.0, 1512.0, 950.0], notch: (185.0, 32.0) };
        Hud {
            look: None,
            level: Live::new(0.0),
            screen,
            clock: 0.0,
            age: 0.0,
            voice: 0.0,
            processing: 0.0,
            from: LISTENING,
            fade: 1.0,
            still: Cell::new(false),
            flow: 0.0,
            stir: 0.0,
            stir_vel: 0.0,
            turbulence: 0.0,
            wave: [0.0; 24],
            drop_colors: drop::DROP_SKY,
        }
    }

    fn show(&mut self, look: Look, overlay: &OverlayHandle<Hud>, tx: &mut Tx) {
        // The indicator steps its own animation. Rune's springs on top would draw every frame.
        tx.instant();
        let shown = self.look.take();
        match &shown {
            None => {
                let Some(screen) = screen_under_pointer() else { return };
                (self.screen, self.clock, self.age, self.voice, self.turbulence, self.stir_vel) = (screen, tx.clock(), 0.0, 0.0, 0.0, 0.0);
                self.wave = [0.0; 24];
                (self.processing, self.fade) = (processing(look.phase), 1.0);
                self.drop_colors = drop::fluid_palette(&look);
            }
            Some(shown) if palette(shown.phase) != palette(look.phase) => (self.from, self.fade) = (self.colors(shown.phase), 0.0),
            Some(_) => {}
        }
        if shown.as_ref().is_none_or(|shown| (shown.style, shown.position) != (look.style, look.position)) {
            let (level, [x, y, width, height]) = self.screen.place(&look);
            overlay.set_macos_level(level);
            overlay.set_placement(Some(OverlayPlacement::Rect { x, y, width, height }));
        }
        if shown.is_none() {
            join_every_desktop(overlay);
            overlay.show();
        }
        self.look = Some(look);
    }

    /// The sphere's colors now, part way through a fade.
    fn colors(&self, phase: Phase) -> Palette {
        let to = palette(phase);
        [0, 1].map(|end| [0, 1, 2].map(|channel| self.from[end][channel] + (to[end][channel] - self.from[end][channel]) * self.fade))
    }

    /// The particle sphere as it is now, or in one still pose for the phase under Reduce Motion.
    fn sphere(&self, look: &Look, size: f32) -> El {
        let mark = look.phase == Phase::Notice;
        match self.still.get() {
            true => sphere(size, 1.7, 0.0, processing(look.phase), palette(look.phase), mark),
            false => sphere(size, self.age, self.voice, self.processing, self.colors(look.phase), mark),
        }
    }
}

/// Makes the indicator's panel appear on every desktop again. Rune sets this when it makes
/// the panel, but the setting has been seen to be gone later, cause unknown, which leaves the
/// indicator on the one desktop it last showed on. Rune repairs the panel's desktops before
/// each show only while the setting is still there, so it is set again first.
fn join_every_desktop(overlay: &OverlayHandle<Hud>) {
    use objc2_app_kit::NSWindowCollectionBehavior as Behavior;
    let (Some(mtm), Some(number)) = (MainThreadMarker::new(), overlay.window_number()) else { return };
    if let Some(panel) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number as isize) {
        // The same set Rune gives its overlays.
        panel.setCollectionBehavior(Behavior::CanJoinAllSpaces | Behavior::Stationary | Behavior::IgnoresCycle | Behavior::FullScreenAuxiliary | Behavior::CanJoinAllApplications);
    }
}

/// A display, in points from the top left of the primary display.
#[derive(Clone, Copy)]
struct Screen {
    frame: [f32; 4],
    /// The frame without the menu bar and the Dock.
    visible: [f32; 4],
    /// The notch's size, or a notch-like area in the menu bar on displays without one.
    notch: (f32, f32),
}

impl Screen {
    /// The window level and frame for `look`: the bars' window on a 3 by 3 grid, 16 points
    /// inside the visible frame, and the notch's at the top center, over the menu bar.
    fn place(&self, look: &Look) -> (isize, [f32; 4]) {
        match look.style {
            IndicatorStyle::Bars | IndicatorStyle::Drop => {
                let [x, y, width, height] = self.visible;
                let (column, row) = (f32::from(look.position % 3), f32::from(look.position / 3));
                let (free_x, free_y) = ((width - 32.0 - WINDOW.0).max(0.0), (height - 32.0 - WINDOW.1).max(0.0));
                (FLOATING, [x + 16.0 + free_x * column / 2.0, y + 16.0 + free_y * row / 2.0, WINDOW.0, WINDOW.1])
            }
            IndicatorStyle::Notch => {
                // Wide and tall enough for a problem's text under the word.
                let (width, height) = (self.notch.0.max(300.0 + 32.0) + 2.0 * EAR, self.notch.1 + 26.0 + 10.0 + 6.0 + 5.0 * NOTICE_LINE);
                (ABOVE_MENU_BAR, [self.frame[0] + (self.frame[2] - width) / 2.0, self.frame[1], width, height])
            }
        }
    }
}

/// The display under the pointer. Rune can place an overlay there but does not say which
/// display it chose, where its menu bar and Dock are, or whether it has a notch, so this asks
/// AppKit. It answers on the main thread only.
fn screen_under_pointer() -> Option<Screen> {
    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm);
    // AppKit measures up from the bottom left of the primary display, Rune down from its top left.
    let primary = screens.iter().next()?.frame().size.height;
    let pointer = NSEvent::mouseLocation();
    let holds_pointer = |screen: &NSScreen| {
        let frame = screen.frame();
        (frame.origin.x..frame.origin.x + frame.size.width).contains(&pointer.x) && (frame.origin.y..frame.origin.y + frame.size.height).contains(&pointer.y)
    };
    let screen = screens.iter().find(|screen| holds_pointer(screen)).or_else(|| NSScreen::mainScreen(mtm))?;
    let (frame, visible) = (screen.frame(), screen.visibleFrame());
    let (top, left, right) = (screen.safeAreaInsets().top, screen.auxiliaryTopLeftArea().size.width, screen.auxiliaryTopRightArea().size.width);
    let notch = if top > 0.0 && left > 0.0 && right > 0.0 {
        (frame.size.width - left - right, top)
    } else {
        let menu_bar = frame.origin.y + frame.size.height - visible.origin.y - visible.size.height;
        (180.0, menu_bar.max(24.0))
    };
    let from_top = |x: f64, y: f64, width: f64, height: f64| [x as f32, (primary - y - height) as f32, width as f32, height as f32];
    Some(Screen {
        frame: from_top(frame.origin.x, frame.origin.y, frame.size.width, frame.size.height),
        visible: from_top(visible.origin.x, visible.origin.y, visible.size.width, visible.size.height),
        notch: (notch.0 as f32, notch.1 as f32),
    })
}

/// Particle colors in sRGB, from one end of the tone range to the other.
type Palette = [[f32; 3]; 2];

const LISTENING: Palette = [[0.94, 0.67, 0.99], [0.51, 0.55, 0.97]];
const TRANSCRIBING: Palette = [[0.35, 0.55, 1.00], [0.55, 0.72, 1.00]];
const PASTING: Palette = [[0.35, 0.90, 0.55], [0.45, 0.95, 0.75]];
const NOTICE: Palette = [[1.00, 0.36, 0.26], [1.00, 0.56, 0.32]];

fn palette(phase: Phase) -> Palette {
    match phase {
        Phase::Listening | Phase::HandsFree | Phase::Preview => LISTENING,
        Phase::Transcribing => TRANSCRIBING,
        Phase::Pasting => PASTING,
        Phase::Notice => NOTICE,
    }
}

/// 1 while the sphere contracts and pulses, 0 while it ripples with the voice.
fn processing(phase: Phase) -> f32 {
    if matches!(phase, Phase::Transcribing | Phase::Pasting) { 1.0 } else { 0.0 }
}

/// One word for what dictation is doing. Every phase has its own.
fn word(look: &Look) -> &'static str {
    match look.phase {
        Phase::Listening => "Listening",
        Phase::HandsFree => "Hands-free",
        Phase::Transcribing => "Transcribing",
        Phase::Pasting => "Pasting",
        Phase::Preview => "Preview",
        Phase::Notice if look.notice.as_deref() == Some(NO_SPEECH) => "Nothing detected",
        Phase::Notice => "Problem",
    }
}

/// The notice to spell out under the word. "Nothing detected" already says the other one.
fn problem(look: &Look, lines: usize) -> Option<El> {
    let notice = look.notice.as_ref().filter(|notice| *notice != NO_SPEECH)?;
    Some(text(notice.clone()).font(TextStyle::new(12.0, 400.0).lh(NOTICE_LINE)).color(Color::WHITE.alpha(0.85)).wrap().max_lines(lines))
}

/// Steps the animation 30 times a second while shown. Hidden, it asks for no more frames.
fn poll(hud: &mut Hud, clock: f64, tx: &mut Tx) -> bool {
    let Some(look) = &hud.look else { return false };
    let step = clock - hud.clock;
    if step < FRAME {
        // A frame something else asked for. Stepping on it too would start a second rhythm.
        tx.wake_at(hud.clock + FRAME);
        return false;
    }
    tx.wake_at(clock + FRAME);
    tx.instant();
    hud.clock = clock;
    let step = step.min(0.1) as f32;
    hud.age += step;
    // A made-up voice for the preview: syllables in short bursts, so a mouth has something to say.
    let pretend = (0.5 + 0.5 * (hud.age * 11.0).sin()) * (0.5 + 0.5 * (hud.age * 2.3).sin()).powi(2) * 0.7;
    let level = if look.phase == Phase::Preview { pretend } else { hud.level.get() };
    hud.voice += (level - hud.voice) * (1.0 - (-step / 0.05).exp());
    hud.processing += (processing(look.phase) - hud.processing).clamp(-step / 0.3, step / 0.3);
    hud.fade = (hud.fade + step / 0.35).min(1.0);
    // Voice energy with quick attack and velvety fluid decay so stirring lingers naturally.
    let target_turb = if matches!(look.phase, Phase::Listening | Phase::HandsFree | Phase::Preview) {
        (hud.voice * 2.8).clamp(0.0, 1.0).powf(0.75)
    } else {
        0.0
    };
    let tau = if target_turb > hud.turbulence { 0.07 } else { 0.34 };
    hud.turbulence += (target_turb - hud.turbulence) * (1.0 - (-step / tau).exp());
    // Viscous liquid inertia: speaking pushes rotational velocity up, then fluid drag eases it down.
    let target_vel = 0.18 + hud.turbulence * 2.8 + hud.processing * 1.1;
    let vel_tau = if target_vel > hud.stir_vel { 0.10 } else { 0.55 };
    hud.stir_vel += (target_vel - hud.stir_vel) * (1.0 - (-step / vel_tau).exp());
    hud.flow += step * (0.24 + hud.turbulence * 1.05 + hud.processing * 0.65);
    hud.stir += step * hud.stir_vel;
    // Propagate voice energy outward along the 21 bars so syllables ripple gracefully from center.
    let bar_energy = if matches!(look.phase, Phase::Listening | Phase::HandsFree | Phase::Preview) {
        (hud.voice * 3.8).clamp(0.0, 1.0).powf(0.62)
    } else {
        0.0
    };
    let wave_follow = 1.0 - (-step / 0.032).exp();
    hud.wave[0] += (bar_energy - hud.wave[0]) * (1.0 - (-step / 0.025).exp());
    for slot in 1..hud.wave.len() {
        let prev = hud.wave[slot - 1];
        hud.wave[slot] += (prev - hud.wave[slot]) * wave_follow;
    }
    // Smoothly blend the Drop's 5 fluid colors toward the active palette.
    let target_colors = drop::fluid_palette(look);
    let blend = 1.0 - (-step / 0.16).exp();
    for (current, target) in hud.drop_colors.iter_mut().zip(target_colors) {
        for (c, t) in current.iter_mut().zip(target) {
            *c += (t - *c) * blend;
        }
    }
    // Reduce Motion shows one still pose for each phase, so there is nothing new to draw.
    !hud.still.get()
}

fn view(hud: &Hud, cx: &mut Cx<Hud>) -> El {
    let Some(look) = &hud.look else { return el() };
    hud.still.set(cx.is_reduced_motion());
    // One visual for each style. A new style is a function here and a window in `Screen::place`.
    let visual = match look.style {
        IndicatorStyle::Bars => placed(look, bars::bars(hud, look, cx.system_dark())),
        IndicatorStyle::Drop => placed(look, drop::drop(hud, look)),
        IndicatorStyle::Notch => notch(hud, look),
    };
    visual.label(look.notice.clone().unwrap_or_else(|| word(look).to_owned()))
}

/// Puts a visual, and a problem's text on a card under it, in the corner or on the edge of
/// the window that `Look::position` names.
fn placed(look: &Look, capsule: El) -> El {
    let (column, row_index) = (look.position % 3, look.position / 3);
    let card = problem(look, 6).map(|words| el().w(NOTICE_WIDTH).padding(10.0).radius(10.0).fill(Color::BLACK.alpha(0.8)).child(words.w_full()));
    let stack = col().gap(6.0).child(capsule).children(card);
    let stack = match column {
        0 => stack.items_start(),
        1 => stack.items_center(),
        _ => stack.items_end(),
    };
    let root = col().w_full().h_full().child(stack);
    let root = match column {
        0 => root.items_start(),
        1 => root.items_center(),
        _ => root.items_end(),
    };
    match row_index {
        0 => root.justify_start(),
        1 => root.justify_center(),
        _ => root.justify_end(),
    }
}

/// The notch, grown downward in black, with the sphere, a word, and a problem's text under them.
fn notch(hud: &Hud, look: &Look) -> El {
    // The shape springs open: it grows down from just over half its height as its words fade in.
    let open = if hud.still.get() { 1.0 } else { Spring::new(0.35, 0.15).sample(0.0, 0.0, 1.0, hud.age).0 };
    let (width, height) = hud.screen.notch;
    let title = text(word(look)).font(TextStyle::new(13.0, 600.0)).color(Color::WHITE);
    let words = col().gap(6.0).items_center().px(16.0).pb(10.0).opacity(open.clamp(0.0, 1.0));
    let words = words.child(row().gap(8.0).center_y().child(hud.sphere(look, 26.0)).child(title)).children(problem(look, 5).map(|words| words.w(300.0)));
    let shape = canvas_with(move |[width, height], _| notch_shape(width, height * (0.55 + 0.45 * open))).absolute(0.0, 0.0).w_full().h_full();
    let notch = el().px(EAR).child(shape).child(col().min_w(width).pt(height).items_center().child(words));
    col().w_full().h_full().items_center().child(notch)
}

/// A notch outline: flush with the top edge, curving outward at the top corners and rounded at the bottom.
fn notch_shape(width: f32, height: f32) -> Shape {
    let radius = 16f32.min((height - EAR) / 2.0);
    let (left, right) = (EAR, width - EAR);
    let path = Path::new()
        .move_to([0.0, 0.0])
        .line_to([width, 0.0])
        .quad_to([right, 0.0], [right, EAR])
        .line_to([right, height - radius])
        .quad_to([right, height], [right - radius, height])
        .line_to([left + radius, height])
        .quad_to([left, height], [left, height - radius])
        .line_to([left, EAR])
        .quad_to([left, 0.0], [0.0, 0.0])
        .close();
    Shape::new().fill_path(&path, Color::BLACK)
}

/// The particle sphere: 200 points on a Fibonacci sphere, turning. It ripples with the voice
/// while recording, and contracts and pulses while processing. `mark` draws an exclamation mark
/// over it. Adapted from VoiceOrbs' MIT-licensed Particles Orb by Alexis Munoz, drawn for 36
/// points and scaled to `size`.
fn sphere(size: f32, time: f32, level: f32, processing: f32, palette: Palette, mark: bool) -> El {
    let scale = size / 36.0;
    let voice = level.clamp(0.0, 1.0) * (1.0 - processing);
    let (sin_y, cos_y) = (time * 0.65).sin_cos();
    let (sin_x, cos_x) = 0.32f32.sin_cos();
    let contraction = processing * (0.22 + 0.12 * (time * 2.6 + 1.0).sin());
    let radius = 12.0 * (1.0 + 0.0125 * (time * 1.1).sin() + voice * 0.16 - contraction);
    let mut shape = Shape::new();
    for index in 0..200 {
        let i = index as f32;
        let height = 1.0 - i / 199.0 * 2.0;
        let ring = (1.0 - height * height).max(0.0).sqrt();
        let (sin_t, cos_t) = (std::f32::consts::PI * (3.0 - 5f32.sqrt()) * i).sin_cos();
        let (px, pz) = (cos_t * ring, sin_t * ring);
        let phase = (i * 0.618_034).fract() * std::f32::consts::TAU;
        let tone = (i * 0.543_689).fract();
        let x = px * cos_y - pz * sin_y;
        let z = px * sin_y + pz * cos_y;
        let y = height * cos_x - z * sin_x;
        let depth = (height * sin_x + z * cos_x + 1.0) / 2.0;
        let ripple = (1.0 - processing) * (0.045 + voice * 0.24) * (height * 4.5 - time * 6.5).sin();
        let pulse = processing * 0.16 * (0.5 + 0.5 * (phase + time * 3.1).sin());
        let distance = radius * (1.0 + ripple - pulse) * (0.65 + depth * 0.45);
        let dot = (0.25 + depth * 0.43) * scale;
        let [r, g, b] = [0, 1, 2].map(|channel| srgb_decode(palette[0][channel] + (palette[1][channel] - palette[0][channel]) * tone));
        let color = Color { r, g, b, a: 0.16 + depth * depth * 0.84 };
        let center = [size / 2.0 + x * distance * scale, size / 2.0 + y * distance * scale];
        shape = shape.rounded_rect([center[0] - dot, center[1] - dot, dot * 2.0, dot * 2.0], dot, color);
    }
    if mark {
        let x = size / 2.0;
        shape = shape.line([x, 14.2 * scale], [x, 18.8 * scale], 1.8 * scale, rune::LineCap::Round, Color::WHITE);
        shape = shape.line([x, 22.0 * scale], [x, 22.0 * scale], 1.9 * scale, rune::LineCap::Round, Color::WHITE);
    }
    canvas(shape).size(size, size)
}

/// The indicator over something like a desktop, for snapshots.
fn backdrop(hud: &Hud, cx: &mut Cx<Hud>) -> El {
    let fill = if cx.system_dark() { rune::oklch(0.32, 0.04, 255.0) } else { rune::oklch(0.78, 0.05, 255.0) };
    el().w_full().h_full().fill(fill).child(view(hud, cx))
}

fn sample(hud: &mut Hud, style: IndicatorStyle, phase: Phase, notice: Option<&str>) {
    sample_drop(hud, style, DropColor::Sky, phase, notice);
}

fn sample_drop(hud: &mut Hud, style: IndicatorStyle, drop_color: DropColor, phase: Phase, notice: Option<&str>) {
    sample_sized(hud, style, drop_color, (DEFAULT_BARS_WIDTH, DEFAULT_BARS_HEIGHT), phase, notice);
}

fn sample_sized(hud: &mut Hud, style: IndicatorStyle, drop_color: DropColor, bars_size: (f32, f32), phase: Phase, notice: Option<&str>) {
    let look = Look { style, drop_color, bars_size, position: 7, phase, notice: notice.map(str::to_owned) };
    hud.drop_colors = drop::fluid_palette(&look);
    hud.look = Some(look);
    hud.processing = processing(phase);
    hud.level.set(0.25);
    hud.voice = 0.5;
    hud.turbulence = if matches!(phase, Phase::Listening | Phase::HandsFree | Phase::Preview) { 0.55 } else { 0.0 };
    hud.wave = if matches!(phase, Phase::Listening | Phase::HandsFree | Phase::Preview) { [0.78; 24] } else { [0.0; 24] };
}

const PROBLEM: Option<&str> = Some("Could not paste the transcript. Allow Accessibility for Blah in System Settings.");

/// Both styles in their phases, for `--window indicator --scene NAME`.
const SCENES: &[(&str, fn(&mut Hud))] = &[
    ("notch-listening", |hud| sample(hud, IndicatorStyle::Notch, Phase::Listening, None)),
    ("notch-hands-free", |hud| sample(hud, IndicatorStyle::Notch, Phase::HandsFree, None)),
    ("notch-transcribing", |hud| sample(hud, IndicatorStyle::Notch, Phase::Transcribing, None)),
    ("notch-pasting", |hud| sample(hud, IndicatorStyle::Notch, Phase::Pasting, None)),
    ("notch-nothing-detected", |hud| sample(hud, IndicatorStyle::Notch, Phase::Notice, Some(NO_SPEECH))),
    ("notch-problem", |hud| sample(hud, IndicatorStyle::Notch, Phase::Notice, PROBLEM)),
    ("notch-preview", |hud| sample(hud, IndicatorStyle::Notch, Phase::Preview, None)),
    ("drop-sky", |hud| sample_drop(hud, IndicatorStyle::Drop, DropColor::Sky, Phase::Listening, None)),
    ("drop-sunset", |hud| sample_drop(hud, IndicatorStyle::Drop, DropColor::Sunset, Phase::Listening, None)),
    ("drop-emerald", |hud| sample_drop(hud, IndicatorStyle::Drop, DropColor::Emerald, Phase::Listening, None)),
    ("drop-problem", |hud| sample_drop(hud, IndicatorStyle::Drop, DropColor::Sky, Phase::Notice, PROBLEM)),
    ("bars-listening", |hud| sample(hud, IndicatorStyle::Bars, Phase::Listening, None)),
    ("bars-compact", |hud| sample_sized(hud, IndicatorStyle::Bars, DropColor::Sky, (78.0, 24.0), Phase::Listening, None)),
    ("bars-wide", |hud| sample_sized(hud, IndicatorStyle::Bars, DropColor::Sky, (196.0, 46.0), Phase::Listening, None)),
    ("bars-transcribing", |hud| sample(hud, IndicatorStyle::Bars, Phase::Transcribing, None)),
    ("bars-pasting", |hud| sample(hud, IndicatorStyle::Bars, Phase::Pasting, None)),
    ("bars-nothing-detected", |hud| sample(hud, IndicatorStyle::Bars, Phase::Notice, Some(NO_SPEECH))),
    ("bars-problem", |hud| sample(hud, IndicatorStyle::Bars, Phase::Notice, PROBLEM)),
    ("bars-preview", |hud| sample(hud, IndicatorStyle::Bars, Phase::Preview, None)),
];
