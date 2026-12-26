//! The icon next to the clock, its menu, and the hotkeys.
//!
//! Hotkeys use RegisterHotKey: Windows tells us about these exact key
//! combinations and nothing else. There is no keyboard hook.

use std::mem::size_of;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO,
    NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIconIndirect, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, GetCursorPos, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu,
    HICON, ICONINFO, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSGFLT_ALLOW, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WM_APP, WM_CLOSE, WM_ENDSESSION, WM_LBUTTONUP,
    WM_RBUTTONUP, WNDCLASSW, WS_POPUP,
};

use crate::config::{Hotkey, Hotkeys};
use crate::etw;

/// Sent by Windows to our hidden window when the icon is clicked.
const WM_ICON: u32 = WM_APP;
/// Posted to our own message queue, because a window procedure cannot reach
/// the rest of the program.
pub const WM_OPEN_MENU: u32 = WM_APP + 1;
pub const WM_ICON_LOST: u32 = WM_APP + 2;

pub const HOTKEY_SHOW_HIDE: usize = 1;
pub const HOTKEY_PRESET: usize = 2;
pub const HOTKEY_CORNER: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    ShowHide = 1,
    Settings,
    /// As text, to fix a mistake.
    OpenConfig,
    StartWithWindows,
    Quit,
}

pub struct MenuState<'a> {
    pub overlay_on: bool,
    pub starts_with_windows: bool,
    /// Shown at the top while config.toml has a mistake.
    pub problem: Option<&'a str>,
}

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
}

