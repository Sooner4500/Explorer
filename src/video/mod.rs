pub mod ffmpeg_backend;

use eframe::egui::ColorImage;
use std::path::Path;
use std::time::Duration;

pub const SPEED_MIN: f32 = 0.25;
pub const SPEED_MAX: f32 = 4.0;
pub const SPEED_CENTER_SNAP: f32 = 0.04;
pub const MIN_AB_SPAN_SECS: f64 = 0.15;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AbLoopState {
    None,
    MarkerA(f64),
    Looping { a: f64, b: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AbLoopTransition {
    DroppedA(f64),
    StartedLoop { a: f64, b: f64 },
    Cleared,
}

impl AbLoopState {
    /// Advances the A -> B -> Clear press-and-hold state machine.
    pub fn press_hold(&mut self, timestamp: f64, duration: f64) -> AbLoopTransition {
        let clamped = if duration > 0.0 {
            timestamp.clamp(0.0, duration)
        } else {
            timestamp.max(0.0)
        };
        match *self {
            Self::None => {
                *self = Self::MarkerA(clamped);
                AbLoopTransition::DroppedA(clamped)
            }
            Self::MarkerA(a) => {
                let mut lo = a.min(clamped);
                let mut hi = a.max(clamped);
                if hi - lo < MIN_AB_SPAN_SECS {
                    if duration > MIN_AB_SPAN_SECS {
                        hi = (lo + MIN_AB_SPAN_SECS).min(duration);
                        lo = (hi - MIN_AB_SPAN_SECS).max(0.0);
                    } else {
                        hi = lo + MIN_AB_SPAN_SECS;
                    }
                }
                *self = Self::Looping { a: lo, b: hi };
                AbLoopTransition::StartedLoop { a: lo, b: hi }
            }
            Self::Looping { .. } => {
                *self = Self::None;
                AbLoopTransition::Cleared
            }
        }
    }

    pub fn clear(&mut self) -> bool {
        let was_active = !matches!(self, Self::None);
        *self = Self::None;
        was_active
    }

    pub fn markers(self) -> (Option<f64>, Option<f64>) {
        match self {
            Self::None => (None, None),
            Self::MarkerA(a) => (Some(a), None),
            Self::Looping { a, b } => (Some(a), Some(b)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlaybackSnapshot {
    pub duration: f64,
    pub position: f64,
    pub paused: bool,
    pub volume: f32,
    pub muted: bool,
    pub speed: f32,
    pub ab_loop: AbLoopState,
    pub loop_at_end: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub status_note: Option<String>,
}

impl Default for PlaybackSnapshot {
    fn default() -> Self {
        Self {
            duration: 0.0,
            position: 0.0,
            paused: false,
            volume: 1.0,
            muted: false,
            speed: 1.0,
            ab_loop: AbLoopState::None,
            loop_at_end: true,
            width: 0,
            height: 0,
            fps: 30.0,
            has_audio: false,
            status_note: None,
        }
    }
}

pub struct VideoPollResult {
    pub frame: Option<ColorImage>,
    pub snapshot: PlaybackSnapshot,
    pub next_repaint_in: Option<Duration>,
}

pub trait VideoBackend {
    fn open(&mut self, path: &Path, start_pos: f64) -> Result<(), String>;
    fn close(&mut self);
    fn set_paused(&mut self, paused: bool);
    fn seek(&mut self, seconds: f64, scrubbing: bool);
    fn set_volume(&mut self, volume: f32);
    fn set_muted(&mut self, muted: bool);
    fn set_speed(&mut self, speed: f32);
    fn set_ab_loop(&mut self, ab_loop: AbLoopState);
    fn set_loop_at_end(&mut self, loop_at_end: bool);
    fn poll(&mut self) -> VideoPollResult;
}

/// Maps a normalized `[0.0, 1.0]` slider ratio logarithmically to `[0.25x, 4.0x]`,
/// with `0.5` centered at `1.0x` and a gentle snap deadband around the center.
pub fn ratio_to_speed(ratio: f32) -> f32 {
    let t = ratio.clamp(0.0, 1.0);
    if (t - 0.5).abs() <= SPEED_CENTER_SNAP {
        return 1.0;
    }
    let exp = -2.0 + 4.0 * t;
    2.0_f32.powf(exp).clamp(SPEED_MIN, SPEED_MAX)
}

/// Maps a playback speed in `[0.25x, 4.0x]` to a normalized `[0.0, 1.0]` slider ratio.
pub fn speed_to_ratio(speed: f32) -> f32 {
    let clamped = speed.clamp(SPEED_MIN, SPEED_MAX);
    ((clamped.log2() + 2.0) / 4.0).clamp(0.0, 1.0)
}

/// Builds an FFmpeg `atempo` filter chain for any playback speed in `[0.25, 4.0]`.
/// Each FFmpeg `atempo` stage only accepts `[0.5, 2.0]`, so extreme speeds are chained.
pub fn build_atempo_filter(speed: f32) -> String {
    let target = f64::from(speed.clamp(SPEED_MIN, SPEED_MAX));
    if (target - 1.0).abs() < 0.005 {
        return String::new();
    }

    let mut stages = Vec::new();
    let mut rem = target;
    while rem > 2.0 {
        stages.push("atempo=2.0".to_owned());
        rem /= 2.0;
    }
    while rem < 0.5 {
        stages.push("atempo=0.5".to_owned());
        rem /= 0.5;
    }
    stages.push(format!("atempo={rem:.4}"));
    stages.join(",")
}

/// Formats seconds as `MM:SS` (or `H:MM:SS` for >= 1 hour).
pub fn format_timestamp(seconds: f64) -> String {
    let total = seconds.max(0.0).floor() as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logarithmic_speed_mapping_and_center_snap() {
        assert!((ratio_to_speed(0.0) - 0.25).abs() < 1e-4);
        assert!((ratio_to_speed(0.5) - 1.0).abs() < 1e-4);
        assert!((ratio_to_speed(0.53) - 1.0).abs() < 1e-4);
        assert!((ratio_to_speed(0.47) - 1.0).abs() < 1e-4);
        assert!((ratio_to_speed(1.0) - 4.0).abs() < 1e-4);

        assert!((speed_to_ratio(0.25) - 0.0).abs() < 1e-4);
        assert!((speed_to_ratio(0.5) - 0.25).abs() < 1e-4);
        assert!((speed_to_ratio(1.0) - 0.5).abs() < 1e-4);
        assert!((speed_to_ratio(2.0) - 0.75).abs() < 1e-4);
        assert!((speed_to_ratio(4.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn atempo_filter_chains_within_ffmpeg_bounds() {
        assert_eq!(build_atempo_filter(1.0), "");
        assert_eq!(build_atempo_filter(1.5), "atempo=1.5000");
        assert_eq!(build_atempo_filter(0.25), "atempo=0.5,atempo=0.5000");
        assert_eq!(build_atempo_filter(4.0), "atempo=2.0,atempo=2.0000");

        for &s in &[0.25_f32, 0.35, 0.5, 0.75, 1.25, 2.0, 3.0, 4.0] {
            let chain = build_atempo_filter(s);
            let mut product = 1.0_f64;
            for part in chain.split(',') {
                let val: f64 = part.strip_prefix("atempo=").unwrap().parse().unwrap();
                assert!((0.5..=2.0).contains(&val), "out of bounds stage: {part}");
                product *= val;
            }
            assert!((product - f64::from(s)).abs() < 0.01);
        }
    }

    #[test]
    fn ab_loop_state_machine_drops_swaps_and_clears() {
        let mut ab = AbLoopState::None;
        assert_eq!(ab.press_hold(30.0, 120.0), AbLoopTransition::DroppedA(30.0));
        assert_eq!(ab.markers(), (Some(30.0), None));

        // Dropping B earlier than A automatically orders [lo, hi]
        assert_eq!(
            ab.press_hold(12.5, 120.0),
            AbLoopTransition::StartedLoop { a: 12.5, b: 30.0 }
        );
        assert_eq!(ab.markers(), (Some(12.5), Some(30.0)));

        // Third hold clears
        assert_eq!(ab.press_hold(20.0, 120.0), AbLoopTransition::Cleared);
        assert_eq!(ab.markers(), (None, None));
    }

    #[test]
    fn timestamp_formatting() {
        assert_eq!(format_timestamp(0.0), "00:00");
        assert_eq!(format_timestamp(65.9), "01:05");
        assert_eq!(format_timestamp(3661.0), "1:01:01");
    }
}
