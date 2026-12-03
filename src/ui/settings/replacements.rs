//! The Replacements page: words to correct in every transcript.

use super::{TRASH, cell, form, line, section};
use crate::app::App;
use crate::replacements::Replacement;
use rune::{El, row, text};
use rune_kit::{Button, Checkbox, IconButton, Kit, TextInput, glyphs};

pub(super) fn page(app: &App, k: &Kit) -> El {
    let intro = cell(text("Replacements run on every transcript before it is pasted.").font(k.ty.ui).color(k.c.text_muted).wrap().w_full());
    let rules = app.core.prefs.replacements.iter().zip(&app.ui.rules).enumerate().map(|(index, (rule, edits))| {
        // What is typed goes to the settings at once, so it applies to the next dictation.
        let field = |part: usize, label: &str, example: &str| {
            let input = TextInput::new(&edits[part]).label(label).placeholder(example).width(Some(320.0));
            let input = input.on_edit(move |app: &mut App| &mut app.ui.rules[index][part]).on_change(move |app: &mut App, _| {
                let typed = app.ui.rules[index][part].text.clone();
                app.core.change(|prefs| *(if part == 0 { &mut prefs.replacements[index].find } else { &mut prefs.replacements[index].replacement }) = typed);
            });
            line(k, label, input.build(k).key(format!("rule-{index}-{part}")))
        };
        let option = |label: &str, on: bool, flip: fn(&mut Replacement)| {
            Checkbox::new(on).label(label).on_toggle(move |app: &mut App| app.core.change(|prefs| flip(&mut prefs.replacements[index]))).build(k)
        };
        let delete = IconButton::new(&TRASH).label("Delete replacement").help("Delete replacement").on_press(move |app: &mut App| {
            app.core.change(|prefs| drop(prefs.replacements.remove(index)));
            app.ui.sync_rules(&app.core.prefs);
        });
        let options = row().w_full().px(14.0).pb(12.0).gap(20.0).center_y();
        let options = options.child(option("Match case", rule.match_case, |rule| rule.match_case = !rule.match_case));
        let options = options.child(option("Whole words", rule.whole_words, |rule| rule.whole_words = !rule.whole_words));
        rune::col().key(format!("rule-{index}")).w_full().child(field(0, "Find", "salute")).child(field(1, "Replace with", "salut")).child(options.child(rune::el().grow(1.0)).child(delete.build(k)))
    });
    let add = Button::new("Add replacement").icon(&glyphs::PLUS).on_press(|app: &mut App| {
        app.core.change(|prefs| prefs.replacements.push(Replacement::default()));
        app.ui.sync_rules(&app.core.prefs);
    });
    let footer = "Rules apply from top to bottom. Replacement text is used exactly as typed. Turn off Whole words to match inside words. Empty Find fields are ignored. Changes save automatically and apply to the next dictation.";
    form(k, [section(k, "", [intro].into_iter().chain(rules).chain([cell(add.build(k).key("add-replacement"))]), footer)])
}
