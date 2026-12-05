//! The macOS pieces Rune does not cover: the system-wide key tap, pasting into another app,
//! privacy permissions, system sounds, and the active display and Space for the indicator.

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
use rune::{DisplayTarget, MicPermission, NativeDisplayId, Recorder};
use std::ffi::{c_ulong, c_void};
use std::sync::Mutex;

type Ref = *const c_void;
type TapCallback = unsafe extern "C" fn(proxy: Ref, kind: u32, event: Ref, info: *mut c_void) -> Ref;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgRect {
    origin: CgPoint,
    size: CgSize,
}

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
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> Ref;
    fn CGRectMakeWithDictionaryRepresentation(dict: Ref, rect: *mut CgRect) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: Ref;
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRunLoopGetMain() -> Ref;
    fn CFRunLoopAddSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, idx: isize) -> Ref;
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: isize, value_ptr: *mut c_void) -> bool;
    fn CFRelease(object: Ref);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: Ref;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCopyAttributeValue(element: Ref, attribute: Ref, value: *mut Ref) -> i32;
    fn AXValueGetValue(value: Ref, kind: u32, out: *mut c_void) -> bool;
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

const AX_SUCCESS: i32 = 0;
const AX_NO_VALUE: i32 = -25212;
const AX_VALUE_CGPOINT: u32 = 1;
const AX_VALUE_CGSIZE: u32 = 2;
const CF_NUMBER_SINT32: isize = 3;
const CF_NUMBER_DOUBLE: isize = 13;
const WINDOW_LIST_ON_SCREEN_ONLY: u32 = 1 << 0;
const WINDOW_LIST_EXCLUDE_DESKTOP: u32 = 1 << 4;

/// Releases a CoreFoundation / Accessibility object when dropped.
struct OwnedCf(Ref);

impl OwnedCf {
    fn new(ptr: Ref) -> Option<Self> {
        (!ptr.is_null()).then_some(Self(ptr))
    }
}

impl Drop for OwnedCf {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a non-null owned CF object created or copied by CoreFoundation/AX/CG.
        unsafe { CFRelease(self.0) };
    }
}

/// The active display where dictation is happening: prefers the screen holding the frontmost
/// app's focused on-screen window (including Blah's own window during Preview), then falls back
/// to the screen under the pointer and finally `mainScreen`. Coordinates are local to that
/// display so Rune creates and paces the panel directly on it. Answers on the main thread only.
pub fn active_screen() -> Option<Screen> {
    let mtm = MainThreadMarker::new()?;
    let screens: Vec<Retained<NSScreen>> = NSScreen::screens(mtm).iter().collect();
    // AppKit measures up from the bottom left of the primary display, CG/Rune down from its top left.
    let primary = screens.first()?.frame().size.height;
    let cg_frames: Vec<[f64; 4]> = screens
        .iter()
        .map(|screen| {
            let frame = screen.frame();
            [frame.origin.x, primary - frame.origin.y - frame.size.height, frame.size.width, frame.size.height]
        })
        .collect();
    let appkit_frames: Vec<[f64; 4]> = screens
        .iter()
        .map(|screen| {
            let frame = screen.frame();
            [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height]
        })
        .collect();

    let screen = screen_for_focused_app(mtm, &screens, &cg_frames)
        .or_else(|| {
            let pointer = NSEvent::mouseLocation();
            screen_index_for_point(&appkit_frames, (pointer.x, pointer.y)).map(|index| screens[index].clone())
        })
        .or_else(|| NSScreen::mainScreen(mtm))
        .or_else(|| screens.first().cloned())?;

    let (frame, visible) = (screen.frame(), screen.visibleFrame());
    let (top, left, right) = (screen.safeAreaInsets().top, screen.auxiliaryTopLeftArea().size.width, screen.auxiliaryTopRightArea().size.width);
    let notch = if top > 0.0 && left > 0.0 && right > 0.0 {
        (frame.size.width - left - right, top)
    } else {
        let menu_bar = frame.origin.y + frame.size.height - visible.origin.y - visible.size.height;
        (180.0, menu_bar.max(24.0))
    };
    let display_id = screen_id(&screen);
    let (display, frame_rect, visible_rect) = if display_id != 0 {
        let local_visible = [
            (visible.origin.x - frame.origin.x) as f32,
            (frame.origin.y + frame.size.height - visible.origin.y - visible.size.height) as f32,
            visible.size.width as f32,
            visible.size.height as f32,
        ];
        (Some(DisplayTarget::Native(NativeDisplayId::MacOS(display_id))), [0.0, 0.0, frame.size.width as f32, frame.size.height as f32], local_visible)
    } else {
        let from_top = |x: f64, y: f64, width: f64, height: f64| [x as f32, (primary - y - height) as f32, width as f32, height as f32];
        (None, from_top(frame.origin.x, frame.origin.y, frame.size.width, frame.size.height), from_top(visible.origin.x, visible.origin.y, visible.size.width, visible.size.height))
    };
    Some(Screen { display, frame: frame_rect, visible: visible_rect, notch: (notch.0 as f32, notch.1 as f32) })
}

