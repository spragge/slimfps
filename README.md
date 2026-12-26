# slimfps

A very lightweight FPS overlay for Windows 11. It measures from outside the game: no injection, no browser, no account, no network calls.

| FPS only | Full panel |
| --- | --- |
| ![Only the FPS](docs/fps.png) | ![All stats and the frame time graph](docs/panel.png) |

![All stats in one row](docs/row.png)

These pictures show the test program from this repository, not a game.

## Start

1. Keep all files in one folder and run `slimfps.exe`. It isn't signed, so Windows may warn you the first time.
2. The first time, slimfps explains the permission it needs (see below).
3. Start a game. The overlay appears when the game is in front and hides when it isn't.

The icon next to the clock has the menu: show or hide the overlay, settings, start with Windows, quit.

| Hotkey | What it does |
| --- | --- |
| Ctrl+Shift+F9 | Show or hide |
| Ctrl+Shift+F10 | Next preset: FPS only, compact row, full panel |
| Ctrl+Shift+F11 | Next corner |

### Permission

Windows lets only some accounts read frame timings. You can start slimfps as administrator each time, or fix it for good:

1. Right-click Start, choose "Terminal (Admin)" and run:

   ```powershell
   Add-LocalGroupMember -SID S-1-5-32-559 -Member "$env:USERDOMAIN\$env:USERNAME"
   ```

2. Sign out of Windows and back in.

This adds you to the built-in group "Performance Log Users". Its members can record performance data. It does not make you an administrator. "Start with Windows" needs this fix.

To undo it, run the same command with `Remove-LocalGroupMember`.

## Settings

Click the icon next to the clock and choose "Settings...".

![The settings window with a preview at the top](docs/settings.png)

The preview shows every change right away. "Save" applies it to the running overlay.

- **What to show:** the list belongs to the preset chosen above it. Move stats with "Up" and "Down".
- **Hotkeys:** click a field and press the new keys.
- **Hide over these programs:** add a program here if the overlay appears over something that isn't a game.

### As text

The window saves to `config.toml` next to `slimfps.exe`, and you can also edit that file yourself. It explains each setting, and your own comments stay when the window saves. If a value is wrong, slimfps tells you which line, and your last good settings stay on.

## Limits

- It works with borderless and windowed games. In true exclusive fullscreen the overlay may stay hidden.
- slimfps doesn't inject anything into games, but no overlay can promise that every anti-cheat will accept it.
- GPU numbers are for the chip with the most memory of its own. If Windows has no reading, those stats are left out.

## How the numbers are calculated

| Stat | Meaning |
| --- | --- |
| FPS | Frames per second over the newest second of frames |
| FRAME | Average time per frame over the same second |
| 1% LOW | The slowest 1% of frames in the last 30 seconds, averaged and shown as FPS. Needs at least 100 frames |
| GPU | Share of time the busiest part of the graphics chip was working since the last update |
| TEMP | The graphics chip's main temperature sensor |
| CPU | Share of time all CPU cores together were working since the last update |
| RAM | Memory in use in the whole PC |
| Graph | Frame times of the last 5 seconds. Each point is the slowest frame in its 0.05 seconds, so stutters stay visible |

A frame is counted when the game hands it to Windows, as measured by [Intel PresentMon](https://github.com/GameTechDev/PresentMon). A break of 2 seconds or more, such as a minimized game, starts the measurement over. GPU and CPU readings come from Windows itself.

## What it costs

Measured on an ASUS Zephyrus G15 with an RTX 3060, with the test program at 144 FPS and the full panel showing all stats and the graph:

| Process | CPU | Memory (working set) |
| --- | --- | --- |
| slimfps | 0.11% | 22 MB, 27 MB at the highest point, after using the menu |
| slimfps cleanup helper | 0.00% | 8 MB |
| PresentMon | 0.03% | 12 MB |

CPU is the share of the whole processor, averaged over one minute. The true rate was 144.00 FPS and slimfps showed 144.00 on average.

FPS loss was measured in an earlier version that showed only the FPS, with the test program running as fast as it could, borderless, on the RTX 3060:

- About 1% or less on a monitor that supports hardware overlays. That is within the measuring error.
- About 2 to 3% on a monitor that doesn't. A plain empty window on top cost the same there, so this comes from having any window over the game.

## Clean exit

slimfps stops PresentMon and its recording session when you quit. If slimfps crashes, Windows ends PresentMon and a small helper process stops the session.

## Build it yourself

You need [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools.

```powershell
cargo test
.\package.ps1
```

The result is in `dist`.

## Licenses

slimfps is under the [MIT license](LICENSE). It comes with PresentMon 2.6.1 by Intel, unchanged and also under the MIT license (`PresentMon-LICENSE.txt`). The libraries inside `slimfps.exe` are listed in [THIRD-PARTY.txt](THIRD-PARTY.txt).
