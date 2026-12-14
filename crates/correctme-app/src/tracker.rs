//! Tracker: follows a text field, checks its text, and turns issues into
//! on-screen marks for the overlay.
//!
//! Each tick (100 ms):
//! - find the field (keyboard focus, or a named app's fields for testing);
//! - read its text: the whole field when it is small, otherwise the paragraph
//!   at the caret;
//! - on a text change, drop marks after the first changed character at once,
//!   and re-check 300 ms after typing stops;
//! - if the field or the first mark moved (window move, scroll), recompute
//!   rectangles from the stored ranges without re-checking.
//!
//! The tick interval adapts (see `Tracker::interval`): fast while the user
//! types or scrolls, slower when the field is idle or nothing is focused.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Last step the tracker entered (for the hang watchdog).
pub static STEP: AtomicUsize = AtomicUsize::new(0);
fn step(n: usize) {
    STEP.store(n, Ordering::Relaxed);
}
use std::time::{Duration, Instant};

use correctme_core::{Engine, Issue, Options};
use windows::Win32::UI::Accessibility::IUIAutomationTextRange;

use crate::apply;
use crate::model::{CardIssue, Command, IssueKey, Mark, View};
use crate::uia::{self, range_rects, range_text, Paragraph, Rect, TextField, Uia};

/// Fields up to this many UTF-16 units are checked whole.
const WHOLE_FIELD_MAX: usize = 8_000;
const DEBOUNCE: Duration = Duration::from_millis(300);
/// Tick intervals.
const FAST: Duration = Duration::from_millis(100);
const IDLE: Duration = Duration::from_millis(200);
const NO_FIELD: Duration = Duration::from_millis(200);
const PAUSED: Duration = Duration::from_millis(500);
/// A field counts as active this long after its text or marks last moved.
const ACTIVE_FOR: Duration = Duration::from_secs(3);
/// How often to look at the dictionary file's modified time.
const DICT_POLL: Duration = Duration::from_secs(2);

pub enum Source {
    /// The field with keyboard focus (normal use).
    Focus,
    /// The editable fields of a named process, without focus (testing).
    Fields(String),
}

struct Mapped {
    issue: Issue,
    range: IUIAutomationTextRange,
    rects: Vec<Rect>,
}

struct FieldState {
    field: TextField,
    whole: bool,
    last_text: String,
    changed_at: Option<Instant>,
    checked_text: Option<String>,
    mapped: Vec<Mapped>,
    field_rect: Rect,
    anchor_rect: Option<Rect>,
    top: Option<windows::Win32::Foundation::HWND>,
    /// Last time the text changed or the marks moved.
    active_at: Instant,
}

pub struct Tracker {
    uia: Uia,
    engine: Engine,
    source: Source,
    state: Option<FieldState>,
    own_pid: u32,
    /// (rule, text) pairs the user chose to ignore this session.
    ignored: HashSet<(String, String)>,
    paused: bool,
    /// Exe names (lower case) the user turned CorrectME off in.
    disabled: HashSet<String>,
    /// Exe name of the focused text field's app.
    app: Option<String>,
    dict_mtime: Option<std::time::SystemTime>,
    dict_polled: Instant,
    pub verbose: bool,
}

fn key_of(i: &Issue) -> IssueKey {
    IssueKey { rule: i.rule.clone(), found: i.found.clone(), start16: i.range.utf16.0 }
}

impl Tracker {
    pub fn new(source: Source) -> windows::core::Result<Self> {
        Ok(Self {
            uia: Uia::new()?,
            engine: Engine::with_user_words(Options::default(), crate::dict::load()),
            source,
            state: None,
            own_pid: std::process::id(),
            ignored: HashSet::new(),
            paused: false,
            disabled: crate::settings::disabled_apps().into_iter().collect(),
            app: None,
            dict_mtime: crate::dict::modified(),
            dict_polled: Instant::now(),
            verbose: false,
        })
    }

