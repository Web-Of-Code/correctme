//! CorrectME core engine.
//!
//! Offline spelling, grammar, run-on and formatting checks. Spelling and most
//! grammar come from `harper-core`; run-on sentences, spacing around
//! punctuation, paragraph length and a few common word mix-ups come from
//! CorrectME's own rules in [`rules`].
//!
//! All offsets are reported three ways: Unicode scalar (`char`) offsets, UTF-16
//! code unit offsets (what Windows UI Automation and most Windows text APIs
//! count in), and byte offsets into the original `&str`.

mod rules;
mod text;

use std::sync::Arc;

use harper_core::linting::{LintGroup, LintKind, Linter, Suggestion};
use harper_core::spell::{FstDictionary, MergedDictionary, MutableDictionary};
use harper_core::{Dialect, DictWordMetadata, Document};

pub use text::Offsets;

/// Broad category of an issue, used for underline colour and filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssueKind {
    Spelling,
    Grammar,
    RunOn,
    Formatting,
}

impl IssueKind {
    pub fn as_str(self) -> &'static str {
        match self {
            IssueKind::Spelling => "spelling",
            IssueKind::Grammar => "grammar",
            IssueKind::RunOn => "run-on",
            IssueKind::Formatting => "formatting",
        }
    }
}

/// A half-open range `[start, end)` in the three offset systems.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub chars: (usize, usize),
    pub utf16: (usize, usize),
    pub bytes: (usize, usize),
}

/// One problem found in the text.
#[derive(Debug, Clone)]
pub struct Issue {
    pub kind: IssueKind,
    /// Name of the rule that produced it (Harper rule name or `CorrectME.*`).
    pub rule: String,
    pub range: Range,
    /// The text currently in `range`.
    pub found: String,
    pub message: String,
    /// Replacement strings for `range`, best first. May be empty.
    pub suggestions: Vec<String>,
}

/// Engine options.
#[derive(Debug, Clone)]
pub struct Options {
    pub dialect: Dialect,
    /// Sentences with at least this many words are checked for fused run-ons.
    pub run_on_min_words: usize,
    /// Sentences with at least this many words get a "very long" note even
    /// when no split point is found.
    pub long_sentence_words: usize,
    /// Paragraphs with at least this many words and sentences get a
    /// paragraph-break suggestion.
    pub long_paragraph_words: usize,
    pub long_paragraph_sentences: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            dialect: Dialect::American,
            run_on_min_words: 22,
            long_sentence_words: 45,
            long_paragraph_words: 130,
            long_paragraph_sentences: 7,
        }
    }
}

/// Harper rules that are style advice rather than errors, or that CorrectME
/// replaces with its own rule.
const DISABLED_HARPER_RULES: &[&str] = &["LongSentences", "Gonna", "SpelledNumbers"];

/// The checker. Build once and reuse; construction loads the dictionary
/// (~0.4 s), checks after that take a few milliseconds.
pub struct Engine {
    options: Options,
    dict: Arc<MergedDictionary>,
    linter: LintGroup,
    user_words: Vec<String>,
}

impl Engine {
    pub fn new(options: Options) -> Self {
        Self::with_user_words(options, Vec::new())
    }

