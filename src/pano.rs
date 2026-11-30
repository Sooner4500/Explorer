use crate::state::{DualFisheyeParams, ProjectionMode};
use eframe::egui::{Color32, ColorImage, Vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::path::Path;
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanoKind {
    Equirectangular,
    DualFisheye,
}

impl PanoKind {
    pub fn into_projection(self) -> ProjectionMode {
        match self {
            Self::Equirectangular => ProjectionMode::Equirectangular,
            Self::DualFisheye => ProjectionMode::DualFisheye,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectedPano {
    pub kind: PanoKind,
    pub confident: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanoCamera {
    pub yaw_rad: f32,
    pub pitch_rad: f32,
    pub fov_deg: f32,
}

impl Default for PanoCamera {
    fn default() -> Self {
        Self {
            yaw_rad: 0.0,
            pitch_rad: 0.0,
            fov_deg: 75.0,
        }
    }
}

impl PanoCamera {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn pan_by_pixels(&mut self, delta: Vec2, viewport_height: f32) {
        let fov_rad = self.fov_deg.to_radians();
        let scale = fov_rad / viewport_height.max(1.0);
        self.yaw_rad = wrap_angle_rad(self.yaw_rad - delta.x * scale);
        let max_pitch = 85.0_f32.to_radians();
        self.pitch_rad = (self.pitch_rad + delta.y * scale).clamp(-max_pitch, max_pitch);
    }

    pub fn zoom_by_scroll(&mut self, scroll_y: f32) {
        let factor = (1.0 - scroll_y * 0.002).clamp(0.75, 1.35);
        self.fov_deg = (self.fov_deg * factor).clamp(25.0, 120.0);
    }
}

fn wrap_angle_rad(angle: f32) -> f32 {
    let wrapped = (angle + PI).rem_euclid(TAU) - PI;
    if wrapped == -PI { PI } else { wrapped }
}

/// Scans raw image container bytes for `GPano:` XMP metadata.
/// Returns `Some(true)` for a full equirectangular sphere, `Some(false)` when
/// XMP explicitly indicates a partial panorama, or `None` if no GPano tags exist.
pub fn detect_xmp_equirectangular(bytes: &[u8]) -> Option<bool> {
    let head = &bytes[..bytes.len().min(512 * 1024)];
    let tail = if bytes.len() > 512 * 1024 {
        &bytes[bytes.len().saturating_sub(256 * 1024)..]
    } else {
        &[]
    };

    for slice in [head, tail] {
        if slice.is_empty() {
            continue;
        }
        if let Some(result) = scan_xmp_slice(slice) {
            return Some(result);
        }
    }
    None
}

fn scan_xmp_slice(slice: &[u8]) -> Option<bool> {
    if !slice.windows(6).any(|w| w == b"GPano:") {
        return None;
    }
    let text = String::from_utf8_lossy(slice);
    let proj = extract_xmp_value(&text, "GPano:ProjectionType");
    let use_viewer = extract_xmp_value(&text, "GPano:UsePanoramaViewer");

    let is_equirect = proj
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("equirectangular"));
    let viewer_enabled = use_viewer
        .as_deref()
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");

    if !is_equirect && !viewer_enabled {
        return None;
    }

    if let (Some(full_w), Some(cropped_w)) = (
        extract_xmp_value(&text, "GPano:FullPanoWidthPixels").and_then(|v| v.parse::<u32>().ok()),
        extract_xmp_value(&text, "GPano:CroppedAreaImageWidthPixels")
            .and_then(|v| v.parse::<u32>().ok()),
    ) && full_w > 0
        && (cropped_w as u64) * 10 < (full_w as u64) * 9
    {
        return Some(false);
    }

    Some(is_equirect || viewer_enabled)
}

fn extract_xmp_value(text: &str, key: &str) -> Option<String> {
    let mut search_start = 0;
    while let Some(rel) = text[search_start..].find(key) {
        let after = &text[search_start + rel + key.len()..];
        let trimmed = after.trim_start();
        if let Some(rest) = trimmed.strip_prefix('=') {
            let rest = rest.trim_start();
            if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'')
                && let Some(end) = rest[1..].find(quote)
            {
                return Some(rest[1..1 + end].trim().to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix('>')
            && let Some(end) = rest.find('<')
        {
            return Some(rest[..end].trim().to_owned());
        }
        search_start += rel + key.len();
    }
    None
}

fn pixel_luma(img: &ColorImage, x: usize, y: usize) -> f32 {
    let x = x.min(img.size[0].saturating_sub(1));
    let y = y.min(img.size[1].saturating_sub(1));
    let c = img.pixels[y * img.size[0] + x];
    0.2126 * (c.r() as f32) + 0.7152 * (c.g() as f32) + 0.0722 * (c.b() as f32)
}

fn patch_avg_luma(img: &ColorImage, cx: f32, cy: f32) -> f32 {
    let ix = (cx.round() as isize).clamp(1, img.size[0].saturating_sub(2) as isize) as usize;
    let iy = (cy.round() as isize).clamp(1, img.size[1].saturating_sub(2) as isize) as usize;
    let mut sum = 0.0;
    for dy in -1..=1 {
        for dx in -1..=1 {
            sum += pixel_luma(
                img,
                (ix as isize + dx) as usize,
                (iy as isize + dy) as usize,
            );
        }
    }
    sum / 9.0
}

/// Detects unstitched side-by-side dual-fisheye images by verifying near-2:1 framing,
/// dark corners outside both inscribed lens circles, and active image content inside both circles.
pub fn is_dual_fisheye_image(img: &ColorImage) -> bool {
    let [w, h] = img.size;
    if w < 320 || h < 160 {
        return false;
    }
    let ratio = (w as f32) / (h as f32);
    if !(1.75..=2.15).contains(&ratio) {
        return false;
    }

    let r = (w as f32 * 0.25).min(h as f32 * 0.5);
    let corner_offset = 0.88 * r;
    let centers = [
        (0.25 * w as f32, 0.5 * h as f32),
        (0.75 * w as f32, 0.5 * h as f32),
    ];

    let mut corner_max: f32 = 0.0;
    let mut corner_sum: f32 = 0.0;
    let mut corner_count = 0usize;

    for (cx, cy) in centers {
        for sx in [-1.0_f32, 1.0_f32] {
            for sy in [-1.0_f32, 1.0_f32] {
                let luma = patch_avg_luma(img, cx + sx * corner_offset, cy + sy * corner_offset);
                corner_max = corner_max.max(luma);
                corner_sum += luma;
                corner_count += 1;
            }
        }
    }
    if corner_max > 32.0 {
        return false;
    }
    let corner_avg = corner_sum / (corner_count as f32);

    let probe = 0.55 * r;
    for (cx, cy) in centers {
        let samples = [
            patch_avg_luma(img, cx, cy),
            patch_avg_luma(img, cx + probe, cy),
            patch_avg_luma(img, cx - probe, cy),
            patch_avg_luma(img, cx, cy + probe),
            patch_avg_luma(img, cx, cy - probe),
        ];
        let mean: f32 = samples.iter().sum::<f32>() / (samples.len() as f32);
        let max_sample = samples.iter().copied().fold(0.0_f32, f32::max);
        let lit_count = samples.iter().filter(|&&v| v >= 24.0).count();
        if lit_count < 3 || max_sample < 45.0 || mean < corner_avg + 18.0 {
            return false;
        }
    }

    true
}

pub fn detect_pano(
    bytes: &[u8],
    path_hint: Option<&Path>,
    img: &ColorImage,
) -> Option<DetectedPano> {
    if let Some(ext) = path_hint
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        && ext.eq_ignore_ascii_case("insp")
    {
        return Some(DetectedPano {
            kind: PanoKind::DualFisheye,
            confident: true,
        });
    }

    match detect_xmp_equirectangular(bytes) {
        Some(true) => {
            return Some(DetectedPano {
                kind: PanoKind::Equirectangular,
                confident: true,
            });
        }
        Some(false) => return None,
        None => {}
    }

    if is_dual_fisheye_image(img) {
        return Some(DetectedPano {
            kind: PanoKind::DualFisheye,
            confident: true,
        });
    }

    let [w, h] = img.size;
    if w >= 1024 && h > 0 {
        let ratio = (w as f32) / (h as f32);
        if (ratio - 2.0).abs() <= 0.02 {
            return Some(DetectedPano {
                kind: PanoKind::Equirectangular,
                confident: false,
            });
        }
    }

    None
}

pub fn render_pano_view(
    src: &ColorImage,
    mode: ProjectionMode,
    camera: PanoCamera,
    dual_params: DualFisheyeParams,
    out_size: [usize; 2],
) -> ColorImage {
    let out_w = out_size[0].max(1);
    let out_h = out_size[1].max(1);
    let [src_w, src_h] = src.size;
    if src_w == 0 || src_h == 0 || !mode.is_360() {
        return ColorImage::new([out_w, out_h], vec![Color32::BLACK; out_w * out_h]);
    }

    let fov_y = camera.fov_deg.clamp(25.0, 120.0).to_radians();
    let tan_half_y = (fov_y * 0.5).tan();
    let aspect = (out_w as f32) / (out_h as f32);
    let tan_half_x = tan_half_y * aspect;

    let (sin_pitch, cos_pitch) = camera.pitch_rad.sin_cos();
    let (sin_yaw, cos_yaw) = camera.yaw_rad.sin_cos();

    let dual = dual_params.clamped();
    let half_fov = (dual.fov_deg as f32).to_radians() * 0.5;
    let max_overlap_span = (2.0 * (half_fov - FRAC_PI_2)).max(1e-4);
    let blend_span = (dual.blend_deg as f32).to_radians().min(max_overlap_span);
    let (sin_off, cos_off) = (dual.yaw_offset_deg as f32).to_radians().sin_cos();

    let r_px = (src_w as f32 * 0.25).min(src_h as f32 * 0.5);
    let left_cx = src_w as f32 * 0.25;
    let right_cx = src_w as f32 * 0.75;
    let cy_lens = src_h as f32 * 0.5;
    let (cx0, cx1) = if dual.swap_lenses {
        (right_cx, left_cx)
    } else {
        (left_cx, right_cx)
    };

    let mut pixels = vec![Color32::BLACK; out_w * out_h];
    let src_pixels = &src.pixels;

    let workers = thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 16);
    let rows_per_chunk = out_h.div_ceil(workers).max(1);

    thread::scope(|scope| {
        for (chunk_idx, row_slice) in pixels.chunks_mut(rows_per_chunk * out_w).enumerate() {
            let start_y = chunk_idx * rows_per_chunk;
            scope.spawn(move || {
                let row_count = row_slice.len() / out_w;
                for local_y in 0..row_count {
                    let py = start_y + local_y;
                    let ny = 1.0 - ((py as f32 + 0.5) / (out_h as f32)) * 2.0;
                    let cy = ny * tan_half_y;
                    let row_out = &mut row_slice[local_y * out_w..(local_y + 1) * out_w];

                    for (px, out_px) in row_out.iter_mut().enumerate() {
                        let nx = ((px as f32 + 0.5) / (out_w as f32)) * 2.0 - 1.0;
                        let cx = nx * tan_half_x;

                        let inv_len = (cx * cx + cy * cy + 1.0).sqrt().recip();
                        let rx = cx * inv_len;
                        let ry = cy * inv_len;
                        let rz = inv_len;

                        let y1 = ry * cos_pitch + rz * sin_pitch;
                        let z1 = -ry * sin_pitch + rz * cos_pitch;
                        let x1 = rx;

                        let wx = x1 * cos_yaw + z1 * sin_yaw;
                        let wy = y1;
                        let wz = -x1 * sin_yaw + z1 * cos_yaw;

                        *out_px = match mode {
                            ProjectionMode::Equirectangular => {
                                sample_equirect(src_pixels, src_w, src_h, wx, wy, wz)
                            }
                            ProjectionMode::DualFisheye => {
                                let lx = wx * cos_off + wz * sin_off;
                                let ly = wy;
                                let lz = -wx * sin_off + wz * cos_off;
                                sample_dual_fisheye(
                                    src_pixels, src_w, src_h, lx, ly, lz, cx0, cx1, cy_lens, r_px,
                                    half_fov, blend_span,
                                )
                            }
                            ProjectionMode::Flat2D => Color32::BLACK,
                        };
                    }
                }
            });
        }
    });

    ColorImage::new([out_w, out_h], pixels)
}

#[inline]
fn sample_equirect(pixels: &[Color32], w: usize, h: usize, wx: f32, wy: f32, wz: f32) -> Color32 {
    let lon = wx.atan2(wz);
    let lat = wy.clamp(-1.0, 1.0).asin();
    let u = (0.5 + lon / TAU).rem_euclid(1.0);
    let v = (0.5 - lat / PI).clamp(0.0, 1.0);
    let x = u * (w as f32) - 0.5;
    let y = v * (h.saturating_sub(1) as f32);
    sample_bilinear_wrap_x(pixels, w, h, x, y)
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn sample_dual_fisheye(
    pixels: &[Color32],
    w: usize,
    h: usize,
    lx: f32,
    ly: f32,
    lz: f32,
    cx0: f32,
    cx1: f32,
    cy: f32,
    r_px: f32,
    half_fov: f32,
    blend_span: f32,
) -> Color32 {
    let theta0 = lz.clamp(-1.0, 1.0).acos();
    let theta1 = PI - theta0;
    let norm0 = theta0 / half_fov;
    let norm1 = theta1 / half_fov;
    let in0 = norm0 <= 1.0;
    let in1 = norm1 <= 1.0;

    if !in0 && !in1 {
        return Color32::from_rgb(16, 16, 16);
    }

    let len_xy = lx.hypot(ly);
    let (dir_x, dir_y) = if len_xy > 1e-6 {
        (lx / len_xy, ly / len_xy)
    } else {
        (0.0, 0.0)
    };

    let sample0 = || {
        let sx = cx0 + dir_x * norm0 * r_px - 0.5;
        let sy = cy - dir_y * norm0 * r_px - 0.5;
        sample_bilinear_clamped(pixels, w, h, sx, sy)
    };
    let sample1 = || {
        let sx = cx1 - dir_x * norm1 * r_px - 0.5;
        let sy = cy - dir_y * norm1 * r_px - 0.5;
        sample_bilinear_clamped(pixels, w, h, sx, sy)
    };

    match (in0, in1) {
        (true, false) => sample0(),
        (false, true) => sample1(),
        (true, true) => {
            if blend_span <= 1e-4 {
                if theta0 <= theta1 {
                    sample0()
                } else {
                    sample1()
                }
            } else {
                let diff = theta1 - theta0;
                let t = ((diff / blend_span) * 0.5 + 0.5).clamp(0.0, 1.0);
                let w0 = t * t * (3.0 - 2.0 * t);
                let c0 = sample0();
                let c1 = sample1();
                lerp_color(c1, c0, w0)
            }
        }
        (false, false) => unreachable!(),
    }
}

#[inline]
fn sample_bilinear_wrap_x(pixels: &[Color32], w: usize, h: usize, x: f32, y: f32) -> Color32 {
    let x0_f = x.floor();
    let y0_f = y.floor();
    let fx = x - x0_f;
    let fy = y - y0_f;

    let x0 = (x0_f as isize).rem_euclid(w as isize) as usize;
    let x1 = (x0 + 1) % w;
    let y0 = (y0_f as isize).clamp(0, (h - 1) as isize) as usize;
    let y1 = (y0 + 1).min(h - 1);

    bilerp(
        pixels[y0 * w + x0],
        pixels[y0 * w + x1],
        pixels[y1 * w + x0],
        pixels[y1 * w + x1],
        fx,
        fy,
    )
}

#[inline]
fn sample_bilinear_clamped(pixels: &[Color32], w: usize, h: usize, x: f32, y: f32) -> Color32 {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = x - (x0 as f32);
    let fy = y - (y0 as f32);

    bilerp(
        pixels[y0 * w + x0],
        pixels[y0 * w + x1],
        pixels[y1 * w + x0],
        pixels[y1 * w + x1],
        fx,
        fy,
    )
}

#[inline]
fn bilerp(c00: Color32, c10: Color32, c01: Color32, c11: Color32, fx: f32, fy: f32) -> Color32 {
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    let r = (c00.r() as f32) * w00
        + (c10.r() as f32) * w10
        + (c01.r() as f32) * w01
        + (c11.r() as f32) * w11;
    let g = (c00.g() as f32) * w00
        + (c10.g() as f32) * w10
        + (c01.g() as f32) * w01
        + (c11.g() as f32) * w11;
    let b = (c00.b() as f32) * w00
        + (c10.b() as f32) * w10
        + (c01.b() as f32) * w01
        + (c11.b() as f32) * w11;
    let a = (c00.a() as f32) * w00
        + (c10.a() as f32) * w10
        + (c01.a() as f32) * w01
        + (c11.a() as f32) * w11;
    Color32::from_rgba_premultiplied(
        r.round() as u8,
        g.round() as u8,
        b.round() as u8,
        a.round() as u8,
    )
}

#[inline]
fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let inv = 1.0 - t;
    Color32::from_rgba_premultiplied(
        ((a.r() as f32) * inv + (b.r() as f32) * t).round() as u8,
        ((a.g() as f32) * inv + (b.g() as f32) * t).round() as u8,
        ((a.b() as f32) * inv + (b.b() as f32) * t).round() as u8,
        ((a.a() as f32) * inv + (b.a() as f32) * t).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xmp_gpano_detects_full_sphere_and_rejects_partial_pano() {
        let full_xmp = br#"<x:xmpmeta><rdf:Description GPano:ProjectionType="equirectangular" GPano:UsePanoramaViewer="True" GPano:FullPanoWidthPixels="4000" GPano:CroppedAreaImageWidthPixels="4000"/></x:xmpmeta>"#;
        assert_eq!(detect_xmp_equirectangular(full_xmp), Some(true));

        let elem_xmp = br#"<GPano:ProjectionType>equirectangular</GPano:ProjectionType>"#;
        assert_eq!(detect_xmp_equirectangular(elem_xmp), Some(true));

        let partial_xmp = br#"<rdf:Description GPano:ProjectionType="equirectangular" GPano:FullPanoWidthPixels="8000" GPano:CroppedAreaImageWidthPixels="3000"/>"#;
        assert_eq!(detect_xmp_equirectangular(partial_xmp), Some(false));

        assert_eq!(detect_xmp_equirectangular(b"plain jpeg bytes"), None);
    }

    #[test]
    fn dual_fisheye_heuristic_distinguishes_circles_from_normal_images() {
        let w = 400usize;
        let h = 200usize;
        let mut dual = ColorImage::new([w, h], vec![Color32::BLACK; w * h]);
        for y in 0..h {
            for x in 0..w {
                let cx = if x < w / 2 { 100.0 } else { 300.0 };
                let dx = x as f32 - cx;
                let dy = y as f32 - 100.0;
                if dx * dx + dy * dy <= 95.0 * 95.0 {
                    dual.pixels[y * w + x] = Color32::from_rgb(120, 180, 90);
                }
            }
        }
        assert!(is_dual_fisheye_image(&dual));

        let normal = ColorImage::new([w, h], vec![Color32::from_rgb(120, 180, 90); w * h]);
        assert!(!is_dual_fisheye_image(&normal));
    }

    #[test]
    fn equirectangular_renderer_maps_cardinal_directions() {
        // 4 quadrants:
        // center-ish (u ~ 0.5, yaw=0) = Green
        // right-ish (u ~ 0.75, yaw=+90deg) = Red
        // left-ish (u ~ 0.25, yaw=-90deg) = Blue
        // top strip (v < 0.2, pitch=+80deg) = White
        let w = 128usize;
        let h = 64usize;
        let mut src = ColorImage::new([w, h], vec![Color32::BLACK; w * h]);
        for y in 0..h {
            for x in 0..w {
                let c = if y < 8 {
                    Color32::WHITE
                } else if x < w / 4 {
                    Color32::YELLOW
                } else if x < w / 2 {
                    Color32::BLUE
                } else if x < (3 * w) / 4 {
                    Color32::GREEN
                } else {
                    Color32::RED
                };
                // Paint explicit stripes around exact cardinal centers (u=0.25 -> -90, 0.5 -> 0, 0.75 -> +90)
                let u = (x as f32 + 0.5) / w as f32;
                let v = (y as f32 + 0.5) / h as f32;
                let exact = if v < 0.15 {
                    Color32::WHITE
                } else if (u - 0.5).abs() < 0.08 {
                    Color32::GREEN
                } else if (u - 0.75).abs() < 0.08 {
                    Color32::RED
                } else if (u - 0.25).abs() < 0.08 {
                    Color32::BLUE
                } else {
                    c
                };
                src.pixels[y * w + x] = exact;
            }
        }

        let center_pixel = |cam: PanoCamera| -> Color32 {
            let out = render_pano_view(
                &src,
                ProjectionMode::Equirectangular,
                cam,
                DualFisheyeParams::default(),
                [17, 17],
            );
            out.pixels[8 * 17 + 8]
        };

        assert_eq!(center_pixel(PanoCamera::default()), Color32::GREEN);
        assert_eq!(
            center_pixel(PanoCamera {
                yaw_rad: FRAC_PI_2,
                ..PanoCamera::default()
            }),
            Color32::RED
        );
        assert_eq!(
            center_pixel(PanoCamera {
                yaw_rad: -FRAC_PI_2,
                ..PanoCamera::default()
            }),
            Color32::BLUE
        );
        assert_eq!(
            center_pixel(PanoCamera {
                pitch_rad: 80.0_f32.to_radians(),
                ..PanoCamera::default()
            }),
            Color32::WHITE
        );
    }

    #[test]
    fn dual_fisheye_renderer_samples_front_and_back_centers() {
        let w = 200usize;
        let h = 100usize;
        let mut src = ColorImage::new([w, h], vec![Color32::BLACK; w * h]);
        for y in 0..h {
            for x in 0..w {
                if x < 100 {
                    src.pixels[y * w + x] = Color32::from_rgb(20, 200, 20);
                } else {
                    src.pixels[y * w + x] = Color32::from_rgb(200, 20, 20);
                }
            }
        }

        let front = render_pano_view(
            &src,
            ProjectionMode::DualFisheye,
            PanoCamera::default(),
            DualFisheyeParams::default(),
            [17, 17],
        );
        assert_eq!(front.pixels[8 * 17 + 8], Color32::from_rgb(20, 200, 20));

        let back = render_pano_view(
            &src,
            ProjectionMode::DualFisheye,
            PanoCamera {
                yaw_rad: PI,
                ..PanoCamera::default()
            },
            DualFisheyeParams::default(),
            [17, 17],
        );
        assert_eq!(back.pixels[8 * 17 + 8], Color32::from_rgb(200, 20, 20));

        let swapped = render_pano_view(
            &src,
            ProjectionMode::DualFisheye,
            PanoCamera::default(),
            DualFisheyeParams {
                swap_lenses: true,
                ..DualFisheyeParams::default()
            },
            [17, 17],
        );
        assert_eq!(swapped.pixels[8 * 17 + 8], Color32::from_rgb(200, 20, 20));
    }
}
