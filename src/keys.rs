//! The dictation key, heard system-wide: which presses are Blah's and which belong to the app
//! in front. Each platform listens in its own way and passes what it hears to `stroke`.

use crate::app::KeyCapture;
use crate::platform;
use crate::prefs::DictationKey;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// What the key listener hears.
pub enum Key {
    /// The dictation key went down, with the app that was in front.
    Press {
        at: f64,
        target: Option<i32>,
        toggle: bool,
    },
    Release {
        at: f64,
    },
    /// Another key went down while the dictation key was held: a shortcut, not a dictation.
    Chord,
    /// Escape, while `ESCAPE_CANCELS` was set. The press was kept from the app in front.
    Escape,
    /// The system switched the listener off for a moment, so a release may have been missed.
    /// Only macOS says when it does.
    #[cfg_attr(windows, allow(dead_code))]
    Interrupted,
    /// Progress recording a new dictation key, and the key once one was chosen.
    Captured(KeyCapture, Option<DictationKey>),
    CaptureCancelled,
}

/// Set while Escape has something to cancel. Otherwise Escape reaches the app in front.
pub static ESCAPE_CANCELS: AtomicBool = AtomicBool::new(false);

/// Set while live input is on. Blah then types while the dictation key is held, so a modifier
/// used as that key must not count as held. Windows keeps the key from other apps for that;
/// on a Mac the typed keys say for themselves that no modifier is held.
pub static TYPES_WHILE_HELD: AtomicBool = AtomicBool::new(false);

/// True while the platform listener is active. Windows keeps its hook on a dedicated message
/// thread, so dictation can start and stop without changing the callback's message loop.
static LISTENING: AtomicBool = AtomicBool::new(false);

/// Fast lock-free capture state read by the Windows low-level hook. The hook only queues events;
/// it must never wait for TAP's mutex.
static CAPTURE_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Counts what the person does besides dictating: keys that reach the app in front, and mouse
/// clicks. Live input stops editing its text once this moves, because the caret may have.
pub static OTHER_INPUT: AtomicUsize = AtomicUsize::new(0);

/// For the platform, when a mouse button goes down.
pub fn clicked() {
    OTHER_INPUT.fetch_add(1, Ordering::Relaxed);
}

/// One key going down or up, as a platform read it.
pub struct Stroke {
    /// The platform's code for the key.
    pub code: u16,
    pub down: bool,
    /// The key was already down, and the system is repeating it.
    pub repeat: bool,
    /// A modifier besides the key itself is held.
    pub modified: bool,
    /// Seconds on a clock that only moves forward.
    pub at: f64,
}

struct Tap {
    /// The configured binding. The first code is also kept in `DictationKey::code` for old files.
    binding: Vec<u16>,
    alternate: Vec<u16>,
    binding_toggle: bool,
    alternate_toggle: bool,
    /// Physical keys currently down, used to recognize a chord without relying on platform
    /// modifier flags (which do not identify arbitrary keys).
    down_keys: Vec<u16>,
    suppressed: Vec<u16>,
    pressed: bool,
    /// The key went down with a modifier held, so the press belongs to the app in front.
    passes_through: bool,
    /// A non-binding key was pressed while a chord was only partially down.
    combo_blocked: bool,
    suppress_escape: bool,
    /// Recording a new dictation binding.
    capture: Option<CaptureDraft>,
    sink: Option<Box<dyn Fn(Key) + Send>>,
}

#[derive(Default)]
struct CaptureDraft {
    /// Keys in press order, so the label remains familiar (`Ctrl + Shift + F9`).
    codes: Vec<u16>,
    labels: Vec<String>,
    /// The subset of the captured chord that is still physically held.
    down: Vec<u16>,
}

static TAP: Mutex<Tap> = Mutex::new(Tap {
    binding: Vec::new(),
    alternate: Vec::new(),
    binding_toggle: false,
    alternate_toggle: false,
    down_keys: Vec::new(),
    suppressed: Vec::new(),
    pressed: false,
    passes_through: false,
    combo_blocked: false,
    suppress_escape: false,
    capture: None,
    sink: None,
});

