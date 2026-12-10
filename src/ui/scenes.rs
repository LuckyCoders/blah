//! Named states for headless snapshots (`--snap out.png --scene NAME`).

use super::Page;
use crate::app::{App, Download, KeyCapture};
use crate::history::Entry;
use crate::prefs::{DictationKey, IndicatorStyle, Microphone, Sound};
use crate::replacements::Replacement;

pub const SCENES: &[(&str, fn(&mut App))] = &[
    ("general", |app| ready(app, Page::General)),
    ("test-dictation", |app| ready(app, Page::TestDictation)),
    ("general-setup", |app| {
        ready(app, Page::General);
        let core = &mut app.core;
        (core.status.permissions.input_monitoring, core.status.permissions.accessibility) = (false, false);
        core.status.text = "Allow access to start dictating".into();
        core.status.notice = Some("Blah cannot hear the dictation key until Input Monitoring is allowed.".into());
        core.login.needs_approval = true;
        core.key_capture = Some(KeyCapture {
            session: 0,
            candidate: None,
            message: Some("Press a key or combination. Escape cancels.".into()),
        });
    }),
    ("general-notch", |app| {
        ready(app, Page::General);
        let core = &mut app.core;
        core.prefs.indicator = IndicatorStyle::Notch;
        core.prefs.key = DictationKey::single(61, "Right Option");
        core.prefs.model = "ar".into();
        core.prefs.languages = vec!["ar".into(), "ar-EG".into()];
        core.installed.push("ar");
        core.save_error = Some("Could not save settings. Permission denied (os error 13)".into());
    }),
    ("general-drop", |app| {
        ready(app, Page::General);
        app.core.prefs.indicator = IndicatorStyle::Drop;
    }),
    ("models", |app| ready(app, Page::Models)),
    ("models-download", |app| {
        ready(app, Page::Models);
        app.ui.browse = Some("en");
        app.core.installed = vec!["en-ru-uk"];
        app.core.download_error = Some("Could not download uz.tzf. Network is unreachable".into());
        app.core.download = Some(Download::new("en-es-it-pt", 0.4));
    }),
    ("replacements", |app| {
        ready(app, Page::Replacements);
        app.core.prefs.replacements = vec![
            Replacement { find: "salute".into(), replacement: "salut".into(), ..Default::default() },
            Replacement { find: "blah app".into(), replacement: "Blah".into(), match_case: true, whole_words: true },
            Replacement { find: "e mail".into(), replacement: "email".into(), match_case: false, whole_words: false },
        ];
        app.ui.sync_rules(&app.core.prefs);
    }),
    ("replacements-empty", |app| ready(app, Page::Replacements)),
    ("history", |app| {
        ready(app, Page::History);
        app.core.history = transcripts();
    }),
    ("history-search", |app| {
        ready(app, Page::History);
        app.core.history = transcripts();
        app.ui.search = rune::TextEdit::new("invoice");
    }),
    ("history-empty", |app| ready(app, Page::History)),
    ("history-broken", |app| {
        ready(app, Page::History);
        app.core.history_error = Some("History line 12 is invalid. Fix that line in history.jsonl; the file has not been changed.".into());
    }),
];

/// A set-up app: everything allowed, two models on disk, three microphones.
fn ready(app: &mut App, page: Page) {
    app.ui.page = page;
    let core = &mut app.core;
    core.status.permissions = crate::dictation::Permissions { microphone: true, input_monitoring: true, accessibility: true };
    (core.status.model_ready, core.status.text) = (true, "Ready to dictate".into());
    core.login.enabled = true;
    core.installed = vec!["en-ru-uk", "fr-de"];
    core.prefs = crate::prefs::Prefs { languages: vec!["en".into(), "ru".into()], start_sound: Sound::Pop, stop_volume: 0.55, ..Default::default() };
    let microphone = |id: &str, name: &str| Microphone { id: id.into(), name: name.into() };
    core.devices = vec![microphone("built-in", "MacBook Pro Microphone"), microphone("display", "Studio Display Microphone")];
    core.prefs.microphones = vec![microphone("airpods", "AirPods Pro"), microphone("display", "Studio Display Microphone"), microphone("built-in", "MacBook Pro Microphone")];
    (core.history, core.history_error) = (Vec::new(), None);
}

/// Sixty dictations over a few days, a few of them changed by replacements.
fn transcripts() -> Vec<Entry> {
    const TEXTS: [&str; 6] = [
        "Can you send me the invoice for October before Friday? I need to close the books for the quarter.",
        "Remind me to call the dentist tomorrow morning.",
        "The build fails on the release branch because the model folder moved. Point it at the app's own directory and it should pass again.",
        "Salut, on se retrouve à dix-huit heures devant la gare.",
        "Add oat milk, coffee beans, and two lemons to the shopping list.",
        "Let's move the review to Thursday. I will write up the notes from today and share them with everyone who could not join the call, including the open questions about pricing and the rollout plan for the next release.",
    ];
    (0..60)
        .map(|index| {
            let text = TEXTS[index % TEXTS.len()].to_owned();
            Entry {
                created_at: format!("2026-12-{:02}T{:02}:{:02}:07Z", 1 + index / 20, 8 + index % 20 / 2, index % 2 * 31 + index % 20),
                raw_text: if index % 6 == 3 { text.replace("Salut", "Salute") } else { text.clone() },
                speech_model: (index >= 4).then(|| if index % 6 == 3 { "fr-de" } else { "en-ru-uk" }.to_owned()),
                duration: (index >= 4).then_some(2.4 + (index % 9) as f64 * 1.3),
                text,
            }
        })
        .collect()
}
