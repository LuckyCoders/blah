//! The speech models Blah can use: Telegram's Zipformer2 packs, run by tinyasr. Each pack is a
//! small model for a few related languages. The files are downloaded from the tinyasr
//! repository at the revision the app builds its engine from, so the format always matches.

use crate::prefs::data_dir;
use flate2::read::GzDecoder;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const SOURCE: &str = "https://raw.githubusercontent.com/dkaraush/tinyasr/5144cc9dc6251fc6f451d59f3431e1664ab07fc3/models";
pub const DETAILS: &str = "https://github.com/dkaraush/tinyasr#models";
/// Silero VAD, which every pack needs to tell speech from silence.
const VAD: &str = "silero_vad.onnx";
const VAD_BYTES: u64 = 1_936_861;

pub struct Pack {
    pub id: &'static str,
    pub name: &'static str,
    /// Language codes as the model names them, with the name shown for each.
    pub languages: &'static [(&'static str, &'static str)],
    /// The language chosen when the pack is first used.
    pub default_language: &'static str,
    /// Size of the download.
    pub bytes: u64,
}

pub const CATALOG: &[Pack] = &[
    Pack { id: "en-ru-uk", name: "English, Russian, Ukrainian", languages: &[("en", "English"), ("ru", "Russian"), ("uk", "Ukrainian")], default_language: "en", bytes: 33_400_935 },
    Pack { id: "en-es-it-pt", name: "Spanish, Italian, Portuguese", languages: &[("en", "English"), ("es", "Spanish"), ("it", "Italian"), ("pt", "Portuguese")], default_language: "es", bytes: 32_201_841 },
    Pack { id: "fr-de", name: "French, German", languages: &[("fr", "French"), ("de", "German")], default_language: "fr", bytes: 32_274_593 },
    Pack { id: "tr-az", name: "Turkish, Azerbaijani", languages: &[("tr", "Turkish"), ("az", "Azerbaijani")], default_language: "tr", bytes: 31_313_514 },
    Pack { id: "id-ms", name: "Indonesian, Malay", languages: &[("id", "Indonesian"), ("ms", "Malay")], default_language: "id", bytes: 31_307_751 },
    Pack {
        id: "hi-mr-ur",
        name: "Hindi, Marathi, Urdu",
        languages: &[("hi", "Hindi"), ("hi-Deva", "Hindi (Devanagari only)"), ("mr", "Marathi"), ("mr-Deva", "Marathi (Devanagari only)"), ("ur", "Urdu")],
        default_language: "hi",
        bytes: 31_845_599,
    },
    Pack {
        id: "ar",
        name: "Arabic",
        languages: &[
            ("ar", "Arabic"),
            ("ar-EG", "Arabic (Egypt)"),
            ("ar-Levantine", "Arabic (Levantine)"),
            ("ar-Gulf", "Arabic (Gulf)"),
            ("ar-IQ", "Arabic (Iraq)"),
            ("ar-MA", "Arabic (Morocco)"),
            ("ar-DZ", "Arabic (Algeria)"),
            ("ar-TN", "Arabic (Tunisia)"),
            ("ar-LY", "Arabic (Libya)"),
            ("ar-SD", "Arabic (Sudan)"),
            ("ar-YE", "Arabic (Yemen)"),
            ("ar-MR", "Arabic (Mauritania)"),
        ],
        default_language: "ar",
        bytes: 31_288_207,
    },
    Pack { id: "en-fa", name: "Persian", languages: &[("en", "English"), ("fa", "Persian")], default_language: "fa", bytes: 30_111_631 },
    Pack {
        id: "uz",
        name: "Uzbek",
        languages: &[("en", "English"), ("uz-Latn", "Uzbek (Latin)"), ("uz-Latin-Russian", "Uzbek (Latin, with Russian)"), ("uz-Cyrl", "Uzbek (Cyrillic)")],
        default_language: "uz-Latn",
        bytes: 34_192_850,
    },
    Pack { id: "zh", name: "Chinese", languages: &[("zh-Hans", "Chinese (Simplified)"), ("zh-Hant", "Chinese (Traditional)")], default_language: "zh-Hans", bytes: 37_248_441 },
    Pack { id: "en-km", name: "Khmer", languages: &[("en", "English"), ("km", "Khmer")], default_language: "km", bytes: 30_127_841 },
];

