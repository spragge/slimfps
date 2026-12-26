# slimfps

A very lightweight FPS overlay for Windows 11. Rust and the `windows` crate, no UI framework.

## Rules

- Never inject into, hook, or read the memory of a game. Measure from outside only.
- No Electron, webview, telemetry, account, or network calls.
- Targets: under 1% CPU and under 30 MB RAM for the overlay. Report PresentMon separately.
- Ask before installing anything, changing Windows settings or groups, or publishing.

## Commands (PowerShell)

```powershell
cargo fmt
cargo clippy --all-targets
cargo test
cargo build --release --bin slimfps --examples
.\package.ps1        # release build plus everything for users, in dist\
```

If the folder's path is very long, the linker fails. Set `$env:CARGO_TARGET_DIR` to a short folder first.

Frame timings need administrator rights or membership in "Performance Log Users". The tests don't.

## Where things are

| File | What it does |
| --- | --- |
| `src/main.rs` | Options, permission check, `--terminal` mode |
| `src/app.rs` | Message loop: config, overlay, tray and hotkeys together |
| `src/capture.rs` | Runs PresentMon, checks its SHA-256, cleans up after a crash |
| `src/etw.rs` | Flushes and stops the trace session |
| `src/parser.rs` | PresentMon's CSV output |
| `src/tracker.rs` | Which program is the game, and its frames |
| `src/stats.rs` | FPS, frame time, 1% low, graph |
| `src/gpu.rs`, `src/sensors.rs` | GPU use and temperature; CPU and RAM |
| `src/config.rs`, `src/config.default.toml` | Settings, error messages, live reload |
| `src/edit.rs` | Writes settings into `config.toml` and keeps its comments |
| `src/settings.rs` | The settings window, a separate process (`--settings`) |
| `src/content.rs`, `src/paint.rs`, `src/overlay.rs` | What to show, how to draw it, the window |
| `src/tray.rs` | Icon, menu, hotkeys, start with Windows |

## Testing by hand

- `examples/testgame.rs` draws at a known frame rate and writes the true frame times to a file.
- `examples/overlaydemo.rs` shows the overlay with made-up frame times. It needs no special rights.
- `examples/gpucheck.rs` compares the GPU readings with NVIDIA's library.

## Good to know

- `Overlay::show` is called ten times a second and must stay cheap when nothing changed.
- The GPU is only read while the overlay is visible, so a laptop's NVIDIA chip can sleep.
- GPU readings come from Windows, not NVML: loading NVML added about 16 MB.
- The watchdog process stays about 2 seconds after slimfps ends. That is on purpose.
- To update PresentMon, change the file, its name and `PRESENTMON_SHA256` in `src/capture.rs`, and record new test data with `--record`.
- A new setting needs a place in `config.rs`, `config.default.toml`, `edit.rs` and `settings.rs`.
- When dependencies change, update `THIRD-PARTY.txt`.
