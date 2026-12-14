//! Single-file install for the current user, no admin rights:
//!
//! - copy the exe to `%LOCALAPPDATA%\Programs\CorrectME\CorrectME.exe`;
//! - Start menu shortcut;
//! - start with Windows (`HKCU\...\Run`);
//! - an entry in Settings > Apps (`HKCU\...\Uninstall\CorrectME`), whose
//!   uninstall runs `CorrectME.exe --uninstall`.
//!
//! An exe whose file name contains "setup" installs when it is opened, after
//! asking. `--install` / `--uninstall` do the same; `--quiet` skips dialogs.
//! The settings folder (`%APPDATA%\CorrectME`, with the dictionary) is kept
//! on uninstall.

use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::*;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const UNINSTALL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\CorrectME");
const VALUE: PCWSTR = w!("CorrectME");

fn env_dir(var: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(var).unwrap_or_default())
}

pub fn install_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("Programs").join("CorrectME")
}

pub fn installed_exe() -> PathBuf {
    install_dir().join("CorrectME.exe")
}

fn shortcut_path() -> PathBuf {
    env_dir("APPDATA").join("Microsoft\\Windows\\Start Menu\\Programs\\CorrectME.lnk")
}

fn quoted(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

// ---- registry ----

fn set_sz(key: PCWSTR, name: PCWSTR, value: &str) -> bool {
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            REG_SZ.0,
            Some(data.as_ptr() as *const _),
            (data.len() * 2) as u32,
        ) == ERROR_SUCCESS
    }
}

fn set_dword(key: PCWSTR, name: PCWSTR, value: u32) {
    unsafe {
        let _ = RegSetKeyValueW(HKEY_CURRENT_USER, key, name, REG_DWORD.0, Some(&value as *const u32 as *const _), 4);
    }
}

fn get_sz(key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
    };
    if r != ERROR_SUCCESS {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// The Run entry exists and points at an exe that exists.
pub fn autostart_enabled() -> bool {
    get_sz(RUN_KEY, VALUE).is_some_and(|v| Path::new(v.trim_matches('"')).exists())
}

/// Start `exe` with Windows, or (None) stop starting with Windows.
pub fn set_autostart(exe: Option<&Path>) {
    match exe {
        Some(p) => {
            set_sz(RUN_KEY, VALUE, &quoted(p));
        }
        None => unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE);
        },
    }
}

// ---- running copy ----

/// Ask a running CorrectME to quit and wait for it (up to 5 s).
fn stop_running() {
    unsafe {
        let Ok(h) = FindWindowW(crate::tray::CLASS, None) else { return };
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let proc = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok();
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        if let Some(p) = proc {
            WaitForSingleObject(p, 5000);
            let _ = CloseHandle(p);
        }
    }
}

// ---- shortcut ----

fn create_shortcut(lnk: &Path, target: &Path) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target.as_os_str()))?;
        link.SetDescription(w!("Offline spelling and grammar checker"))?;
        link.SetIconLocation(&HSTRING::from(target.as_os_str()), 0)?;
        if let Some(d) = target.parent() {
            link.SetWorkingDirectory(&HSTRING::from(d.as_os_str()))?;
        }
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(lnk.as_os_str()), true)
    }
}

// ---- dialogs ----

fn message(text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None::<HWND>, &HSTRING::from(text), w!("CorrectME"), flags) }
}

// ---- install / uninstall ----

pub fn install(quiet: bool) {
    if !quiet
        && message(
            "Install CorrectME for this Windows user?\n\nIt checks spelling and grammar as you type, fully offline. \
             It starts with Windows and lives in the system tray.",
            MB_YESNO | MB_ICONQUESTION,
        ) != IDYES
    {
        return;
    }
    match do_install() {
        Ok(exe) => {
            let _ = std::process::Command::new(&exe).spawn();
            if !quiet {
                message(
                    "CorrectME is installed and running.\n\nLook for its icon in the system tray. \
                     Right-click it to pause, turn it off in an app, or edit your dictionary.",
                    MB_OK | MB_ICONINFORMATION,
                );
            } else {
                println!("installed to {}", exe.display());
            }
        }
        Err(e) => {
            if quiet {
                eprintln!("install failed: {e}");
            } else {
                message(&format!("CorrectME could not be installed.\n\n{e}"), MB_OK | MB_ICONERROR);
            }
            std::process::exit(1);
        }
    }
}

fn do_install() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    let exe = installed_exe();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    stop_running();
    let same = me.canonicalize().ok() == exe.canonicalize().ok();
    if !same {
        // The old copy may take a moment to release its file.
        let mut last = None;
        for _ in 0..20 {
            match std::fs::copy(&me, &exe) {
                Ok(_) => {
                    last = None;
                    break;
                }
                Err(e) => {
                    last = Some(e);
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        }
        if let Some(e) = last {
            return Err(format!("copying to {}: {e}", exe.display()));
        }
    }
    create_shortcut(&shortcut_path(), &exe).map_err(|e| format!("Start menu shortcut: {e}"))?;
    set_autostart(Some(&exe));
    let size_kb = std::fs::metadata(&exe).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    let k = UNINSTALL_KEY;
    set_sz(k, w!("DisplayName"), "CorrectME");
    set_sz(k, w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    set_sz(k, w!("Publisher"), "CorrectME");
    set_sz(k, w!("DisplayIcon"), &format!("{},0", exe.display()));
    set_sz(k, w!("InstallLocation"), &dir.display().to_string());
    set_sz(k, w!("UninstallString"), &format!("{} --uninstall", quoted(&exe)));
    set_sz(k, w!("QuietUninstallString"), &format!("{} --uninstall --quiet", quoted(&exe)));
    set_dword(k, w!("NoModify"), 1);
    set_dword(k, w!("NoRepair"), 1);
    set_dword(k, w!("EstimatedSize"), size_kb);
    Ok(exe)
}

pub fn uninstall(quiet: bool) {
    if !quiet
        && message(
            "Remove CorrectME from this computer?\n\nYour dictionary is kept in %APPDATA%\\CorrectME.",
            MB_YESNO | MB_ICONQUESTION,
        ) != IDYES
    {
        return;
    }
    stop_running();
    set_autostart(None);
    let _ = std::fs::remove_file(shortcut_path());
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, UNINSTALL_KEY);
    }
    // This exe may be the installed one and cannot delete itself while it
    // runs: remove the folder from a short-lived hidden cmd after we exit.
    let dir = install_dir();
    if dir.exists() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q {}", quoted(&dir));
        let _ = std::process::Command::new("cmd")
            .arg("/c")
            .raw_arg(&script)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    if quiet {
        println!("uninstalled");
    } else {
        message("CorrectME was removed.", MB_OK | MB_ICONINFORMATION);
    }
}
