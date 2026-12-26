//! Finding and stopping our own Windows trace sessions.
//!
//! A trace session outlives the process that made it. If PresentMon is killed,
//! its session keeps running until someone stops it, so we do that ourselves.

use std::mem::size_of;

use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_SUCCESS, ERROR_WMI_INSTANCE_NOT_FOUND};
use windows::Win32::System::Diagnostics::Etw::{
    ControlTraceW, QueryAllTracesW, CONTROLTRACE_HANDLE, EVENT_TRACE_CONTROL,
    EVENT_TRACE_CONTROL_FLUSH, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
};

/// Every session we create starts with this, followed by our process ID.
pub const SESSION_PREFIX: &str = "slimfps-";

const NAME_CHARS: usize = 1024;
const MAX_SESSIONS: usize = 128;

/// The API wants room for two names directly behind the structure.
#[repr(C)]
struct Properties {
    head: EVENT_TRACE_PROPERTIES,
    session_name: [u16; NAME_CHARS],
    file_name: [u16; NAME_CHARS],
}

impl Properties {
    fn new() -> Box<Self> {
        // SAFETY: plain C data for which all zeroes is a valid value.
        let mut p: Box<Self> = unsafe { Box::new(std::mem::zeroed()) };
        p.head.Wnode.BufferSize = size_of::<Self>() as u32;
        p.head.LoggerNameOffset = std::mem::offset_of!(Self, session_name) as u32;
        p.head.LogFileNameOffset = std::mem::offset_of!(Self, file_name) as u32;
        p
    }

    fn name(&self) -> String {
        let end = self
            .session_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(NAME_CHARS);
        String::from_utf16_lossy(&self.session_name[..end])
    }
}

/// Ok(true) if it was running and is now stopped, Ok(false) if it wasn't there.
pub fn stop_session(name: &str) -> Result<bool, u32> {
    control(name, EVENT_TRACE_CONTROL_STOP)
}

/// Delivers waiting events now. Windows otherwise hands them over only about
/// once a second, which is too coarse for a display that updates more often.
pub fn flush_session(name: &str) -> Result<bool, u32> {
    control(name, EVENT_TRACE_CONTROL_FLUSH)
}

fn control(name: &str, action: EVENT_TRACE_CONTROL) -> Result<bool, u32> {
    let mut p = Properties::new();
    // SAFETY: `p` is sized and laid out as the API requires.
    let status = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            &HSTRING::from(name),
            &mut p.head,
            action,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_WMI_INSTANCE_NOT_FOUND => Ok(false),
        other => Err(other.0),
    }
}

/// Names of our sessions that are running right now.
pub fn our_sessions() -> Vec<String> {
    let mut all: Vec<Box<Properties>> = (0..MAX_SESSIONS).map(|_| Properties::new()).collect();
    let mut pointers: Vec<*mut EVENT_TRACE_PROPERTIES> = all
        .iter_mut()
        .map(|p| (&mut **p as *mut Properties).cast())
        .collect();
    let mut count = 0;
    // SAFETY: every pointer refers to a live, correctly sized block in `all`.
    let _ = unsafe { QueryAllTracesW(&mut pointers, &mut count) };
    all.iter()
        .take(count as usize)
        .map(|p| p.name())
        .filter(|n| n.starts_with(SESSION_PREFIX))
        .collect()
}

/// Stops sessions left by an earlier run. Only call this while holding the
/// single-instance lock: then any session with our prefix is a leftover.
pub fn stop_leftovers() -> Vec<String> {
    our_sessions()
        .into_iter()
        .filter(|n| matches!(stop_session(n), Ok(true)))
        .collect()
}
