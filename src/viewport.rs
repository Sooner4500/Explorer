use eframe::egui::{Pos2, Rect, Vec2, vec2};

/// Computes the largest centered rectangle inside `canvas` that preserves
/// `image_size`'s aspect ratio without cropping. Upscales small images and
/// downscales oversized images, leaving grey bars above/below or left/right.
pub fn fit_rect(canvas: Rect, image_size: [u32; 2]) -> Rect {
    let img_w = image_size[0] as f32;
    let img_h = image_size[1] as f32;
    if canvas.width() <= 0.0 || canvas.height() <= 0.0 || img_w <= 0.0 || img_h <= 0.0 {
        return Rect::NOTHING;
    }

    let scale = (canvas.width() / img_w).min(canvas.height() / img_h);
    let target_size = vec2(img_w * scale, img_h * scale);
    Rect::from_center_size(canvas.center(), target_size)
}

pub fn display_rect(canvas: Rect, image_size: [u32; 2], zoom: f32, pan: Vec2) -> Rect {
    let base = fit_rect(canvas, image_size);
    if base == Rect::NOTHING {
        return Rect::NOTHING;
    }
    let zoom = zoom.max(1.0);
    Rect::from_center_size(canvas.center() + pan, base.size() * zoom)
}

pub fn zoom_around_cursor(
    canvas: Rect,
    current_zoom: f32,
    current_pan: Vec2,
    zoom_factor: f32,
    cursor_pos: Pos2,
) -> (f32, Vec2) {
    let current_zoom = current_zoom.max(1.0);
    let next_zoom = (current_zoom * zoom_factor).clamp(1.0, 32.0);
    if next_zoom <= 1.0001 {
        return (1.0, Vec2::ZERO);
    }

    let ratio = next_zoom / current_zoom;
    let center = canvas.center();
    let next_pan = current_pan * ratio + (cursor_pos - center) * (1.0 - ratio);
    (next_zoom, next_pan)
}

pub fn clamp_pan(canvas: Rect, image_size: [u32; 2], zoom: f32, pan: Vec2) -> Vec2 {
    if zoom <= 1.0 {
        return Vec2::ZERO;
    }
    let base = fit_rect(canvas, image_size);
    if base == Rect::NOTHING {
        return Vec2::ZERO;
    }
    let scaled = base.size() * zoom;
    let max_x = ((scaled.x - canvas.width()) * 0.5).max(0.0);
    let max_y = ((scaled.y - canvas.height()) * 0.5).max(0.0);
    vec2(pan.x.clamp(-max_x, max_x), pan.y.clamp(-max_y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn fit_rect_upscales_small_wide_image_with_top_bottom_bars() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 1000.0));
        let r = fit_rect(canvas, [200, 100]);
        assert!((r.width() - 1000.0).abs() < 0.01);
        assert!((r.height() - 500.0).abs() < 0.01);
        assert!((r.top() - 250.0).abs() < 0.01);
        assert!((r.bottom() - 750.0).abs() < 0.01);
    }

    #[test]
    fn fit_rect_downscales_tall_image_with_side_bars() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0));
        let r = fit_rect(canvas, [1000, 2000]);
        assert!((r.height() - 800.0).abs() < 0.01);
        assert!((r.width() - 400.0).abs() < 0.01);
        assert!((r.left() - 400.0).abs() < 0.01);
        assert!((r.right() - 800.0).abs() < 0.01);
    }

    #[test]
    fn zoom_around_cursor_keeps_anchor_and_resets_at_one() {
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0));
        let cursor = pos2(700.0, 300.0);
        let (zoom, pan) = zoom_around_cursor(canvas, 1.0, Vec2::ZERO, 2.0, cursor);
        assert!((zoom - 2.0).abs() < 0.001);
        // Offset from center before zoom was (200, -100); after 2x zoom it should be (400, -200),
        // so pan shifts by (-200, +100) to keep cursor over the same pixel.
        assert!((pan.x + 200.0).abs() < 0.01);
        assert!((pan.y - 100.0).abs() < 0.01);

        let (reset_zoom, reset_pan) = zoom_around_cursor(canvas, zoom, pan, 0.25, cursor);
        assert_eq!(reset_zoom, 1.0);
        assert_eq!(reset_pan, Vec2::ZERO);
    }
}
