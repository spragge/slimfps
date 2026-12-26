//! Decides which program is "the game" and keeps its frame history.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::parser::Frame;
use crate::stats::{FrameStats, Snapshot};

/// With no new frame for this long, the numbers are out of date.
const STALE: Duration = Duration::from_millis(1_500);
/// Programs that stopped drawing are forgotten after this long.
const FORGET: Duration = Duration::from_secs(10);

/// Everyday programs that draw through DirectX but are not games.
const NOT_GAMES: &[&str] = &[
    "applicationframehost.exe",
    "brave.exe",
    "chrome.exe",
    "claude.exe",
    "code.exe",
    "conhost.exe",
    "devenv.exe",
    "discord.exe",
    "dwm.exe",
    "epicgameslauncher.exe",
    "explorer.exe",
    "firefox.exe",
    "msedge.exe",
    "msedgewebview2.exe",
    "nvidia app.exe",
    "nvidia overlay.exe",
    "obs64.exe",
    "openconsole.exe",
    "opera.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "slack.exe",
    "snippingtool.exe",
    "spotify.exe",
    "startmenuexperiencehost.exe",
    "steam.exe",
    "steamwebhelper.exe",
    "systemsettings.exe",
    "taskmgr.exe",
    "textinputhost.exe",
    "vlc.exe",
    "windowsterminal.exe",
    "<unknown>",
];

#[derive(Debug)]
struct Program {
    name: String,
    last_frame: Instant,
}

#[derive(Debug)]
struct Chain {
    stats: FrameStats,
    last_frame: Instant,
}

#[derive(Debug, Default)]
pub struct Tracker {
    /// Follow only this program name (lowercase) instead of the foreground.
    only: Option<String>,
    /// More programs that are not games, from the config (lowercase).
    ignored: Vec<String>,
    programs: HashMap<u32, Program>,
    target: Option<u32>,
    /// The target's swap chains. A game can have more than one.
    chains: HashMap<u64, Chain>,
}

impl Tracker {
    pub fn new(only: Option<&str>) -> Self {
        Self {
            only: only.map(str::to_lowercase),
            ..Self::default()
        }
    }

    pub fn set_ignored(&mut self, names: &[String]) {
        self.ignored = names.iter().map(|n| n.to_lowercase()).collect();
        self.target = None;
        self.chains.clear();
    }

    fn is_game(&self, name: &str) -> bool {
        !NOT_GAMES.iter().any(|n| name.eq_ignore_ascii_case(n))
            && !self.ignored.contains(&name.to_lowercase())
    }

    pub fn on_frame(&mut self, frame: &Frame, now: Instant) {
        match self.programs.get_mut(&frame.pid) {
            // Windows can reuse a process ID for a different program.
            Some(p) if p.name == frame.app => p.last_frame = now,
            _ => {
                self.programs.insert(
                    frame.pid,
                    Program {
                        name: frame.app.to_owned(),
                        last_frame: now,
                    },
                );
                if self.target == Some(frame.pid) {
                    self.chains.clear();
                }
            }
        }
        if self.target == Some(frame.pid) {
            let chain = self
                .chains
                .entry(frame.swap_chain)
                .or_insert_with(|| Chain {
                    stats: FrameStats::new(),
                    last_frame: now,
                });
            chain.stats.push(frame.ms_between_presents);
            chain.last_frame = now;
        }
    }

    /// Call regularly with the process that owns the foreground window.
    /// The current game is kept while other, non-game windows are in front.
    pub fn update_target(&mut self, foreground: Option<u32>, now: Instant) {
        self.programs
            .retain(|_, p| now.duration_since(p.last_frame) < FORGET);
        self.chains
            .retain(|_, c| now.duration_since(c.last_frame) < FORGET);

        let next = match &self.only {
            Some(only) => self
                .programs
                .iter()
                .filter(|(_, p)| p.name.to_lowercase() == *only)
                .max_by_key(|(_, p)| p.last_frame)
                .map(|(&pid, _)| pid),
            None => foreground.filter(|pid| {
                self.programs
                    .get(pid)
                    .is_some_and(|p| self.is_game(&p.name))
            }),
        };

        let gone = self.target.is_some_and(|t| !self.programs.contains_key(&t));
        if gone || (next.is_some() && next != self.target) {
            self.target = next;
            self.chains.clear();
        }
    }

    pub fn target_pid(&self) -> Option<u32> {
        self.target
    }

