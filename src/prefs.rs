//! Settings the person chooses, saved as JSON in the app's data folder.

use crate::platform;
use crate::replacements::Replacement;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// `~/Library/Application Support/Blah` on macOS and `%APPDATA%\Blah` on Windows.
/// `RUNE_DIRS_ROOT` moves it for isolated runs.
pub fn data_dir() -> PathBuf {
    rune::dirs::AppDirs::new("Blah")
        .map(|dirs| dirs.data().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The key held to dictate: the system's code for the key and the name shown for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DictationKey {
    pub code: u16,
    pub label: String,
    #[serde(default = "default_assigned")]
    pub assigned: bool,
    /// Hold to record by default; when true, press once to start and again to stop.
    #[serde(default)]
    pub toggle: bool,
    /// Additional keys in a chord. An empty list keeps the old single-key JSON format;
    /// `code` is always the first key for both old and new preferences.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<u16>,
}

impl DictationKey {
    /// The key Blah starts with: Globe on a Mac, Right Ctrl on Windows.
    pub fn standard() -> Self {
        let (code, label) = platform::DEFAULT_KEY;
        Self {
            code,
            label: label.into(),
            assigned: true,
            toggle: false,
            codes: Vec::new(),
        }
    }

    pub fn single(code: u16, label: impl Into<String>) -> Self {
        Self {
            code,
            label: label.into(),
            assigned: true,
            toggle: false,
            codes: Vec::new(),
        }
    }

    /// Returns all physical keys in this binding, including the legacy `code` field.
    pub fn code_list(&self) -> Vec<u16> {
        if !self.assigned {
            Vec::new()
        } else if self.codes.is_empty() {
            vec![self.code]
        } else {
            self.codes.clone()
        }
    }

    /// Builds a binding from the order in which the keys were pressed.
    pub fn from_codes(codes: Vec<u16>, labels: Vec<String>) -> Self {
        if codes.is_empty() {
            return Self::unassigned();
        }
        let mut codes = codes;
        codes.dedup();
        let labels = labels.into_iter().take(codes.len()).collect::<Vec<_>>();
        let code = codes.first().copied().unwrap_or(platform::DEFAULT_KEY.0);
        let label = if labels.is_empty() {
            format!("Key {code}")
        } else {
            labels.join(" + ")
        };
        let codes = (codes.len() > 1).then_some(codes).unwrap_or_default();
        Self {
            code,
            label,
            assigned: true,
            toggle: false,
            codes,
        }
    }

    pub fn unassigned() -> Self {
        Self {
            assigned: false,
            label: "Not assigned".into(),
            ..Self::standard()
        }
    }

    /// Normalizes a file written by an older version or by a hand edit.
    pub fn normalize(&mut self) {
        if self.codes.is_empty() {
            return;
        }
        // Zero is a real physical key code on macOS (A).
        self.codes.dedup();
        if let Some(&first) = self.codes.first() {
            self.code = first;
        }
        if self.codes.len() <= 1 {
            self.codes.clear();
        }
    }
}

fn default_assigned() -> bool {
    true
}

/// A microphone by its system ID, which stays the same across reconnects and restarts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Microphone {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndicatorStyle {
    Notch,
    Drop,
    /// Also what a style this version no longer has turns into, so the rest of the settings
    /// file still loads.
    #[serde(other)]
    Bars,
}

