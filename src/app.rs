//! The settings window's state: what it shows and what it can do. Views read `Core` and call
//! its methods; they never talk to the dictation thread, the disk, or the system themselves.

use crate::dictation::{Event, Status};
use crate::history::{self, Entry};
use crate::keys;
use crate::models::{self, Pack};
use crate::platform;
use crate::prefs::{DictationKey, Microphone, Prefs};
use crate::ui;
use rune::login_item::{LoginItemStatus, login_item_status, set_login_item};
use rune::{AppHandle, Tx};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

/// Only the dedicated test editor may receive dictation inside Blah's own process.
pub static DICTATION_TEST_FOCUSED: AtomicBool = AtomicBool::new(false);

pub fn can_dictate_to(target: i32) -> bool {
    target != std::process::id() as i32 || DICTATION_TEST_FOCUSED.load(Ordering::Acquire)
}

#[cfg(test)]
mod target_tests {
    use super::*;

    #[test]
    fn dictation_targets_settings_only_while_its_test_editor_is_focused() {
        let own = std::process::id() as i32;
        DICTATION_TEST_FOCUSED.store(false, Ordering::Release);
        assert!(can_dictate_to(own.wrapping_add(1)));
        assert!(!can_dictate_to(own));
        DICTATION_TEST_FOCUSED.store(true, Ordering::Release);
        assert!(can_dictate_to(own));
        DICTATION_TEST_FOCUSED.store(false, Ordering::Release);
        assert!(!can_dictate_to(own));
    }
}

pub struct App {
    pub core: Core,
    pub ui: ui::State,
}

