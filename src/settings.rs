//! The settings window. It is a separate process (`slimfps --settings`), so
//! the overlay stays small. It only edits config.toml: a running slimfps
//! notices the change by itself.
//!
//! Windows calls our window procedure again while we change controls. The
//! state is then already borrowed, and `with` skips the call. That is what we
//! want: our own changes are not the user's changes.

use std::cell::RefCell;
use std::mem::size_of;
use std::path::PathBuf;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW,
};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_LWIN,
    VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{
    Color, Config, ConfigFile, Corner, Hotkey, Monitor, Preset, Stat, DEFAULT_FILE,
};
use crate::content::{Content, Readings};
use crate::gpu::Gpu;
use crate::paint::{self, Painter};
use crate::stats::Snapshot;
use crate::system;

const CLASS_NAME: PCWSTR = w!("slimfps.settings");

// Everything is laid out in units of 1/96 inch and scaled to the screen.
const WIDTH: i32 = 864;
const HEIGHT: i32 = 646;
const PREVIEW: [i32; 4] = [12, 12, 840, 236];

const SAVE: u16 = 1; // IDOK: the Enter key
const CLOSE: u16 = 2; // IDCANCEL: the Escape key
const PRESET: u16 = 10;
const STATS: u16 = 11;
const UP: u16 = 12;
const DOWN: u16 = 13;
const GRAPH: u16 = 14;
const REFRESH: u16 = 15;
const IGNORE: u16 = 16;
const FONT: u16 = 20;
const SIZE: u16 = 21;
const TEXT_COLOR: u16 = 22;
const LABEL_COLOR: u16 = 23;
const GRAPH_COLOR: u16 = 24;
const BOX_COLOR: u16 = 25;
const BOX: u16 = 26;
const BOX_OPACITY: u16 = 27;
const OPACITY: u16 = 28;
const BOX_OPACITY_TEXT: u16 = 29;
const OPACITY_TEXT: u16 = 30;
const CORNER: u16 = 40;
const MONITOR: u16 = 41;
const OFFSET_X: u16 = 42;
const OFFSET_Y: u16 = 43;
const HOTKEYS: [u16; 3] = [50, 51, 52];
const DEFAULTS: u16 = 60;
const AS_TEXT: u16 = 61;
const STATUS: u16 = 62;
const HEADING: u16 = 63;

const PRESETS: [(Preset, &str); 3] = [
    (Preset::Fps, "FPS only"),
    (Preset::Row, "Compact row"),
    (Preset::Panel, "Full panel"),
];
const CORNERS: [(Corner, &str); 4] = [
    (Corner::TopLeft, "Top left"),
    (Corner::TopRight, "Top right"),
    (Corner::BottomLeft, "Bottom left"),
    (Corner::BottomRight, "Bottom right"),
];
const REFRESHES: [(u32, &str); 4] = [
    (250, "4 times a second"),
    (500, "Twice a second"),
    (1_000, "Once a second"),
    (2_000, "Every 2 seconds"),
];

fn stat_name(stat: Stat) -> &'static str {
    match stat {
        Stat::Fps => "FPS",
        Stat::FrameTime => "Frame time",
        Stat::Low => "1% low",
        Stat::GpuUse => "GPU use",
        Stat::GpuTemp => "GPU temperature",
        Stat::CpuUse => "CPU use",
        Stat::Ram => "RAM",
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// None while the state is in use or the window does not exist yet.
fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

struct Control {
    hwnd: HWND,
    id: u16,
    place: [i32; 4],
}

struct State {
    hwnd: HWND,
    controls: Vec<Control>,
    font: HFONT,
    heading: HFONT,
    painter: Painter,
    file: ConfigFile,
    /// What the file says.
    saved: Config,
    /// What the window says.
    config: Config,
    /// The list of stats: the chosen ones in their order, then the rest.
    order: Vec<(Stat, bool)>,
    refreshes: Vec<(u32, String)>,
    monitors: Vec<(Monitor, String)>,
    fonts: Vec<String>,
    has_gpu: bool,
}

/// Opens the window and returns when it is closed.
pub fn run(path: PathBuf) -> std::result::Result<(), String> {
    // SAFETY: plain calls with constant strings.
    unsafe {
        if let Ok(open) = FindWindowW(CLASS_NAME, None) {
            let _ = ShowWindow(open, SW_RESTORE);
            let _ = SetForegroundWindow(open);
            return Ok(());
        }
    }
    let mut file = ConfigFile::new(path);
    file.create_if_missing()?;
    let config = match file.read_if_changed() {
        Some(Ok(config)) => config,
        Some(Err(problem)) => {
            let backup = file.path.with_extension("toml.bak");
            if !system::ask(&format!(
                "config.toml has a mistake:\n{problem}\n\n\
                 Start again from the default settings? The old file is kept as {}.",
                backup.display()
            )) {
                return system::open_in_notepad(&file.path);
            }
            std::fs::rename(&file.path, &backup)
                .and_then(|()| std::fs::write(&file.path, DEFAULT_FILE))
                .map_err(|e| format!("Can't replace {}: {e}", file.path.display()))?;
            file.read_if_changed();
            Config::default()
        }
        None => return Err(format!("Can't read {}", file.path.display())),
    };
    open(file, config).map_err(|e| format!("Can't open the settings: {e}"))?;

    let mut message = MSG::default();
    // SAFETY: the usual message loop for a window with controls.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let Some(window) = with(|s| s.hwnd) else {
                break;
            };
            if hotkey_pressed(&message) || IsDialogMessageW(window, &message).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    STATE.with(|s| s.borrow_mut().take());
    Ok(())
}

