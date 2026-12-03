//! The macOS pieces Rune does not cover: the system-wide key tap, pasting into another app,
//! privacy permissions, and system sounds.

use crate::app::KeyCapture;
use crate::prefs::{DictationKey, Sound};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting, NSSound, NSStatusBar, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString};
use std::ffi::{c_ulong, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

type Ref = *const c_void;
type TapCallback = unsafe extern "C" fn(proxy: Ref, kind: u32, event: Ref, info: *mut c_void) -> Ref;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGEventTapCreate(tap: u32, place: u32, options: u32, events: u64, callback: TapCallback, info: *mut c_void) -> Ref;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventGetTimestamp(event: Ref) -> u64;
    fn CGEventKeyboardGetUnicodeString(event: Ref, capacity: c_ulong, length: *mut c_ulong, string: *mut u16);
    fn CGEventSourceCreate(state: i32) -> Ref;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventPostToPid(pid: i32, event: Ref);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: Ref;
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRunLoopGetMain() -> Ref;
    fn CFRunLoopAddSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRelease(object: Ref);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: Ref;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> u8;
}

const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
const FIELD_AUTOREPEAT: u32 = 8;
const FIELD_KEYCODE: u32 = 9;
const CAPS_LOCK: u64 = 0x1_0000;
const SHIFT: u64 = 0x2_0000;
const CONTROL: u64 = 0x4_0000;
const OPTION: u64 = 0x8_0000;
const COMMAND: u64 = 0x10_0000;
const NUMERIC_PAD: u64 = 0x20_0000;
const FUNCTION: u64 = 0x80_0000;
const COMBINED_SESSION_STATE: i32 = 0;
const PRIVATE_STATE: i32 = -1;
const ESCAPE: u16 = 53;
const V: u16 = 9;

// Permissions

pub fn accessibility_allowed() -> bool {
    // SAFETY: takes no arguments and only reads the process's trust state.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Adds Blah to the Accessibility list, so the person only has to switch it on.
pub fn request_accessibility() {
    // SAFETY: the key is a constant CFString, which is toll-free bridged with NSString, and the
    // dictionary lives until the call returns.
    unsafe {
        let key: &NSString = &*kAXTrustedCheckOptionPrompt.cast();
        let options = NSDictionary::from_slices(&[key], &[&*NSNumber::new_bool(true)]);
        AXIsProcessTrustedWithOptions(Retained::as_ptr(&options).cast());
    }
    open_privacy("Privacy_Accessibility");
}

pub fn input_monitoring_allowed() -> bool {
    // SAFETY: takes no arguments and only reads the process's access state.
    unsafe { CGPreflightListenEventAccess() }
}

pub fn request_input_monitoring() {
    // SAFETY: takes no arguments; macOS shows its own prompt the first time.
    unsafe { CGRequestListenEventAccess() };
    open_privacy("Privacy_ListenEvent");
}

pub fn open_privacy(pane: &str) {
    open(&format!("x-apple.systempreferences:com.apple.preference.security?{pane}"));
}

/// Opens an address the way Finder would. Rune opens only web and mail links.
pub fn open(address: &str) {
    let _ = std::process::Command::new("open").arg(address).spawn();
}

/// The height of the menu bar's items, in points.
pub fn menu_bar_thickness() -> f32 {
    NSStatusBar::systemStatusBar().thickness() as f32
}

pub fn frontmost_app() -> Option<i32> {
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|app| app.processIdentifier())
}

// The key tap

/// What the key tap hears.
pub enum Key {
    /// The dictation key went down, with the app that was in front.
    Press { at: f64, target: Option<i32> },
    Release { at: f64 },
    /// Another key went down while the dictation key was held: a shortcut, not a dictation.
    Chord,
    /// Escape, while `ESCAPE_CANCELS` was set. The press was kept from the app in front.
    Escape,
    /// macOS switched the tap off for a moment, so a release may have been missed.
    Interrupted,
    /// Progress recording a new dictation key, and the key once one was chosen.
    Captured(KeyCapture, Option<DictationKey>),
    CaptureCancelled,
}

