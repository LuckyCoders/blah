//! Dictation itself: the key gesture, recording, transcription, and pasting. It runs on its
//! own thread and hears everything as an `Event`, so none of its state is shared.
//!
//! Hold the key to record and release to paste. An optional toggle mode starts on one press and
//! stops on the next. Each recording is transcribed while the person speaks, and transcripts are
//! pasted in the order they were spoken. With live input the words are typed as they are heard,
//! and corrected when the model changes them.

use crate::app::{App, Permission};
use crate::clipboard::Clipboard;
use crate::engine::{self, Engine, Transcript};
use crate::history::{self, Entry};
use crate::keys::{self, Key};
use crate::models;
use crate::platform::{self, Sounds};
use crate::prefs::{Microphone, Prefs, Sound};
use crate::replacements::{self, Replacement};
use crate::ui::indicator::{Indicator, Look, Phase};
use rune::{AppHandle, AudioInputConfig, AudioInputState, AudioInputStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const NO_SPEECH: &str = "No speech was detected.";
/// A press shorter than this is a tap: the first half of a double tap, or a mistake.
const TAP: f64 = 0.22;
/// How soon the second tap of a double tap must follow.
const DOUBLE_TAP: f64 = 0.3;
/// Audio the microphone had not delivered yet when the key came up: a few 20 ms buffers.
const TAIL: Duration = Duration::from_millis(80);
/// Dictations that may wait to be pasted before new recordings are refused.
const QUEUE_LIMIT: usize = 4;

pub enum Event {
    Key(Key),
    /// Settings changed.
    Prefs(Box<Prefs>),
    /// The settings window appeared: report microphones and permissions now.
    Refresh,
    RequestPermission(Permission),
    /// The UI-owned binding capture state changed.
    CaptureKey,
    PreviewSound(bool),
    PreviewIndicator,
    DismissNotice,
    /// Paste the newest transcript into this app.
    PasteLast(Option<i32>),
    Quit,
    Loaded(String, Result<Arc<Engine>, String>),
    /// A recording's microphone is closed, so its stop sound may play.
    Stopped(Option<Sound>),
    /// The oldest waiting dictation is being pasted.
    Pasting,
    /// The oldest waiting dictation is done. With the history as written, if it changed.
    Finished {
        notice: Option<String>,
        history: Option<Vec<Entry>>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Permissions {
    pub microphone: bool,
    pub input_monitoring: bool,
    pub accessibility: bool,
}

impl Permissions {
    pub fn all(&self) -> bool {
        self.microphone && self.input_monitoring && self.accessibility
    }

    pub fn read() -> Self {
        platform::permissions()
    }
}

/// What the settings window shows about dictation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub permissions: Permissions,
    pub model_ready: bool,
    pub model_loading: bool,
    /// Recording, transcribing, or pasting.
    pub busy: bool,
    /// One line, such as "Ready to dictate".
    pub text: String,
    /// A problem to show until dismissed.
    pub notice: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Idle,
    /// The key is down.
    Held,
    /// The key came up after a tap. A second tap soon locks the recording on.
    Waiting,
    /// Recording hands-free until the next tap.
    Locked,
}

/// A recording in progress.
struct Capture {
    stream: AudioInputStream,
    /// Where the microphone's audio goes. Emptied to end the recording.
    audio: Arc<Mutex<Option<Sender<Vec<f32>>>>>,
    /// Where the words arrive. Taken when the recording is queued to be pasted or typed.
    transcript: Option<Receiver<Transcript>>,
    /// The words are typed while the person speaks.
    live: bool,
    target: Option<i32>,
    cancelled: Arc<AtomicBool>,
    model: String,
}

impl Capture {
    fn stop(&self) {
        self.stream.stop();
        *self
            .audio
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }
}

/// Work for the thread that pastes, in the order spoken.
enum Output {
    /// The key went down: remember the clipboard.
    Prepare,
    Job {
        transcript: Receiver<Transcript>,
        target: Option<i32>,
        replacements: Vec<Replacement>,
        model: String,
        cancelled: Arc<AtomicBool>,
        live: bool,
    },
    PasteLast(Option<i32>),
}

pub fn spawn(app: AppHandle<App>, indicator: Indicator, prefs: Prefs) -> Sender<Event> {
    let (events, inbox) = channel();
    let (output, jobs) = channel();
    let results = events.clone();
    std::thread::spawn(move || paste_loop(jobs, results));
    let sender = events.clone();
    keys::TYPES_WHILE_HELD.store(prefs.live, Ordering::Relaxed);
    std::thread::spawn(move || {
        let mut dictation = Dictation {
            events: sender,
            app,
            indicator,
            prefs,
            engine: None,
            loading: None,
            model_error: None,
            permissions: Permissions::default(),
            listening: false,
            capturing_key: false,
            devices: Vec::new(),
            mode: Mode::Idle,
            pressed_at: 0.0,
            released_at: 0.0,
            gesture: None,
            capture: None,
            visible: false,
            active_toggle: false,
            stop_sound: None,
            output,
            waiting: Vec::new(),
            pasting: false,
            notice: None,
            notice_until: None,
            preview_until: None,
            sounds: Sounds::default(),
            published: None,
            shown: None,
        };
        dictation.load_model();
        dictation.run(inbox);
    });
    events
}

struct Dictation {
    events: Sender<Event>,
    app: AppHandle<App>,
    indicator: Indicator,
    prefs: Prefs,
    engine: Option<Arc<Engine>>,
    /// The model being loaded.
    loading: Option<String>,
    model_error: Option<String>,
    permissions: Permissions,
    /// The key tap is running.
    listening: bool,
    capturing_key: bool,
    devices: Vec<Microphone>,
    mode: Mode,
    /// Event times of the last press and release, in seconds since startup.
    pressed_at: f64,
    released_at: f64,
    /// When a held key becomes a visible recording, or a lone tap is given up on.
    gesture: Option<Instant>,
    capture: Option<Capture>,
    /// The recording is long enough to show and to count as a dictation.
    visible: bool,
    /// Whether the current recording was started by a toggle binding.
    active_toggle: bool,
    /// The stop sound owed because the start sound played.
    stop_sound: Option<Sound>,
    output: Sender<Output>,
    /// Dictations recorded and not yet pasted, oldest first, by their cancel flags.
    waiting: Vec<Arc<AtomicBool>>,
    pasting: bool,
    notice: Option<String>,
    /// When the indicator stops showing the notice.
    notice_until: Option<Instant>,
    preview_until: Option<Instant>,
    sounds: Sounds,
    published: Option<Status>,
    shown: Option<Look>,
}

impl Dictation {
    fn run(&mut self, inbox: Receiver<Event>) {
        let mut checked = Instant::now() - Duration::from_secs(60);
        loop {
            // Permissions and microphones change outside the app, so they are polled: every
            // second while something is missing or Settings is open, rarely otherwise.
            let interval =
                Duration::from_secs(if self.permissions.all() && !self.app.is_visible() {
                    10
                } else {
                    1
                });
            if checked.elapsed() >= interval {
                checked = Instant::now();
                self.check_system();
            }
            self.check_timers();
            self.publish();
            let mut wake = checked + interval;
            for due in [self.gesture, self.notice_until, self.preview_until]
                .into_iter()
                .flatten()
            {
                wake = wake.min(due);
            }
            if self.capture.is_some() {
                // Often enough to notice a microphone that was unplugged.
                wake = wake.min(Instant::now() + Duration::from_millis(250));
            }
            match inbox.recv_timeout(wake.saturating_duration_since(Instant::now())) {
                Ok(Event::Quit) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Event::Refresh) => checked = Instant::now() - interval,
                Ok(event) => self.handle(event),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        keys::stop();
        self.discard();
        for cancelled in &self.waiting {
            cancelled.store(true, Ordering::Relaxed);
        }
        self.indicator.hide();
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Key(Key::Press {
                at,
                target,
                toggle,
            }) => self.press(at, target, toggle),
            Event::Key(Key::Release { at }) => self.release(at),
            Event::Key(Key::Chord) => {
                if matches!(self.mode, Mode::Held | Mode::Waiting) {
                    self.discard();
                }
            }
            Event::Key(Key::Escape) => self.cancel(),
            Event::Key(Key::Interrupted) => {
                if self.capture.is_some() {
                    self.discard();
                    self.set_notice("Keyboard monitoring was interrupted. Try again.");
                }
            }
            Event::Key(Key::Captured(capture, chosen)) => {
                self.capturing_key = keys::is_capturing();
                self.app
                    .update(move |app, _| app.core.key_captured(capture, chosen));
            }
            Event::Key(Key::CaptureCancelled { session }) => {
                self.capturing_key = keys::is_capturing();
                self.app
                    .update(move |app, _| app.core.key_capture_cancelled(session));
            }
            Event::CaptureKey => {
                // The UI may already have cancelled and started a newer session before this
                // notification arrives. Never stop that newer capture using an older message.
                self.capturing_key = keys::is_capturing() && self.capture.is_none();
                self.sync_keys();
                if self.capturing_key && !self.listening {
                    self.capturing_key = false;
                    if let Some(session) = keys::capture_session() {
                        self.app
                            .update(move |app, _| app.core.key_capture_cancelled(session));
                    }
                    self.set_notice(platform::CANNOT_LISTEN);
                }
            }
            Event::Prefs(prefs) => {
                self.prefs = *prefs;
                keys::TYPES_WHILE_HELD.store(self.prefs.live, Ordering::Relaxed);
                keys::set_bindings(self.prefs.bindings());
                // A changed setting is also the way to retry a model that failed to load.
                self.model_error = None;
                self.load_model();
            }
            Event::RequestPermission(permission) => platform::request(permission),
            Event::PreviewSound(starting) => {
                if self.capture.is_none() {
                    let (sound, volume) = if starting {
                        (self.prefs.start_sound, self.prefs.start_volume)
                    } else {
                        (self.prefs.stop_sound, self.prefs.stop_volume)
                    };
                    self.sounds.play(sound, volume);
                }
            }
            Event::PreviewIndicator => {
                self.preview_until = Some(Instant::now() + Duration::from_secs(6))
            }
            Event::DismissNotice => (self.notice, self.notice_until) = (None, None),
            Event::PasteLast(target) => {
                if self.capture.is_none() && self.waiting.is_empty() {
                    let _ = self.output.send(Output::PasteLast(target));
                }
            }
            Event::Loaded(id, result) => {
                if self.loading.as_deref() != Some(id.as_str()) {
                    return;
                }
                self.loading = None;
                match result {
                    Ok(engine) => (self.engine, self.model_error) = (Some(engine), None),
                    Err(error) => {
                        self.model_error = Some(error.clone());
                        self.set_notice(&error);
                    }
                }
                // The settings may have changed while this one loaded.
                if self.prefs.model != id {
                    self.load_model();
                }
            }
            Event::Stopped(sound) => {
                if let Some(sound) = sound {
                    self.sounds.play(sound, self.prefs.stop_volume);
                }
            }
            Event::Pasting => self.pasting = true,
            Event::Finished { notice, history } => {
                self.pasting = false;
                if !self.waiting.is_empty() {
                    self.waiting.remove(0);
                }
                if let Some(notice) = notice {
                    self.set_notice(&notice);
                }
                if let Some(history) = history {
                    self.app.update(move |app, _| {
                        (app.core.history, app.core.history_error) = (history, None)
                    });
                }
            }
            Event::Refresh | Event::Quit => {}
        }
    }

    // The key gesture

    fn press(&mut self, at: f64, target: Option<i32>, toggle: bool) {
        match self.mode {
            Mode::Idle if self.capture.is_none() && self.engine.is_some() => {
                if self.waiting.len() >= QUEUE_LIMIT {
                    self.set_notice("Let the queued dictations finish before recording again.");
                } else {
                    self.start(at, target, toggle);
                }
            }
            Mode::Idle => {}
            Mode::Held if self.active_toggle => self.finish(),
            Mode::Locked => self.finish(),
            Mode::Waiting => {
                if self.active_toggle {
                    self.finish();
                } else if (0.0..=DOUBLE_TAP).contains(&(at - self.released_at)) {
                    self.mode = Mode::Locked;
                    self.gesture = None;
                    self.show_capture();
                } else {
                    // A late press is a new dictation, not the second half of a double tap.
                    self.discard();
                    self.start(at, target, toggle);
                }
            }
            Mode::Held => {}
        }
    }

    fn release(&mut self, at: f64) {
        if self.active_toggle {
            return;
        }
        if self.mode != Mode::Held {
            return;
        }
        if at - self.pressed_at >= TAP {
            self.finish();
        } else {
            self.mode = Mode::Waiting;
            self.released_at = at;
            self.gesture = Some(Instant::now() + Duration::from_secs_f64(DOUBLE_TAP));
        }
    }

    fn check_timers(&mut self) {
        let now = Instant::now();
        if self.gesture.is_some_and(|due| due <= now) {
            self.gesture = None;
            match self.mode {
                Mode::Held => self.show_capture(),
                Mode::Waiting => self.discard(),
                Mode::Idle | Mode::Locked => {}
            }
        }
        if self.notice_until.is_some_and(|due| due <= now) {
            self.notice_until = None;
        }
        if self.preview_until.is_some_and(|due| due <= now) {
            self.preview_until = None;
        }
        if let Some(AudioInputState::DeviceLost(_)) =
            self.capture.as_ref().map(|capture| capture.stream.state())
        {
            self.discard();
            self.set_notice("The microphone was disconnected. Try recording again.");
        }
    }

    // Recording

    fn start(&mut self, at: f64, target: Option<i32>, toggle: bool) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        (self.notice, self.notice_until) = (None, None);
        // The clipboard is read while the person speaks, so it does not delay the paste.
        let _ = self.output.send(Output::Prepare);
        let devices = microphones();
        let wanted = self
            .prefs
            .microphones
            .iter()
            .find(|known| devices.iter().any(|device| device.id == known.id));
        let Some(microphone) = wanted.or(devices.first()).cloned() else {
            return self
                .set_notice("No microphone is available. Connect a microphone and try again.");
        };
        // Blah's own window is a target only while its test editor has focus.
        let live = self.prefs.live && target.is_some_and(crate::app::can_dictate_to);
        let (audio, transcript) =
            engine::transcribe(engine.clone(), self.prefs.languages.clone(), live);
        let audio = Arc::new(Mutex::new(Some(audio)));
        let (sink, level) = (audio.clone(), self.indicator.level().clone());
        let config = AudioInputConfig::new(engine::SAMPLE_RATE, 1)
            .device_id(microphone.id)
            .on_samples(move |samples| {
                let energy: f32 = samples.iter().map(|sample| sample * sample).sum();
                level.set(((energy / samples.len().max(1) as f32).sqrt() * 8.0).min(1.0));
                if let Some(audio) = sink
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .as_ref()
                {
                    let _ = audio.send(samples.to_vec());
                }
            });
        match AudioInputStream::open(config) {
            Ok(stream) => {
                self.capture = Some(Capture {
                    stream,
                    audio,
                    transcript: Some(transcript),
                    live,
                    target,
                    cancelled: Arc::new(AtomicBool::new(false)),
                    model: engine.id.clone(),
                });
                self.mode = if toggle {
                    Mode::Locked
                } else {
                    Mode::Held
                };
                self.active_toggle = toggle;
                self.pressed_at = at;
                if toggle {
                    self.gesture = None;
                    self.show_capture();
                } else {
                    self.gesture = Some(Instant::now() + Duration::from_secs_f64(TAP));
                }
            }
            Err(error) => self.set_notice(&format!(
                "Could not record from {}. {error}",
                microphone.name
            )),
        }
    }

    /// A tap can still be a mistake, so the indicator and start sound wait until the key has
    /// been held a moment or the recording was locked on.
    fn show_capture(&mut self) {
        self.preview_until = None;
        if !self.visible {
            self.visible = true;
            if self.prefs.key_sounds {
                self.stop_sound = Some(self.prefs.stop_sound);
                self.sounds
                    .play(self.prefs.start_sound, self.prefs.start_volume);
            }
            // A live recording is typed from now on, so it is queued while it still records.
            if self.capture.as_ref().is_some_and(|capture| capture.live) {
                self.queue();
            }
        }
    }

    /// Hands the recording's words to the thread that pastes, once.
    fn queue(&mut self) {
        let Some(capture) = &mut self.capture else {
            return;
        };
        let Some(transcript) = capture.transcript.take() else {
            return;
        };
        self.waiting.push(capture.cancelled.clone());
        let (target, cancelled, model, live) = (
            capture.target,
            capture.cancelled.clone(),
            capture.model.clone(),
            capture.live,
        );
        let _ = self.output.send(Output::Job {
            transcript,
            target,
            replacements: self.prefs.replacements.clone(),
            model,
            cancelled,
            live,
        });
    }

    fn end_gesture(&mut self) -> Option<Sound> {
        (self.mode, self.gesture, self.visible, self.active_toggle) =
            (Mode::Idle, None, false, false);
        self.indicator.level().set(0.0);
        self.stop_sound.take()
    }

    /// Ends the recording and queues it to be pasted.
    fn finish(&mut self) {
        self.queue();
        let Some(capture) = self.capture.take() else {
            return;
        };
        let sound = self.end_gesture();
        let events = self.events.clone();
        std::thread::spawn(move || {
            std::thread::sleep(TAIL);
            capture.stop();
            let _ = events.send(Event::Stopped(sound));
        });
    }

    /// Ends the recording and throws it away.
    fn discard(&mut self) {
        let sound = self.end_gesture();
        if let Some(capture) = self.capture.take() {
            capture.cancelled.store(true, Ordering::Relaxed);
            capture.stop();
            let _ = self.events.send(Event::Stopped(sound));
        }
    }

    /// Escape: stops the recording, or else the newest dictation still waiting.
    fn cancel(&mut self) {
        if self.capture.is_some() {
            self.discard();
        } else if let Some(cancelled) = self
            .waiting
            .iter()
            .rev()
            .find(|cancelled| !cancelled.load(Ordering::Relaxed))
        {
            cancelled.store(true, Ordering::Relaxed);
        }
    }

    // Models, permissions, microphones

    fn load_model(&mut self) {
        let wanted = &self.prefs.model;
        if self.loading.is_some()
            || self.capture.is_some()
            || self
                .engine
                .as_ref()
                .is_some_and(|engine| &engine.id == wanted)
        {
            return;
        }
        self.engine = None;
        if !models::installed().contains(&wanted.as_str()) {
            return;
        }
        self.loading = Some(wanted.clone());
        let (id, events) = (wanted.clone(), self.events.clone());
        std::thread::spawn(move || {
            let result = engine::load(&id);
            let _ = events.send(Event::Loaded(id, result));
        });
    }

    fn check_system(&mut self) {
        self.permissions = Permissions::read();
        self.sync_keys();
        if self.app.is_visible() {
            let devices = microphones();
            if devices != self.devices {
                self.devices = devices.clone();
                self.app.update(move |app, _| app.core.set_devices(devices));
            }
        }
    }

    /// Runs the key tap exactly while it can do something.
    fn sync_keys(&mut self) {
        let wanted = self.permissions.all() && (self.engine.is_some() || self.capturing_key);
        if wanted && (!self.listening || !keys::is_listening()) {
            let events = self.events.clone();
            self.listening = keys::start(move |key| drop(events.send(Event::Key(key))));
            keys::set_bindings(self.prefs.bindings());
        } else if !wanted && self.listening {
            self.discard();
            keys::stop();
            self.listening = false;
        }
    }

    // What the person sees

    fn set_notice(&mut self, notice: &str) {
        self.notice = Some(notice.to_owned());
        self.notice_until =
            Some(Instant::now() + Duration::from_secs(if notice == NO_SPEECH { 3 } else { 8 }));
    }

    fn publish(&mut self) {
        self.sync_keys();
        let recording = self.capture.is_some();
        keys::ESCAPE_CANCELS.store(
            recording
                || self
                    .waiting
                    .iter()
                    .any(|cancelled| !cancelled.load(Ordering::Relaxed)),
            Ordering::Relaxed,
        );
        let ready = self.engine.is_some();
        let text = if self.visible {
            if self.mode == Mode::Locked {
                "Recording hands-free"
            } else {
                "Listening"
            }
        } else if !self.waiting.is_empty() {
            if self.pasting {
                "Pasting"
            } else {
                "Transcribing"
            }
        } else if self.loading.is_some() {
            "Loading the model"
        } else if ready && self.permissions.all() {
            "Ready to dictate"
        } else if !ready && self.model_error.is_none() {
            "Download a model to dictate"
        } else {
            "Finish setup to dictate"
        };
        let status = Status {
            permissions: self.permissions.clone(),
            model_ready: ready,
            model_loading: self.loading.is_some(),
            busy: recording || !self.waiting.is_empty(),
            text: text.to_owned(),
            notice: self.notice.clone(),
        };
        if self.published.as_ref() != Some(&status) {
            self.published = Some(status.clone());
            self.app.update(move |app, _| app.core.status = status);
        }

        let phase = if self.visible {
            Some(if self.mode == Mode::Locked {
                Phase::HandsFree
            } else {
                Phase::Listening
            })
        } else if !self.waiting.is_empty() {
            Some(if self.pasting {
                Phase::Pasting
            } else {
                Phase::Transcribing
            })
        } else if self.notice.is_some() && self.notice_until.is_some() {
            Some(Phase::Notice)
        } else if self.preview_until.is_some() {
            Some(Phase::Preview)
        } else {
            None
        };
        let look = phase.map(|phase| Look {
            style: self.prefs.indicator,
            animation: self.prefs.indicator_animation,
            drop_color: self.prefs.drop_color,
            bars_size: (self.prefs.bars_width, self.prefs.bars_height),
            position: self.prefs.position,
            phase,
            notice: self.notice.clone().filter(|_| phase == Phase::Notice),
        });
        if look != self.shown {
            match &look {
                Some(look) => self.indicator.show(look.clone()),
                None => self.indicator.hide(),
            }
            self.shown = look;
        }
    }
}

/// Connected microphones, the system default first. macOS also lists the aggregate devices it
/// builds for itself, which nobody can pick.
fn microphones() -> Vec<Microphone> {
    rune::list_audio_input_devices()
        .into_iter()
        .filter(|device| {
            !device.id.starts_with("CADefaultDeviceAggregate")
                && !device.name.starts_with("CADefaultDeviceAggregate")
        })
        .map(|device| Microphone {
            id: device.id,
            name: device.name,
        })
        .collect()
}

/// Pastes dictations in the order they were spoken, on its own thread because both waiting
/// for a transcript and pasting block.
fn paste_loop(jobs: Receiver<Output>, events: Sender<Event>) {
    let mut clipboard = Clipboard::default();
    loop {
        let job = match clipboard.restore_at() {
            Some(due) => match jobs.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    clipboard.restore();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match jobs.recv() {
                Ok(job) => job,
                Err(_) => return,
            },
        };
        match job {
            Output::Prepare => clipboard.prepare(),
            Output::PasteLast(target) => {
                let Some(entry) = history::load().ok().and_then(|mut entries| entries.pop()) else {
                    continue;
                };
                // The menu needs a moment to close before Command-V is sent.
                std::thread::sleep(Duration::from_millis(100));
                let _ = clipboard.paste(&entry.text, target, &AtomicBool::new(false));
            }
            Output::Job {
                transcript,
                target,
                replacements,
                model,
                cancelled,
                live,
            } => {
                // A live dictation holds this thread for as long as it records, so the
                // clipboard of the paste before it is put back first.
                if let Some(due) = clipboard.restore_at().filter(|_| live) {
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    clipboard.restore();
                }
                let (notice, history) = paste(
                    &mut clipboard,
                    &events,
                    transcript,
                    target.filter(|_| live),
                    target,
                    &replacements,
                    &model,
                    &cancelled,
                );
                let _ = events.send(Event::Finished { notice, history });
            }
        }
    }
}

/// The text typed into an app while the person speaks.
struct Typed {
    /// The app typed into. None when the words are not typed, or once Blah lets go of them:
    /// the app went to the back, or the person clicked or typed, so the caret may have moved.
    target: Option<i32>,
    text: String,
    /// `keys::OTHER_INPUT` when the typing began.
    input: usize,
}

impl Typed {
    /// Makes the typed text `text`: erases back to where the two differ and types the rest.
    fn set(&mut self, text: &str) {
        let Some(target) = self.target else { return };
        let input = keys::OTHER_INPUT.load(Ordering::Relaxed);
        // With nothing typed there is nothing to erase, so the words start wherever the caret is.
        if self.text.is_empty() {
            self.input = input;
        }
        // Erasing and typing are only right where the text was typed and the caret still is.
        let moved = input != self.input
            || platform::frontmost_app() != Some(target)
            || !crate::app::can_dictate_to(target)
            || !platform::can_paste();
        let (erase, rest) = change(&self.text, text);
        if moved || ((erase > 0 || !rest.is_empty()) && !platform::type_text(target, erase, rest)) {
            self.target = None;
            return;
        }
        self.text = text.to_owned();
    }
}

/// How to turn `typed` into `text`: the characters to erase from its end, and what to type.
fn change<'a>(typed: &str, text: &'a str) -> (usize, &'a str) {
    let same: usize = typed
        .chars()
        .zip(text.chars())
        .take_while(|(typed, wanted)| typed == wanted)
        .map(|(shared, _)| shared.len_utf8())
        .sum();
    (typed[same..].chars().count(), &text[same..])
}

