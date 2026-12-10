//! The Windows pieces Rune does not cover: the system-wide keyboard hook, pasting into another
//! app, system sounds, and the display under the pointer.

use crate::app::Permission;
use crate::dictation::Permissions;
use crate::keys::{self, Stroke};
use crate::prefs::Sound;
use crate::ui::indicator::Screen;
use rune::{DisplayTarget, NativeDisplayId};
use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    DeleteEnhMetaFile, GetEnhMetaFileBits, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, SetEnhMetaFileBits,
};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC_EX,
    MAPVK_VSC_TO_VK_EX, MapVirtualKeyW, SendInput, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
    VK_V,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageExtraInfo,
    GetMessageW, GetWindowThreadProcessId, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED,
    LLKHF_INJECTED, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_CHAR,
    WM_DEADCHAR, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_QUIT,
    WM_RBUTTONDOWN, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
};

pub const ESCAPE: u16 = VK_ESCAPE;
/// The key Blah starts with, and its name. Right Ctrl does nothing when pressed on its own.
pub const DEFAULT_KEY: (u16, &str) = (VK_RCONTROL, "Right Ctrl");
/// What the system calls its file browser and its settings app.
pub const FILES: &str = "File Explorer";
pub const SETTINGS: &str = "Settings";
/// Where launch at login is approved: the address to open, and its name there.
pub const LOGIN_ITEMS: (&str, &str) = ("ms-settings:startupapps", "Startup Apps");
/// Shown when a dictation key cannot be chosen because the keyboard hook did not start.
pub const CANNOT_LISTEN: &str =
    "Windows did not let Blah listen for keys. Quit Blah and open it again.";
/// Windows shows the notification area icon as drawn, on a taskbar that may be dark or light.
/// This is the indicator's violet, which reads on both.
pub const TRAY_COLOR: [u8; 3] = [131, 140, 247];

const MODIFIERS: [u16; 8] = [
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LMENU,
    VK_RMENU,
    VK_LWIN,
    VK_RWIN,
];
const UNICODE_TEXT: u32 = 13;
/// The clipboard format of a vector image, which is a handle that can be read as bytes.
const METAFILE: u32 = 14;

/// Windows asks no permission for a keyboard hook, for sending keys, or for a desktop app's
/// microphone. A microphone switched off in Privacy settings fails when recording starts.
pub fn permissions() -> Permissions {
    Permissions {
        microphone: true,
        input_monitoring: true,
        accessibility: true,
    }
}

pub fn request(_: Permission) {}

/// Opens a page of Settings by its `ms-settings:` address.
pub fn open(address: &str) {
    let _ = std::process::Command::new("explorer").arg(address).spawn();
}

/// The notification area icon is square, as tall as its drawing is wide.
pub fn tray_icon_height() -> f32 {
    22.0
}

/// The process whose window is in front.
pub fn frontmost_app() -> Option<i32> {
    let mut process = 0;
    // SAFETY: reads the foreground window, and writes its process to the number passed.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    (process != 0).then_some(process as i32)
}

fn async_is_down(key: u16) -> bool {
    // SAFETY: reads a key state. Never used to infer the current hook event's own transition.
    unsafe { GetAsyncKeyState(key.into()) < 0 }
}

// The keyboard hook

/// Windows dispatches low-level hook callbacks through the installing thread's message loop.
/// Keep that loop independent from Rune: Rune's UI loop does not guarantee dispatching every
/// low-level input message while it is rendering or handling a settings action.
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static HOOK_WORKER: Mutex<Option<HookWorker>> = Mutex::new(None);
const REFRESH_HOOK: u32 = WM_APP + 17;

struct HookWorker {
    commands: Sender<HookCommand>,
    hook: JoinHandle<()>,
    capture: JoinHandle<()>,
    poll: JoinHandle<()>,
    poll_stop: Arc<AtomicBool>,
}

enum HookCommand {
    Refresh(SyncSender<bool>),
    #[cfg(test)]
    RemoveKeyboard(SyncSender<bool>),
}

struct CaptureInput {
    session: usize,
    stroke: Stroke,
    scan: u32,
    extended: bool,
    #[cfg(debug_assertions)]
    polled: bool,
}

thread_local! {
    static CAPTURE_INPUT: RefCell<Option<Sender<CaptureInput>>> = const { RefCell::new(None) };
}
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);
/// Identifies Blah's own typing, including modifier replay, before injected-release recovery.
const INPUT_MARKER: usize = 0x424c4148;
static MODIFIER_ROUTING: Mutex<ModifierRouting> = Mutex::new(ModifierRouting {
    deferred: Vec::new(),
    forwarded: Vec::new(),
});
/// State tracked from hook events. `GetAsyncKeyState` is not reliable inside a low-level hook
/// callback because Windows updates the asynchronous state after the callback returns.
static KEY_DOWN: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

fn clear_key_state() {
    for key in &KEY_DOWN {
        key.store(false, Ordering::Relaxed);
    }
}

/// Modifiers in a live binding wait until another key tells us whether this is dictation or
/// an ordinary shortcut. Replaying a shortcut includes its final key so it cannot overtake Ctrl.
#[derive(Default)]
struct ModifierRouting {
    deferred: Vec<u16>,
    forwarded: Vec<u16>,
}

#[derive(Debug, PartialEq)]
enum KeyRoute {
    Pass,
    Suppress,
    Replay(Vec<u16>),
}

