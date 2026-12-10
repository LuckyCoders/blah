//! A scratch editor for trying the configured dictation bindings.

use super::{cell, form, section};
use crate::app::{App, DICTATION_TEST_FOCUSED};
use rune::{El, row, text};
use rune_kit::{Kit, TextArea};
use std::sync::atomic::Ordering;

pub(super) fn page(app: &App, k: &Kit) -> El {
    let input = TextArea::new(&app.ui.dictation_test)
        .label("Test dictation")
        .placeholder("Click here and try your dictation key…")
        .width(None)
        .rows(8)
        .on_edit(|app: &mut App| &mut app.ui.dictation_test)
        .on_focus_change(|app: &mut App, focused, _| {
            app.ui.dictation_test_focused = focused;
            DICTATION_TEST_FOCUSED.store(focused, Ordering::Release);
        });
    let bindings = app
        .core
        .prefs
        .bindings()
        .enumerate()
        .filter(|(_, binding)| binding.assigned)
        .map(|(index, binding)| {
            cell(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(
                        text(format!("Binding {}", index + 1))
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                    )
                    .child(
                        text(binding.label.clone())
                            .font(k.ty.ui)
                            .color(k.c.text_base)
                            .grow(1.0)
                            .wrap(),
                    )
                    .child(
                        text(if binding.toggle { "Toggle" } else { "Hold" })
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                    ),
            )
        });
    form(
        k,
        [section(
            k,
            "Test dictation",
            std::iter::once(cell(
                text(app.core.status.text.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            ))
            .chain(std::iter::once(cell(
                input.build(k).key("dictation-test-input"),
            )))
            .chain(bindings),
            "Click the field, then dictate. Live input works here too.",
        )],
    )
}