fn screen_id(screen: &NSScreen) -> u32 {
    let description = screen.deviceDescription();
    let key = NSString::from_str("NSScreenNumber");
    description.objectForKey(&key).and_then(|value| value.downcast::<NSNumber>().ok()).map(|number| number.unsignedIntValue()).unwrap_or(0)
}

fn screen_for_focused_app(mtm: MainThreadMarker, screens: &[Retained<NSScreen>], cg_frames: &[[f64; 4]]) -> Option<Retained<NSScreen>> {
    let pid = frontmost_app()?;
    if pid == std::process::id() as i32 {
        let app = NSApplication::sharedApplication(mtm);
        return app.keyWindow().or_else(|| app.mainWindow()).and_then(|window| window.screen());
    }
    let onscreen = onscreen_windows_for_pid(pid);
    if onscreen.is_empty() {
        return None;
    }
    let rect = match ax_focused_window_rect(pid) {
        AxWindow::Rect(rect) => {
            // Only trust the AX focused window if the app actually has an on-screen window on an
            // active Space overlapping it (avoids stranding on an off-Space or minimized window).
            let index = screen_index_for_rect(cg_frames, rect)?;
            let screen_rect = cg_frames[index];
            if onscreen.iter().any(|&window| overlap_area(window, rect) > 0.0 || overlap_area(window, screen_rect) > 0.0) {
                return Some(screens[index].clone());
            }
            return None;
        }
        // The app explicitly has no focused window (e.g. Finder after clicking empty Desktop).
        AxWindow::NoWindow => return None,
        // AX unavailable or unsupported by this app: use its topmost normal on-screen window.
        AxWindow::Unavailable => onscreen[0],
    };
    screen_index_for_rect(cg_frames, rect).map(|index| screens[index].clone())
}

enum AxWindow {
    Rect([f64; 4]),
    NoWindow,
    Unavailable,
}

fn ax_focused_window_rect(pid: i32) -> AxWindow {
    if !accessibility_allowed() {
        return AxWindow::Unavailable;
    }
    // SAFETY: AXUIElementCreateApplication returns an owned AXUIElementRef (or null), released by OwnedCf.
    let Some(app) = OwnedCf::new(unsafe { AXUIElementCreateApplication(pid) }) else {
        return AxWindow::Unavailable;
    };
    let focused_attr = NSString::from_str("AXFocusedWindow");
    let mut raw_window: Ref = std::ptr::null();
    // SAFETY: `app.0` is valid and `focused_attr` is toll-free bridged to CFStringRef.
    let err = unsafe { AXUIElementCopyAttributeValue(app.0, Retained::as_ptr(&focused_attr).cast(), &mut raw_window) };
    if err == AX_NO_VALUE {
        return AxWindow::NoWindow;
    }
    if err != AX_SUCCESS {
        return AxWindow::Unavailable;
    }
    let Some(window) = OwnedCf::new(raw_window) else {
        return AxWindow::NoWindow;
    };
    let pos_attr = NSString::from_str("AXPosition");
    let size_attr = NSString::from_str("AXSize");
    let (mut raw_pos, mut raw_size): (Ref, Ref) = (std::ptr::null(), std::ptr::null());
    // SAFETY: `window.0` is valid and attributes are toll-free bridged CFStringRefs.
    let pos_ok = unsafe { AXUIElementCopyAttributeValue(window.0, Retained::as_ptr(&pos_attr).cast(), &mut raw_pos) } == AX_SUCCESS;
    let size_ok = unsafe { AXUIElementCopyAttributeValue(window.0, Retained::as_ptr(&size_attr).cast(), &mut raw_size) } == AX_SUCCESS;
    let (Some(pos_val), Some(size_val)) = (OwnedCf::new(raw_pos).filter(|_| pos_ok), OwnedCf::new(raw_size).filter(|_| size_ok)) else {
        return AxWindow::Unavailable;
    };
    let (mut point, mut size) = (CgPoint::default(), CgSize::default());
    // SAFETY: `AXValueGetValue` writes into `point` and `size` matching the requested AXValueType.
    let got_pos = unsafe { AXValueGetValue(pos_val.0, AX_VALUE_CGPOINT, (&mut point as *mut CgPoint).cast()) };
    let got_size = unsafe { AXValueGetValue(size_val.0, AX_VALUE_CGSIZE, (&mut size as *mut CgSize).cast()) };
    if got_pos && got_size && size.width > 0.0 && size.height > 0.0 {
        AxWindow::Rect([point.x, point.y, size.width, size.height])
    } else {
        AxWindow::Unavailable
    }
}

