//! Speech recognition with tinyasr. A recording is transcribed while the person speaks, so
//! releasing the key only has to finish the last sentence.

use crate::models;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use tinyasr::{Event, Files, Models, Options, Session, Word};

pub const SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

/// A loaded pack. Read-only, so recordings that overlap share it.
pub struct Engine {
    pub id: String,
    models: Models,
}

pub fn load(id: &str) -> Result<Arc<Engine>, String> {
    let read = |path: std::path::PathBuf| std::fs::read(&path).map_err(|error| format!("Could not read {}. {error}", path.display()));
    let (asr, vad) = (read(models::model_path(id))?, read(models::vad_path())?);
    let mut models = Models::load(Files { asr: &asr, vad: &vad }).map_err(|error| format!("Could not load the {id} model: {error}. Download it again in Models."))?;
    // The bigger steps of each pass split across four cores.
    models.set_threads(4);
    Ok(Arc::new(Engine { id: id.to_owned(), models }))
}

pub struct Transcript {
    pub text: String,
    /// Samples heard, at 16 kHz.
    pub samples: usize,
}

/// Starts transcribing a recording. Send it audio as it arrives; dropping every sender ends
/// the recording, and the transcript then arrives on the receiver.
pub fn transcribe(engine: Arc<Engine>, languages: Vec<String>) -> (Sender<Vec<f32>>, Receiver<Transcript>) {
    let (audio, heard) = channel::<Vec<f32>>();
    let (done, transcript) = channel();
    std::thread::spawn(move || {
        let languages: Vec<&str> = languages.iter().map(String::as_str).collect();
        let started = std::time::Instant::now();
        let options = Options { clock: Some(Box::new(move || started.elapsed().as_secs_f64())), ..Options::default() };
        let mut session = Session::new(&engine.models, &languages, options);
        let mut words = Vec::new();
        let mut samples = 0;
        let mut keep = |events: Vec<Event>| {
            for event in events {
                if let Event::Commit(committed) = event {
                    words.extend(committed);
                }
            }
        };
        for block in heard {
            samples += block.len();
            keep(session.push(&block));
        }
        keep(session.finish());
        let _ = done.send(Transcript { text: join(&words), samples });
    });
    (audio, transcript)
}

fn join(words: &[Word]) -> String {
    let mut text = String::new();
    for word in words {
        // Khmer syllables and Chinese characters arrive as separate words written without spaces.
        if !word.join && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}