fn open(mut file: ConfigFile, config: Config) -> std::result::Result<(), String> {
    let text = |e: windows::core::Error| e.to_string();
    // SAFETY: the class and its procedure live as long as the program.
    let hwnd = unsafe {
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_BAR_CLASSES | ICC_UPDOWN_CLASS | ICC_STANDARD_CLASSES,
        });
        let instance = GetModuleHandleW(None).map_err(text)?.into();
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW).map_err(text)?,
            hIcon: crate::tray::draw_icon().map_err(text)?,
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        });
        CreateWindowExW(
            WS_EX_CONTROLPARENT,
            CLASS_NAME,
            w!("slimfps settings"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            400,
            300,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(text)?
    };

    let painter = Painter::new(&config.look).or_else(|_| {
        // The font is not installed. The window shows that as a problem.
        Painter::new(&Default::default())
    })?;
    let mut fonts = paint::font_names();
    if !fonts.contains(&config.look.font) {
        fonts.insert(0, config.look.font.clone());
    }
    let mut state = State {
        hwnd,
        controls: Vec::new(),
        font: HFONT::default(),
        heading: HFONT::default(),
        painter,
        saved: config.clone(),
        config,
        order: Vec::new(),
        refreshes: Vec::new(),
        monitors: Vec::new(),
        fonts,
        has_gpu: Gpu::find().is_some(),
        file: {
            file.read_if_changed();
            file
        },
    };
    state.create_controls().map_err(text)?;
    STATE.with(|s| *s.borrow_mut() = Some(state));
    with(|s| {
        s.fill();
        s.resize();
        s.update();
    });
    // SAFETY: plain calls on our own window, without holding the state.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

impl State {
    fn create_controls(&mut self) -> Result<()> {
        let (label, push) = (w!("STATIC"), w!("BUTTON"));
        let combo = WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32;
        let edit = WS_TABSTOP.0 | ES_AUTOHSCROLL as u32;
        let number = edit | ES_NUMBER as u32;
        let button = WS_TABSTOP.0;
        let check = WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32;
        let swatch = WS_TABSTOP.0 | BS_OWNERDRAW as u32;
        let slider = WS_TABSTOP.0 | TBS_NOTICKS;
        let right = SS_RIGHT;

        // Three columns. Each label comes right before its control, which is
        // how screen readers know what the control is for.
        let (a, b, c, top) = (12, 296, 580, 260);
        self.add(label, "What to show", HEADING, 0, [a, top, 272, 20])?;
        self.add(label, "Preset", 0, 0, [a, top + 27, 76, 18])?;
        self.add(COMBO, "", PRESET, combo, [a + 78, top + 23, 194, 200])?;
        let list = WS_TABSTOP.0
            | WS_BORDER.0
            | LVS_REPORT
            | LVS_NOCOLUMNHEADER
            | LVS_SINGLESEL
            | LVS_SHOWSELALWAYS;
        self.add(WC_LISTVIEWW, "Stats", STATS, list, [a, top + 54, 200, 142])?;
        self.add(push, "Up", UP, button, [a + 210, top + 54, 62, 27])?;
        self.add(push, "Down", DOWN, button, [a + 210, top + 85, 62, 27])?;
        self.add(
            push,
            "Frame time graph",
            GRAPH,
            check,
            [a, top + 203, 240, 20],
        )?;
        self.add(label, "Update", 0, 0, [a, top + 235, 76, 18])?;
        self.add(COMBO, "", REFRESH, combo, [a + 78, top + 231, 194, 200])?;
        self.add(
            label,
            "Hide over these programs (like paint.exe)",
            0,
            0,
            [a, top + 269, 272, 18],
        )?;
        self.add(EDIT, "", IGNORE, edit, [a, top + 289, 272, 24])?;

        self.add(label, "Look", HEADING, 0, [b, top, 272, 20])?;
        self.add(label, "Font", 0, 0, [b, top + 27, 98, 18])?;
        self.add(COMBO, "", FONT, combo, [b + 100, top + 23, 172, 320])?;
        self.add(label, "Size", 0, 0, [b, top + 60, 98, 18])?;
        self.add(EDIT, "", SIZE, edit, [b + 100, top + 56, 70, 24])?;
        for (i, (id, text)) in [
            (TEXT_COLOR, "Numbers"),
            (LABEL_COLOR, "Labels"),
            (GRAPH_COLOR, "Graph"),
            (BOX_COLOR, "Box"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = top + 92 + 31 * i as i32;
            self.add(label, text, 0, 0, [b, y + 4, 98, 18])?;
            self.add(push, text, id, swatch, [b + 100, y, 172, 25])?;
        }
        self.add(
            push,
            "Box behind the text",
            BOX,
            check,
            [b, top + 220, 240, 20],
        )?;
        for (y, text, id, value) in [
            (top + 249, "Box opacity", BOX_OPACITY, BOX_OPACITY_TEXT),
            (top + 281, "Overall opacity", OPACITY, OPACITY_TEXT),
        ] {
            self.add(label, text, 0, 0, [b, y + 4, 98, 18])?;
            self.add(TRACKBAR, text, id, slider, [b + 94, y, 138, 28])?;
            self.add(label, "", value, right, [b + 232, y + 4, 40, 18])?;
        }
        self.add(
            label,
            "0% is see-through, 100% is solid",
            0,
            0,
            [b, top + 312, 250, 18],
        )?;

        self.add(label, "Position", HEADING, 0, [c, top, 272, 20])?;
        self.add(label, "Corner", 0, 0, [c, top + 27, 110, 18])?;
        self.add(COMBO, "", CORNER, combo, [c + 112, top + 23, 160, 200])?;
        self.add(label, "Screen", 0, 0, [c, top + 59, 110, 18])?;
        self.add(COMBO, "", MONITOR, combo, [c + 112, top + 55, 160, 200])?;
        self.add(label, "Gap to the side", 0, 0, [c, top + 91, 110, 18])?;
        self.add(EDIT, "", OFFSET_X, number, [c + 112, top + 87, 70, 24])?;
        self.add(label, "Gap to top/bottom", 0, 0, [c, top + 122, 110, 18])?;
        self.add(EDIT, "", OFFSET_Y, number, [c + 112, top + 118, 70, 24])?;

        self.add(label, "Hotkeys", HEADING, 0, [c, top + 168, 272, 20])?;
        for (i, text) in ["Show or hide", "Next preset", "Next corner"]
            .into_iter()
            .enumerate()
        {
            let y = top + 191 + 31 * i as i32;
            self.add(label, text, 0, 0, [c, y + 4, 110, 18])?;
            let keys = edit | ES_READONLY as u32;
            self.add(EDIT, "", HOTKEYS[i], keys, [c + 112, y, 160, 24])?;
        }
        self.add(
            label,
            "Click a field and press the new keys.\nBackspace turns the hotkey off.",
            0,
            0,
            [c, top + 289, 250, 36],
        )?;

        let y = 608;
        self.add(push, "Defaults", DEFAULTS, button, [a, y, 90, 28])?;
        self.add(push, "Edit as text", AS_TEXT, button, [a + 98, y, 100, 28])?;
        self.add(label, "", STATUS, SS_ENDELLIPSIS, [a + 212, y + 6, 420, 18])?;
        let default = button | BS_DEFPUSHBUTTON as u32;
        self.add(push, "Save", SAVE, default, [c + 76, y, 94, 28])?;
        self.add(push, "Close", CLOSE, button, [c + 178, y, 94, 28])?;

        // SAFETY: plain messages to controls we just made.
        unsafe {
            let list = self.control(STATS);
            let styles = LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT;
            send(
                list,
                LVM_SETEXTENDEDLISTVIEWSTYLE,
                styles as usize,
                styles as isize,
            );
            let column = LVCOLUMNW {
                mask: LVCF_WIDTH,
                cx: 100,
                ..Default::default()
            };
            send(list, LVM_INSERTCOLUMNW, 0, &raw const column as isize);
            for id in [SIZE, OFFSET_X, OFFSET_Y] {
                let arrows = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    UPDOWN_CLASSW,
                    None,
                    WS_CHILD
                        | WS_VISIBLE
                        | WINDOW_STYLE(
                            UDS_SETBUDDYINT | UDS_ALIGNRIGHT | UDS_ARROWKEYS | UDS_NOTHOUSANDS,
                        ),
                    0,
                    0,
                    0,
                    0,
                    Some(self.hwnd),
                    Some(HMENU((id + 100) as usize as _)),
                    None,
                    None,
                )?;
                let (low, high) = if id == SIZE { (8, 96) } else { (0, 5_000) };
                send(arrows, UDM_SETRANGE32, low, high);
                self.controls.push(Control {
                    hwnd: arrows,
                    id: id + 100,
                    place: [0; 4],
                });
            }
            send(self.control(BOX_OPACITY), TBM_SETRANGE, 1, 100 << 16);
            send(self.control(OPACITY), TBM_SETRANGE, 1, (100 << 16) | 10);
        }
        Ok(())
    }

    fn add(
        &mut self,
        class: PCWSTR,
        text: &str,
        id: u16,
        style: u32,
        place: [i32; 4],
    ) -> Result<()> {
        let border = if class == EDIT {
            WS_EX_CLIENTEDGE
        } else {
            WINDOW_EX_STYLE(0)
        };
        // SAFETY: a standard control inside our own window.
        let hwnd = unsafe {
            CreateWindowExW(
                border,
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(self.hwnd),
                Some(HMENU(id as usize as _)),
                None,
                None,
            )?
        };
        self.controls.push(Control { hwnd, id, place });
        Ok(())
    }

    fn control(&self, id: u16) -> HWND {
        let found = self.controls.iter().find(|c| c.id == id);
        found.expect("a control we made").hwnd
    }

    /// Puts the settings into the controls.
    fn fill(&mut self) {
        let c = self.config.clone();
        let choices = PRESETS.map(|(_, name)| name.to_owned());
        self.choices(PRESET, &choices, position(&PRESETS, &c.preset));
        self.fill_stats();

        self.refreshes = REFRESHES.map(|(ms, name)| (ms, name.into())).into();
        if !self.refreshes.iter().any(|(ms, _)| *ms == c.refresh_ms) {
            let own = (c.refresh_ms, format!("Every {} ms", c.refresh_ms));
            self.refreshes.push(own);
            self.refreshes.sort_by_key(|(ms, _)| *ms);
        }
        let names: Vec<_> = self.refreshes.iter().map(|(_, n)| n.clone()).collect();
        self.choices(REFRESH, &names, position(&self.refreshes, &c.refresh_ms));
        self.set_text(IGNORE, &c.ignore.join(", "));

        let at = self.fonts.iter().position(|f| *f == c.look.font);
        self.choices(FONT, &self.fonts, at);
        self.set_text(SIZE, &c.look.size.to_string());
        self.set_checked(BOX, c.look.background);
        for (id, value) in [
            (BOX_OPACITY, c.look.background_opacity),
            (OPACITY, c.look.opacity),
        ] {
            send(self.control(id), TBM_SETPOS, 1, value as isize);
        }

        let choices = CORNERS.map(|(_, name)| name.to_owned());
        self.choices(CORNER, &choices, position(&CORNERS, &c.position.corner));
        self.monitors = vec![(Monitor::Game, "Where the game is".into())];
        let connected = (1..=16)
            .take_while(|n| system::monitor(*n).is_some())
            .count() as u32;
        self.monitors.extend((1..=connected).map(|n| {
            let main = if n == 1 { " (main)" } else { "" };
            (Monitor::Number(n), format!("Screen {n}{main}"))
        }));
        if let Monitor::Number(n) = c.position.monitor {
            if n > connected {
                let missing = format!("Screen {n} (not connected)");
                self.monitors.push((c.position.monitor, missing));
            }
        }
        let names: Vec<_> = self.monitors.iter().map(|(_, n)| n.clone()).collect();
        self.choices(
            MONITOR,
            &names,
            position(&self.monitors, &c.position.monitor),
        );
        self.set_text(OFFSET_X, &c.position.offset[0].to_string());
        self.set_text(OFFSET_Y, &c.position.offset[1].to_string());
        self.show_hotkeys();
    }

    /// The list belongs to the chosen preset.
    fn fill_stats(&mut self) {
        let content = self.config.content(self.config.preset);
        let mut order: Vec<_> = content.stats.iter().map(|s| (*s, true)).collect();
        let rest = Stat::ALL.into_iter().filter(|s| !content.stats.contains(s));
        order.extend(rest.map(|s| (s, false)));
        let graph = content.graph;
        self.order = order;
        self.set_checked(GRAPH, graph);
        self.show_order(None);
    }

    fn show_order(&self, selected: Option<usize>) {
        let list = self.control(STATS);
        send(list, LVM_DELETEALLITEMS, 0, 0);
        for (i, (stat, on)) in self.order.iter().enumerate() {
            let text = HSTRING::from(stat_name(*stat));
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: i as i32,
                pszText: windows::core::PWSTR(text.as_ptr().cast_mut()),
                ..Default::default()
            };
            send(list, LVM_INSERTITEMW, 0, &raw const item as isize);
            set_item(list, i, (u32::from(*on) + 1) << 12, LVIS_STATEIMAGEMASK.0);
        }
        if let Some(i) = selected {
            let both = LVIS_SELECTED.0 | LVIS_FOCUSED.0;
            set_item(list, i, both, both);
        }
    }

    fn show_hotkeys(&self) {
        let h = &self.config.hotkeys;
        for (id, hotkey) in HOTKEYS
            .into_iter()
            .zip([&h.show_hide, &h.next_preset, &h.next_corner])
        {
            let text = if hotkey.key == 0 { "Off" } else { &hotkey.text };
            self.set_text(id, text);
        }
    }

    /// Reads the controls after the user changed something. What is not a
    /// valid number is a problem, and then nothing can be saved.
    fn read(&mut self) -> std::result::Result<(), String> {
        let number = |id, name: &str| {
            let text = self.text(id);
            let value = text.trim().replace(',', ".").parse::<f32>();
            value.map_err(|_| format!("{name} needs a number"))
        };
        let mut c = self.config.clone();
        let size = number(SIZE, "Size");
        let side = number(OFFSET_X, "\"Gap to the side\"");
        let top = number(OFFSET_Y, "\"Gap to top/bottom\"");

        if let Some(i) = self.chosen(REFRESH) {
            c.refresh_ms = self.refreshes[i].0;
        }
        c.ignore = self
            .text(IGNORE)
            .split(',')
            .map(|n| n.trim().trim_matches('"').to_owned())
            .filter(|n| !n.is_empty())
            .collect();
        if let Some(i) = self.chosen(FONT) {
            c.look.font = self.fonts[i].clone();
        }
        c.look.background = self.is_checked(BOX);
        c.look.background_opacity = self.slider(BOX_OPACITY);
        c.look.opacity = self.slider(OPACITY);
        if let Some(i) = self.chosen(CORNER) {
            c.position.corner = CORNERS[i].0;
        }
        if let Some(i) = self.chosen(MONITOR) {
            c.position.monitor = self.monitors[i].0;
        }
        let graph = self.is_checked(GRAPH);
        let list = self.control(STATS);
        for (i, (_, on)) in self.order.iter_mut().enumerate() {
            let state = send(list, LVM_GETITEMSTATE, i, LVIS_STATEIMAGEMASK.0 as isize);
            *on = (state >> 12) == 2;
        }
        let stats = self.order.iter().filter(|(_, on)| *on).map(|(s, _)| *s);
        let content = c.content_mut(c.preset);
        content.stats = stats.collect();
        content.graph = graph;

        self.config = c;
        self.config.look.size = size?;
        self.config.position.offset = [side? as u32, top? as u32];
        Ok(())
    }

    /// Something changed: check it and show it.
    fn changed(&mut self) {
        let result = self.read();
        self.show(result);
    }

    fn update(&mut self) {
        self.show(Ok(()));
    }

    fn show(&mut self, read: std::result::Result<(), String>) {
        let result = read
            .and_then(|()| {
                let content = self.config.content(self.config.preset);
                if content.stats.is_empty() && !content.graph {
                    return Err("Choose at least one stat or the graph".into());
                }
                if !(8.0..=96.0).contains(&self.config.look.size) {
                    return Err("Size must be between 8 and 96".into());
                }
                self.config.check()
            })
            .and_then(|()| self.painter.set_look(&self.config.look));
        let changed = self.config != self.saved;
        let status = match &result {
            Err(problem) => problem.clone(),
            Ok(()) if changed => "Not saved yet".into(),
            Ok(()) => String::new(),
        };
        self.set_text(STATUS, &status);
        self.enable(SAVE, result.is_ok() && changed);
        let look = &self.config.look;
        self.enable(BOX_COLOR, look.background);
        self.enable(BOX_OPACITY, look.background);
        self.set_text(BOX_OPACITY_TEXT, &format!("{}%", look.background_opacity));
        self.set_text(OPACITY_TEXT, &format!("{}%", look.opacity));
        // SAFETY: plain calls on our own windows.
        unsafe {
            for id in [TEXT_COLOR, LABEL_COLOR, GRAPH_COLOR, BOX_COLOR] {
                let _ = InvalidateRect(Some(self.control(id)), None, false);
            }
            let preview = self.scaled(PREVIEW);
            let _ = InvalidateRect(Some(self.hwnd), Some(&preview), false);
        }
    }

    fn save(&mut self) {
        let config = self.config.clone();
        match self.file.save(&config) {
            Ok(()) => {
                self.saved = config;
                self.update();
                self.set_text(STATUS, "Saved. A running slimfps uses it right away.");
            }
            Err(problem) => self.set_text(STATUS, &problem),
        }
    }

    /// config.toml may have been edited as text while we were open.
    fn look_at_file(&mut self) {
        let changed = self.config != self.saved;
        if let Some(Ok(config)) = self.file.read_if_changed() {
            self.saved = config.clone();
            if !changed {
                self.config = config;
                self.fill();
            }
            self.update();
        }
    }

    fn move_stat(&mut self, down: bool) {
        let next = LVNI_SELECTED as isize;
        let i = send(self.control(STATS), LVM_GETNEXTITEM, usize::MAX, next);
        let to = if down { i + 1 } else { i - 1 };
        let all = 0..self.order.len() as isize;
        if all.contains(&i) && all.contains(&to) {
            self.order.swap(i as usize, to as usize);
            self.show_order(Some(to as usize));
            self.changed();
        }
    }

    fn color(&mut self, id: u16) -> &mut Color {
        let look = &mut self.config.look;
        match id {
            TEXT_COLOR => &mut look.text_color,
            LABEL_COLOR => &mut look.label_color,
            GRAPH_COLOR => &mut look.graph_color,
            _ => &mut look.background_color,
        }
    }

    /// `keys` None = turned off.
    fn set_hotkey(&mut self, index: usize, keys: Option<(u32, u32)>) {
        let hotkey = match keys {
            None => Hotkey::try_from(String::new()),
            Some((modifiers, key)) => match Hotkey::from_keys(modifiers, key) {
                Some(hotkey) => hotkey,
                None => Err("slimfps can't use that key".into()),
            },
        };
        let h = &mut self.config.hotkeys;
        let mut all = [&mut h.show_hide, &mut h.next_preset, &mut h.next_corner];
        let result = hotkey.and_then(|new| {
            let same = |h: &Hotkey| (h.modifiers, h.key) == (new.modifiers, new.key);
            let others = all.iter().enumerate().filter(|(i, _)| *i != index);
            if new.key != 0 && others.into_iter().any(|(_, h)| same(h)) {
                return Err(format!("{} is already one of the hotkeys", new.text));
            }
            *all[index] = new;
            Ok(())
        });
        self.show_hotkeys();
        match result {
            Ok(()) => self.changed(),
            Err(problem) => self.set_text(STATUS, &problem),
        }
    }

    fn dpi(&self) -> i32 {
        // SAFETY: plain query on our own window.
        unsafe { GetDpiForWindow(self.hwnd) as i32 }
    }

    fn scaled(&self, [x, y, width, height]: [i32; 4]) -> RECT {
        let dpi = self.dpi();
        let scale = |v: i32| (v * dpi + 48) / 96;
        RECT {
            left: scale(x),
            top: scale(y),
            right: scale(x + width),
            bottom: scale(y + height),
        }
    }

    /// The window in the middle of its screen, at the right size.
    fn resize(&mut self) {
        let size = self.scaled([0, 0, WIDTH, HEIGHT]);
        let mut frame = size;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: plain calls on our own window with valid pointers.
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongW(self.hwnd, GWL_STYLE) as u32);
            let _ = AdjustWindowRectExForDpi(
                &mut frame,
                style,
                false,
                WS_EX_CONTROLPARENT,
                self.dpi() as u32,
            );
            let monitor = MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST);
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
            let area = info.rcWork;
            let _ = SetWindowPos(
                self.hwnd,
                None,
                area.left + ((area.right - area.left - width) / 2).max(0),
                area.top + ((area.bottom - area.top - height) / 2).max(0),
                width,
                height,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.arrange();
    }

    fn arrange(&mut self) {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let old = [self.font, self.heading];
        // SAFETY: plain calls on our own windows. The old font is deleted when
        // no control uses it any more.
        unsafe {
            let _ = SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&raw mut metrics).cast()),
                0,
                self.dpi() as u32,
            );
            let mut font = metrics.lfMessageFont;
            self.font = CreateFontIndirectW(&font);
            font.lfWeight = 600;
            font.lfHeight = font.lfHeight * 5 / 4;
            self.heading = CreateFontIndirectW(&font);
            for control in self.controls.iter().filter(|c| c.id < 100) {
                let r = self.scaled(control.place);
                let _ = MoveWindow(
                    control.hwnd,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    false,
                );
                let font = if control.id == HEADING {
                    self.heading
                } else {
                    self.font
                };
                send(control.hwnd, WM_SETFONT, font.0 as usize, 0);
            }
            for id in [SIZE, OFFSET_X, OFFSET_Y] {
                let edit = self.control(id);
                send(self.control(id + 100), UDM_SETBUDDY, edit.0 as usize, 0);
            }
            let list = self.control(STATS);
            let mut inside = RECT::default();
            let _ = GetClientRect(list, &mut inside);
            send(list, LVM_SETCOLUMNWIDTH, 0, inside.right as isize);
            for font in old {
                let _ = DeleteObject(font.into());
            }
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    fn choices(&self, id: u16, names: &[String], chosen: Option<usize>) {
        let combo = self.control(id);
        send(combo, CB_RESETCONTENT, 0, 0);
        for name in names {
            let name = HSTRING::from(name);
            send(combo, CB_ADDSTRING, 0, name.as_ptr() as isize);
        }
        send(combo, CB_SETCURSEL, chosen.unwrap_or(usize::MAX), 0);
    }

    fn chosen(&self, id: u16) -> Option<usize> {
        usize::try_from(send(self.control(id), CB_GETCURSEL, 0, 0)).ok()
    }

    fn slider(&self, id: u16) -> u32 {
        send(self.control(id), TBM_GETPOS, 0, 0) as u32
    }

    fn is_checked(&self, id: u16) -> bool {
        send(self.control(id), BM_GETCHECK, 0, 0) == 1
    }

    fn set_checked(&self, id: u16, on: bool) {
        send(self.control(id), BM_SETCHECK, on.into(), 0);
    }

    fn text(&self, id: u16) -> String {
        let mut text = [0u16; 2048];
        // SAFETY: the buffer is passed with its size.
        let length = unsafe { GetWindowTextW(self.control(id), &mut text) };
        String::from_utf16_lossy(&text[..length as usize])
    }

    fn set_text(&self, id: u16, text: &str) {
        // SAFETY: Windows copies the text.
        let _ = unsafe { SetWindowTextW(self.control(id), &HSTRING::from(text)) };
    }

    fn enable(&self, id: u16, on: bool) {
        // SAFETY: plain call on our own control.
        let _ = unsafe { EnableWindow(self.control(id), on) };
    }

    /// The overlay in its corner of a made-up game scene.
    fn paint_preview(&mut self, dc: HDC) {
        let area = self.scaled(PREVIEW);
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let dpi = self.dpi();
        let config = &self.config;
        let content = example(config, self.has_gpu);
        let Ok(size) = self.painter.draw(&content, dpi as u32) else {
            return;
        };
        let (width_f, height_f) = (width as f32, height as f32);
        let offset = config
            .position
            .offset
            .map(|v| (v as f32) * dpi as f32 / 96.0);
        // Long distances and big text would not fit in the small scene.
        let dx = offset[0].min(width_f / 4.0);
        let dy = offset[1].min(height_f / 4.0);
        let shrink = ((width_f - 2.0 * dx) / size.cx as f32)
            .min((height_f - 2.0 * dy) / size.cy as f32)
            .min(1.0);
        let shown = [size.cx, size.cy].map(|v| (v as f32 * shrink) as i32);
        let (dx, dy) = (dx as i32, dy as i32);
        let (left, right) = (dx, width - dx - shown[0]);
        let (top, bottom) = (dy, height - dy - shown[1]);
        let (x, y) = match config.position.corner {
            Corner::TopLeft => (left, top),
            Corner::TopRight => (right, top),
            Corner::BottomRight => (right, bottom),
            Corner::BottomLeft => (left, bottom),
        };
        // SAFETY: drawing into a bitmap of our own, copied to the window at
        // the end so nothing flickers. Everything made here is freed here.
        unsafe {
            let memory = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, width, height);
            let old = SelectObject(memory, bitmap.into());
            scene(memory, width, height);
            let _ = AlphaBlend(
                memory,
                x,
                y,
                shown[0],
                shown[1],
                self.painter.dc,
                0,
                0,
                size.cx,
                size.cy,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    SourceConstantAlpha: (config.look.opacity * 255 / 100) as u8,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                    ..Default::default()
                },
            );
            let _ = BitBlt(
                dc,
                area.left,
                area.top,
                width,
                height,
                Some(memory),
                0,
                0,
                SRCCOPY,
            );
            SelectObject(memory, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
        }
    }

    fn paint_swatch(&mut self, item: &DRAWITEMSTRUCT) {
        let color = *self.color(item.CtlID as u16);
        let off = item.itemState.0 & ODS_DISABLED.0 != 0;
        // SAFETY: drawing where Windows asked us to, with a brush we free.
        unsafe {
            if off {
                FillRect(item.hDC, &item.rcItem, GetSysColorBrush(COLOR_BTNFACE));
            } else {
                let brush = CreateSolidBrush(colorref(color));
                FillRect(item.hDC, &item.rcItem, brush);
                let _ = DeleteObject(brush.into());
            }
            FrameRect(item.hDC, &item.rcItem, GetSysColorBrush(COLOR_BTNSHADOW));
            if item.itemState.0 & ODS_FOCUS.0 != 0 {
                let mut inside = item.rcItem;
                let _ = InflateRect(&mut inside, -3, -3);
                let _ = DrawFocusRect(item.hDC, &inside);
            }
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        for font in [self.font, self.heading] {
            // SAFETY: the window that used it is gone.
            let _ = unsafe { DeleteObject(font.into()) };
        }
    }
}

