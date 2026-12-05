//! Settings the person chooses, saved as JSON in the app's data folder.

use crate::platform;
use crate::replacements::Replacement;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// `~/Library/Application Support/Blah` on macOS and `%APPDATA%\Blah` on Windows.
/// `RUNE_DIRS_ROOT` moves it for isolated runs.
pub fn data_dir() -> PathBuf {
    rune::dirs::AppDirs::new("Blah").map(|dirs| dirs.data().to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
}

/// The key held to dictate: the system's code for the key and the name shown for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DictationKey {
    pub code: u16,
    pub label: String,
}

impl DictationKey {
    /// The key Blah starts with: Globe on a Mac, Right Ctrl on Windows.
    pub fn standard() -> Self {
        let (code, label) = platform::DEFAULT_KEY;
        Self { code, label: label.into() }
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
    pub const ALL: [(IndicatorStyle, &str); 3] = [(IndicatorStyle::Bars, "Bars"), (IndicatorStyle::Notch, "Notch"), (IndicatorStyle::Drop, "Drop")];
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
    pub const ALL: [(DropColor, &str); 3] = [(DropColor::Sky, "Sky"), (DropColor::Sunset, "Sunset"), (DropColor::Emerald, "Emerald")];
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
    pub const ALL: [(IndicatorAnimation, &str); 3] = [(IndicatorAnimation::None, "None"), (IndicatorAnimation::Fade, "Fade"), (IndicatorAnimation::Zoom, "Zoom")];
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
    pub const ALL: [Sound; 5] = [Sound::Off, Sound::Pop, Sound::Tink, Sound::Bottle, Sound::Frog];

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
            start_sound: Sound::Off,
            stop_sound: Sound::Off,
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
        let mut prefs = match std::fs::read(Self::path()).map(|data| serde_json::from_slice::<Prefs>(&data)) {
            Ok(Ok(prefs)) => prefs,
            Ok(Err(_)) => {
                // A file that cannot be read as settings is set aside, not written over.
                let _ = std::fs::rename(Self::path(), Self::path().with_extension("invalid.json"));
                Prefs::default()
            }
            Err(_) => Prefs::default(),
        };
        prefs.position = prefs.position.min(8);
        prefs.start_volume = prefs.start_volume.clamp(0.0, 1.0);
        prefs.stop_volume = prefs.stop_volume.clamp(0.0, 1.0);
        prefs.bars_width = prefs.bars_width.clamp(*BARS_WIDTH_RANGE.start(), *BARS_WIDTH_RANGE.end());
        prefs.bars_height = prefs.bars_height.clamp(*BARS_HEIGHT_RANGE.start(), *BARS_HEIGHT_RANGE.end());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_style_that_no_longer_exists_does_not_reset_the_other_settings() {
        let prefs: Prefs = serde_json::from_str(r#"{"indicator":"orb","orb_position":2,"model":"fr-de","key":{"code":80,"label":"F19"}}"#).unwrap();
        assert_eq!(
            (prefs.indicator, prefs.indicator_animation, prefs.position, prefs.model.as_str(), prefs.key.code),
            (IndicatorStyle::Bars, IndicatorAnimation::Zoom, 2, "fr-de", 80)
        );
        assert_eq!(serde_json::to_value(IndicatorStyle::Notch).unwrap(), "notch");
        assert_eq!(serde_json::to_value(IndicatorAnimation::Fade).unwrap(), "fade");
    }

    #[test]
    fn unknown_indicator_animation_falls_back_to_zoom() {
        let prefs: Prefs = serde_json::from_str(r#"{"indicator_animation":"bounce"}"#).unwrap();
        assert_eq!(prefs.indicator_animation, IndicatorAnimation::Zoom);
    }
}
