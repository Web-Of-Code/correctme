//! CorrectME's own rules: run-on sentences, punctuation spacing, paragraph
//! length, and a few common word mix-ups Harper misses.
//!
//! Everything works on a `&[char]` and returns char-offset spans.

use crate::{IssueKind, Options};

pub struct RawIssue {
    pub kind: IssueKind,
    pub rule: &'static str,
    pub start: usize,
    pub end: usize,
    pub message: String,
    pub suggestions: Vec<String>,
    /// Lower wins overlaps; Harper issues sit between 20 and 60.
    pub priority: u8,
}

/// Issues with this priority are notes that may overlap other issues.
pub const NOTE_PRIORITY: u8 = 95;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum K {
    Word,
    Punct,
    Space,
    Newline,
    /// URL, email, path or other token we must not touch.
    Skip,
}

#[derive(Debug, Clone, Copy)]
struct Tok {
    k: K,
    s: usize,
    e: usize,
}

struct Ctx<'a> {
    c: &'a [char],
    toks: Vec<Tok>,
}

impl<'a> Ctx<'a> {
    fn text(&self, t: &Tok) -> String {
        self.c[t.s..t.e].iter().collect()
    }
    fn lower(&self, t: &Tok) -> String {
        self.text(t).to_lowercase().replace('’', "'")
    }
    fn first_char(&self, t: &Tok) -> char {
        self.c[t.s]
    }
}

/// Char spans of URLs, emails, file names and similar tokens. No issue may
/// touch these, whichever rule produced it.
pub fn skip_spans(c: &[char]) -> Vec<(usize, usize)> {
    tokenize(c)
        .into_iter()
        .filter(|t| t.k == K::Skip)
        .map(|t| (t.s, t.e))
        .collect()
}

pub fn check(c: &[char], opt: &Options) -> Vec<RawIssue> {
    let ctx = Ctx { c, toks: tokenize(c) };
    let mut out = Vec::new();
    punctuation_spacing(&ctx, &mut out);
    word_mixups(&ctx, &mut out);
    for para in paragraphs(&ctx) {
        let sents = sentences(&ctx, para);
        for &(a, b) in &sents {
            comma_splices(&ctx, a, b, &mut out);
            fused_run_ons(&ctx, a, b, opt, &mut out);
        }
        long_paragraph(&ctx, &sents, opt, &mut out);
    }
    out
}

// ---------------------------------------------------------------- tokenizer

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric()
}

fn tokenize(c: &[char]) -> Vec<Tok> {
    // First mark whitespace-delimited runs that look like URLs, emails, paths
    // or handles; they become single Skip tokens.
    let mut toks = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch == '\n' || ch == '\r' {
            let s = i;
            while i < c.len() && (c[i] == '\n' || c[i] == '\r') {
                i += 1;
            }
            toks.push(Tok { k: K::Newline, s, e: i });
            continue;
        }
        if ch.is_whitespace() {
            let s = i;
            while i < c.len() && c[i].is_whitespace() && c[i] != '\n' && c[i] != '\r' {
                i += 1;
            }
            toks.push(Tok { k: K::Space, s, e: i });
            continue;
        }
        // Whole non-space run, to test for skip patterns.
        let mut j = i;
        while j < c.len() && !c[j].is_whitespace() {
            j += 1;
        }
        let run: String = c[i..j].iter().collect();
        if looks_unsafe(&run) {
            toks.push(Tok { k: K::Skip, s: i, e: j });
            i = j;
            continue;
        }
        if is_word_char(ch) {
            let s = i;
            i += 1;
            loop {
                if i < c.len() && is_word_char(c[i]) {
                    i += 1;
                } else if i + 1 < c.len()
                    && matches!(c[i], '\'' | '’' | '-')
                    && is_word_char(c[i + 1])
                {
                    i += 2;
                } else {
                    break;
                }
            }
            toks.push(Tok { k: K::Word, s, e: i });
        } else {
            toks.push(Tok { k: K::Punct, s: i, e: i + 1 });
            i += 1;
        }
    }
    toks
}

