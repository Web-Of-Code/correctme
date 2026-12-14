//! CorrectME app.
//!
//!   correctme-app                     run: live underlines in the focused field,
//!                                     tray icon (one copy per user session)
//!   correctme-app --install [--quiet] install for this user (see install.rs);
//!                                     an exe named *setup*.exe does this when
//!                                     opened with no arguments
//!   correctme-app --uninstall [--quiet]
//!   correctme-app --overlay-fields EXE[:TITLE] [SECONDS] [-v]
//!                     [--card N] [--click LABEL]
//!                                     underline the fields of EXE without
//!                                     needing focus (testing); optionally
//!                                     open the card for issue N and click
//!                                     the button labelled LABEL
//!   CM_DRYRUN=1        select but never type when applying a fix
//!
//! Probes (phase 2):
//!   correctme-app --watch [SECONDS]   follow the focused field; log text,
//!                                     caret, issues and whether each issue
//!                                     maps to the right screen position
//!   correctme-app --scan EXE          inspect every text element in the
//!                                     visible windows of EXE (no focus needed)
//!
//! Results go to stdout and to logs/coverage.md (rewritten as data arrives).
//!
//! The exe uses the Windows subsystem (no console window at start-up). When
//! started from a console it attaches to it, so `-v` and the probes still
//! print; redirected output works as usual.

#![windows_subsystem = "windows"]

mod apply;
mod card;
mod dict;
mod install;
mod model;
mod overlay;
mod settings;
mod tracker;
mod tray;
mod ui;
mod uia;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use correctme_core::{Engine, Issue, Options};
use uia::{range_rects, range_text, Paragraph, Rect, TextField, Uia};

#[derive(Default, Clone)]
struct Coverage {
    fields: u32,
    text_pattern: bool,
    value_only: bool,
    caret: bool,
    paragraph: bool,
    issues_checked: u32,
    issues_matched: u32,
    issues_with_rects: u32,
    best_check_ms: Option<f64>,
    framework: String,
    control: String,
    note: String,
}

struct Report {
    rows: BTreeMap<String, Coverage>,
    path: std::path::PathBuf,
}

impl Report {
    fn new() -> Self {
        let dir = std::path::PathBuf::from("logs");
        let _ = std::fs::create_dir_all(&dir);
        Self { rows: BTreeMap::new(), path: dir.join("coverage.md") }
    }

    fn row(&mut self, key: &str) -> &mut Coverage {
        self.rows.entry(key.to_string()).or_default()
    }

    fn save(&self) {
        let mut s = String::from(
            "# CorrectME coverage\n\n| App | Framework / control | Text pattern | Caret | Paragraph | Issues mapped | With rects | Check ms | Note |\n|---|---|---|---|---|---|---|---|---|\n",
        );
        for (k, c) in &self.rows {
            let tp = if c.text_pattern {
                "yes"
            } else if c.value_only {
                "value only"
            } else {
                "no"
            };
            let _ = writeln!(
                s,
                "| {k} | {} / {} | {tp} | {} | {} | {}/{} | {}/{} | {} | {} |",
                c.framework,
                c.control,
                yn(c.caret),
                yn(c.paragraph),
                c.issues_matched,
                c.issues_checked,
                c.issues_with_rects,
                c.issues_checked,
                c.best_check_ms.map(|m| format!("{m:.1}")).unwrap_or_else(|| "-".into()),
                c.note
            );
        }
        let _ = std::fs::write(&self.path, s);
    }
}

