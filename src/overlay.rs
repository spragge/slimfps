//! The overlay window: a small see-through box in the corner of the game.
//!
//! It is an ordinary separate window that Windows blends over the game. Mouse
//! clicks pass through it and it never becomes the active window.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, PostQuitMessage, RegisterClassW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WM_DESTROY, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::{Corner, Look};
use crate::content::Content;
use crate::paint::Painter;

pub const CLASS_NAME: PCWSTR = w!("slimfps.overlay");

/// Where the overlay goes. Pixels, except the offset (1/96 inch).
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub area: RECT,
    pub dpi: u32,
    pub corner: Corner,
    pub offset: [u32; 2],
}

impl Place {
    /// Top left point for a box of `size`, inside the corner.
    fn point(&self, size: SIZE) -> POINT {
        let [dx, dy] = self
            .offset
            .map(|v| (v as f32 * self.dpi as f32 / 96.0).round() as i32);
        let area = &self.area;
        let left = area.left + dx;
        let right = (area.right - dx - size.cx).max(area.left);
        let top = area.top + dy;
        let bottom = (area.bottom - dy - size.cy).max(area.top);
        let (x, y) = match self.corner {
            Corner::TopLeft => (left, top),
            Corner::TopRight => (right, top),
            Corner::BottomRight => (right, bottom),
            Corner::BottomLeft => (left, bottom),
        };
        POINT { x, y }
    }
}

pub struct Overlay {
    hwnd: HWND,
    painter: Painter,
    opacity: u8,
    /// Content and DPI of the picture Windows has now.
    drawn: Option<(Content, u32)>,
    size: SIZE,
    position: POINT,
    visible: bool,
}

impl Overlay {
    pub fn new(look: &Look) -> std::result::Result<Self, String> {
        let painter = Painter::new(look)?;
        Ok(Self {
            hwnd: create_window().map_err(|e| format!("Can't create the overlay: {e}"))?,
            painter,
            opacity: opacity(look),
            drawn: None,
            size: SIZE::default(),
            position: POINT::default(),
            visible: false,
        })
    }

    /// On an error everything stays as it was.
    pub fn set_look(&mut self, look: &Look) -> std::result::Result<(), String> {
        self.painter.set_look(look)?;
        self.opacity = opacity(look);
        self.drawn = None;
        Ok(())
    }

    /// Cheap to call often: it only draws when something changed.
    pub fn show(&mut self, place: &Place, content: &Content) -> Result<()> {
        let redraw = !matches!(&self.drawn, Some((c, d)) if c == content && *d == place.dpi);
        if redraw {
            self.size = self.painter.draw(content, place.dpi)?;
        }
        let position = place.point(self.size);
        if redraw || position != self.position {
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: self.opacity,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            // SAFETY: all pointers are to locals or fields that outlive the call.
            unsafe {
                UpdateLayeredWindow(
                    self.hwnd,
                    None,
                    Some(&position),
                    Some(&self.size),
                    Some(self.painter.dc),
                    Some(&POINT::default()),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )?;
            }
            self.position = position;
            if redraw {
                self.drawn = Some((content.clone(), place.dpi));
            }
        }
        if !self.visible {
            // SAFETY: plain call on our own window. NOACTIVATE keeps the game in front.
            let _ = unsafe { ShowWindow(self.hwnd, SW_SHOWNOACTIVATE) };
            self.visible = true;
            self.raise();
        }
        Ok(())
    }

    /// Borderless games are sometimes "always on top" too. Go back above them.
    pub fn raise(&self) {
        if self.visible {
            // SAFETY: plain call on our own window.
            let _ = unsafe {
                SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            };
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            // SAFETY: plain call on our own window.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
            self.visible = false;
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: we own the window. It may already be gone, which is fine.
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

fn opacity(look: &Look) -> u8 {
    (look.opacity * 255 / 100).min(255) as u8
}

fn create_window() -> Result<HWND> {
    // SAFETY: the class and its window procedure live as long as the program.
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        });
        CreateWindowExW(
            // LAYERED + TRANSPARENT: see-through, and clicks go to what's below.
            // NOACTIVATE + TOOLWINDOW: never active, not in the taskbar or Alt+Tab.
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS_NAME,
            w!("slimfps overlay"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sits_inside_every_corner_even_on_a_monitor_left_of_the_main_one() {
        let at = |corner| {
            let place = Place {
                area: RECT {
                    left: -1920,
                    top: 100,
                    right: 0,
                    bottom: 1180,
                },
                dpi: 192,
                corner,
                offset: [6, 10],
            };
            let p = place.point(SIZE { cx: 90, cy: 40 });
            (p.x, p.y)
        };
        assert_eq!(at(Corner::TopLeft), (-1908, 120));
        assert_eq!(at(Corner::TopRight), (-102, 120));
        assert_eq!(at(Corner::BottomRight), (-102, 1120));
        assert_eq!(at(Corner::BottomLeft), (-1908, 1120));
    }

    #[test]
    fn stays_at_the_edge_when_the_game_window_is_too_small() {
        let place = Place {
            area: RECT {
                left: 50,
                top: 60,
                right: 100,
                bottom: 90,
            },
            dpi: 96,
            corner: Corner::BottomRight,
            offset: [12, 12],
        };
        let p = place.point(SIZE { cx: 90, cy: 40 });
        assert_eq!((p.x, p.y), (50, 60));
    }
}
