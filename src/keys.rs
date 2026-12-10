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
    CaptureCancelled {
        session: usize,
    },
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

/// Capture state read by the Windows low-level hook before it delivers each ordered event.
static CAPTURE_SESSION: AtomicUsize = AtomicUsize::new(0);
static NEXT_CAPTURE_SESSION: AtomicUsize = AtomicUsize::new(1);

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
    bindings: Vec<Binding>,
    /// Physical keys currently down, used to recognize a chord without relying on platform
    /// modifier flags (which do not identify arbitrary keys).
    down_keys: Vec<u16>,
    suppressed: Vec<u16>,
    pressed: bool,
    /// Single-key bindings pressed as app shortcuts, tracked independently until release.
    passes_through: Vec<u16>,
    /// A non-binding key was pressed while a chord was only partially down.
    combo_blocked: bool,
    suppress_escape: bool,
    /// Recording a new dictation binding.
    capture: Option<CaptureDraft>,
    sink: Option<Box<dyn Fn(Key) + Send>>,
}

#[derive(PartialEq)]
struct Binding {
    codes: Vec<u16>,
    toggle: bool,
}

#[derive(Default)]
struct CaptureDraft {
    session: usize,
    /// Keys in press order, so the label remains familiar (`Ctrl + Shift + F9`).
    codes: Vec<u16>,
    labels: Vec<String>,
    /// The subset of the captured chord that is still physically held.
    down: Vec<u16>,
}

static TAP: Mutex<Tap> = Mutex::new(Tap {
    bindings: Vec::new(),
    down_keys: Vec::new(),
    suppressed: Vec::new(),
    pressed: false,
    passes_through: Vec::new(),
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
    CAPTURE_SESSION.store(0, Ordering::Release);
    platform::unlisten();
    let mut tap = tap();
    (
        tap.pressed,
        tap.combo_blocked,
        tap.suppress_escape,
        tap.capture,
    ) = (false, false, false, None);
    tap.passes_through.clear();
    tap.down_keys.clear();
    tap.suppressed.clear();
}

/// Whether the platform callback should forward input into the state machine.
pub fn is_listening() -> bool {
    LISTENING.load(Ordering::Acquire)
}

pub fn set_bindings<'a>(bindings: impl IntoIterator<Item = &'a DictationKey>) {
    let bindings: Vec<_> = bindings
        .into_iter()
        .map(|key| Binding {
            codes: key.code_list(),
            toggle: key.toggle,
        })
        .filter(|binding| !binding.codes.is_empty())
        .collect();
    let mut tap = tap();
    if tap.bindings != bindings {
        tap.bindings = bindings;
        tap.down_keys.clear();
        tap.passes_through.clear();
        tap.suppressed.clear();
        (tap.pressed, tap.combo_blocked) = (false, false);
    }
}

/// Whether a key belongs to either configured binding. Windows uses this to route modifier
/// components without exposing held dictation modifiers to live typing.
pub fn binding_contains(code: u16) -> bool {
    let tap = tap();
    tap.bindings
        .iter()
        .any(|binding| binding.codes.contains(&code))
}

/// Begins the one capture session owned by the settings UI.
pub fn begin_capture() -> usize {
    set_capture(true).expect("capture was enabled")
}

/// Ends the capture session. It is idempotent so both the input callback and the UI can close it.
pub fn end_capture() {
    set_capture(false);
}

fn set_capture(on: bool) -> Option<usize> {
    let mut tap = tap();
    if tap.capture.is_some() != on {
        tap.capture = on.then(|| CaptureDraft {
            session: NEXT_CAPTURE_SESSION.fetch_add(1, Ordering::Relaxed),
            ..CaptureDraft::default()
        });
        tap.down_keys.clear();
        tap.passes_through.clear();
        (tap.pressed, tap.combo_blocked) = (false, false);
        tap.suppressed.clear();
        tap.suppress_escape = false;
        CAPTURE_SESSION.store(
            tap.capture.as_ref().map_or(0, |draft| draft.session),
            Ordering::Release,
        );
    }
    tap.capture.as_ref().map(|draft| draft.session)
}

/// Whether the input callback is currently handling a replacement key.
pub fn is_capturing() -> bool {
    capture_session().is_some()
}

pub fn capture_session() -> Option<usize> {
    let session = CAPTURE_SESSION.load(Ordering::Acquire);
    (session != 0).then_some(session)
}

