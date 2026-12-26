//! CPU and memory use of the whole PC.
//!
//! * CPU use: the share of time all cores together were not idle since the last
//!   reading. (Task Manager weighs this by clock speed, so it can differ.)
//! * RAM: physical memory in use, in GB (1 GB = 1024 MB, like Task Manager).

use std::mem::size_of;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Debug, Clone, Copy)]
struct Times {
    idle: u64,
    /// Everything, idle included.
    total: u64,
}

fn ticks(t: FILETIME) -> u64 {
    u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)
}

fn times() -> Option<Times> {
    let (mut idle, mut kernel, mut user) = Default::default();
    // SAFETY: three valid output pointers.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    Some(Times {
        idle: ticks(idle),
        // Windows counts idle time as kernel time.
        total: ticks(kernel) + ticks(user),
    })
}

fn percent_busy(old: Times, new: Times) -> Option<f64> {
    let total = new.total.checked_sub(old.total).filter(|&t| t > 0)?;
    let idle = new.idle.saturating_sub(old.idle).min(total);
    Some((total - idle) as f64 * 100.0 / total as f64)
}

#[derive(Default)]
pub struct Cpu {
    last: Option<Times>,
}

impl Cpu {
    /// None on the first call: a share needs two points in time.
    pub fn read(&mut self) -> Option<f64> {
        let now = times()?;
        let last = self.last.replace(now)?;
        percent_busy(last, now)
    }

    /// Forget the last reading, so the next one does not average over a break.
    pub fn restart(&mut self) {
        self.last = None;
    }
}

pub fn ram_used_gb() -> Option<f64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure carries its own size.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some((status.ullTotalPhys - status.ullAvailPhys) as f64 / f64::from(1 << 30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_is_everything_but_idle() {
        let old = Times {
            idle: 1_000,
            total: 2_000,
        };
        let new = Times {
            idle: 1_750,
            total: 3_000,
        };
        assert_eq!(percent_busy(old, new), Some(25.0));
        assert_eq!(percent_busy(old, old), None);
    }

    #[test]
    fn this_pc_gives_believable_numbers() {
        let mut cpu = Cpu::default();
        assert!(cpu.read().is_none());
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!((0.0..=100.0).contains(&cpu.read().unwrap()));
        assert!(ram_used_gb().unwrap() > 0.1);
    }
}
