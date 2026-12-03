//! The Models page: the packs to download and use, and where they are kept.

use super::{CHECK_CIRCLE, cell, form, line, problem, section, select};
use crate::app::App;
use crate::models::{self, Pack};
use rune::{El, col, icon, row, text};
use rune_kit::{Button, Kit, Progress};

const ALL: &str = "All languages";

pub(super) fn page(app: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let core = &app.core;
    let languages = models::browse_languages();
    let names: Vec<&str> = [ALL].into_iter().chain(languages.iter().map(|(_, name)| *name)).collect();
    let current = languages.iter().find(|(code, _)| app.ui.browse == Some(*code)).map_or(ALL, |(_, name)| *name);
    let filter = select(app, "browse", "Language", &names, |app, name| {
        app.ui.browse = models::browse_languages().into_iter().find(|(_, known)| *known == name).map(|(code, _)| code);
    });
    let intro = "Each model is a small pack for a few related languages, about 35 MB. Download one, then choose Use.";
    let packs = models::CATALOG.iter().filter(|pack| app.ui.browse.is_none_or(|code| pack.speaks(code))).map(|pack| pack_row(app, k, pack));
    let failed = core.download_error.as_ref().map(|error| section(k, "", [problem(k, error)], ""));
    let folder = text(models::directory().display().to_string()).font(k.ty.ui).color(k.c.text_base).wrap().selectable(true).w_full();
    let reveal = Button::new(format!("Show in {}", crate::platform::FILES)).on_press_tx(|app: &mut App, tx| app.core.show_models_folder(tx));
    let sections = [section(k, "", [line(k, "Language", filter.current(Some(current)).build(k, layer))], intro), section(k, "", packs, "")];
    form(k, sections.into_iter().chain(failed).chain([section(k, "Storage", [cell(folder), cell(reveal.build(k))], "")]))
}

fn pack_row(app: &App, k: &Kit, pack: &'static Pack) -> El {
    let core = &app.core;
    let about = col()
        .gap(3.0)
        .grow(1.0)
        .shrink()
        .child(text(pack.name).font(k.ty.ui_medium).color(k.c.text_base))
        // Most packs are named after their languages, so the list is shown only when it adds some.
        .children((pack.language_names() != pack.name).then(|| text(pack.language_names()).font(k.ty.ui).color(k.c.text_muted).wrap().w_full()))
        .child(
            row()
                .gap(8.0)
                .child(text(format!("{:.1} MB", pack.bytes as f64 / 1e6)).font(k.ty.caption()).color(k.c.text_muted))
                .child(text("Model details").font(k.ty.caption()).color(k.c.text_accent).href(models::DETAILS).label(format!("Model details for {}", pack.name))),
        );
    let action = match &core.download {
        Some(download) if download.id == pack.id => {
            let bar = Progress::new(Some(download.progress)).build(k).label(format!("Downloading {}", pack.name)).grow(1.0).shrink();
            let percent = text(format!("{:.0}%", download.progress * 100.0)).font(k.ty.caption()).color(k.c.text_muted);
            let cancel = Button::new("Cancel").on_press(|app: &mut App| app.core.cancel_download());
            let cancel = cancel.build(k).label(format!("Cancel downloading {}", pack.name));
            col().w(180.0).gap(8.0).items_end().child(row().w_full().gap(8.0).center_y().child(bar).child(percent)).child(cancel)
        }
        _ if core.installed.contains(&pack.id) => {
            let selected = core.prefs.model == pack.id;
            let state = row().gap(4.0).center_y().child(icon(&CHECK_CIRCLE, 14.0).color(k.c.text_muted));
            let state = state.child(text(if selected { "Selected" } else { "Downloaded" }).font(k.ty.caption()).color(k.c.text_muted));
            let filter = app.ui.browse;
            let choose = (!selected).then(|| {
                let choose = Button::new("Use").disabled(core.locked()).on_press(move |app: &mut App| app.core.use_model(pack.id, filter));
                choose.build(k).label(format!("Use {}", pack.name))
            });
            col().gap(6.0).items_end().child(state).children(choose)
        }
        _ => {
            let download = Button::new("Download").disabled(core.download.is_some()).on_press(|app: &mut App| app.core.download(pack.id));
            col().child(download.build(k).label(format!("Download {}", pack.name)).key(format!("download-{}", pack.id)))
        }
    };
    row().key(pack.id).w_full().px(14.0).py(12.0).gap(16.0).center_y().child(about).child(action)
}
