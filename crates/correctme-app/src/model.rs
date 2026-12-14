//! Data shared between the tracker (worker thread) and the UI thread.

use std::sync::{Arc, Mutex};

use correctme_core::IssueKind;

/// Identifies an issue across re-checks: same rule, same text, same place.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IssueKey {
    pub rule: String,
    pub found: String,
    pub start16: usize,
}

/// What the suggestion card needs to show for one issue.
#[derive(Debug, Clone, PartialEq)]
pub struct CardIssue {
    pub key: IssueKey,
    pub kind: IssueKind,
    pub message: String,
    pub suggestions: Vec<String>,
}

/// One underline in physical screen pixels; `issue` indexes `View::issues`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub kind: IssueKind,
    pub issue: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub marks: Vec<Mark>,
    pub issues: Vec<CardIssue>,
    /// Exe name of the app whose text field has focus (set even when
    /// CorrectME is turned off there), for the tray menu.
    pub app: Option<String>,
}

impl View {
    pub fn find(&self, key: &IssueKey) -> Option<usize> {
        self.issues.iter().position(|i| &i.key == key)
    }
}

pub type Shared = Arc<Mutex<View>>;

/// Requests from the card to the tracker.
#[derive(Debug, Clone)]
pub enum Command {
    Apply { key: IssueKey, replacement: String },
    Ignore { key: IssueKey },
    AddWord { word: String },
    /// From the tray menu.
    SetPaused(bool),
    SetDisabledApps(Vec<String>),
}