    pub fn target_name(&self) -> Option<&str> {
        self.target
            .and_then(|t| self.programs.get(&t))
            .map(|p| p.name.as_str())
    }

    /// The busiest live swap chain is the game; others are menus or video.
    fn live(&self, now: Instant) -> Option<&FrameStats> {
        self.chains
            .values()
            .filter(|c| now.duration_since(c.last_frame) < STALE)
            .max_by(|a, b| {
                a.stats
                    .fps()
                    .unwrap_or(0.0)
                    .total_cmp(&b.stats.fps().unwrap_or(0.0))
            })
            .map(|c| &c.stats)
    }

    pub fn snapshot(&self, now: Instant, scratch: &mut Vec<f32>) -> Option<Snapshot> {
        self.live(now)?.snapshot(scratch)
    }

    /// See `FrameStats::graph`.
    pub fn graph(&self, now: Instant, span_ms: f64, points: usize) -> Vec<f32> {
        self.live(now)
            .map_or_else(Vec::new, |stats| stats.graph(span_ms, points))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(app: &str, pid: u32, swap_chain: u64, ms: f64) -> Frame<'_> {
        Frame {
            app,
            pid,
            swap_chain,
            ms_between_presents: ms,
        }
    }

    fn feed(t: &mut Tracker, f: Frame, times: usize, now: Instant) {
        (0..times).for_each(|_| t.on_frame(&f, now));
    }

    #[test]
    fn follows_the_foreground_game_and_keeps_it_when_a_browser_is_in_front() {
        let now = Instant::now();
        let mut t = Tracker::new(None);
        feed(&mut t, frame("game.exe", 1, 1, 10.0), 1, now);
        feed(&mut t, frame("chrome.exe", 2, 1, 16.0), 1, now);
        t.update_target(Some(2), now);
        assert_eq!(t.target_name(), None);
        t.update_target(Some(1), now);
        assert_eq!(t.target_name(), Some("game.exe"));
        t.update_target(Some(2), now);
        assert_eq!(t.target_name(), Some("game.exe"));
    }

    #[test]
    fn programs_ignored_in_the_config_are_not_games() {
        let now = Instant::now();
        let mut t = Tracker::new(None);
        feed(&mut t, frame("Paint.exe", 1, 1, 10.0), 1, now);
        t.update_target(Some(1), now);
        assert_eq!(t.target_name(), Some("Paint.exe"));
        t.set_ignored(&["paint.EXE".into()]);
        t.update_target(Some(1), now);
        assert_eq!(t.target_name(), None);
    }

    #[test]
    fn switching_games_starts_a_new_history() {
        let now = Instant::now();
        let mut t = Tracker::new(None);
        feed(&mut t, frame("a.exe", 1, 1, 10.0), 1, now);
        feed(&mut t, frame("b.exe", 2, 1, 20.0), 1, now);
        t.update_target(Some(1), now);
        feed(&mut t, frame("a.exe", 1, 1, 10.0), 200, now);
        t.update_target(Some(2), now);
        assert!(t.snapshot(now, &mut Vec::new()).is_none());
        feed(&mut t, frame("b.exe", 2, 1, 20.0), 200, now);
        assert_eq!(t.snapshot(now, &mut Vec::new()).unwrap().fps.round(), 50.0);
    }

    #[test]
    fn the_busiest_swap_chain_counts_and_chains_are_never_added_together() {
        let now = Instant::now();
        let mut t = Tracker::new(Some("GAME.exe"));
        feed(&mut t, frame("game.exe", 1, 1, 10.0), 1, now);
        t.update_target(None, now);
        feed(&mut t, frame("game.exe", 1, 1, 10.0), 200, now);
        feed(&mut t, frame("game.exe", 1, 2, 33.3), 200, now);
        assert_eq!(t.snapshot(now, &mut Vec::new()).unwrap().fps.round(), 100.0);
    }

    #[test]
    fn numbers_disappear_when_frames_stop_and_the_game_is_dropped_later() {
        let now = Instant::now();
        let mut t = Tracker::new(None);
        feed(&mut t, frame("game.exe", 1, 1, 10.0), 1, now);
        t.update_target(Some(1), now);
        feed(&mut t, frame("game.exe", 1, 1, 10.0), 50, now);
        assert!(t.snapshot(now + STALE, &mut Vec::new()).is_none());
        t.update_target(None, now + FORGET);
        assert_eq!(t.target_name(), None);
    }
}