impl IndicatorStyle {
    pub const ALL: [(IndicatorStyle, &str); 3] = [
        (IndicatorStyle::Bars, "Bars"),
        (IndicatorStyle::Notch, "Notch"),
        (IndicatorStyle::Drop, "Drop"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DropColor {
    Sunset,
    Emerald,
    #[serde(other)]
    Sky,
}

impl DropColor {
    pub const ALL: [(DropColor, &str); 3] = [
        (DropColor::Sky, "Sky"),
        (DropColor::Sunset, "Sunset"),
        (DropColor::Emerald, "Emerald"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndicatorAnimation {
    None,
    Fade,
    #[serde(other)]
    Zoom,
}

impl IndicatorAnimation {
    pub const ALL: [(IndicatorAnimation, &str); 3] = [
        (IndicatorAnimation::None, "None"),
        (IndicatorAnimation::Fade, "Fade"),
        (IndicatorAnimation::Zoom, "Zoom"),
    ];
}

/// A system sound. The names are the macOS ones; Windows plays four of its own in their place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sound {
    Off,
    Pop,
    Tink,
    Bottle,
    Frog,
}

impl Sound {
    pub const ALL: [Sound; 5] = [
        Sound::Off,
        Sound::Pop,
        Sound::Tink,
        Sound::Bottle,
        Sound::Frog,
    ];

    /// The name shown, which is also the sound's file name in the system's folder of sounds.
    pub fn name(self) -> &'static str {
        let windows = cfg!(windows);
        match self {
            Sound::Off => "Off",
            Sound::Pop if windows => "Speech On",
            Sound::Tink if windows => "Speech Off",
            Sound::Bottle if windows => "Speech Sleep",
            Sound::Frog if windows => "Ding",
            Sound::Pop => "Pop",
            Sound::Tink => "Tink",
            Sound::Bottle => "Bottle",
            Sound::Frog => "Frog",
        }
    }
}

pub const BARS_WIDTH_RANGE: std::ops::RangeInclusive<f32> = 72.0..=220.0;
pub const BARS_HEIGHT_RANGE: std::ops::RangeInclusive<f32> = 22.0..=52.0;
pub const DEFAULT_BARS_WIDTH: f32 = 116.0;
pub const DEFAULT_BARS_HEIGHT: f32 = 34.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub key: DictationKey,
    pub alternate_key: Option<DictationKey>,
    /// Further bindings; the original fields remain compatible with existing settings.
    pub extra_keys: Vec<DictationKey>,
    /// Play the start and stop cue when the dictation binding is pressed and released.
    #[serde(default = "default_key_sounds")]
    pub key_sounds: bool,
    /// Priority order. Dictation uses the first one that is connected.
    pub microphones: Vec<Microphone>,
    /// A model ID from `models::CATALOG`.
    pub model: String,
    /// The model's language codes the person speaks, at least one. With several, the model
    /// picks for each sentence, which costs that many times the work.
    pub languages: Vec<String>,
    pub replacements: Vec<Replacement>,
    pub indicator: IndicatorStyle,
    pub indicator_animation: IndicatorAnimation,
    pub drop_color: DropColor,
    pub bars_width: f32,
    pub bars_height: f32,
    /// Where the bars float on the display: 0 is top left, 4 the center, 8 bottom right.
    #[serde(alias = "orb_position")]
    pub position: u8,
    pub start_sound: Sound,
    pub stop_sound: Sound,
    pub start_volume: f32,
    pub stop_volume: f32,
    /// Type the words into the app in front while the person speaks, instead of pasting the
    /// transcript when they finish.
    pub live: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            key: DictationKey::standard(),
            alternate_key: None,
            extra_keys: Vec::new(),
            key_sounds: false,
            microphones: Vec::new(),
            model: "en-ru-uk".into(),
            languages: vec!["en".into()],
            replacements: Vec::new(),
            indicator: IndicatorStyle::Bars,
            indicator_animation: IndicatorAnimation::Zoom,
            drop_color: DropColor::Sky,
            bars_width: DEFAULT_BARS_WIDTH,
            bars_height: DEFAULT_BARS_HEIGHT,
            position: 7,
            start_sound: Sound::Pop,
            stop_sound: Sound::Tink,
            start_volume: 0.3,
            stop_volume: 0.3,
            live: false,
        }
    }
}

impl Prefs {
    pub fn bindings(&self) -> impl Iterator<Item = &DictationKey> {
        std::iter::once(&self.key)
            .chain(self.alternate_key.iter())
            .chain(self.extra_keys.iter())
    }

    pub fn binding(&self, index: usize) -> Option<&DictationKey> {
        self.bindings().nth(index)
    }

    pub fn binding_mut(&mut self, index: usize) -> Option<&mut DictationKey> {
        std::iter::once(&mut self.key)
            .chain(self.alternate_key.iter_mut())
            .chain(self.extra_keys.iter_mut())
            .nth(index)
    }

    pub fn add_binding(&mut self) {
        if self.alternate_key.is_none() && self.extra_keys.is_empty() {
            self.alternate_key = Some(DictationKey::unassigned());
        } else {
            self.extra_keys.push(DictationKey::unassigned());
        }
    }

    pub fn remove_binding(&mut self, index: usize) {
        let mut bindings: Vec<_> = self.bindings().cloned().collect();
        if index >= bindings.len() {
            return;
        }
        bindings.remove(index);
        let mut bindings = bindings.into_iter();
        self.key = bindings.next().unwrap_or_else(DictationKey::unassigned);
        self.alternate_key = bindings.next();
        self.extra_keys = bindings.collect();
    }

    fn path() -> PathBuf {
        data_dir().join("preferences.json")
    }