pub fn pack(id: &str) -> Option<&'static Pack> {
    CATALOG.iter().find(|pack| pack.id == id)
}

impl Pack {
    /// The language names, such as "English, Russian, Ukrainian".
    pub fn language_names(&self) -> String {
        self.languages.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
    }

    pub fn speaks(&self, language: &str) -> bool {
        self.languages.iter().any(|(code, _)| base(code) == language)
    }
}

/// "ar-EG" and "ar" are both Arabic when browsing by language.
fn base(code: &str) -> &str {
    code.split('-').next().unwrap_or(code)
}

/// Every language some pack speaks, as (code, name), sorted by name.
pub fn browse_languages() -> Vec<(&'static str, &'static str)> {
    let mut languages: Vec<(&str, &str)> = Vec::new();
    for pack in CATALOG {
        for &(code, name) in pack.languages {
            if !languages.iter().any(|(known, _)| *known == base(code)) {
                languages.push((base(code), name.split(" (").next().unwrap_or(name)));
            }
        }
    }
    languages.sort_by_key(|(_, name)| *name);
    languages
}

pub fn directory() -> PathBuf {
    data_dir().join("Models")
}

pub fn model_path(id: &str) -> PathBuf {
    directory().join(format!("{id}.tzf"))
}

pub fn vad_path() -> PathBuf {
    directory().join(VAD)
}

/// The packs whose files are on disk.
pub fn installed() -> Vec<&'static str> {
    if !vad_path().is_file() {
        return Vec::new();
    }
    CATALOG.iter().filter(|pack| model_path(pack.id).is_file()).map(|pack| pack.id).collect()
}

/// Downloads a pack, and the voice detector if it is missing. `progress` hears a fraction
/// from 0 to 1. Setting `cancel` stops it. Files appear under their final names only when
/// complete.
pub fn download(pack: &Pack, cancel: &Arc<AtomicBool>, progress: impl Fn(f32)) -> Result<(), String> {
    std::fs::create_dir_all(directory()).map_err(|error| format!("Could not create the models folder. {error}"))?;
    let need_vad = !vad_path().is_file();
    let total = pack.bytes + if need_vad { VAD_BYTES } else { 0 };
    let mut done = 0;
    let mut fetch = |name: &str, to: PathBuf| -> Result<(), String> {
        let failed = |error: &dyn std::fmt::Display| format!("Could not download {name}. {error}");
        let response = ureq::get(format!("{SOURCE}/{name}.gz")).call().map_err(|error| failed(&error))?;
        let mut body = Counted { inner: response.into_body().into_reader(), read: 0 };
        let temporary = to.with_extension("download");
        let result = (|| -> std::io::Result<bool> {
            let mut file = std::fs::File::create(&temporary)?;
            let mut unzipped = GzDecoder::new(&mut body);
            let mut buffer = vec![0u8; 256 * 1024];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(false);
                }
                let count = unzipped.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                file.write_all(&buffer[..count])?;
                progress(((done + unzipped.get_ref().read) as f32 / total as f32).min(1.0));
            }
            file.sync_all()?;
            Ok(true)
        })();
        done += body.read;
        match result {
            Ok(true) => std::fs::rename(&temporary, &to).map_err(|error| failed(&error)),
            Ok(false) => {
                let _ = std::fs::remove_file(&temporary);
                Err("Cancelled".into())
            }
            Err(error) => {
                let _ = std::fs::remove_file(&temporary);
                Err(failed(&error))
            }
        }
    };
    if need_vad {
        fetch(VAD, vad_path())?;
    }
    fetch(&format!("{}.tzf", pack.id), model_path(pack.id))
}

/// Counts the compressed bytes read, which is what the download size measures.
struct Counted<R> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.read += count as u64;
        Ok(count)
    }
}