impl ModifierRouting {
    fn route(
        &mut self,
        code: u16,
        down: bool,
        passes: bool,
        bound: bool,
        live: bool,
        capturing: bool,
    ) -> KeyRoute {
        let modifier = MODIFIERS.contains(&code);
        if capturing {
            self.deferred.clear();
            // A modifier pressed before capture must still get its matching release.
            if !down && self.forwarded.contains(&code) {
                self.forwarded.retain(|&key| key != code);
                return KeyRoute::Pass;
            }
            return KeyRoute::Suppress;
        }
        if !down && modifier {
            if self.forwarded.contains(&code) {
                self.forwarded.retain(|&key| key != code);
                return KeyRoute::Pass;
            }
            if self.deferred.contains(&code) {
                self.deferred.retain(|&key| key != code);
                return KeyRoute::Suppress;
            }
        }
        if down && modifier && bound && live && !self.forwarded.contains(&code) {
            if !self.deferred.contains(&code) {
                self.deferred.push(code);
            }
            return KeyRoute::Suppress;
        }
        if down && passes && !self.deferred.is_empty() {
            let mut replay = std::mem::take(&mut self.deferred);
            self.forwarded.extend(replay.iter().copied());
            if modifier && !self.forwarded.contains(&code) {
                self.forwarded.push(code);
            }
            replay.push(code);
            return KeyRoute::Replay(replay);
        }
        if passes || (modifier && !live) {
            if down && modifier && !self.forwarded.contains(&code) {
                self.forwarded.push(code);
            }
            KeyRoute::Pass
        } else {
            KeyRoute::Suppress
        }
    }
}

fn accepts_key(event: &KBDLLHOOKSTRUCT) -> bool {
    // Remappers (including Copilot customizations) generate injected presses as well as
    // releases. Only Blah's tagged input is synthetic from our point of view.
    let own_input = event.flags & LLKHF_INJECTED != 0 && event.dwExtraInfo == INPUT_MARKER;
    // AltGr's extra Left Ctrl has a distinctive scan code; it is not a physical chord key.
    let altgr_control = event.vkCode == VK_LCONTROL as u32 && event.scanCode == 0x21d;
    !own_input && !altgr_control
}

fn remember_key(key: u16, down: bool) -> bool {
    KEY_DOWN.get(key as usize).is_some_and(|state| {
        let was_down = state.swap(down, Ordering::Relaxed);
        down && was_down
    })
}

fn modifier_held_except(key: u16) -> bool {
    MODIFIERS
        .iter()
        .filter(|&&other| other != key && !(key == VK_RMENU && other == VK_LCONTROL))
        .any(|&other| KEY_DOWN[other as usize].load(Ordering::Relaxed))
}

thread_local! {
    /// Native events used while the test editor has focus, balanced if the window loses focus.
    static WINDOW_KEYS: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
    /// TranslateMessage can queue a character before the key-down is suppressed below.
    static WINDOW_TEXT_KEYS: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
}

/// The focused settings window also receives ordered Win32 key messages. On systems where the
/// global hook misses input to Blah itself, these messages still drive the same binding machine.
pub fn install_settings_input(window: &rune::WindowHandle) {
    let _ = window.with_raw_handle(|handle| {
        if let raw_window_handle::RawWindowHandle::Win32(handle) = handle.as_raw() {
            // SAFETY: Rune calls this on the owning UI thread while this HWND is alive.
            if unsafe {
                SetWindowSubclass(
                    handle.hwnd.get() as HWND,
                    Some(settings_input),
                    INPUT_MARKER,
                    0,
                )
            } == 0
            {
                eprintln!("Blah could not listen for keys in its test editor.");
            }
        }
    });
}

pub fn remove_settings_input(window: &rune::WindowHandle) {
    release_window_keys();
    let _ = window.with_raw_handle(|handle| {
        if let raw_window_handle::RawWindowHandle::Win32(handle) = handle.as_raw() {
            // SAFETY: paired with installation, on the same UI thread before HWND teardown.
            unsafe {
                RemoveWindowSubclass(
                    handle.hwnd.get() as HWND,
                    Some(settings_input),
                    INPUT_MARKER,
                )
            };
        }
    });
}

fn release_window_keys() {
    WINDOW_TEXT_KEYS.with(|keys| keys.borrow_mut().clear());
    let held = WINDOW_KEYS.with(|keys| std::mem::take(&mut *keys.borrow_mut()));
    for code in held {
        remember_key(code, false);
        let passes = keys::stroke(
            Stroke {
                code,
                down: false,
                repeat: false,
                modified: false,
                at: STARTED.elapsed().as_secs_f64(),
            },
            String::new,
        );
        let _ = MODIFIER_ROUTING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .route(code, false, passes, false, false, false);
    }
}

fn window_key(code: u16, scan: u32, extended: bool) -> u16 {
    match code {
        VK_CONTROL => {
            if extended {
                VK_RCONTROL
            } else {
                VK_LCONTROL
            }
        }
        VK_MENU => {
            if extended {
                VK_RMENU
            } else {
                VK_LMENU
            }
        }
        // SAFETY: translates a scan code without changing keyboard state.
        VK_SHIFT => unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) as u16 },
        _ => code,
    }
}

/// The hook can already have observed Right Alt before the window receives AltGr's
/// compatibility Left Ctrl. Feeding that delayed alias into the binding machine would
/// block the partial chord or cancel an active Hold. Keep its release available to balance
/// a Ctrl press that reached the window before Right Alt was known.
pub(crate) fn accepts_window_key(code: u16, down: bool, right_alt_down: bool) -> bool {
    !(code == VK_LCONTROL && down && right_alt_down)
}