/// Returns a problem to show, and the history if this dictation was added to it. With `live`,
/// the words are typed into that app as they arrive.
fn paste(
    clipboard: &mut Clipboard,
    events: &Sender<Event>,
    heard: Receiver<Transcript>,
    live: Option<i32>,
    target: Option<i32>,
    replacements: &[Replacement],
    model: &str,
    cancelled: &AtomicBool,
) -> (Option<String>, Option<Vec<Entry>>) {
    let stopped = || cancelled.load(Ordering::Relaxed);
    let mut typed = Typed {
        target: live,
        text: String::new(),
        input: keys::OTHER_INPUT.load(Ordering::Relaxed),
    };
    let transcript = loop {
        // Looked at often, so Escape takes the words back at once instead of when the model is done.
        match heard.recv_timeout(Duration::from_millis(50)) {
            Ok(transcript) if !transcript.partial => break transcript,
            Ok(transcript) if !stopped() => typed.set(&transcript.text),
            Ok(_) | Err(RecvTimeoutError::Timeout) => {
                if stopped() {
                    typed.set("");
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                typed.set("");
                return (Some("Transcription failed. Try again.".into()), None);
            }
        }
    };
    // What ends a dictation without a transcript also takes back the words typed so far.
    let problem = if stopped() {
        Some(None)
    } else if transcript.samples < engine::SAMPLE_RATE as usize / 5 {
        Some(Some(
            "Recording was too short. Hold the key a little longer.".into(),
        ))
    } else if transcript.text.is_empty() {
        Some(Some(NO_SPEECH.into()))
    } else {
        None
    };
    if let Some(notice) = problem {
        typed.set("");
        return (notice, None);
    }
    let text = replacements::apply(replacements, &transcript.text);
    let _ = events.send(Event::Pasting);
    let duration = transcript.samples as f64 / engine::SAMPLE_RATE as f64;
    // A transcript that cannot be saved is still pasted, and stays on the clipboard.
    let (history, notice) =
        match history::append(Entry::new(transcript.text, text.clone(), model, duration)) {
            Ok(entries) => (Some(entries), None),
            Err(error) => (None, Some(error)),
        };
    // Escape may have come while the history was written.
    if stopped() {
        typed.set("");
        return (notice, history);
    }
    typed.set(&text);
    match (live, typed.target) {
        // Typed to the end.
        (Some(_), Some(_)) => {}
        // Blah let go of the typed words part way, so the whole text waits on the clipboard.
        (Some(_), None) => drop(platform::copy(&text)),
        (None, _) => drop(clipboard.paste(&text, target, cancelled)),
    }
    (notice, history)
}

#[cfg(test)]
mod tests {
    use super::change;

    #[test]
    fn a_correction_erases_only_what_changed() {
        assert_eq!(change("", "Meet me"), (0, "Meet me"));
        assert_eq!(change("Meet me at sex", "Meet me at six."), (2, "ix."));
        assert_eq!(change("Привет мир", "Привет, мир"), (4, ", мир"));
        assert_eq!(change("Meet me...", "Meet me"), (3, ""));
    }
}