/// Windows resolves labels off the hook thread, then delivers only this session's events.
#[cfg(windows)]
pub fn captured_stroke(session: usize, stroke: Stroke, label: String) {
    tap().handle_captured(session, stroke, || label);
}

/// For the platform, when the system switched its listener off for a moment.
#[cfg_attr(windows, allow(dead_code))]
pub fn interrupted() {
    let mut tap = tap();
    if let Some(sink) = &tap.sink {
        sink(Key::Interrupted);
    }
    tap.pressed = false;
    tap.passes_through.clear();
    tap.down_keys.clear();
    tap.suppressed.clear();
    tap.combo_blocked = false;
}

/// For the platform, with each key it hears. `label` names the key, and is asked only when
/// the key may become the dictation key. Returns whether the key continues to the app in front.
pub fn stroke(stroke: Stroke, label: impl FnOnce() -> String) -> bool {
    tap().handle(stroke, label)
}

impl Tap {
    #[cfg(any(windows, test))]
    fn handle_captured(&mut self, session: usize, stroke: Stroke, label: impl FnOnce() -> String) {
        if self
            .capture
            .as_ref()
            .is_some_and(|draft| draft.session == session)
        {
            self.handle(stroke, label);
        } else if self.capture.is_none() && stroke.code == platform::ESCAPE && !stroke.down {
            self.suppress_escape = false;
        }
    }

