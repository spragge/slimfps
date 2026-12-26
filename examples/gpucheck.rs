//! Measures what loading NVIDIA's management library (NVML) costs in memory,
//! and checks src/gpu.rs against it. slimfps itself does not use NVML.
//!
//!   gpucheck [no-attach | compare]
//!
//! `compare` prints its numbers next to the ones from Windows, once a second.

use std::ffi::c_void;
use std::mem::{size_of, transmute};
use std::time::Instant;

use slimfps::gpu::Gpu;
use windows::core::{s, w};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;

fn report(step: &str) {
    let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
    // SAFETY: the buffer is as large as we say.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .unwrap();
    }
    let mb = |b: usize| b as f64 / 1048576.0;
    println!(
        "{step:<22} working set {:5.1} MB, private {:5.1} MB",
        mb(m.WorkingSetSize),
        mb(m.PrivateUsage)
    );
}

fn main() {
    let flags = if std::env::args().any(|a| a == "no-attach") {
        2
    } else {
        0
    };
    report("start");
    let mut windows_gpu = Gpu::find().expect("a graphics chip with its own memory");
    windows_gpu.read();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let reading = windows_gpu.read();
    println!("Windows: {} {reading:?}", windows_gpu.name);
    report("Windows counters");
    // SAFETY: signatures are from NVIDIA's nvml.h.
    unsafe {
        let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).unwrap();
        report("library loaded");
        let init: unsafe extern "C" fn(u32) -> i32 =
            transmute(GetProcAddress(lib, s!("nvmlInitWithFlags")).unwrap());
        let shutdown: unsafe extern "C" fn() -> i32 =
            transmute(GetProcAddress(lib, s!("nvmlShutdown")).unwrap());
        let by_index: unsafe extern "C" fn(u32, *mut *mut c_void) -> i32 =
            transmute(GetProcAddress(lib, s!("nvmlDeviceGetHandleByIndex_v2")).unwrap());
        let usage: unsafe extern "C" fn(*mut c_void, *mut [u32; 2]) -> i32 =
            transmute(GetProcAddress(lib, s!("nvmlDeviceGetUtilizationRates")).unwrap());
        let temperature: unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32 =
            transmute(GetProcAddress(lib, s!("nvmlDeviceGetTemperature")).unwrap());

        let start = Instant::now();
        println!("init: {} in {:?}", init(flags), start.elapsed());
        report("started");
        let mut device = std::ptr::null_mut();
        println!("device: {}", by_index(0, &mut device));
        let (mut used, mut degrees) = ([0u32; 2], 0);
        let start = Instant::now();
        for _ in 0..20 {
            let a = usage(device, &mut used);
            let b = temperature(device, 0, &mut degrees);
            if a != 0 || b != 0 {
                println!("errors {a} {b}");
            }
        }
        println!(
            "GPU {}%, {degrees} C, {:?} per reading",
            used[0],
            start.elapsed() / 20
        );
        report("after 20 readings");
        if std::env::args().any(|a| a == "compare") {
            windows_gpu.restart();
            windows_gpu.read();
            for _ in 0..14 {
                std::thread::sleep(std::time::Duration::from_millis(1000));
                let start = Instant::now();
                let r = windows_gpu.read();
                let took = start.elapsed();
                usage(device, &mut used);
                temperature(device, 0, &mut degrees);
                println!(
                    "NVML {:3}% {degrees} C | Windows {:5.1}% {:.1} C ({took:?})",
                    used[0],
                    r.use_percent.unwrap_or(-1.0),
                    r.celsius.unwrap_or(-1.0)
                );
            }
        }
        shutdown();
        report("shut down");
        let _ = FreeLibrary(lib);
        report("library unloaded");
    }
}
