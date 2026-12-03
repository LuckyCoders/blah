//! Past dictations, one JSON object per line in `history.jsonl`. People edit the file by hand,
//! so every append reads it again instead of trusting a list in memory.

use crate::prefs::data_dir;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::PathBuf;

pub const LIMIT: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// UTC, as `2026-12-03T03:19:49Z`.
    pub created_at: String,
    /// The transcript before replacements.
    pub raw_text: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech_model: Option<String>,
    /// Seconds of audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
}

impl Entry {
    pub fn new(raw_text: String, text: String, speech_model: &str, duration: f64) -> Self {
        Self { created_at: now(), raw_text, text, speech_model: Some(speech_model.to_owned()), duration: Some(duration) }
    }

    /// The local date and time, such as `Dec 3, 2026 at 04:19`.
    pub fn when(&self) -> String {
        local_time(&self.created_at).unwrap_or_else(|| self.created_at.clone())
    }
}

pub fn path() -> PathBuf {
    data_dir().join("history.jsonl")
}

pub fn load() -> Result<Vec<Entry>, String> {
    let data = match std::fs::read_to_string(path()) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("Could not read transcript history. {error}")),
    };
    parse(&data)
}

fn parse(data: &str) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for (index, line) in data.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let entry = serde_json::from_str(line)
            .map_err(|_| format!("History line {} is invalid. Fix that line in history.jsonl; the file has not been changed.", index + 1))?;
        entries.push(entry);
    }
    Ok(entries)
}

/// Adds `entry` and returns the history as written.
pub fn append(entry: Entry) -> Result<Vec<Entry>, String> {
    let mut entries = load()?;
    entries.push(entry);
    let mut write = || -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir())?;
        if entries.len() > LIMIT {
            entries.drain(..entries.len() - LIMIT);
            // The oldest entries go in one rename, so the file is never half written.
            let temporary = path().with_extension("jsonl.tmp");
            let mut file = std::fs::File::create(&temporary)?;
            for entry in &entries {
                writeln!(file, "{}", serde_json::to_string(entry)?)?;
            }
            file.sync_all()?;
            return std::fs::rename(&temporary, path());
        }
        let existing = std::fs::read(path()).unwrap_or_default();
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path())?;
        if existing.last().is_some_and(|&byte| byte != b'\n') {
            file.write_all(b"\n")?;
        }
        writeln!(file, "{}", serde_json::to_string(entries.last().expect("just pushed"))?)?;
        file.sync_all()
    };
    write().map_err(|error| format!("Could not save this transcript to history. {error}"))?;
    Ok(entries)
}

fn now() -> String {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_secs() as libc::time_t);
    // SAFETY: gmtime_r and strftime write only into the buffers passed to them.
    unsafe {
        let mut parts: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&seconds, &mut parts);
        format_time(&parts, c"%Y-%m-%dT%H:%M:%SZ")
    }
}

fn local_time(iso: &str) -> Option<String> {
    let numbers: Vec<i32> = iso.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).take(6).map(|part| part.parse().ok()).collect::<Option<_>>()?;
    let [year, month, day, hour, minute, second] = numbers[..] else { return None };
    // SAFETY: timegm and localtime_r read and write only the structs passed to them.
    unsafe {
        let mut parts: libc::tm = std::mem::zeroed();
        (parts.tm_year, parts.tm_mon, parts.tm_mday) = (year - 1900, month - 1, day);
        (parts.tm_hour, parts.tm_min, parts.tm_sec) = (hour, minute, second);
        let seconds = libc::timegm(&mut parts);
        libc::localtime_r(&seconds, &mut parts);
        Some(format_time(&parts, c"%b %e, %Y at %H:%M").replace("  ", " "))
    }
}

unsafe fn format_time(parts: &libc::tm, format: &std::ffi::CStr) -> String {
    let mut buffer = [0u8; 64];
    // SAFETY: the buffer length is passed, and strftime returns how many bytes it wrote.
    let written = unsafe { libc::strftime(buffer.as_mut_ptr().cast(), buffer.len(), format.as_ptr(), parts) };
    String::from_utf8_lossy(&buffer[..written]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_entries_written_by_earlier_versions() {
        let line = r#"{"createdAt":"2026-11-30T10:00:00Z","duration":2.5,"formattingStatus":"Off","id":"1F0C","rawText":"hi","speechModel":"parakeet","text":"Hi"}"#;
        let entries = parse(&format!("{line}\n\n")).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].raw_text.as_str(), entries[0].text.as_str()), ("hi", "Hi"));
    }

    #[test]
    fn names_the_broken_line() {
        let error = parse("{\"createdAt\":\"x\",\"rawText\":\"a\",\"text\":\"a\"}\nnot json\n").unwrap_err();
        assert!(error.contains("line 2"), "{error}");
    }
}
