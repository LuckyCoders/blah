//! The Windows pieces Rune does not cover: the system-wide keyboard hook, pasting into another
//! app, system sounds, and the display under the pointer.

use crate::app::Permission;
use crate::dictation::Permissions;
use crate::keys::{self, Stroke};
use crate::prefs::Sound;
use crate::ui::indicator::Screen;
use rune::{DisplayTarget, NativeDisplayId};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GlobalFree, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{DeleteEnhMetaFile, GetEnhMetaFileBits, GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, SetEnhMetaFileBits};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_V,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, PM_NOREMOVE, PeekMessageW,
    PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
    WM_XBUTTONDOWN,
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
pub const CANNOT_LISTEN: &str = "Windows did not let Blah listen for keys. Quit Blah and open it again.";
/// Windows shows the notification area icon as drawn, on a taskbar that may be dark or light.
/// This is the indicator's violet, which reads on both.
pub const TRAY_COLOR: [u8; 3] = [131, 140, 247];

const MODIFIERS: [u16; 8] = [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN];
const UNICODE_TEXT: u32 = 13;
/// The clipboard format of a vector image, which is a handle that can be read as bytes.
const METAFILE: u32 = 14;

/// Windows asks no permission for a keyboard hook, for sending keys, or for a desktop app's
/// microphone. A microphone switched off in Privacy settings fails when recording starts.
pub fn permissions() -> Permissions {
    Permissions { microphone: true, input_monitoring: true, accessibility: true }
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

fn is_down(key: u16) -> bool {
    // SAFETY: reads the state of one key.
    unsafe { GetAsyncKeyState(key.into()) < 0 }
}

// The keyboard hook

/// The thread that owns the hook, or 0. Windows calls a keyboard hook on the thread that set
/// it, which must keep reading messages, so the hook gets a thread of its own.
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Starts the keyboard hook. False when Windows refuses.
pub fn listen() -> bool {
    if HOOK_THREAD.load(Ordering::Relaxed) != 0 {
        return true;
    }
    let (ready, installed) = channel();
    std::thread::spawn(move || {
        // SAFETY: the hooks are plain functions, removed here before their thread ends.
        unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), GetModuleHandleW(null()), 0);
            if hook.is_null() {
                let _ = ready.send(false);
                return;
            }
            // Clicks are only counted, so dictation works without this hook too.
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), GetModuleHandleW(null()), 0);
            let mut message: MSG = zeroed();
            // Makes the thread's message queue, so `unlisten` can post to it from now on.
            PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE);
            HOOK_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
            let _ = ready.send(true);
            // Ends on the WM_QUIT that `unlisten` posts.
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {}
            UnhookWindowsHookEx(hook);
            if !mouse.is_null() {
                UnhookWindowsHookEx(mouse);
            }
        }
    });
    installed.recv().unwrap_or(false)
}

pub fn unlisten() {
    let thread = HOOK_THREAD.swap(0, Ordering::Relaxed);
    if thread != 0 {
        // SAFETY: posts a message with no pointers to the hook's thread.
        unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
    }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for this code Windows passes a valid event for the duration of the call.
        let event = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        // Keys that Blah sends itself, the Ctrl-V of a paste, are not the person's.
        if event.flags & LLKHF_INJECTED == 0 {
            let key = event.vkCode as u16;
            let down = matches!(wparam as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            // Inside the hook Windows still reports every key as it was before this event, so
            // a key that goes down while already down is a repeat.
            let stroke = Stroke { code: key, down, repeat: down && is_down(key), modified: MODIFIERS.iter().any(|&other| other != key && is_down(other)), at: STARTED.elapsed().as_secs_f64() };
            let passes = keys::stroke(stroke, || label(event));
            // Modifier keys are only observed, so Ctrl and Shift keep working in shortcuts.
            // With live input the dictation key is kept from Windows even then: text typed
            // while Ctrl counts as held would be shortcuts, and Backspace would erase words.
            if !passes && (!MODIFIERS.contains(&key) || keys::TYPES_WHILE_HELD.load(Ordering::Relaxed)) {
                return 1;
            }
        }
    }
    // SAFETY: passes on exactly what Windows gave this hook.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && matches!(wparam as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
        keys::clicked();
    }
    // SAFETY: passes on exactly what Windows gave this hook.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Why a key cannot be the dictation key, if it cannot.
pub fn refused(code: u16) -> Option<&'static str> {
    match code {
        VK_CAPITAL => Some("Caps Lock can't be used for hold-to-dictate."),
        // Modifier keys still reach Windows, which acts on these two when they come up alone.
        VK_LWIN | VK_RWIN => Some("The Windows key opens the Start menu, so it can't be used."),
        VK_LMENU | VK_RMENU => Some("Alt opens the menu of the app in front, so it can't be used."),
        _ => None,
    }
}