unsafe extern "system" fn settings_input(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if message == WM_KILLFOCUS {
        release_window_keys();
    }
    if matches!(message, WM_CHAR | WM_SYSCHAR | WM_DEADCHAR | WM_SYSDEADCHAR)
        && crate::app::DICTATION_TEST_FOCUSED.load(Ordering::Acquire)
        // SAFETY: reads metadata belonging to the current native message.
        && unsafe { GetMessageExtraInfo() } as usize != INPUT_MARKER
    {
        let scan = ((lparam as u32 >> 16) & 0xff)
            | if lparam as u32 & (1 << 24) != 0 {
                0xe000
            } else {
                0
            };
        // SAFETY: maps this character message's physical scan code to its virtual key.
        let code = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX) as u16 };
        if WINDOW_TEXT_KEYS.with(|keys| keys.borrow().contains(&code)) {
            return 0;
        }
    }
    if matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP)
        && keys::is_listening() && !keys::is_capturing()
        // SAFETY: reads the marker belonging to the message currently being dispatched.
        && unsafe { GetMessageExtraInfo() } as usize != INPUT_MARKER
    {
        let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
        let scan = (lparam as u32 >> 16) & 0xff;
        let extended = lparam as u32 & (1 << 24) != 0;
        let code = window_key(wparam as u16, scan, extended);
        let held = WINDOW_KEYS.with(|keys| keys.borrow().contains(&code));
        if crate::app::DICTATION_TEST_FOCUSED.load(Ordering::Acquire) || (!down && held) {
            let altgr =
                KEY_DOWN[VK_RMENU as usize].load(Ordering::Relaxed) || async_is_down(VK_RMENU);
            if !accepts_window_key(code, down, altgr) {
                #[cfg(debug_assertions)]
                eprintln!("dictation-test: ignored AltGr compatibility Ctrl");
                // Rune still needs the original native AltGr sequence for ordinary typing.
                return unsafe { DefSubclassProc(window, message, wparam, lparam) };
            }
            WINDOW_KEYS.with(|keys| {
                let mut keys = keys.borrow_mut();
                if down && !held {
                    keys.push(code);
                }
                if !down {
                    keys.retain(|&key| key != code);
                }
            });
            let repeat = remember_key(code, down) || (down && lparam as u32 & (1 << 30) != 0);
            let bound = keys::binding_contains(code);
            #[cfg(debug_assertions)]
            if bound || MODIFIERS.contains(&code) {
                eprintln!(
                    "dictation-test: window code={code} down={down} repeat={repeat} modified={} modifiers={:?}",
                    modifier_held_except(code),
                    MODIFIERS
                        .iter()
                        .filter(|&&key| KEY_DOWN[key as usize].load(Ordering::Relaxed))
                        .collect::<Vec<_>>()
                );
            }
            let passes = keys::stroke(
                Stroke {
                    code,
                    down,
                    repeat,
                    modified: modifier_held_except(code),
                    at: STARTED.elapsed().as_secs_f64(),
                },
                String::new,
            );
            let live = keys::TYPES_WHILE_HELD.load(Ordering::Relaxed);
            let route = MODIFIER_ROUTING
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .route(code, down, passes, bound, live, false);
            // A window message arrives after Windows has set async state. A deferred modifier
            // must be released there too, so live corrections cannot become Alt/Ctrl shortcuts.
            // Its physical state remains in KEY_DOWN, and ordinary shortcuts replay it below.
            if route == KeyRoute::Suppress
                && down
                && !repeat
                && bound
                && live
                && MODIFIERS.contains(&code)
            {
                send(&[key(code, 0, KEYEVENTF_KEYUP)]);
            }
            let passes = route_passes(route, code, scan, extended);
            if down {
                WINDOW_TEXT_KEYS.with(|keys| {
                    let mut keys = keys.borrow_mut();
                    keys.retain(|&key| key != code);
                    if !passes {
                        keys.push(code);
                    }
                });
            }
            if !passes {
                return 0;
            }
        }
    }
    // SAFETY: forwards the original message through the remaining subclass chain.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

fn route_passes(route: KeyRoute, code: u16, scan: u32, extended: bool) -> bool {
    match route {
        KeyRoute::Pass => true,
        KeyRoute::Suppress => false,
        KeyRoute::Replay(codes) => {
            let mut input: Vec<_> = codes[..codes.len() - 1]
                .iter()
                .map(|&code| key(code, 0, 0))
                .collect();
            input.push(key(
                code,
                scan as u16,
                if extended { KEYEVENTF_EXTENDEDKEY } else { 0 },
            ));
            send(&input);
            false
        }
    }
}

