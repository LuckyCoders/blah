//! The recording indicator, floating over other apps: a small pill of bars that jump with
//! the voice, or a shape grown out of the notch.

mod bars;
mod drop;

use crate::app::App;
use crate::platform;
use crate::prefs::{DEFAULT_BARS_HEIGHT, DEFAULT_BARS_WIDTH, DropColor, IndicatorAnimation, IndicatorStyle};
use rune::color::srgb_decode;
use rune::{
    AppSpec, Color, Cx, DisplayTarget, El, Live, OverlayHandle, OverlayInput, OverlayOptions, OverlayPlacement, OverlaySpec, Path, Shape, Spring,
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
    pub animation: IndicatorAnimation,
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
        let spec = OverlaySpec::new("Blah indicator", WINDOW, view)
            .options(OverlayOptions { input: OverlayInput::None, ..Default::default() })
            // Tear down the native overlay panel when hidden so macOS WindowServer / Stage Manager
            // cannot strand a reused panel on a previous Space or blank Mission Control thumbnails.
            .release_gpu_when_hidden()
            .poll(poll);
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
        self.overlay.update(move |hud, tx| hud.hide(&overlay, tx));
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
/// `NSWindow.Level.statusBar` for floating pills (above Stage Manager and fullscreen windows
/// without covering the menu bar), and two above `.mainMenu` so the notch covers the menu bar.
const STATUS_LEVEL: isize = 25;
const ABOVE_MENU_BAR: isize = 26;
/// Seconds between steps of the animation.
const FRAME: f64 = 1.0 / 60.0;
const FADE_IN_DURATION: f32 = 0.18;
const FADE_OUT_DURATION: f32 = 0.16;
const ZOOM_OPACITY_IN_DURATION: f32 = 0.14;
const ZOOM_OUT_DURATION: f32 = 0.18;
const ZOOM_MIN_SCALE: f32 = 0.72;
/// How often to check whether the visible macOS panel drifted off the active Space.
#[cfg(target_os = "macos")]
const SPACE_CHECK_INTERVAL: f64 = 0.12;

/// Instantaneous appear/disappear transform values for the indicator.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    opacity: f32,
    scale: f32,
    /// Notch drop-down expansion: 0 is retracted into the top edge, 1 is fully open.
    open: f32,
}