/// Set while Escape has something to cancel. Otherwise Escape reaches the app in front.
pub static ESCAPE_CANCELS: AtomicBool = AtomicBool::new(false);

struct Tap {
    key: u16,
    pressed: bool,
    /// The key went down with a modifier held, so the press belongs to the app in front.
    passes_through: bool,
    suppress_escape: bool,
    /// Recording a new dictation key: the key held so far.
    capture: Option<Option<DictationKey>>,
    /// Mach ports and their run loop sources, as addresses so the tap can live in a static.
    ports: Vec<(usize, usize)>,
    sink: Option<Box<dyn Fn(Key) + Send>>,
}

static TAP: Mutex<Tap> = Mutex::new(Tap { key: DictationKey::GLOBE, pressed: false, passes_through: false, suppress_escape: false, capture: None, ports: Vec::new(), sink: None });

fn tap() -> std::sync::MutexGuard<'static, Tap> {
    TAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts listening for the dictation key. False when macOS refuses, which means Input
/// Monitoring or Accessibility is not allowed.
pub fn start_keys(sink: impl Fn(Key) + Send + 'static) -> bool {
    let mut tap = tap();
    tap.sink = Some(Box::new(sink));
    if !tap.ports.is_empty() {
        return true;
    }
    // Modifier keys are only observed, so Option and Command keep their normal behavior.
    // Ordinary keys need a tap that can keep the dictation key from typing.
    for (events, options) in [((1u64 << KEY_DOWN) | (1 << KEY_UP), 0), (1 << FLAGS_CHANGED, 1)] {
        // SAFETY: the callback is a plain function and uses no context pointer. The port and
        // source are kept until `stop_keys` releases them.
        unsafe {
            let port = CGEventTapCreate(1, 0, options, events, on_event, std::ptr::null_mut());
            if port.is_null() {
                drop(tap);
                stop_keys();
                return false;
            }
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
            CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(port, true);
            tap.ports.push((port as usize, source as usize));
        }
    }
    true
}

pub fn stop_keys() {
    let mut tap = tap();
    for (port, source) in tap.ports.drain(..) {
        // SAFETY: both were created in `start_keys` and are released exactly once here.
        unsafe {
            CGEventTapEnable(port as Ref, false);
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source as Ref, kCFRunLoopCommonModes);
            CFMachPortInvalidate(port as Ref);
            CFRelease(source as Ref);
            CFRelease(port as Ref);
        }
    }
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

unsafe extern "C" fn on_event(_: Ref, kind: u32, event: Ref, _: *mut c_void) -> Ref {
    let mut tap = tap();
    // SAFETY: macOS passes a valid event for the duration of the callback.
    if unsafe { handle(&mut tap, kind, event) } { event } else { std::ptr::null() }
}