/// Normal-layer (layer 0) visible on-screen window bounds in CG top-left coordinates for `pid`,
/// in front-to-back order. Only windows on currently active Spaces are returned.
fn onscreen_windows_for_pid(pid: i32) -> Vec<[f64; 4]> {
    // SAFETY: CGWindowListCopyWindowInfo returns an owned CFArrayRef (or null), released by OwnedCf.
    let Some(list) = OwnedCf::new(unsafe { CGWindowListCopyWindowInfo(WINDOW_LIST_ON_SCREEN_ONLY | WINDOW_LIST_EXCLUDE_DESKTOP, 0) }) else {
        return Vec::new();
    };
    let key_pid = NSString::from_str("kCGWindowOwnerPID");
    let key_layer = NSString::from_str("kCGWindowLayer");
    let key_alpha = NSString::from_str("kCGWindowAlpha");
    let key_bounds = NSString::from_str("kCGWindowBounds");
    // SAFETY: `list.0` is a valid CFArrayRef of CFDictionaryRef window entries.
    let count = unsafe { CFArrayGetCount(list.0) };
    let mut rects = Vec::new();
    for index in 0..count {
        // SAFETY: `index` is within `0..count`; returned dict is borrowed from `list`.
        let dict = unsafe { CFArrayGetValueAtIndex(list.0, index) };
        if dict.is_null() {
            continue;
        }
        let owner = cf_dict_i32(dict, &key_pid);
        if owner != Some(pid) {
            continue;
        }
        if cf_dict_i32(dict, &key_layer) != Some(0) {
            continue;
        }
        if cf_dict_f64(dict, &key_alpha).is_some_and(|alpha| alpha <= 0.0) {
            continue;
        }
        // SAFETY: `dict` is valid and `key_bounds` is a toll-free bridged CFStringRef.
        let bounds_dict = unsafe { CFDictionaryGetValue(dict, Retained::as_ptr(&key_bounds).cast()) };
        if bounds_dict.is_null() {
            continue;
        }
        let mut rect = CgRect::default();
        // SAFETY: `bounds_dict` is a CFDictionaryRef and `rect` is a valid out-pointer.
        if unsafe { CGRectMakeWithDictionaryRepresentation(bounds_dict, &mut rect) } && rect.size.width > 0.0 && rect.size.height > 0.0 {
            rects.push([rect.origin.x, rect.origin.y, rect.size.width, rect.size.height]);
        }
    }
    rects
}

fn cf_dict_i32(dict: Ref, key: &NSString) -> Option<i32> {
    // SAFETY: `dict` is a valid CFDictionaryRef and `key` is toll-free bridged to CFStringRef.
    let value = unsafe { CFDictionaryGetValue(dict, (key as *const NSString).cast()) };
    if value.is_null() {
        return None;
    }
    let mut out = 0i32;
    // SAFETY: `out` matches `CF_NUMBER_SINT32`.
    unsafe { CFNumberGetValue(value, CF_NUMBER_SINT32, (&mut out as *mut i32).cast()) }.then_some(out)
}

fn cf_dict_f64(dict: Ref, key: &NSString) -> Option<f64> {
    // SAFETY: `dict` is a valid CFDictionaryRef and `key` is toll-free bridged to CFStringRef.
    let value = unsafe { CFDictionaryGetValue(dict, (key as *const NSString).cast()) };
    if value.is_null() {
        return None;
    }
    let mut out = 0f64;
    // SAFETY: `out` matches `CF_NUMBER_DOUBLE`.
    unsafe { CFNumberGetValue(value, CF_NUMBER_DOUBLE, (&mut out as *mut f64).cast()) }.then_some(out)
}

fn overlap_area(a: [f64; 4], b: [f64; 4]) -> f64 {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    if w > 0.0 && h > 0.0 { w * h } else { 0.0 }
}

