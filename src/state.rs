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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppSettings {
    pub sort_order: SortOrder,
    pub wrap_behavior: WrapBehavior,
    pub grey_shade: GreyShade,
    pub scale_filter: ScaleFilter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppState {
    pub settings: AppSettings,
    /// Non-destructive manual clockwise 90-degree rotation count (`1..=3`),
    /// keyed by canonicalized file path string.
    pub manual_rotations: HashMap<String, u8>,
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
        state.settings.sort_order = SortOrder::ModifiedNewest;
        state.settings.wrap_behavior = WrapBehavior::StopAtEnds;
        state.settings.grey_shade = GreyShade::MidGrey;
        state.settings.scale_filter = ScaleFilter::CrispPixels;

        assert_eq!(state.rotate_by(&img, 1), 1);
        assert_eq!(state.rotate_by(&img, 1), 2);
        state.save_to_path(&path).unwrap();

        let loaded = AppState::load_from_path(&path).unwrap();
        assert_eq!(loaded, state);
        assert_eq!(loaded.rotation_for(&img), 2);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn rotating_back_to_zero_removes_entry() {
        let mut state = AppState::default();
        let img = PathBuf::from("/tmp/nonexistent_sample_12345.png");
        assert_eq!(state.rotate_by(&img, 1), 1);
        assert_eq!(state.manual_rotations.len(), 1);
        assert_eq!(state.rotate_by(&img, -1), 0);
        assert!(state.manual_rotations.is_empty());
        assert_eq!(state.rotation_for(&img), 0);
    }
}
