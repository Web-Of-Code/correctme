//! Windows UI Automation access: the focused text field, the paragraph around
//! the caret, and screen rectangles for character ranges.
//!
//! All offsets here are UTF-16 code units relative to the paragraph start,
//! matching `correctme_core::Range::utf16`.

#![allow(non_upper_case_globals)]

use windows::core::{Interface, Result, BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
    SendMessageTimeoutW, OBJID_CLIENT, SMTO_ABORTIFHUNG, WM_GETOBJECT,
};
use windows::Win32::Foundation::WPARAM;

/// Screen rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub struct Uia {
    pub auto: IUIAutomation,
    pub walker: IUIAutomationTreeWalker,
}

/// Static facts about a text field.
#[derive(Debug, Clone, Default)]
pub struct FieldInfo {
    pub pid: u32,
    pub process: String,
    pub window_class: String,
    pub framework: String,
    pub control_type: i32,
    pub name: String,
    pub is_password: bool,
    pub is_readonly: bool,
    pub has_text2: bool,
    pub has_text: bool,
    pub has_value: bool,
}

impl FieldInfo {
    pub fn control_name(&self) -> &'static str {
        control_type_name(self.control_type)
    }
}

/// The text-capable element and the pattern(s) we found on it.
pub struct TextField {
    pub elem: IUIAutomationElement,
    pub info: FieldInfo,
    tp: Option<IUIAutomationTextPattern>,
    tp2: Option<IUIAutomationTextPattern2>,
}

/// Paragraph around the caret.
pub struct Paragraph {
    pub range: IUIAutomationTextRange,
    pub text: String,
    /// Caret offset (UTF-16) inside `text`, if known.
    pub caret: Option<usize>,
}

impl Uia {
    pub fn new() -> Result<Self> {
        unsafe {
            // Ignore "already initialised" results.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let auto: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let walker = auto.ControlViewWalker()?;
            Ok(Self { auto, walker })
        }
    }

    pub fn focused(&self) -> Result<IUIAutomationElement> {
        unsafe { self.auto.GetFocusedElement() }
    }

    pub fn same(&self, a: &IUIAutomationElement, b: &IUIAutomationElement) -> bool {
        unsafe { self.auto.CompareElements(a, b).map(|b| b.as_bool()).unwrap_or(false) }
    }

    /// Find the nearest element (self or up to 6 ancestors) exposing a text
    /// pattern. Falls back to a ValuePattern-only field (no positions).
    pub fn text_field(&self, start: &IUIAutomationElement) -> Option<TextField> {
        let mut cur = Some(start.clone());
        let mut value_only: Option<IUIAutomationElement> = None;
        for _ in 0..7 {
            let e = cur?;
            unsafe {
                let tp2 = e.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id).ok();
                let tp = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok();
                if tp2.is_some() || tp.is_some() {
                    let info = self.info(&e, tp.is_some(), tp2.is_some());
                    return Some(TextField { elem: e, info, tp, tp2 });
                }
                if value_only.is_none()
                    && e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).is_ok()
                {
                    value_only = Some(e.clone());
                }
                cur = self.walker.GetParentElement(&e).ok();
            }
        }
        value_only.map(|e| {
            let info = self.info(&e, false, false);
            TextField { elem: e, info, tp: None, tp2: None }
        })
    }

    pub fn info(&self, e: &IUIAutomationElement, has_text: bool, has_text2: bool) -> FieldInfo {
        unsafe {
            let pid = e.CurrentProcessId().unwrap_or(0) as u32;
            let hwnd = top_hwnd(&self.walker, e);
            FieldInfo {
                pid,
                process: process_name(pid),
                window_class: hwnd.map(class_name).unwrap_or_default(),
                framework: e.CurrentFrameworkId().map(|b| b.to_string()).unwrap_or_default(),
                control_type: e.CurrentControlType().map(|c| c.0).unwrap_or(0),
                name: e.CurrentName().map(|b| b.to_string()).unwrap_or_default(),
                is_password: e.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false),
                is_readonly: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|v| v.CurrentIsReadOnly())
                    .map(|b| b.as_bool())
                    .unwrap_or(false),
                has_text,
                has_text2,
                has_value: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .is_ok(),
            }
        }
    }
}

impl TextField {
    /// The caret as a degenerate range (TextPattern2), else the first
    /// selection range (TextPattern).
    pub fn caret_range(&self) -> Option<IUIAutomationTextRange> {
        unsafe {
            if let Some(tp2) = &self.tp2 {
                let mut active = BOOL(0);
                if let Ok(r) = tp2.GetCaretRange(&mut active) {
                    return Some(r);
                }
            }
            let tp = self.tp.as_ref()?;
            let sel = tp.GetSelection().ok()?;
            if sel.Length().ok()? > 0 {
                return sel.GetElement(0).ok();
            }
            None
        }
    }