/// Installs the hooks on a dedicated thread with its own message pump. Must be called before
/// the dictation worker starts, so the capture button can rely on a ready listener immediately.
pub fn prepare() -> bool {
    let mut worker = HOOK_WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if worker.as_ref().is_some_and(|worker| {
        !worker.hook.is_finished() && !worker.capture.is_finished() && !worker.poll.is_finished()
    }) && HOOK_THREAD.load(Ordering::Acquire) != 0
    {
        return true;
    }
    if let Some(old) = worker.take() {
        old.poll_stop.store(true, Ordering::Release);
        let thread = HOOK_THREAD.load(Ordering::Acquire);
        if thread != 0 {
            unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
        }
        let _ = old.hook.join();
        let _ = old.poll.join();
        let _ = old.capture.join();
    }
    clear_key_state();
    let (capture_sender, capture_inputs) = channel::<CaptureInput>();
    let Ok(capture) = std::thread::Builder::new()
        .name("blah-key-capture".into())
        .spawn(move || {
            for input in capture_inputs {
                if keys::capture_session() != Some(input.session) {
                    continue;
                }
                #[cfg(debug_assertions)]
                eprintln!(
                    "binding-capture: {} session={} code={} down={}",
                    if input.polled { "poll" } else { "hook" },
                    input.session,
                    input.stroke.code,
                    input.stroke.down
                );
                // Naming a key may call into Windows. It must never delay the low-level hook.
                let name = label_parts(input.stroke.code, input.scan, input.extended);
                keys::captured_stroke(input.session, input.stroke, name);
            }
        })
    else {
        return false;
    };
    let (commands, commands_inbox) = channel();
    let poll_stop = Arc::new(AtomicBool::new(false));
    let poll_stopped = poll_stop.clone();
    let poll_sender = capture_sender.clone();
    let Ok(poll) = std::thread::Builder::new()
        .name("blah-capture-poll".into())
        .spawn(move || capture_poller(poll_sender, &poll_stopped))
    else {
        drop(capture_sender);
        let _ = capture.join();
        return false;
    };
    let (ready_sender, ready_receiver) = sync_channel(1);
    let Ok(hook) = std::thread::Builder::new()
        .name("blah-input-hook".into())
        .spawn(move || {
            CAPTURE_INPUT.with(|sender| *sender.borrow_mut() = Some(capture_sender));
            // SAFETY: this thread owns its hooks and message queue until it exits.
            unsafe {
                let mut message: MSG = zeroed();
                PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
                let module = GetModuleHandleW(null());
                let mut keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0);
                if keyboard.is_null() {
                    let _ = ready_sender.send(false);
                    return;
                }
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), module, 0);
                HOOK_THREAD.store(GetCurrentThreadId(), Ordering::Release);
                let _ = ready_sender.send(true);
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    if message.message == REFRESH_HOOK {
                        for command in commands_inbox.try_iter() {
                            match command {
                                HookCommand::Refresh(reply) => {
                                    if !keyboard.is_null() {
                                        UnhookWindowsHookEx(keyboard);
                                    }
                                    keyboard =
                                        SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0);
                                    clear_key_state();
                                    let _ = reply.send(!keyboard.is_null());
                                }
                                #[cfg(test)]
                                HookCommand::RemoveKeyboard(reply) => {
                                    if !keyboard.is_null() {
                                        UnhookWindowsHookEx(keyboard);
                                    }
                                    keyboard = null_mut();
                                    let _ = reply.send(true);
                                }
                            }
                        }
                    } else {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                if !keyboard.is_null() {
                    UnhookWindowsHookEx(keyboard);
                }
                if !mouse.is_null() {
                    UnhookWindowsHookEx(mouse);
                }

                HOOK_THREAD.store(0, Ordering::Release);
            }
        })
    else {
        poll_stop.store(true, Ordering::Release);
        let _ = poll.join();
        let _ = capture.join();
        return false;
    };
    if ready_receiver.recv().unwrap_or(false) {
        *worker = Some(HookWorker {
            commands,
            hook,
            capture,
            poll,
            poll_stop,
        });
        true
    } else {
        poll_stop.store(true, Ordering::Release);
        let _ = hook.join();
        let _ = poll.join();
        let _ = capture.join();
        false
    }
}

