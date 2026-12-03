//! The macOS pieces Rune does not cover: the system-wide key tap, pasting into another app,
//! privacy permissions, system sounds, and the display under the pointer.

use crate::app::Permission;
use crate::dictation::Permissions;
use crate::keys::{self, Stroke};
use crate::prefs::Sound;
use crate::ui::indicator::Screen;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSEvent, NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting, NSScreen, NSSound, NSStatusBar, NSWorkspace};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSNumber, NSString};
use rune::{MicPermission, Recorder};
use std::ffi::{c_ulong, c_void};
use std::sync::Mutex;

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
    fn CGEventKeyboardSetUnicodeString(event: Ref, length: c_ulong, string: *const u16);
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
const LEFT_MOUSE_DOWN: u32 = 1;
const RIGHT_MOUSE_DOWN: u32 = 3;
const OTHER_MOUSE_DOWN: u32 = 25;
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
const V: u16 = 9;
const DELETE: u16 = 51;
const CAPS_LOCK_KEY: u16 = 57;

pub const ESCAPE: u16 = 53;
/// The key Blah starts with, and its name.
pub const DEFAULT_KEY: (u16, &str) = (63, "Globe / Fn");
/// What the system calls its file browser and its settings app.
pub const FILES: &str = "Finder";
pub const SETTINGS: &str = "System Settings";
/// Where launch at login is approved: the address to open, and its name there.
pub const LOGIN_ITEMS: (&str, &str) = ("x-apple.systempreferences:com.apple.LoginItems-Settings.extension", "Login Items");
/// Shown when a dictation key cannot be chosen because the key tap did not start.
pub const CANNOT_LISTEN: &str = "Allow Input Monitoring and Accessibility before choosing a key.";
/// macOS tints the menu bar icon itself, so its color does not matter.
pub const TRAY_COLOR: [u8; 3] = [0, 0, 0];

// Permissions

pub fn permissions() -> Permissions {
    // SAFETY: takes no arguments and only reads the process's access state.
    let input_monitoring = unsafe { CGPreflightListenEventAccess() };
    Permissions { microphone: Recorder::permission() == MicPermission::Granted, input_monitoring, accessibility: accessibility_allowed() }
}

pub fn request(permission: Permission) {
    match permission {
        Permission::Microphone if Recorder::permission() == MicPermission::Undetermined => Recorder::request_permission(|_| {}),
        Permission::Microphone => open_privacy("Privacy_Microphone"),
        Permission::InputMonitoring => {
            // SAFETY: takes no arguments; macOS shows its own prompt the first time.
            unsafe { CGRequestListenEventAccess() };
            open_privacy("Privacy_ListenEvent");
        }
        Permission::Accessibility => request_accessibility(),
    }
}

fn accessibility_allowed() -> bool {
    // SAFETY: takes no arguments and only reads the process's trust state.
    unsafe { AXIsProcessTrusted() != 0 }
}

/// Adds Blah to the Accessibility list, so the person only has to switch it on.
fn request_accessibility() {
    // SAFETY: the key is a constant CFString, which is toll-free bridged with NSString, and the
    // dictionary lives until the call returns.
    unsafe {
        let key: &NSString = &*kAXTrustedCheckOptionPrompt.cast();
        let options = NSDictionary::from_slices(&[key], &[&*NSNumber::new_bool(true)]);
        AXIsProcessTrustedWithOptions(Retained::as_ptr(&options).cast());
    }
    open_privacy("Privacy_Accessibility");
}

fn open_privacy(pane: &str) {
    open(&format!("x-apple.systempreferences:com.apple.preference.security?{pane}"));
}

/// Opens an address the way Finder would. Rune opens only web and mail links.
pub fn open(address: &str) {
    let _ = std::process::Command::new("open").arg(address).spawn();
}

/// The height of the menu bar's items, in points, which the menu bar icon fills.
pub fn tray_icon_height() -> f32 {
    NSStatusBar::systemStatusBar().thickness() as f32
}

pub fn frontmost_app() -> Option<i32> {
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|app| app.processIdentifier())
}