    pub fn document_range(&self) -> Option<IUIAutomationTextRange> {
        unsafe {
            if let Some(tp) = &self.tp {
                return tp.DocumentRange().ok();
            }
            self.tp2.as_ref()?.cast::<IUIAutomationTextPattern>().ok()?.DocumentRange().ok()
        }
    }

    /// Text of the current selection (first range), if any.
    pub fn selection_text(&self) -> Option<String> {
        unsafe {
            let tp = match &self.tp {
                Some(tp) => tp.clone(),
                None => self.tp2.as_ref()?.cast::<IUIAutomationTextPattern>().ok()?,
            };
            let sel = tp.GetSelection().ok()?;
            if sel.Length().ok()? < 1 {
                return None;
            }
            range_text(&sel.GetElement(0).ok()?)
        }
    }

    /// Whole text from ValuePattern (fields without TextPattern).
    pub fn value_text(&self) -> Option<String> {
        unsafe {
            self.elem
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()?
                .CurrentValue()
                .ok()
                .map(|b| b.to_string())
        }
    }

    /// The paragraph that contains the caret, and the caret offset in it.
    pub fn paragraph(&self) -> Option<Paragraph> {
        unsafe {
            let caret = self.caret_range()?;
            let para = caret.Clone().ok()?;
            para.ExpandToEnclosingUnit(TextUnit_Paragraph).ok()?;
            let text = para.GetText(MAX_TEXT).ok()?.to_string();
            let caret_off = (|| {
                let pre = para.Clone().ok()?;
                pre.MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &caret,
                    TextPatternRangeEndpoint_Start,
                )
                .ok()?;
                Some(pre.GetText(MAX_TEXT).ok()?.len())
            })();
            Some(Paragraph { range: para, text, caret: caret_off })
        }
    }
}

const MAX_TEXT: i32 = 20_000;

impl Paragraph {
    /// A sub-range `[s, e)` (UTF-16 offsets in the paragraph).
    pub fn sub_range(&self, s: usize, e: usize) -> Option<IUIAutomationTextRange> {
        unsafe {
            let r = self.range.Clone().ok()?;
            // Collapse to paragraph start, then grow.
            r.MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                &self.range,
                TextPatternRangeEndpoint_Start,
            )
            .ok()?;
            if e > 0 {
                r.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, e as i32)
                    .ok()?;
            }
            if s > 0 {
                r.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, s as i32)
                    .ok()?;
            }
            Some(r)
        }
    }
}

pub fn range_text(r: &IUIAutomationTextRange) -> Option<String> {
    unsafe { r.GetText(MAX_TEXT).ok().map(|b| b.to_string()) }
}

/// Screen rectangles (one per line) covered by a range.
pub fn range_rects(r: &IUIAutomationTextRange) -> Vec<Rect> {
    unsafe {
        let Ok(sa) = r.GetBoundingRectangles() else {
            return Vec::new();
        };
        let out = read_f64_array(sa)
            .chunks_exact(4)
            .map(|c| Rect { x: c[0], y: c[1], w: c[2], h: c[3] })
            .filter(|r| r.w > 0.0 || r.h > 0.0)
            .collect();
        let _ = SafeArrayDestroy(sa);
        out
    }
}

unsafe fn read_f64_array(sa: *mut SAFEARRAY) -> Vec<f64> {
    unsafe {
        if sa.is_null() {
            return Vec::new();
        }
        let Ok(ub) = SafeArrayGetUBound(sa, 1) else {
            return Vec::new();
        };
        let n = (ub + 1).max(0) as usize;
        let mut p: *mut core::ffi::c_void = core::ptr::null_mut();
        if SafeArrayAccessData(sa, &mut p).is_err() || p.is_null() {
            return Vec::new();
        }
        let v = std::slice::from_raw_parts(p as *const f64, n).to_vec();
        let _ = SafeArrayUnaccessData(sa);
        v
    }
}

pub fn top_hwnd(walker: &IUIAutomationTreeWalker, e: &IUIAutomationElement) -> Option<HWND> {
    unsafe {
        let mut cur = Some(e.clone());
        let mut last = None;
        for _ in 0..40 {
            let el = cur?;
            if let Ok(h) = el.CurrentNativeWindowHandle() {
                if !h.0.is_null() {
                    last = Some(h);
                }
            }
            cur = walker.GetParentElement(&el).ok();
            // Desktop root has no parent window worth reporting.
            if let Some(p) = &cur {
                if p.CurrentControlType().map(|c| c == UIA_PaneControlTypeId).unwrap_or(false)
                    && walker.GetParentElement(p).is_err()
                {
                    break;
                }
            }
        }
        last
    }
}

