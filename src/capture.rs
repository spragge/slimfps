//! Runs PresentMon as a child process and guarantees it is cleaned up.
//!
//! * Normal exit: we stop the trace session, and PresentMon then ends by itself.
//! * Our process crashes or is killed: a job object makes Windows end
//!   PresentMon, and a tiny watchdog process stops the trace session.
//! * Even the watchdog is killed: the next start stops any leftover session.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::mem::size_of;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, DETACHED_PROCESS, INFINITE, PROCESS_SYNCHRONIZE,
};

use crate::parser::{Line, ParseError, Parser};
use crate::tracker::Tracker;
use crate::{etw, system};

pub const PRESENTMON_FILE: &str = "PresentMon-2.6.1-x64.exe";
/// Published by GitHub for the file in Intel's v2.6.1 release.
const PRESENTMON_SHA256: &str = "809c339627136cb618b1c702a330045614d90bed42a9a4c74f0d817d8142845a";
const FILE_SHARE_READ: u32 = 1;

/// First argument that turns this program into its own watchdog.
pub const WATCHDOG_ARG: &str = "--watchdog";

pub struct Capture {
    child: Child,
    session: String,
    reader: Option<JoinHandle<()>>,
    errors: Option<JoinHandle<String>>,
    problem: Arc<Mutex<Option<String>>>,
    _job: Job,
    /// Kept open so the verified file cannot be replaced while we run.
    _locked: File,
}

/// Looks next to our own program first, then in the source tree.
pub fn find_presentmon() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).take(5).find_map(|dir| {
        [
            dir.join(PRESENTMON_FILE),
            dir.join("third_party/presentmon").join(PRESENTMON_FILE),
        ]
        .into_iter()
        .find(|p| p.is_file())
    })
}

/// Opens the file so nobody can change it, then checks its fingerprint.
fn verify(path: &Path) -> Result<File, String> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    if system::sha256_hex(&bytes).as_deref() != Some(PRESENTMON_SHA256) {
        return Err(format!(
            "{} is not the original PresentMon 2.6.1 file, so it was not started. \
             Restore it from the download.",
            path.display()
        ));
    }
    Ok(file)
}

impl Capture {
    /// Call while holding the single-instance lock.
    /// `record` optionally receives PresentMon's raw output.
    pub fn start(tracker: Arc<Mutex<Tracker>>, record: Option<File>) -> Result<Self, String> {
        let path = find_presentmon().ok_or_else(|| {
            format!("{PRESENTMON_FILE} is missing. It must be in the same folder as slimfps.exe.")
        })?;
        let locked = verify(&path)?;

        etw::stop_leftovers();
        let session = format!("{}{}", etw::SESSION_PREFIX, std::process::id());
        let job = Job::new()?;
        start_watchdog(&session)?;

        let mut child = Command::new(&path)
            .args([
                "--output_stdout",
                "--no_console_stats",
                "--stop_existing_session",
            ])
            // We only need the time between frames. Leaving the rest off
            // makes PresentMon do less work.
            .args(["--no_track_display", "--no_track_gpu", "--no_track_input"])
            .args(["--session_name", &session])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(DETACHED_PROCESS.0)
            .spawn()
            .map_err(|e| format!("Can't start PresentMon: {e}"))?;
        if let Err(e) = job.add(&child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }

        let problem = Arc::new(Mutex::new(None));
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let reader = {
            let problem = problem.clone();
            std::thread::spawn(move || read_frames(stdout, &tracker, record, &problem))
        };
        let errors = std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = BufReader::new(stderr)
                .take(16 * 1024)
                .read_to_end(&mut text);
            String::from_utf8_lossy(&text).into_owned()
        });

        Ok(Self {
            child,
            session,
            reader: Some(reader),
            errors: Some(errors),
            problem,
            _job: job,
            _locked: locked,
        })
    }

    /// None while everything works, otherwise what went wrong.
    pub fn failure(&mut self) -> Option<String> {
        if let Some(problem) = self.problem.lock().unwrap().take() {
            return Some(problem);
        }
        let status = self.child.try_wait().ok()??;
        let text = self
            .errors
            .take()
            .and_then(|t| t.join().ok())
            .unwrap_or_default();
        Some(format!("PresentMon stopped ({status}).\n{}", text.trim()))
    }

    /// Call once per display refresh so the next one has fresh frames.
    pub fn flush(&self) {
        let _ = etw::flush_session(&self.session);
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = etw::stop_session(&self.session);
        // PresentMon ends by itself once its session is stopped.
        let deadline = Instant::now() + Duration::from_secs(3);
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() > deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = etw::stop_session(&self.session);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_frames(
    stdout: impl Read,
    tracker: &Mutex<Tracker>,
    mut record: Option<File>,
    problem: &Mutex<Option<String>>,
) {
    let mut input = BufReader::new(stdout);
    let mut parser = Parser::new();
    let mut raw = Vec::with_capacity(512);
    loop {
        raw.clear();
        match input.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        if let Some(file) = &mut record {
            let _ = file.write_all(&raw);
        }
        match parser.parse(&String::from_utf8_lossy(&raw)) {
            Ok(Line::Frame(frame)) => tracker.lock().unwrap().on_frame(&frame, Instant::now()),
            Ok(Line::Header | Line::Blank) | Err(ParseError::BadRow(_)) => {}
            Err(e @ ParseError::MissingColumn(_)) => {
                *problem.lock().unwrap() = Some(e.to_string());
                return;
            }
        }
    }
}

/// Windows ends every process in the job when our last handle to it closes,
/// which happens however our process ends.
struct Job(HANDLE);

impl Job {
    fn new() -> Result<Self, String> {
        // SAFETY: the structure and size match the information class.
        unsafe {
            let job = Self(CreateJobObjectW(None, None).map_err(|e| e.to_string())?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| format!("Can't set up cleanup for PresentMon: {e}"))?;
            Ok(job)
        }
    }

    fn add(&self, child: &Child) -> Result<(), String> {
        // SAFETY: both handles are open.
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) }
            .map_err(|e| format!("Can't set up cleanup for PresentMon: {e}"))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: we own this handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn start_watchdog(session: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe)
        .args([WATCHDOG_ARG, &std::process::id().to_string(), session])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Detached: Ctrl+C or closing the terminal must not end the watchdog.
        .creation_flags(DETACHED_PROCESS.0)
        .spawn()
        .map(drop)
        .map_err(|e| format!("Can't start the cleanup helper: {e}"))
}

/// Body of the watchdog process: wait for the main process, then clean up.
pub fn run_watchdog(parent: u32, session: &str) {
    if !session.starts_with(etw::SESSION_PREFIX) {
        return;
    }
    // SAFETY: we only wait on the handle. If it can't be opened, the parent
    // is already gone.
    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent) {
            WaitForSingleObject(handle, INFINITE);
            let _ = CloseHandle(handle);
        }
    }
    // The parent may have died while PresentMon was still starting its
    // session, so look more than once.
    for _ in 0..10 {
        let _ = etw::stop_session(session);
        std::thread::sleep(Duration::from_millis(200));
    }
}
