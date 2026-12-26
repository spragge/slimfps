//! Small Windows helpers: permissions, foreground window, single instance.

use std::ffi::{c_void, OsString};
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::Path;

use windows::core::{w, BOOL, HSTRING};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, POINT, RECT,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplayMonitors, MonitorFromWindow, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::Security::{
    CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, TokenElevation,
    WinBuiltinPerfLoggingUsersSid, PSID, SECURITY_MAX_SID_SIZE, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemWindowsDirectoryW};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, SetProcessWorkingSetSize,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, MessageBoxW, IDYES,
    MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
    SW_SHOWNORMAL,
};

/// What to tell someone whose account may not read frame timings.
pub const PERMISSION_HELP: &str = "\
Windows lets only some accounts read frame timings, and yours isn't one of them yet.

To fix this for good:

1. Right-click Start, choose \"Terminal (Admin)\" and run this (Ctrl+C copies this whole message):

Add-LocalGroupMember -SID S-1-5-32-559 -Member \"$env:USERDOMAIN\\$env:USERNAME\"

2. Sign out of Windows and back in.

This adds you to the built-in group \"Performance Log Users\". Its members can record performance data. It does not make you an administrator.";

/// True if this process may start a trace session.
pub fn can_trace() -> bool {
    is_elevated() || in_performance_log_users()
}

pub fn is_elevated() -> bool {
    // SAFETY: the token handle is closed below and the buffer matches its size.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut info = TOKEN_ELEVATION::default();
        let mut used = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut info as *mut TOKEN_ELEVATION).cast::<c_void>()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut used,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && info.TokenIsElevated != 0
    }
}

pub fn in_performance_log_users() -> bool {
    let mut sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut len = sid.len() as u32;
    let psid = PSID(sid.as_mut_ptr().cast());
    let mut member = windows::core::BOOL(0);
    // SAFETY: `sid` is the documented maximum size and outlives both calls.
    unsafe {
        CreateWellKnownSid(WinBuiltinPerfLoggingUsersSid, None, Some(psid), &mut len).is_ok()
            && CheckTokenMembership(None, psid, &mut member).is_ok()
            && member.as_bool()
    }
}

/// The window in front and the process behind it. Only asks the window
/// manager; the process itself is never opened.
#[derive(Clone, Copy, Debug)]
pub struct Foreground {
    pub hwnd: HWND,
    pub pid: u32,
}

pub fn foreground() -> Option<Foreground> {
    let mut pid = 0;
    // SAFETY: plain queries that tolerate a window vanishing in between.
    let hwnd = unsafe { GetForegroundWindow() };
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (pid != 0).then_some(Foreground { hwnd, pid })
}

/// Work in real pixels on every monitor. Call before creating any window.
pub fn use_real_pixels() {
    // SAFETY: no preconditions. Fails only if it was already set.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// The inside of a window (no title bar or borders) in screen pixels, and the
/// display scaling of its monitor (96 = 100%).
pub fn client_area(hwnd: HWND) -> Option<(RECT, u32)> {
    let mut area = RECT::default();
    let mut corner = POINT::default();
    let dpi;
    // SAFETY: plain queries that tolerate a window vanishing in between.
    unsafe {
        GetClientRect(hwnd, &mut area).ok()?;
        if !ClientToScreen(hwnd, &mut corner).as_bool() {
            return None;
        }
        dpi = dpi_of(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST));
    }
    area.left += corner.x;
    area.right += corner.x;
    area.top += corner.y;
    area.bottom += corner.y;
    (area.right > area.left && area.bottom > area.top).then_some((area, dpi))
}

/// Monitor 1 is the main one, the others follow from left to right.
pub fn monitor(number: u32) -> Option<(RECT, u32)> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        area: *mut RECT,
        list: LPARAM,
    ) -> BOOL {
        // SAFETY: `list` is the Vec below, and Windows gives a valid rectangle.
        unsafe { (*(list.0 as *mut Vec<(RECT, HMONITOR)>)).push((*area, monitor)) };
        true.into()
    }
    let mut list: Vec<(RECT, HMONITOR)> = Vec::new();
    // SAFETY: the list outlives the call, which does not return before the end.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut list as isize));
    }
    sort_monitors(&mut list);
    let (area, monitor) = *list.get(number.checked_sub(1)? as usize)?;
    Some((area, dpi_of(monitor)))
}

