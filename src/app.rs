//! The running overlay: config, tray icon, hotkeys and the message loop.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use slimfps::config::{Config, ConfigFile, Corner, Monitor, Preset, Stat, FILE_NAME};
use slimfps::content::{Content, Readings};
use slimfps::gpu::Gpu;
use slimfps::overlay::{Overlay, Place};
use slimfps::sensors::{self, Cpu};
use slimfps::system;
use slimfps::tray::{
    self, autostart, Command, MenuState, Tray, HOTKEY_CORNER, HOTKEY_PRESET, HOTKEY_SHOW_HIDE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, SetTimer, MSG, WM_HOTKEY, WM_TIMER,
};

use crate::{Meter, Options};

/// How often the overlay checks which window is in front and where it is.
/// Shorter than the time between numbers, so it keeps up when the game window
/// moves and goes away quickly when you switch to another one.
const FOLLOW: Duration = Duration::from_millis(100);

const GRAPH_MS: f64 = 5_000.0;
const GRAPH_POINTS: usize = 100;

struct App {
    file: ConfigFile,
    config: Config,
    /// What is wrong with the file now. The config above is the last good one.
    problem: Option<String>,
    meter: Meter,
    overlay: Overlay,
    tray: Tray,
    gpu: Option<Gpu>,
    cpu: Cpu,
    // Start as in the config; hotkeys change them until it is saved again.
    preset: Preset,
    corner: Corner,
    on: bool,
    game: Option<u32>,
    content: Option<Content>,
    next_read: Instant,
}

pub fn run(options: &Options) -> Result<(), String> {
    let mut app = App::new(config_path(options)?, options)?;

    // SAFETY: a timer without a window; its messages arrive in the loop below.
    if unsafe { SetTimer(None, 0, FOLLOW.as_millis() as u32, None) } == 0 {
        return Err("Can't start a timer".into());
    }
    let mut message = MSG::default();
    // SAFETY: the usual message loop. It ends when one of our windows is closed.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        // Messages without a window are for us, not for a window procedure.
        if !message.hwnd.is_invalid() {
            // SAFETY: passes on a message we just received.
            unsafe { DispatchMessageW(&message) };
            continue;
        }
        let go_on = match message.message {
            WM_TIMER => app.tick()?,
            WM_HOTKEY => app.hotkey(message.wParam.0)?,
            tray::WM_OPEN_MENU => {
                let go_on = app.menu();
                system::give_back_memory();
                go_on
            }
            tray::WM_ICON_LOST => {
                app.tray.add();
                true
            }
            _ => true,
        };
        if !go_on {
            break;
        }
    }
    Ok(())
}

pub fn config_path(options: &Options) -> Result<PathBuf, String> {
    if let Some(path) = &options.config {
        return Ok(path.clone());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.with_file_name(FILE_NAME))
}

/// In a process of its own, so its memory is gone when it is closed.
fn open_settings(config: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe)
        .arg("--settings")
        .arg("--config")
        .arg(config)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

impl App {
    fn new(path: PathBuf, options: &Options) -> Result<Self, String> {
        let mut file = ConfigFile::new(path);
        let created = file.create_if_missing();
        let defaults = Config::default();
        let (mut config, mut problem) = match file.read_if_changed() {
            Some(Ok(config)) => (config, None),
            Some(Err(problem)) => (defaults.clone(), Some(problem)),
            None => (defaults.clone(), created.as_ref().err().cloned()),
        };
        let overlay = match Overlay::new(&config.look) {
            Ok(overlay) => overlay,
            // Most likely a font that is not installed.
            Err(e) => {
                problem = Some(e);
                config = defaults;
                Overlay::new(&config.look)?
            }
        };
        let app = Self {
            meter: Meter::start(options)?,
            overlay,
            tray: Tray::new().map_err(|e| format!("Can't create the tray icon: {e}"))?,
            gpu: Gpu::find(),
            cpu: Cpu::default(),
            preset: config.preset,
            corner: config.position.corner,
            on: true,
            game: None,
            content: None,
            next_read: Instant::now(),
            file,
            config,
            problem,
        };
        app.meter.set_ignored(&app.config.ignore);
        if created == Ok(true) {
            app.tray.notify(
                "slimfps is running",
                "The overlay appears when a game is in front. \
                 Click this icon for the settings or to quit.",
                false,
            );
        }
        app.report_problem("Using the default settings until this is fixed.");
        app.set_hotkeys();
        Ok(app)
    }

    fn report_problem(&self, then: &str) {
        if let Some(problem) = &self.problem {
            self.tray.notify(
                "config.toml has a mistake",
                &format!("{problem}\n{then}"),
                true,
            );
        }
    }

    fn set_hotkeys(&self) {
        let taken = tray::set_hotkeys(&self.config.hotkeys);
        if !taken.is_empty() {
            self.tray.notify(
                "A hotkey is not available",
                &format!(
                    "Another program already uses {}. Choose another one in config.toml.",
                    taken.join(" and ")
                ),
                true,
            );
        }
    }