/// Returns whether the event continues to the app in front.
unsafe fn handle(tap: &mut Tap, kind: u32, event: Ref) -> bool {
    let emit = |key: Key| {
        if let Some(sink) = &tap.sink {
            sink(key);
        }
    };
    if kind == TAP_DISABLED_BY_TIMEOUT || kind == TAP_DISABLED_BY_USER {
        emit(Key::Interrupted);
        (tap.pressed, tap.passes_through) = (false, false);
        for (port, _) in &tap.ports {
            // SAFETY: the port is alive while it is in `ports`.
            unsafe { CGEventTapEnable(*port as Ref, true) };
        }
        return true;
    }
    // SAFETY: reading fields of the event macOS passed in.
    let (code, flags, repeat, at) = unsafe {
        (
            CGEventGetIntegerValueField(event, FIELD_KEYCODE) as u16,
            CGEventGetFlags(event),
            CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT) != 0,
            CGEventGetTimestamp(event) as f64 / 1e9,
        )
    };
    let down = if kind == FLAGS_CHANGED { modifier_is_down(code, flags) } else { kind == KEY_DOWN };
    // Modifiers held besides the key itself.
    let held = flags & (COMMAND | CONTROL | OPTION | SHIFT) & !own_modifier(code);

    if let Some(candidate) = &mut tap.capture {
        // Every key is kept from the app in front while one is being chosen.
        let mut message = None;
        let mut chosen = None;
        if code == ESCAPE && kind == KEY_DOWN {
            tap.capture = None;
            emit(Key::CaptureCancelled);
            return false;
        } else if code == 57 {
            *candidate = None;
            message = Some("Caps Lock can't be used for hold-to-dictate.");
        } else if !down {
            // The key is chosen on release, so the recorded press cannot start a dictation.
            chosen = candidate.take_if(|candidate| candidate.code == code);
            if chosen.is_none() {
                return false;
            }
        } else if repeat {
            return false;
        } else if held != 0 || candidate.as_ref().is_some_and(|candidate| candidate.code != code) {
            *candidate = None;
            message = Some("Choose a single key, without a key combination.");
        } else {
            // SAFETY: the event is valid for the callback.
            *candidate = Some(DictationKey { code, label: unsafe { key_label(code, flags, event) } });
        }
        let capture = KeyCapture { candidate: candidate.as_ref().map(|key| key.label.clone()), message: message.map(str::to_owned) };
        if chosen.is_some() {
            tap.capture = None;
        }
        emit(Key::Captured(capture, chosen));
        return false;
    }

    if code == ESCAPE {
        if kind == KEY_UP && tap.suppress_escape {
            tap.suppress_escape = false;
            return false;
        }
        if down {
            if tap.suppress_escape {
                return false;
            }
            if !repeat && ESCAPE_CANCELS.load(Ordering::Relaxed) {
                emit(Key::Escape);
                tap.suppress_escape = true;
                return false;
            }
        }
    }
    if code != tap.key {
        if down && tap.pressed && !tap.passes_through {
            emit(Key::Chord);
        }
        return true;
    }
    if repeat || down == tap.pressed {
        return tap.passes_through;
    }
    tap.pressed = down;
    if down {
        tap.passes_through = held != 0;
        if tap.passes_through {
            return true;
        }
        emit(Key::Press { at, target: frontmost_app() });
    } else {
        if tap.passes_through {
            tap.passes_through = false;
            return true;
        }
        emit(Key::Release { at });
    }
    false
}

/// Whether a modifier key is down, from the device-specific flag bits in IOKit's IOLLEvent.h,
/// which tell left from right.
fn modifier_is_down(code: u16, flags: u64) -> bool {
    let mask = match code {
        63 => FUNCTION,
        57 => CAPS_LOCK,
        54 => 0x10,
        55 => 0x08,
        56 => 0x02,
        60 => 0x04,
        58 => 0x20,
        61 => 0x40,
        59 => 0x01,
        62 => 0x2000,
        _ => return false,
    };
    flags & mask != 0
}

fn own_modifier(code: u16) -> u64 {
    match code {
        54 | 55 => COMMAND,
        59 | 62 => CONTROL,
        58 | 61 => OPTION,
        56 | 60 => SHIFT,
        _ => 0,
    }
}

unsafe fn key_label(code: u16, flags: u64, event: Ref) -> String {
    const NAMES: &[(u16, &str)] = &[
        (36, "Return"), (48, "Tab"), (49, "Space"), (51, "Delete"), (63, "Globe / Fn"),
        (54, "Right Command"), (55, "Left Command"), (56, "Left Shift"), (60, "Right Shift"),
        (58, "Left Option"), (61, "Right Option"), (59, "Left Control"), (62, "Right Control"),
        (76, "Keypad Enter"), (114, "Help"), (115, "Home"), (116, "Page Up"), (117, "Forward Delete"),
        (119, "End"), (121, "Page Down"), (123, "Left Arrow"), (124, "Right Arrow"), (125, "Down Arrow"), (126, "Up Arrow"),
        (122, "F1"), (120, "F2"), (99, "F3"), (118, "F4"), (96, "F5"), (97, "F6"), (98, "F7"), (100, "F8"), (101, "F9"), (109, "F10"),
        (103, "F11"), (111, "F12"), (105, "F13"), (107, "F14"), (113, "F15"), (106, "F16"), (64, "F17"), (79, "F18"), (80, "F19"), (90, "F20"),
    ];
    if let Some((_, name)) = NAMES.iter().find(|(known, _)| *known == code) {
        return (*name).to_owned();
    }
    let mut buffer = [0u16; 8];
    let mut length: c_ulong = 0;
    // SAFETY: the buffer's capacity is passed, and macOS writes at most that many units.
    unsafe { CGEventKeyboardGetUnicodeString(event, buffer.len() as c_ulong, &mut length, buffer.as_mut_ptr()) };
    let typed = String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())]);
    if typed.is_empty() || typed.chars().any(char::is_control) {
        return format!("Key {code}");
    }
    let label = typed.to_uppercase();
    if flags & NUMERIC_PAD != 0 { format!("Keypad {label}") } else { label }
}