impl Tray {
    pub fn new() -> Result<Self> {
        // SAFETY: the class and its window procedure live as long as the program.
        unsafe {
            let instance = GetModuleHandleW(None)?.into();
            let class = w!("slimfps.tray");
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("slimfps"),
                WS_POPUP, // never shown
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?;
            // If we run as administrator, Explorer may not send us messages
            // unless we allow these two.
            for message in [WM_ICON, taskbar_created()] {
                let _ = ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, None);
            }
            let tray = Self {
                hwnd,
                icon: draw_icon()?,
            };
            tray.add();
            Ok(tray)
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    /// Also needed again whenever Explorer restarts.
    pub fn add(&self) {
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_ICON;
        data.hIcon = self.icon;
        copy_text(&mut data.szTip, "slimfps");
        // SAFETY: the structure carries its own size. If the taskbar is not
        // there yet, Windows tells us when it is.
        let _ = unsafe { Shell_NotifyIconW(NIM_ADD, &data) };
    }

    pub fn notify(&self, title: &str, text: &str, warning: bool) {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        copy_text(&mut data.szInfoTitle, title);
        copy_text(&mut data.szInfo, text);
        // SAFETY: the structure carries its own size.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// Shows the menu at the mouse and waits for a choice.
    pub fn menu(&self, state: &MenuState) -> Option<Command> {
        use Command::*;
        let check = |on| if on { MF_CHECKED } else { MF_STRING };
        // SAFETY: the menu is ours and destroyed below.
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            let add = |flags, id: Command, text: &str| {
                let _ = AppendMenuW(menu, flags, id as usize, &HSTRING::from(text));
            };
            if let Some(problem) = state.problem {
                let short: String = problem.chars().take(90).collect();
                // A single & would underline the next letter instead.
                let short = short.replace('&', "&&");
                add(
                    MF_STRING,
                    OpenConfig,
                    &format!("Fix config.toml: {short}..."),
                );
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            }
            add(check(state.overlay_on), ShowHide, "Show overlay");
            add(MF_STRING, Settings, "Settings...");
            add(
                check(state.starts_with_windows),
                StartWithWindows,
                "Start with Windows",
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            add(MF_STRING, Quit, "Quit");

            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Without this the menu would not close when you click elsewhere.
            let _ = SetForegroundWindow(self.hwnd);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                None,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            [ShowHide, Settings, OpenConfig, StartWithWindows, Quit]
                .into_iter()
                .find(|c| *c as i32 == chosen.0)
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: we own the icon and the window.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = DestroyWindow(self.hwnd);
            let _ = DestroyIcon(self.icon);
        }
    }
}

/// Cuts the text to fit and always leaves a zero at the end.
fn copy_text(field: &mut [u16], text: &str) {
    let room = field.len() - 1;
    for (to, from) in field[..room].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

/// Explorer sends this when it (re)starts and has lost all icons.
fn taskbar_created() -> u32 {
    // SAFETY: a constant string.
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let post = |message| {
        let _ = PostMessageW(None, message, WPARAM(0), LPARAM(0));
    };
    match message {
        WM_ICON if matches!(lparam.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP) => post(WM_OPEN_MENU),
        WM_CLOSE => PostQuitMessage(0),
        // You are signing out. Windows ends us right after this, and the trace
        // session would stay behind.
        WM_ENDSESSION if wparam.0 != 0 => {
            let session = format!("{}{}", etw::SESSION_PREFIX, GetCurrentProcessId());
            let _ = etw::stop_session(&session);
        }
        m if m == taskbar_created() => post(WM_ICON_LOST),
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

/// Three green bars on a dark square. Drawn here, so there is no icon file.
pub fn draw_icon() -> Result<HICON> {
    const SIZE: i32 = 32;
    const DARK: u32 = 0xFF20_242C;
    const GREEN: u32 = 0xFF76_D275;
    let mut pixels = [0u32; (SIZE * SIZE) as usize];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (i as i32 % SIZE, i as i32 / SIZE);
        let from_edge = |v: i32| v.min(SIZE - 1 - v);
        let corner = from_edge(x) + from_edge(y) < 4;
        let bar_top = match x {
            6..=11 => Some(18),
            13..=18 => Some(12),
            20..=25 => Some(6),
            _ => None,
        };
        *pixel = match bar_top {
            _ if corner => 0,
            Some(top) if (top..=25).contains(&y) => GREEN,
            _ => DARK,
        };
    }
    // SAFETY: the pixel data matches the sizes, and Windows copies it.
    unsafe {
        let color = CreateBitmap(SIZE, SIZE, 1, 32, Some(pixels.as_ptr().cast()));
        let mask = CreateBitmap(SIZE, SIZE, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Replaces all hotkeys. Returns the ones another program already uses.
pub fn set_hotkeys(hotkeys: &Hotkeys) -> Vec<String> {
    let all: [(usize, &Hotkey); 3] = [
        (HOTKEY_SHOW_HIDE, &hotkeys.show_hide),
        (HOTKEY_PRESET, &hotkeys.next_preset),
        (HOTKEY_CORNER, &hotkeys.next_corner),
    ];
    // Free all of them first, in case two swapped places.
    for (id, _) in all {
        // SAFETY: no preconditions; fails if it was not set.
        let _ = unsafe { UnregisterHotKey(None, id as i32) };
    }
    all.into_iter()
        .filter(|(_, hotkey)| hotkey.key != 0)
        .filter(|(id, hotkey)| {
            let modifiers = HOT_KEY_MODIFIERS(hotkey.modifiers) | MOD_NOREPEAT;
            // SAFETY: no preconditions. Messages arrive in this thread's queue.
            unsafe { RegisterHotKey(None, *id as i32, modifiers, hotkey.key) }.is_err()
        })
        .map(|(_, hotkey)| hotkey.text.clone())
        .collect()
}

/// "Start with Windows": one value under the current user's Run key.
pub mod autostart {
    use super::*;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const NAME: PCWSTR = w!("slimfps");

    fn command() -> Option<Vec<u16>> {
        let exe = std::env::current_exe().ok()?;
        let text = format!("\"{}\"", exe.display());
        Some(text.encode_utf16().chain([0]).collect())
    }

    /// True only if it would start this copy, not one in another folder.
    pub fn is_on() -> bool {
        let mut value = [0u16; 1024];
        let mut bytes = size_of_val(&value) as u32;
        // SAFETY: the buffer is as large as we say.
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                KEY,
                NAME,
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        result == ERROR_SUCCESS
            && command().is_some_and(|c| value.get(..bytes as usize / 2) == Some(&c[..]))
    }

    pub fn set(on: bool) -> std::result::Result<(), String> {
        // SAFETY: the data is a zero-terminated string of the size we say.
        let result = unsafe {
            if on {
                let command = command().ok_or("Can't find out where slimfps is")?;
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    KEY,
                    NAME,
                    REG_SZ.0,
                    Some(command.as_ptr().cast()),
                    size_of_val(&command[..]) as u32,
                )
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME)
            }
        };
        result.ok().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_cut_and_end_with_zero() {
        let mut field = [7u16; 4];
        copy_text(&mut field[..3], "abcdef");
        assert_eq!(field[..2], [97, 98]);
        let mut data = NOTIFYICONDATAW::default();
        copy_text(&mut data.szTip, &"x".repeat(500));
        assert_eq!({ data.szTip }.last(), Some(&0));
    }

    #[test]
    fn draws_an_icon() {
        let icon = draw_icon().unwrap();
        // SAFETY: we just made it.
        unsafe { DestroyIcon(icon) }.unwrap();
    }
}
