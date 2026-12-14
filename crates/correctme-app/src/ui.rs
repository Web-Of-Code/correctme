//! UI thread: owns the overlay and the card, runs the message loop, and turns
//! mouse hover over an underline into a suggestion card.

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{card, tray};
use crate::model::{Command, Shared, View};
use crate::overlay::{Overlay, WM_APP_REDRAW};

const HOVER_TIMER: usize = 1;
const DWELL: Duration = Duration::from_millis(350);
const LINGER: Duration = Duration::from_millis(450);

/// Scripted test: open the card for issue `card` once the view has it, then
/// click the button whose label contains `click` (via posted messages, not
/// the real mouse).
#[derive(Clone, Default)]
pub struct Script {
    /// Issue index, or the issue's text.
    pub card: Option<String>,
    pub click: Option<String>,
}

struct Hover {
    over: Option<(usize, Instant)>,
    last_inside: Instant,
    /// Scripted tests keep the card open until this time.
    pinned_until: Option<Instant>,
}

pub fn run(shared: Shared, tx: Sender<Command>, script: Script, on_ready: impl FnOnce(HWND)) {
    let mut ov = match Overlay::new() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("overlay: {e}");
            return;
        }
    };
    if let Err(e) = card::init(tx.clone()) {
        eprintln!("card: {e}");
        return;
    }
    if let Err(e) = tray::init(tx) {
        eprintln!("tray: {e}");
    }
    on_ready(ov.hwnd);
    let mut view = View::default();
    let mut hover = Hover { over: None, last_inside: Instant::now(), pinned_until: None };
    let mut script = script;
    let mut script_shown_at: Option<Instant> = None;
    unsafe {
        SetTimer(Some(ov.hwnd), HOVER_TIMER, 50, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_APP_REDRAW {
                view = shared.lock().map(|v| v.clone()).unwrap_or_default();
                ov.show(&view.marks);
                tray::note_app(view.app.as_deref());
                // Card for an issue that no longer exists: close it.
                if let Some(ci) = card::shown_issue() {
                    if view.find(&ci.key).is_none() {
                        card::hide();
                    }
                }
                continue;
            }
            if msg.message == WM_TIMER && msg.hwnd == ov.hwnd && msg.wParam.0 == HOVER_TIMER {
                on_hover_tick(&view, &mut hover);
                if run_script(&view, &mut script, &mut script_shown_at) {
                    hover.pinned_until = Some(Instant::now() + Duration::from_secs(5));
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    tray::remove();
}

fn on_hover_tick(view: &View, hv: &mut Hover) {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return;
    }
    let now = Instant::now();
    if hv.pinned_until.is_some_and(|t| now < t) {
        return;
    }
    let under = view.marks.iter().find(|m| {
        pt.x >= m.x - 1 && pt.x <= m.x + m.w + 1 && pt.y >= m.y && pt.y <= m.y + m.h + 4
    });

    if let Some(ci) = card::shown_issue() {
        let on_same = under.is_some_and(|m| view.issues.get(m.issue).is_some_and(|i| i.key == ci.key));
        if on_same || card::contains(pt) {
            hv.last_inside = now;
            return;
        }
        if now.duration_since(hv.last_inside) < LINGER {
            return;
        }
        card::hide();
    }

    match under {
        Some(m) => {
            match hv.over {
                Some((i, since)) if i == m.issue => {
                    if now.duration_since(since) >= DWELL {
                        if let Some(issue) = view.issues.get(m.issue) {
                            card::show(issue, m);
                            hv.last_inside = now;
                        }
                    }
                }
                _ => hv.over = Some((m.issue, now)),
            }
        }
        None => hv.over = None,
    }
}

/// Returns true when it just opened the card.
fn run_script(view: &View, s: &mut Script, shown_at: &mut Option<Instant>) -> bool {
    if let Some(want) = s.card.clone() {
        let n = want.parse::<usize>().ok().or_else(|| view.issues.iter().position(|i| i.key.found == want));
        if let Some(m) = n.and_then(|n| view.marks.iter().find(|m| m.issue == n)) {
            let n = m.issue;
            if let Some(issue) = view.issues.get(n) {
                card::show(issue, m);
                println!("[script] card shown for {:?}", issue.key.found);
                s.card = None;
                *shown_at = Some(Instant::now());
                return true;
            }
        }
        return false;
    }
    let Some(label) = s.click.clone() else { return false };
    if !shown_at.is_some_and(|t| t.elapsed() > Duration::from_millis(1500)) {
        return false;
    }
    if let (Some(h), Some((x, y))) = (card::hwnd(), card::button_center(&label)) {
        let lp = LPARAM(((y as u16 as isize) << 16) | (x as u16 as isize));
        unsafe {
            let _ = PostMessageW(Some(h), WM_MOUSEMOVE, WPARAM(0), lp);
            let _ = PostMessageW(Some(h), WM_LBUTTONUP, WPARAM(0), lp);
        }
        println!("[script] clicked {label:?}");
    } else {
        println!("[script] no button {label:?}");
    }
    s.click = None;
    false
}
