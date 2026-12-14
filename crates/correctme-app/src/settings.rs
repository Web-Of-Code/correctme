//! Files in the user's settings folder, `%APPDATA%\CorrectME`
//! (`CM_DICT_DIR` overrides the base folder):
//!
//! - `dictionary.txt`: the user dictionary, one word per line;
//! - `disabled-apps.txt`: exe names CorrectME stays out of, one per line.
//!
//! Lines starting with `#` are comments.

use std::path::PathBuf;

pub fn dir() -> Option<PathBuf> {
    let base = std::env::var_os("CM_DICT_DIR").or_else(|| std::env::var_os("APPDATA"))?;
    Some(PathBuf::from(base).join("CorrectME"))
}

pub fn file(name: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(name))
}

/// Non-empty, non-comment lines of a settings file.
pub fn read_list(name: &str) -> Vec<String> {
    let Some(p) = file(name) else { return Vec::new() };
    std::fs::read_to_string(p)
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Rewrite a settings file, keeping its comment lines at the top.
pub fn write_list(name: &str, items: &[String]) {
    let Some(p) = file(name) else { return };
    let comments: Vec<String> = std::fs::read_to_string(&p)
        .map(|s| s.lines().filter(|l| l.trim_start().starts_with('#')).map(String::from).collect())
        .unwrap_or_default();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut out = String::new();
    for l in comments.iter().chain(items) {
        out.push_str(l);
        out.push('\n');
    }
    let _ = std::fs::write(&p, out);
}

pub const DISABLED_APPS: &str = "disabled-apps.txt";

/// Exe names (lower case) where CorrectME is turned off.
pub fn disabled_apps() -> Vec<String> {
    let mut v: Vec<String> = read_list(DISABLED_APPS).into_iter().map(|s| s.to_lowercase()).collect();
    v.sort();
    v.dedup();
    v
}

pub fn set_app_enabled(app: &str, enabled: bool) -> Vec<String> {
    let app = app.to_lowercase();
    let mut v = disabled_apps();
    v.retain(|a| a != &app);
    if !enabled {
        v.push(app);
        v.sort();
    }
    write_list(DISABLED_APPS, &v);
    v
}