fn tap() -> std::sync::MutexGuard<'static, Tap> {
    TAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts listening for the dictation key. False when the system refuses.
pub fn start(sink: impl Fn(Key) + Send + 'static) -> bool {
    tap().sink = Some(Box::new(sink));
    let listening = platform::listen();
    LISTENING.store(listening, Ordering::Release);
    listening
}

pub fn stop() {
    LISTENING.store(false, Ordering::Release);
    CAPTURE_ACTIVE.store(false, Ordering::Release);
    platform::unlisten();
    let mut tap = tap();
    (
        tap.pressed,
        tap.passes_through,
        tap.combo_blocked,
        tap.suppress_escape,
        tap.capture,
    ) = (false, false, false, false, None);
    tap.down_keys.clear();
    tap.suppressed.clear();
}

/// Whether the platform callback should forward input into the state machine.
pub fn is_listening() -> bool {
    LISTENING.load(Ordering::Acquire)
}

pub fn set_binding(key: &DictationKey) {
    let mut tap = tap();
    let codes = key.code_list();
    if tap.binding != codes {
        tap.binding = codes;
        if tap.binding.is_empty() {
            tap.binding.push(platform::DEFAULT_KEY.0);
        }
        tap.down_keys.clear();
        (tap.pressed, tap.passes_through, tap.combo_blocked) = (false, false, false);
    }
    tap.binding_toggle = key.toggle;
}

pub fn set_bindings(key: &DictationKey, alternate: Option<&DictationKey>) {
    set_binding(key);
    let mut tap = tap();
    tap.alternate = alternate.map(DictationKey::code_list).unwrap_or_default();
    tap.alternate_toggle = alternate.is_some_and(|key| key.toggle);
}

/// Whether a key belongs to the configured binding. Windows uses this to suppress modifier
/// components of a chord too; otherwise Ctrl+F9 would leak Ctrl into the foreground app.
pub fn binding_contains(code: u16) -> bool {
    let tap = tap();
    tap.binding.contains(&code) || tap.alternate.contains(&code)
}

pub fn binding_is_combo() -> bool {
    tap().binding.len() > 1
}

/// Begins the one capture session owned by the settings UI.
pub fn begin_capture() {
    set_capture(true);
}

/// Ends the capture session. It is idempotent so both the input callback and the UI can close it.
pub fn end_capture() {
    set_capture(false);
}

fn set_capture(on: bool) {
    let mut tap = tap();
    if tap.capture.is_some() != on {
        tap.capture = on.then_some(CaptureDraft::default());
        tap.down_keys.clear();
        (tap.pressed, tap.passes_through, tap.combo_blocked) = (false, false, false);
        CAPTURE_ACTIVE.store(on, Ordering::Release);
    }
}

/// Whether the input callback is currently handling a replacement key.
pub fn is_capturing() -> bool {
    CAPTURE_ACTIVE.load(Ordering::Acquire)
}

/// For the platform, when the system switched its listener off for a moment.
#[cfg_attr(windows, allow(dead_code))]
pub fn interrupted() {
    let mut tap = tap();
    if let Some(sink) = &tap.sink {
        sink(Key::Interrupted);
    }
    (tap.pressed, tap.passes_through) = (false, false);
}

/// For the platform, with each key it hears. `label` names the key, and is asked only when
/// the key may become the dictation key. Returns whether the key continues to the app in front.
pub fn stroke(stroke: Stroke, label: impl FnOnce() -> String) -> bool {
    tap().handle(stroke, label)
}