    /// A mistake in the file changes nothing except the message about it.
    fn reload(&mut self) {
        let Some(result) = self.file.read_if_changed() else {
            return;
        };
        let result = result.and_then(|config| {
            if config.look != self.config.look {
                self.overlay.set_look(&config.look)?;
            }
            Ok(config)
        });
        let config = match result {
            Ok(config) => config,
            Err(problem) => {
                self.problem = Some(problem);
                self.report_problem("Your last good settings stay on.");
                return;
            }
        };
        if self.problem.take().is_some() {
            self.tray.notify(
                "config.toml is fine again",
                "The new settings are on.",
                false,
            );
        }
        let old = std::mem::replace(&mut self.config, config);
        self.preset = self.config.preset;
        self.corner = self.config.position.corner;
        if old.ignore != self.config.ignore {
            self.meter.set_ignored(&self.config.ignore);
        }
        if old.hotkeys != self.config.hotkeys {
            self.set_hotkeys();
        }
        self.next_read = Instant::now();
    }

    /// False = time to quit.
    fn tick(&mut self) -> Result<bool, String> {
        if self.meter.finished() {
            return Ok(false);
        }
        let now = Instant::now();
        if now >= self.next_read {
            // The timer is not exact, so aim a little early.
            self.next_read =
                now + Duration::from_millis(self.config.refresh_ms.into()) - FOLLOW / 2;
            self.reload();
            self.read()?;
            self.overlay.raise();
        }
        self.update()?;
        Ok(true)
    }

    fn read(&mut self) -> Result<(), String> {
        let reading = self.meter.read()?;
        if reading.pid != self.game {
            self.game = reading.pid;
            self.content = None;
        }
        // Asking the graphics chip can keep it awake, so only while needed.
        if self.game.is_none() || !self.on || self.place().is_none() {
            if let Some(gpu) = &mut self.gpu {
                gpu.restart();
            }
            self.cpu.restart();
            return Ok(());
        }
        let wanted = self.config.content(self.preset);
        let shows = |stat| wanted.stats.contains(&stat);
        let gpu = match &mut self.gpu {
            Some(gpu) if shows(Stat::GpuUse) || shows(Stat::GpuTemp) => gpu.read(),
            _ => Default::default(),
        };
        let readings = Readings {
            frames: reading.frames,
            has_gpu: self.gpu.is_some(),
            gpu_use: gpu.use_percent,
            gpu_celsius: gpu.celsius,
            cpu_use: if shows(Stat::CpuUse) {
                self.cpu.read()
            } else {
                None
            },
            ram_gb: sensors::ram_used_gb(),
        };
        let graph = if wanted.graph {
            self.meter.graph(GRAPH_MS, GRAPH_POINTS)
        } else {
            Vec::new()
        };
        self.content = Some(Content::new(self.preset, wanted, &readings, graph));
        Ok(())
    }

    /// None if the game is not in front.
    fn place(&self) -> Option<Place> {
        let front = system::foreground().filter(|f| Some(f.pid) == self.game)?;
        let (area, dpi) = match self.config.position.monitor {
            Monitor::Game => None,
            Monitor::Number(n) => system::monitor(n),
        }
        // A monitor that is not connected: use the game's window instead.
        .or_else(|| system::client_area(front.hwnd))?;
        Some(Place {
            area,
            dpi,
            corner: self.corner,
            offset: self.config.position.offset,
        })
    }

    fn update(&mut self) -> Result<(), String> {
        match (self.on.then(|| self.place()).flatten(), &self.content) {
            (Some(place), Some(content)) => self
                .overlay
                .show(&place, content)
                .map_err(|e| format!("Can't draw the overlay: {e}")),
            _ => {
                self.overlay.hide();
                Ok(())
            }
        }
    }

    fn hotkey(&mut self, id: usize) -> Result<bool, String> {
        match id {
            HOTKEY_SHOW_HIDE => self.on = !self.on,
            HOTKEY_PRESET => self.preset = self.preset.next(),
            HOTKEY_CORNER => self.corner = self.corner.next(),
            _ => return Ok(true),
        }
        // Show the change at once, not at the next reading.
        self.read()?;
        self.update()?;
        Ok(true)
    }

    fn menu(&mut self) -> bool {
        let state = MenuState {
            overlay_on: self.on,
            starts_with_windows: autostart::is_on(),
            problem: self.problem.as_deref(),
        };
        let start = !state.starts_with_windows;
        match self.tray.menu(&state) {
            Some(Command::ShowHide) => self.on = !self.on,
            Some(Command::Settings) => {
                if let Err(e) = open_settings(&self.file.path) {
                    self.tray.notify("Can't open the settings", &e, true);
                }
            }
            Some(Command::OpenConfig) => {
                if let Err(e) = system::open_in_notepad(&self.file.path) {
                    self.tray.notify("Can't open the config", &e, true);
                }
            }
            Some(Command::StartWithWindows) => match autostart::set(start) {
                Err(e) => self.tray.notify("Can't change this", &e, true),
                Ok(()) if start && !system::in_performance_log_users() => self.tray.notify(
                    "One more step",
                    "Windows starts slimfps without administrator rights. For that your \
                     account must be in \"Performance Log Users\". The README shows how.",
                    true,
                ),
                Ok(()) => {}
            },
            Some(Command::Quit) => return false,
            None => {}
        }
        true
    }
}