    /// Handle a request from the suggestion card.
    pub fn handle(&mut self, cmd: Command) {
        match cmd {
            Command::SetPaused(p) => {
                self.paused = p;
                self.state = None;
                self.log((if p { "paused" } else { "resumed" }).into());
            }
            Command::SetDisabledApps(apps) => {
                self.disabled = apps.into_iter().collect();
                if self.state.as_ref().is_some_and(|st| self.is_disabled(&st.field.info.process)) {
                    self.state = None;
                }
                self.log(format!("turned off in: {:?}", self.disabled));
            }
            Command::Ignore { key } => {
                self.ignored.insert((key.rule.clone(), key.found.clone()));
                if let Some(st) = &mut self.state {
                    st.mapped.retain(|m| key_of(&m.issue) != key);
                }
                self.log(format!("ignored {:?} ({})", key.found, key.rule));
            }
            Command::AddWord { word } => {
                self.engine.add_word(&word);
                crate::dict::add(&word);
                crate::trim_working_set();
                if let Some(st) = &mut self.state {
                    st.checked_text = None; // re-check now
                    st.changed_at = None;
                }
                self.log(format!("added {word:?} to the dictionary"));
            }
            Command::Apply { key, replacement } => {
                let Some(st) = &mut self.state else { return };
                let Some(m) = st.mapped.iter().find(|m| key_of(&m.issue) == key) else {
                    self.log("apply: issue no longer present".into());
                    return;
                };
                let result = apply::apply(&st.field, &m.range, &key.found, &replacement, st.top);
                match &result {
                    Ok(how) => {
                        // Drop marks at and after the edit; re-check soon.
                        let cut = key.start16;
                        st.mapped.retain(|m| m.issue.range.utf16.1 <= cut);
                        st.changed_at = Some(Instant::now());
                        st.checked_text = None; // re-check even if the app ignored the edit
                        let msg = format!("applied {:?} -> {:?} via {how}", key.found, replacement);
                        self.log(msg);
                    }
                    Err(e) => self.log(format!("apply failed: {e}")),
                }
            }
        }
    }

    fn is_disabled(&self, process: &str) -> bool {
        self.disabled.contains(&process.to_lowercase())
    }

    /// How long to wait before the next tick.
    pub fn interval(&self) -> Duration {
        if self.paused {
            return PAUSED;
        }
        match &self.state {
            None => NO_FIELD,
            Some(st) if st.changed_at.is_some() || st.active_at.elapsed() < ACTIVE_FOR => FAST,
            Some(_) => IDLE,
        }
    }

    /// Reload the dictionary file if it changed (the user edited it).
    fn poll_dictionary(&mut self) {
        if self.dict_polled.elapsed() < DICT_POLL {
            return;
        }
        self.dict_polled = Instant::now();
        let m = crate::dict::modified();
        if m == self.dict_mtime {
            return;
        }
        self.dict_mtime = m;
        let words = crate::dict::load();
        let have: HashSet<String> = self.engine.user_words().iter().cloned().collect();
        let want: HashSet<String> = words.iter().cloned().collect();
        if have == want {
            return; // our own write (Add to dictionary)
        }
        if have.is_subset(&want) {
            let new: Vec<String> = words.iter().filter(|w| !have.contains(*w)).cloned().collect();
            for w in &new {
                self.engine.add_word(w);
            }
            self.log(format!("dictionary: added {new:?}"));
        } else {
            // Words were removed: rebuild the engine with the new list.
            self.engine = Engine::with_user_words(Options::default(), words);
            self.log("dictionary: reloaded".into());
        }
        crate::trim_working_set();
        if let Some(st) = &mut self.state {
            st.checked_text = None;
            st.changed_at = None;
        }
    }

    fn log(&self, s: String) {
        if self.verbose {
            println!("  {s}");
        }
    }

