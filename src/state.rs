use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SortOrder {
    #[default]
    Natural,
    NameAscii,
    ModifiedNewest,
    ModifiedOldest,
}

impl SortOrder {
    pub const ALL: [Self; 4] = [
        Self::Natural,
        Self::NameAscii,
        Self::ModifiedNewest,
        Self::ModifiedOldest,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural (A–Z, 2 before 10)",
            Self::NameAscii => "Name (ASCII)",
            Self::ModifiedNewest => "Modified (Newest First)",
            Self::ModifiedOldest => "Modified (Oldest First)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WrapBehavior {
    #[default]
    WrapAround,
    StopAtEnds,
}

impl WrapBehavior {
    pub fn label(self) -> &'static str {
        match self {
            Self::WrapAround => "Wrap around at folder ends",
            Self::StopAtEnds => "Stop at first / last image",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GreyShade {
    #[default]
    DarkGrey,
    MidGrey,
    Charcoal,
    Custom([u8; 3]),
}

impl GreyShade {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::DarkGrey => [43, 43, 43],
            Self::MidGrey => [128, 128, 128],
            Self::Charcoal => [30, 30, 30],
            Self::Custom(rgb) => rgb,
        }
    }

    pub fn color32(self) -> eframe::egui::Color32 {
        let [r, g, b] = self.rgb();
        eframe::egui::Color32::from_rgb(r, g, b)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DarkGrey => "Dark Grey (#2B2B2B)",
            Self::MidGrey => "Mid Grey (#808080)",
            Self::Charcoal => "Charcoal (#1E1E1E)",
            Self::Custom(_) => "Custom Grey",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScaleFilter {
    #[default]
    Smooth,
    CrispPixels,
}

impl ScaleFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth (Linear)",
            Self::CrispPixels => "Crisp Pixels (Nearest Neighbor)",
        }
    }

