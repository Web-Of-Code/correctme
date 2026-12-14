//! The suggestion card: a small topmost popup next to an underline with the
//! message, up to three fixes, and Ignore / Add to dictionary.
//!
//! It never takes focus (`WS_EX_NOACTIVATE`, `MA_NOACTIVATE`), so the caret
//! and selection stay in the app being corrected. Drawn with GDI in physical
//! pixels, scaled by the monitor's DPI.

use std::cell::RefCell;
use std::sync::mpsc::Sender;

use correctme_core::IssueKind;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::model::{CardIssue, Command, Mark};
use crate::overlay::color;

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Apply(String),
    Ignore,
    AddWord,
}

struct Button {
    rect: RECT, // client coordinates
    label: String,
    action: Action,
    primary: bool,
}

struct State {
    hwnd: HWND,
    tx: Sender<Command>,
    issue: Option<CardIssue>,
    /// Screen rectangle of the card while shown.
    screen: RECT,
    buttons: Vec<Button>,
    hover: Option<usize>,
    scale: f32,
    title_font: HFONT,
    body_font: HFONT,
    button_font: HFONT,
    header_h: i32,
    message_rect: RECT,
}

thread_local! {
    static CARD: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn kind_label(k: IssueKind) -> &'static str {
    match k {
        IssueKind::Spelling => "Spelling",
        IssueKind::Grammar => "Grammar",
        IssueKind::RunOn => "Run-on sentence",
        IssueKind::Formatting => "Formatting",
    }
}

/// Human-readable form of a replacement.
pub fn suggestion_label(rep: &str) -> String {
    match rep {
        "" => "Remove".into(),
        " " => "Use one space".into(),
        "\n\n" => "Start a new paragraph".into(),
        r if r.trim().is_empty() => "Fix spacing".into(),
        r => r.trim_start_matches(' ').replace('\n', "⏎"),
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

unsafe fn font(px: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            w!("Segoe UI"),
        )
    }
}

/// Create the (hidden) card window. Call once on the UI thread.
pub fn init(tx: Sender<Command>) -> windows::core::Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            hCursor: LoadCursorW(None, IDC_HAND)?,
            lpszClassName: w!("CorrectME.Card"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("CorrectME.Card"),
            w!("CorrectME suggestion"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        CARD.with(|c| {
            *c.borrow_mut() = Some(State {
                hwnd,
                tx,
                issue: None,
                screen: RECT::default(),
                buttons: Vec::new(),
                hover: None,
                scale: 1.0,
                title_font: HFONT::default(),
                body_font: HFONT::default(),
                button_font: HFONT::default(),
                header_h: 0,
                message_rect: RECT::default(),
            })
        });
        Ok(hwnd)
    }
}

pub fn hwnd() -> Option<HWND> {
    CARD.with(|c| c.borrow().as_ref().map(|s| s.hwnd))
}

pub fn shown_issue() -> Option<CardIssue> {
    CARD.with(|c| c.borrow().as_ref().and_then(|s| s.issue.clone()))
}

pub fn contains(pt: POINT) -> bool {
    CARD.with(|c| {
        c.borrow().as_ref().is_some_and(|s| {
            s.issue.is_some()
                && pt.x >= s.screen.left
                && pt.x < s.screen.right
                && pt.y >= s.screen.top
                && pt.y < s.screen.bottom
        })
    })
}

pub fn hide() {
    CARD.with(|c| {
        if let Some(s) = c.borrow_mut().as_mut() {
            if s.issue.take().is_some() {
                unsafe {
                    let _ = ShowWindow(s.hwnd, SW_HIDE);
                }
            }
            s.hover = None;
        }
    });
}

/// Show the card for `issue`, below (or above) `anchor`.
pub fn show(issue: &CardIssue, anchor: &Mark) {
    CARD.with(|c| {
        let mut b = c.borrow_mut();
        let Some(s) = b.as_mut() else { return };
        unsafe { layout_and_show(s, issue, anchor) };
    });
}

