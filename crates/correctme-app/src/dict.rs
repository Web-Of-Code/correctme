//! The user dictionary: one word per line in
//! `%APPDATA%\CorrectME\dictionary.txt`. The user can edit it by hand (tray
//! menu, "Edit dictionary"); the tracker reloads it when it changes.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::settings;

const NAME: &str = "dictionary.txt";
const HEADER: &str = "# CorrectME dictionary: one word per line. Words here are never flagged.\n# Save the file and CorrectME picks up the change within a few seconds.\n";

pub fn path() -> Option<PathBuf> {
    settings::file(NAME)
}

pub fn load() -> Vec<String> {
    settings::read_list(NAME)
}

pub fn modified() -> Option<SystemTime> {
    std::fs::metadata(path()?).and_then(|m| m.modified()).ok()
}

pub fn add(word: &str) {
    let mut words = load();
    if words.iter().any(|w| w == word) {
        return;
    }
    words.push(word.to_string());
    ensure_exists();
    settings::write_list(NAME, &words);
}

/// Create the file with a short header if it is missing; returns its path.
pub fn ensure_exists() -> Option<PathBuf> {
    let p = path()?;
    if !p.exists() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&p, HEADER);
    }
    Some(p)
}
