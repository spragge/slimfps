//! A stand-in for a game: draws a changing color at a chosen frame rate and
//! writes down the true time between its own Present() calls, so slimfps can
//! be checked against a known answer.
//!
//! testgame <fps> <seconds> <spike_ms> <truth.csv> [borderless [work [graphics chip [x y]]]]
//! Every 100th frame takes spike_ms instead (0 = no spikes).
//! `work` copies the whole picture that many times per frame, to keep the GPU busy.
//! `graphics chip` is part of its name, such as "nvidia". The default is Windows' choice.
//! `x y` is the top left corner of the monitor to fill. The default is the main one.
//! Prints how many clicks it got and how often it lost the keyboard focus.

use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, Interface};
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

static CLICKS: AtomicU32 = AtomicU32::new(0);
static FOCUS_LOST: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn window_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_LBUTTONDOWN => _ = CLICKS.fetch_add(1, Ordering::Relaxed),
        WM_KILLFOCUS => _ = FOCUS_LOST.fetch_add(1, Ordering::Relaxed),
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [fps, seconds, spike, path, rest @ ..] = &args[..] else {
        return Err(
            "usage: testgame <fps> <seconds> <spike_ms> <truth.csv> [borderless [work]]".into(),
        );
    };
    let normal = Duration::from_secs_f64(1.0 / fps.parse::<f64>()?);
    let run_for = Duration::from_secs_f64(seconds.parse()?);
    let spike = Duration::from_secs_f64(spike.parse::<f64>()? / 1000.0);

    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("slimfps_testgame"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let borderless = !rest.is_empty();
        let work: u32 = rest.get(1).map_or(Ok(0), |w| w.parse())?;
        let (style, x, y, width, height) = if borderless {
            let (w, h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            let at = |i: usize| rest.get(i).map_or(Ok(0), |v| v.parse::<i32>());
            (WS_POPUP, at(3)?, at(4)?, w, h)
        } else {
            (WS_OVERLAPPEDWINDOW, 100, 100, 640, 360)
        };
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("slimfps test pattern"),
            style | WS_VISIBLE,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        let description = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 3,
            OutputWindow: window,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            // What games do with V-Sync off.
            Flags: DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32,
        };
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter: Option<IDXGIAdapter> = None;
        if let Some(wanted) = rest.get(2) {
            let mut index = 0;
            while let Ok(candidate) = factory.EnumAdapters(index) {
                let name = String::from_utf16_lossy(&candidate.GetDesc()?.Description);
                if name.to_lowercase().contains(&wanted.to_lowercase()) {
                    adapter = Some(candidate);
                    break;
                }
                index += 1;
            }
            if adapter.is_none() {
                return Err(format!("no graphics chip called {wanted}").into());
            }
        }
        let driver = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };
        let (mut chain, mut device, mut context) = (None, None, None);
        D3D11CreateDeviceAndSwapChain(
            adapter.as_ref(),
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&description),
            Some(&mut chain),
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (chain, device, context) = (chain.unwrap(), device.unwrap(), context.unwrap());
        let used = device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()?;
        let used = String::from_utf16_lossy(&used.Description);
        println!("drawing on {}", used.trim_end_matches('\0'));

        let mut copies = Vec::new();
        if work > 0 {
            let mut like = D3D11_TEXTURE2D_DESC::default();
            chain.GetBuffer::<ID3D11Texture2D>(0)?.GetDesc(&mut like);
            for _ in 0..2 {
                let mut texture = None;
                device.CreateTexture2D(&like, None, Some(&mut texture))?;
                copies.push(texture.unwrap());
            }
        }

        let mut intervals = Vec::new();
        let start = Instant::now();
        let mut last: Option<Instant> = None;
        let mut due = Instant::now();
        let mut count = 0u32;
        'run: while start.elapsed() < run_for {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    break 'run;
                }
                DispatchMessageW(&message);
            }
            let buffer: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut view = None;
            device.CreateRenderTargetView(&buffer, None, Some(&mut view))?;
            // Slow and by the clock, so high frame rates do not flicker.
            let shade = (start.elapsed().as_secs_f32() * 0.5).sin().abs() * 0.5;
            context.ClearRenderTargetView(view.as_ref().unwrap(), &[shade, 0.2, 0.4, 1.0]);
            if let [a, b] = &copies[..] {
                context.CopyResource(a, &buffer);
                for _ in 0..work / 2 {
                    context.CopyResource(b, a);
                    context.CopyResource(a, b);
                }
                context.CopyResource(&buffer, a);
            }

            count += 1;
            let step = if !spike.is_zero() && count.is_multiple_of(100) {
                spike
            } else {
                normal
            };
            due = (due + step).max(Instant::now());
            while let Some(left) = due.checked_duration_since(Instant::now()) {
                if left > Duration::from_millis(3) {
                    std::thread::sleep(left - Duration::from_millis(2));
                } else {
                    std::hint::spin_loop();
                }
            }
            let now = Instant::now();
            chain.Present(0, DXGI_PRESENT_ALLOW_TEARING).ok()?;
            if let Some(last) = last {
                intervals.push((now - last).as_secs_f64() * 1000.0);
            }
            last = Some(now);
        }

        let mut out = std::fs::File::create(path)?;
        writeln!(out, "ms_between_presents")?;
        for ms in &intervals {
            writeln!(out, "{ms:.4}")?;
        }
        println!(
            "clicks {}, focus lost {}",
            CLICKS.load(Ordering::Relaxed),
            FOCUS_LOST.load(Ordering::Relaxed)
        );
    }
    Ok(())
}