/// The key's name in the person's keyboard layout, such as "Right Ctrl" or "F9".
fn label(event: &KBDLLHOOKSTRUCT) -> String {
    let mut name = [0u16; 64];
    let extended = u32::from(event.flags & LLKHF_EXTENDED != 0);
    // SAFETY: the buffer's length is passed, and Windows writes at most that many units.
    let length = unsafe { GetKeyNameTextW(((event.scanCode << 16) | (extended << 24)) as i32, name.as_mut_ptr(), name.len() as i32) };
    match length {
        1.. => String::from_utf16_lossy(&name[..length as usize]),
        _ => format!("Key {}", event.vkCode),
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
                    items.push((format, std::slice::from_raw_parts(data.cast::<u8>(), GlobalSize(handle)).to_vec()));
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
    let text: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    with_clipboard(|| write(&[(UNICODE_TEXT, text)])).unwrap_or(false)
}

/// Replaces what is on the open clipboard with `items`. False when any of it was not taken.
fn write(items: &[(u32, Vec<u8>)]) -> bool {
    // SAFETY: the clipboard is open.
    let emptied = unsafe { EmptyClipboard() } != 0;
    items.iter().fold(emptied, |taken, (format, data)| set(*format, data) && taken)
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
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(is_down)
}

/// Windows lets any app send keys.
pub fn can_paste() -> bool {
    true
}

/// Sends Ctrl-V to the window in front. False when Windows refuses, as it does for a window
/// that runs as administrator while Blah does not.
pub fn send_paste(_: i32) -> bool {
    send(&[key(VK_CONTROL, 0, 0), key(VK_V, 0, 0), key(VK_V, 0, KEYEVENTF_KEYUP), key(VK_CONTROL, 0, KEYEVENTF_KEYUP)])
}

/// Types into the window in front: `erase` presses of Backspace, then `text`. False when
/// Windows refuses, as it does for a window that runs as administrator while Blah does not.
pub fn type_text(_: i32, erase: usize, text: &str) -> bool {
    let erasing = (0..erase).flat_map(|_| [key(VK_BACK, 0, 0), key(VK_BACK, 0, KEYEVENTF_KEYUP)]);
    // Text goes as its UTF-16 units, which need no key of the person's keyboard layout.
    let typing = text.encode_utf16().flat_map(|unit| [key(0, unit, KEYEVENTF_UNICODE), key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
    send(&erasing.chain(typing).collect::<Vec<INPUT>>())
}

/// One key going down or up: a key by its code, or a unit of text.
fn key(code: u16, unit: u16, flags: u32) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: code, wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// Sends keys to the window in front. False when Windows did not take them all.
fn send(keys: &[INPUT]) -> bool {
    // SAFETY: the count and size passed describe `keys`.
    unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) == keys.len() as u32 }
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
        let Ok(file) = std::fs::read(std::path::Path::new(&windows).join("Media").join(format!("{}.wav", sound.name()))) else { return };
        self.current = file;
        turn_down(&mut self.current, volume.clamp(0.0, 1.0));
        // SAFETY: the memory is a sound file, kept until the next sound stops this one.
        unsafe { PlaySoundW(self.current.as_ptr().cast(), null_mut(), SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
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
    let number = |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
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
                    let scaled = (f32::from(i16::from_le_bytes([sample[0], sample[1]])) * volume) as i16;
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
pub fn screen_under_pointer() -> Option<Screen> {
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
            display: Some(DisplayTarget::Native(NativeDisplayId::Windows(monitor as isize))),
            frame: [0.0, 0.0, points(all.right - all.left), points(all.bottom - all.top)],
            visible: [points(work.left - all.left), points(work.top - all.top), points(work.right - work.left), points(work.bottom - work.top)],
            // No display has a notch. The shape hangs from the top edge, below a taskbar there.
            notch: (180.0, points(work.top - all.top)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scales_the_samples_and_nothing_else() {
        let mut wave = Vec::new();
        wave.extend(b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x44\xAC\0\0\x88\x58\x01\0\x02\0\x10\0LIST\x03\0\0\0abc\0data\x04\0\0\0");
        wave.extend([1000i16, -2000].into_iter().flat_map(i16::to_le_bytes));
        let before = wave.clone();
        turn_down(&mut wave, 0.5);
        let samples = wave.len() - 4;
        assert_eq!(wave[..samples], before[..samples]);
        assert_eq!(wave[samples..], [500i16, -1000].into_iter().flat_map(i16::to_le_bytes).collect::<Vec<u8>>());
    }
}
