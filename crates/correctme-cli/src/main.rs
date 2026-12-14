//! `correctme` — command-line front end for the CorrectME engine.
//!
//! Usage:
//!   correctme [FILE|-]            list issues (reads stdin when FILE is - or missing)
//!   correctme --fix [FILE|-]      print the text with every first suggestion applied
//!   correctme --json [FILE|-]     issues as JSON lines
//!   correctme --bench [FILE|-]    timing: engine start-up and per-check latency
//!   correctme --words a,b,c ...   extra accepted words for this run

use std::io::Read;
use std::time::Instant;

use correctme_core::{Engine, Options};

fn main() {
    let mut fix = false;
    let mut json = false;
    let mut bench = false;
    let mut words: Vec<String> = Vec::new();
    let mut path: Option<String> = None;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--fix" => fix = true,
            "--json" => json = true,
            "--bench" => bench = true,
            "--words" => {
                if let Some(w) = args.next() {
                    words.extend(w.split(',').map(|s| s.trim().to_string()));
                }
            }
            "-h" | "--help" => {
                println!("{}", include_str!("main.rs").lines().skip(2).take(6).map(|l| l.trim_start_matches("//!").trim_start_matches(' ')).collect::<Vec<_>>().join("\n"));
                return;
            }
            _ => path = Some(a),
        }
    }

    let text = match path.as_deref() {
        None | Some("-") => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).expect("read stdin");
            s
        }
        Some(p) => std::fs::read_to_string(p).unwrap_or_else(|e| {
            eprintln!("correctme: cannot read {p}: {e}");
            std::process::exit(2);
        }),
    };
    let text = text.replace("\r\n", "\n");

    let t0 = Instant::now();
    let mut engine = Engine::with_user_words(Options::default(), words);
    let startup = t0.elapsed();

    if bench {
        let t1 = Instant::now();
        let first = engine.check(&text);
        let first_t = t1.elapsed();
        let n = 20;
        let t2 = Instant::now();
        for _ in 0..n {
            std::hint::black_box(engine.check(&text));
        }
        let avg = t2.elapsed() / n;
        println!(
            "chars={} issues={} startup={:.0?} first_check={:.1?} avg_check={:.1?}",
            text.chars().count(),
            first.len(),
            startup,
            first_t,
            avg
        );
        return;
    }

    if fix {
        print!("{}", engine.fix_all(&text));
        return;
    }

    let issues = engine.check(&text);
    if json {
        for i in &issues {
            println!(
                "{}",
                serde_json::json!({
                    "kind": i.kind.as_str(),
                    "rule": i.rule,
                    "chars": [i.range.chars.0, i.range.chars.1],
                    "utf16": [i.range.utf16.0, i.range.utf16.1],
                    "found": i.found,
                    "message": i.message,
                    "suggestions": i.suggestions,
                })
            );
        }
        return;
    }
    if issues.is_empty() {
        println!("No issues.");
        return;
    }
    for i in &issues {
        let sugg = if i.suggestions.is_empty() {
            String::new()
        } else {
            format!(
                "  ->  {}",
                i.suggestions
                    .iter()
                    .take(3)
                    .map(|s| format!("{s:?}"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
        };
        let found: String = if i.found.chars().count() > 40 {
            i.found.chars().take(37).collect::<String>() + "..."
        } else {
            i.found.clone()
        };
        println!(
            "{:>5}-{:<5} {:<10} {:?}{}\n            {} [{}]",
            i.range.chars.0,
            i.range.chars.1,
            i.kind.as_str(),
            found,
            sugg,
            i.message,
            i.rule
        );
    }
    println!("{} issue(s).", issues.len());
}
