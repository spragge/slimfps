//! FPS, average frame time and 1% low.
//!
//! * FPS: the newest frames that add up to one second, counted and divided by
//!   the time they really took.
//! * Frame time: the average length of those same frames, in milliseconds.
//! * 1% low: the slowest 1% of frames from the last 30 seconds, averaged and
//!   turned into FPS. NVIDIA's FrameView guide describes the same method.

use std::collections::VecDeque;

pub const FPS_WINDOW_MS: f64 = 1_000.0;
pub const LOW_WINDOW_MS: f64 = 30_000.0;
/// 1% of fewer frames than this is less than one whole frame.
pub const LOW_MIN_FRAMES: usize = 100;
/// A gap this long is a pause (minimized, loading, suspended), not a slow
/// frame. History restarts so the pause does not spoil the 1% low.
pub const PAUSE_MS: f64 = 2_000.0;
/// Bounds memory use: 30 seconds at 2,000 FPS.
const MAX_FRAMES: usize = 60_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub fps: f64,
    pub frame_ms: f64,
    /// None until there are enough frames to be meaningful.
    pub low_1_percent: Option<f64>,
}

#[derive(Debug, Default)]
pub struct FrameStats {
    frames: VecDeque<f32>,
    total_ms: f64,
}

impl FrameStats {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, ms: f64) {
        // PresentMon reports 0 for the first frame: it has nothing before it.
        if !ms.is_finite() || ms <= 0.0 {
            return;
        }
        if ms >= PAUSE_MS {
            self.clear();
            return;
        }
        self.frames.push_back(ms as f32);
        self.total_ms += ms;
        while self.total_ms > LOW_WINDOW_MS || self.frames.len() > MAX_FRAMES {
            match self.frames.pop_front() {
                Some(old) => self.total_ms -= f64::from(old),
                None => break,
            }
        }
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.total_ms = 0.0;
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Frames and milliseconds in the newest second.
    fn recent(&self) -> (usize, f64) {
        let mut sum = 0.0;
        let mut count = 0;
        for &ms in self.frames.iter().rev() {
            sum += f64::from(ms);
            count += 1;
            if sum >= FPS_WINDOW_MS {
                break;
            }
        }
        (count, sum)
    }

    pub fn fps(&self) -> Option<f64> {
        let (count, sum) = self.recent();
        (count > 0).then_some(count as f64 * 1_000.0 / sum)
    }

    pub fn snapshot(&self, scratch: &mut Vec<f32>) -> Option<Snapshot> {
        let (count, sum) = self.recent();
        if count == 0 {
            return None;
        }
        Some(Snapshot {
            fps: count as f64 * 1_000.0 / sum,
            frame_ms: sum / count as f64,
            low_1_percent: self.low_1_percent(scratch),
        })
    }

    /// The longest frame in each of `points` equal slices of the newest
    /// `span_ms`, oldest first, so a single slow frame is never averaged away.
    /// Slices from before the first frame are left out.
    pub fn graph(&self, span_ms: f64, points: usize) -> Vec<f32> {
        let slice = span_ms / points as f64;
        let mut peaks: Vec<f32> = Vec::with_capacity(points);
        let mut age = 0.0;
        for &ms in self.frames.iter().rev() {
            let first = (age / slice) as usize;
            if first >= points {
                break;
            }
            // A frame longer than a slice fills every slice it covers.
            age += f64::from(ms);
            let last = ((age / slice) as usize).clamp(first, points - 1);
            if peaks.len() <= last {
                peaks.resize(last + 1, 0.0);
            }
            for peak in &mut peaks[first..=last] {
                *peak = peak.max(ms);
            }
        }
        peaks.reverse();
        peaks
    }