/// The main monitor is the one whose top left corner is 0, 0.
fn sort_monitors<T>(list: &mut [(RECT, T)]) {
    list.sort_by_key(|(r, _)| ((r.left, r.top) != (0, 0), r.left, r.top));
}

fn dpi_of(monitor: HMONITOR) -> u32 {
    let (mut dpi, mut dpi_y) = (96, 96);
    // SAFETY: plain query with valid output pointers.
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) };
    dpi
}

fn message_box(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: Windows copies the text.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("slimfps"),
            style | MB_SETFOREGROUND,
        )
    }
}

pub fn show_error(text: &str) {
    message_box(text, MB_OK | MB_ICONINFORMATION);
}

/// A yes or no question.
pub fn ask(text: &str) -> bool {
    message_box(text, MB_YESNO | MB_ICONINFORMATION) == IDYES
}

/// Windows shows its own prompt for this. Saying no there is not an error.
pub fn restart_as_administrator(args: &[String]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args: Vec<String> = args.iter().map(|a| format!("\"{a}\"")).collect();
    // SAFETY: the strings outlive the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &HSTRING::from(exe.as_path()),
            &HSTRING::from(args.join(" ")),
            None,
            SW_SHOWNORMAL,
        );
    }
    Ok(())
}

/// Gives memory we are not using right now back to Windows. Opening a menu
/// loads several MB of Windows' own code that is rarely needed again.
pub fn give_back_memory() {
    // SAFETY: a plain call. Pages we do need come back by themselves.
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

pub fn open_in_notepad(file: &Path) -> Result<(), String> {
    // The full path, so nothing else called notepad.exe can be started.
    let mut folder = [0u16; 260];
    // SAFETY: the buffer is passed with its size.
    let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut folder)) } as usize;
    let folder = folder.get(..length).unwrap_or_default();
    let notepad = Path::new(&OsString::from_wide(folder)).join("notepad.exe");
    std::process::Command::new(notepad)
        .arg(file)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Held for as long as the program runs, so only one copy measures at a time.
pub struct SingleInstance(HANDLE);

impl SingleInstance {
    pub fn acquire() -> Option<Self> {
        // SAFETY: the handle is owned by the returned value.
        unsafe {
            let handle = CreateMutexW(None, false, &HSTRING::from("Local\\slimfps")).ok()?;
            let taken = GetLastError() == ERROR_ALREADY_EXISTS;
            let this = Self(handle);
            (!taken).then_some(this)
        }
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: we own this handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// SHA-256 through Windows' own crypto library, as lowercase hex.
pub fn sha256_hex(data: &[u8]) -> Option<String> {
    let mut hash = [0u8; 32];
    // SAFETY: the output buffer is exactly one SHA-256 digest long.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    status
        .is_ok()
        .then(|| hash.iter().map(|b| format!("{b:02x}")).collect())
}

/// Local time as HH:MM:SS.t
pub fn clock() -> String {
    // SAFETY: no preconditions.
    let t = unsafe { GetLocalTime() };
    format!(
        "{:02}:{:02}:{:02}.{}",
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds / 100
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_1_is_the_main_one_and_the_rest_go_left_to_right() {
        let at = |left, top| RECT {
            left,
            top,
            ..Default::default()
        };
        let mut list = [(at(1920, 473), 'c'), (at(-1920, 0), 'b'), (at(0, 0), 'a')];
        sort_monitors(&mut list);
        assert_eq!(list.map(|(_, name)| name), ['a', 'b', 'c']);
        assert!(monitor(1).is_some() && monitor(0).is_none() && monitor(99).is_none());
    }

    #[test]
    fn sha256_matches_the_published_test_vector() {
        assert_eq!(
            sha256_hex(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
