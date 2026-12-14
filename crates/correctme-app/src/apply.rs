//! Applying a fix to the text in another app.
//!
//! 1. Win32/WinForms edit controls (EDIT, RICHEDIT*): select the range through
//!    UI Automation, then `EM_REPLACESEL` with undo enabled. No keyboard input,
//!    works even when the window is not in front.
//! 2. Everything else (browsers, Electron apps): select the range, check the
//!    selection is exactly the issue text, then type the replacement with
//!    Unicode `SendInput`. The app sees normal typing, so its own Ctrl+Z works.
//!    Line breaks are sent as Shift+Enter, because Enter sends the message in
//!    chat apps. Only done when the field's window is in the foreground.
//!
//! Set `CM_DRYRUN=1` to stop after selecting (no typing) for testing.

use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::IUIAutomationTextRange;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, SendMessageW, GA_ROOT,
};

use crate::uia::{class_name, range_text, TextField};

const EM_REPLACESEL: u32 = 0x00C2;

pub fn apply(
    field: &TextField,
    range: &IUIAutomationTextRange,
    found: &str,
    replacement: &str,
    top: Option<HWND>,
) -> Result<&'static str, String> {
    let now = range_text(range).unwrap_or_default();
    if now != found {
        return Err(format!("text changed (now {now:?})"));
    }

    // 1. Native edit control?
    let own = unsafe { field.elem.CurrentNativeWindowHandle().ok() }.filter(|h| !h.0.is_null());
    if let Some(h) = own {
        let class = class_name(h).to_ascii_uppercase();
        if class.contains("RICHEDIT") || class == "EDIT" || class.contains(".EDIT.") {
            unsafe { range.Select() }.map_err(|e| format!("select failed: {e}"))?;
            let sel = field.selection_text().unwrap_or_default();
            if sel != found {
                return Err(format!("selection is {sel:?}, expected {found:?}"));
            }
            let text = if class.contains("RICHEDIT") {
                replacement.replace("\n", "\r")
            } else {
                replacement.replace("\n", "\r\n")
            };
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                SendMessageW(h, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(wide.as_ptr() as isize)));
            }
            return Ok("EM_REPLACESEL");
        }
    }

    // 2. Select and type. The field's window must be the one receiving keys.
    let dry = std::env::var_os("CM_DRYRUN").is_some();
    let fg = unsafe { GetForegroundWindow() };
    let same = top.is_some_and(|t| unsafe { GetAncestor(fg, GA_ROOT) == GetAncestor(t, GA_ROOT) });
    if !same && !dry {
        return Err("the field's window is not in front; not typing".into());
    }
    unsafe { range.Select() }.map_err(|e| format!("select failed: {e}"))?;
    std::thread::sleep(Duration::from_millis(30));
    let sel = field.selection_text().unwrap_or_default();
    if sel != found {
        return Err(format!("selection is {sel:?}, expected {found:?}"));
    }
    if dry {
        return Ok("dry run (selected, not typed)");
    }
    type_text(replacement);
    Ok("typing")
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn unicode(u: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: u,
                dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Type `text` over the current selection. Empty text deletes it.
fn type_text(text: &str) {
    let mut inputs = Vec::new();
    if text.is_empty() {
        inputs.push(key(VK_BACK, false));
        inputs.push(key(VK_BACK, true));
    }
    for ch in text.chars() {
        if ch == '\n' {
            inputs.push(key(VK_SHIFT, false));
            inputs.push(key(VK_RETURN, false));
            inputs.push(key(VK_RETURN, true));
            inputs.push(key(VK_SHIFT, true));
            continue;
        }
        let mut buf = [0u16; 2];
        for &u in ch.encode_utf16(&mut buf).iter() {
            inputs.push(unicode(u, false));
            inputs.push(unicode(u, true));
        }
    }
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}
