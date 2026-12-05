//! The keyboard's native half. Kotlin records the audio and edits the text; this side runs
//! Blah's own engine and model downloads, compiled in from the desktop app's source files.

#[allow(dead_code)]
#[path = "../../../src/engine.rs"]
mod engine;
#[allow(dead_code)]
#[path = "../../../src/models.rs"]
mod models;

/// What `models` asks the desktop app for: the folder its files live in. Kotlin sets it once.
mod prefs {
    use std::path::PathBuf;
    use std::sync::OnceLock;

    pub static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

    pub fn data_dir() -> PathBuf {
        DATA_DIR.get().cloned().unwrap_or_default()
    }
}

use jni::JNIEnv;
use jni::objects::{JClass, JFloatArray, JObject, JObjectArray, JString, JValue};
use jni::sys::{jint, jlong, jstring};
use serde_json::json;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

/// The pack in use. It stays loaded between recordings, since loading takes a moment.
static ENGINE: Mutex<Option<Arc<engine::Engine>>> = Mutex::new(None);

struct Recording {
    audio: Sender<Vec<f32>>,
    transcript: Receiver<engine::Transcript>,
}

fn string(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(Into::into).unwrap_or_default()
}

fn java(env: &mut JNIEnv, value: &str) -> jstring {
    env.new_string(value).map(JString::into_raw).unwrap_or(std::ptr::null_mut())
}

/// Null when it worked, or the error to show.
fn outcome(env: &mut JNIEnv, result: Result<(), String>) -> jstring {
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => java(env, &error),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_init(mut env: JNIEnv, _: JClass, folder: JString) {
    let _ = prefs::DATA_DIR.set(string(&mut env, &folder).into());
}

/// The packs, as JSON.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_catalog(mut env: JNIEnv, _: JClass) -> jstring {
    let installed = models::installed();
    let packs: Vec<_> = models::CATALOG
        .iter()
        .map(|pack| {
            json!({
                "id": pack.id,
                "name": pack.name,
                "bytes": pack.bytes,
                "installed": installed.contains(&pack.id),
                "languages": pack.languages,
                "defaultLanguage": pack.default_language,
            })
        })
        .collect();
    java(&mut env, &serde_json::Value::from(packs).to_string())
}

/// Downloads a pack on the calling thread. `listener.update(fraction)` returns false to cancel.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_download(mut env: JNIEnv, _: JClass, id: JString, listener: JObject) -> jstring {
    let id = string(&mut env, &id);
    let Some(pack) = models::pack(&id) else {
        return java(&mut env, "Unknown model");
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let env = RefCell::new(env);
    let result = models::download(pack, &cancel, |fraction| {
        let mut env = env.borrow_mut();
        let keep_going = env.call_method(&listener, "update", "(F)Z", &[JValue::Float(fraction)]).and_then(|value| value.z()).unwrap_or(false);
        if !keep_going {
            cancel.store(true, Ordering::Relaxed);
        }
    });
    outcome(&mut env.borrow_mut(), result)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_delete(mut env: JNIEnv, _: JClass, id: JString) {
    let id = string(&mut env, &id);
    let mut engine = ENGINE.lock().unwrap();
    if engine.as_ref().is_some_and(|engine| engine.id == id) {
        *engine = None;
    }
    let _ = std::fs::remove_file(models::model_path(&id));
}

/// Loads a pack, unless it is the one already loaded.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_load(mut env: JNIEnv, _: JClass, id: JString) -> jstring {
    let id = string(&mut env, &id);
    let mut engine = ENGINE.lock().unwrap();
    if engine.as_ref().is_some_and(|engine| engine.id == id) {
        return std::ptr::null_mut();
    }
    // Free the old pack first, so two are never in memory at once.
    *engine = None;
    let result = engine::load(&id).map(|loaded| *engine = Some(loaded));
    outcome(&mut env, result)
}

/// Starts a recording with the loaded pack. Returns 0 when none is loaded.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_start(mut env: JNIEnv, _: JClass, languages: JObjectArray) -> jlong {
    let Some(engine) = ENGINE.lock().unwrap().clone() else {
        return 0;
    };
    let mut codes = Vec::new();
    for index in 0..env.get_array_length(&languages).unwrap_or(0) {
        if let Ok(code) = env.get_object_array_element(&languages, index) {
            codes.push(string(&mut env, &JString::from(code)));
        }
    }
    let (audio, transcript) = engine::transcribe(engine, codes, true);
    Box::into_raw(Box::new(Recording { audio, transcript })) as jlong
}

/// Hands over the next `count` samples. Returns the words so far when they changed, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_push(mut env: JNIEnv, _: JClass, recording: jlong, pcm: JFloatArray, count: jint) -> jstring {
    let recording = unsafe { &*(recording as *const Recording) };
    let mut block = vec![0.0; count as usize];
    let _ = env.get_float_array_region(&pcm, 0, &mut block);
    let _ = recording.audio.send(block);
    match recording.transcript.try_iter().last() {
        Some(partial) => java(&mut env, &partial.text),
        None => std::ptr::null_mut(),
    }
}

/// Ends a recording and returns its transcript. The handle is invalid afterwards.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kopenkinda_blah_Native_finish(mut env: JNIEnv, _: JClass, recording: jlong) -> jstring {
    let Recording { audio, transcript } = *unsafe { Box::from_raw(recording as *mut Recording) };
    drop(audio);
    let text = transcript.iter().find(|transcript| !transcript.partial).map(|transcript| transcript.text).unwrap_or_default();
    java(&mut env, &text)
}