    /// `scratch` is reused between calls to avoid allocating every time.
    fn low_1_percent(&self, scratch: &mut Vec<f32>) -> Option<f64> {
        let total = self.frames.len();
        if total < LOW_MIN_FRAMES {
            return None;
        }
        let slowest = total / 100;
        scratch.clear();
        scratch.extend(&self.frames);
        // Partial sort: the slowest frames end up in the first `slowest` slots.
        scratch.select_nth_unstable_by(slowest - 1, |a, b| b.total_cmp(a));
        let sum: f64 = scratch[..slowest].iter().map(|&ms| f64::from(ms)).sum();
        Some(slowest as f64 * 1_000.0 / sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(frames: impl IntoIterator<Item = f64>) -> FrameStats {
        let mut s = FrameStats::new();
        frames.into_iter().for_each(|ms| s.push(ms));
        s
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn steady_frames() {
        let snap = stats([10.0; 500]).snapshot(&mut Vec::new()).unwrap();
        assert!(close(snap.fps, 100.0) && close(snap.frame_ms, 10.0));
        assert!(close(snap.low_1_percent.unwrap(), 100.0));
    }

    #[test]
    fn fps_is_frames_over_time_not_the_mean_of_rates() {
        // 50 frames at 5 ms and 50 at 15 ms: 100 frames in one second.
        // Averaging the individual rates would wrongly give 133.
        let s = stats((0..100).map(|i| if i % 2 == 0 { 5.0 } else { 15.0 }));
        assert!(close(s.fps().unwrap(), 100.0));
    }

    #[test]
    fn fps_only_looks_at_the_newest_second() {
        let s = stats([50.0; 100].into_iter().chain([10.0; 100]));
        assert!(close(s.fps().unwrap(), 100.0));
    }

    #[test]
    fn low_averages_the_slowest_one_percent() {
        // 200 frames, so the slowest two count: (40 + 60) / 2 = 50 ms = 20 FPS.
        let mut frames = vec![10.0; 198];
        frames.insert(20, 40.0);
        frames.insert(90, 60.0);
        let snap = stats(frames).snapshot(&mut Vec::new()).unwrap();
        assert!(close(snap.low_1_percent.unwrap(), 20.0));
    }

    #[test]
    fn graph_keeps_single_slow_frames_and_their_place() {
        let mut frames = vec![10.0; 500];
        frames[250] = 40.0;
        let graph = stats(frames).graph(5_000.0, 100);
        assert_eq!(graph.len(), 100);
        assert_eq!(graph[99], 10.0);
        let slow: Vec<_> = (0..100).filter(|&i| graph[i] == 40.0).collect();
        assert!((1..=2).contains(&slow.len()) && (45..=55).contains(&slow[0]));
    }

    #[test]
    fn graph_is_short_at_first_and_has_no_holes_in_slow_games() {
        assert!(stats([]).graph(5_000.0, 100).is_empty());
        assert!(stats([10.0; 50]).graph(5_000.0, 100).len() <= 11);
        // 5 FPS: every frame covers four slices.
        let slow = stats([200.0; 50]).graph(5_000.0, 100);
        assert!(slow.len() == 100 && slow.iter().all(|&ms| ms == 200.0));
    }

    #[test]
    fn low_waits_for_enough_frames() {
        assert!(stats([10.0; 99])
            .snapshot(&mut Vec::new())
            .unwrap()
            .low_1_percent
            .is_none());
        assert!(stats([10.0; 100])
            .snapshot(&mut Vec::new())
            .unwrap()
            .low_1_percent
            .is_some());
    }

    #[test]
    fn low_forgets_frames_older_than_thirty_seconds() {
        let mut s = stats([500.0]);
        (0..3_100).for_each(|_| s.push(10.0));
        let snap = s.snapshot(&mut Vec::new()).unwrap();
        assert!(close(snap.low_1_percent.unwrap(), 100.0));
        assert!(s.len() <= 3_000);
    }

    #[test]
    fn a_pause_restarts_the_history() {
        let mut s = stats([10.0; 300]);
        s.push(5_000.0);
        assert!(s.is_empty() && s.snapshot(&mut Vec::new()).is_none());
    }

    #[test]
    fn ignores_values_that_are_not_frame_times() {
        assert!(stats([0.0, -1.0, f64::NAN, f64::INFINITY]).is_empty());
    }

    #[test]
    fn memory_is_bounded_at_extreme_frame_rates() {
        assert!(stats(std::iter::repeat_n(0.1, 200_000)).len() <= MAX_FRAMES);
    }
}
