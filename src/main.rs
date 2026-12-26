//! slimfps: draws a game's live FPS over it, measured from the outside.
#![windows_subsystem = "windows"]

mod app;

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slimfps::capture::{self, Capture};
use slimfps::settings;
use slimfps::stats::Snapshot;
use slimfps::system::{self, SingleInstance};
use slimfps::tracker::Tracker;
use windows::Win32::System::Console::{AllocConsole, SetConsoleCtrlHandler, CTRL_C_EVENT};

const USAGE: &str = "\
Shows the FPS of the game in front. The settings are in config.toml and in the menu of the icon next to the clock.

Options:
  --settings\topen the settings window
  --config FILE\tuse this file instead of config.toml next to the program
  --process NAME.exe\tfollow only this program
  --log FILE\talso save the numbers to a CSV file
  --seconds N\tstop after N seconds
  --terminal\tprint the numbers in a terminal window instead of drawing
  --record FILE\tsave PresentMon's raw output (for test data)";

static STOP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Options {
    config: Option<PathBuf>,
    process: Option<String>,
    log: Option<String>,
    record: Option<String>,
    seconds: Option<u64>,
    terminal: bool,
    settings: bool,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == capture::WATCHDOG_ARG) {
        if let [_, parent, session] = &args[..] {
            if let Ok(parent) = parent.parse() {
                capture::run_watchdog(parent, session);
            }
        }
        return ExitCode::SUCCESS;
    }
    system::use_real_pixels();
    let result = parse_options(&args).and_then(|options| run(&options, &args));
    DONE.store(true, Ordering::SeqCst);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            system::show_error(&message);
            ExitCode::FAILURE
        }
    }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .cloned()
                .ok_or(format!("{arg} needs a value\n\n{USAGE}"))
        };
        match arg.as_str() {
            "--config" => options.config = Some(value()?.into()),
            "--terminal" => options.terminal = true,
            "--settings" => options.settings = true,
            "--process" => options.process = Some(value()?),
            "--log" => options.log = Some(value()?),
            "--record" => options.record = Some(value()?),
            "--seconds" => {
                options.seconds = Some(
                    value()?
                        .parse()
                        .map_err(|_| "--seconds needs a whole number")?,
                );
            }
            "--help" | "-h" => return Err(USAGE.into()),
            other => return Err(format!("Unknown option {other}\n\n{USAGE}")),
        }
    }
    Ok(options)
}

fn run(options: &Options, args: &[String]) -> Result<(), String> {
    if options.settings {
        return settings::run(app::config_path(options)?);
    }
    if !system::can_trace() {
        let question = "Start slimfps as administrator this time?";
        if system::ask(&format!("{}\n\n{question}", system::PERMISSION_HELP)) {
            system::restart_as_administrator(args)?;
        }
        return Ok(());
    }
    let _instance = SingleInstance::acquire()
        .ok_or("slimfps is already running. Look for its icon next to the clock.")?;
    if options.terminal {
        run_terminal(options)
    } else {
        app::run(options)
    }
}

/// The running capture plus everything needed to read numbers from it.
struct Meter {
    capture: Capture,
    tracker: Arc<Mutex<Tracker>>,
    log: Option<File>,
    scratch: Vec<f32>,
    end: Option<Instant>,
}

struct Reading {
    pid: Option<u32>,
    name: String,
    time: String,
    frames: Option<Snapshot>,
}

fn create(path: &str) -> Result<File, String> {
    File::create(path).map_err(|e| format!("Can't write {path}: {e}"))
}

impl Meter {
    fn start(options: &Options) -> Result<Self, String> {
        let mut log = options.log.as_deref().map(create).transpose()?;
        if let Some(log) = &mut log {
            let _ = writeln!(log, "time,program,fps,frame_ms,low_1_percent");
        }
        let record = options.record.as_deref().map(create).transpose()?;
        let tracker = Arc::new(Mutex::new(Tracker::new(options.process.as_deref())));
        Ok(Self {
            capture: Capture::start(tracker.clone(), record)?,
            tracker,
            log,
            scratch: Vec::new(),
            end: options
                .seconds
                .map(|s| Instant::now() + Duration::from_secs(s)),
        })
    }

    fn finished(&self) -> bool {
        STOP.load(Ordering::SeqCst) || self.end.is_some_and(|end| Instant::now() >= end)
    }

    fn set_ignored(&self, names: &[String]) {
        self.tracker.lock().unwrap().set_ignored(names);
    }

    fn read(&mut self) -> Result<Reading, String> {
        if let Some(problem) = self.capture.failure() {
            return Err(problem);
        }
        self.capture.flush();

        let now = Instant::now();
        let mut tracker = self.tracker.lock().unwrap();
        tracker.update_target(system::foreground().map(|f| f.pid), now);
        let reading = Reading {
            pid: tracker.target_pid(),
            name: tracker.target_name().unwrap_or("-").to_owned(),
            time: system::clock(),
            frames: tracker.snapshot(now, &mut self.scratch),
        };
        drop(tracker);

        if let (Some(log), Some(s)) = (&mut self.log, &reading.frames) {
            let low = s.low_1_percent.map_or(String::new(), |l| format!("{l:.2}"));
            let _ = writeln!(
                log,
                "{},{},{:.2},{:.3},{low}",
                reading.time, reading.name, s.fps, s.frame_ms
            );
        }
        Ok(reading)
    }

    fn graph(&self, span_ms: f64, points: usize) -> Vec<f32> {
        self.tracker
            .lock()
            .unwrap()
            .graph(Instant::now(), span_ms, points)
    }
}

/// Ctrl+C, or the terminal window closing. Windows ends us as soon as this
/// returns for a close, so wait until cleanup is done.
unsafe extern "system" fn on_console_event(event: u32) -> windows::core::BOOL {
    STOP.store(true, Ordering::SeqCst);
    if event != CTRL_C_EVENT {
        for _ in 0..45 {
            if DONE.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    true.into()
}

fn run_terminal(options: &Options) -> Result<(), String> {
    // SAFETY: the handler only touches atomics.
    unsafe {
        AllocConsole()
            .and_then(|()| SetConsoleCtrlHandler(Some(on_console_event), true))
            .map_err(|e| format!("Can't open a terminal window: {e}"))?;
    }
    let mut meter = Meter::start(options)?;
    println!("Measuring. Start or switch to a game. Press Ctrl+C to stop.\n");
    println!(
        "{:<11} {:>6} {:>9} {:>8}   program",
        "time", "FPS", "frame ms", "1% low"
    );
    let mut waiting = false;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        if meter.finished() {
            return Ok(());
        }
        let Reading {
            name, time, frames, ..
        } = meter.read()?;
        let Some(s) = frames else {
            if !waiting {
                println!("{time:<11} waiting for a game to draw frames...");
            }
            waiting = true;
            continue;
        };
        waiting = false;
        let low = s.low_1_percent.map_or("-".into(), |l| format!("{l:.0}"));
        println!(
            "{time:<11} {:>6.0} {:>9.2} {low:>8}   {name}",
            s.fps, s.frame_ms
        );
    }
}
