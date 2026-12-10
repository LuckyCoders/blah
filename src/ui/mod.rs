//! Everything drawn: the settings window and the recording indicator.

pub mod indicator;
mod scenes;
pub mod settings;

pub use scenes::SCENES;

use crate::app::App;
use crate::prefs::Prefs;
use rune::{TextEdit, Tx};

/// View state that is not a setting: the page shown, text being edited, open menus.
#[derive(Default)]
pub struct State {
    manual_keys: Option<Vec<u16>>,
    binding_slot: usize,
    key_search: TextEdit,
    dictation_test: TextEdit,
    dictation_test_focused: bool,
    page: Page,
    /// The select or menu that is open, by its key.
    open: Option<&'static str>,
    /// The language the Models page lists models for. None lists every model.
    browse: Option<&'static str>,
    /// The text being edited in each replacement: what to find, then what to write.
    rules: Vec<[TextEdit; 2]>,
    search: TextEdit,
    /// When the transcript shown in Transcript History was made. None shows the newest.
    selected: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Page {
    #[default]
    General,
    TestDictation,
    Models,
    Replacements,
    History,
}

impl State {
    /// Opens the select or menu keyed `key`, or closes it when it is the open one.
    fn toggle(&mut self, key: &'static str) {
        self.open = (self.open != Some(key)).then_some(key);
    }

    /// Fills the replacement fields from the settings. The fields hold their own text while
    /// edited, so this runs when the page opens and when a rule is added or deleted.
    fn sync_rules(&mut self, prefs: &Prefs) {
        self.rules = prefs.replacements.iter().map(|rule| [TextEdit::new(rule.find.clone()), TextEdit::new(rule.replacement.clone())]).collect();
    }
}

/// Shows `page`, with what changed outside the window since it was last read.
fn go(app: &mut App, page: Page) {
    if app.ui.page != page {
        app.ui.dictation_test_focused = false;
        crate::app::DICTATION_TEST_FOCUSED.store(false, std::sync::atomic::Ordering::Release);
    }
    app.ui.manual_keys = None;
    (app.ui.page, app.ui.open) = (page, None);
    app.ui.sync_rules(&app.core.prefs);
    // The dictation key is recorded on the General page only.
    app.core.cancel_key_capture();
    app.core.refresh();
}

/// For `App::on_focus`. Coming back to the window shows what changed while it was away.
/// Leaving it stops recording a dictation key, so a key pressed in another app is not taken.
pub fn on_focus(app: &mut App, focused: bool, _: &mut Tx) {
    crate::app::DICTATION_TEST_FOCUSED.store(
        focused && app.ui.page == Page::TestDictation && app.ui.dictation_test_focused,
        std::sync::atomic::Ordering::Release,
    );
    if focused {
        app.core.refresh();
    } else {
        app.core.cancel_key_capture();
    }
}
