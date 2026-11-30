# ViewAlpha

A fast, minimalist, cross-platform pure-Rust image viewer built with `eframe` / `egui`.

## Features (v0.1.0)

- **Pure-canvas minimal UI:** Standard OS window frame with zero permanent toolbars; images scale to fill the window (`contain` / aspect-fit, upscaling small images and downscaling large ones without cropping) against configurable grey bars.
- **Broad pure-Rust format support:** PNG (including APNG), JPEG, GIF (animated), WebP (static & animated), BMP, TIFF, ICO, TGA, PNM, QOI, HDR, OpenEXR, Farbfeld, DDS, SVG / SVGZ, and JPEG XL (`.jxl`).
- **Folder flipping (`Left` / `Right`):** Flips through images in the active image's folder (configurable sort order defaulting to natural alphabetical, configurable wrap-around).
- **View history (`Up` / `Down`):** Browser-style session history stack across folders (`Up` = older, `Down` = newer).
- **Persistent rotation (`R` / `Shift+R`):** Applies EXIF orientation automatically and persists manual 90° overrides non-destructively in local app state (`state.json`) without modifying your image files.
- **Zoom & Pan:** Scroll wheel zooms toward the cursor, primary drag pans, and `0` or double-click resets to fit-to-window (also auto-resets on image switch).

## Keyboard & Mouse Controls

| Input | Action |
| :--- | :--- |
| `Left` / `Right` | Previous / next image in the current folder |
| `Up` / `Down` | Step backward (older) / forward (newer) in session history |
| `R` / `Shift+R` | Rotate 90° clockwise / counter-clockwise (persisted per file) |
| `F` / `F11` | Toggle fullscreen (`Esc` closes overlay or exits fullscreen) |
| `O` / `Ctrl+O` | Open native file picker |
| `I` / `,` / `S` / Right-Click | Toggle Settings & Info overlay |
| Mouse Wheel / Drag | Zoom at cursor / pan when zoomed |
| `0` / Double-Click | Reset zoom and pan to fit-to-window |
| Drag & Drop | Open dropped image file or folder |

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

On Linux, you can copy [packaging/viewalpha.desktop](packaging/viewalpha.desktop) to `~/.local/share/applications/` (updating `Exec=` to the installed binary path) to register ViewAlpha in your desktop file manager's **Open With** menu.