fn looks_unsafe(run: &str) -> bool {
    let r = run.trim_matches(|ch: char| matches!(ch, '(' | ')' | '"' | '\'' | ',' | ';'));
    r.contains("://")
        || r.starts_with("www.")
        || (r.contains('@') && r.len() > 1)
        || r.contains('\\')
        || r.contains('/') && r.len() > 2
        || r.starts_with('#')
        || r.contains('_')
        || r.contains('`')
        // domain-like: letters.letters where the tail is lowercase and 2-6 long
        || is_domain_like(r)
}

fn is_domain_like(r: &str) -> bool {
    let r = r.trim_end_matches(['.', '!', '?', ':']);
    let Some((head, tail)) = r.rsplit_once('.') else {
        return false;
    };
    !head.is_empty()
        && head.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '-')
        && (2..=6).contains(&tail.len())
        && tail.chars().all(|c| c.is_ascii_lowercase())
        && matches!(
            tail,
            "com" | "org" | "net" | "io" | "dev" | "ai" | "app" | "co" | "uk" | "us" | "edu"
                | "gov" | "txt" | "md" | "rs" | "py" | "js" | "ts" | "json" | "exe" | "png"
                | "jpg" | "pdf" | "html" | "css" | "zip"
        )
}

// ------------------------------------------------------- paragraph/sentence

/// Token index ranges `[a, b)` of non-empty paragraphs (split on newlines).
fn paragraphs(ctx: &Ctx) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut a = 0;
    for (i, t) in ctx.toks.iter().enumerate() {
        if t.k == K::Newline {
            if a < i {
                out.push((a, i));
            }
            a = i + 1;
        }
    }
    if a < ctx.toks.len() {
        out.push((a, ctx.toks.len()));
    }
    out.retain(|&(a, b)| ctx.toks[a..b].iter().any(|t| t.k == K::Word));
    out
}

const ABBREV: &[&str] = &[
    "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "vs", "etc", "e.g", "i.e", "inc", "ltd",
    "co", "no", "approx",
];

