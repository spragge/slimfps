//! Runs real PresentMon 2.6.1 output through the parser, tracker and math.
//!
//! The recording has three programs in it. examples/testgame.rs was drawing at
//! 144 FPS with a 40 ms frame after every 99 normal ones. The expected values
//! were worked out separately with awk, not with this project's code.

use std::time::Instant;

use slimfps::parser::{Frame, Line, Parser};
use slimfps::tracker::Tracker;

const RECORDING: &str = include_str!("data/presentmon-2.6.1-144fps-spikes.csv");

fn frames() -> Vec<Frame<'static>> {
    let mut parser = Parser::new();
    let mut frames = Vec::new();
    for (i, line) in RECORDING.lines().enumerate() {
        match parser
            .parse(line)
            .unwrap_or_else(|e| panic!("line {}: {e}", i + 1))
        {
            Line::Header => assert_eq!(i, 0),
            Line::Frame(frame) => frames.push(frame),
            Line::Blank => panic!("unexpected blank line {}", i + 1),
        }
    }
    frames
}

#[test]
fn every_recorded_row_is_understood() {
    let frames = frames();
    let count = |app| frames.iter().filter(|f| f.app == app).count();
    assert_eq!(frames.len(), 700);
    assert_eq!(
        (
            count("testgame.exe"),
            count("browser.exe"),
            count("dwm.exe")
        ),
        (526, 120, 54)
    );
}

#[test]
fn numbers_match_the_separately_calculated_ones() {
    let frames = frames();
    let now = Instant::now();
    let game = *frames.iter().find(|f| f.app == "testgame.exe").unwrap();

    let mut tracker = Tracker::new(None);
    tracker.on_frame(
        &Frame {
            ms_between_presents: 0.0,
            ..game
        },
        now,
    );
    tracker.update_target(Some(game.pid), now);
    frames.iter().for_each(|f| tracker.on_frame(f, now));

    let s = tracker.snapshot(now, &mut Vec::new()).unwrap();
    assert!((s.fps - 134.5146).abs() < 0.01, "{s:?}");
    assert!((s.frame_ms - 7.4341).abs() < 0.001, "{s:?}");
    assert!((s.low_1_percent.unwrap() - 24.9996).abs() < 0.01, "{s:?}");
}