fn yn(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

fn main() {
    // Physical pixels everywhere, matching UI Automation rectangles.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    attach_console();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.iter().any(|a| a == "-v");
    args.retain(|a| a != "-v");
    let quiet = args.iter().any(|a| a == "--quiet");
    args.retain(|a| a != "--quiet");
    if args.is_empty() && launched_as_setup() {
        install::install(quiet);
        return;
    }
    let mut script = ui::Script::default();
    if let Some(i) = args.iter().position(|a| a == "--card") {
        script.card = args.get(i + 1).cloned();
        args.drain(i..(i + 2).min(args.len()));
    }
    if let Some(i) = args.iter().position(|a| a == "--click") {
        script.click = args.get(i + 1).cloned();
        args.drain(i..(i + 2).min(args.len()));
    }
    match args.first().map(String::as_str) {
        None | Some("--run") => {
            if !single_instance() {
                if verbose {
                    println!("CorrectME is already running");
                }
                return;
            }
            run_app(tracker::Source::Focus, None, verbose, script);
            return;
        }
        Some("--install") => {
            install::install(quiet);
            return;
        }
        Some("--uninstall") => {
            install::uninstall(quiet);
            return;
        }
        Some("--mem") => {
            println!("start          {:.1} MB", mem_mb());
            let mut e = Engine::new(Options::default());
            println!("engine ready   {:.1} MB", mem_mb());
            let text = std::fs::read_to_string("samples/long.txt").unwrap_or_default();
            for _ in 0..5 {
                e.check(&text);
            }
            println!("after checks   {:.1} MB", mem_mb());
            let _u = Uia::new();
            println!("uia ready      {:.1} MB", mem_mb());
            trim_working_set();
            println!("trimmed        {:.1} MB", mem_mb());
            let short = "i went to the  store yesterday , and i buyed some apples .It was realy fun. Their going too the park tomorow, i think its gonna rain.";
            for _ in 0..50 {
                e.check(short);
            }
            println!("50 short checks {:.1} MB", mem_mb());
            for _ in 0..3 {
                e.check(&text);
            }
            println!("3 long checks  {:.1} MB", mem_mb());
            return;
        }
        Some("--overlay-fields") => {
            let exe = args.get(1).expect("--overlay-fields needs an exe name").clone();
            let secs = args.get(2).and_then(|s| s.parse::<u64>().ok());
            run_app(tracker::Source::Fields(exe), secs.map(Duration::from_secs), verbose, script);
            return;
        }
        _ => {}
    }
    let uia = Uia::new().expect("UI Automation unavailable");
    match args.first().map(String::as_str) {
        Some("--scan") => {
            let exe = args.get(1).expect("--scan needs an exe name, e.g. claude.exe");
            scan(&uia, exe);
        }
        Some("--fields") => {
            let exe = args.get(1).expect("--fields needs an exe name, e.g. chrome.exe");
            let secs = args.get(2).and_then(|s| s.parse::<u64>().ok()).unwrap_or(10);
            fields(&uia, exe, Duration::from_secs(secs));
        }
        Some("--watch") => {
            let secs = args.get(1).and_then(|s| s.parse::<u64>().ok());
            watch(&uia, secs.map(Duration::from_secs));
        }
        None | Some(_) => {
            eprintln!("unknown option; see the header of src/main.rs for usage");
            std::process::exit(2);
        }
    }
}

/// Map each issue to a UIA range, compare the text there with what the engine
/// saw, and collect rectangles. Returns (checked, matched, with_rects).
fn verify_issues(para: &Paragraph, issues: &[Issue], log: bool) -> (u32, u32, u32) {
    let (mut checked, mut matched, mut rects_n) = (0, 0, 0);
    for i in issues.iter().take(8) {
        if i.found.trim().is_empty() {
            continue; // whitespace-only issues are hard to compare
        }
        checked += 1;
        let (s, e) = i.range.utf16;
        let Some(r) = para.sub_range(s, e) else {
            if log {
                println!("    ! cannot build range for {:?}", i.found);
            }
            continue;
        };
        let got = range_text(&r).unwrap_or_default();
        let ok = got == i.found;
        let rects: Vec<Rect> = range_rects(&r);
        if ok {
            matched += 1;
        }
        if !rects.is_empty() {
            rects_n += 1;
        }
        if log {
            let rect = rects
                .first()
                .map(|r| format!("({:.0},{:.0} {:.0}x{:.0})", r.x, r.y, r.w, r.h))
                .unwrap_or_else(|| "no rect".into());
            println!(
                "    {:<10} {:?} -> {:?}  at {}  {}",
                i.kind.as_str(),
                i.found,
                i.suggestions.first().map(String::as_str).unwrap_or(""),
                rect,
                if ok { "MATCH" } else { "MISMATCH" }
            );
            if !ok {
                println!("      range text was {got:?}");
            }
        }
    }
    (checked, matched, rects_n)
}

/// Real input fields only: Edit controls anywhere, Document controls outside
/// browsers (Word, Notepad). A browser's page Document is not an input.
fn is_editable(f: &TextField) -> bool {
    let i = &f.info;
    !i.is_readonly
        && (i.control_name() == "Edit"
            || (i.control_name() == "Document" && i.framework != "Chrome" && i.framework != "Gecko"))
}

/// Watch the Edit fields of `exe` without needing keyboard focus: caret comes
/// from each field's selection. Used for testing while another app has focus.
fn fields(uia: &Uia, exe: &str, dur: Duration) {
    let mut engine = Engine::new(Options::default());
    let mut report = Report::new();
    let t0 = Instant::now();
    let mut seen: BTreeMap<(usize, usize), String> = BTreeMap::new();
    while t0.elapsed() < dur {
        for (wi, h) in uia::windows_of(exe).into_iter().enumerate() {
            uia::wake_chromium(uia, h);
            let Ok(root) = (unsafe { uia.auto.ElementFromHandle(h) }) else { continue };
            let mut elems = uia.text_elements(&root);
            for k in uia::edit_children(h) {
                if let Ok(e) = unsafe { uia.auto.ElementFromHandle(k) } {
                    if !elems.iter().any(|x| uia.same(x, &e)) {
                        elems.push(e);
                    }
                }
            }
            for (ei, e) in elems.iter().enumerate() {
                let Some(f) = uia.text_field(e).filter(is_editable) else { continue };
                let Some(para) = f.paragraph() else {
                    continue;
                };
                let sig = format!("{:?}|{:?}", para.text, para.caret);
                if seen.get(&(wi, ei)) == Some(&sig) {
                    continue;
                }
                seen.insert((wi, ei), sig);
                let t = Instant::now();
                let issues = engine.check(&para.text);
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "
[field] {} {} name={:?} caret={:?} {} issue(s) {:.1} ms: {:?}",
                    f.info.process,
                    f.info.control_name(),
                    trunc(&f.info.name, 30),
                    para.caret,
                    issues.len(),
                    ms,
                    trunc(&para.text, 70)
                );
                let (c, m, r) = verify_issues(&para, &issues, true);
                let key = format!("{} ({}) [fields]", f.info.process, f.info.window_class);
                let row = report.row(&key);
                row.fields += 1;
                row.text_pattern = true;
                row.paragraph = true;
                row.caret |= para.caret.is_some();
                row.framework = f.info.framework.clone();
                row.control = f.info.control_name().into();
                row.issues_checked += c;
                row.issues_matched += m;
                row.issues_with_rects += r;
                row.best_check_ms = Some(row.best_check_ms.map_or(ms, |b: f64| b.min(ms)));
            }
        }
        report.save();
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn key_for(f: &TextField) -> String {
    format!("{} ({})", f.info.process, f.info.window_class)
}

fn watch(uia: &Uia, limit: Option<Duration>) {
    println!("CorrectME probe: click into text fields and type. Ctrl+C to stop.");
    println!("Coverage table: logs/coverage.md\n");
    let t0 = Instant::now();
    let mut engine = Engine::new(Options::default());
    println!("engine ready in {:.0?}", t0.elapsed());
    let mut report = Report::new();
    let own_pid = std::process::id();

    let mut last_focus = None;
    let mut field: Option<TextField> = None;
    let mut last_text = String::new();
    let mut last_caret: Option<usize> = None;
    let mut changed_at: Option<Instant> = None;
    let mut checked_text = String::new();

    loop {
        if limit.is_some_and(|l| t0.elapsed() > l) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        let Ok(focus) = uia.focused() else { continue };

        let focus_changed = match &last_focus {
            Some(prev) => !uia.same(prev, &focus),
            None => true,
        };
        if focus_changed {
            last_focus = Some(focus.clone());
            field = uia.text_field(&focus).filter(is_editable);
            last_text.clear();
            checked_text.clear();
            last_caret = None;
            match &field {
                Some(f) if f.info.pid != own_pid => {
                    let i = &f.info;
                    println!(
                        "\n[focus] {} class={} fw={} control={} name={:?} text={} text2={} value={}{}",
                        i.process,
                        i.window_class,
                        i.framework,
                        i.control_name(),
                        trunc(&i.name, 40),
                        yn(i.has_text),
                        yn(i.has_text2),
                        yn(i.has_value),
                        if i.is_password { " PASSWORD(skipped)" } else { "" }
                    );
                    let key = key_for(f);
                    let row = report.row(&key);
                    row.fields += 1;
                    row.framework = i.framework.clone();
                    row.control = i.control_name().into();
                    row.text_pattern |= i.has_text || i.has_text2;
                    row.value_only |= !(i.has_text || i.has_text2) && i.has_value;
                    report.save();
                }
                Some(_) => field = None,
                None => {
                    // Not a text field; stay quiet.
                }
            }
        }

        let Some(f) = &field else { continue };
        if f.info.is_password || f.info.is_readonly {
            continue;
        }
        let key = key_for(f);
        let Some(para) = f.paragraph() else {
            if f.info.has_value && !(f.info.has_text || f.info.has_text2) {
                let v = f.value_text().unwrap_or_default();
                if v != last_text {
                    println!("  [value] {:?}  (no positions available)", trunc(&v, 80));
                    last_text = v;
                }
            }
            continue;
        };
        {
            let row = report.row(&key);
            row.paragraph = true;
            row.caret |= para.caret.is_some();
        }
        if para.text != last_text || para.caret != last_caret {
            last_text = para.text.clone();
            last_caret = para.caret;
            changed_at = Some(Instant::now());
        }
        // Debounce: check 300 ms after the last change.
        if changed_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(300))
            && para.text != checked_text
        {
            changed_at = None;
            checked_text = para.text.clone();
            let t = Instant::now();
            let issues = engine.check(&para.text);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            println!(
                "  [para] {} chars, caret={:?}, {} issue(s) in {:.1} ms: {:?}",
                para.text.encode_utf16().count(),
                para.caret,
                issues.len(),
                ms,
                trunc(&para.text, 70)
            );
            let (c, m, r) = verify_issues(&para, &issues, true);
            let row = report.row(&key);
            row.issues_checked += c;
            row.issues_matched += m;
            row.issues_with_rects += r;
            row.best_check_ms = Some(row.best_check_ms.map_or(ms, |b: f64| b.min(ms)));
            report.save();
        }
    }
    report.save();
}

fn scan(uia: &Uia, exe: &str) {
    let mut engine = Engine::new(Options::default());
    let mut report = Report::new();
    let wins = uia::windows_of(exe);
    println!("{} visible window(s) for {exe}", wins.len());
    for h in wins {
        let Ok(root) = (unsafe { uia.auto.ElementFromHandle(h) }) else {
            println!("  window {:?}: no UIA element", h.0);
            continue;
        };
        let title = unsafe { root.CurrentName().map(|b| b.to_string()).unwrap_or_default() };
        println!("\nwindow {:?} class={} title={:?}", h.0, uia::class_name(h), trunc(&title, 60));
        let t = Instant::now();
        let elems = uia.text_elements(&root);
        println!("  {} element(s) with TextPattern (search {:.0?})", elems.len(), t.elapsed());
        let only_edit = std::env::var("CM_ALL").is_err();
        for e in elems.iter() {
            let Some(f) = uia.text_field(e) else { continue };
            let i = &f.info;
            if only_edit && (i.control_name() != "Edit" || i.is_readonly) {
                continue;
            }
            let Some(doc) = f.document_range() else { continue };
            let text = range_text(&doc).unwrap_or_default();
            let editable = matches!(i.control_name(), "Edit" | "Document") && !i.is_readonly;
            println!(
                "  - {} fw={} name={:?} text2={} editable~{} len={} {:?}",
                i.control_name(),
                i.framework,
                trunc(&i.name, 30),
                yn(i.has_text2),
                yn(editable),
                text.encode_utf16().count(),
                trunc(&text, 60)
            );
            if text.trim().is_empty() || text.len() > 4000 {
                continue;
            }
            let para = Paragraph { range: doc, text: text.clone(), caret: None };
            let issues = engine.check(&text);
            let (c, m, r) = verify_issues(&para, &issues, true);
            let key = format!("{} ({}) [scan]", i.process, uia::class_name(h));
            let row = report.row(&key);
            row.fields += 1;
            row.text_pattern = true;
            row.framework = i.framework.clone();
            row.control = i.control_name().into();
            row.issues_checked += c;
            row.issues_matched += m;
            row.issues_with_rects += r;
        }
    }
    report.save();
}

fn trunc(s: &str, n: usize) -> String {
    let s = s.replace('\n', "⏎").replace('\r', "");
    if s.chars().count() > n {
        s.chars().take(n).collect::<String>() + "…"
    } else {
        s
    }
}

/// Overlay window on this thread, tracker on a worker thread.
fn run_app(source: tracker::Source, limit: Option<Duration>, verbose: bool, script: ui::Script) {
    use std::sync::{mpsc, Arc, Mutex};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    let shared: model::Shared = Arc::new(Mutex::new(model::View::default()));
    let worker_shared = shared.clone();
    let (tx, rx) = mpsc::channel::<model::Command>();
    ui::run(shared, tx, script, move |hwnd| {
        let hwnd_raw = hwnd.0 as isize;
        std::thread::spawn(move || {
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let mut tr = match tracker::Tracker::new(source) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("tracker: {e}");
                    return;
                }
            };
            tr.verbose = verbose;
            // Start-up touched the whole dictionary; let Windows page it out.
            trim_working_set();
            if verbose {
                println!("CorrectME running. Ctrl+C to stop.");
            }
            let t0 = Instant::now();
            if verbose {
                // Watchdog: report the step a tick is stuck in.
                std::thread::spawn(|| {
                    let mut prev = (usize::MAX, 0u32);
                    loop {
                        std::thread::sleep(Duration::from_millis(1000));
                        let s = tracker::STEP.load(std::sync::atomic::Ordering::Relaxed);
                        prev = if s == prev.0 { (s, prev.1 + 1) } else { (s, 0) };
                        if prev.1 == 3 && s != 0 {
                            println!("  [watchdog] tracker stuck in step {s} for 3 s");
                        }
                    }
                });
            }
            let mut last = model::View::default();
            loop {
                let t = Instant::now();
                while let Ok(cmd) = rx.try_recv() {
                    tr.handle(cmd);
                }
                let view = tr.tick();
                tracker::STEP.store(0, std::sync::atomic::Ordering::Relaxed);
                if view != last {
                    if verbose && view.marks.len() != last.marks.len() {
                        println!("  {} mark(s) (tick {:.1} ms)", view.marks.len(), t.elapsed().as_secs_f64() * 1000.0);
                    }
                    *worker_shared.lock().unwrap() = view.clone();
                    last = view;
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), overlay::WM_APP_REDRAW, WPARAM(0), LPARAM(0));
                    }
                }
                if limit.is_some_and(|l| t0.elapsed() > l) {
                    if verbose {
                        println!("  time limit reached; closing");
                    }
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    return;
                }
                std::thread::sleep(tr.interval().saturating_sub(t.elapsed()));
            }
        });
    });
    if verbose {
        println!("  window loop ended");
    }
    // The window loop has ended. End the process directly rather than wait on
    // a UI Automation call the worker may be in the middle of.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        use std::io::Write;
        let _ = std::io::stdout().flush();
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    }
}

/// Windows-subsystem exe started from a console: print to that console,
/// unless output is already redirected (pipes and files work as is).
fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
    unsafe {
        let redirected = GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
        if !redirected {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Opened as `CorrectME-Setup.exe` (any exe whose name contains "setup").
fn launched_as_setup() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_lowercase()))
        .is_some_and(|s| s.contains("setup"))
}

/// False when another CorrectME already runs in this user session.
fn single_instance() -> bool {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    unsafe {
        match CreateMutexW(None, false, windows::core::w!("Local\\CorrectME.Running")) {
            // The handle is kept open for the life of the process.
            Ok(_h) => GetLastError() != ERROR_ALREADY_EXISTS,
            Err(_) => true,
        }
    }
}

fn mem_mb() -> f64 {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS::default();
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size_of::<PROCESS_MEMORY_COUNTERS>() as u32);
    }
    c.WorkingSetSize as f64 / 1_048_576.0
}

/// Let Windows page out memory we touched only during start-up (most of the
/// dictionary). Pages fault back in on demand.
pub fn trim_working_set() {
    use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}