// The key tap

/// Mach ports and their run loop sources, as addresses so they can live in a static.
static PORTS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

fn ports() -> std::sync::MutexGuard<'static, Vec<(usize, usize)>> {
    PORTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts the key tap. False when macOS refuses, which means Input Monitoring or
/// Accessibility is not allowed.
pub fn listen() -> bool {
    let mut ports = ports();
    if !ports.is_empty() {
        return true;
    }
    // Modifier keys are only observed, so Option and Command keep their normal behavior, and
    // so are mouse clicks. Ordinary keys need a tap that can keep the dictation key from typing.
    let observed = (1 << FLAGS_CHANGED) | (1 << LEFT_MOUSE_DOWN) | (1 << RIGHT_MOUSE_DOWN) | (1 << OTHER_MOUSE_DOWN);
    for (events, options) in [((1u64 << KEY_DOWN) | (1 << KEY_UP), 0), (observed, 1)] {
        // SAFETY: the callback is a plain function and uses no context pointer. The port and
        // source are kept until `unlisten` releases them.
        unsafe {
            let port = CGEventTapCreate(1, 0, options, events, on_event, std::ptr::null_mut());
            if port.is_null() {
                drop(ports);
                unlisten();
                return false;
            }
            let source = CFMachPortCreateRunLoopSource(std::ptr::null(), port, 0);
            CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
            CGEventTapEnable(port, true);
            ports.push((port as usize, source as usize));
        }
    }
    true
}

pub fn unlisten() {
    for (port, source) in ports().drain(..) {
        // SAFETY: both were created in `listen` and are released exactly once here.
        unsafe {
            CGEventTapEnable(port as Ref, false);
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source as Ref, kCFRunLoopCommonModes);
            CFMachPortInvalidate(port as Ref);
            CFRelease(source as Ref);
            CFRelease(port as Ref);
        }
    }
}

unsafe extern "C" fn on_event(_: Ref, kind: u32, event: Ref, _: *mut c_void) -> Ref {
    if kind == TAP_DISABLED_BY_TIMEOUT || kind == TAP_DISABLED_BY_USER {
        keys::interrupted();
        for (port, _) in ports().iter() {
            // SAFETY: the port is alive while it is in `PORTS`.
            unsafe { CGEventTapEnable(*port as Ref, true) };
        }
        return event;
    }
    if matches!(kind, LEFT_MOUSE_DOWN | RIGHT_MOUSE_DOWN | OTHER_MOUSE_DOWN) {
        keys::clicked();
        return event;
    }
    // SAFETY: macOS passes a valid event for the duration of the callback.
    let (code, flags, repeat, at) = unsafe {
        (
            CGEventGetIntegerValueField(event, FIELD_KEYCODE) as u16,
            CGEventGetFlags(event),
            CGEventGetIntegerValueField(event, FIELD_AUTOREPEAT) != 0,
            CGEventGetTimestamp(event) as f64 / 1e9,
        )
    };
    let down = if kind == FLAGS_CHANGED { modifier_is_down(code, flags) } else { kind == KEY_DOWN };
    let modified = flags & (COMMAND | CONTROL | OPTION | SHIFT) & !own_modifier(code) != 0;
    // SAFETY: the event is valid for the callback.
    let passes = keys::stroke(Stroke { code, down, repeat, modified, at }, || unsafe { key_label(code, flags, event) });
    if passes { event } else { std::ptr::null() }
}

/// Why a key cannot be the dictation key, if it cannot.
pub fn refused(code: u16) -> Option<&'static str> {
    (code == CAPS_LOCK_KEY).then_some("Caps Lock can't be used for hold-to-dictate.")
}

