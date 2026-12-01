use crate::video::{
    AbLoopState, PlaybackSnapshot, format_timestamp, ratio_to_speed, speed_to_ratio,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Frame, Mesh, Order, Pos2, Rect, RichText, Shape, Stroke,
    Vec2, epaint::Vertex,
};
use std::time::{Duration, Instant};

pub const STRIP_TOP_BORDER_PX: f32 = 1.0;
pub const STRIP_COLOR_HEIGHT_PX: f32 = 2.0;
pub const STRIP_TOTAL_HEIGHT_PX: f32 = STRIP_TOP_BORDER_PX + STRIP_COLOR_HEIGHT_PX;
pub const GUTTER_PX: f32 = 2.0;

pub const HOLD_DURATION: Duration = Duration::from_millis(400);
pub const HOLD_MOVE_TOLERANCE_PX: f32 = 6.0;

pub const IDLE_FADE_DELAY_SECS: f32 = 2.5;
pub const IDLE_FADE_DURATION_SECS: f32 = 0.7;
pub const MIN_IDLE_BRIGHTNESS: f32 = 0.18;
pub const STARTUP_READOUT_SECS: f32 = 2.5;
pub const EVENT_READOUT_SECS: f32 = 1.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlZone {
    Canvas,
    Volume,
    Scrub,
    Speed,
}

#[derive(Debug, Clone, Copy)]
pub struct ControlBarLayout {
    pub hit_zone: Rect,
    pub strip_rect: Rect,
    pub top_border_rect: Rect,
    pub volume_bar: Rect,
    pub scrub_bar: Rect,
    pub speed_bar: Rect,
    pub volume_hit: Rect,
    pub scrub_hit: Rect,
    pub speed_hit: Rect,
}

impl ControlBarLayout {
    pub fn compute(canvas: Rect) -> Self {
        let w = canvas.width().max(16.0);
        let h = canvas.height().max(16.0);

        let hit_h = (h * 0.10).max(40.0).min(h * 0.35);
        let hit_top = (canvas.bottom() - hit_h).max(canvas.top());
        let hit_zone = Rect::from_min_max(Pos2::new(canvas.left(), hit_top), canvas.max);

        let strip_top = (canvas.bottom() - STRIP_TOTAL_HEIGHT_PX).max(canvas.top());
        let strip_rect = Rect::from_min_max(Pos2::new(canvas.left(), strip_top), canvas.max);
        let top_border_rect = Rect::from_min_max(
            Pos2::new(canvas.left(), strip_top),
            Pos2::new(
                canvas.right(),
                (strip_top + STRIP_TOP_BORDER_PX).min(canvas.bottom()),
            ),
        );
        let bar_top = top_border_rect.bottom();
        let bar_bottom = canvas.bottom();

        // Left 1/8 = Volume, Center 3/4 = Timeline/Scrub, Right 1/8 = Playback Speed
        let left_end = canvas.left() + w * 0.125;
        let right_start = canvas.left() + w * 0.875;
        let half_gap = (GUTTER_PX * 0.5).min(w * 0.01);

        let volume_bar = Rect::from_min_max(
            Pos2::new(canvas.left(), bar_top),
            Pos2::new((left_end - half_gap).max(canvas.left() + 1.0), bar_bottom),
        );
        let scrub_bar = Rect::from_min_max(
            Pos2::new(left_end + half_gap, bar_top),
            Pos2::new(
                (right_start - half_gap).max(left_end + half_gap + 1.0),
                bar_bottom,
            ),
        );
        let speed_bar = Rect::from_min_max(
            Pos2::new(right_start + half_gap, bar_top),
            Pos2::new(canvas.right(), bar_bottom),
        );

        let volume_hit = Rect::from_min_max(
            Pos2::new(canvas.left(), hit_top),
            Pos2::new(left_end, canvas.bottom()),
        );
        let scrub_hit = Rect::from_min_max(
            Pos2::new(left_end, hit_top),
            Pos2::new(right_start, canvas.bottom()),
        );
        let speed_hit = Rect::from_min_max(
            Pos2::new(right_start, hit_top),
            Pos2::new(canvas.right(), canvas.bottom()),
        );

        Self {
            hit_zone,
            strip_rect,
            top_border_rect,
            volume_bar,
            scrub_bar,
            speed_bar,
            volume_hit,
            scrub_hit,
            speed_hit,
        }
    }

