//! Preferences, kept as JSON next to the sign-in.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// How the library is sorted.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Order {
    Recent,
    Added,
    Name,
    /// Playlists as the user arranged them.
    Own,
}

impl Order {
    pub const ALL: [(Self, &str); 4] = [
        (Self::Recent, "Recently played"),
        (Self::Added, "Recently added"),
        (Self::Name, "A to Z"),
        (Self::Own, "Your own order"),
    ];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub normalise: bool,
    /// Keep playing when the window is closed.
    pub background: bool,
    /// Songs kept on disk at most, in megabytes.
    pub cache_mb: u32,
    pub volume: u16,
    pub device_name: String,
    pub device_id: String,
    pub width: f32,
    pub height: f32,
    pub order: Order,
    /// Fetch new versions of Sotto by itself.
    pub updates: bool,
    /// Where the window was, in pixels of the screens.
    pub place: Option<(i32, i32)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            normalise: true,
            background: true,
            cache_mb: 1000,
            volume: u16::MAX / 2,
            device_name: format!("Sotto ({})", crate::platform::computer()),
            device_id: String::new(),
            width: 1120.0,
            height: 740.0,
            order: Order::Recent,
            updates: true,
            place: None,
        }
    }
}

impl Settings {
    pub fn load(file: &Path) -> Self {
        let mut s: Self = std::fs::read_to_string(file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        // Before 0.2 all computers had the same name, and could not be told apart
        if s.device_name == "Sotto" {
            s.device_name = Self::default().device_name;
        }
        if s.device_id.is_empty() {
            s.device_id = librespot_core::SessionConfig::default().device_id;
            s.save(file);
        }
        s
    }

    pub fn save(&self, file: &Path) {
        // Whole or not at all
        let new = file.with_extension("new");
        if let Ok(json) = serde_json::to_string_pretty(self)
            && std::fs::write(&new, json).is_ok()
        {
            let _ = std::fs::rename(&new, file);
        }
    }

    /// Changes the player only takes at its start.
    pub fn needs_restart(&self, new: &Self) -> bool {
        (self.normalise, self.cache_mb) != (new.normalise, new.cache_mb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_nonsense() {
        let dir = std::env::temp_dir().join(format!("sotto-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        let mut s = Settings::load(&file);
        assert!(!s.device_id.is_empty());
        s.cache_mb = 250;
        s.save(&file);
        assert_eq!(Settings::load(&file), s);
        std::fs::write(&file, "{ nonsense").unwrap();
        assert_eq!(Settings::load(&file).cache_mb, 1000);
        std::fs::write(&file, r#"{"cache_mb": 500}"#).unwrap();
        assert!(Settings::load(&file).normalise);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
