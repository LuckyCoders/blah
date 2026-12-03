//! The Transcript History page: past dictations, newest first.

use super::{MORE, REFRESH, caption};
use crate::app::App;
use crate::history::{Entry, LIMIT};
use crate::models;
use rune::{Align, El, GrowthSpec, ScrollSpec, col, el, row, text};
use rune_kit::{Button, Divider, IconButton, Kit, Menu, MenuItem, ScrollBar, TextInput, glyphs};
use std::rc::Rc;

const FILE_MENU: &str = "history-file";

pub(super) fn page(app: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let core = &app.core;
    let search = TextInput::new(&app.ui.search).label("Search transcripts").placeholder("Search transcripts").leading_icon(&glyphs::SEARCH).width(None);
    let refresh = IconButton::new(&REFRESH).label("Refresh history").help("Refresh history").on_press(|app: &mut App| app.core.reload_history());
    let file = IconButton::new(&MORE).label("History file").help("History file").expanded(app.ui.open == Some(FILE_MENU));
    let file = file.on_press(|app: &mut App| app.ui.toggle(FILE_MENU));
    let open = |reveal: bool| {
        move |app: &mut App, tx: &mut rune::Tx| {
            app.ui.open = None;
            app.core.open_history(reveal, tx);
        }
    };
    let menu = Menu::new(FILE_MENU).label("History file").trigger(file.build(k)).open(app.ui.open == Some(FILE_MENU)).on_close(|app: &mut App| app.ui.open = None);
    let menu = menu.item(MenuItem::new("Open history file").on_select_tx(open(false))).item(MenuItem::new(format!("Show in {}", crate::platform::FILES)).on_select_tx(open(true)));
    let search = el().grow(1.0).min_w(0.0).child(search.on_edit(|app: &mut App| &mut app.ui.search).build(k));
    let bar = row().w_full().padding(16.0).gap(8.0).center_y().child(search).child(refresh.build(k)).child(menu.build(k, layer));

    let query = app.ui.search.text.trim().to_lowercase();
    let matches = |entry: &Entry| query.is_empty() || entry.text.to_lowercase().contains(&query) || entry.raw_text.to_lowercase().contains(&query);
    // Rows are positions in the history, which is oldest first.
    let rows: Rc<[usize]> = (0..core.history.len()).rev().filter(|&index| matches(&core.history[index])).collect();
    let body = if let Some(error) = &core.history_error {
        let open = Button::new("Open history file").on_press_tx(open(false));
        let retry = Button::new("Retry").on_press(|app: &mut App| app.core.reload_history());
        empty(k, "Could not read history", error, [open.build(k), retry.build(k)])
    } else if rows.is_empty() && query.is_empty() {
        empty(k, "No transcripts yet", "Your completed dictations will appear here.", [])
    } else if rows.is_empty() {
        empty(k, "No matching transcripts", "Try a different search.", [])
    } else {
        // The transcript picked, or the newest when it is gone or none was picked.
        let picked = app.ui.selected.as_ref().and_then(|when| rows.iter().copied().find(|&index| core.history[index].created_at == *when));
        let shown = picked.unwrap_or(rows[0]);
        let (kit, keys, built) = (k.clone(), rows.clone(), rows.clone());
        let list = col().key("transcripts").w_full().px(8.0).growth(GrowthSpec::default()).virtual_rows_version(&rows[..]);
        let list = list.virtual_rows(rows.len(), 84.0, move |_: &App, row| keys[row].to_string().into(), move |app: &App, row| entry_row(app, &kit, built[row], built[row] == shown));
        let list = col().w(270.0).h_full().min_h(0.0).py(8.0).scroll(ScrollSpec { stick_bottom: false }).child(list).scroll_bar(k);
        row().w_full().grow(1.0).min_h(0.0).child(list).child(Divider::vertical().build(k)).child(detail(k, &core.history[shown]))
    };

    let count = text(format!("{} of {},{:03} transcripts", core.history.len(), LIMIT / 1000, LIMIT % 1000)).font(k.ty.caption()).color(k.c.text_muted);
    let full = (core.history.len() >= LIMIT).then(|| text("Limit reached. New transcripts replace the oldest.").font(k.ty.caption()).color(k.c.text_muted));
    let footer = row().w_full().px(16.0).py(10.0).child(count).child(el().grow(1.0)).children(full);
    col().w_full().grow(1.0).min_h(0.0).fill(k.c.bg_deep).child(bar).child(Divider::horizontal().build(k)).child(body).child(Divider::horizontal().build(k)).child(footer)
}

