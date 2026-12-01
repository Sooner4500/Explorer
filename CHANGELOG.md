# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added (Experimental `viewalpha-video`, `--features video`)
- Isolated `viewalpha-video` executable behind Cargo feature `video` (`src/lib.rs`, `src/bin/viewalpha_video.rs`), keeping stable `viewalpha` untouched.
- Built-in 2D video playback powered by `ffmpeg`/`ffprobe` + real-time `cpal` audio behind a platform-independent `VideoBackend` trait (auto-play, configurable EOF loop, pitch-preserving chained `atempo` speed, sideloadable `ffmpeg`/`ffprobe` next to the binary).
- Ultra-thin 3px bottom control bar (`src/video_ui.rs`) with bottom-10% hit zone: left 1/8 white volume/mute, center 3/4 red/dark-grey timeline with slightly darker per-minute scale dots and press-and-hold A → B looping, right 1/8 orange–green–blue logarithmic speed (`0.25x`–`4.0x`, `1.0x` center snap), auto-fade toward black (never invisible), and brief startup/active readout.
- Video canvas controls (`Space`/single-click play/pause, `M` mute, `L` clear A–B loop, canvas press-and-hold A → B markers, double-click/Backspace close) and pre-release GitHub Actions support for `v*-alpha*`/`v*-beta*` tags.

### Planned
- Phase 2 Android variant (native Kotlin + Media3 / ExoPlayer implementing the same 3px bottom bar & touch gestures).
- 360° video playback integration.

## [0.1.3] - 2026-12-01

### Added
- 3-way **Startup Window** preference (`Fullscreen`, `Maximized`, `Normal Window`), defaulting to `Fullscreen` on fresh installs while preserving legacy `start_maximized` configs.
- `/` (and `?`) shortcut to toggle the Settings & Info overlay.
- Top-center shortcut hint toast whenever an unbound key is pressed (`ESC / Enter - Exit full screen · Backspace - Close app · / - Settings · ← → View images`), which auto-dismisses after 4 seconds or on the next valid shortcut.

### Changed
- Synced fullscreen state with the OS viewport and generalized startup window-mode re-assertion across both `Fullscreen` and `Maximized` so `Esc` and `Enter` exit fullscreen reliably to a normal movable window on Windows and Linux (X11/KWin).

## [0.1.2] - 2026-11-30

### Fixed
- Re-assert `ViewportCommand::Maximized(true)` during the initial mapped frames in [`ViewAlphaApp::ensure_startup_maximized`](src/app.rs) so **Start maximized** works reliably on X11 window managers such as KDE Plasma / KWin (e.g., Kubuntu 20.04) where `eframe` maps the root window after creation.

## [0.1.1] - 2026-11-30

### Added
- Interactive CPU rectilinear 360° viewer (`3` / `Shift+3`) supporting Equirectangular (`GPano` XMP) and Dual-Fisheye (`.insp`, JPG/PNG dual-circle detection, plus per-file FOV/blend/yaw/swap lens sliders).
- On-canvas `"Press 3 for 360° view"` prompt for likely 360° images, plus a preference to auto-open 360° stills when flipping.
- Video folder flipping with ~10s `ffmpeg` preview still extraction (`0s` fallback for short clips) and `"Press V to launch video"` external player prompt (default `vlc` with Linux `xdg-open` fallback).
- `Start maximized` preference (enabled by default), `Enter` fullscreen toggle, and `Backspace` / unzoomed double-click to close the window cleanly.

## [0.1.0] - 2026-11-30

### Added
- Minimalist pure-Rust desktop image viewer (`eframe` / `egui`) with aspect-fit window scaling and configurable grey bars.
- Broad pure-Rust format support: PNG, JPEG, GIF (animated), WebP (static & animated), APNG, BMP, TIFF, ICO, TGA, PNM, QOI, HDR, OpenEXR, Farbfeld, DDS, SVG/SVGZ (`resvg`), and JPEG XL (`jxl-oxide`).
- `Left` / `Right` folder navigation with configurable sort order (natural alphabetical default) and boundary wrap-around.
- `Up` / `Down` browser-style session view history stack across folders.
- EXIF orientation auto-rotation plus persistent non-destructive manual 90-degree rotation (`R` / `Shift+R`).
- Optional scroll-wheel zoom and drag-pan (`0` or double-click to reset), fullscreen toggle (`F` / `F11`), native file picker (`O` / `Ctrl+O`), drag-and-drop, and on-demand Settings/Info overlay (`I`, `,`, `S`, or right-click).
- Background decoding worker with adjacent image preloading and bounded LRU cache.