    pub fn zone_at(&self, pos: Pos2) -> ControlZone {
        if !self.hit_zone.contains(pos) {
            return ControlZone::Canvas;
        }
        if pos.x < self.scrub_hit.left() {
            ControlZone::Volume
        } else if pos.x <= self.scrub_hit.right() {
            ControlZone::Scrub
        } else {
            ControlZone::Speed
        }
    }

    pub fn ratio_in_zone(&self, zone: ControlZone, x: f32) -> f32 {
        let rect = match zone {
            ControlZone::Volume => self.volume_bar,
            ControlZone::Scrub => self.scrub_bar,
            ControlZone::Speed => self.speed_bar,
            ControlZone::Canvas => self.scrub_bar,
        };
        let span = rect.width().max(1.0);
        ((x - rect.left()) / span).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone)]
struct ActivePress {
    zone: ControlZone,
    origin: Pos2,
    started_at: Instant,
    moved: bool,
    hold_fired: bool,
    scrubbing: bool,
}

#[derive(Debug, Default)]
pub struct VideoActions {
    pub toggle_pause: bool,
    pub seek: Option<(f64, bool)>,
    pub set_volume: Option<f32>,
    pub toggle_mute: bool,
    pub set_speed: Option<f32>,
    pub reset_speed: bool,
    pub ab_hold_at: Option<f64>,
    pub canvas_consumed: bool,
}

pub struct VideoUiState {
    video_started_at: Instant,
    last_interaction_at: Instant,
    readout_override: Option<(String, Instant)>,
    active_press: Option<ActivePress>,
    last_pointer_down_in_controls: bool,
}

impl Default for VideoUiState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            video_started_at: now,
            last_interaction_at: now,
            readout_override: None,
            active_press: None,
            last_pointer_down_in_controls: false,
        }
    }
}

impl VideoUiState {
    pub fn on_video_opened(&mut self) {
        let now = Instant::now();
        self.video_started_at = now;
        self.last_interaction_at = now;
        self.readout_override = None;
        self.active_press = None;
        self.last_pointer_down_in_controls = false;
    }

    pub fn touch_interaction(&mut self) {
        self.last_interaction_at = Instant::now();
    }

    pub fn show_brief_readout(&mut self, text: impl Into<String>) {
        let now = Instant::now();
        self.last_interaction_at = now;
        self.readout_override = Some((text.into(), now));
    }

    pub fn is_interacting_with_controls(&self) -> bool {
        self.active_press
            .as_ref()
            .is_some_and(|p| p.zone != ControlZone::Canvas)
            || self.last_pointer_down_in_controls
    }

    pub fn is_scrubbing(&self) -> bool {
        self.active_press.as_ref().is_some_and(|p| p.scrubbing)
    }

