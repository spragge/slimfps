//! Turns readings into what the overlay shows, without knowing how to draw it.

use crate::config::{Preset, PresetContent, Stat};
use crate::stats::Snapshot;

/// The latest numbers. None = not available right now.
#[derive(Debug, Default, Clone, Copy)]
pub struct Readings {
    pub frames: Option<Snapshot>,
    /// False if this PC has no graphics chip we can read.
    pub has_gpu: bool,
    pub gpu_use: Option<f64>,
    pub gpu_celsius: Option<f64>,
    pub cpu_use: Option<f64>,
    pub ram_gb: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub label: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub layout: Preset,
    pub items: Vec<Item>,
    /// Frame times in ms, oldest first.
    pub graph: Option<Vec<f32>>,
}

/// Space as wide as a digit, so the row does not wobble at every change.
const DIGIT_SPACE: char = '\u{2007}';

fn number(value: Option<f64>, decimals: usize, width: usize, unit: &str) -> String {
    let digits = value.map_or("--".into(), |v| format!("{v:.decimals$}"));
    let pad = width.saturating_sub(digits.len());
    let mut text: String = std::iter::repeat_n(DIGIT_SPACE, pad).collect();
    text.push_str(&digits);
    if value.is_some() {
        text.push_str(unit);
    }
    text
}

impl Content {
    pub fn new(layout: Preset, wanted: &PresetContent, r: &Readings, graph: Vec<f32>) -> Self {
        // Only the row needs padding: elsewhere nothing stands to the right.
        let pad = |width| if layout == Preset::Row { width } else { 0 };
        let f = r.frames;
        let items = wanted
            .stats
            .iter()
            .filter_map(|stat| {
                let (label, value) = match stat {
                    Stat::Fps => ("FPS", number(f.map(|f| f.fps), 0, pad(3), "")),
                    Stat::FrameTime => ("FRAME", number(f.map(|f| f.frame_ms), 1, pad(4), " ms")),
                    Stat::Low => (
                        "1% LOW",
                        number(f.and_then(|f| f.low_1_percent), 0, pad(3), ""),
                    ),
                    // What this PC cannot measure is left out, not shown as "--".
                    Stat::GpuUse | Stat::GpuTemp if !r.has_gpu => return None,
                    Stat::GpuUse => ("GPU", number(r.gpu_use, 0, pad(2), "%")),
                    Stat::GpuTemp => ("TEMP", number(Some(r.gpu_celsius?), 0, pad(2), "°C")),
                    Stat::CpuUse => ("CPU", number(r.cpu_use, 0, pad(2), "%")),
                    Stat::Ram => ("RAM", number(r.ram_gb, 1, pad(4), " GB")),
                };
                Some(Item { label, value })
            })
            .collect();
        Self {
            layout,
            items,
            graph: wanted.graph.then_some(graph),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn readings() -> Readings {
        Readings {
            frames: Some(Snapshot {
                fps: 143.6,
                frame_ms: 6.96,
                low_1_percent: Some(98.2),
            }),
            has_gpu: true,
            gpu_use: Some(97.4),
            gpu_celsius: Some(71.6),
            cpu_use: Some(6.2),
            ram_gb: Some(12.34),
        }
    }

    fn text(preset: Preset, r: &Readings) -> String {
        let config = Config::default();
        let content = Content::new(preset, config.content(preset), r, vec![]);
        let items: Vec<_> = content
            .items
            .iter()
            .map(|i| format!("{} {}", i.label, i.value.replace(DIGIT_SPACE, "_")))
            .collect();
        items.join(" | ")
    }

    #[test]
    fn default_presets() {
        let r = readings();
        assert_eq!(text(Preset::Fps, &r), "FPS 144");
        assert_eq!(
            text(Preset::Row, &r),
            "FPS 144 | 1% LOW _98 | GPU 97% | TEMP 72°C | CPU _6% | RAM 12.3 GB"
        );
        assert_eq!(
            text(Preset::Panel, &r),
            "FPS 144 | FRAME 7.0 ms | 1% LOW 98 | GPU 97% | TEMP 72°C | CPU 6% | RAM 12.3 GB"
        );
    }

    #[test]
    fn without_a_readable_gpu_its_stats_disappear() {
        let r = Readings {
            has_gpu: false,
            gpu_use: None,
            gpu_celsius: None,
            ..readings()
        };
        assert_eq!(
            text(Preset::Row, &r),
            "FPS 144 | 1% LOW _98 | CPU _6% | RAM 12.3 GB"
        );
    }

    #[test]
    fn numbers_that_are_not_ready_yet_are_dashes() {
        let r = Readings {
            frames: None,
            cpu_use: None,
            ..readings()
        };
        assert!(text(Preset::Panel, &r).starts_with("FPS -- | FRAME -- | 1% LOW --"));
        assert!(text(Preset::Row, &r).contains("CPU --"));
    }
}
