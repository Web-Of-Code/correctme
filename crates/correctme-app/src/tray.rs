//! Tray icon and its menu: pause, turn CorrectME off in the current app,
//! turned-off apps, edit dictionary, start with Windows, quit.
//!
//! The tray window is a hidden top-level window of class `CorrectME.Tray`.
//! The installer finds a running copy by that class and sends it `WM_CLOSE`.
//!
//! Testing without the mouse: post `WM_APP_TRAY` with lParam `WM_CONTEXTMENU`
//! and wParam `MAKELONG(x, y)` (screen pixels) to open the menu there, or
//! post `WM_COMMAND` with one of the `ID_*` values to run a menu command.

use std::cell::RefCell;
use std::sync::mpsc::Sender;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::model::Command;
use crate::{install, settings};

pub const CLASS: PCWSTR = w!("CorrectME.Tray");
pub const WM_APP_TRAY: u32 = WM_APP + 2;
/// NIN_SELECT | NINF_KEY (keyboard Enter/Space on the icon).
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub const ID_PAUSE: usize = 101;
pub const ID_TOGGLE_APP: usize = 102;
pub const ID_DICT: usize = 103;
pub const ID_AUTOSTART: usize = 104;
pub const ID_QUIT: usize = 105;
/// ID_ENABLE_BASE + i turns CorrectME back on in the i-th turned-off app.
pub const ID_ENABLE_BASE: usize = 200;

struct State {
    hwnd: HWND,
    tx: Sender<Command>,
    paused: bool,
    /// Last app seen with a focused text field (the tray click itself moves
    /// focus to the taskbar, so the current app is gone by then).
    last_app: Option<String>,
    taskbar_created: u32,
}

thread_local! {
    static TRAY: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    TRAY.with(|t| t.borrow_mut().as_mut().map(f))
}

