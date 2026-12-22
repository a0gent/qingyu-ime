use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelTier {
    /// LFM2-350M-Q4_0，约 209 MB
    Light,
    /// Qwen3-0.6B-Q4_K_M，约 378 MB
    Smart,
    Off,
}

impl ModelTier {
    pub fn filename(self) -> Option<&'static str> {
        match self {
            ModelTier::Light => Some("LFM2-350M-Q4_0.gguf"),
            ModelTier::Smart => Some("Qwen3-0.6B-Q4_K_M.gguf"),
            ModelTier::Off => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceMode {
    /// GPU 优先（Windows Vulkan / macOS Metal），起不来自动退回 CPU
    Auto,
    Cpu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub tier: ModelTier,
    pub device: DeviceMode,
    /// 空闲多少秒后卸载模型；0 = 常驻
    pub idle_unload_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            tier: ModelTier::Smart,
            device: DeviceMode::Auto,
            idle_unload_secs: 300,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::paths::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let path = crate::paths::test_dir("settings").join("config.json");
        assert_eq!(Settings::load(&path), Settings::default());
        let s = Settings {
            tier: ModelTier::Light,
            device: DeviceMode::Cpu,
            idle_unload_secs: 0,
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        std::fs::write(&path, r#"{"tier":"off"}"#).unwrap();
        assert_eq!(Settings::load(&path).tier, ModelTier::Off);
        assert_eq!(Settings::load(&path).idle_unload_secs, 300);
        std::fs::write(&path, "坏掉的配置").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }
}