/// Whether a modifier key is down, from the device-specific flag bits in IOKit's IOLLEvent.h,
/// which tell left from right.
fn modifier_is_down(code: u16, flags: u64) -> bool {
    let mask = match code {
        63 => FUNCTION,
        CAPS_LOCK_KEY => CAPS_LOCK,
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
pub type Snapshot = Vec<Vec<(Retained<NSString>, Retained<NSData>)>>;

/// A number that changes whenever the clipboard does.
pub fn clipboard_revision() -> isize {
    NSPasteboard::generalPasteboard().changeCount()
}

/// Everything on the clipboard, or None when macOS could not read it.
pub fn snapshot() -> Option<Snapshot> {
    let items = NSPasteboard::generalPasteboard().pasteboardItems()?;
    Some(items.iter().map(|item| item.types().iter().filter_map(|flavor| item.dataForType(&flavor).map(|data| (flavor, data))).collect()).collect())
}

/// Puts `items` back on the clipboard, unless it changed since `revision`.
pub fn put_back(items: Snapshot, revision: isize) {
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

/// Puts `text` on the clipboard. False when the clipboard did not take it.
pub fn copy(text: &str) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: the type is a constant string AppKit exports.
    pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
}

pub fn modifiers_held() -> bool {
    // SAFETY: reads the current modifier state.
    unsafe { CGEventSourceFlagsState(COMBINED_SESSION_STATE) & (COMMAND | OPTION | CONTROL | SHIFT | FUNCTION) != 0 }
}

/// Whether Blah may send keys to other apps.
pub fn can_paste() -> bool {
    accessibility_allowed()
}

/// Sends Command-V to the app `target`. True when it was sent.
pub fn send_paste(target: i32) -> bool {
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
    true
}

/// Types into the app `target`: `erase` presses of Delete, then `text`. The keys carry no
/// modifiers of their own, so they type the same while the dictation key is held. True when
/// the keys were sent.
pub fn type_text(target: i32, erase: usize, text: &str) -> bool {
    // SAFETY: the source and events are created, posted, and released here, and each string
    // is passed with its length.
    unsafe {
        let source = CGEventSourceCreate(PRIVATE_STATE);
        let press = |key: u16, text: &[u16]| {
            for down in [true, false] {
                let event = CGEventCreateKeyboardEvent(source, key, down);
                if !event.is_null() {
                    CGEventSetFlags(event, 0);
                    if !text.is_empty() {
                        CGEventKeyboardSetUnicodeString(event, text.len() as c_ulong, text.as_ptr());
                    }
                    CGEventPostToPid(target, event);
                    CFRelease(event);
                }
            }
        };
        for _ in 0..erase {
            press(DELETE, &[]);
        }
        // An event carries up to twenty units of text.
        for chunk in text.encode_utf16().collect::<Vec<u16>>().chunks(20) {
            press(0, chunk);
        }
        if !source.is_null() {
            CFRelease(source);
        }
    }
    true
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

// The indicator's display

/// The display under the pointer, in points from the top left of the primary display. Rune
/// can place an overlay there but does not say which display it chose, where its menu bar and
/// Dock are, or whether it has a notch, so this asks AppKit. It answers on the main thread only.
pub fn screen_under_pointer() -> Option<Screen> {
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
        display: None,
        frame: from_top(frame.origin.x, frame.origin.y, frame.size.width, frame.size.height),
        visible: from_top(visible.origin.x, visible.origin.y, visible.size.width, visible.size.height),
        notch: (notch.0 as f32, notch.1 as f32),
    })
}

/// Makes the indicator's panel, by its window number, appear on every desktop again. Rune sets
/// this when it makes the panel, but the setting has been seen to be gone later, cause unknown,
/// which leaves the indicator on the one desktop it last showed on. Rune repairs the panel's
/// desktops before each show only while the setting is still there, so it is set again first.
pub fn join_every_desktop(panel: Option<u32>) {
    use objc2_app_kit::NSWindowCollectionBehavior as Behavior;
    let (Some(mtm), Some(number)) = (MainThreadMarker::new(), panel) else { return };
    if let Some(panel) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number as isize) {
        // The same set Rune gives its overlays.
        panel.setCollectionBehavior(Behavior::CanJoinAllSpaces | Behavior::Stationary | Behavior::IgnoresCycle | Behavior::FullScreenAuxiliary | Behavior::CanJoinAllApplications);
    }
}
