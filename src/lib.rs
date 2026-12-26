//! slimfps: measures a game's frame rate from the outside.
//!
//! Nothing here opens, hooks, injects into, or reads the memory of a game.
//! Frame times come from Intel PresentMon, which reads the presentation events
//! Windows already records (ETW).

pub mod config;
pub mod content;
pub mod edit;
pub mod parser;
pub mod stats;
pub mod tracker;

#[cfg(windows)]
pub mod capture;
#[cfg(windows)]
pub mod etw;
#[cfg(windows)]
pub mod gpu;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod paint;
#[cfg(windows)]
pub mod sensors;
#[cfg(windows)]
pub mod settings;
#[cfg(windows)]
pub mod system;
#[cfg(windows)]
pub mod tray;