    /// Build an engine whose dictionary also accepts `words`.
    pub fn with_user_words(options: Options, words: Vec<String>) -> Self {
        let dict = build_dict(&words);
        let linter = build_linter(dict.clone(), options.dialect);
        let mut engine = Self {
            options,
            dict,
            linter,
            user_words: words,
        };
        // The first real check pays for lazy tables; pay it here instead.
        let _ = engine.check("Warm up the engine, it is realy ready. Their going home.");
        engine
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn user_words(&self) -> &[String] {
        &self.user_words
    }

    /// Add a word to the user dictionary. Rebuilds the linter (~0.4 s).
    pub fn add_word(&mut self, word: &str) {
        let word = word.trim();
        if word.is_empty() || self.user_words.iter().any(|w| w == word) {
            return;
        }
        self.user_words.push(word.to_string());
        self.dict = build_dict(&self.user_words);
        self.linter = build_linter(self.dict.clone(), self.options.dialect);
    }

    /// Check `text` and return non-overlapping issues sorted by position.
    pub fn check(&mut self, text: &str) -> Vec<Issue> {
        if text.trim().is_empty() {
            return Vec::new();
        }
        let offsets = Offsets::new(text);
        let chars = offsets.chars();

        let mut candidates: Vec<(u8, Issue)> = Vec::new();

        // Harper
        let doc = Document::new_plain_english(text, &*self.dict);
        for (rule, lints) in self.linter.organized_lints(&doc) {
            for lint in lints {
                let Some(kind) = map_kind(lint.lint_kind) else {
                    continue;
                };
                let (s, e) = (lint.span.start, lint.span.end);
                if e > chars.len() || s > e {
                    continue;
                }
                let found: String = chars[s..e].iter().collect();
                let suggestions = lint
                    .suggestions
                    .iter()
                    .filter_map(|sug| match sug {
                        Suggestion::ReplaceWith(r) => Some(r.iter().collect::<String>()),
                        Suggestion::Remove => Some(String::new()),
                        Suggestion::InsertAfter(ins) => {
                            Some(format!("{found}{}", ins.iter().collect::<String>()))
                        }
                    })
                    .filter(|s| *s != found)
                    .fold(Vec::<String>::new(), |mut v, s| {
                        if !v.contains(&s) {
                            v.push(s);
                        }
                        v
                    });
                let message = if kind == IssueKind::Spelling {
                    format!("\"{found}\" may be misspelled.")
                } else {
                    clean_message(&lint.message)
                };
                candidates.push((
                    priority_for(kind, lint.priority),
                    Issue {
                        kind,
                        rule: rule.clone(),
                        range: offsets.range(s, e),
                        found,
                        message,
                        suggestions,
                    },
                ));
            }
        }

        // CorrectME rules
        for raw in rules::check(chars, &self.options) {
            let found: String = chars[raw.start..raw.end].iter().collect();
            candidates.push((
                raw.priority,
                Issue {
                    kind: raw.kind,
                    rule: format!("CorrectME.{}", raw.rule),
                    range: offsets.range(raw.start, raw.end),
                    found,
                    message: raw.message,
                    suggestions: raw.suggestions,
                },
            ));
        }

        let skips = rules::skip_spans(chars);
        candidates.retain(|(_, i)| {
            let (s, e) = i.range.chars;
            !skips.iter().any(|&(a, b)| s < b && a < e) && !is_acronym_spelling(i)
        });

        resolve_overlaps(candidates)
    }

    /// Apply the first suggestion of every issue (skipping issues without one)
    /// and return the corrected text. Use for "fix all".
    pub fn apply_all(text: &str, issues: &[Issue]) -> String {
        let mut picks: Vec<(&Issue, &str)> = issues
            .iter()
            .filter_map(|i| i.suggestions.first().map(|s| (i, s.as_str())))
            .collect();
        picks.sort_by_key(|(i, _)| std::cmp::Reverse(i.range.bytes.0));
        let mut out = text.to_string();
        let mut floor = usize::MAX;
        for (issue, rep) in picks {
            let (s, e) = issue.range.bytes;
            if e > floor {
                continue; // overlaps an edit already made
            }
            out.replace_range(s..e, rep);
            floor = s;
        }
        out
    }

    /// Check and fix repeatedly (up to 3 passes) until nothing changes.
    /// Fixes can expose new issues, e.g. a split run-on needs capitalising.
    pub fn fix_all(&mut self, text: &str) -> String {
        let mut cur = text.to_string();
        for _ in 0..3 {
            let issues = self.check(&cur);
            let next = Self::apply_all(&cur, &issues);
            if next == cur {
                break;
            }
            cur = next;
        }
        cur
    }
}

fn build_dict(words: &[String]) -> Arc<MergedDictionary> {
    let mut merged = MergedDictionary::new();
    merged.add_dictionary(FstDictionary::curated());
    if !words.is_empty() {
        let mut user = MutableDictionary::new();
        for w in words {
            user.append_word_str(w, DictWordMetadata::default());
        }
        merged.add_dictionary(Arc::new(user));
    }
    Arc::new(merged)
}

fn build_linter(dict: Arc<MergedDictionary>, dialect: Dialect) -> LintGroup {
    let mut lg = LintGroup::new_curated(dict, dialect);
    for r in DISABLED_HARPER_RULES {
        lg.config.set_rule_enabled(*r, false);
    }
    // Warm the caches so the first real check is fast.
    let _ = lg.lint(&Document::new_plain_english_curated("Warm up the engine."));
    lg
}

/// Map Harper's categories onto ours. `None` = advice we don't show.
fn map_kind(k: LintKind) -> Option<IssueKind> {
    use LintKind::*;
    match k {
        Spelling | Typo => Some(IssueKind::Spelling),
        Formatting | Punctuation => Some(IssueKind::Formatting),
        Capitalization | Agreement | BoundaryError | Eggcorn | Grammar | Malapropism
        | Nonstandard | Repetition | Usage | WordChoice | WordOrder | Miscellaneous => {
            Some(IssueKind::Grammar)
        }
        Readability => Some(IssueKind::RunOn),
        Style | Enhancement | Redundancy | Regionalism => None,
        #[allow(unreachable_patterns)]
        _ => None,
    }
}

/// Lower = wins overlaps. Grammar beats spelling on the same word
/// ("buyed" -> "bought" beats "buyed" -> "bayed").
fn priority_for(kind: IssueKind, harper: u8) -> u8 {
    let base: u8 = match kind {
        IssueKind::Grammar => 20,
        IssueKind::Spelling => 40,
        IssueKind::Formatting => 30,
        IssueKind::RunOn => 60,
    };
    base.saturating_add(harper / 16)
}

/// Don't spell-check acronyms like "LTO" or "GPU2".
fn is_acronym_spelling(i: &Issue) -> bool {
    i.kind == IssueKind::Spelling
        && (2..=8).contains(&i.found.chars().count())
        && i.found.chars().any(|c| c.is_alphabetic())
        && i.found.chars().all(|c| c.is_uppercase() || c.is_ascii_digit())
}

fn clean_message(m: &str) -> String {
    m.replace('`', "'")
}

/// Keep the best issue where ranges overlap, then sort by position.
fn resolve_overlaps(mut c: Vec<(u8, Issue)>) -> Vec<Issue> {
    c.sort_by_key(|(p, i)| (*p, i.range.chars.0, i.range.chars.1));
    let mut kept: Vec<Issue> = Vec::new();
    for (p, issue) in c {
        if p >= rules::NOTE_PRIORITY {
            kept.push(issue); // notes (e.g. "long sentence") may overlap
            continue;
        }
        let (s, e) = issue.range.chars;
        let clash = kept.iter().any(|k| {
            let (ks, ke) = k.range.chars;
            // Zero-width ranges at the same point also clash.
            (s < ke && ks < e) || (s == ks && e == ke)
        });
        if !clash {
            kept.push(issue);
        }
    }
    kept.sort_by_key(|i| i.range.chars);
    kept
}