impl Motion {
    const SETTLED: Self = Self { opacity: 1.0, scale: 1.0, open: 1.0 };
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Visibility {
    Visible,
    Exiting { elapsed: f32, from: Motion },
}

fn exit_duration(animation: IndicatorAnimation) -> f32 {
    match animation {
        IndicatorAnimation::None => 0.0,
        IndicatorAnimation::Fade => FADE_OUT_DURATION,
        IndicatorAnimation::Zoom => ZOOM_OUT_DURATION,
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn sample_motion(animation: IndicatorAnimation, visibility: Visibility, enter_age: f32, enter_from: Option<Motion>, reduced_motion: bool) -> Motion {
    if reduced_motion || animation == IndicatorAnimation::None {
        return Motion::SETTLED;
    }
    match visibility {
        Visibility::Visible => match animation {
            IndicatorAnimation::None => Motion::SETTLED,
            IndicatorAnimation::Fade => {
                let t = ease_out_cubic(enter_age / FADE_IN_DURATION);
                let from = enter_from.map_or(0.0, |m| m.opacity);
                Motion { opacity: lerp(from, 1.0, t), scale: 1.0, open: 1.0 }
            }
            IndicatorAnimation::Zoom => {
                let t_op = ease_out_cubic(enter_age / ZOOM_OPACITY_IN_DURATION);
                let from_opacity = enter_from.map_or(0.0, |m| m.opacity);
                let from_scale = enter_from.map_or(ZOOM_MIN_SCALE, |m| m.scale);
                let from_open = enter_from.map_or(0.0, |m| m.open);
                let opacity = lerp(from_opacity, 1.0, t_op);
                let scale = Spring::new(0.28, 0.20).sample(from_scale, 0.0, 1.0, enter_age).0.max(0.0);
                let open = Spring::new(0.32, 0.18).sample(from_open, 0.0, 1.0, enter_age).0;
                Motion { opacity, scale, open }
            }
        },
        Visibility::Exiting { elapsed, from } => {
            let duration = exit_duration(animation);
            let t = if duration > 0.0 { ease_out_cubic(elapsed / duration) } else { 1.0 };
            match animation {
                IndicatorAnimation::None => Motion { opacity: 0.0, scale: 1.0, open: 0.0 },
                IndicatorAnimation::Fade => Motion { opacity: lerp(from.opacity, 0.0, t), scale: 1.0, open: 1.0 },
                IndicatorAnimation::Zoom => Motion {
                    opacity: lerp(from.opacity, 0.0, t),
                    scale: lerp(from.scale, ZOOM_MIN_SCALE, t),
                    open: lerp(from.open, 0.0, t),
                },
            }
        }
    }
}

/// The overlay's state. It changes on the UI thread only.
struct Hud {
    /// What is shown. Nothing while hidden.
    look: Option<Look>,
    /// Handle to the live overlay while shown or exiting, for `hide()` and Space checks in `poll`.
    overlay: Option<OverlayHandle<Hud>>,
    level: Live<f32>,
    screen: Screen,
    /// The frame clock at the last step of the animation, in seconds.
    clock: f64,
    /// Clock time of the last macOS active-Space check while shown.
    #[cfg(target_os = "macos")]
    last_space_check: f64,
    /// Forces an active-Space re-order on the next poll (e.g. after a coalesced hide/show).
    #[cfg(target_os = "macos")]
    force_space_rejoin: bool,
    /// Seconds since the indicator appeared.
    age: f32,
    /// Seconds since the current appear animation started.
    enter_age: f32,
    /// Starting values when a show interrupts an exit animation mid-flight.
    enter_from: Option<Motion>,
    /// Whether the indicator is visible or playing its disappear animation.
    visibility: Visibility,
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
        let screen = Screen { display: None, frame: [0.0, 0.0, 1512.0, 982.0], visible: [0.0, 32.0, 1512.0, 950.0], notch: (185.0, 32.0) };
        Hud {
            look: None,
            overlay: None,
            level: Live::new(0.0),
            screen,
            clock: 0.0,
            #[cfg(target_os = "macos")]
            last_space_check: f64::NEG_INFINITY,
            #[cfg(target_os = "macos")]
            force_space_rejoin: false,
            age: 0.0,
            enter_age: 0.0,
            enter_from: None,
            visibility: Visibility::Visible,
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
        let was_exiting = matches!(self.visibility, Visibility::Exiting { .. });
        let mut screen_changed = false;
        match &shown {
            None => {
                let Some(screen) = platform::active_screen() else { return };
                (self.screen, self.clock, self.age, self.enter_age, self.voice, self.turbulence, self.stir_vel) = (screen, tx.clock(), 0.0, 0.0, 0.0, 0.0, 0.0);
                self.enter_from = None;
                self.visibility = Visibility::Visible;
                self.wave = [0.0; 24];
                (self.processing, self.fade) = (processing(look.phase), 1.0);
                self.drop_colors = drop::fluid_palette(&look);
                #[cfg(target_os = "macos")]
                {
                    self.last_space_check = f64::NEG_INFINITY;
                    // If a previous hide coalesced with this show in the same turn, Rune's panel is
                    // still alive and `show_fading()` will early-return; force an active-Space rejoin.
                    self.force_space_rejoin = overlay.window_number().is_some();
                }
            }
            Some(prev) => {
                if was_exiting {
                    // Cancel the exit and smoothly animate back in from its current state.
                    self.enter_from = Some(self.motion(prev));
                    self.enter_age = 0.0;
                    self.visibility = Visibility::Visible;
                } else if prev.animation != look.animation {
                    // Replay the appear animation when the user changes the animation setting.
                    self.enter_from = None;
                    self.enter_age = 0.0;
                }
                // Re-check the active display when a new recording or preview starts without an
                // intervening hide (e.g. starting dictation while a notice or preview is still up).
                let new_session = was_exiting
                    || (matches!(look.phase, Phase::Listening | Phase::HandsFree | Phase::Preview)
                        && (look.phase == Phase::Preview || !matches!(prev.phase, Phase::Listening | Phase::HandsFree)));
                if new_session && let Some(screen) = platform::active_screen() && screen != self.screen {
                    self.screen = screen;
                    screen_changed = true;
                    #[cfg(target_os = "macos")]
                    {
                        self.force_space_rejoin = true;
                    }
                }
                if palette(prev.phase) != palette(look.phase) {
                    (self.from, self.fade) = (self.colors(prev.phase), 0.0);
                }
            }
        }
        if screen_changed || shown.as_ref().is_none_or(|shown| (shown.style, shown.position) != (look.style, look.position)) {
            let (level, [x, y, width, height]) = self.screen.place(&look);
            overlay.set_macos_level(level);
            overlay.set_display(self.screen.display.clone().unwrap_or(DisplayTarget::Primary));
            overlay.set_placement(Some(OverlayPlacement::Rect { x, y, width, height }));
        }
        if shown.is_none() {
            overlay.show();
        }
        self.overlay = Some(overlay.clone());
        self.look = Some(look);
    }

    fn hide(&mut self, overlay: &OverlayHandle<Hud>, tx: &mut Tx) {
        tx.instant();
        let Some(look) = self.look.as_ref() else {
            self.finish_hide(Some(overlay));
            return;
        };
        if self.still.get() || look.animation == IndicatorAnimation::None {
            self.finish_hide(Some(overlay));
            return;
        }
        if !matches!(self.visibility, Visibility::Exiting { .. }) {
            let from = self.motion(look);
            self.visibility = Visibility::Exiting { elapsed: 0.0, from };
            self.overlay = Some(overlay.clone());
            tx.wake_at(tx.clock() + FRAME);
        }
    }

    fn finish_hide(&mut self, fallback: Option<&OverlayHandle<Hud>>) {
        self.look = None;
        self.visibility = Visibility::Visible;
        self.enter_from = None;
        #[cfg(target_os = "macos")]
        {
            self.force_space_rejoin = false;
        }
        let handle = self.overlay.take();
        if let Some(overlay) = handle.as_ref().or(fallback) {
            overlay.hide();
        }
    }

    fn motion(&self, look: &Look) -> Motion {
        sample_motion(look.animation, self.visibility, self.enter_age, self.enter_from, self.still.get())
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

/// The display the indicator shows on, in points.
#[derive(Clone, PartialEq)]
pub struct Screen {
    /// The display the rectangles are measured from the top left of. None measures them from
    /// the top left of the primary display, which on a Mac reaches every display.
    pub display: Option<DisplayTarget>,
    pub frame: [f32; 4],
    /// The frame without the menu bar and the Dock, or the taskbar.
    pub visible: [f32; 4],
    /// The notch's size, or a notch-like area at the top of displays without one.
    pub notch: (f32, f32),
}

fn level_for(style: IndicatorStyle) -> isize {
    match style {
        IndicatorStyle::Bars | IndicatorStyle::Drop => STATUS_LEVEL,
        IndicatorStyle::Notch => ABOVE_MENU_BAR,
    }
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
                (level_for(look.style), [x + 16.0 + free_x * column / 2.0, y + 16.0 + free_y * row / 2.0, WINDOW.0, WINDOW.1])
            }
            IndicatorStyle::Notch => {
                // Wide and tall enough for a problem's text under the word.
                let (width, height) = (self.notch.0.max(300.0 + 32.0) + 2.0 * EAR, self.notch.1 + 26.0 + 10.0 + 6.0 + 5.0 * NOTICE_LINE);
                (level_for(look.style), [self.frame[0] + (self.frame[2] - width) / 2.0, self.frame[1], width, height])
            }
        }
    }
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

/// Steps the animation 60 times a second while shown. Hidden, it asks for no more frames.
fn poll(hud: &mut Hud, clock: f64, tx: &mut Tx) -> bool {
    let Some(look) = &hud.look else { return false };
    #[cfg(target_os = "macos")]
    if (hud.force_space_rejoin || clock - hud.last_space_check >= SPACE_CHECK_INTERVAL)
        && let Some(number) = hud.overlay.as_ref().and_then(OverlayHandle::window_number)
        && platform::ensure_on_active_space(Some(number), level_for(look.style), hud.force_space_rejoin)
    {
        hud.force_space_rejoin = false;
        hud.last_space_check = clock;
    }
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
    let transition_step = step.min(0.033);
    hud.age += step;
    match &mut hud.visibility {
        Visibility::Visible => hud.enter_age += transition_step,
        Visibility::Exiting { elapsed, .. } => {
            *elapsed += transition_step;
            let duration = exit_duration(look.animation);
            if hud.still.get() || duration <= 0.0 || *elapsed >= duration {
                hud.finish_hide(None);
                return false;
            }
        }
    }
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
    let motion = hud.motion(look);
    // One visual for each style. A new style is a function here and a window in `Screen::place`.
    let visual = match look.style {
        IndicatorStyle::Bars => placed(look, motion, bars::bars(hud, look, cx.system_dark())),
        IndicatorStyle::Drop => placed(look, motion, drop::drop(hud, look)),
        IndicatorStyle::Notch => notch(hud, look, motion),
    };
    visual.label(look.notice.clone().unwrap_or_else(|| word(look).to_owned()))
}

/// Puts a visual, and a problem's text on a card under it, in the corner or on the edge of
/// the window that `Look::position` names.
fn placed(look: &Look, motion: Motion, capsule: El) -> El {
    let (column, row_index) = (look.position % 3, look.position / 3);
    let card = problem(look, 6).map(|words| el().w(NOTICE_WIDTH).padding(10.0).radius(10.0).fill(Color::BLACK.alpha(0.8)).child(words.w_full()));
    let stack = col().gap(6.0).child(capsule).children(card);
    let stack = match column {
        0 => stack.items_start(),
        1 => stack.items_center(),
        _ => stack.items_end(),
    };
    let stack = stack.scale(motion.scale).opacity(motion.opacity.clamp(0.0, 1.0));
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
fn notch(hud: &Hud, look: &Look, motion: Motion) -> El {
    let open = motion.open;
    let (width, height) = hud.screen.notch;
    let title = text(word(look)).font(TextStyle::new(13.0, 600.0)).color(Color::WHITE);
    let word_opacity = if look.animation == IndicatorAnimation::Zoom { open.clamp(0.0, 1.0) } else { 1.0 };
    let word_scale = if look.animation == IndicatorAnimation::Zoom { 0.90 + 0.10 * open.clamp(0.0, 1.15) } else { 1.0 };
    let words = col().gap(6.0).items_center().px(16.0).pb(10.0).opacity(word_opacity).scale(word_scale).origin(0.5, 0.0);
    let words = words.child(row().gap(8.0).center_y().child(hud.sphere(look, 26.0)).child(title)).children(problem(look, 5).map(|words| words.w(300.0)));
    let shape = canvas_with(move |[width, height], _| notch_shape(width, height * (0.55 + 0.45 * open.max(0.0)))).absolute(0.0, 0.0).w_full().h_full();
    let notch = el().px(EAR).opacity(motion.opacity.clamp(0.0, 1.0)).child(shape).child(col().min_w(width).pt(height).items_center().child(words));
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
    let look = Look { style, animation: IndicatorAnimation::None, drop_color, bars_size, position: 7, phase, notice: notice.map(str::to_owned) };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_place_uses_status_level_for_pills_and_above_menu_for_notch() {
        let screen = Screen {
            display: None,
            frame: [0.0, 0.0, 1512.0, 982.0],
            visible: [0.0, 32.0, 1512.0, 888.0],
            notch: (185.0, 32.0),
        };
        let bars = Look {
            style: IndicatorStyle::Bars,
            animation: IndicatorAnimation::Zoom,
            drop_color: DropColor::Sky,
            bars_size: (DEFAULT_BARS_WIDTH, DEFAULT_BARS_HEIGHT),
            position: 7,
            phase: Phase::Listening,
            notice: None,
        };
        let (bars_level, bars_rect) = screen.place(&bars);
        assert_eq!(bars_level, STATUS_LEVEL);
        assert_eq!(bars_rect[2], WINDOW.0);
        assert_eq!(bars_rect[3], WINDOW.1);

        let drop = Look { style: IndicatorStyle::Drop, ..bars.clone() };
        assert_eq!(screen.place(&drop).0, STATUS_LEVEL);

        let notch = Look { style: IndicatorStyle::Notch, ..bars };
        let (notch_level, notch_rect) = screen.place(&notch);
        assert_eq!(notch_level, ABOVE_MENU_BAR);
        assert_eq!(notch_rect[1], 0.0);
    }

    #[test]
    fn fade_and_zoom_motion_curves_cover_appear_disappear_and_reduce_motion() {
        // None and Reduce Motion are always settled.
        assert_eq!(sample_motion(IndicatorAnimation::None, Visibility::Visible, 0.0, None, false), Motion::SETTLED);
        assert_eq!(sample_motion(IndicatorAnimation::Zoom, Visibility::Visible, 0.0, None, true), Motion::SETTLED);

        // Fade keeps scale at 1.0 and ramps opacity 0 -> 1 on appear and 1 -> 0 on disappear.
        let fade_start = sample_motion(IndicatorAnimation::Fade, Visibility::Visible, 0.0, None, false);
        assert_eq!((fade_start.opacity, fade_start.scale), (0.0, 1.0));
        let fade_end = sample_motion(IndicatorAnimation::Fade, Visibility::Visible, FADE_IN_DURATION, None, false);
        assert!((fade_end.opacity - 1.0).abs() < 1e-4 && (fade_end.scale - 1.0).abs() < 1e-4);
        let fade_exit = sample_motion(IndicatorAnimation::Fade, Visibility::Exiting { elapsed: FADE_OUT_DURATION, from: Motion::SETTLED }, 0.0, None, false);
        assert!(fade_exit.opacity.abs() < 1e-4 && (fade_exit.scale - 1.0).abs() < 1e-4);

        // Zoom starts scaled down and opaque-free, settles to 1.0, and shrinks back out on exit.
        let zoom_start = sample_motion(IndicatorAnimation::Zoom, Visibility::Visible, 0.0, None, false);
        assert!((zoom_start.scale - ZOOM_MIN_SCALE).abs() < 1e-4 && zoom_start.opacity == 0.0 && zoom_start.open == 0.0);
        let zoom_settled = sample_motion(IndicatorAnimation::Zoom, Visibility::Visible, 1.0, None, false);
        assert!((zoom_settled.scale - 1.0).abs() < 1e-3 && (zoom_settled.opacity - 1.0).abs() < 1e-3 && (zoom_settled.open - 1.0).abs() < 1e-3);
        let zoom_exit = sample_motion(IndicatorAnimation::Zoom, Visibility::Exiting { elapsed: ZOOM_OUT_DURATION, from: Motion::SETTLED }, 0.0, None, false);
        assert!(zoom_exit.opacity.abs() < 1e-4 && (zoom_exit.scale - ZOOM_MIN_SCALE).abs() < 1e-4 && zoom_exit.open.abs() < 1e-4);

        // Interrupting an exit mid-flight resumes smoothly from the exit's current values.
        let mid = Motion { opacity: 0.45, scale: 0.85, open: 0.5 };
        let resumed = sample_motion(IndicatorAnimation::Zoom, Visibility::Visible, 0.0, Some(mid), false);
        assert!((resumed.opacity - mid.opacity).abs() < 1e-4 && (resumed.scale - mid.scale).abs() < 1e-4 && (resumed.open - mid.open).abs() < 1e-4);
    }
}