// Pasting

/// Every flavor of every clipboard item, to put back after a paste.
type Snapshot = Vec<Vec<(Retained<NSString>, Retained<NSData>)>>;

pub struct Cancelled;

/// Pastes transcripts through the clipboard and puts the person's clipboard back afterwards.
#[derive(Default)]
pub struct Clipboard {
    /// The clipboard as it was when the key went down, with its change count.
    prepared: Option<(isize, Snapshot)>,
    /// The person's clipboard while a transcript sits on it, the change count the transcript
    /// has, and when to put it back.
    pending: Option<(Snapshot, isize, Instant)>,
}

impl Clipboard {
    /// Reading every flavor can make other apps render large data, so this runs when the key
    /// goes down instead of between release and paste.
    pub fn prepare(&mut self) {
        let pasteboard = NSPasteboard::generalPasteboard();
        if self.pending.is_none() && self.prepared.as_ref().is_none_or(|(count, _)| *count != pasteboard.changeCount()) {
            self.prepared = Some((pasteboard.changeCount(), snapshot(&pasteboard)));
        }
    }

    pub fn copy(text: &str) {
        let pasteboard = NSPasteboard::generalPasteboard();
        pasteboard.clearContents();
        // SAFETY: the type is a constant string AppKit exports.
        pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    }