pub fn class_name(h: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn process_name(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return format!("pid{pid}");
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        if ok.is_err() {
            return format!("pid{pid}");
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit('\\').next().unwrap_or(&full).to_string()
    }
}

/// Visible top-level windows belonging to processes named `exe`.
pub fn windows_of(exe: &str) -> Vec<HWND> {
    struct Ctx {
        exe: String,
        out: Vec<HWND>,
    }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(lp.0 as *mut Ctx);
            if IsWindowVisible(h).as_bool() {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, Some(&mut pid));
                if process_name(pid).eq_ignore_ascii_case(&ctx.exe) {
                    ctx.out.push(h);
                }
            }
            BOOL(1)
        }
    }
    let mut ctx = Ctx { exe: exe.to_string(), out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

impl Uia {
    /// All descendants of `root` that expose TextPattern.
    pub fn text_elements(&self, root: &IUIAutomationElement) -> Vec<IUIAutomationElement> {
        unsafe {
            let cond = match self
                .auto
                .CreatePropertyCondition(UIA_IsTextPatternAvailablePropertyId, &VARIANT::from(true))
            {
                Ok(c) => c,
                Err(_) => return Vec::new(),
            };
            let Ok(arr) = root.FindAll(TreeScope_Subtree, &cond) else {
                return Vec::new();
            };
            let n = arr.Length().unwrap_or(0);
            (0..n).filter_map(|i| arr.GetElement(i).ok()).collect()
        }
    }
}

pub fn control_type_name(id: i32) -> &'static str {
    match UIA_CONTROLTYPE_ID(id) {
        UIA_EditControlTypeId => "Edit",
        UIA_DocumentControlTypeId => "Document",
        UIA_PaneControlTypeId => "Pane",
        UIA_GroupControlTypeId => "Group",
        UIA_TextControlTypeId => "Text",
        UIA_CustomControlTypeId => "Custom",
        UIA_ComboBoxControlTypeId => "ComboBox",
        UIA_WindowControlTypeId => "Window",
        _ => "Other",
    }
}

/// Chromium (Chrome, Edge, Electron apps) builds the web page's accessibility
/// tree only after something asks its page window for it. Asking the
/// `Chrome_RenderWidgetHostHWND` child directly switches it on.
pub fn wake_chromium(uia: &Uia, top: HWND) -> usize {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(lp.0 as *mut Vec<HWND>);
            if class_name(h) == "Chrome_RenderWidgetHostHWND" {
                v.push(h);
            }
            BOOL(1)
        }
    }
    let mut kids: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(top), Some(cb), LPARAM(&mut kids as *mut _ as isize));
        for &k in kids.iter().chain(std::iter::once(&top)) {
            // MSAA and UIA root requests: the signals Chromium listens for.
            for id in [OBJID_CLIENT.0 as isize, UiaRootObjectId as isize] {
                let mut res = 0usize;
                let _ = SendMessageTimeoutW(k, WM_GETOBJECT, WPARAM(0), LPARAM(id), SMTO_ABORTIFHUNG, 200, Some(&mut res));
            }
        }
        for &k in &kids {
            if let Ok(e) = uia.auto.ElementFromHandle(k) {
                // Touch the tree so Chromium starts building it.
                let _ = e.CurrentName();
                let _ = e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId);
            }
        }
    }
    kids.len()
}

/// Child windows that are Win32/WinForms edit controls (EDIT, RICHEDIT*).
/// Their UIA elements can be missing from the parent's tree (e.g. while the
/// window is minimized), so we ask for them by handle.
pub fn edit_children(top: HWND) -> Vec<HWND> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(lp.0 as *mut Vec<HWND>);
            let c = class_name(h).to_ascii_uppercase();
            if c.contains("RICHEDIT") || c == "EDIT" || c.contains(".EDIT.") {
                v.push(h);
            }
            BOOL(1)
        }
    }
    let mut kids: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(top), Some(cb), LPARAM(&mut kids as *mut _ as isize));
    }
    kids
}

/// An element's bounding rectangle in physical screen pixels.
pub fn element_rect(e: &IUIAutomationElement) -> Option<Rect> {
    unsafe {
        let r = e.CurrentBoundingRectangle().ok()?;
        Some(Rect {
            x: r.left as f64,
            y: r.top as f64,
            w: (r.right - r.left) as f64,
            h: (r.bottom - r.top) as f64,
        })
    }
}

/// True when the screen point is covered by `top` itself (no popup, menu or
/// other window in front of it there).
pub fn point_shows_window(x: i32, y: i32, top: HWND) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
    unsafe {
        let hit = WindowFromPoint(POINT { x, y });
        if hit.0.is_null() {
            return false;
        }
        GetAncestor(hit, GA_ROOT) == GetAncestor(top, GA_ROOT)
    }
}