    pub fn load() -> Self {
        let mut prefs = match std::fs::read(Self::path())
            .map(|data| serde_json::from_slice::<Prefs>(&data))
        {
            Ok(Ok(prefs)) => prefs,
            Ok(Err(_)) => {
                // A file that cannot be read as settings is set aside, not written over.
                let _ = std::fs::rename(Self::path(), Self::path().with_extension("invalid.json"));
                Prefs::default()
            }
            Err(_) => Prefs::default(),
        };
        prefs.key.normalize();
        if let Some(key) = &mut prefs.alternate_key {
            key.normalize();
        }
        for key in &mut prefs.extra_keys {
            key.normalize();
        }
        prefs.position = prefs.position.min(8);
        prefs.start_volume = prefs.start_volume.clamp(0.0, 1.0);
        prefs.stop_volume = prefs.stop_volume.clamp(0.0, 1.0);
        prefs.bars_width = prefs
            .bars_width
            .clamp(*BARS_WIDTH_RANGE.start(), *BARS_WIDTH_RANGE.end());
        prefs.bars_height = prefs
            .bars_height
            .clamp(*BARS_HEIGHT_RANGE.start(), *BARS_HEIGHT_RANGE.end());
        prefs
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(data_dir())?;
            // Written beside the file and renamed, so a crash never leaves half a file.
            let temporary = path.with_extension("json.tmp");
            std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(&temporary, &path)
        };
        write().map_err(|error| format!("Could not save settings. {error}"))
    }
}

fn default_key_sounds() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbitrary_binding_slots_survive_save_load_and_removal_with_their_modes() {
        let mut prefs = Prefs::default();
        prefs.key.toggle = true;
        for _ in 0..4 {
            prefs.add_binding();
        }
        assert_eq!(prefs.bindings().count(), 5);
        assert!(prefs.binding(4).unwrap().code_list().is_empty());
        let mut third = DictationKey::single(120, "F9");
        third.toggle = true;
        *prefs.binding_mut(2).unwrap() = third;
        let mut loaded: Prefs =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(loaded.bindings().count(), 5);
        assert!(loaded.binding(2).unwrap().toggle);
        assert_eq!(loaded.binding(2).unwrap().code_list(), vec![120]);
        loaded.remove_binding(0);
        assert_eq!(loaded.bindings().count(), 4);
        assert_eq!(loaded.binding(1).unwrap().code_list(), vec![120]);
        assert!(loaded.binding(1).unwrap().toggle);
        loaded.remove_binding(0);
        assert_eq!(loaded.key.code_list(), vec![120]);
        assert!(loaded.key.toggle);
    }

    #[test]
    fn removing_the_last_binding_leaves_an_inactive_editor_slot() {
        let mut prefs = Prefs::default();
        prefs.remove_binding(0);
        assert_eq!(prefs.bindings().count(), 1);
        assert!(!prefs.key.assigned);
        assert!(prefs.key.code_list().is_empty());
        let legacy: DictationKey =
            serde_json::from_str(r#"{"code":163,"label":"Right Ctrl","toggle":true}"#).unwrap();
        assert!(legacy.assigned);
        assert!(legacy.toggle);
    }

    #[test]
    fn a_style_that_no_longer_exists_does_not_reset_the_other_settings() {
        let prefs: Prefs = serde_json::from_str(r#"{"indicator":"orb","orb_position":2,"model":"fr-de","key":{"code":80,"label":"F19"}}"#).unwrap();
        assert_eq!(
            (
                prefs.indicator,
                prefs.indicator_animation,
                prefs.position,
                prefs.model.as_str(),
                prefs.key.code
            ),
            (
                IndicatorStyle::Bars,
                IndicatorAnimation::Zoom,
                2,
                "fr-de",
                80
            )
        );
        assert!(!prefs.key_sounds);
        assert_eq!(
            serde_json::to_value(IndicatorStyle::Notch).unwrap(),
            "notch"
        );
        assert_eq!(
            serde_json::to_value(IndicatorAnimation::Fade).unwrap(),
            "fade"
        );
    }

    #[test]
    fn unknown_indicator_animation_falls_back_to_zoom() {
        let prefs: Prefs = serde_json::from_str(r#"{"indicator_animation":"bounce"}"#).unwrap();
        assert_eq!(prefs.indicator_animation, IndicatorAnimation::Zoom);
    }

    #[test]
    fn a_chord_round_trips_and_old_single_key_stays_compatible() {
        let mut key = DictationKey::from_codes(vec![162, 120], vec!["Ctrl".into(), "F9".into()]);
        key.toggle = true;
        let encoded = serde_json::to_string(&key).unwrap();
        assert!(encoded.contains("\"codes\""));
        let decoded: DictationKey = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.code_list(), vec![162, 120]);
        assert!(decoded.toggle);

        let old: DictationKey = serde_json::from_str(r#"{"code":120,"label":"F9"}"#).unwrap();
        assert_eq!(old.code_list(), vec![120]);
        assert!(!old.toggle);
    }

    #[test]
    fn loading_a_chord_preserves_macos_a_keycode_zero_in_either_position() {
        for codes in [vec![55, 0], vec![0, 55]] {
            let key = DictationKey::from_codes(codes.clone(), vec!["Command".into(), "A".into()]);
            let encoded = serde_json::to_string(&key).unwrap();
            let mut loaded: DictationKey = serde_json::from_str(&encoded).unwrap();
            loaded.normalize();
            assert_eq!(loaded.code_list(), codes);
        }
    }
}