const COMBO: PCWSTR = w!("COMBOBOX");
const EDIT: PCWSTR = w!("EDIT");
// Missing in the modules of the `windows` crate that we use.
const SS_RIGHT: u32 = 2;
const SS_ENDELLIPSIS: u32 = 0x4000;
const TBM_GETPOS: u32 = WM_USER;
const TRACKBAR: PCWSTR = w!("msctls_trackbar32");

fn send(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: only used for our own controls, with the documented parameters.
    unsafe { SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

fn set_item(list: HWND, index: usize, state: u32, mask: u32) {
    let item = LVITEMW {
        state: LIST_VIEW_ITEM_STATE_FLAGS(state),
        stateMask: LIST_VIEW_ITEM_STATE_FLAGS(mask),
        ..Default::default()
    };
    send(list, LVM_SETITEMSTATE, index, &raw const item as isize);
}

fn position<T: PartialEq, N>(all: &[(T, N)], wanted: &T) -> Option<usize> {
    all.iter().position(|(value, _)| value == wanted)
}

fn colorref(c: Color) -> COLORREF {
    COLORREF(u32::from_le_bytes([c.r, c.g, c.b, 0]))
}

/// The chosen preset with typical numbers.
fn example(config: &Config, has_gpu: bool) -> Content {
    let readings = Readings {
        frames: Some(Snapshot {
            fps: 144.0,
            frame_ms: 6.9,
            low_1_percent: Some(98.0),
        }),
        has_gpu,
        gpu_use: Some(87.0),
        gpu_celsius: Some(68.0),
        cpu_use: Some(24.0),
        ram_gb: Some(11.6),
    };
    let graph = (0..100).map(|i| match i {
        31 | 32 => 14.0,
        74 => 19.0,
        _ => 6.9 + 0.5 * (i as f32 * 0.7).sin(),
    });
    let preset = config.preset;
    Content::new(preset, config.content(preset), &readings, graph.collect())
}

/// A sky that gets bright towards the ground, to see how the text does on
/// dark and on light.
///
/// # Safety
/// `dc` must be a valid drawing target.
unsafe fn scene(dc: HDC, width: i32, height: i32) {
    let horizon = height * 7 / 10;
    let vertex = |x, y, [r, g, b]: [u16; 3]| TRIVERTEX {
        x,
        y,
        Red: r << 8,
        Green: g << 8,
        Blue: b << 8,
        Alpha: 0,
    };
    let points = [
        vertex(0, 0, [28, 44, 92]),
        vertex(width, horizon, [222, 188, 160]),
        vertex(0, horizon, [70, 104, 74]),
        vertex(width, height, [30, 52, 40]),
    ];
    let halves = [
        GRADIENT_RECT {
            UpperLeft: 0,
            LowerRight: 1,
        },
        GRADIENT_RECT {
            UpperLeft: 2,
            LowerRight: 3,
        },
    ];
    let _ = GradientFill(
        dc,
        &points,
        halves.as_ptr().cast(),
        halves.len() as u32,
        GRADIENT_FILL_RECT_V,
    );
}

/// Takes key presses in the hotkey fields before anything else sees them.
fn hotkey_pressed(message: &MSG) -> bool {
    let field = with(|s| HOTKEYS.iter().position(|id| s.control(*id) == message.hwnd));
    let Some(Some(field)) = field else {
        return false;
    };
    if !matches!(message.message, WM_KEYDOWN | WM_SYSKEYDOWN) {
        return false;
    }
    // SAFETY: plain query.
    let down = |key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe {
        GetKeyState(key.0.into()) < 0
    };
    let mut modifiers = 0;
    for (bit, on) in [
        (1, down(VK_MENU)),
        (2, down(VK_CONTROL)),
        (4, down(VK_SHIFT)),
        (8, down(VK_LWIN) || down(VK_RWIN)),
    ] {
        modifiers |= if on { bit } else { 0 };
    }
    let key = message.wParam.0 as u32;
    let is = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| key == u32::from(k.0);
    // Keys for getting around in the window keep working.
    if is(VK_TAB) || is(VK_ESCAPE) || is(VK_RETURN) || (modifiers == 1 && key == 0x73) {
        return false;
    }
    if matches!(key, 0x10..=0x12 | 0x5B | 0x5C) {
        return true; // Ctrl, Shift, Alt or Win: wait for the key itself.
    }
    let off = is(VK_BACK);
    with(|s| s.set_hotkey(field, (!off).then_some((modifiers, key))));
    true
}

/// Windows' own color window. Runs without holding the state, because our
/// window must still be able to paint itself behind it.
fn choose_color(id: u16) {
    let Some((owner, color)) = with(|s| (s.hwnd, *s.color(id))) else {
        return;
    };
    let mut custom = with(|s| {
        let look = [&s.saved.look, &s.config.look];
        look.map(|l| {
            [
                l.text_color,
                l.label_color,
                l.graph_color,
                l.background_color,
            ]
        })
        .concat()
    })
    .unwrap_or_default()
    .into_iter()
    .map(colorref)
    .collect::<Vec<_>>();
    custom.resize(16, COLORREF(0xFF_FFFF));
    let mut request = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: colorref(color),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        ..Default::default()
    };
    // SAFETY: the structure and the 16 colors outlive the call.
    if unsafe { ChooseColorW(&mut request) }.as_bool() {
        let [r, g, b, _] = request.rgbResult.0.to_le_bytes();
        with(|s| {
            *s.color(id) = Color { r, g, b };
            s.changed();
        });
    }
}

/// True if the window may close.
fn may_close() -> bool {
    let Some((hwnd, true)) = with(|s| (s.hwnd, s.config != s.saved)) else {
        return true;
    };
    // SAFETY: constant strings.
    let answer = unsafe {
        MessageBoxW(
            Some(hwnd),
            w!("Save your changes?"),
            w!("slimfps settings"),
            MB_YESNOCANCEL | MB_ICONQUESTION,
        )
    };
    match answer {
        IDYES => with(|s| {
            // Not possible while something is wrong; then stay open.
            s.changed();
            // SAFETY: plain query on our own control.
            let ok = unsafe { IsWindowEnabled(s.control(SAVE)) }.as_bool();
            if ok {
                s.save();
            }
            s.config == s.saved
        })
        .unwrap_or(false),
        IDNO => true,
        _ => false,
    }
}

fn command(hwnd: HWND, id: u16, code: u32) {
    match (id, code) {
        (SAVE, BN_CLICKED) => _ = with(State::save),
        // SAFETY: plain call on our own window.
        (CLOSE, BN_CLICKED) => {
            _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
        }
        (UP | DOWN, BN_CLICKED) => _ = with(|s| s.move_stat(id == DOWN)),
        (TEXT_COLOR | LABEL_COLOR | GRAPH_COLOR | BOX_COLOR, BN_CLICKED) => choose_color(id),
        (GRAPH | BOX, BN_CLICKED) => _ = with(State::changed),
        (DEFAULTS, BN_CLICKED) => {
            _ = with(|s| {
                s.config = Config::default();
                s.fill();
                s.update();
            })
        }
        (AS_TEXT, BN_CLICKED) => {
            _ = with(|s| {
                if let Err(problem) = system::open_in_notepad(&s.file.path) {
                    s.set_text(STATUS, &problem);
                }
            })
        }
        (PRESET, CBN_SELCHANGE) => {
            _ = with(|s| {
                if let Some(i) = s.chosen(PRESET) {
                    s.config.preset = PRESETS[i].0;
                    s.fill_stats();
                    s.changed();
                }
            })
        }
        (REFRESH | FONT | CORNER | MONITOR, CBN_SELCHANGE)
        | (IGNORE | SIZE | OFFSET_X | OFFSET_Y, EN_CHANGE) => _ = with(State::changed),
        _ => {}
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            command(hwnd, wparam.0 as u16, (wparam.0 >> 16) as u32 & 0xFFFF);
            return LRESULT(0);
        }
        WM_HSCROLL => {
            with(State::changed);
            return LRESULT(0);
        }
        WM_NOTIFY => {
            let header = &*(lparam.0 as *const NMHDR);
            if header.idFrom == usize::from(STATS) && header.code == LVN_ITEMCHANGED {
                with(State::changed);
            }
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut paint);
            with(|s| s.paint_preview(dc));
            let _ = EndPaint(hwnd, &paint);
            return LRESULT(0);
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(HDC(wparam.0 as _), TRANSPARENT);
            return LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize);
        }
        WM_DRAWITEM => {
            let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
            with(|s| s.paint_swatch(item));
            return LRESULT(1);
        }
        WM_ACTIVATE if wparam.0 & 0xFFFF != 0 => _ = with(State::look_at_file),
        WM_SETFOCUS => {
            // Keyboard users start at the first control.
            if let Some(first) = with(|s| s.control(PRESET)) {
                let _ = SetFocus(Some(first));
            }
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let r = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            with(State::arrange);
            return LRESULT(0);
        }
        WM_CLOSE => {
            if may_close() {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_go_to_windows_and_back() {
        let orange = Color {
            r: 255,
            g: 128,
            b: 1,
        };
        assert_eq!(colorref(orange).0, 0x0001_80FF);
    }

    #[test]
    fn the_example_shows_every_stat() {
        let config = Config {
            preset: Preset::Panel,
            ..Config::default()
        };
        let content = example(&config, true);
        assert_eq!(content.items.len(), Stat::ALL.len());
        assert_eq!(content.graph.map(|g| g.len()), Some(100));
    }
}
