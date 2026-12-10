//! The settings window: a sidebar of pages, the page, and a bar for problems under it.

mod general;
mod history;
mod models;
mod replacements;
mod test_dictation;

use super::{Page, go};
use crate::app::App;
use rune::{Chrome, Cx, El, Icon, ScrollSpec, Tx, col, el, row, text};
use rune_kit::shell::{Sidebar, SidebarRow};
use rune_kit::{CheckboxColors, Divider, IconButton, IconButtonVariant, Kit, ScrollBar, Select, glyphs};

pub const SIZE: (f32, f32) = (780.0, 600.0);
pub const MIN_SIZE: (f32, f32) = (680.0, 440.0);
/// The sidebar runs to the top of the window with the window's buttons over it. Only the
/// bands marked `window_drag` move the window, so everything else stays clickable.
pub const CHROME: Chrome = Chrome { full_size_content: true, traffic_lights: Some((14.0, 14.0)), drag_regions: true };
/// Room the window's buttons take at the top.
const TITLEBAR: f32 = 40.0;

const PAGES: [(Page, &str, &Icon); 5] = [
    (Page::General, "General", &GEAR),
    (Page::TestDictation, "Test dictation", &glyphs::MIC),
    (Page::Models, "Models", &CHIP),
    (Page::Replacements, "Replacements", &REPLACE),
    (Page::History, "Transcript History", &glyphs::CLOCK),
];

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    let k = &kit(cx.system_dark());
    let mut layer = Vec::new();
    let page = match app.ui.page {
        Page::General => general::page(app, k, &mut layer),
        Page::TestDictation => test_dictation::page(app, k),
        Page::Models => models::page(app, k, &mut layer),
        Page::Replacements => replacements::page(app, k),
        Page::History => history::page(app, k, &mut layer),
    };
    let sidebar = PAGES.iter().fold(Sidebar::new().label("Settings"), |sidebar, &(page, title, icon)| {
        sidebar.child(SidebarRow::new(title).icon(icon).selected(app.ui.page == page).on_select(move |app: &mut App, _| go(app, page)).build(k).key(title))
    });
    let window = row()
        .fill(k.c.bg_deep)
        .child(col().w(190.0).h_full().child(el().w_full().h(TITLEBAR).window_drag()).child(sidebar.build(k)))
        .child(Divider::vertical().build(k))
        .child(col().grow(1.0).min_w(0.0).h_full().fill(k.c.bg_base).child(el().w_full().h(12.0).window_drag()).child(page).children(notices(app, k)));
    rune_kit::root(window, layer)
}

/// The neutral kit, with two controls made easier to read.
fn kit(dark: bool) -> Kit {
    let mut k = Kit::neutral(dark);
    if !dark {
        // The neutral off switch is white, which a light card nearly hides.
        k.c.layer_04 = k.c.layer_03;
    }
    // A checked box is gray on gray otherwise, hard to tell from an empty one.
    k.metrics.checkbox = Some(CheckboxColors { fill: k.c.bg_accent, border: k.c.bg_accent, mark: k.c.white });
    k
}

/// Problems to read, under the page: a failed save until the next one works, and what
/// dictation reported until it is dismissed.
fn notices(app: &App, k: &Kit) -> Option<El> {
    let (saving, notice) = (&app.core.save_error, &app.core.status.notice);
    if saving.is_none() && notice.is_none() {
        return None;
    }
    let words = |message: &String| text(message.clone()).font(k.ty.ui).color(k.c.text_base).wrap().selectable(true).grow(1.0).shrink();
    let dismiss = IconButton::new(&glyphs::CLOSE).variant(IconButtonVariant::Ghost).label("Dismiss").help("Dismiss").on_press(|app: &mut App| app.core.dismiss_notice()).build(k);
    let bar = col().key("notices").w_full().px(16.0).py(12.0).gap(8.0).fill(k.c.layer_02);
    let bar = bar.children(saving.as_ref().map(|message| row().w_full().child(words(message))));
    let bar = bar.children(notice.as_ref().map(|message| row().w_full().gap(12.0).child(words(message)).child(dismiss)));
    Some(col().w_full().child(Divider::horizontal().build(k)).child(bar))
}

/// A page of sections that scrolls.
fn form(k: &Kit, sections: impl IntoIterator<Item = El>) -> El {
    let column = col().w_full().max_w(600.0).px(20.0).pt(8.0).pb(20.0).gap(18.0).children(sections);
    col().key("page").w_full().grow(1.0).min_h(0.0).items_center().scroll(ScrollSpec { stick_bottom: false }).child(column).scroll_bar(k)
}