/// Reinstall even when the thread is alive: Windows silently removes timed-out hooks, and
/// remappers may have installed newer hooks. Each capture starts with a fresh acknowledged hook.
pub fn listen() -> bool {
    if !prepare() {
        return false;
    }
    let worker = HOOK_WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(worker) = worker.as_ref() else {
        return false;
    };
    let (reply, ready) = sync_channel(1);
    if worker.commands.send(HookCommand::Refresh(reply)).is_err() {
        return false;
    }
    let thread = HOOK_THREAD.load(Ordering::Acquire);
    // SAFETY: the installing thread created its message queue before reporting readiness.
    if thread == 0 || unsafe { PostThreadMessageW(thread, REFRESH_HOOK, 0, 0) } == 0 {
        return false;
    }
    ready.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

pub fn unlisten() {
    clear_key_state();
}

pub fn shutdown() {
    let worker = HOOK_WORKER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(worker) = worker {
        worker.poll_stop.store(true, Ordering::Release);
        let thread = HOOK_THREAD.load(Ordering::Acquire);
        if thread != 0 {
            // SAFETY: posts to the hook's existing queue, which drains and unhooks on exit.
            unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
        }
        let _ = worker.hook.join();
        let _ = worker.poll.join();
        let _ = worker.capture.join();
    }
    clear_key_state();
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for this code Windows passes a valid event for the duration of the call.
        let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let key = event.vkCode as u16;
        let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        // Own typing is tagged. Input from Windows, firmware and remappers follows the same
        // ordered path for capture and dictation, including injected key-downs.
        let session = keys::capture_session();
        if accepts_key(event) {
            if keys::is_listening() {
                // Track state from the hook's own ordered events. GetAsyncKeyState cannot be used
                // here: Windows updates the asynchronous state after this callback returns.
                let stroke = Stroke {
                    code: key,
                    down,
                    repeat: remember_key(key, down),
                    modified: if event.flags & LLKHF_INJECTED != 0 {
                        // A remapper may have swallowed its physical source modifiers.
                        MODIFIERS.iter().any(|&other| {
                            other != key
                                && !(key == VK_RMENU && other == VK_LCONTROL)
                                && async_is_down(other)
                        })
                    } else {
                        modifier_held_except(key)
                    },
                    at: STARTED.elapsed().as_secs_f64(),
                };
                if let Some(session) = session {
                    CAPTURE_INPUT.with(|sender| {
                        if let Some(sender) = sender.borrow().as_ref() {
                            let _ = sender.send(CaptureInput {
                                session,
                                stroke,
                                scan: event.scanCode,
                                extended: event.flags & LLKHF_EXTENDED != 0,
                                #[cfg(debug_assertions)]
                                polled: false,
                            });
                        }
                    });
                    let route = MODIFIER_ROUTING
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .route(key, down, false, false, false, true);
                    if route != KeyRoute::Pass {
                        return 1;
                    }
                    return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
                }
                let bound = keys::binding_contains(key);
                let passes = keys::stroke(stroke, || label(event));
                let route = MODIFIER_ROUTING
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .route(
                        key,
                        down,
                        passes,
                        bound,
                        keys::TYPES_WHILE_HELD.load(Ordering::Relaxed),
                        false,
                    );
                if !route_passes(
                    route,
                    key,
                    event.scanCode,
                    event.flags & LLKHF_EXTENDED != 0,
                ) {
                    return 1;
                }
            } else if !down {
                // Keep releases balanced if monitoring stops with a deferred modifier held.
                let route = MODIFIER_ROUTING
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .route(key, down, true, false, false, false);
                if route == KeyRoute::Suppress {
                    return 1;
                }
            }
        }
    }
    // SAFETY: passes on exactly what Windows gave this hook.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Some physical keyboards/remappers do not deliver every transition to our hook. Keep the
/// original capture-only async-state fallback outside the callback, after Windows updates it.
/// Polled events use the same session-checked queue as hook events and never start dictation.
fn capture_poller(sender: Sender<CaptureInput>, stop: &AtomicBool) {
    let mut poll = CapturePoll::default();
    while !stop.load(Ordering::Acquire) {
        let session = keys::capture_session();
        let edges = poll.sample(session, async_is_down);
        if let Some(session) = session {
            for (code, down) in edges {
                if keys::capture_session() != Some(session) {
                    break;
                }
                // SAFETY: translates a virtual key without changing keyboard state.
                let scan = unsafe { MapVirtualKeyW(code.into(), MAPVK_VK_TO_VSC_EX) };
                if sender
                    .send(CaptureInput {
                        session,
                        stroke: Stroke {
                            code,
                            down,
                            repeat: false,
                            modified: false, // Capture records every component explicitly.
                            at: STARTED.elapsed().as_secs_f64(),
                        },
                        scan: scan & 0xff,
                        extended: scan & 0xff00 == 0xe000,
                        #[cfg(debug_assertions)]
                        polled: true,
                    })
                    .is_err()
                {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(if session.is_some() { 5 } else { 8 }));
    }
}

struct CapturePoll {
    session: Option<usize>,
    down: [bool; 256],
}

impl Default for CapturePoll {
    fn default() -> Self {
        Self {
            session: None,
            down: [false; 256],
        }
    }
}

impl CapturePoll {
    fn sample(
        &mut self,
        session: Option<usize>,
        mut is_down: impl FnMut(u16) -> bool,
    ) -> Vec<(u16, bool)> {
        if self.session != session {
            self.session = session;
            self.down.fill(false);
        }
        let mut edges = Vec::new();
        if session.is_none() {
            return edges;
        }
        let altgr = is_down(VK_RMENU);
        for code in 1u16..=255 {
            // Exclude mouse buttons and generic modifier aliases, which would duplicate the
            // left/right virtual keys. VK_CANCEL (Ctrl+Break) is a keyboard key.
            if !matches!(code, 0x03 | 0x08..=0xfe)
                || matches!(code, VK_SHIFT | VK_CONTROL | VK_MENU)
            {
                continue;
            }
            // AltGr exposes a synthetic Left Ctrl alongside physical Right Alt.
            let down = is_down(code) && !(code == VK_LCONTROL && altgr);
            if down != self.down[code as usize] {
                self.down[code as usize] = down;
                edges.push((code, down));
            }
        }
        edges
    }
}

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(
            wparam as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
    {
        keys::clicked();
    }
    // SAFETY: passes on exactly what Windows gave this hook.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// The key's name in the person's keyboard layout, such as "Right Ctrl" or "F9".
fn label(event: &KBDLLHOOKSTRUCT) -> String {
    label_parts(
        event.vkCode as u16,
        event.scanCode,
        event.flags & LLKHF_EXTENDED != 0,
    )
}

fn label_parts(vk_code: u16, scan_code: u32, is_extended: bool) -> String {
    if (0x70..=0x87).contains(&vk_code) {
        return format!("F{}", vk_code - 0x6f);
    }
    let modifier = match vk_code {
        VK_LSHIFT => Some("Left Shift"),
        VK_RSHIFT => Some("Right Shift"),
        VK_LCONTROL => Some("Left Ctrl"),
        VK_RCONTROL => Some("Right Ctrl"),
        VK_LMENU => Some("Left Alt"),
        VK_RMENU => Some("Right Alt"),
        VK_LWIN => Some("Left Windows"),
        VK_RWIN => Some("Right Windows"),
        _ => None,
    };
    if let Some(name) = modifier {
        return name.into();
    }
    let mut name = [0u16; 64];
    let extended = u32::from(is_extended);
    // SAFETY: the buffer's length is passed, and Windows writes at most that many units.
    let length = unsafe {
        GetKeyNameTextW(
            ((scan_code << 16) | (extended << 24)) as i32,
            name.as_mut_ptr(),
            name.len() as i32,
        )
    };
    match length {
        1.. => String::from_utf16_lossy(&name[..length as usize]),
        _ => format!("Key {vk_code}"),
    }
}

// Pasting

/// Every format on the clipboard that can be read as bytes, to put back after a paste.
pub type Snapshot = Vec<(u32, Vec<u8>)>;

/// A number that changes whenever the clipboard does.
pub fn clipboard_revision() -> isize {
    // SAFETY: takes no arguments and only reads a counter.
    unsafe { GetClipboardSequenceNumber() as isize }
}

/// Runs `work` with the clipboard open. Another app may hold it for a moment, so this waits
/// up to half a second for it. None when it stayed held.
fn with_clipboard<T>(work: impl FnOnce() -> T) -> Option<T> {
    for _ in 0..50 {
        // SAFETY: opened for this thread, and closed right after `work`.
        if unsafe { OpenClipboard(null_mut()) } != 0 {
            let result = work();
            // SAFETY: this thread opened the clipboard above.
            unsafe { CloseClipboard() };
            return Some(result);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

/// Everything on the clipboard that can be put back, or None when another app kept it held.
pub fn snapshot() -> Option<Snapshot> {
    with_clipboard(|| {
        let mut items = Vec::new();
        let mut format = 0;
        loop {
            // SAFETY: the clipboard is open, and 0 asks for its first format.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return items;
            }
            // Bitmaps, old metafiles and palettes (2, 3, 9) are handles, not memory, and so
            // may be anything from 0x80 up to the formats apps register by name at 0xC000.
            // Windows makes those three again from the image memory and the metafile kept.
            if matches!(format, 2 | 3 | 9 | 0x80..0xC000) {
                continue;
            }
            // SAFETY: the handle is the clipboard's data in this format: a metafile, which
            // is read into a buffer of the size it asks for, or memory, read while locked.
            unsafe {
                let handle = GetClipboardData(format);
                if format == METAFILE {
                    let mut bits = vec![0u8; GetEnhMetaFileBits(handle, 0, null_mut()) as usize];
                    GetEnhMetaFileBits(handle, bits.len() as u32, bits.as_mut_ptr());
                    items.push((format, bits));
                    continue;
                }
                let data = GlobalLock(handle);
                if !data.is_null() {
                    items.push((
                        format,
                        std::slice::from_raw_parts(data.cast::<u8>(), GlobalSize(handle)).to_vec(),
                    ));
                    GlobalUnlock(handle);
                }
            }
        }
    })
}

/// Puts `items` back on the clipboard, unless it changed since `revision`.
pub fn put_back(items: Snapshot, revision: isize) {
    with_clipboard(|| {
        // Compared with the clipboard open, so something copied while waiting for it stays.
        if clipboard_revision() == revision {
            write(&items);
        }
    });
}

/// Puts `text` on the clipboard. False when the clipboard did not take it.
pub fn copy(text: &str) -> bool {
    let text: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    with_clipboard(|| write(&[(UNICODE_TEXT, text)])).unwrap_or(false)
}

/// Replaces what is on the open clipboard with `items`. False when any of it was not taken.
fn write(items: &[(u32, Vec<u8>)]) -> bool {
    // SAFETY: the clipboard is open.
    let emptied = unsafe { EmptyClipboard() } != 0;
    items
        .iter()
        .fold(emptied, |taken, (format, data)| set(*format, data) && taken)
}

/// Puts `data` on the open clipboard as `format`. False when the clipboard did not take it.
fn set(format: u32, data: &[u8]) -> bool {
    // SAFETY: the memory is as long as `data` and written while locked. The clipboard owns
    // the handle once it takes it, and the handle is freed here when the clipboard does not.
    unsafe {
        if format == METAFILE {
            let metafile = SetEnhMetaFileBits(data.len() as u32, data.as_ptr());
            let taken = !SetClipboardData(format, metafile).is_null();
            if !taken {
                DeleteEnhMetaFile(metafile);
            }
            return taken;
        }
        let handle = GlobalAlloc(GMEM_MOVEABLE, data.len());
        let memory = GlobalLock(handle);
        if memory.is_null() {
            GlobalFree(handle);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), memory.cast(), data.len());
        GlobalUnlock(handle);
        let taken = !SetClipboardData(format, handle).is_null();
        if !taken {
            GlobalFree(handle);
        }
        taken
    }
}

pub fn modifiers_held() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(async_is_down)
}

/// Windows lets any app send keys.
pub fn can_paste() -> bool {
    true
}

/// Sends Ctrl-V to the window in front. False when Windows refuses, as it does for a window
/// that runs as administrator while Blah does not.
pub fn send_paste(_: i32) -> bool {
    send(&[
        key(VK_CONTROL, 0, 0),
        key(VK_V, 0, 0),
        key(VK_V, 0, KEYEVENTF_KEYUP),
        key(VK_CONTROL, 0, KEYEVENTF_KEYUP),
    ])
}

/// Types into the window in front: `erase` presses of Backspace, then `text`. False when
/// Windows refuses, as it does for a window that runs as administrator while Blah does not.
pub fn type_text(_: i32, erase: usize, text: &str) -> bool {
    // Binding modifiers are deferred by the hook. If another modifier is still active,
    // abandon live editing rather than turn a correction into Ctrl-Backspace or a shortcut.
    if modifiers_held() {
        return false;
    }
    let erasing = (0..erase).flat_map(|_| [key(VK_BACK, 0, 0), key(VK_BACK, 0, KEYEVENTF_KEYUP)]);
    // Text goes as its UTF-16 units, which need no key of the person's keyboard layout.
    let typing = text.encode_utf16().flat_map(|unit| {
        [
            key(0, unit, KEYEVENTF_UNICODE),
            key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        ]
    });
    send(&erasing.chain(typing).collect::<Vec<INPUT>>())
}

/// One key going down or up: a key by its code, or a unit of text.
fn key(code: u16, unit: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: unit,
                dwFlags: flags
                    | if matches!(code, VK_RCONTROL | VK_RMENU | VK_LWIN | VK_RWIN) {
                        KEYEVENTF_EXTENDEDKEY
                    } else {
                        0
                    },
                time: 0,
                dwExtraInfo: INPUT_MARKER,
            },
        },
    }
}

/// Sends keys to the window in front. False when Windows did not take them all.
fn send(keys: &[INPUT]) -> bool {
    // SAFETY: the count and size passed describe `keys`.
    unsafe {
        SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) == keys.len() as u32
    }
}