    /// One update. Returns what the overlay and card should show.
    pub fn tick(&mut self) -> View {
        if self.paused {
            return View::default();
        }
        self.poll_dictionary();
        step(1);
        if !self.refresh_field() {
            self.state = None;
            return View { app: self.app.clone(), ..View::default() };
        }
        let app = self.app.clone();
        let verbose = self.verbose;
        let st = self.state.as_mut().unwrap();

        // Current text and the range offsets refer to.
        let base = if st.whole {
            step(2);
            st.field.document_range().and_then(|r| {
                let text = range_text(&r)?;
                if text.encode_utf16().count() > WHOLE_FIELD_MAX {
                    None
                } else {
                    Some(Paragraph { range: r, text, caret: None })
                }
            })
        } else {
            None
        };
        let base = match base {
            Some(b) => b,
            None => {
                if st.whole {
                    st.whole = false;
                    st.checked_text = None;
                    st.mapped.clear();
                }
                match st.field.paragraph() {
                    Some(p) => p,
                    None => return View::default(),
                }
            }
        };

        // Text changed: keep only marks entirely before the first change.
        if base.text != st.last_text {
            if let Some(old) = &st.checked_text {
                let p = common_prefix_utf16(old, &base.text);
                st.mapped.retain(|m| m.issue.range.utf16.1 < p);
            }
            st.last_text = base.text.clone();
            st.changed_at = Some(Instant::now());
            st.active_at = Instant::now();
        }

        let due = st.checked_text.as_deref() != Some(base.text.as_str())
            && st.changed_at.is_none_or(|t| t.elapsed() >= DEBOUNCE);
        if due {
            let t = Instant::now();
            step(3);
            let issues = self.engine.check(&base.text);
            step(4);
            let check_ms = t.elapsed().as_secs_f64() * 1000.0;
            let mut mapped = Vec::new();
            let mut mismatches = 0;
            for issue in issues {
                if self.ignored.contains(&(issue.rule.clone(), issue.found.clone())) {
                    continue;
                }
                let (s, e) = issue.range.utf16;
                let Some(range) = base.sub_range(s, e.max(s)) else { continue };
                if !issue.found.is_empty() && range_text(&range).as_deref() != Some(&issue.found) {
                    mismatches += 1;
                    continue;
                }
                let rects = range_rects(&range);
                mapped.push(Mapped { issue, range, rects });
            }
            if mismatches > 0 && st.whole {
                // Offsets drift in this field when counted from the start of
                // the whole text; fall back to paragraph mode.
                if verbose {
                    println!("  {mismatches} offset mismatch(es); switching to paragraph mode");
                }
                st.whole = false;
                st.checked_text = None;
                st.mapped.clear();
                return View::default();
            }
            if verbose {
                println!(
                    "  checked {} units in {:.1} ms: {} issue(s){}",
                    base.text.encode_utf16().count(),
                    check_ms,
                    mapped.len(),
                    if mismatches > 0 { format!(", {mismatches} unmapped") } else { String::new() }
                );
            }
            st.mapped = mapped;
            st.checked_text = Some(base.text.clone());
            st.changed_at = None;
            st.anchor_rect = st.mapped.first().and_then(|m| m.rects.first().copied());
        } else if let Some(first) = st.mapped.first() {
            // Moved or scrolled? Compare the first mark's rectangle.
            step(5);
            let now = range_rects(&first.range).first().copied();
            if now != st.anchor_rect {
                for m in &mut st.mapped {
                    m.rects = range_rects(&m.range);
                }
                st.anchor_rect = now;
                st.active_at = Instant::now();
            }
        }

        step(6);
        let clip = st.field_rect;
        let top = st.top;
        let issues: Vec<CardIssue> = st
            .mapped
            .iter()
            .map(|m| CardIssue {
                key: key_of(&m.issue),
                kind: m.issue.kind,
                message: m.issue.message.clone(),
                suggestions: m.issue.suggestions.clone(),
            })
            .collect();
        let marks = st
            .mapped
            .iter()
            .enumerate()
            .flat_map(|(i, m)| m.rects.iter().map(move |r| (i, m.issue.kind, *r)))
            .filter_map(|(issue, kind, r)| {
                clip_mark(r, clip).map(|(x, y, w, h)| Mark { x, y, w, h, kind, issue })
            })
            // Hide underlines covered by a popup, menu or another window.
            .filter(|m| top.is_none_or(|t| uia::point_shows_window(m.x + m.w / 2, m.y + m.h - 2, t)))
            .collect();
        View { marks, issues, app }
    }