    pub fn handle_pointer(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        snapshot: &PlaybackSnapshot,
        overlay_open: bool,
        canvas_zoomed: bool,
    ) -> VideoActions {
        let mut actions = VideoActions::default();
        if overlay_open {
            self.active_press = None;
            return actions;
        }

        let layout = ControlBarLayout::compute(canvas);
        let now = Instant::now();

        let (primary_pressed, primary_down, primary_released, interact_pos, double_clicked) = ctx
            .input(|i| {
                (
                    i.pointer.primary_pressed(),
                    i.pointer.primary_down(),
                    i.pointer.primary_released(),
                    i.pointer.interact_pos(),
                    i.pointer
                        .button_double_clicked(egui::PointerButton::Primary),
                )
            });

        if primary_pressed
            && let Some(pos) = interact_pos
            && canvas.contains(pos)
        {
            let zone = layout.zone_at(pos);
            self.last_interaction_at = now;
            self.last_pointer_down_in_controls = zone != ControlZone::Canvas;
            self.active_press = Some(ActivePress {
                zone,
                origin: pos,
                started_at: now,
                moved: false,
                hold_fired: false,
                scrubbing: false,
            });
            if zone != ControlZone::Canvas {
                actions.canvas_consumed = true;
            }
        }

        if let Some(mut press) = self.active_press.take() {
            if press.zone != ControlZone::Canvas {
                actions.canvas_consumed = true;
            }

            if let Some(pos) = interact_pos {
                if !press.moved && pos.distance(press.origin) > HOLD_MOVE_TOLERANCE_PX {
                    press.moved = true;
                }

                // Check press-and-hold threshold when stationary
                if primary_down && !press.moved && !press.hold_fired {
                    let elapsed = now.saturating_duration_since(press.started_at);
                    if elapsed >= HOLD_DURATION {
                        press.hold_fired = true;
                        self.last_interaction_at = now;
                        match press.zone {
                            ControlZone::Canvas => {
                                actions.ab_hold_at = Some(snapshot.position);
                                actions.canvas_consumed = true;
                            }
                            ControlZone::Scrub => {
                                let ratio = layout.ratio_in_zone(ControlZone::Scrub, pos.x);
                                let ts = f64::from(ratio) * snapshot.duration.max(0.0);
                                actions.ab_hold_at = Some(ts);
                            }
                            ControlZone::Volume => {
                                actions.toggle_mute = true;
                            }
                            ControlZone::Speed => {
                                actions.reset_speed = true;
                            }
                        }
                    } else {
                        ctx.request_repaint_after(HOLD_DURATION.saturating_sub(elapsed));
                    }
                }

                // Live drag adjustments in the bottom 10% control zones
                if primary_down && press.moved && !press.hold_fired {
                    self.last_interaction_at = now;
                    match press.zone {
                        ControlZone::Volume => {
                            let ratio = layout.ratio_in_zone(ControlZone::Volume, pos.x);
                            actions.set_volume = Some(ratio);
                        }
                        ControlZone::Scrub => {
                            press.scrubbing = true;
                            let ratio = layout.ratio_in_zone(ControlZone::Scrub, pos.x);
                            let ts = f64::from(ratio) * snapshot.duration.max(0.0);
                            actions.seek = Some((ts, true));
                        }
                        ControlZone::Speed => {
                            let ratio = layout.ratio_in_zone(ControlZone::Speed, pos.x);
                            actions.set_speed = Some(ratio_to_speed(ratio));
                        }
                        ControlZone::Canvas => {}
                    }
                }
            }

            if primary_released || !primary_down {
                let release_pos = interact_pos.unwrap_or(press.origin);
                if !press.hold_fired {
                    match press.zone {
                        ControlZone::Volume => {
                            let ratio = layout.ratio_in_zone(ControlZone::Volume, release_pos.x);
                            actions.set_volume = Some(ratio);
                        }
                        ControlZone::Scrub => {
                            let ratio = layout.ratio_in_zone(ControlZone::Scrub, release_pos.x);
                            let ts = f64::from(ratio) * snapshot.duration.max(0.0);
                            actions.seek = Some((ts, false));
                        }
                        ControlZone::Speed => {
                            let ratio = layout.ratio_in_zone(ControlZone::Speed, release_pos.x);
                            actions.set_speed = Some(ratio_to_speed(ratio));
                        }
                        ControlZone::Canvas => {
                            let _ = canvas_zoomed;
                            // Single click without drag/hold pauses/plays (skip when double-clicking)
                            if !press.moved && !double_clicked {
                                actions.toggle_pause = true;
                            }
                        }
                    }
                } else if press.zone == ControlZone::Canvas {
                    actions.canvas_consumed = true;
                }
                self.last_pointer_down_in_controls = false;
            } else {
                self.active_press = Some(press);
            }
        } else if !primary_down {
            self.last_pointer_down_in_controls = false;
        }

        actions
    }