    fn complete(&self, binding: &[u16]) -> bool {
        !binding.is_empty()
            && !(binding.len() == 1 && self.passes_through.contains(&binding[0]))
            && binding.iter().all(|key| self.down_keys.contains(key))
    }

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
            let session = self.capture.as_ref().unwrap().session;
            // Every key is kept from the app in front while one is being chosen. Escape remains
            // the one reserved cancellation key, even if the person would otherwise bind it.
            let mut chosen = None;
            if code == platform::ESCAPE && down {
                self.capture = None;
                self.suppress_escape = true;
                CAPTURE_SESSION.store(0, Ordering::Release);
                emit(Key::CaptureCancelled { session });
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
                CAPTURE_SESSION.store(0, Ordering::Release);
            }
            let capture = KeyCapture {
                session,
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
        let bound = self
            .bindings
            .iter()
            .any(|binding| binding.codes.contains(&code));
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
                if self.pressed {
                    emit(Key::Chord);
                } else if self.bindings.iter().any(|binding| {
                    binding.codes.len() > 1
                        && self
                            .down_keys
                            .iter()
                            .any(|held| binding.codes.contains(held))
                }) {
                    self.combo_blocked = true;
                }
            }
            return true;
        }
        if down {
            if repeat {
                return true;
            }
            if modified
                && self
                    .bindings
                    .iter()
                    .any(|binding| binding.codes.len() == 1 && binding.codes.contains(&code))
            {
                self.passes_through.push(code);
                OTHER_INPUT.fetch_add(1, Ordering::Relaxed);
                if self.pressed {
                    emit(Key::Chord);
                }
                return true;
            }
            let toggle = self
                .bindings
                .iter()
                .rev()
                .find(|binding| self.complete(&binding.codes))
                .map(|binding| binding.toggle);
            let complete = toggle.is_some();
            if complete && !self.combo_blocked && !self.pressed {
                self.pressed = true;
                emit(Key::Press {
                    at,
                    target: platform::frontmost_app(),
                    toggle: toggle.expect("a complete binding was found"),
                });
            }
            let suppress = complete && !self.combo_blocked;
            if suppress && !self.suppressed.contains(&code) { self.suppressed.push(code); }
            !suppress
        } else {
            let suppressed = self.suppressed.contains(&code);
            self.suppressed.retain(|held| *held != code);
            if self.passes_through.contains(&code) {
                self.passes_through.retain(|&key| key != code);
                return true;
            }
            let complete = self
                .bindings
                .iter()
                .any(|binding| self.complete(&binding.codes));
            if self.pressed && !complete {
                self.pressed = false;
                emit(Key::Release { at });
            }
            if !self.down_keys.iter().any(|key| {
                self.bindings
                    .iter()
                    .any(|binding| binding.codes.contains(key))
            }) {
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

    fn recording_tap(binding: Vec<u16>, alternate: Vec<u16>) -> (Tap, Arc<Mutex<Vec<Key>>>) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        let tap = Tap {
            bindings: [
                Binding {
                    codes: binding,
                    toggle: false,
                },
                Binding {
                    codes: alternate,
                    toggle: true,
                },
            ]
            .into_iter()
            .filter(|binding| !binding.codes.is_empty())
            .collect(),
            down_keys: Vec::new(),
            suppressed: Vec::new(),
            pressed: false,
            passes_through: Vec::new(),
            combo_blocked: false,
            suppress_escape: false,
            capture: None,
            sink: Some(Box::new(move |key| sink.lock().unwrap().push(key))),
        };
        (tap, heard)
    }

    fn send(tap: &mut Tap, code: u16, down: bool, modified: bool) -> bool {
        tap.handle(
            Stroke {
                code,
                down,
                repeat: false,
                modified,
                at: 1.0,
            },
            || format!("Key {code}"),
        )
    }

    #[test]
    #[cfg(windows)]
    fn delayed_altgr_control_from_the_window_neither_blocks_nor_cancels_the_chord() {
        const RIGHT_ALT: u16 = 165;
        const LEFT_CTRL: u16 = 162;
        const SPACE: u16 = 32;
        for control_after_space in [false, true] {
            let (mut tap, heard) = recording_tap(vec![RIGHT_ALT, SPACE], vec![163]);
            // Physical input reaches the hook before its queued window messages.
            assert!(send(&mut tap, RIGHT_ALT, true, false));
            let native_control = |tap: &mut Tap| {
                if platform::accepts_window_key(LEFT_CTRL, true, true) {
                    send(tap, LEFT_CTRL, true, true);
                }
            };
            if !control_after_space { native_control(&mut tap); }
            assert!(!send(&mut tap, SPACE, true, true));
            if control_after_space { native_control(&mut tap); }
            // The queued window copy and autorepeat must not insert spaces or restart Hold.
            for _ in 0..5 {
                assert!(!tap.handle(Stroke {
                    code: SPACE, down: true, repeat: true, modified: true, at: 1.1,
                }, String::new));
            }
            assert!(!send(&mut tap, SPACE, false, true));
            assert!(platform::accepts_window_key(LEFT_CTRL, false, true));
            assert!(send(&mut tap, LEFT_CTRL, false, true));
            assert!(send(&mut tap, RIGHT_ALT, false, false));
            assert!(matches!(heard.lock().unwrap().as_slice(), [
                Key::Press { toggle: false, .. }, Key::Release { .. }
            ]));
        }
        // A regular Left Ctrl press remains usable outside AltGr.
        assert!(platform::accepts_window_key(LEFT_CTRL, true, false));
    }

    #[test]
    fn both_single_bindings_preserve_modified_shortcuts_and_their_releases() {
        let (mut tap, heard) = recording_tap(vec![80], vec![81]);
        assert!(send(&mut tap, 162, true, false));
        for code in [80, 81] {
            assert!(send(&mut tap, code, true, true));
            assert!(send(&mut tap, code, true, true));
        }
        assert!(send(&mut tap, 162, false, false));
        for code in [80, 81] {
            assert!(send(&mut tap, code, false, false));
        }
        assert!(heard.lock().unwrap().is_empty());
        // The same keys still dictate on their own, with independent modes.
        for code in [80, 81] {
            assert!(!send(&mut tap, code, true, false));
            assert!(!send(&mut tap, code, false, false));
        }
        let events = heard.lock().unwrap();
        assert!(matches!(
            events.as_slice(),
            [
                Key::Press { toggle: false, .. },
                Key::Release { .. },
                Key::Press { toggle: true, .. },
                Key::Release { .. }
            ]
        ));
    }

    #[test]
    fn a_third_binding_has_independent_mode_and_all_bindings_remain_usable() {
        let (mut tap, heard) = recording_tap(vec![120], vec![121]);
        tap.bindings.push(Binding {
            codes: vec![122],
            toggle: false,
        });
        for code in [122, 121, 120] {
            assert!(!send(&mut tap, code, true, false));
            assert!(!send(&mut tap, code, false, false));
        }
        assert!(matches!(
            heard.lock().unwrap().as_slice(),
            [
                Key::Press { toggle: false, .. },
                Key::Release { .. },
                Key::Press { toggle: true, .. },
                Key::Release { .. },
                Key::Press { toggle: false, .. },
                Key::Release { .. },
            ]
        ));
    }

    #[test]
    fn a_modified_alternate_shortcut_does_not_hide_the_active_primary_release() {
        let (mut tap, heard) = recording_tap(vec![80], vec![81]);
        assert!(!send(&mut tap, 80, true, false));
        assert!(send(&mut tap, 81, true, true));
        assert!(!send(&mut tap, 80, false, true));
        assert!(send(&mut tap, 81, false, false));
        assert!(matches!(
            heard.lock().unwrap().as_slice(),
            [Key::Press { .. }, Key::Chord, Key::Release { .. }]
        ));
    }

    #[test]
    fn capture_commits_only_after_the_last_component_in_either_release_order() {
        for order in [[162, 120], [120, 162]] {
            let (mut tap, heard) = recording_tap(vec![80], Vec::new());
            tap.capture = Some(CaptureDraft::default());
            assert!(!send(&mut tap, 162, true, false));
            assert!(!send(&mut tap, 162, true, false));
            assert!(!send(&mut tap, 120, true, true));
            assert!(!send(&mut tap, order[0], false, false));
            assert!(
                heard
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|event| matches!(event, Key::Captured(_, None)))
            );
            assert!(!send(&mut tap, order[1], false, false));
            let events = heard.lock().unwrap();
            let Some(Key::Captured(_, Some(key))) = events.last() else {
                panic!("capture did not finish")
            };
            assert_eq!(key.code_list(), [162, 120]);
            assert_eq!(key.label, "Key 162 + Key 120");
        }
    }

    #[test]
    fn escape_cancels_capture_and_consumes_its_matching_release() {
        let (mut tap, heard) = recording_tap(vec![80], Vec::new());
        tap.capture = Some(CaptureDraft::default());
        assert!(!send(&mut tap, platform::ESCAPE, true, false));
        assert!(!send(&mut tap, platform::ESCAPE, false, false));
        assert!(tap.capture.is_none());
        assert!(matches!(
            heard.lock().unwrap().as_slice(),
            [Key::CaptureCancelled { .. }]
        ));
    }

    #[test]
    fn duplicate_hook_and_poll_capture_events_commit_one_chord_without_dictation() {
        let (mut tap, heard) = recording_tap(vec![120], Vec::new());
        tap.capture = Some(CaptureDraft {
            session: 42,
            ..CaptureDraft::default()
        });
        for (code, down) in [
            (162, true),
            (162, true),
            (120, true),
            (120, true),
            (162, false),
            (162, false),
            (120, false),
            (120, false),
        ] {
            tap.handle_captured(
                42,
                Stroke {
                    code,
                    down,
                    repeat: false,
                    modified: false,
                    at: 1.0,
                },
                || format!("Key {code}"),
            );
        }
        let events = heard.lock().unwrap();
        assert!(
            events
                .iter()
                .all(|event| matches!(event, Key::Captured(_, _)))
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Key::Captured(_, Some(_))))
                .count(),
            1
        );
        let Some(Key::Captured(_, Some(key))) = events.last() else {
            panic!("capture did not finish")
        };
        assert_eq!(key.code_list(), [162, 120]);
        assert!(tap.down_keys.is_empty());
        assert!(!tap.pressed);
    }

    #[test]
    fn queued_capture_events_cannot_enter_a_later_capture_session() {
        let (mut tap, heard) = recording_tap(vec![80], Vec::new());
        tap.capture = Some(CaptureDraft {
            session: 42,
            ..CaptureDraft::default()
        });
        let stroke = |down| Stroke {
            code: 120,
            down,
            repeat: false,
            modified: false,
            at: 1.0,
        };
        tap.handle_captured(41, stroke(true), || "Old F9".into());
        assert!(heard.lock().unwrap().is_empty());
        tap.handle_captured(42, stroke(true), || "F9".into());
        tap.handle_captured(41, stroke(false), String::new);
        assert!(tap.capture.as_ref().unwrap().down.contains(&120));
        tap.handle_captured(42, stroke(false), String::new);
        let events = heard.lock().unwrap();
        let Some(Key::Captured(capture, Some(key))) = events.last() else {
            panic!("capture did not finish")
        };
        assert_eq!(capture.session, 42);
        assert_eq!(key.label, "F9");
    }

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
            bindings: vec![Binding {
                codes: vec![P],
                toggle: false,
            }],
            down_keys: Vec::new(),
            suppressed: Vec::new(),
            pressed: false,
            passes_through: Vec::new(),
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
            bindings: vec![
                Binding {
                    codes: vec![CTRL, F9],
                    toggle: false,
                },
                Binding {
                    codes: vec![121],
                    toggle: true,
                },
            ],
            down_keys: Vec::new(),
            suppressed: Vec::new(),
            pressed: false,
            passes_through: Vec::new(),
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
