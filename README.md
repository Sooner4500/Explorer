# ViewAlpha

A fast, minimalist, cross-platform pure-Rust image viewer built with `eframe` / `egui`.

## Features (v0.1.3)

- **Pure-canvas minimal UI:** Opens fullscreen by default (configurable in Settings between **Fullscreen**, **Maximized**, and **Normal Window**) with zero permanent toolbars; images scale to fill the window (`contain` / aspect-fit, upscaling small images and downscaling large ones without cropping) against configurable grey bars. Pressing any unbound key briefly shows a shortcut hint toast.
- **Broad pure-Rust format support:** PNG (including APNG), JPEG, `.insp` (Insta360 dual-fisheye JPEG containers), GIF (animated), WebP (static & animated), BMP, TIFF, ICO, TGA, PNM, QOI, HDR, OpenEXR, Farbfeld, DDS, SVG / SVGZ (`resvg`), and JPEG XL (`.jxl`).
- **360° stills (Equirectangular & Dual-Fisheye):** Opens in 2D by default with a `"Press 3 for 360° view"` prompt when likely 360° media (`GPano` XMP or dual-fisheye circles) is detected, plus a Preference to auto-open 360° stills when flipping and per-file Dual-Fisheye lens sliders (`FOV`, `Seam Blend`, `Yaw Offset`, `Swap Lenses`).
- **Video previews & external launch:** Includes video files (`MP4`, `MKV`, `WebM`, `MOV`, `AVI`, `M4V`, etc.) when flipping folders by pulling a ~10s preview still via `ffmpeg` (with `0s` fallback for short clips) and showing a `"Press V to launch video"` prompt to open in `vlc` (or any configured player).
- **Folder flipping (`Left` / `Right`):** Flips through media in the active file's folder (configurable sort order defaulting to natural alphabetical, configurable wrap-around).
- **View history (`Up` / `Down`):** Browser-style session history stack across folders (`Up` = older, `Down` = newer).
- **Persistent rotation (`R` / `Shift+R`):** Applies EXIF orientation automatically and persists manual 90° overrides non-destructively in local app state (`state.json`) without modifying your image files.
- **Zoom, Pan & 360° Look:** Scroll wheel zooms toward the cursor (or adjusts FOV in 360°), primary drag pans (or looks around in 360°), `0` resets the view, and double-clicking when not zoomed (or pressing `Backspace`) closes the window cleanly.

## Keyboard & Mouse Controls

| Input | Action |
| :--- | :--- |
| `Left` / `Right` | Previous / next file in the current folder |
| `Up` / `Down` | Step backward (older) / forward (newer) in session history |
| `3` / `Shift+3` | Toggle 360° view / cycle projection (`2D`, `Equirectangular`, `Dual-Fisheye`) |
| `V` | Launch active video in external player (default `vlc`) |
| `R` / `Shift+R` | Rotate 90° clockwise / counter-clockwise (persisted per file) |
| `Enter` / `F` / `F11` | Toggle fullscreen ↔ normal window |
| `Esc` | Close Settings overlay, or exit fullscreen to a normal window |
| `Backspace` | Close ViewAlpha |
| `O` / `Ctrl+O` | Open native file picker |
| `/` / `I` / `,` / `S` / Right-Click | Toggle Settings & Info overlay |
| Mouse Wheel / Drag | Zoom at cursor & pan (2D), or adjust FOV & look around (360°) |
| `0` | Reset zoom/pan or 360° camera view |
| Double-Click | Reset zoom (when zoomed), or close ViewAlpha (when not zoomed) |
| Drag & Drop | Open dropped media file or folder |
| Any other key | Briefly display a shortcut hint bar |

## Building & Running

### Windows (PowerShell)

```powershell
git clone https://github.com/Sooner4500/ViewAlpha.git D:\Other_Projects\ViewAlpha
cd D:\Other_Projects\ViewAlpha
cargo build --release
.\target\release\viewalpha.exe C:\path\to\image.jpg
```

You can also right-click an image in Windows File Explorer → **Open with** → choose `target\release\viewalpha.exe`.

### Linux & macOS

```bash
git clone https://github.com/Sooner4500/ViewAlpha.git
cd ViewAlpha
cargo run --release -- /path/to/image.jpg
```

On Linux:
- Install optional `ffmpeg` (for ~10s video preview stills while flipping) and `vlc` (or configure another player in Settings; falls back to `xdg-open` if `vlc` is missing).
- You can copy [packaging/viewalpha.desktop](packaging/viewalpha.desktop) to `~/.local/share/applications/` (updating `Exec=` to the installed binary path) to register ViewAlpha in your desktop file manager's **Open With** menu.

## Experimental Video Variation (`viewalpha-video`)

Built from the `feat/video-player` branch with `--features video` (kept isolated from stable `viewalpha` until battle-tested):

```bash
cargo run --release --bin viewalpha-video --features video -- /path/to/video.mp4
```

- Requires `ffmpeg` and `ffprobe` either on `PATH` or placed directly next to the `viewalpha-video` executable (falls back gracefully to external player launch via `V` if absent).
- **Ultra-thin 3px bottom control strip** (fades smoothly toward black after ~2.5s of inactivity without becoming invisible; brief readout shown during the first ~2.5s of playback and while interacting):
  - **Left 1/8 (White):** Volume (`0–100%` click/drag); press-and-hold (or `M`) toggles mute while remembering your level.
  - **Center 3/4 (Red / Dark Grey + 1px black top border):** Timeline scrubbing anywhere in the bottom 10% of the window, with slightly darker 1px dots every minute for visual scale; press-and-hold (~400ms without moving) drops **A**, then **B** to loop **A → B**, and a 3rd hold (or `L`) clears the loop.
  - **Right 1/8 (Orange → Green → Blue):** Logarithmic playback speed (`0.25x` → `1.0x` green center → `4.0x`); press-and-hold resets to `1.0x`.
- **Canvas controls:** Single click or `Space` pauses/plays; press-and-hold on the canvas drops A/B at the current timestamp; double-click (unzoomed) or `Backspace` closes ViewAlpha.