/// A group of rows on a card, with a title above it and a caption below. Empty text leaves either out.
fn section(k: &Kit, title: &str, rows: impl IntoIterator<Item = El>, footer: &str) -> El {
    let mut card = col().w_full().radius(k.radius.lg).fill(k.c.bg_deep).border(1.0, k.c.border_muted);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(Divider::horizontal().build(k));
        }
        card = card.child(row);
    }
    let heading = (!title.is_empty()).then(|| text(title).font(k.ty.ui_medium).color(k.c.text_base).px(4.0));
    let caption = (!footer.is_empty()).then(|| caption(k, footer).px(4.0));
    col().w_full().gap(8.0).children(heading).child(card).children(caption)
}

/// A row with its name on the left and its control on the right.
fn line(k: &Kit, label: &str, control: El) -> El {
    let label = text(label).font(k.ty.ui).color(k.c.text_base).wrap().grow(1.0).shrink();
    row().w_full().min_h(36.0).px(12.0).py(6.0).gap(16.0).center_y().child(label).child(control)
}

/// A row holding one thing at its left: a button, a sentence.
fn cell(content: El) -> El {
    row().w_full().min_h(36.0).px(12.0).py(6.0).center_y().child(content)
}

/// A row saying what went wrong.
fn problem(k: &Kit, words: &str) -> El {
    cell(text(words).font(k.ty.ui).color(k.c.danger.fg).wrap().selectable(true).w_full())
}

/// Small secondary text that wraps.
fn caption(k: &Kit, words: &str) -> El {
    text(words).font(k.ty.caption()).color(k.c.text_muted).wrap().w_full()
}

/// A select whose list is the one open thing in the window. `choose` hears the option picked.
fn select(app: &App, key: &'static str, label: &str, options: &[&str], choose: impl Fn(&mut App, &str) + Clone + 'static) -> Select {
    Select::new(key, options)
        .label(label)
        .open(app.ui.open == Some(key))
        .on_toggle(move |app: &mut App| app.ui.toggle(key))
        .on_close(|app: &mut App| app.ui.open = None)
        .on_choose(move |app: &mut App, option: &str, _: &mut Tx| {
            app.ui.open = None;
            choose(app, option);
        })
}

const fn glyph(name: &'static str, body: &'static str) -> Icon {
    Icon { name, view: 16.0, body }
}

static GEAR: Icon = glyph(
    "blah-gear",
    r#"<g stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"><circle cx="8" cy="8" r="2"/><circle cx="8" cy="8" r="4.6"/><path d="M8 1.6V3.4M8 12.6V14.4M1.6 8H3.4M12.6 8H14.4M3.5 3.5L4.75 4.75M11.25 11.25L12.5 12.5M3.5 12.5L4.75 11.25M11.25 4.75L12.5 3.5"/></g>"#,
);
static CHIP: Icon = glyph(
    "blah-chip",
    r#"<g stroke="currentColor" stroke-width="1.2" stroke-linecap="round" fill="none"><rect x="4" y="4" width="8" height="8" rx="1.5"/><path d="M6.25 1.75V4M9.75 1.75V4M6.25 12V14.25M9.75 12V14.25M1.75 6.25H4M1.75 9.75H4M12 6.25H14.25M12 9.75H14.25"/></g>"#,
);
static REPLACE: Icon = glyph(
    "blah-replace",
    r#"<path d="M2.5 4H13.5M2.5 8H8.5M2.5 12H6.5M9.5 11.5L11.25 13.25L14 9.75" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
);
static PLAY: Icon = glyph("blah-play", r#"<path d="M5 3.25V12.75L12.75 8Z" fill="currentColor"/>"#);
static RESET: Icon = glyph(
    "blah-reset",
    r#"<path d="M3.6 9.6A4.6 4.6 0 1 0 4.6 4.9L3 6.5M3 3.4V6.5H6.1" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
);
static REFRESH: Icon = glyph(
    "blah-refresh",
    r#"<path d="M12.4 9.6A4.6 4.6 0 1 1 11.4 4.9L13 6.5M13 3.4V6.5H9.9" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
);
static TRASH: Icon = glyph(
    "blah-trash",
    r#"<path d="M3 4.5H13M6.5 4.5V3H9.5V4.5M4.25 4.5L4.9 13H11.1L11.75 4.5M6.75 7V10.75M9.25 7V10.75" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
);
static MORE: Icon = glyph(
    "blah-more",
    r#"<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.2" fill="none"/><circle cx="5.25" cy="8" r="0.9" fill="currentColor"/><circle cx="8" cy="8" r="0.9" fill="currentColor"/><circle cx="10.75" cy="8" r="0.9" fill="currentColor"/>"#,
);
static CHECK_CIRCLE: Icon = glyph(
    "blah-check-circle",
    r#"<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M5.25 8.25L7.25 10.25L10.75 6" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
);
