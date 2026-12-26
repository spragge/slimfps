//! Draws the overlay's picture with Direct2D's software renderer into a bitmap
//! that Windows can blend over the screen. It takes no GPU time from the game
//! and keeps the graphics driver out of this process.

use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{w, Error, Result, BOOL, HSTRING};
use windows::Win32::Foundation::{RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_numerics::Vector2;

use crate::config::{Color, Look, Preset};
use crate::content::Content;

// All relative to the text size.
const BIG: f32 = 1.35; // the number in the FPS preset
const LABEL: f32 = 0.7;
const PADDING_X: f32 = 0.55;
const PADDING_Y: f32 = 0.2;
const LINE: f32 = 1.4;
const BASELINE: f32 = 1.06;
const COLUMN_GAP: f32 = 1.2;
const GRAPH_HEIGHT: f32 = 2.2;
const GRAPH_MIN_WIDTH: f32 = 7.0;
const RADIUS: f32 = 0.33;

const CLEAR: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

fn color(c: Color, opacity: f32) -> D2D1_COLOR_F {
    let part = |v: u8| f32::from(v) / 255.0;
    D2D1_COLOR_F {
        r: part(c.r),
        g: part(c.g),
        b: part(c.b),
        a: opacity,
    }
}

/// Text with small colored labels in it, built piece by piece.
#[derive(Default)]
struct RichText {
    text: Vec<u16>,
    labels: Vec<DWRITE_TEXT_RANGE>,
}

impl RichText {
    fn value(&mut self, text: &str) {
        self.text.extend(text.encode_utf16());
    }

    fn label(&mut self, text: &str) {
        let start = self.text.len();
        self.value(text);
        self.labels.push(DWRITE_TEXT_RANGE {
            startPosition: start as u32,
            length: (self.text.len() - start) as u32,
        });
    }
}

struct Block {
    layout: IDWriteTextLayout,
    labels: Vec<DWRITE_TEXT_RANGE>,
    width: f32,
    height: f32,
    x: f32,
}

pub struct Painter {
    target: ID2D1DCRenderTarget,
    text_brush: ID2D1SolidColorBrush,
    label_brush: ID2D1SolidColorBrush,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    format: IDWriteTextFormat,
    look: Look,
    pub dc: HDC,
    bitmap: Option<HBITMAP>,
    original: HGDIOBJ,
    capacity: SIZE,
}

impl Painter {
    pub fn new(look: &Look) -> std::result::Result<Self, String> {
        let failed = |e: Error| format!("Can't draw text: {e}");
        // SAFETY: a plain factory call.
        let write: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(failed)?;
        let format = text_format(&write, look)?;
        Self::create(write, format, look).map_err(failed)
    }

    fn create(write: IDWriteFactory, format: IDWriteTextFormat, look: &Look) -> Result<Self> {
        // SAFETY: COM objects are reference counted; the DC is freed in Drop.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                ..Default::default()
            })?;
            // ClearType needs a solid background; ours is see-through.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(Self {
                text_brush: target.CreateSolidColorBrush(&CLEAR, None)?,
                label_brush: target.CreateSolidColorBrush(&CLEAR, None)?,
                brush: target.CreateSolidColorBrush(&CLEAR, None)?,
                target,
                write,
                format,
                look: look.clone(),
                dc: CreateCompatibleDC(None),
                bitmap: None,
                original: HGDIOBJ::default(),
                capacity: SIZE::default(),
            })
        }
    }

    /// On an error everything stays as it was.
    pub fn set_look(&mut self, look: &Look) -> std::result::Result<(), String> {
        self.format = text_format(&self.write, look)?;
        self.look = look.clone();
        Ok(())
    }

    fn block(&self, text: RichText, size: f32, column: Option<Align>) -> Result<Block> {
        let all = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: text.text.len() as u32,
        };
        // SAFETY: DirectWrite copies the text, and the ranges are inside it.
        unsafe {
            let layout = self
                .write
                .CreateTextLayout(&text.text, &self.format, 8192.0, 8192.0)?;
            layout.SetFontSize(size, all)?;
            for range in &text.labels {
                layout.SetFontSize(self.look.size * LABEL, *range)?;
            }
            if column.is_some() {
                // Same lines in both columns, whatever the text size.
                layout.SetLineSpacing(
                    DWRITE_LINE_SPACING_METHOD_UNIFORM,
                    size * LINE,
                    size * BASELINE,
                )?;
            }
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            let width = metrics.widthIncludingTrailingWhitespace.ceil();
            if matches!(column, Some(Align::Right)) {
                layout.SetMaxWidth(width)?;
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            }
            Ok(Block {
                layout,
                labels: text.labels,
                width,
                height: metrics.height,
                x: 0.0,
            })
        }
    }

    /// The text of each layout. Blocks stand next to each other.
    fn blocks(&self, content: &Content) -> Result<Vec<Block>> {
        let size = self.look.size;
        let items = content.items.iter().enumerate();
        let mut text = RichText::default();
        match content.layout {
            _ if content.items.is_empty() => Ok(Vec::new()),
            Preset::Fps => {
                for (i, item) in items {
                    text.value(if i > 0 { "  " } else { "" });
                    text.value(&item.value);
                    text.label(&format!(" {}", item.label));
                }
                Ok(vec![self.block(text, size * BIG, None)?])
            }
            Preset::Row => {
                for (i, item) in items {
                    text.value(if i > 0 { "   " } else { "" });
                    text.label(&format!("{} ", item.label));
                    text.value(&item.value);
                }
                Ok(vec![self.block(text, size, None)?])
            }
            Preset::Panel => {
                let mut values = RichText::default();
                for (i, item) in items {
                    let line_break = if i > 0 { "\n" } else { "" };
                    text.label(&format!("{line_break}{}", item.label));
                    values.value(&format!("{line_break}{}", item.value));
                }
                let labels = self.block(text, size, Some(Align::Left))?;
                let mut values = self.block(values, size, Some(Align::Right))?;
                values.x = labels.width + size * COLUMN_GAP;
                Ok(vec![labels, values])
            }
        }
    }

    /// Returns the size of the finished picture in pixels.
    pub fn draw(&mut self, content: &Content, dpi: u32) -> Result<SIZE> {
        let scale = dpi as f32 / 96.0;
        let size = self.look.size;
        let (pad_x, pad_y) = (size * PADDING_X, size * PADDING_Y);
        let blocks = self.blocks(content)?;
        let mut width = blocks.iter().map(|b| b.x + b.width).fold(0.0, f32::max);
        let text_height = blocks.iter().map(|b| b.height).fold(0.0, f32::max);
        let mut height = text_height;
        if content.graph.is_some() {
            width = width.max(size * GRAPH_MIN_WIDTH);
            height += size * GRAPH_HEIGHT;
        }
        let pixels = SIZE {
            cx: ((width + 2.0 * pad_x) * scale).ceil() as i32,
            cy: ((height + 2.0 * pad_y) * scale).ceil() as i32,
        };
        self.reserve(pixels)?;
        let all = RECT {
            left: 0,
            top: 0,
            right: pixels.cx,
            bottom: pixels.cy,
        };
        let (right, bottom) = (pixels.cx as f32 / scale, pixels.cy as f32 / scale);

        // SAFETY: the bitmap selected into `dc` is at least `pixels` large.
        unsafe {
            let target = &self.target;
            target.BindDC(self.dc, &all)?;
            target.SetDpi(dpi as f32, dpi as f32);
            target.BeginDraw();
            target.Clear(Some(&CLEAR));
            if self.look.background {
                let opacity = self.look.background_opacity as f32 / 100.0;
                self.brush
                    .SetColor(&color(self.look.background_color, opacity));
                target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right,
                            bottom,
                        },
                        radiusX: size * RADIUS,
                        radiusY: size * RADIUS,
                    },
                    &self.brush,
                );
            }
            self.text_brush.SetColor(&color(self.look.text_color, 1.0));
            self.label_brush
                .SetColor(&color(self.look.label_color, 1.0));
            for block in &blocks {
                self.draw_block(block, pad_x + block.x, pad_y, 1.0 / scale)?;
            }
            if let Some(times) = &content.graph {
                let area = D2D_RECT_F {
                    left: pad_x,
                    top: pad_y + text_height + pad_y,
                    right: right - pad_x,
                    bottom: bottom - 2.0 * pad_y,
                };
                self.brush.SetColor(&color(self.look.graph_color, 1.0));
                for line in graph_points(times, &area).windows(2) {
                    target.DrawLine(line[0], line[1], &self.brush, size / 14.0, None);
                }
            }
            target.EndDraw(None, None)?;
        }
        Ok(pixels)
    }

    /// # Safety
    /// Only between BeginDraw and EndDraw.
    unsafe fn draw_block(&self, block: &Block, x: f32, y: f32, pixel: f32) -> Result<()> {
        let draw = |shift: f32, brush: &ID2D1SolidColorBrush| {
            let at = Vector2 {
                x: x + shift,
                y: y + shift,
            };
            self.target
                .DrawTextLayout(at, &block.layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        };
        if !self.look.background {
            // A shadow keeps the text readable on bright scenes. It comes
            // first, before the labels get their own color.
            self.brush.SetColor(&D2D1_COLOR_F { a: 0.85, ..CLEAR });
            draw(pixel, &self.brush);
        }
        for range in &block.labels {
            block.layout.SetDrawingEffect(&self.label_brush, *range)?;
        }
        draw(0.0, &self.text_brush);
        Ok(())
    }

    /// Make sure the bitmap can hold `size`. It only ever grows.
    fn reserve(&mut self, size: SIZE) -> Result<()> {
        if size.cx <= self.capacity.cx && size.cy <= self.capacity.cy {
            return Ok(());
        }
        let capacity = SIZE {
            cx: size.cx.max(self.capacity.cx),
            cy: size.cy.max(self.capacity.cy),
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: capacity.cx,
                biHeight: -capacity.cy, // negative: first row at the top
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: the old bitmap is only deleted after it was deselected.
        unsafe {
            let bitmap =
                CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let previous = SelectObject(self.dc, bitmap.into());
            match self.bitmap.replace(bitmap) {
                Some(old) => _ = DeleteObject(old.into()),
                None => self.original = previous,
            }
        }
        self.capacity = capacity;
        Ok(())
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        // SAFETY: we own the DC and the bitmap.
        unsafe {
            if let Some(bitmap) = self.bitmap.take() {
                SelectObject(self.dc, self.original);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(self.dc);
        }
    }
}

/// How the lines of a column are aligned.
#[derive(Clone, Copy)]
enum Align {
    Left,
    Right,
}

/// The bottom is 0 ms. The top is three times the typical frame, so a steady
/// game is a line at one third, and anything slower than the top is cut off.
fn graph_points(times: &[f32], area: &D2D_RECT_F) -> Vec<Vector2> {
    if times.len() < 2 {
        return Vec::new();
    }
    let mut sorted = times.to_vec();
    let middle = sorted.len() / 2;
    let typical = *sorted.select_nth_unstable_by(middle, f32::total_cmp).1;
    let top = (typical * 3.0).max(0.001);
    let step = (area.right - area.left) / (times.len() - 1) as f32;
    times
        .iter()
        .enumerate()
        .map(|(i, &ms)| Vector2 {
            x: area.left + step * i as f32,
            y: area.bottom - (ms / top).min(1.0) * (area.bottom - area.top),
        })
        .collect()
}

fn has_font(write: &IDWriteFactory, name: &str) -> Result<bool> {
    let mut fonts = None;
    let (mut index, mut exists) = (0, BOOL(0));
    // SAFETY: valid output pointers.
    unsafe {
        write.GetSystemFontCollection(&mut fonts, false)?;
        if let Some(fonts) = &fonts {
            fonts.FindFamilyName(&HSTRING::from(name), &mut index, &mut exists)?;
        }
    }
    Ok(exists.as_bool())
}

/// The fonts the overlay can use, in alphabetical order.
pub fn font_names() -> Vec<String> {
    let names = || -> Result<Vec<String>> {
        let mut names = Vec::new();
        // SAFETY: valid output pointers, and the buffer fits name and zero.
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut fonts = None;
            write.GetSystemFontCollection(&mut fonts, false)?;
            let Some(fonts) = fonts else {
                return Ok(names);
            };
            for i in 0..fonts.GetFontFamilyCount() {
                let all = fonts.GetFontFamily(i)?.GetFamilyNames()?;
                let (mut index, mut exists) = (0, BOOL(0));
                all.FindLocaleName(w!("en-us"), &mut index, &mut exists)?;
                let index = if exists.as_bool() { index } else { 0 };
                let mut text = vec![0u16; all.GetStringLength(index)? as usize + 1];
                all.GetString(index, &mut text)?;
                text.pop();
                names.push(String::from_utf16_lossy(&text));
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        Ok(names)
    };
    names().unwrap_or_default()
}

fn text_format(
    write: &IDWriteFactory,
    look: &Look,
) -> std::result::Result<IDWriteTextFormat, String> {
    let failed = |e: Error| format!("Can't use the font \"{}\": {e}", look.font);
    if !has_font(write, &look.font).map_err(failed)? {
        return Err(format!("The font \"{}\" is not installed", look.font));
    }
    // SAFETY: DirectWrite copies the names.
    unsafe {
        write.CreateTextFormat(
            &HSTRING::from(&look.font),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            look.size,
            w!("en-us"),
        )
    }
    .map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::Item;

    fn content(layout: Preset, value: &str, graph: bool) -> Content {
        let item = |label, value: &str| Item {
            label,
            value: value.into(),
        };
        Content {
            layout,
            items: vec![item("FPS", value), item("GPU", "97%")],
            graph: graph.then(|| vec![7.0; 50]),
        }
    }

    fn brightest(painter: &Painter, size: SIZE) -> u32 {
        (0..size.cx * size.cy)
            // SAFETY: reads single pixels of the bitmap that was just drawn.
            .map(|i| unsafe {
                windows::Win32::Graphics::Gdi::GetPixel(painter.dc, i % size.cx, i / size.cx).0
                    & 0xff
            })
            .max()
            .unwrap()
    }

    #[test]
    fn draws_every_layout_and_follows_display_scaling() {
        let mut painter = Painter::new(&Look::default()).unwrap();
        for layout in [Preset::Fps, Preset::Row, Preset::Panel] {
            let small = painter.draw(&content(layout, "60", false), 96).unwrap();
            assert_eq!(brightest(&painter, small), 255, "{layout:?}");
            let wide = painter.draw(&content(layout, "10000", false), 96).unwrap();
            assert!(wide.cx > small.cx, "{layout:?}");
            let scaled = painter.draw(&content(layout, "60", false), 192).unwrap();
            assert!((scaled.cy - 2 * small.cy).abs() <= 2, "{layout:?}");
            let graph = painter.draw(&content(layout, "60", true), 96).unwrap();
            assert!(graph.cy > small.cy + 20, "{layout:?}");
        }
    }

    #[test]
    fn draws_a_graph_on_its_own() {
        let mut painter = Painter::new(&Look::default()).unwrap();
        let only = Content {
            items: vec![],
            ..content(Preset::Fps, "", true)
        };
        let size = painter.draw(&only, 96).unwrap();
        assert!(size.cx > 100 && brightest(&painter, size) > 50);
    }

    #[test]
    fn every_listed_font_can_be_used() {
        let names = font_names();
        assert!(names.iter().any(|n| n == "Segoe UI"));
        let mut painter = Painter::new(&Look::default()).unwrap();
        for font in names {
            let look = Look {
                font,
                ..Look::default()
            };
            painter.set_look(&look).unwrap();
        }
    }

    #[test]
    fn an_unknown_font_is_refused_and_the_old_look_stays() {
        let mut painter = Painter::new(&Look::default()).unwrap();
        let wrong = Look {
            font: "No Such Font 123".into(),
            size: 40.0,
            ..Look::default()
        };
        assert!(painter.set_look(&wrong).unwrap_err().contains("No Such"));
        assert_eq!(painter.look, Look::default());
        assert!(Painter::new(&wrong).is_err());
    }

    #[test]
    fn graph_puts_steady_frames_at_a_third_and_cuts_off_spikes() {
        let area = D2D_RECT_F {
            left: 0.0,
            top: 0.0,
            right: 90.0,
            bottom: 30.0,
        };
        let p = graph_points(&[10.0, 10.0, 500.0, 10.0], &area);
        assert_eq!((p[0].x, p[3].x), (0.0, 90.0));
        assert!((p[0].y - 20.0).abs() < 0.01);
        assert_eq!(p[2].y, 0.0);
        assert!(graph_points(&[10.0], &area).is_empty());
    }
}