    /// Make sure `self.state` holds the right field. False when there is none.
    fn refresh_field(&mut self) -> bool {
        match &self.source {
            Source::Focus => {
                let Ok(focus) = self.uia.focused() else {
                    self.app = None;
                    return false;
                };
                if let Some(st) = &mut self.state {
                    if self.uia.same(&st.field.elem, &focus)
                        || self.uia.text_field(&focus).is_some_and(|f| self.uia.same(&f.elem, &st.field.elem))
                    {
                        st.field_rect = uia::element_rect(&st.field.elem).unwrap_or(st.field_rect);
                        return st.field_rect.w > 0.0;
                    }
                }
                let Some(f) = self.uia.text_field(&focus) else {
                    self.app = None;
                    return false;
                };
                if f.info.pid == self.own_pid || !usable(&f) {
                    self.app = None;
                    return false;
                }
                self.app = Some(f.info.process.clone());
                if self.is_disabled(&f.info.process) {
                    return false;
                }
                self.set_field(f);
                true
            }
            Source::Fields(exe) => {
                if let Some(st) = &mut self.state {
                    if let Some(r) = uia::element_rect(&st.field.elem) {
                        st.field_rect = r;
                        return r.w > 0.0;
                    }
                }
                // "app.exe" or "app.exe:part of window title"
                let (exe, title) = match exe.split_once(':') {
                    Some((e, t)) => (e.to_string(), t.to_lowercase()),
                    None => (exe.clone(), String::new()),
                };
                for h in uia::windows_of(&exe) {
                    let Ok(root) = (unsafe { self.uia.auto.ElementFromHandle(h) }) else { continue };
                    let name = unsafe { root.CurrentName().map(|b| b.to_string()).unwrap_or_default() };
                    if !name.to_lowercase().contains(&title) {
                        continue;
                    }
                    uia::wake_chromium(&self.uia, h);
                    let mut elems = self.uia.text_elements(&root);
                    for k in uia::edit_children(h) {
                        if let Ok(e) = unsafe { self.uia.auto.ElementFromHandle(k) } {
                            elems.push(e);
                        }
                    }
                    for e in elems {
                        let Some(f) = self.uia.text_field(&e) else { continue };
                        if !usable(&f) || f.info.name == "Address and search bar" {
                            continue;
                        }
                        self.app = Some(f.info.process.clone());
                        if self.is_disabled(&f.info.process) {
                            return false;
                        }
                        let has_text = f
                            .document_range()
                            .and_then(|r| range_text(&r))
                            .is_some_and(|t| !t.trim().is_empty());
                        if has_text {
                            self.set_field(f);
                            return true;
                        }
                    }
                }
                false
            }
        }
    }

    fn set_field(&mut self, f: TextField) {
        if self.verbose {
            println!(
                "[field] {} {} fw={} name={:?}",
                f.info.process,
                f.info.control_name(),
                f.info.framework,
                f.info.name.chars().take(40).collect::<String>()
            );
        }
        let field_rect = uia::element_rect(&f.elem).unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
        self.state = Some(FieldState {
            field: f,
            whole: true,
            last_text: String::new(),
            changed_at: None,
            checked_text: None,
            mapped: Vec::new(),
            field_rect,
            anchor_rect: None,
            top: None,
            active_at: Instant::now(),
        });
        if let Some(st) = &mut self.state {
            st.top = uia::top_hwnd(&self.uia.walker, &st.field.elem);
        }
    }
}

/// Real, writable input fields (see phase 2 notes in plan.md).
pub fn usable(f: &TextField) -> bool {
    let i = &f.info;
    if i.is_password || i.is_readonly || !(i.has_text || i.has_text2) {
        return false;
    }
    i.control_name() == "Edit"
        || (i.control_name() == "Document" && i.framework != "Chrome" && i.framework != "Gecko")
}

fn common_prefix_utf16(a: &str, b: &str) -> usize {
    a.encode_utf16().zip(b.encode_utf16()).take_while(|(x, y)| x == y).count()
}

/// Clip a line rectangle to the field. Returns (x, y, w, h) in whole pixels,
/// or None when the line is outside the visible field.
fn clip_mark(r: Rect, f: Rect) -> Option<(i32, i32, i32, i32)> {
    if r.h <= 0.0 {
        return None;
    }
    let bottom = r.y + r.h;
    // The underline sits at the bottom of the line; require it inside the field.
    if bottom < f.y + 2.0 || bottom > f.y + f.h + 2.0 {
        return None;
    }
    let x0 = r.x.max(f.x);
    let x1 = (r.x + r.w.max(4.0)).min(f.x + f.w);
    if x1 <= x0 {
        return None;
    }
    Some((x0.round() as i32, r.y.round() as i32, (x1 - x0).round() as i32, r.h.round() as i32))
}