unsafe fn layout_and_show(s: &mut State, issue: &CardIssue, anchor: &Mark) {
    unsafe {
        let pt = POINT { x: anchor.x, y: anchor.y + anchor.h };
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
        if (scale - s.scale).abs() > 0.01 || s.body_font.is_invalid() {
            for f in [s.title_font, s.body_font, s.button_font] {
                if !f.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
            s.title_font = font((13.0 * scale) as i32, FW_SEMIBOLD.0 as i32);
            s.body_font = font((13.0 * scale) as i32, FW_NORMAL.0 as i32);
            s.button_font = font((14.0 * scale) as i32, FW_SEMIBOLD.0 as i32);
            s.scale = scale;
        }
        let px = |v: f32| (v * scale).round() as i32;
        let width = px(320.0);
        let pad = px(14.0);

        // Measure the message.
        let dc = GetDC(None);
        let old = SelectObject(dc, HGDIOBJ(s.body_font.0));
        let mut msg = wide(&issue.message);
        let mut mr = RECT { left: pad, top: 0, right: width - pad, bottom: 0 };
        DrawTextW(dc, &mut msg, &mut mr, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(dc, old);
        ReleaseDC(None, dc);

        let header_h = px(34.0);
        let msg_h = mr.bottom - mr.top;
        let mut y = header_h + msg_h + px(10.0);
        s.message_rect = RECT { left: pad, top: header_h, right: width - pad, bottom: header_h + msg_h };

        s.buttons.clear();
        for rep in issue.suggestions.iter().take(3) {
            let h = px(32.0);
            s.buttons.push(Button {
                rect: RECT { left: pad, top: y, right: width - pad, bottom: y + h },
                label: suggestion_label(rep),
                action: Action::Apply(rep.clone()),
                primary: true,
            });
            y += h + px(6.0);
        }
        // Footer links.
        y += px(2.0);
        let fh = px(26.0);
        let half = (width - 2 * pad) / 2;
        s.buttons.push(Button {
            rect: RECT { left: pad, top: y, right: pad + half, bottom: y + fh },
            label: "Ignore".into(),
            action: Action::Ignore,
            primary: false,
        });
        if issue.kind == IssueKind::Spelling {
            s.buttons.push(Button {
                rect: RECT { left: pad + half, top: y, right: width - pad, bottom: y + fh },
                label: "Add to dictionary".into(),
                action: Action::AddWord,
                primary: false,
            });
        }
        let height = y + fh + px(10.0);

        // Position: below the underline, else above; inside the work area.
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let wa = mi.rcWork;
        let mut x = anchor.x;
        let mut top = anchor.y + anchor.h + px(6.0);
        if top + height > wa.bottom {
            top = anchor.y - height - px(6.0);
        }
        x = x.clamp(wa.left, (wa.right - width).max(wa.left));
        top = top.clamp(wa.top, (wa.bottom - height).max(wa.top));

        s.header_h = header_h;
        s.issue = Some(issue.clone());
        s.hover = None;
        s.screen = RECT { left: x, top, right: x + width, bottom: top + height };
        let _ = SetWindowPos(
            s.hwnd,
            Some(HWND_TOPMOST),
            x,
            top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, px(12.0), px(12.0));
        SetWindowRgn(s.hwnd, Some(rgn), true);
        let _ = InvalidateRect(Some(s.hwnd), None, true);
    }
}

unsafe fn paint(s: &State, hdc: HDC) {
    unsafe {
        let Some(issue) = &s.issue else { return };
        let px = |v: f32| (v * s.scale).round() as i32;
        let w = s.screen.right - s.screen.left;
        let h = s.screen.bottom - s.screen.top;
        let all = RECT { left: 0, top: 0, right: w, bottom: h };
        let white = CreateSolidBrush(rgb(255, 255, 255));
        FillRect(hdc, &all, white);
        let _ = DeleteObject(HGDIOBJ(white.0));

        let (r, g, b) = color(issue.kind);
        let accent = rgb(r, g, b);
        // Accent bar on the left.
        let bar = CreateSolidBrush(accent);
        FillRect(hdc, &RECT { left: 0, top: 0, right: px(4.0), bottom: h }, bar);
        let _ = DeleteObject(HGDIOBJ(bar.0));

        SetBkMode(hdc, TRANSPARENT);
        let pad = px(14.0);

        // Header: kind label.
        SelectObject(hdc, HGDIOBJ(s.title_font.0));
        SetTextColor(hdc, accent);
        let mut t = wide(kind_label(issue.kind));
        let mut hr = RECT { left: pad, top: 0, right: w - pad, bottom: s.header_h };
        DrawTextW(hdc, &mut t, &mut hr, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
        // Small "CorrectME" tag on the right.
        SetTextColor(hdc, rgb(150, 150, 150));
        SelectObject(hdc, HGDIOBJ(s.body_font.0));
        let mut tag = wide("CorrectME");
        DrawTextW(hdc, &mut tag, &mut hr, DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_NOPREFIX);

        // Message.
        SetTextColor(hdc, rgb(45, 45, 45));
        let mut m = wide(&issue.message);
        let mut mr = s.message_rect;
        DrawTextW(hdc, &mut m, &mut mr, DT_WORDBREAK | DT_NOPREFIX);

        // Buttons.
        for (i, bt) in s.buttons.iter().enumerate() {
            let hot = s.hover == Some(i);
            if bt.primary {
                let tint = |c: u8, k: f32| (255.0 - (255.0 - c as f32) * k) as u8;
                let k = if hot { 0.28 } else { 0.14 };
                let bg = CreateSolidBrush(rgb(tint(r, k), tint(g, k), tint(b, k)));
                let rgn = CreateRoundRectRgn(bt.rect.left, bt.rect.top, bt.rect.right, bt.rect.bottom, px(8.0), px(8.0));
                let _ = FillRgn(hdc, rgn, bg);
                let _ = DeleteObject(HGDIOBJ(rgn.0));
                let _ = DeleteObject(HGDIOBJ(bg.0));
                SelectObject(hdc, HGDIOBJ(s.button_font.0));
                SetTextColor(hdc, rgb((r as f32 * 0.8) as u8, (g as f32 * 0.8) as u8, (b as f32 * 0.8) as u8));
                let mut lr = RECT { left: bt.rect.left + px(10.0), ..bt.rect };
                let mut l = wide(&bt.label);
                DrawTextW(hdc, &mut l, &mut lr, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
            } else {
                SelectObject(hdc, HGDIOBJ(s.body_font.0));
                SetTextColor(hdc, if hot { rgb(20, 20, 20) } else { rgb(110, 110, 110) });
                let mut lr = bt.rect;
                let mut l = wide(&bt.label);
                let align = if bt.action == Action::AddWord { DT_RIGHT } else { DT_LEFT };
                DrawTextW(hdc, &mut l, &mut lr, DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | align);
            }
        }

        // Thin border.
        let border = CreateSolidBrush(rgb(210, 210, 210));
        FrameRect(hdc, &all, border);
        let _ = DeleteObject(HGDIOBJ(border.0));
    }
}

fn hit(s: &State, x: i32, y: i32) -> Option<usize> {
    s.buttons
        .iter()
        .position(|b| x >= b.rect.left && x < b.rect.right && y >= b.rect.top && y < b.rect.bottom)
}

/// Client-coordinate centre of the button whose label contains `label`
/// (used by the scripted test mode).
pub fn button_center(label: &str) -> Option<(i32, i32)> {
    CARD.with(|c| {
        let b = c.borrow();
        let s = b.as_ref()?;
        s.buttons
            .iter()
            .find(|bt| bt.label.contains(label))
            .map(|bt| ((bt.rect.left + bt.rect.right) / 2, (bt.rect.top + bt.rect.bottom) / 2))
    })
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(h, &mut ps);
                CARD.with(|c| {
                    if let Some(s) = c.borrow().as_ref() {
                        paint(s, hdc);
                    }
                });
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEMOVE => {
                let (x, y) = ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32);
                let changed = CARD.with(|c| {
                    let mut b = c.borrow_mut();
                    let s = b.as_mut()?;
                    let now = hit(s, x, y);
                    (now != s.hover).then(|| s.hover = now)
                });
                if changed.is_some() {
                    let _ = InvalidateRect(Some(h), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32);
                let cmd = CARD.with(|c| {
                    let b = c.borrow();
                    let s = b.as_ref()?;
                    let issue = s.issue.as_ref()?;
                    let i = hit(s, x, y)?;
                    let key = issue.key.clone();
                    Some((
                        s.tx.clone(),
                        match &s.buttons[i].action {
                            Action::Apply(rep) => Command::Apply { key, replacement: rep.clone() },
                            Action::Ignore => Command::Ignore { key },
                            Action::AddWord => Command::AddWord { word: issue.key.found.clone() },
                        },
                    ))
                });
                if let Some((tx, cmd)) = cmd {
                    let _ = tx.send(cmd);
                    hide();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}