// Sounds

/// Plays the Windows system sounds for recording start and stop.
#[derive(Default)]
pub struct Sounds {
    /// The sound file playing now. Windows plays it from this memory.
    current: Vec<u8>,
}

impl Sounds {
    pub fn play(&mut self, sound: Sound, volume: f32) {
        // SAFETY: stops the sound playing, before its memory is replaced below.
        unsafe { PlaySoundW(null(), null_mut(), 0) };
        if sound == Sound::Off {
            return;
        }
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let Ok(file) = std::fs::read(
            std::path::Path::new(&windows)
                .join("Media")
                .join(format!("{}.wav", sound.name())),
        ) else {
            return;
        };
        self.current = file;
        turn_down(&mut self.current, volume.clamp(0.0, 1.0));
        // SAFETY: the memory is a sound file, kept until the next sound stops this one.
        unsafe {
            PlaySoundW(
                self.current.as_ptr().cast(),
                null_mut(),
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            )
        };
    }
}

impl Drop for Sounds {
    fn drop(&mut self) {
        // SAFETY: stops the sound playing, which Windows reads from the memory freed next.
        unsafe { PlaySoundW(null(), null_mut(), 0) };
    }
}

/// Scales the samples of a WAV file in place. Windows plays a sound at one volume, so the
/// volume is applied to the file. Files that are not 16-bit PCM are left as they are.
fn turn_down(wave: &mut [u8], volume: f32) {
    let number =
        |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    // After a 12-byte header come chunks: a four-letter name, a length, and that many bytes.
    let (mut at, mut pcm16) = (12, false);
    while let Some(header) = wave.get(at..at + 8) {
        let (start, name) = (at + 8, [header[0], header[1], header[2], header[3]]);
        let end = start.saturating_add(number(&header[4..])).min(wave.len());
        let body = &mut wave[start..end];
        match &name {
            // The format chunk starts with the encoding, 1 for PCM, and has the sample size at 14.
            b"fmt " if body.len() >= 16 => pcm16 = body[..2] == [1, 0] && body[14..16] == [16, 0],
            b"data" if pcm16 => {
                for sample in body.chunks_exact_mut(2) {
                    let scaled =
                        (f32::from(i16::from_le_bytes([sample[0], sample[1]])) * volume) as i16;
                    sample.copy_from_slice(&scaled.to_le_bytes());
                }
            }
            _ => {}
        }
        // Chunks start on even bytes.
        at = end + (end - start) % 2;
    }
}

