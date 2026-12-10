//! Pasting a transcript into the app in front. The text travels on the clipboard, and what the
//! person had there is put back afterwards.

use crate::platform::{self, Snapshot};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct Cancelled;

#[derive(Default)]
pub struct Clipboard {
    /// The clipboard as it was when the key went down, with its revision.
    prepared: Option<(isize, Snapshot)>,
    /// The person's clipboard while a transcript sits on it, the revision the transcript
    /// has, and when to put it back.
    pending: Option<(Snapshot, isize, Instant)>,
}

impl Clipboard {
    /// Reading everything on the clipboard can make other apps render large data, so this runs
    /// when the key goes down instead of between release and paste.
    pub fn prepare(&mut self) {
        let revision = platform::clipboard_revision();
        if self.pending.is_none() && self.prepared.as_ref().is_none_or(|(prepared, _)| *prepared != revision) {
            self.prepared = platform::snapshot().map(|items| (revision, items));
        }
    }

    /// Pastes `text` into `target` if it is still the app in front. Otherwise the text stays
    /// on the clipboard and this returns false.
    pub fn paste(&mut self, text: &str, target: Option<i32>, cancelled: &AtomicBool) -> Result<bool, Cancelled> {
        let check = || if cancelled.load(Ordering::Relaxed) { Err(Cancelled) } else { Ok(()) };
        // Hands-free recording ends on key down. Wait for the key to come up before pasting.
        for _ in 0..100 {
            check()?;
            if !platform::modifiers_held() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        check()?;
        let in_front = |target: i32| {
            platform::frontmost_app() == Some(target)
                && !platform::modifiers_held()
                && crate::app::can_dictate_to(target)
        };
        let Some(target) = target.filter(|&target| platform::can_paste() && in_front(target))
        else {
            platform::copy(text);
            return Ok(false);
        };
        let revision = platform::clipboard_revision();
        // A paste that lands while the last transcript is still on the clipboard must put back
        // what the person had, not that transcript.
        let previous = match (self.pending.take(), self.prepared.take()) {
            (Some((items, pending, _)), _) if pending == revision => Some(items),
            (_, Some((prepared, items))) if prepared == revision => Some(items),
            _ => platform::snapshot(),
        };
        check()?;
        // Without the transcript on the clipboard, a paste would insert whatever is there.
        if !platform::copy(text) {
            return Ok(false);
        }
        let revision = platform::clipboard_revision();
        if !in_front(target) {
            return Ok(false);
        }
        check()?;
        if !platform::send_paste(target) {
            return Ok(false);
        }
        // The app needs a moment to read the transcript before the clipboard changes back. A
        // clipboard that could not be read is not put back, so the transcript stays on it.
        if let Some(previous) = previous {
            self.pending = Some((previous, revision, Instant::now() + Duration::from_millis(500)));
        }
        Ok(true)
    }

    /// When the person's clipboard should be put back.
    pub fn restore_at(&self) -> Option<Instant> {
        self.pending.as_ref().map(|(_, _, due)| *due)
    }

    /// Puts the person's clipboard back, unless they copied something else in the meantime.
    pub fn restore(&mut self) {
        if let Some((items, revision, _)) = self.pending.take() {
            platform::put_back(items, revision);
        }
    }
}
