# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Planned (v0.2.0)
- Video playback integration (`MP4`, `MKV`, `WebM`, `MOV`) via unified media pipeline.

## [0.1.0] - 2026-11-30

### Added
- Minimalist pure-Rust desktop image viewer (`eframe` / `egui`) with aspect-fit window scaling and configurable grey bars.
- Broad pure-Rust format support: PNG, JPEG, GIF (animated), WebP (static & animated), APNG, BMP, TIFF, ICO, TGA, PNM, QOI, HDR, OpenEXR, Farbfeld, DDS, SVG/SVGZ (`resvg`), and JPEG XL (`jxl-oxide`).
- `Left` / `Right` folder navigation with configurable sort order (natural alphabetical default) and boundary wrap-around.
- `Up` / `Down` browser-style session view history stack across folders.
- EXIF orientation auto-rotation plus persistent non-destructive manual 90-degree rotation (`R` / `Shift+R`).
- Optional scroll-wheel zoom and drag-pan (`0` or double-click to reset), fullscreen toggle (`F` / `F11`), native file picker (`O` / `Ctrl+O`), drag-and-drop, and on-demand Settings/Info overlay (`I`, `,`, `S`, or right-click).
- Background decoding worker with adjacent image preloading and bounded LRU cache.