// The indicator's display

/// The display under the pointer, in points from its own top left. Windows gives each display
/// its own scale, so Rune is told which display the rectangles belong to.
pub fn active_screen() -> Option<Screen> {
    // SAFETY: each call writes only the struct passed to it, whose size is set first.
    unsafe {
        let mut pointer = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pointer);
        let monitor = MonitorFromPoint(pointer, MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let (mut dpi, mut dpi_down) = (96, 96);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_down);
        let points = |pixels: i32| pixels as f32 * 96.0 / dpi.max(1) as f32;
        let (all, work) = (info.rcMonitor, info.rcWork);
        Some(Screen {
            display: Some(DisplayTarget::Native(NativeDisplayId::Windows(
                monitor as isize,
            ))),
            frame: [
                0.0,
                0.0,
                points(all.right - all.left),
                points(all.bottom - all.top),
            ],
            visible: [
                points(work.left - all.left),
                points(work.top - all.top),
                points(work.right - work.left),
                points(work.bottom - work.top),
            ],
            // No display has a notch. The shape hangs from the top edge, below a taskbar there.
            notch: (180.0, points(work.top - all.top)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_messages_preserve_left_and_right_modifier_bindings() {
        assert_eq!(window_key(VK_CONTROL, 0x1d, false), VK_LCONTROL);
        assert_eq!(window_key(VK_CONTROL, 0x1d, true), VK_RCONTROL);
        assert_eq!(window_key(VK_MENU, 0x38, false), VK_LMENU);
        assert_eq!(window_key(VK_MENU, 0x38, true), VK_RMENU);
        assert_eq!(window_key(VK_SHIFT, 0x2a, false), VK_LSHIFT);
        assert_eq!(window_key(VK_SHIFT, 0x36, false), VK_RSHIFT);
        assert_eq!(window_key(0x20, 0x39, false), 0x20);
    }

    #[test]
    fn capture_poll_emits_edges_and_resets_between_sessions() {
        let mut poll = CapturePoll::default();
        assert!(
            poll.sample(None, |_| panic!("inactive capture queried keys"))
                .is_empty()
        );
        assert_eq!(
            poll.sample(Some(1), |code| code == VK_RCONTROL),
            [(VK_RCONTROL, true)]
        );
        assert!(poll.sample(Some(1), |code| code == VK_RCONTROL).is_empty());
        assert_eq!(poll.sample(Some(1), |_| false), [(VK_RCONTROL, false)]);
        assert_eq!(
            poll.sample(Some(1), |code| code == VK_RCONTROL),
            [(VK_RCONTROL, true)]
        );
        // A later session can start before the inactive poll tick, with a key still held.
        assert_eq!(
            poll.sample(Some(2), |code| code == VK_RCONTROL),
            [(VK_RCONTROL, true)]
        );
        assert!(
            poll.sample(None, |_| panic!("inactive capture queried keys"))
                .is_empty()
        );
        assert_eq!(
            poll.sample(Some(3), |code| code == VK_RCONTROL),
            [(VK_RCONTROL, true)]
        );
    }

    #[test]
    fn capture_poll_ignores_mouse_and_modifier_aliases_and_altgr_control() {
        let mut poll = CapturePoll::default();
        let held = [
            0x01,
            0x02,
            0x04,
            0x05,
            0x06,
            VK_CONTROL,
            VK_SHIFT,
            VK_MENU,
            VK_LCONTROL,
            VK_RMENU,
            0x4f,
        ];
        assert_eq!(
            poll.sample(Some(1), |code| held.contains(&code)),
            [(0x4f, true), (VK_RMENU, true)]
        );
        assert_eq!(
            poll.sample(Some(1), |_| false),
            [(0x4f, false), (VK_RMENU, false)]
        );
        // A real Left Ctrl remains available without AltGr.
        assert_eq!(
            poll.sample(Some(1), |code| code == VK_LCONTROL),
            [(VK_LCONTROL, true)]
        );
    }

    #[test]
    fn listening_reinstalls_a_removed_hook_even_when_its_thread_is_alive() {
        assert!(prepare());
        for _ in 0..3 {
            assert!(listen());
            let (reply, removed) = sync_channel(1);
            {
                let worker = HOOK_WORKER
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                worker
                    .as_ref()
                    .unwrap()
                    .commands
                    .send(HookCommand::RemoveKeyboard(reply))
                    .unwrap();
                unsafe {
                    PostThreadMessageW(HOOK_THREAD.load(Ordering::Acquire), REFRESH_HOOK, 0, 0)
                };
            }
            assert!(removed.recv_timeout(Duration::from_secs(2)).unwrap());
            assert_ne!(HOOK_THREAD.load(Ordering::Acquire), 0);
            assert!(listen());
        }
        shutdown();
    }

    #[test]
    fn ctrl_shortcuts_pass_when_live_input_is_off() {
        let mut routing = ModifierRouting::default();
        assert_eq!(
            routing.route(VK_RCONTROL, true, false, true, false, false),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(0x43, true, true, false, false, false),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(0x43, false, true, false, false, false),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(VK_RCONTROL, false, false, true, false, false),
            KeyRoute::Pass
        );
    }

    #[test]
    fn a_live_chord_keeps_its_modifiers_out_of_windows_in_either_release_order() {
        for order in [[VK_LCONTROL, 120], [120, VK_LCONTROL]] {
            let mut routing = ModifierRouting::default();
            assert_eq!(
                routing.route(VK_LCONTROL, true, true, true, true, false),
                KeyRoute::Suppress
            );
            assert_eq!(
                routing.route(VK_LCONTROL, true, true, true, true, false),
                KeyRoute::Suppress
            );
            assert_eq!(
                routing.route(120, true, false, true, true, false),
                KeyRoute::Suppress
            );
            for code in order {
                assert_eq!(
                    routing.route(code, false, code == VK_LCONTROL, true, true, false),
                    KeyRoute::Suppress
                );
            }
            assert!(routing.deferred.is_empty());
            assert!(routing.forwarded.is_empty());
        }
    }

    #[test]
    fn a_live_modifier_is_replayed_before_an_ordinary_shortcut_key() {
        let mut routing = ModifierRouting::default();
        assert_eq!(
            routing.route(VK_LCONTROL, true, true, true, true, false),
            KeyRoute::Suppress
        );
        assert_eq!(
            routing.route(VK_LSHIFT, true, true, true, true, false),
            KeyRoute::Suppress
        );
        assert_eq!(
            routing.route(0x43, true, true, false, true, false),
            KeyRoute::Replay(vec![VK_LCONTROL, VK_LSHIFT, 0x43])
        );
        assert_eq!(
            routing.route(0x43, false, true, false, true, false),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(VK_LCONTROL, false, false, true, true, false),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(VK_LSHIFT, false, false, true, true, false),
            KeyRoute::Pass
        );
        assert!(routing.forwarded.is_empty());
    }

    #[test]
    fn capture_suppresses_new_modifiers_but_releases_previously_forwarded_ones() {
        let mut routing = ModifierRouting::default();
        assert_eq!(
            routing.route(VK_RCONTROL, true, false, true, false, false),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(VK_LSHIFT, true, false, false, false, true),
            KeyRoute::Suppress
        );
        assert_eq!(
            routing.route(VK_RCONTROL, false, false, true, false, true),
            KeyRoute::Pass
        );
        assert_eq!(
            routing.route(VK_LSHIFT, false, false, false, false, true),
            KeyRoute::Suppress
        );
    }

    #[test]
    fn own_typing_is_ignored_but_remapped_presses_and_releases_are_accepted() {
        let event = KBDLLHOOKSTRUCT {
            vkCode: VK_V as u32,
            scanCode: 0,
            flags: LLKHF_INJECTED,
            time: 0,
            dwExtraInfo: INPUT_MARKER,
        };
        assert!(!accepts_key(&event));
        let own_release = KBDLLHOOKSTRUCT {
            flags: LLKHF_INJECTED | 0x80,
            ..event
        };
        assert!(!accepts_key(&own_release));
        let remapped = KBDLLHOOKSTRUCT {
            dwExtraInfo: 0,
            ..event
        };
        assert!(accepts_key(&remapped));
        let remapped_release = KBDLLHOOKSTRUCT {
            flags: LLKHF_INJECTED | 0x80,
            ..remapped
        };
        assert!(accepts_key(&remapped_release));
        let paste_key = key(VK_V, 0, KEYEVENTF_KEYUP);
        assert_eq!(unsafe { paste_key.Anonymous.ki.dwExtraInfo }, INPUT_MARKER);
    }

    #[test]
    fn altgr_synthetic_control_is_not_a_capture_component() {
        let fake_control = KBDLLHOOKSTRUCT {
            vkCode: VK_LCONTROL as u32,
            scanCode: 0x21d,
            flags: 0,
            time: 0,
            dwExtraInfo: 0,
        };
        assert!(!accepts_key(&fake_control));
        let physical_control = KBDLLHOOKSTRUCT {
            scanCode: 0x1d,
            ..fake_control
        };
        assert!(accepts_key(&physical_control));
    }

    #[test]
    fn volume_scales_the_samples_and_nothing_else() {
        let mut wave = Vec::new();
        wave.extend(b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xAC\0\0\x88\x58\x01\0\x02\0\x10\0LIST\x03\0\0\0abc\0data\x04\0\0\0");
        wave.extend([1000i16, -2000].into_iter().flat_map(i16::to_le_bytes));
        let before = wave.clone();
        turn_down(&mut wave, 0.5);
        let samples = wave.len() - 4;
        assert_eq!(wave[..samples], before[..samples]);
        assert_eq!(
            wave[samples..],
            [500i16, -1000]
                .into_iter()
                .flat_map(i16::to_le_bytes)
                .collect::<Vec<u8>>()
        );
    }
}
