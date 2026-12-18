use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelTier {
    Light, // LFM2-350M-Q4_0.gguf (~209 MB)
    Smart, // Qwen3-0.6B-Q4_K_M.gguf (~378 MB)
    Off,
}

impl ModelTier {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelTier::Light => "light",
            ModelTier::Smart => "smart",
            ModelTier::Off => "off",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "light" | "fast" | "lfm2" => Some(ModelTier::Light),
            "smart" | "qwen" | "qwen3" => Some(ModelTier::Smart),
            "off" | "none" | "disable" => Some(ModelTier::Off),
            _ => None,
        }
    }

    pub fn default_filename(&self) -> Option<&'static str> {
        match self {
            ModelTier::Light => Some("LFM2-350M-Q4_0.gguf"),
            ModelTier::Smart => Some("Qwen3-0.6B-Q4_K_M.gguf"),
            ModelTier::Off => None,
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            ModelTier::Light => "轻量极速 (LFM2-350M Q4)",
            ModelTier::Smart => "主力聪明 (Qwen3-0.6B Q4)",
            ModelTier::Off => "已关闭 (纯快轨 <2ms)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceMode {
    AutoVulkan, // Vulkan GPU with automatic CPU fallback
    CpuOnly,    // Force CPU (-ngl 0 --device none)
}

impl DeviceMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeviceMode::AutoVulkan => "vulkan",
            DeviceMode::CpuOnly => "cpu",
        }
    }

    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "vulkan" | "gpu" | "auto" => Some(DeviceMode::AutoVulkan),
            "cpu" => Some(DeviceMode::CpuOnly),
            _ => None,
        }
    }
}

pub struct LlmManager {
    base_dir: PathBuf,
    port: u16,
    tier: ModelTier,
    enabled: Arc<AtomicBool>,
    device: DeviceMode,
    idle_unload_secs: u64,
    last_used: Instant,
    child: Option<Child>,
    active_device_actual: String,
}

impl LlmManager {
    pub fn new(base_dir: PathBuf, port: u16) -> Self {
        Self {
            base_dir,
            port,
            tier: ModelTier::Smart,
            enabled: Arc::new(AtomicBool::new(true)),
            device: DeviceMode::AutoVulkan,
            idle_unload_secs: 300, // 5 minutes default idle auto-unload
            last_used: Instant::now(),
            child: None,
            active_device_actual: "idle".to_string(),
        }
    }

    pub fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn tier(&self) -> ModelTier {
        self.tier
    }

    pub fn enabled_flag(&self) -> Arc<AtomicBool> {
        self.enabled.clone()
    }

    pub fn device(&self) -> DeviceMode {
        self.device
    }

    pub fn idle_unload_secs(&self) -> u64 {
        self.idle_unload_secs
    }

    pub fn set_idle_unload_secs(&mut self, secs: u64) {
        self.idle_unload_secs = secs;
    }

    pub fn is_running(&mut self) -> bool {
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => return true,
                _ => {
                    self.child = None;
                    self.active_device_actual = "stopped".to_string();
                }
            }
        }
        false
    }

    pub fn touch(&mut self) {
        self.last_used = Instant::now();
    }

    pub fn set_tier(&mut self, tier: ModelTier) {
        if self.tier != tier {
            self.tier = tier;
            self.enabled.store(tier != ModelTier::Off, Ordering::Relaxed);
            self.stop();
        }
    }

    pub fn set_device(&mut self, device: DeviceMode) {
        if self.device != device {
            self.device = device;
            self.stop();
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.active_device_actual = "idle".to_string();
    }

    pub fn check_idle_unload(&mut self) {
        if self.idle_unload_secs == 0 {
            return;
        }
        if self.child.is_some() && self.last_used.elapsed() >= Duration::from_secs(self.idle_unload_secs) {
            eprintln!(
                "[llm] idle for {}s, unloading llama-server to free RAM",
                self.idle_unload_secs
            );
            self.stop();
        }
    }

    fn find_server_bin(&self) -> Option<PathBuf> {
        let candidates = if cfg!(windows) {
            vec![
                self.base_dir.join("llama").join("llama-server.exe"),
                self.base_dir.join("llama-server.exe"),
            ]
        } else {
            vec![
                self.base_dir.join("llama").join("llama-server"),
                self.base_dir.join("llama-server"),
                PathBuf::from("llama-server"),
            ]
        };
        candidates.into_iter().find(|p| p.exists())
    }

    fn find_model_path(&self) -> Option<PathBuf> {
        let fname = self.tier.default_filename()?;
        let p = self.base_dir.join("models").join(fname);
        if p.exists() {
            return Some(p);
        }
        // Fallback: if requested tier isn't present, try any other .gguf in models/
        let models_dir = self.base_dir.join("models");
        if let Ok(entries) = std::fs::read_dir(&models_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("gguf") {
                    return Some(path);
                }
            }
        }
        None
    }

    /// Ensure llama-server is running for the configured model & device.
    /// Automatically falls back from Vulkan to CPU if Vulkan fails to initialize.
    pub fn ensure_started(&mut self) -> bool {
        self.touch();
        if self.tier == ModelTier::Off {
            return false;
        }
        if self.is_running() {
            return true;
        }

        let Some(bin) = self.find_server_bin() else {
            eprintln!("[llm] llama-server binary not found in {:?}", self.base_dir);
            return false;
        };
        let Some(model) = self.find_model_path() else {
            eprintln!("[llm] model file not found for tier {:?}", self.tier);
            return false;
        };

        // Try Vulkan first if AutoVulkan, then fall back to CPU
        if self.device == DeviceMode::AutoVulkan {
            if self.spawn_server(&bin, &model, true) {
                self.active_device_actual = "vulkan".to_string();
                return true;
            }
            eprintln!("[llm] Vulkan startup failed; falling back to CPU mode");
        }

        if self.spawn_server(&bin, &model, false) {
            self.active_device_actual = "cpu".to_string();
            return true;
        }
        false
    }

    fn spawn_server(&mut self, bin: &Path, model: &Path, use_vulkan: bool) -> bool {
        let mut cmd = Command::new(bin);
        cmd.arg("-m")
            .arg(model)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(self.port.to_string())
            .arg("-c")
            .arg("512")
            .arg("-t")
            .arg("4")
            .arg("--no-webui")
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if use_vulkan {
            cmd.arg("-ngl").arg("99");
        } else {
            cmd.arg("-ngl").arg("0").arg("--device").arg("none");
        }

        if let Some(parent) = bin.parent() {
            cmd.current_dir(parent);
        }

        #[cfg(windows)]
        {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let Ok(mut child) = cmd.spawn() else {
            return false;
        };

        // Wait up to 8 seconds for /health == 200
        let health_url = format!("{}/health", self.endpoint());
        let deadline = Instant::now() + Duration::from_secs(8);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_millis(400))
            .build();

        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return false;
            }
            if let Ok(resp) = agent.get(&health_url).call() {
                if resp.status() == 200 {
                    self.child = Some(child);
                    eprintln!(
                        "[llm] llama-server ready ({:?}, vulkan={}) on port {}",
                        model.file_name().unwrap_or_default(),
                        use_vulkan,
                        self.port
                    );
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }

        let _ = child.kill();
        let _ = child.wait();
        false
    }
}

impl Drop for LlmManager {
    fn drop(&mut self) {
        self.stop();
    }
}

pub type SharedLlm = Arc<Mutex<LlmManager>>;