/// Sentence token ranges inside a paragraph. Each range runs from the first
/// token after the previous boundary's whitespace through the end
/// punctuation (and any closing quotes/brackets).
fn sentences(ctx: &Ctx, (a, b): (usize, usize)) -> Vec<(usize, usize)> {
    let t = &ctx.toks;
    let mut out = Vec::new();
    let mut start = a;
    while start < b && t[start].k == K::Space {
        start += 1;
    }
    let mut i = start;
    while i < b {
        let tok = t[i];
        let ch = ctx.first_char(&tok);
        if tok.k == K::Punct && matches!(ch, '.' | '!' | '?') {
            // swallow runs like "?!", "..." and closing quotes/brackets
            let mut j = i + 1;
            while j < b
                && t[j].k == K::Punct
                && matches!(ctx.first_char(&t[j]), '.' | '!' | '?' | '"' | '\'' | '”' | '’' | ')')
            {
                j += 1;
            }
            let at_break = j >= b || t[j].k == K::Space;
            let abbrev = ch == '.' && i > start && {
                let prev = t[i - 1];
                prev.k == K::Word && {
                    let w = ctx.lower(&prev);
                    ABBREV.contains(&w.as_str())
                        || (w.chars().count() == 1 && ctx.first_char(&prev).is_uppercase())
                }
            };
            if at_break && !abbrev {
                out.push((start, j));
                start = j;
                while start < b && t[start].k == K::Space {
                    start += 1;
                }
                i = start;
                continue;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    if start < b {
        let mut end = b;
        while end > start && t[end - 1].k == K::Space {
            end -= 1;
        }
        if end > start {
            out.push((start, end));
        }
    }
    out.retain(|&(a, b)| t[a..b].iter().any(|x| x.k == K::Word));
    out
}

// ------------------------------------------------------------------ helpers

fn capitalize(w: &str) -> String {
    let mut cs = w.chars();
    match cs.next() {
        Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
        None => String::new(),
    }
}

/// Make `rep` follow the case of `orig` (all-caps or leading capital).
fn match_case(rep: &str, orig: &str) -> String {
    let letters: Vec<char> = orig.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        rep.to_uppercase()
    } else if orig.chars().next().is_some_and(|c| c.is_uppercase()) {
        capitalize(rep)
    } else {
        rep.to_string()
    }
}

/// Words that start an independent clause when they follow a comma or a
/// conjunction.
fn is_subject(w: &str) -> bool {
    matches!(
        w,
        "i" | "we" | "he" | "she" | "they" | "it" | "you" | "there"
            | "i'm" | "i've" | "i'll" | "i'd"
            | "we're" | "we've" | "we'll" | "we'd"
            | "he's" | "he'll" | "he'd" | "she's" | "she'll" | "she'd"
            | "they're" | "they've" | "they'll" | "they'd"
            | "it's" | "it'll" | "you're" | "you've" | "you'll" | "you'd"
            | "there's" | "that's"
    )
}

/// Openers that make a comma-before-subject correct
/// ("When I got home, I ate.").
fn is_dependent_opener(w: &str) -> bool {
    matches!(
        w,
        "if" | "when" | "whenever" | "because" | "although" | "though" | "while" | "since"
            | "after" | "before" | "unless" | "as" | "once" | "until" | "till" | "whether"
            | "even" | "where" | "wherever" | "so" | "and" | "but" | "or"
            | "in" | "on" | "at" | "for" | "with" | "by" | "during" | "from" | "to" | "of"
            | "about" | "without" | "like" | "unlike" | "despite" | "besides" | "instead"
            | "according" | "thanks" | "upon" | "within" | "throughout" | "over"
            | "under" | "between" | "among" | "yes" | "no" | "well" | "oh" | "okay" | "ok"
            | "honestly" | "basically" | "actually" | "however" | "also" | "plus" | "anyway"
            | "then" | "now" | "today" | "yesterday" | "tomorrow" | "sometimes" | "usually"
            | "hey" | "hi" | "hello" | "please" | "sorry" | "thanks!" | "first" | "second"
            | "finally" | "lastly" | "meanwhile" | "otherwise" | "still"
    )
}

/// Short tails that are fine after a comma ("That works, I think.").
fn is_parenthetical_verb(w: &str) -> bool {
    matches!(
        w,
        "think" | "guess" | "mean" | "suppose" | "believe" | "hope" | "know" | "bet" | "said"
            | "says" | "assume" | "feel" | "reckon" | "agree" | "see" | "promise" | "swear"
    )
}

fn words_in(ctx: &Ctx, a: usize, b: usize) -> Vec<usize> {
    (a..b).filter(|&i| ctx.toks[i].k == K::Word).collect()
}

// -------------------------------------------------------------- run-on rules

/// "I finished the report, I sent it to Sam." -> period or semicolon.
fn comma_splices(ctx: &Ctx, a: usize, b: usize, out: &mut Vec<RawIssue>) {
    let t = &ctx.toks;
    let mut clause_start = a;
    for i in a..b {
        let tok = t[i];
        if tok.k != K::Punct {
            continue;
        }
        let ch = ctx.first_char(&tok);
        if ch != ',' {
            if matches!(ch, ';' | ':' | '—' | '–' | '(' | ')') {
                clause_start = i + 1;
            }
            continue;
        }
        let before = words_in(ctx, clause_start, i);
        clause_start = i + 1;
        if before.len() < 3 {
            continue;
        }
        let first = ctx.lower(&t[before[0]]);
        if is_dependent_opener(&first) || first.ends_with("ing") || first.ends_with("ed") {
            continue;
        }
        // Next word after the comma (skipping spaces).
        let mut j = i + 1;
        while j < b && t[j].k == K::Space {
            j += 1;
        }
        if j >= b || t[j].k != K::Word || j == i + 1 {
            continue;
        }
        let subj = ctx.lower(&t[j]);
        if !is_subject(&subj) {
            continue;
        }
        // Words in the following clause, up to the next punctuation.
        let mut k = j;
        while k < b && t[k].k != K::Punct && t[k].k != K::Skip {
            k += 1;
        }
        let after = words_in(ctx, j, k);
        if after.len() < 2 {
            continue;
        }
        if after.len() == 2 && is_parenthetical_verb(&ctx.lower(&t[after[1]])) {
            continue;
        }
        // "there" after a comma is often an adverb ("over there, there is...").
        let subj_text = ctx.text(&t[j]);
        let cap = if subj == "i" || subj.starts_with("i'") {
            subj_text.clone()
        } else {
            capitalize(&subj_text)
        };
        let low = if subj == "i" || subj.starts_with("i'") {
            subj_text.clone()
        } else {
            subj_text.to_lowercase()
        };
        out.push(RawIssue {
            kind: IssueKind::RunOn,
            rule: "CommaSplice",
            start: tok.s,
            end: t[j].e,
            message: "Comma splice: two complete sentences are joined with only a comma. \
                      Use a period or a semicolon."
                .into(),
            suggestions: vec![format!(". {cap}"), format!("; {low}")],
            priority: 55,
        });
    }
}

/// Long sentences chained with "and/but/so/then + subject".
fn fused_run_ons(ctx: &Ctx, a: usize, b: usize, opt: &Options, out: &mut Vec<RawIssue>) {
    let t = &ctx.toks;
    let words = words_in(ctx, a, b);
    if words.len() < opt.run_on_min_words {
        return;
    }
    // Candidate split points: (index into `words` of the conjunction,
    // conjunction word count (1 or 2), subject word index).
    let mut cands: Vec<(usize, usize, usize)> = Vec::new();
    let mut w = 1;
    while w + 1 < words.len() {
        let c1 = ctx.lower(&t[words[w]]);
        if matches!(c1.as_str(), "and" | "but" | "so" | "then") {
            let (n, si) = {
                let c2 = ctx.lower(&t[words[w + 1]]);
                if matches!(c1.as_str(), "and" | "so" | "but") && c2 == "then" && w + 2 < words.len()
                {
                    (2, w + 2)
                } else {
                    (1, w + 1)
                }
            };
            // Only plain spaces (optionally one comma) between the words.
            let gap_ok = |x: usize, y: usize| {
                (words[x] + 1..words[y]).all(|i| {
                    t[i].k == K::Space || (t[i].k == K::Punct && ctx.first_char(&t[i]) == ',')
                })
            };
            if si < words.len()
                && is_subject(&ctx.lower(&t[words[si]]))
                && gap_ok(w - 1, w)
                && (w..si).all(|x| gap_ok(x, x + 1))
            {
                cands.push((w, n, si));
                w = si + 1;
                continue;
            }
        }
        w += 1;
    }

    let mut last_split = 0usize; // word index where the current piece starts
    let mut made = 0;
    for (ci, (w, n, si)) in cands.iter().copied().enumerate() {
        let remaining_after = words.len() - si;
        if w - last_split < 6 || remaining_after < 4 {
            continue;
        }
        // Don't split if the rest is short and this is the last candidate,
        // unless the sentence is clearly long.
        let _ = ci;
        let prev_word = t[words[w - 1]];
        let subj_tok = t[words[si]];
        let subj = ctx.text(&subj_tok);
        let subj_low = subj.to_lowercase();
        let conj1 = ctx.lower(&t[words[w]]);
        let rep = if conj1 == "and" && n == 1 {
            let s = if subj_low == "i" || subj_low.starts_with("i'") {
                subj.clone()
            } else {
                capitalize(&subj)
            };
            format!(". {s}")
        } else {
            let conj_text: Vec<String> = (0..n).map(|k| ctx.lower(&t[words[w + k]])).collect();
            // "and then" -> "Then"; "but"/"so"/"then" kept.
            let lead = if conj1 == "and" { conj_text[1..].join(" ") } else { conj_text.join(" ") };
            let s = if subj_low == "i" || subj_low.starts_with("i'") {
                subj.clone()
            } else {
                subj.to_lowercase()
            };
            format!(". {} {s}", capitalize(&lead))
        };
        out.push(RawIssue {
            kind: IssueKind::RunOn,
            rule: "RunOnSentence",
            start: prev_word.e,
            end: subj_tok.e,
            message: format!(
                "Run-on sentence ({} words): split it here so it is easier to read.",
                words.len()
            ),
            suggestions: vec![rep],
            priority: 60,
        });
        last_split = si;
        made += 1;
    }

    if made == 0 && words.len() >= opt.long_sentence_words {
        out.push(RawIssue {
            kind: IssueKind::RunOn,
            rule: "LongSentence",
            start: t[words[0]].s,
            end: t[b - 1].e,
            message: format!(
                "This sentence is {} words long. Consider splitting it.",
                words.len()
            ),
            suggestions: vec![],
            priority: NOTE_PRIORITY,
        });
    }
}

/// Suggest a paragraph break near the middle of a long paragraph.
fn long_paragraph(ctx: &Ctx, sents: &[(usize, usize)], opt: &Options, out: &mut Vec<RawIssue>) {
    if sents.len() < opt.long_paragraph_sentences {
        return;
    }
    let counts: Vec<usize> = sents.iter().map(|&(a, b)| words_in(ctx, a, b).len()).collect();
    let total: usize = counts.iter().sum();
    if total < opt.long_paragraph_words {
        return;
    }
    let mut acc = 0;
    let mut best = (usize::MAX, 0usize);
    for (i, c) in counts.iter().enumerate().take(sents.len() - 1) {
        acc += c;
        let diff = acc.abs_diff(total - acc);
        if diff < best.0 {
            best = (diff, i);
        }
    }
    let i = best.1;
    let gap_s = ctx.toks[sents[i].1 - 1].e;
    let gap_e = ctx.toks[sents[i + 1].0].s;
    if gap_e <= gap_s {
        return;
    }
    out.push(RawIssue {
        kind: IssueKind::Formatting,
        rule: "LongParagraph",
        start: gap_s,
        end: gap_e,
        message: format!(
            "Long paragraph ({total} words): start a new paragraph here."
        ),
        suggestions: vec!["\n\n".into()],
        priority: 80,
    });
}

// ----------------------------------------------------- punctuation spacing

fn punctuation_spacing(ctx: &Ctx, out: &mut Vec<RawIssue>) {
    let t = &ctx.toks;
    let c = ctx.c;
    for i in 0..t.len() {
        let tok = t[i];
        if tok.k != K::Punct {
            continue;
        }
        let ch = ctx.first_char(&tok);
        if !matches!(ch, ',' | '.' | ';' | ':' | '!' | '?') {
            continue;
        }
        let next = t.get(i + 1).copied();
        let next_is_word = next.is_some_and(|n| n.k == K::Word);

        // " ," / " ." -> "," (and add a space after when a word follows).
        if i >= 2 && t[i - 1].k == K::Space && t[i - 2].k == K::Word {
            let ellipsis = ch == '.' && next.is_some_and(|n| n.k == K::Punct && c[n.s] == '.');
            let next_ok = next.is_none_or(|n| matches!(n.k, K::Space | K::Newline | K::Word));
            if !ellipsis && next_ok {
                let rep = if next_is_word { format!("{ch} ") } else { ch.to_string() };
                let what = match ch {
                    ',' => "comma",
                    '.' => "period",
                    ';' => "semicolon",
                    ':' => "colon",
                    '!' => "exclamation mark",
                    _ => "question mark",
                };
                out.push(RawIssue {
                    kind: IssueKind::Formatting,
                    rule: "SpaceBeforePunctuation",
                    start: t[i - 1].s,
                    end: tok.e,
                    message: format!("Remove the space before the {what}."),
                    suggestions: vec![rep],
                    priority: 28,
                });
                continue;
            }
        }

        // "end.Next" -> "end. Next"; "a,b" -> "a, b"
        if next_is_word && i >= 1 && t[i - 1].k == K::Word {
            let n = next.unwrap();
            let prev = t[i - 1];
            let prev_digit = c[prev.e - 1].is_ascii_digit();
            let next_digit = c[n.s].is_ascii_digit();
            if prev_digit && next_digit {
                continue; // 3.14, 1,000, 10:30
            }
            let fire = match ch {
                '.' => {
                    c[n.s].is_uppercase()
                        && prev.e - prev.s >= 2
                        && c[prev.e - 1].is_lowercase()
                }
                ',' | ';' | '!' | '?' => c[n.s].is_alphabetic(),
                ':' => c[n.s].is_alphabetic() && n.e - n.s > 1,
                _ => false,
            };
            if fire {
                out.push(RawIssue {
                    kind: IssueKind::Formatting,
                    rule: "MissingSpaceAfterPunctuation",
                    start: tok.s,
                    end: tok.e,
                    message: "Add a space after this punctuation mark.".into(),
                    suggestions: vec![format!("{ch} ")],
                    priority: 28,
                });
            }
        }
    }
}

// ------------------------------------------------------------- word mix-ups

fn word_mixups(ctx: &Ctx, out: &mut Vec<RawIssue>) {
    let t = &ctx.toks;
    // Indices of word tokens, with "is next thing end-of-clause" info.
    let words: Vec<usize> = (0..t.len()).filter(|&i| t[i].k == K::Word).collect();
    for (wi, &i) in words.iter().enumerate() {
        let w = ctx.lower(&t[i]);
        let next_idx = words.get(wi + 1).copied();
        // Is the next token (after spaces) a word directly, with no punctuation between?
        let next_word = next_idx.filter(|&n| (i + 1..n).all(|k| t[k].k == K::Space));
        let nw = next_word.map(|n| ctx.lower(&t[n]));
        let nw = nw.as_deref();
        let followed_by_break = {
            let mut k = i + 1;
            while k < t.len() && t[k].k == K::Space {
                k += 1;
            }
            k >= t.len()
                || t[k].k == K::Newline
                || (t[k].k == K::Punct && matches!(ctx.first_char(&t[k]), '.' | '!' | '?' | ',' | ';'))
        };
        let orig = ctx.text(&t[i]);

        let fix: Option<(&str, &str)> = match w.as_str() {
            "their" => match nw {
                Some("is" | "are" | "was" | "were" | "isn't" | "aren't" | "wasn't" | "weren't")
                | Some("has" | "have" | "had" | "will" | "would" | "should" | "could" | "might") => {
                    Some(("there", "Use \"there\" here (as in \"there is\"), not the possessive \"their\"."))
                }
                Some("going" | "gonna" | "coming" | "doing" | "getting" | "being" | "not" | "trying"
                    | "always" | "never" | "so" | "really" | "very" | "too") => {
                    Some(("they're", "Use \"they're\" (they are) here, not the possessive \"their\"."))
                }
                None if followed_by_break && wi > 0 => {
                    let prev = ctx.lower(&t[words[wi - 1]]);
                    if matches!(prev.as_str(), "over" | "in" | "out" | "up" | "down" | "went" | "go" | "get" | "got" | "from" | "here" | "stay" | "sit" | "be" | "been" | "live" | "lives" | "lived") {
                        Some(("there", "Use \"there\" for a place, not the possessive \"their\"."))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            "its" => match nw {
                Some("a" | "an" | "the" | "not" | "going" | "gonna" | "been" | "so" | "very"
                    | "really" | "just" | "okay" | "ok" | "fine" | "true" | "my" | "your" | "about"
                    | "like" | "getting" | "coming" | "raining" | "too" | "also" | "always"
                    | "never" | "only" | "still" | "almost" | "probably" | "definitely" | "actually"
                    | "important" | "hard" | "easy" | "impossible" | "possible" | "late" | "early"
                    | "over" | "done" | "all") => {
                    Some(("it's", "Use \"it's\" (it is / it has) here; \"its\" is possessive."))
                }
                _ => None,
            },
            "your" => match nw {
                Some("welcome" | "right" | "wrong" | "going" | "gonna" | "not" | "being" | "so"
                    | "very" | "the" | "a" | "an" | "too" | "coming" | "doing" | "getting"
                    | "always" | "never" | "really" | "sure" | "absolutely" | "correct" | "kidding"
                    | "awesome" | "amazing" | "great" | "probably" | "definitely" | "here") => {
                    Some(("you're", "Use \"you're\" (you are) here; \"your\" is possessive."))
                }
                _ => None,
            },
            "alot" => Some(("a lot", "\"A lot\" is two words.")),
            "could" | "would" | "should" | "must" | "might" if nw == Some("of") => {
                // handled below as a two-word span
                if let Some(n) = next_word {
                    out.push(RawIssue {
                        kind: IssueKind::Grammar,
                        rule: "ModalOf",
                        start: t[n].s,
                        end: t[n].e,
                        message: format!("Use \"{w} have\", not \"{w} of\"."),
                        suggestions: vec![match_case("have", &ctx.text(&t[n]))],
                        priority: 22,
                    });
                }
                None
            }
            _ => None,
        };
        if let Some((rep, msg)) = fix {
            out.push(RawIssue {
                kind: IssueKind::Grammar,
                rule: "WordMixup",
                start: t[i].s,
                end: t[i].e,
                message: msg.into(),
                suggestions: vec![match_case(rep, &orig)],
                priority: 22,
            });
        }
    }
}