    /// Pastes `text` into `target` if it is still the app in front. Otherwise the text stays
    /// on the clipboard and this returns false.
    pub fn paste(&mut self, text: &str, target: Option<i32>, cancelled: &AtomicBool) -> Result<bool, Cancelled> {
        let check = || if cancelled.load(Ordering::Relaxed) { Err(Cancelled) } else { Ok(()) };
        let modifiers_held = || {
            // SAFETY: reads the current modifier state.
            unsafe { CGEventSourceFlagsState(COMBINED_SESSION_STATE) & (COMMAND | OPTION | CONTROL | SHIFT | FUNCTION) != 0 }
        };
        // Hands-free recording ends on key down. Wait for the key to come up before Command-V.
        for _ in 0..100 {
            check()?;
            if !modifiers_held() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        check()?;
        let in_front = |target: i32| frontmost_app() == Some(target) && !modifiers_held();
        let Some(target) = target.filter(|&target| accessibility_allowed() && target != std::process::id() as i32 && in_front(target)) else {
            Self::copy(text);
            return Ok(false);
        };
        let pasteboard = NSPasteboard::generalPasteboard();
        let count = pasteboard.changeCount();
        // A paste that lands while the last transcript is still on the clipboard must put back
        // what the person had, not that transcript.
        let previous = match (self.pending.take(), self.prepared.take()) {
            (Some((items, pending, _)), _) if pending == count => items,
            (_, Some((prepared, items))) if prepared == count => items,
            _ => snapshot(&pasteboard),
        };
        check()?;
        Self::copy(text);
        let revision = pasteboard.changeCount();
        if !in_front(target) {
            return Ok(false);
        }
        check()?;
        // SAFETY: the source and events are created, posted, and released here.
        unsafe {
            let source = CGEventSourceCreate(PRIVATE_STATE);
            for down in [true, false] {
                let event = CGEventCreateKeyboardEvent(source, V, down);
                if !event.is_null() {
                    CGEventSetFlags(event, COMMAND);
                    CGEventPostToPid(target, event);
                    CFRelease(event);
                }
            }
            if !source.is_null() {
                CFRelease(source);
            }
        }
        // The app needs a moment to read the transcript before the clipboard changes back.
        self.pending = Some((previous, revision, Instant::now() + Duration::from_millis(500)));
        Ok(true)
    }

    /// When the person's clipboard should be put back.
    pub fn restore_at(&self) -> Option<Instant> {
        self.pending.as_ref().map(|(_, _, due)| *due)
    }

    /// Puts the person's clipboard back, unless they copied something else in the meantime.
    pub fn restore(&mut self) {
        let Some((items, revision, _)) = self.pending.take() else { return };
        let pasteboard = NSPasteboard::generalPasteboard();
        if pasteboard.changeCount() != revision {
            return;
        }
        pasteboard.clearContents();
        let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = items
            .into_iter()
            .map(|flavors| {
                let item = NSPasteboardItem::new();
                for (flavor, data) in flavors {
                    item.setData_forType(&data, &flavor);
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        pasteboard.writeObjects(&NSArray::from_retained_slice(&items));
    }
}

fn snapshot(pasteboard: &NSPasteboard) -> Snapshot {
    let Some(items) = pasteboard.pasteboardItems() else { return Vec::new() };
    items.iter().map(|item| item.types().iter().filter_map(|flavor| item.dataForType(&flavor).map(|data| (flavor, data))).collect()).collect()
}

// Sounds

/// Plays the macOS system sounds for recording start and stop.
#[derive(Default)]
pub struct Sounds {
    current: Option<Retained<NSSound>>,
}

impl Sounds {
    pub fn play(&mut self, sound: Sound, volume: f32) {
        if let Some(current) = self.current.take() {
            current.stop();
        }
        if sound == Sound::Off {
            return;
        }
        let path = NSString::from_str(&format!("/System/Library/Sounds/{}.aiff", sound.name()));
        // A private instance, so the volume does not change shared system sounds.
        let Some(sound) = NSSound::initWithContentsOfFile_byReference(NSSound::alloc(), &path, false) else { return };
        sound.setVolume(volume.clamp(0.0, 1.0));
        sound.play();
        self.current = Some(sound);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn the_dictation_key_is_kept_from_other_apps_only_when_pressed_alone() {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        let name = |key: Key| match key {
            Key::Press { .. } => "press",
            Key::Release { .. } => "release",
            Key::Chord => "chord",
            Key::Escape => "escape",
            _ => "other",
        };
        let mut tap = Tap { key: 35, pressed: false, passes_through: false, suppress_escape: false, capture: None, ports: Vec::new(), sink: Some(Box::new(move |key| sink.lock().unwrap().push(name(key)))) };
        // Returns whether the event reached the app in front.
        let mut send = |code: u16, down: bool, flags: u64| unsafe {
            let event = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
            CGEventSetFlags(event, flags);
            let passed = handle(&mut tap, if down { KEY_DOWN } else { KEY_UP }, event);
            CFRelease(event);
            passed
        };
        // P alone starts and ends a dictation, and types nothing.
        assert!(!send(35, true, 0) && !send(35, false, 0));
        // Command-P is still Print.
        assert!(send(35, true, COMMAND) && send(35, false, COMMAND));
        // Another key while P is held makes it a shortcut, and that key is typed.
        assert!(!send(35, true, 0) && send(0, true, 0) && !send(35, false, 0));
        // Escape belongs to the app in front unless a dictation can be cancelled.
        assert!(send(ESCAPE, true, 0) && send(ESCAPE, false, 0));
        ESCAPE_CANCELS.store(true, Ordering::Relaxed);
        assert!(!send(ESCAPE, true, 0) && !send(ESCAPE, false, 0));
        ESCAPE_CANCELS.store(false, Ordering::Relaxed);
        assert_eq!(*heard.lock().unwrap(), ["press", "release", "press", "chord", "release", "escape"]);
    }
}