impl App {
    pub fn new() -> Self {
        App {
            core: Core::load(),
            ui: ui::State::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Microphone,
    InputMonitoring,
    Accessibility,
}

pub struct Download {
    pub id: &'static str,
    /// From 0 to 1.
    pub progress: f32,
    cancel: Arc<AtomicBool>,
}

impl Download {
    pub fn new(id: &'static str, progress: f32) -> Self {
        Download {
            id,
            progress,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Recording a new dictation key in Settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyCapture {
    pub session: usize,
    /// The key held right now. Releasing it makes it the dictation key.
    pub candidate: Option<String>,
    /// A hint, or why the last press was not accepted.
    pub message: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Login {
    pub enabled: bool,
    /// The system wants the person to allow Blah to launch at login, in its settings.
    pub needs_approval: bool,
    pub error: Option<String>,
}

pub struct Core {
    pub prefs: Prefs,
    /// What dictation is doing, as the dictation thread last reported it.
    pub status: Status,
    /// Connected microphones, the system default first.
    pub devices: Vec<Microphone>,
    /// IDs of the models on disk.
    pub installed: Vec<&'static str>,
    pub download: Option<Download>,
    pub download_error: Option<String>,
    /// Oldest first, as in the file.
    pub history: Vec<Entry>,
    pub history_error: Option<String>,
    pub login: Login,
    /// Set while Settings records a new dictation key.
    pub key_capture: Option<KeyCapture>,
    pub key_capture_slot: usize,
    /// A problem saving settings.
    pub save_error: Option<String>,
    /// Absent in headless runs, where nothing listens.
    events: Option<Sender<Event>>,
    app: Option<AppHandle<App>>,
}

impl Core {
    fn load() -> Self {
        let mut core = Core {
            prefs: Prefs::load(),
            status: Status::default(),
            devices: Vec::new(),
            installed: models::installed(),
            download: None,
            download_error: None,
            history: Vec::new(),
            history_error: None,
            login: Login::default(),
            key_capture: None,
            key_capture_slot: 0,
            save_error: None,
            events: None,
            app: None,
        };
        // A settings file edited by hand may name languages the model does not have.
        if let Some(pack) = core.selected_pack() {
            let languages = &mut core.prefs.languages;
            languages.retain(|language| pack.languages.iter().any(|(code, _)| code == language));
            if languages.is_empty() {
                languages.push(pack.default_language.to_owned());
            }
        }
        core.reload_history();
        core
    }

    /// Connects the window to the running app. Headless runs skip this.
    pub fn connect(&mut self, events: Sender<Event>, app: AppHandle<App>) {
        self.events = Some(events);
        self.app = Some(app);
    }

    /// Opens the settings window and brings it to the front.
    pub fn show_settings(&self) {
        if let Some(app) = &self.app {
            app.open();
            app.focus();
        }
    }

    #[cfg(windows)]
    pub fn toggle_settings(&mut self) {
        if let Some(app) = self.app.clone() {
            if app.is_visible() {
                self.cancel_key_capture();
                app.hide();
            } else {
                self.show_settings();
            }
        }
    }

    fn send(&self, event: Event) {
        if let Some(events) = &self.events {
            let _ = events.send(event);
        }
    }

    /// Changes settings, saves them, and tells dictation.
    pub fn change(&mut self, edit: impl FnOnce(&mut Prefs)) {
        let before = self.prefs.clone();
        edit(&mut self.prefs);
        if self.prefs == before {
            return;
        }
        self.save_error = self.prefs.save().err();
        self.send(Event::Prefs(Box::new(self.prefs.clone())));
    }

    /// Re-reads what can change outside the window. Call when the window appears.
    pub fn refresh(&mut self) {
        self.installed = models::installed();
        self.reload_history();
        self.refresh_login();
        self.send(Event::Refresh);
    }

    // Models

    pub fn selected_pack(&self) -> Option<&'static Pack> {
        models::pack(&self.prefs.model)
    }

    /// Models and microphones stay as they are while a dictation is recording or being processed.
    pub fn locked(&self) -> bool {
        self.status.busy || self.status.model_loading
    }

    /// Switches to an installed model. `language` is the one to speak, or the model's usual one.
    pub fn use_model(&mut self, id: &str, language: Option<&str>) {
        let Some(pack) = models::pack(id) else { return };
        if self.locked() || !self.installed.contains(&pack.id) {
            return;
        }
        let language = language.and_then(|wanted| {
            pack.languages
                .iter()
                .map(|(code, _)| *code)
                .find(|code| code.split('-').next() == Some(wanted))
        });
        self.change(|prefs| {
            prefs.model = pack.id.to_owned();
            prefs.languages = vec![language.unwrap_or(pack.default_language).to_owned()];
        });
    }

    /// Adds or removes a spoken language. The last one stays.
    pub fn toggle_language(&mut self, code: &str) {
        let Some(pack) = self.selected_pack() else {
            return;
        };
        if self.status.busy || !pack.languages.iter().any(|(known, _)| *known == code) {
            return;
        }
        self.change(|prefs| {
            if let Some(index) = prefs.languages.iter().position(|language| language == code) {
                if prefs.languages.len() > 1 {
                    prefs.languages.remove(index);
                }
            } else {
                prefs.languages.push(code.to_owned());
                // Kept in the model's order, which is also the order shown.
                prefs.languages.sort_by_key(|language| {
                    pack.languages
                        .iter()
                        .position(|(known, _)| known == language)
                });
            }
        });
    }

    pub fn download(&mut self, id: &str) {
        let (Some(pack), None, Some(app)) = (models::pack(id), &self.download, self.app.clone())
        else {
            return;
        };
        let download = Download::new(pack.id, 0.0);
        let cancel = download.cancel.clone();
        self.download = Some(download);
        self.download_error = None;
        std::thread::spawn(move || {
            let progress = app.clone();
            let shown = std::cell::Cell::new(0.0f32);
            let result = models::download(pack, &cancel, |fraction| {
                // A step per percent keeps the window from redrawing for every block.
                if fraction - shown.get() >= 0.01 {
                    shown.set(fraction);
                    progress.update(move |app, _| {
                        if let Some(download) = &mut app.core.download {
                            download.progress = fraction;
                        }
                    });
                }
            });
            app.update(move |app, _| {
                let core = &mut app.core;
                core.download = None;
                core.installed = models::installed();
                match result {
                    Ok(()) => {
                        // The first model is ready to use without another click.
                        if !core.installed.contains(&core.prefs.model.as_str()) {
                            core.use_model(pack.id, None);
                        } else if core.prefs.model == pack.id {
                            core.send(Event::Prefs(Box::new(core.prefs.clone())));
                        }
                    }
                    Err(_) if cancel.load(Ordering::Relaxed) => {}
                    Err(error) => core.download_error = Some(error),
                }
            });
        });
    }

    pub fn cancel_download(&mut self) {
        if let Some(download) = &self.download {
            download.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn show_models_folder(&self, tx: &mut Tx) {
        let _ = std::fs::create_dir_all(models::directory());
        let _ = tx.open_path(models::directory());
    }

    // Microphones

    /// Called with the connected microphones. Keeps the priority list in step: new ones go to
    /// the bottom, renamed ones are renamed, and disconnected ones stay remembered.
    pub fn set_devices(&mut self, devices: Vec<Microphone>) {
        self.devices = devices;
        let mut remembered = self.prefs.microphones.clone();
        for device in &self.devices {
            match remembered.iter_mut().find(|known| known.id == device.id) {
                Some(known) => known.name = device.name.clone(),
                None => remembered.push(device.clone()),
            }
        }
        self.change(|prefs| prefs.microphones = remembered);
    }

    /// The microphone the next dictation will use.
    pub fn preferred_microphone(&self) -> Option<&Microphone> {
        self.prefs
            .microphones
            .iter()
            .find(|known| self.devices.iter().any(|device| device.id == known.id))
    }

    pub fn is_connected(&self, microphone: &Microphone) -> bool {
        self.devices.iter().any(|device| device.id == microphone.id)
    }

    pub fn move_microphone(&mut self, index: usize, up: bool) {
        let other = if up {
            index.checked_sub(1)
        } else {
            Some(index + 1)
        };
        let Some(other) = other.filter(|&other| {
            other < self.prefs.microphones.len() && index < self.prefs.microphones.len()
        }) else {
            return;
        };
        if !self.status.busy {
            self.change(|prefs| prefs.microphones.swap(index, other));
        }
    }

    // Permissions and login

    pub fn request_permission(&mut self, permission: Permission) {
        self.send(Event::RequestPermission(permission));
    }

    /// Opens a pane of the system's settings by its address.
    pub fn open_system_settings(&self, pane: &str) {
        platform::open(pane);
    }

    fn refresh_login(&mut self) {
        let status = login_item_status();
        self.login.enabled = matches!(
            status,
            LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval
        );
        self.login.needs_approval = status == LoginItemStatus::RequiresApproval;
    }

    pub fn set_launch_at_login(&mut self, enabled: bool) {
        self.login.error = set_login_item(enabled)
            .err()
            .map(|error| format!("Could not change launch at login. {error:?}"));
        self.refresh_login();
    }

    // Dictation key

    /// Starts recording a new dictation key. The next key pressed and released becomes it.
    pub fn begin_key_capture(&mut self) {
        if self.status.busy || self.key_capture.is_some() {
            return;
        }
        self.key_capture = Some(KeyCapture {
            session: 0,
            candidate: None,
            message: Some("Press a key or combination. Escape cancels.".into()),
        });
        let Some(events) = self.events.clone() else {
            self.key_capture = None;
            self.status.notice = Some(platform::CANNOT_LISTEN.into());
            return;
        };
        let listening = keys::start(move |key| drop(events.send(Event::Key(key))));
        if !listening {
            self.key_capture = None;
            self.status.notice = Some(platform::CANNOT_LISTEN.into());
            return;
        }
        // The UI owns the capture state. The worker only receives the resulting Key events and
        // never arms a second, competing capture session.
        let session = keys::begin_capture();
        self.key_capture.as_mut().unwrap().session = session;
        #[cfg(debug_assertions)]
        eprintln!("binding-capture: armed {session}");
        self.send(Event::CaptureKey);
    }

    pub fn cancel_key_capture(&mut self) {
        if let Some(_capture) = self.key_capture.take() {
            #[cfg(debug_assertions)]
            eprintln!("binding-capture: cancelled {}", _capture.session);
            keys::end_capture();
            self.send(Event::CaptureKey);
        }
    }

    /// Called as the recording progresses, and with the key once one was chosen.
    pub fn key_captured(&mut self, capture: KeyCapture, chosen: Option<DictationKey>) {
        #[cfg(debug_assertions)]
        eprintln!(
            "binding-capture: update {} chosen={} current={:?}",
            capture.session,
            chosen.is_some(),
            self.key_capture.as_ref().map(|capture| capture.session)
        );
        if !self
            .key_capture
            .as_ref()
            .is_some_and(|current| current.session == capture.session)
        {
            return;
        }
        match chosen {
            Some(key) => {
                self.key_capture = None;
                keys::end_capture();
                let mut key = key;
                let slot = self.key_capture_slot;
                key.toggle = self
                    .prefs
                    .binding(slot)
                    .is_some_and(|current| current.toggle);
                self.change(|prefs| {
                    if let Some(current) = prefs.binding_mut(slot) {
                        *current = key;
                    }
                });
            }
            None => {
                self.key_capture = Some(capture);
            }
        }
    }

    pub fn key_capture_cancelled(&mut self, session: usize) {
        #[cfg(debug_assertions)]
        eprintln!(
            "binding-capture: cancel {session} current={:?}",
            self.key_capture.as_ref().map(|capture| capture.session)
        );
        if self
            .key_capture
            .as_ref()
            .is_some_and(|current| current.session == session)
        {
            self.cancel_key_capture();
        }
    }

    pub fn reset_key(&mut self, slot: usize) {
        if !self.status.busy {
            self.change(|prefs| {
                let key = prefs.binding_mut(slot);
                if let Some(key) = key {
                    let toggle = key.toggle;
                    *key = DictationKey::standard();
                    key.toggle = toggle;
                }
            });
        }
    }

    // Previews and notices

    pub fn preview_sound(&self, starting: bool) {
        self.send(Event::PreviewSound(starting));
    }

    /// Shows the recording indicator for a few seconds, where and how it will appear.
    pub fn preview_indicator(&self) {
        self.send(Event::PreviewIndicator);
    }

    pub fn dismiss_notice(&mut self) {
        self.status.notice = None;
        self.send(Event::DismissNotice);
    }

    // History

    pub fn reload_history(&mut self) {
        match history::load() {
            Ok(entries) => (self.history, self.history_error) = (entries, None),
            Err(error) => (self.history, self.history_error) = (Vec::new(), Some(error)),
        }
    }

    /// Opens `history.jsonl` in the person's editor, or shows it in its folder.
    pub fn open_history(&mut self, reveal: bool, tx: &mut Tx) {
        if !history::path().exists() {
            let _ = std::fs::create_dir_all(crate::prefs::data_dir());
            let _ = std::fs::write(history::path(), "");
        }
        let opened = if reveal {
            tx.reveal_path(history::path())
        } else {
            tx.open_path(history::path())
        };
        if let Err(error) = opened {
            self.history_error = Some(format!("Could not open transcript history. {error:?}"));
        }
    }
}