/// What the page says when there is no list to show.
fn empty(k: &Kit, title: &str, words: &str, actions: impl IntoIterator<Item = El>) -> El {
    let words = text(words).font(k.ty.ui).color(k.c.text_muted).wrap().align(Align::Center).selectable(true).max_w(440.0);
    let title = text(title).font(k.ty.body_medium).color(k.c.text_base);
    col().w_full().grow(1.0).min_h(0.0).padding(24.0).gap(8.0).center().child(title).child(words).child(row().pt(8.0).gap(8.0).children(actions))
}

fn entry_row(app: &App, k: &Kit, index: usize, selected: bool) -> El {
    let entry = &app.core.history[index];
    let when = entry.created_at.clone();
    let row = col().w_full().px(10.0).py(8.0).gap(4.0).radius(k.radius.md).role("button").label(format!("{}, {}", entry.when(), entry.text));
    let row = row.child(text(entry.when()).font(k.ty.caption()).color(k.c.text_muted).a11y_hidden());
    let row = row.child(text(entry.text.clone()).font(k.ty.ui).color(k.c.text_base).wrap().max_lines(3).w_full().a11y_hidden());
    let row = k.interactive(row.focusable(true).press_on_return().on_press(move |app: &mut App| app.ui.selected = Some(when.clone())));
    if selected { row.fill(k.c.pressed).current(rune::Current::True) } else { row }
}

fn detail(k: &Kit, entry: &Entry) -> El {
    let heading = |words: &str| text(words).font(k.ty.body_medium).color(k.c.text_base);
    let body = |words: &String| text(words.clone()).font(k.ty.body).color(k.c.text_base).wrap().selectable(true).w_full();
    let copy = |label: &str, words: &String| {
        let words = words.clone();
        Button::new(label).on_press_tx(move |_: &mut App, tx| tx.copy(words.clone())).build(k)
    };
    let fact = |title: &str, value: String| {
        col().gap(3.0).child(text(title).font(k.ty.caption()).color(k.c.text_muted)).child(text(value).font(k.ty.ui).color(k.c.text_base).selectable(true))
    };
    let original = (entry.raw_text != entry.text).then(|| {
        col().w_full().gap(10.0).items_start().child(heading("Original transcription")).child(body(&entry.raw_text)).child(copy("Copy original", &entry.raw_text))
    });
    let model = entry.speech_model.as_ref().map(|id| models::pack(id).map_or(id.clone(), |pack| pack.name.to_owned()));
    let older = entry.speech_model.is_none().then(|| caption(k, "Model and recording details were not stored for this older entry."));
    let facts = col().w_full().gap(10.0).child(heading("Details")).child(fact("Created", entry.when()));
    let facts = facts.child(fact("Words", entry.text.split_whitespace().count().to_string())).child(fact("Characters", entry.text.chars().count().to_string()));
    let facts = facts.children(entry.duration.map(|seconds| fact("Recording", format!("{seconds:.1} seconds"))));
    let facts = facts.children(model.map(|name| fact("Transcription model", name))).children(older);
    let title = row().w_full().center_y().child(heading("Transcript").grow(1.0)).child(copy("Copy", &entry.text));
    let column = col().w_full().padding(20.0).gap(20.0).child(title).child(body(&entry.text)).children(original).child(Divider::horizontal().build(k)).child(facts);
    // Keyed by the transcript, so each one opens at its top.
    col().key(format!("transcript-{}", entry.created_at)).grow(1.0).min_w(0.0).h_full().min_h(0.0).scroll(ScrollSpec { stick_bottom: false }).child(column).scroll_bar(k)
}
