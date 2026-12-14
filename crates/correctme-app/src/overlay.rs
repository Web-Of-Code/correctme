//! The underline overlay: one transparent, click-through, topmost window that
//! never takes focus. It is sized to the area around the current marks and
//! redrawn with `UpdateLayeredWindow` from a premultiplied 32-bit bitmap.
//!
//! Coordinates are physical screen pixels (the process is per-monitor DPI
//! aware v2, matching UI Automation's rectangles).

use correctme_core::IssueKind;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub use crate::model::Mark;

pub const WM_APP_REDRAW: u32 = WM_APP + 1;

pub fn color(kind: IssueKind) -> (u8, u8, u8) {
    match kind {
        IssueKind::Spelling => (229, 30, 37),   // red, matches the logo
        IssueKind::Grammar => (245, 140, 0),    // amber
        IssueKind::RunOn => (52, 120, 246),     // blue
        IssueKind::Formatting => (16, 170, 120), // green
    }
}

pub struct Overlay {
    pub hwnd: HWND,
    shown: bool,
    last: Vec<Mark>,
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // Never activate, never hit-test: clicks go to the app below.
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

impl Overlay {
    pub fn new() -> windows::core::Result<Self> {
        unsafe {
            let inst = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: inst.into(),
                lpszClassName: w!("CorrectME.Overlay"),
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                w!("CorrectME.Overlay"),
                w!("CorrectME"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(inst.into()),
                None,
            )?;
            Ok(Self { hwnd, shown: false, last: Vec::new() })
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
        self.last.clear();
    }

    /// Draw `marks`; no-op if unchanged.
    pub fn show(&mut self, marks: &[Mark]) {
        if marks.is_empty() {
            self.hide();
            return;
        }
        if self.shown && marks == self.last.as_slice() {
            return;
        }
        self.last = marks.to_vec();

        // Bounds of all squiggles, with room for the wave below the line.
        let pad = 4;
        let x0 = marks.iter().map(|m| m.x).min().unwrap() - pad;
        let y0 = marks.iter().map(|m| m.y + m.h).min().unwrap() - 6 - pad;
        let x1 = marks.iter().map(|m| m.x + m.w).max().unwrap() + pad;
        let y1 = marks.iter().map(|m| m.y + m.h).max().unwrap() + 6 + pad;
        let (w, h) = ((x1 - x0).max(1), (y1 - y0).max(1));
        if w > 16_000 || h > 16_000 {
            return; // bogus rectangles
        }

        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = core::ptr::null_mut();
            let Ok(bmp) = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem);
                ReleaseDC(None, screen);
                return;
            };
            let px = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            for m in marks {
                draw_squiggle(px, w, h, m.x - x0, m.y + m.h - y0, m.w, m.h, color(m.kind));
            }
            let old = SelectObject(mem, HGDIOBJ(bmp.0));
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let pos = POINT { x: x0, y: y0 };
            let size = SIZE { cx: w, cy: h };
            let src = POINT { x: 0, y: 0 };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                Some(screen),
                Some(&pos),
                Some(&size),
                Some(mem),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            if !self.shown {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                self.shown = true;
            }
        }
    }
}

/// Anti-aliased sine squiggle along `[x, x+len)` with its centre a little
/// below `base_y` (the bottom of the text line). Scales with line height.
#[allow(clippy::too_many_arguments)]
fn draw_squiggle(
    px: &mut [u32],
    w: i32,
    h: i32,
    x: i32,
    base_y: i32,
    len: i32,
    line_h: i32,
    (r, g, b): (u8, u8, u8),
) {
    let scale = (line_h as f32 / 20.0).clamp(0.8, 2.5);
    let amp = 1.4 * scale;
    let period = 5.0 * scale;
    let half = 0.75 * scale; // half stroke width
    let cy = base_y as f32 + amp - 1.0;
    let len = len.max((6.0 * scale) as i32);
    for dx in 0..len {
        let col = x + dx;
        if col < 0 || col >= w {
            continue;
        }
        let t = dx as f32 + 0.5;
        let yc = cy + amp * (std::f32::consts::TAU * t / period).sin();
        let top = (yc - half - 1.0).floor() as i32;
        let bot = (yc + half + 1.0).ceil() as i32;
        for row in top..=bot {
            if row < 0 || row >= h {
                continue;
            }
            let d = ((row as f32 + 0.5) - yc).abs();
            let cov = (half + 0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let a = (cov * 255.0) as u32;
            let idx = (row * w + col) as usize;
            let prev_a = px[idx] >> 24;
            if a <= prev_a {
                continue;
            }
            // premultiplied BGRA
            let pr = (r as u32 * a) / 255;
            let pg = (g as u32 * a) / 255;
            let pb = (b as u32 * a) / 255;
            px[idx] = (a << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }
}