    pub fn texture_options(self) -> eframe::egui::TextureOptions {
        match self {
            Self::Smooth => eframe::egui::TextureOptions::LINEAR,
            Self::CrispPixels => eframe::egui::TextureOptions::NEAREST,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProjectionMode {
    #[default]
    Flat2D,
    Equirectangular,
    DualFisheye,
}

impl ProjectionMode {
    pub const ALL: [Self; 3] = [Self::Flat2D, Self::Equirectangular, Self::DualFisheye];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat2D => "2D Flat",
            Self::Equirectangular => "360° Equirectangular",
            Self::DualFisheye => "360° Dual-Fisheye",
        }
    }

    pub fn is_360(self) -> bool {
        !matches!(self, Self::Flat2D)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DualFisheyeParams {
    pub fov_deg: u16,
    pub blend_deg: u8,
    pub yaw_offset_deg: i16,
    pub swap_lenses: bool,
}

impl Default for DualFisheyeParams {
    fn default() -> Self {
        Self {
            fov_deg: 195,
            blend_deg: 8,
            yaw_offset_deg: 0,
            swap_lenses: false,
        }
    }
}

impl DualFisheyeParams {
    pub fn clamped(self) -> Self {
        Self {
            fov_deg: self.fov_deg.clamp(150, 230),
            blend_deg: self.blend_deg.clamp(0, 30),
            yaw_offset_deg: self.yaw_offset_deg.clamp(-180, 180),
            swap_lenses: self.swap_lenses,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum StartupWindowMode {
    Normal,
    Maximized,
    #[default]
    Fullscreen,
}

impl StartupWindowMode {
    pub const ALL: [Self; 3] = [Self::Fullscreen, Self::Maximized, Self::Normal];

    pub fn label(self) -> &'static str {
        match self {
            Self::Fullscreen => "Fullscreen",
            Self::Maximized => "Maximized",
            Self::Normal => "Normal Window",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "AppSettingsDe")]
pub struct AppSettings {
    pub sort_order: SortOrder,
    pub wrap_behavior: WrapBehavior,
    pub grey_shade: GreyShade,
    pub scale_filter: ScaleFilter,
    pub startup_window_mode: StartupWindowMode,
    pub auto_enter_360: bool,
    pub include_videos_in_folder: bool,
    pub external_video_player: String,
    pub video_volume_pct: u8,
    pub video_muted: bool,
    pub video_loop_at_end: bool,
}

impl AppSettings {
    pub fn video_volume(&self) -> f32 {
        f32::from(self.video_volume_pct.min(100)) / 100.0
    }

    pub fn set_video_volume(&mut self, volume: f32) {
        self.video_volume_pct = (volume.clamp(0.0, 1.0) * 100.0).round() as u8;
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            sort_order: SortOrder::default(),
            wrap_behavior: WrapBehavior::default(),
            grey_shade: GreyShade::default(),
            scale_filter: ScaleFilter::default(),
            startup_window_mode: StartupWindowMode::default(),
            auto_enter_360: false,
            include_videos_in_folder: true,
            external_video_player: "vlc".to_owned(),
            video_volume_pct: 100,
            video_muted: false,
            video_loop_at_end: true,
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct AppSettingsDe {
    sort_order: SortOrder,
    wrap_behavior: WrapBehavior,
    grey_shade: GreyShade,
    scale_filter: ScaleFilter,
    startup_window_mode: Option<StartupWindowMode>,
    start_maximized: Option<bool>,
    auto_enter_360: bool,
    include_videos_in_folder: bool,
    external_video_player: String,
    video_volume_pct: u8,
    video_muted: bool,
    video_loop_at_end: bool,
}

impl Default for AppSettingsDe {
    fn default() -> Self {
        let defaults = AppSettings::default();
        Self {
            sort_order: defaults.sort_order,
            wrap_behavior: defaults.wrap_behavior,
            grey_shade: defaults.grey_shade,
            scale_filter: defaults.scale_filter,
            startup_window_mode: None,
            start_maximized: None,
            auto_enter_360: defaults.auto_enter_360,
            include_videos_in_folder: defaults.include_videos_in_folder,
            external_video_player: defaults.external_video_player,
            video_volume_pct: defaults.video_volume_pct,
            video_muted: defaults.video_muted,
            video_loop_at_end: defaults.video_loop_at_end,
        }
    }
}

impl From<AppSettingsDe> for AppSettings {
    fn from(raw: AppSettingsDe) -> Self {
        let startup_window_mode = raw
            .startup_window_mode
            .unwrap_or(match raw.start_maximized {
                Some(true) => StartupWindowMode::Maximized,
                Some(false) => StartupWindowMode::Normal,
                None => StartupWindowMode::Fullscreen,
            });
        Self {
            sort_order: raw.sort_order,
            wrap_behavior: raw.wrap_behavior,
            grey_shade: raw.grey_shade,
            scale_filter: raw.scale_filter,
            startup_window_mode,
            auto_enter_360: raw.auto_enter_360,
            include_videos_in_folder: raw.include_videos_in_folder,
            external_video_player: raw.external_video_player,
            video_volume_pct: raw.video_volume_pct.min(100),
            video_muted: raw.video_muted,
            video_loop_at_end: raw.video_loop_at_end,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppState {
    pub settings: AppSettings,
    /// Non-destructive manual clockwise 90-degree rotation count (`1..=3`),
    /// keyed by canonicalized file path string.
    pub manual_rotations: HashMap<String, u8>,
    /// Optional per-file 360° projection overrides, keyed by canonicalized file path.
    pub projection_overrides: HashMap<String, ProjectionMode>,
    /// Optional per-file dual-fisheye lens calibration overrides.
    pub dual_fisheye_params: HashMap<String, DualFisheyeParams>,
}

impl AppState {
    pub fn default_state_path() -> Option<PathBuf> {
        ProjectDirs::from("com", "sooner4500", "viewalpha")
            .map(|dirs| dirs.config_dir().join("state.json"))
    }

    pub fn load_default() -> Self {
        Self::default_state_path()
            .and_then(|path| Self::load_from_path(&path).ok())
            .unwrap_or_default()
    }

    pub fn load_from_path(path: &Path) -> io::Result<Self> {
        let bytes = fs::read(path)?;
        let mut parsed: Self = serde_json::from_slice(&bytes)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        parsed.manual_rotations.retain(|_, turns| {
            *turns %= 4;
            *turns != 0
        });
        parsed.dual_fisheye_params.retain(|_, params| {
            *params = params.clamped();
            *params != DualFisheyeParams::default()
        });
        if parsed.settings.external_video_player.trim().is_empty() {
            parsed.settings.external_video_player = "vlc".to_owned();
        }
        Ok(parsed)
    }

    pub fn save_default(&self) -> io::Result<()> {
        let Some(path) = Self::default_state_path() else {
            return Ok(());
        };
        self.save_to_path(&path)
    }

    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let tmp_path = path.with_extension("json.tmp");
        fs::write(&tmp_path, json)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn rotation_for(&self, path: &Path) -> u8 {
        let key = canonical_key(path);
        self.manual_rotations
            .get(&key)
            .copied()
            .map(|turns| turns % 4)
            .unwrap_or(0)
    }

    pub fn rotate_by(&mut self, path: &Path, delta_quarter_turns: i8) -> u8 {
        let key = canonical_key(path);
        let current = self.manual_rotations.get(&key).copied().unwrap_or(0) as i8;
        let next = (current + delta_quarter_turns).rem_euclid(4) as u8;
        if next == 0 {
            self.manual_rotations.remove(&key);
        } else {
            self.manual_rotations.insert(key, next);
        }
        next
    }

    pub fn projection_override_for(&self, path: &Path) -> Option<ProjectionMode> {
        let key = canonical_key(path);
        self.projection_overrides.get(&key).copied()
    }

    pub fn set_projection_override(&mut self, path: &Path, mode: Option<ProjectionMode>) {
        let key = canonical_key(path);
        match mode {
            Some(m) => {
                self.projection_overrides.insert(key, m);
            }
            None => {
                self.projection_overrides.remove(&key);
            }
        }
    }

    pub fn dual_fisheye_for(&self, path: &Path) -> DualFisheyeParams {
        let key = canonical_key(path);
        self.dual_fisheye_params
            .get(&key)
            .copied()
            .map(DualFisheyeParams::clamped)
            .unwrap_or_default()
    }

    pub fn set_dual_fisheye(&mut self, path: &Path, params: DualFisheyeParams) {
        let key = canonical_key(path);
        let clamped = params.clamped();
        if clamped == DualFisheyeParams::default() {
            self.dual_fisheye_params.remove(&key);
        } else {
            self.dual_fisheye_params.insert(key, clamped);
        }
    }
}

pub fn canonical_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_state_file(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("viewalpha_state_test_{name}_{nanos}"))
            .join("state.json")
    }

    #[test]
    fn round_trips_settings_and_manual_rotations() {
        let path = temp_state_file("round_trip");
        let img = PathBuf::from("/tmp/example_photo.jpg");

        let mut state = AppState::default();
        assert_eq!(
            state.settings.startup_window_mode,
            StartupWindowMode::Fullscreen
        );
        state.settings.sort_order = SortOrder::ModifiedNewest;
        state.settings.wrap_behavior = WrapBehavior::StopAtEnds;
        state.settings.grey_shade = GreyShade::MidGrey;
        state.settings.scale_filter = ScaleFilter::CrispPixels;
        state.settings.startup_window_mode = StartupWindowMode::Normal;
        state.settings.auto_enter_360 = true;
        state.settings.include_videos_in_folder = false;
        state.settings.external_video_player = "mpv".to_owned();
        state.settings.set_video_volume(0.65);
        state.settings.video_muted = true;
        state.settings.video_loop_at_end = false;

        assert_eq!(state.rotate_by(&img, 1), 1);
        assert_eq!(state.rotate_by(&img, 1), 2);
        state.set_projection_override(&img, Some(ProjectionMode::DualFisheye));
        state.set_dual_fisheye(
            &img,
            DualFisheyeParams {
                fov_deg: 200,
                blend_deg: 10,
                yaw_offset_deg: -15,
                swap_lenses: true,
            },
        );
        state.save_to_path(&path).unwrap();

        let loaded = AppState::load_from_path(&path).unwrap();
        assert_eq!(loaded, state);
        assert_eq!(
            loaded.settings.startup_window_mode,
            StartupWindowMode::Normal
        );
        assert_eq!(loaded.settings.video_volume_pct, 65);
        assert!(loaded.settings.video_muted);
        assert!(!loaded.settings.video_loop_at_end);
        assert_eq!(loaded.rotation_for(&img), 2);
        assert_eq!(
            loaded.projection_override_for(&img),
            Some(ProjectionMode::DualFisheye)
        );
        assert_eq!(loaded.dual_fisheye_for(&img).fov_deg, 200);

        // Verify legacy state.json without startup_window_mode or start_maximized defaults to Fullscreen
        let legacy_path = temp_state_file("legacy");
        fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        fs::write(&legacy_path, br#"{"settings":{"sort_order":"NameAscii"}}"#).unwrap();
        let legacy_loaded = AppState::load_from_path(&legacy_path).unwrap();
        assert_eq!(
            legacy_loaded.settings.startup_window_mode,
            StartupWindowMode::Fullscreen
        );
        assert!(legacy_loaded.settings.include_videos_in_folder);
        assert_eq!(legacy_loaded.settings.external_video_player, "vlc");
        assert_eq!(legacy_loaded.settings.video_volume_pct, 100);
        assert!(!legacy_loaded.settings.video_muted);
        assert!(legacy_loaded.settings.video_loop_at_end);

        // Verify legacy start_maximized booleans migrate cleanly
        let legacy_max: AppState =
            serde_json::from_str(r#"{"settings":{"start_maximized":true}}"#).unwrap();
        assert_eq!(
            legacy_max.settings.startup_window_mode,
            StartupWindowMode::Maximized
        );
        let legacy_normal: AppState =
            serde_json::from_str(r#"{"settings":{"start_maximized":false}}"#).unwrap();
        assert_eq!(
            legacy_normal.settings.startup_window_mode,
            StartupWindowMode::Normal
        );
        let explicit_override: AppState = serde_json::from_str(
            r#"{"settings":{"start_maximized":true,"startup_window_mode":"Fullscreen"}}"#,
        )
        .unwrap();
        assert_eq!(
            explicit_override.settings.startup_window_mode,
            StartupWindowMode::Fullscreen
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
        let _ = fs::remove_dir_all(legacy_path.parent().unwrap());
    }

    #[test]
    fn rotating_back_to_zero_and_default_fisheye_prunes_entries() {
        let mut state = AppState::default();
        let img = PathBuf::from("/tmp/nonexistent_sample_12345.png");
        assert_eq!(state.rotate_by(&img, 1), 1);
        assert_eq!(state.manual_rotations.len(), 1);
        assert_eq!(state.rotate_by(&img, -1), 0);
        assert!(state.manual_rotations.is_empty());
        assert_eq!(state.rotation_for(&img), 0);

        state.set_dual_fisheye(
            &img,
            DualFisheyeParams {
                fov_deg: 210,
                ..DualFisheyeParams::default()
            },
        );
        assert_eq!(state.dual_fisheye_params.len(), 1);
        state.set_dual_fisheye(&img, DualFisheyeParams::default());
        assert!(state.dual_fisheye_params.is_empty());
    }
}