    pub fn paint(&mut self, ctx: &egui::Context, canvas: Rect, snapshot: &PlaybackSnapshot) {
        let layout = ControlBarLayout::compute(canvas);
        let now = Instant::now();
        let idle_secs = now
            .saturating_duration_since(self.last_interaction_at)
            .as_secs_f32();
        let brightness = fade_brightness(idle_secs);

        // Keep animating smoothly while fading out
        if idle_secs < IDLE_FADE_DELAY_SECS + IDLE_FADE_DURATION_SECS {
            let next = if idle_secs < IDLE_FADE_DELAY_SECS {
                Duration::from_secs_f32((IDLE_FADE_DELAY_SECS - idle_secs).max(0.016))
            } else {
                Duration::from_millis(24)
            };
            ctx.request_repaint_after(next);
        }

        let painter = ctx.layer_painter(egui::LayerId::new(
            Order::Middle,
            egui::Id::unique("viewalpha_video_bar"),
        ));

        // 1px solid black separator line above the control strip
        painter.rect_filled(layout.top_border_rect, 0.0, Color32::BLACK);

        // Solid black backing under gutters so the 3 sections separate crisply
        let color_band = Rect::from_min_max(
            Pos2::new(canvas.left(), layout.top_border_rect.bottom()),
            canvas.max,
        );
        painter.rect_filled(color_band, 0.0, Color32::BLACK);

        let track_grey = fade_toward_black(Color32::from_rgb(62, 62, 62), brightness);

        // --- Left 1/8: Volume / Mute (White) ---
        painter.rect_filled(layout.volume_bar, 0.0, track_grey);
        let vol = snapshot.volume.clamp(0.0, 1.0);
        let vol_x = layout.volume_bar.left() + layout.volume_bar.width() * vol;
        if snapshot.muted {
            // Dim muted bar + faint remembered-level tick
            let muted_fill = fade_toward_black(Color32::from_rgb(95, 95, 95), brightness);
            if vol > 0.005 {
                let r = Rect::from_min_max(
                    layout.volume_bar.min,
                    Pos2::new(vol_x, layout.volume_bar.bottom()),
                );
                painter.rect_filled(r, 0.0, muted_fill);
            }
            let tick_color = fade_toward_black(Color32::from_rgb(175, 175, 175), brightness);
            paint_tick(&painter, layout.volume_bar, vol_x, 1.0, tick_color);
        } else if vol > 0.001 {
            let white = fade_toward_black(Color32::WHITE, brightness);
            let r = Rect::from_min_max(
                layout.volume_bar.min,
                Pos2::new(vol_x, layout.volume_bar.bottom()),
            );
            painter.rect_filled(r, 0.0, white);
        }

        // --- Center 3/4: Video Timeline / Scrub (Red over Dark Grey + Minute Dots + A-B) ---
        painter.rect_filled(layout.scrub_bar, 0.0, track_grey);
        let progress = if snapshot.duration > 0.0 {
            (snapshot.position / snapshot.duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let progress_x = layout.scrub_bar.left() + layout.scrub_bar.width() * progress;
        let red = fade_toward_black(Color32::from_rgb(229, 57, 53), brightness);
        if progress > 0.0 {
            let r = Rect::from_min_max(
                layout.scrub_bar.min,
                Pos2::new(progress_x, layout.scrub_bar.bottom()),
            );
            painter.rect_filled(r, 0.0, red);
        }

        // Slightly darker pixel dot at every minute mark (auto-stepping only on very long clips)
        if snapshot.duration > 60.0 {
            let (_, dot_ratios) = minute_dot_positions(snapshot.duration, layout.scrub_bar.width());
            let dark_red = darken_color(red, 0.58);
            let dark_grey = darken_color(track_grey, 0.52);
            for t in dot_ratios {
                let x = (layout.scrub_bar.left() + layout.scrub_bar.width() * t).round();
                let dot_color = if x <= progress_x { dark_red } else { dark_grey };
                paint_tick(&painter, layout.scrub_bar, x, 1.0, dot_color);
            }
        }

        // A / B loop markers
        if snapshot.duration > 0.0 {
            match snapshot.ab_loop {
                AbLoopState::None => {}
                AbLoopState::MarkerA(a) => {
                    let ax = layout.scrub_bar.left()
                        + layout.scrub_bar.width()
                            * ((a / snapshot.duration).clamp(0.0, 1.0) as f32);
                    let marker = fade_toward_black(Color32::from_rgb(255, 224, 102), brightness);
                    paint_tick(&painter, layout.scrub_bar, ax, 2.0, marker);
                }
                AbLoopState::Looping { a, b } => {
                    let ax = layout.scrub_bar.left()
                        + layout.scrub_bar.width()
                            * ((a / snapshot.duration).clamp(0.0, 1.0) as f32);
                    let bx = layout.scrub_bar.left()
                        + layout.scrub_bar.width()
                            * ((b / snapshot.duration).clamp(0.0, 1.0) as f32);
                    let span_rect = Rect::from_min_max(
                        Pos2::new(ax, layout.scrub_bar.top()),
                        Pos2::new(bx.max(ax + 1.0), layout.scrub_bar.bottom()),
                    );
                    let loop_tint = fade_toward_black(Color32::from_rgb(255, 213, 79), brightness);
                    painter.rect_filled(
                        span_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(
                            loop_tint.r(),
                            loop_tint.g(),
                            loop_tint.b(),
                            70,
                        ),
                    );
                    let marker = fade_toward_black(Color32::from_rgb(255, 238, 128), brightness);
                    paint_tick(&painter, layout.scrub_bar, ax, 2.0, marker);
                    paint_tick(&painter, layout.scrub_bar, bx, 2.0, marker);
                }
            }
        }

        // --- Right 1/8: Playback Speed (Orange -> Green -> Blue gradient, 1.0x centered) ---
        let orange = fade_toward_black(Color32::from_rgb(255, 140, 0), brightness);
        let green = fade_toward_black(Color32::from_rgb(46, 204, 113), brightness);
        let blue = fade_toward_black(Color32::from_rgb(41, 128, 185), brightness);
        paint_horizontal_three_stop_gradient(&painter, layout.speed_bar, orange, green, blue);

        // Subtle center 1.0x notch + bright current-speed indicator pip
        let center_x = layout.speed_bar.center().x;
        let center_notch = darken_color(green, 0.55);
        paint_tick(&painter, layout.speed_bar, center_x, 1.0, center_notch);

        let speed_t = speed_to_ratio(snapshot.speed);
        let speed_x = layout.speed_bar.left() + layout.speed_bar.width() * speed_t;
        let speed_pip = fade_toward_black(Color32::WHITE, brightness);
        paint_tick(&painter, layout.speed_bar, speed_x, 2.0, speed_pip);

        // --- Unobtrusive Readout Pill (first ~2.5s of playback, active control drag, or brief event) ---
        let startup_elapsed = now
            .saturating_duration_since(self.video_started_at)
            .as_secs_f32();
        let show_startup = startup_elapsed < STARTUP_READOUT_SECS;
        let show_active = self
            .active_press
            .as_ref()
            .is_some_and(|p| p.zone != ControlZone::Canvas && (p.moved || p.hold_fired));
        let event_text = self.readout_override.as_ref().and_then(|(msg, at)| {
            if at.elapsed().as_secs_f32() < EVENT_READOUT_SECS {
                Some(msg.clone())
            } else {
                None
            }
        });
        if event_text.is_none() {
            self.readout_override = None;
        }

        if show_startup || show_active || event_text.is_some() {
            if show_startup {
                let rem = (STARTUP_READOUT_SECS - startup_elapsed).max(0.05);
                ctx.request_repaint_after(Duration::from_secs_f32(rem.min(0.25)));
            }
            if let Some((_, at)) = &self.readout_override {
                let rem = (EVENT_READOUT_SECS - at.elapsed().as_secs_f32()).max(0.05);
                ctx.request_repaint_after(Duration::from_secs_f32(rem.min(0.25)));
            }

            let text = build_readout_text(snapshot, event_text.as_deref());
            egui::Area::new(egui::Id::unique("viewalpha_video_readout"))
                .anchor(
                    Align2::CENTER_BOTTOM,
                    Vec2::new(0.0, -(STRIP_TOTAL_HEIGHT_PX + 12.0)),
                )
                .order(Order::Foreground)
                .interactable(false)
                .show(ctx, |ui| {
                    Frame::NONE
                        .fill(Color32::from_black_alpha(185))
                        .stroke(Stroke::new(1.0, Color32::from_white_alpha(38)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(10, 4))
                        .show(ui, |ui| {
                            ui.label(RichText::new(text).color(Color32::WHITE).size(12.0));
                        });
                });
        }
    }
}

fn build_readout_text(snapshot: &PlaybackSnapshot, event: Option<&str>) -> String {
    let time_part = format!(
        "{} / {}",
        format_timestamp(snapshot.position),
        format_timestamp(snapshot.duration)
    );
    let vol_part = if snapshot.muted {
        "Muted".to_owned()
    } else {
        format!(
            "{}%",
            (snapshot.volume.clamp(0.0, 1.0) * 100.0).round() as u32
        )
    };
    let speed_part = format!("{:.2}x", snapshot.speed);
    let loop_part = match snapshot.ab_loop {
        AbLoopState::None => None,
        AbLoopState::MarkerA(a) => Some(format!("A {}", format_timestamp(a))),
        AbLoopState::Looping { a, b } => Some(format!(
            "A–B {}–{}",
            format_timestamp(a),
            format_timestamp(b)
        )),
    };

    let mut parts = vec![time_part, vol_part, speed_part];
    if let Some(lp) = loop_part {
        parts.push(lp);
    }
    if snapshot.paused {
        parts.push("Paused".to_owned());
    }
    if let Some(ev) = event {
        parts.push(ev.to_owned());
    }
    parts.join("  ·  ")
}

/// Computes brightness multiplier in `[MIN_IDLE_BRIGHTNESS, 1.0]` as a function of idle time.
/// Never drops to `0.0` so the thin lines fade softly toward black without becoming invisible.
pub fn fade_brightness(idle_secs: f32) -> f32 {
    if idle_secs <= IDLE_FADE_DELAY_SECS {
        return 1.0;
    }
    let t = ((idle_secs - IDLE_FADE_DELAY_SECS) / IDLE_FADE_DURATION_SECS).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    1.0 - smooth * (1.0 - MIN_IDLE_BRIGHTNESS)
}

pub fn fade_toward_black(color: Color32, brightness: f32) -> Color32 {
    let b = brightness.clamp(0.0, 1.0);
    Color32::from_rgb(
        (f32::from(color.r()) * b).round() as u8,
        (f32::from(color.g()) * b).round() as u8,
        (f32::from(color.b()) * b).round() as u8,
    )
}

fn darken_color(color: Color32, factor: f32) -> Color32 {
    fade_toward_black(color, factor)
}

/// Returns `(interval_secs, normalized_positions)` for slightly darker timeline scale dots.
/// Uses 1-minute (`60s`) dots whenever spacing is >= 3px, stepping up cleanly on very long videos.
pub fn minute_dot_positions(duration_secs: f64, track_width_px: f32) -> (f64, Vec<f32>) {
    if duration_secs <= 60.0 || track_width_px <= 4.0 {
        return (60.0, Vec::new());
    }

    const CANDIDATE_INTERVALS: [f64; 5] = [60.0, 300.0, 600.0, 1800.0, 3600.0];
    let width = f64::from(track_width_px);
    let interval = CANDIDATE_INTERVALS
        .iter()
        .copied()
        .find(|&step| (step / duration_secs) * width >= 3.0)
        .unwrap_or(3600.0);

    let mut positions = Vec::new();
    let mut t_secs = interval;
    while t_secs < duration_secs - 0.5 {
        positions.push((t_secs / duration_secs) as f32);
        t_secs += interval;
    }
    (interval, positions)
}

fn paint_tick(painter: &egui::Painter, bar: Rect, x: f32, width: f32, color: Color32) {
    let half = width * 0.5;
    let min_x = (x - half).clamp(bar.left(), (bar.right() - width).max(bar.left()));
    let max_x = (min_x + width).min(bar.right());
    let rect = Rect::from_min_max(Pos2::new(min_x, bar.top()), Pos2::new(max_x, bar.bottom()));
    painter.rect_filled(rect, 0.0, color);
}

fn paint_horizontal_three_stop_gradient(
    painter: &egui::Painter,
    rect: Rect,
    left: Color32,
    mid: Color32,
    right: Color32,
) {
    let mid_x = rect.center().x;
    let mut mesh = Mesh::default();
    let uv = Pos2::ZERO;
    let push_v = |mesh: &mut Mesh, pos: Pos2, color: Color32| {
        let idx = mesh.vertices.len() as u32;
        mesh.vertices.push(Vertex { pos, uv, color });
        idx
    };

    let tl = push_v(&mut mesh, Pos2::new(rect.left(), rect.top()), left);
    let bl = push_v(&mut mesh, Pos2::new(rect.left(), rect.bottom()), left);
    let tm = push_v(&mut mesh, Pos2::new(mid_x, rect.top()), mid);
    let bm = push_v(&mut mesh, Pos2::new(mid_x, rect.bottom()), mid);
    let tr = push_v(&mut mesh, Pos2::new(rect.right(), rect.top()), right);
    let br = push_v(&mut mesh, Pos2::new(rect.right(), rect.bottom()), right);

    mesh.indices.extend_from_slice(&[
        tl, tm, bm, tl, bm, bl, // Orange -> Green
        tm, tr, br, tm, br, bm, // Green -> Blue
    ]);
    painter.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_bar_splits_into_1_8_volume_3_4_scrub_1_8_speed_and_bottom_10_pct() {
        let canvas = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        let layout = ControlBarLayout::compute(canvas);

        assert!((layout.strip_rect.height() - STRIP_TOTAL_HEIGHT_PX).abs() < 1e-3);
        assert!((layout.hit_zone.height() - 90.0).abs() < 1e-3);
        assert!((layout.volume_hit.width() - 200.0).abs() < 1e-3);
        assert!((layout.scrub_hit.width() - 1200.0).abs() < 1e-3);
        assert!((layout.speed_hit.width() - 200.0).abs() < 1e-3);

        assert_eq!(layout.zone_at(Pos2::new(800.0, 400.0)), ControlZone::Canvas);
        assert_eq!(layout.zone_at(Pos2::new(50.0, 850.0)), ControlZone::Volume);
        assert_eq!(layout.zone_at(Pos2::new(800.0, 850.0)), ControlZone::Scrub);
        assert_eq!(layout.zone_at(Pos2::new(1500.0, 850.0)), ControlZone::Speed);
    }

    #[test]
    fn minute_dots_distinguish_2_min_vs_2_hr_and_step_up_on_extreme_lengths() {
        // 2-minute video -> 1 dot right in the center (60s)
        let (step_2m, dots_2m) = minute_dot_positions(120.0, 1440.0);
        assert_eq!(step_2m, 60.0);
        assert_eq!(dots_2m.len(), 1);
        assert!((dots_2m[0] - 0.5).abs() < 1e-4);

        // 2-hour video on 1440px track -> 119 crisp 1-minute dots (~12px apart)
        let (step_2h, dots_2h) = minute_dot_positions(7200.0, 1440.0);
        assert_eq!(step_2h, 60.0);
        assert_eq!(dots_2h.len(), 119);

        // 20-hour video on narrow 600px track -> steps up from 1m so dots never merge
        let (step_20h, dots_20h) = minute_dot_positions(72_000.0, 600.0);
        assert!(step_20h > 60.0);
        assert!(!dots_20h.is_empty());
        assert!((step_20h / 72_000.0) * 600.0 >= 3.0);

        // Sub-1-minute clip -> no minute dots
        let (_, dots_short) = minute_dot_positions(45.0, 1440.0);
        assert!(dots_short.is_empty());
    }

    #[test]
    fn auto_fade_dims_toward_black_without_becoming_invisible() {
        assert!((fade_brightness(0.0) - 1.0).abs() < 1e-4);
        assert!((fade_brightness(2.5) - 1.0).abs() < 1e-4);
        let mid = fade_brightness(2.85);
        assert!(mid > MIN_IDLE_BRIGHTNESS && mid < 1.0);
        let settled = fade_brightness(10.0);
        assert!((settled - MIN_IDLE_BRIGHTNESS).abs() < 1e-4);
        assert!(settled > 0.1);
    }
}