/// "claude.exe" -> "Claude".
pub fn friendly(app: &str) -> String {
    let stem = app.strip_suffix(".exe").or_else(|| app.strip_suffix(".EXE")).unwrap_or(app);
    let mut c = stem.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

unsafe fn icon(id: u16) -> HICON {
    unsafe {
        let dpi = GetDpiForSystem();
        let cx = GetSystemMetricsForDpi(SM_CXSMICON, dpi);
        let cy = GetSystemMetricsForDpi(SM_CYSMICON, dpi);
        let inst = GetModuleHandleW(None).unwrap_or_default();
        LoadImageW(Some(inst.into()), PCWSTR(id as usize as *const u16), IMAGE_ICON, cx, cy, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_default()
    }
}

fn copy_tip(dst: &mut [u16; 128], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(127).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

/// Returns false when the shell refused the change.
unsafe fn notify(msg: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE, hwnd: HWND, paused: bool) -> bool {
    unsafe {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: icon(if paused { 2 } else { 1 }),
            ..Default::default()
        };
        copy_tip(&mut d.szTip, if paused { "CorrectME (paused)" } else { "CorrectME" });
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let ok = Shell_NotifyIconW(msg, &d).as_bool();
        if ok && msg == NIM_ADD {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
        ok
    }
}

/// Create the tray window and icon. Call once on the UI thread.
pub fn init(tx: Sender<Command>) -> windows::core::Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("CorrectME"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        TRAY.with(|t| {
            *t.borrow_mut() = Some(State { hwnd, tx, paused: false, last_app: None, taskbar_created })
        });
        if !notify(NIM_ADD, hwnd, false) {
            // Explorer not ready (early at log-on): TaskbarCreated adds it later.
            eprintln!("tray: icon not added yet");
        }
        Ok(hwnd)
    }
}

/// Remove the icon (on exit).
pub fn remove() {
    if let Some(h) = with(|s| s.hwnd) {
        unsafe {
            let d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, ..Default::default() };
            let _ = Shell_NotifyIconW(NIM_DELETE, &d);
        }
    }
}

/// The tracker saw a focused text field in `app`.
pub fn note_app(app: Option<&str>) {
    if let Some(a) = app {
        with(|s| {
            if s.last_app.as_deref() != Some(a) {
                s.last_app = Some(a.to_string());
            }
        });
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

unsafe fn append(m: HMENU, flags: MENU_ITEM_FLAGS, id: usize, text: &str) {
    unsafe {
        let t = wide(text);
        let _ = AppendMenuW(m, flags, id, PCWSTR(t.as_ptr()));
    }
}

unsafe fn show_menu(hwnd: HWND, at: POINT) {
    let Some((paused, last_app)) = with(|s| (s.paused, s.last_app.clone())) else { return };
    let disabled = settings::disabled_apps();
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        append(m, MF_STRING | MF_GRAYED, 0, "CorrectME");
        append(m, MF_SEPARATOR, 0, "");
        append(m, MF_STRING, ID_PAUSE, if paused { "Resume checking" } else { "Pause checking" });
        if let Some(app) = &last_app {
            let off = disabled.contains(&app.to_lowercase());
            let label = format!("{} in {}", if off { "Turn on" } else { "Turn off" }, friendly(app));
            append(m, MF_STRING, ID_TOGGLE_APP, &label);
        }
        if let Ok(sub) = CreatePopupMenu() {
            for (i, a) in disabled.iter().enumerate() {
                append(sub, MF_STRING | MF_CHECKED, ID_ENABLE_BASE + i, &friendly(a));
            }
            let flags = if disabled.is_empty() { MF_POPUP | MF_GRAYED } else { MF_POPUP };
            append(m, flags, sub.0 as usize, "Turned off in");
        }
        append(m, MF_SEPARATOR, 0, "");
        append(m, MF_STRING, ID_DICT, "Edit dictionary…");
        let auto = if install::autostart_enabled() { MF_CHECKED } else { MF_UNCHECKED };
        append(m, MF_STRING | auto, ID_AUTOSTART, "Start with Windows");
        append(m, MF_SEPARATOR, 0, "");
        append(m, MF_STRING, ID_QUIT, "Quit CorrectME");

        // Required so the menu closes when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let id = TrackPopupMenuEx(
            m,
            (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0,
            at.x,
            at.y,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        if id.0 != 0 {
            command(id.0 as usize);
        }
    }
}

fn command(id: usize) {
    let Some((tx, hwnd)) = with(|s| (s.tx.clone(), s.hwnd)) else { return };
    match id {
        ID_PAUSE => {
            let paused = with(|s| {
                s.paused = !s.paused;
                s.paused
            })
            .unwrap_or(false);
            unsafe { notify(NIM_MODIFY, hwnd, paused) };
            let _ = tx.send(Command::SetPaused(paused));
        }
        ID_TOGGLE_APP => {
            let Some(app) = with(|s| s.last_app.clone()).flatten() else { return };
            let off = settings::disabled_apps().contains(&app.to_lowercase());
            let list = settings::set_app_enabled(&app, off);
            let _ = tx.send(Command::SetDisabledApps(list));
        }
        ID_DICT => {
            if let Some(p) = crate::dict::ensure_exists() {
                let p = wide(&p.to_string_lossy());
                unsafe {
                    // Shell associations (including Store apps) need COM.
                    let _ = windows::Win32::System::Com::CoInitializeEx(
                        None,
                        windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
                    );
                    let r = ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL);
                    if r.0 as isize <= 32 {
                        // No usable association: fall back to Notepad.
                        ShellExecuteW(None, w!("open"), w!("notepad.exe"), PCWSTR(p.as_ptr()), None, SW_SHOWNORMAL);
                    }
                }
            }
        }
        ID_AUTOSTART => {
            let exe = std::env::current_exe().ok();
            install::set_autostart(if install::autostart_enabled() { None } else { exe.as_deref() });
        }
        ID_QUIT => quit(),
        i if i >= ID_ENABLE_BASE => {
            if let Some(app) = settings::disabled_apps().get(i - ID_ENABLE_BASE) {
                let list = settings::set_app_enabled(app, true);
                let _ = tx.send(Command::SetDisabledApps(list));
            }
        }
        _ => {}
    }
}

fn quit() {
    remove();
    unsafe { PostQuitMessage(0) };
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_APP_TRAY {
            let event = (lp.0 & 0xffff) as u32;
            if event == WM_CONTEXTMENU || event == NIN_SELECT || event == NIN_KEYSELECT {
                let at = POINT { x: (wp.0 & 0xffff) as i16 as i32, y: ((wp.0 >> 16) & 0xffff) as i16 as i32 };
                show_menu(h, at);
            }
            return LRESULT(0);
        }
        if let Some((tc, paused)) = with(|s| (s.taskbar_created, s.paused)) {
            if msg == tc && tc != 0 {
                // Explorer restarted: put the icon back.
                notify(NIM_ADD, h, paused);
                return LRESULT(0);
            }
        }
        match msg {
            WM_COMMAND => {
                command(wp.0 & 0xffff);
                LRESULT(0)
            }
            WM_CLOSE => {
                quit();
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}
