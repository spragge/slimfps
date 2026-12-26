//! Shows the overlay with made-up frame times over one program, without
//! PresentMon and so without special permissions. For testing the window and
//! the drawing. The other stats are real.
//!
//!   overlaydemo <process id> <seconds> [fps | row | panel | plain] [config.toml]
//!
//! `plain` shows an ordinary solid window of about the same size instead, to
//! tell what the overlay costs apart from what any window on top costs.

use std::time::{Duration, Instant};

use slimfps::config::{Config, Preset};
use slimfps::content::{Content, Readings};
use slimfps::gpu::Gpu;
use slimfps::overlay::{Overlay, Place};
use slimfps::stats::FrameStats;
use slimfps::{sensors, system};
use windows::core::w;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, PeekMessageW, MSG, PM_REMOVE, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize| args.get(i).and_then(|a| a.parse::<u32>().ok());
    let (Some(pid), Some(seconds)) = (number(0), number(1)) else {
        return Err("usage: overlaydemo <process id> <seconds> [preset] [config.toml]".into());
    };
    let kind = args.get(2).map_or("fps", String::as_str);
    let preset = match kind {
        "row" => Preset::Row,
        "panel" => Preset::Panel,
        _ => Preset::Fps,
    };
    let config = match args.get(3) {
        Some(path) => Config::parse(&std::fs::read_to_string(path)?)?,
        None => Config::default(),
    };
    system::use_real_pixels();
    let mut overlay = Overlay::new(&config.look)?;
    if kind == "plain" {
        // SAFETY: a standard window class; the window ends with the process.
        unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("STATIC"),
                w!("140 FPS"),
                WS_POPUP | WS_VISIBLE,
                1800,
                12,
                83,
                38,
                None,
                None,
                None,
                None,
            )?;
        }
    }

    let mut gpu = Gpu::find();
    let mut cpu = sensors::Cpu::default();
    let mut frames = FrameStats::new();
    let mut scratch = Vec::new();
    let mut content = None;
    let start = Instant::now();
    for tick in 0.. {
        if start.elapsed() > Duration::from_secs(seconds.into()) {
            break;
        }
        let mut message = MSG::default();
        // SAFETY: the usual message loop.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        if tick % 5 == 0 {
            for i in 0..72 {
                let wave = f64::from((tick * 14 + i) % 97) / 97.0;
                let slow = (tick * 14 + i) % 211 == 0;
                frames.push(if slow { 16.0 } else { 6.6 + wave * 0.8 });
            }
            let reading = gpu.as_mut().map(Gpu::read).unwrap_or_default();
            let readings = Readings {
                frames: frames.snapshot(&mut scratch),
                has_gpu: gpu.is_some(),
                gpu_use: reading.use_percent,
                gpu_celsius: reading.celsius,
                cpu_use: cpu.read(),
                ram_gb: sensors::ram_used_gb(),
            };
            let graph = frames.graph(5_000.0, 100);
            content = Some(Content::new(
                preset,
                config.content(preset),
                &readings,
                graph,
            ));
        }
        let place = system::foreground()
            .filter(|front| front.pid == pid && kind != "plain")
            .and_then(|front| system::client_area(front.hwnd))
            .map(|(area, dpi)| Place {
                area,
                dpi,
                corner: config.position.corner,
                offset: config.position.offset,
            });
        match (&place, &content) {
            (Some(place), Some(content)) => overlay.show(place, content)?,
            _ => overlay.hide(),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
