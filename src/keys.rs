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
    Press { at: f64, target: Option<i32> },
    Release { at: f64 },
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
    key: u16,
    pressed: bool,
    /// The key went down with a modifier held, so the press belongs to the app in front.
    passes_through: bool,
    suppress_escape: bool,
    /// Recording a new dictation key: the key held so far.
    capture: Option<Option<DictationKey>>,
    sink: Option<Box<dyn Fn(Key) + Send>>,
}

static TAP: Mutex<Tap> = Mutex::new(Tap { key: platform::DEFAULT_KEY.0, pressed: false, passes_through: false, suppress_escape: false, capture: None, sink: None });

fn tap() -> std::sync::MutexGuard<'static, Tap> {
    TAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts listening for the dictation key. False when the system refuses.
pub fn start(sink: impl Fn(Key) + Send + 'static) -> bool {
    tap().sink = Some(Box::new(sink));
    platform::listen()
}

pub fn stop() {
    platform::unlisten();
    let mut tap = tap();
    (tap.pressed, tap.passes_through, tap.suppress_escape, tap.capture) = (false, false, false, None);
}

pub fn set_key(code: u16) {
    let mut tap = tap();
    (tap.key, tap.pressed, tap.passes_through) = (code, false, false);
}

/// Starts or stops recording a new dictation key instead of dictating.
pub fn capture_key(on: bool) {
    let mut tap = tap();
    if tap.capture.is_some() != on {
        tap.capture = on.then_some(None);
        (tap.pressed, tap.passes_through) = (false, false);
    }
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
    fn handle(&mut self, Stroke { code, down, repeat, modified, at }: Stroke, label: impl FnOnce() -> String) -> bool {
        let emit = |key: Key| {
            if let Some(sink) = &self.sink {
                sink(key);
            }
        };

        if let Some(candidate) = &mut self.capture {
            // Every key is kept from the app in front while one is being chosen.
            let mut message = None;
            let mut chosen = None;
            if code == platform::ESCAPE && down {
                self.capture = None;
                emit(Key::CaptureCancelled);
                return false;
            } else if let Some(reason) = platform::refused(code) {
                *candidate = None;
                message = Some(reason);
            } else if !down {
                // The key is chosen on release, so the recorded press cannot start a dictation.
                chosen = candidate.take_if(|candidate| candidate.code == code);
                if chosen.is_none() {
                    return false;
                }
            } else if repeat {
                return false;
            } else if modified || candidate.as_ref().is_some_and(|candidate| candidate.code != code) {
                *candidate = None;
                message = Some("Choose a single key, without a key combination.");
            } else {
                *candidate = Some(DictationKey { code, label: label() });
            }
            let capture = KeyCapture { candidate: candidate.as_ref().map(|key| key.label.clone()), message: message.map(str::to_owned) };
            if chosen.is_some() {
                self.capture = None;
            }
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
        if code != self.key {
            if down {
                OTHER_INPUT.fetch_add(1, Ordering::Relaxed);
                if self.pressed && !self.passes_through {
                    emit(Key::Chord);
                }
            }
            return true;
        }
        if repeat || down == self.pressed {
            return self.passes_through;
        }
        self.pressed = down;
        if down {
            self.passes_through = modified;
            if self.passes_through {
                return true;
            }
            emit(Key::Press { at, target: platform::frontmost_app() });
        } else {
            if self.passes_through {
                self.passes_through = false;
                return true;
            }
            emit(Key::Release { at });
        }
        false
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
        let mut tap = Tap { key: P, pressed: false, passes_through: false, suppress_escape: false, capture: None, sink: Some(Box::new(move |key| sink.lock().unwrap().push(name(key)))) };
        // Returns whether the key reached the app in front.
        let mut send = |code: u16, down: bool, modified: bool| tap.handle(Stroke { code, down, repeat: false, modified, at: 0.0 }, String::new);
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
        assert_eq!(*heard.lock().unwrap(), ["press", "release", "press", "chord", "release", "escape"]);
    }
}
