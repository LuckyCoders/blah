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
            toggle: false,
            codes: Vec::new(),
        }
    }

    pub fn single(code: u16, label: impl Into<String>) -> Self {
        Self {
            code,
            label: label.into(),
            toggle: false,
            codes: Vec::new(),
        }
    }

    /// Returns all physical keys in this binding, including the legacy `code` field.
    pub fn code_list(&self) -> Vec<u16> {
        if self.codes.is_empty() {
            vec![self.code]
        } else {
            self.codes.clone()
        }
    }

    /// Builds a binding from the order in which the keys were pressed.
    pub fn from_codes(codes: Vec<u16>, labels: Vec<String>) -> Self {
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
            toggle: false,
            codes,
        }
    }

    /// Normalizes a file written by an older version or by a hand edit.
    pub fn normalize(&mut self) {
        if self.codes.is_empty() {
            return;
        }
        self.codes.retain(|code| *code != 0);
        self.codes.dedup();
        if let Some(&first) = self.codes.first() {
            self.code = first;
        }
        if self.codes.len() <= 1 {
            self.codes.clear();
        }
    }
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
}