fn screen_index_for_rect(screens: &[[f64; 4]], rect: [f64; 4]) -> Option<usize> {
    screens
        .iter()
        .enumerate()
        .map(|(index, &screen)| (index, overlap_area(screen, rect)))
        .filter(|&(_, area)| area > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn screen_index_for_point(appkit_screens: &[[f64; 4]], (x, y): (f64, f64)) -> Option<usize> {
    // Match AppKit/Rune containment first (includes the top menu-bar edge `y == origin.y + height`).
    if let Some(index) = appkit_screens.iter().position(|&[ox, oy, w, h]| x >= ox && x < ox + w && y > oy && y <= oy + h) {
        return Some(index);
    }
    if let Some(index) = appkit_screens.iter().position(|&[ox, oy, w, h]| x >= ox && x <= ox + w && y >= oy && y <= oy + h) {
        return Some(index);
    }
    appkit_screens
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let dist = |[ox, oy, w, h]: &[f64; 4]| {
                let dx = x - x.clamp(*ox, *ox + *w);
                let dy = y - y.clamp(*oy, *oy + *h);
                dx * dx + dy * dy
            };
            dist(a).total_cmp(&dist(b))
        })
        .map(|(index, _)| index)
}

/// Keeps the indicator panel on the active desktop/Space and Stage Manager stage.
///
/// Returns `true` once a visible panel has been verified or repaired, or `false` if the panel
/// has not ordered in yet. When a visible panel is not on the active Space (or `force` is set
/// after a coalesced hide/show), orders it out, switches to `MoveToActiveSpace` with
/// `FullScreenAuxiliary` and `CanJoinAllApplications`, restores its window level, and orders it
/// front without activating Blah.
pub fn ensure_on_active_space(panel: Option<u32>, level: isize, force: bool) -> bool {
    use objc2_app_kit::NSWindowCollectionBehavior as Behavior;
    let (Some(mtm), Some(number)) = (MainThreadMarker::new(), panel) else { return false };
    let Some(panel) = NSApplication::sharedApplication(mtm).windowWithWindowNumber(number as isize) else { return false };
    if !panel.isVisible() {
        return false;
    }
    let required = Behavior::Stationary | Behavior::IgnoresCycle | Behavior::FullScreenAuxiliary | Behavior::CanJoinAllApplications;
    let behavior = panel.collectionBehavior();
    let off_space = !panel.isOnActiveSpace();
    let missing_flags = !behavior.contains(required) || (!behavior.contains(Behavior::CanJoinAllSpaces) && !behavior.contains(Behavior::MoveToActiveSpace));
    if !force && !off_space && !missing_flags && panel.level() == level {
        return true;
    }
    if off_space || force {
        // `CanJoinAllSpaces` can lose Space membership in WindowServer under Stage Manager or
        // after full-screen transitions. Ordering out and re-showing with `MoveToActiveSpace`
        // moves the panel straight onto whichever Space is active now.
        panel.orderOut(None);
        panel.setCollectionBehavior(Behavior::MoveToActiveSpace | required);
        panel.setLevel(level);
        panel.orderFrontRegardless();
    } else {
        let space = if behavior.contains(Behavior::MoveToActiveSpace) { Behavior::MoveToActiveSpace } else { Behavior::CanJoinAllSpaces };
        panel.setCollectionBehavior(space | required);
        panel.setLevel(level);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_screen_with_largest_window_overlap() {
        let screens = [[0.0, 0.0, 1512.0, 982.0], [1512.0, 0.0, 2560.0, 1440.0]];
        assert_eq!(screen_index_for_rect(&screens, [1600.0, 100.0, 1200.0, 800.0]), Some(1));
        // Window straddling both monitors picks the one holding most of its area.
        assert_eq!(screen_index_for_rect(&screens, [1400.0, 100.0, 600.0, 500.0]), Some(1));
        assert_eq!(screen_index_for_rect(&screens, [1000.0, 100.0, 600.0, 500.0]), Some(0));
        assert_eq!(screen_index_for_rect(&screens, [5000.0, 0.0, 200.0, 200.0]), None);
    }

    #[test]
    fn pointer_lookup_includes_top_menu_bar_edge_and_boundaries() {
        let screens = [[0.0, 0.0, 1512.0, 982.0], [1512.0, 0.0, 2560.0, 1440.0]];
        // Exact top edge of secondary display (y == origin.y + height) must still match display 1.
        assert_eq!(screen_index_for_point(&screens, (2000.0, 1440.0)), Some(1));
        // Exact top edge of primary display.
        assert_eq!(screen_index_for_point(&screens, (700.0, 982.0)), Some(0));
        // Exact bottom-left corner (0, 0).
        assert_eq!(screen_index_for_point(&screens, (0.0, 0.0)), Some(0));
        // Rightmost pixel of secondary display.
        assert_eq!(screen_index_for_point(&screens, (4072.0, 500.0)), Some(1));
    }
}