impl Tap {
    fn handle(
        &mut self,
        Stroke {
            code,
            down,
            repeat,
            modified,
            at,
        }: Stroke,
        label: impl FnOnce() -> String,
    ) -> bool {
        let emit = |key: Key| {
            if let Some(sink) = &self.sink {
                sink(key);
            }
        };

        if self.capture.is_some() {
            // Every key is kept from the app in front while one is being chosen. Escape remains
            // the one reserved cancellation key, even if the person would otherwise bind it.
            let mut chosen = None;
            if code == platform::ESCAPE && down {
                self.capture = None;
                CAPTURE_ACTIVE.store(false, Ordering::Release);
                emit(Key::CaptureCancelled);
                return false;
            }
            let mut candidate = None;
            {
                let draft = self.capture.as_mut().expect("capture was checked above");
                if repeat || down == draft.down.contains(&code) {
                    return false;
                }
                if down {
                    if !repeat && !draft.codes.contains(&code) {
                        draft.codes.push(code);
                        draft.labels.push(label());
                    }
                    if !repeat && !draft.down.contains(&code) {
                        draft.down.push(code);
                    }
                } else {
                    draft.down.retain(|&held| held != code);
                    // The whole chord is committed only after its last key is released. This
                    // makes Ctrl+Shift+F9 deterministic regardless of release order.
                    if draft.down.is_empty() && !draft.codes.is_empty() {
                        chosen = Some(DictationKey::from_codes(
                            draft.codes.clone(),
                            draft.labels.clone(),
                        ));
                    }
                }
                if !draft.codes.is_empty() {
                    candidate = Some(draft.labels.join(" + "));
                }
            }
            if chosen.is_some() {
                self.capture = None;
                CAPTURE_ACTIVE.store(false, Ordering::Release);
            }
            let capture = KeyCapture {
                candidate,
                message: None,
            };
            emit(Key::Captured(capture, chosen));
            return false;
        }

        if code == platform::ESCAPE {
            if !down && self.suppress_escape {
                self.suppress_escape = false;
                return false;
            }
            if down {
                if self.suppress_escape {
                    return false;
                }
                if !repeat && ESCAPE_CANCELS.load(Ordering::Relaxed) {
                    emit(Key::Escape);
                    self.suppress_escape = true;
                    return false;
                }
            }
        }
        let bound = self.binding.contains(&code) || self.alternate.contains(&code);
        if repeat || down == self.down_keys.contains(&code) {
            return !self.suppressed.contains(&code);
        }
        if !repeat {
            if down {
                if !self.down_keys.contains(&code) {
                    self.down_keys.push(code);
                }
            } else {
                self.down_keys.retain(|&held| held != code);
            }
        }
        if !bound {
            if down {
                OTHER_INPUT.fetch_add(1, Ordering::Relaxed);
                if self.pressed && !self.passes_through {
                    emit(Key::Chord);
                } else if self.binding.len() > 1
                    && self
                        .down_keys
                        .iter()
                        .any(|held| self.binding.contains(held))
                {
                    self.combo_blocked = true;
                }
            }
            return true;
        }
        if down {
            if repeat {
                return true;
            }
            if self.binding.len() == 1 && self.binding.contains(&code) && self.alternate.is_empty() && modified {
                self.passes_through = true;
                return true;
            }
            self.passes_through = false;
            let complete = self.binding.iter().all(|key| self.down_keys.contains(key)) || (!self.alternate.is_empty() && self.alternate.iter().all(|key| self.down_keys.contains(key)));
            if complete && !self.combo_blocked && !self.pressed {
                self.pressed = true;
                let toggle = if !self.alternate.is_empty()
                    && self.alternate.iter().all(|key| self.down_keys.contains(key))
                {
                    self.alternate_toggle
                } else {
                    self.binding_toggle
                };
                emit(Key::Press {
                    at,
                    target: platform::frontmost_app(),
                    toggle,
                });
            }
            let suppress = complete && !self.combo_blocked;
            if suppress && !self.suppressed.contains(&code) { self.suppressed.push(code); }
            !suppress
        } else {
            let suppressed = self.suppressed.contains(&code);
            self.suppressed.retain(|held| *held != code);
            if self.passes_through {
                self.passes_through = false;
                return true;
            }
            let complete = self.binding.iter().all(|key| self.down_keys.contains(key)) || (!self.alternate.is_empty() && self.alternate.iter().all(|key| self.down_keys.contains(key)));
            if self.pressed && !complete {
                self.pressed = false;
                emit(Key::Release { at });
            }
            if !self.binding.iter().any(|key| self.down_keys.contains(key)) {
                self.combo_blocked = false;
            }
            !suppressed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_dictation_key_is_kept_from_other_apps_only_when_pressed_alone() {
        const P: u16 = 35;
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        let name = |key: Key| match key {
            Key::Press { .. } => "press",
            Key::Release { .. } => "release",
            Key::Chord => "chord",
            Key::Escape => "escape",
            _ => "other",
        };
        let mut tap = Tap {
            binding: vec![P],
            alternate: Vec::new(),
            binding_toggle: false,
            alternate_toggle: false,
            down_keys: Vec::new(),
            suppressed: Vec::new(),
            pressed: false,
            passes_through: false,
            combo_blocked: false,
            suppress_escape: false,
            capture: None,
            sink: Some(Box::new(move |key| sink.lock().unwrap().push(name(key)))),
        };
        // Returns whether the key reached the app in front.
        let mut send = |code: u16, down: bool, modified: bool| {
            tap.handle(
                Stroke {
                    code,
                    down,
                    repeat: false,
                    modified,
                    at: 0.0,
                },
                String::new,
            )
        };
        // P alone starts and ends a dictation, and types nothing.
        assert!(!send(P, true, false) && !send(P, false, false));
        // P with a modifier held is still the app's shortcut, such as Print.
        assert!(send(P, true, true) && send(P, false, true));
        // Another key while P is held makes it a shortcut, and that key is typed.
        assert!(!send(P, true, false) && send(0, true, false) && !send(P, false, false));
        // Escape belongs to the app in front unless a dictation can be cancelled.
        assert!(send(platform::ESCAPE, true, false) && send(platform::ESCAPE, false, false));
        ESCAPE_CANCELS.store(true, Ordering::Relaxed);
        assert!(!send(platform::ESCAPE, true, false) && !send(platform::ESCAPE, false, false));
        ESCAPE_CANCELS.store(false, Ordering::Relaxed);
        assert_eq!(
            *heard.lock().unwrap(),
            ["press", "release", "press", "chord", "release", "escape"]
        );
    }

    #[test]
    fn a_two_key_chord_starts_when_all_keys_are_down_and_ends_on_first_release() {
        const CTRL: u16 = 162;
        const F9: u16 = 120;
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        let name = |key: Key| match key {
            Key::Press { .. } => "press",
            Key::Release { .. } => "release",
            _ => "other",
        };
        let mut tap = Tap {
            binding: vec![CTRL, F9],
            alternate: vec![121],
            binding_toggle: false,
            alternate_toggle: true,
            down_keys: Vec::new(),
            suppressed: Vec::new(),
            pressed: false,
            passes_through: false,
            combo_blocked: false,
            suppress_escape: false,
            capture: None,
            sink: Some(Box::new(move |key| sink.lock().unwrap().push(name(key)))),
        };
        let mut send = |code: u16, down: bool| {
            tap.handle(
                Stroke {
                    code,
                    down,
                    repeat: false,
                    modified: false,
                    at: 0.0,
                },
                String::new,
            )
        };
        // A chord component alone, including its autorepeat, must keep typing normally.
        assert!(send(F9, true));
        assert!(send(F9, true));
        assert!(send(F9, false));
        assert!(send(CTRL, true));
        assert!(send(CTRL, true));
        assert!(!send(F9, true));
        assert!(!send(F9, true));
        assert!(!send(121, true));
        assert!(!send(F9, false));
        assert!(send(F9, false));
        assert!(send(CTRL, false));
        assert!(!send(121, false));
        assert_eq!(*heard.lock().unwrap(), ["press", "release"]);
    }
}
