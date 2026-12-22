//! llama-server 生命周期。启动在独立线程里做，调用方永远不会因为加载模型而卡住。

use crate::paths::exe_name;
use crate::process;
use crate::settings::{DeviceMode, ModelTier, Settings};
use qingyu_core::{AiConfig, LlmClient};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// 出现在 llama-server 命令行里，用来识别「这是轻语启动的」。
pub const ALIAS: &str = "qingyu-ime-llm";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Gpu,
    Cpu,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Gpu if cfg!(target_os = "macos") => "metal",
            Backend::Gpu => "vulkan",
            Backend::Cpu => "cpu",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Idle,
    Starting,
    Ready(Backend),
    Failed(Instant),
}

struct Inner {
    settings: Settings,
    phase: Phase,
    /// 每次停止 / 换模型都 +1，让仍在加载旧模型的线程知道自己已作废。
    generation: u64,
    child: Option<Child>,
    endpoint: String,
    api_key: String,
    last_used: Instant,
}

pub struct LlmManager {
    home: PathBuf,
    inner: Mutex<Inner>,
    start_timeout: Duration,
    retry_after: Duration,
}

impl LlmManager {
    pub fn new(home: PathBuf, settings: Settings) -> Arc<Self> {
        Self::with_timing(home, settings, Duration::from_secs(20), Duration::from_secs(60))
    }

    fn with_timing(home: PathBuf, settings: Settings, start_timeout: Duration, retry_after: Duration) -> Arc<Self> {
        process::reap_orphan(&home.join("run/llama.pid"));
        Arc::new(Self {
            home,
            inner: Mutex::new(Inner {
                settings,
                phase: Phase::Idle,
                generation: 0,
                child: None,
                endpoint: String::new(),
                api_key: String::new(),
                last_used: Instant::now(),
            }),
            start_timeout,
            retry_after,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        let mut g = self.lock();
        let before = g.settings.clone();
        change(&mut g.settings);
        if g.settings.tier != before.tier || g.settings.device != before.device {
            self.stop_locked(&mut g);
        }
        if g.settings != before {
            if let Err(e) = g.settings.save(&self.home.join("config.json")) {
                crate::log!("[config] 保存失败: {e}");
            }
        }
        g.settings.clone()
    }

    /// 引擎和模型都装好了且没被关掉。没装就让 Lua 端完全静默。
    pub fn available(&self) -> bool {
        let tier = self.lock().settings.tier;
        self.model_path(tier).is_some() && self.server_bin().is_some()
    }

    pub fn status(&self) -> (&'static str, Option<&'static str>) {
        let mut g = self.lock();
        self.refresh(&mut g);
        match g.phase {
            Phase::Idle => ("idle", None),
            Phase::Starting => ("starting", None),
            Phase::Ready(b) => ("ready", Some(b.name())),
            Phase::Failed(_) => ("failed", None),
        }
    }

    pub fn model_name(&self) -> Option<String> {
        let tier = self.lock().settings.tier;
        self.model_path(tier)
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    }

    /// 就绪则返回客户端；没启动就在后台开始启动并立即返回 None。
    pub fn client(self: &Arc<Self>) -> Option<LlmClient> {
        let mut g = self.lock();
        g.last_used = Instant::now();
        self.refresh(&mut g);
        let startable = match g.phase {
            Phase::Ready(_) => {
                return Some(LlmClient::new(AiConfig {
                    endpoint: g.endpoint.clone(),
                    api_key: Some(g.api_key.clone()),
                    timeout: REQUEST_TIMEOUT,
                }))
            }
            Phase::Starting => false,
            Phase::Idle => true,
            Phase::Failed(at) => at.elapsed() >= self.retry_after,
        };
        if startable {
            if let (Some(bin), Some(model)) = (self.server_bin(), self.model_path(g.settings.tier)) {
                g.phase = Phase::Starting;
                let backends = match g.settings.device {
                    DeviceMode::Auto => vec![Backend::Gpu, Backend::Cpu],
                    DeviceMode::Cpu => vec![Backend::Cpu],
                };
                let (me, generation) = (self.clone(), g.generation);
                std::thread::spawn(move || me.start(generation, &bin, &model, &backends));
            }
        }
        None
    }

    /// 等到就绪为止；`cancelled` 返回 true 或无法启动时放弃。
    pub fn wait_client(self: &Arc<Self>, timeout: Duration, cancelled: impl Fn() -> bool) -> Option<LlmClient> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(c) = self.client() {
                return Some(c);
            }
            if self.lock().phase != Phase::Starting || Instant::now() >= deadline || cancelled() {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn stop(&self) {
        let mut g = self.lock();
        self.stop_locked(&mut g);
    }

    pub fn unload_if_idle(&self) {
        let mut g = self.lock();
        let limit = g.settings.idle_unload_secs;
        if limit > 0 && g.child.is_some() && g.last_used.elapsed() >= Duration::from_secs(limit) {
            crate::log!("[llm] 空闲 {limit}s，卸载模型");
            self.stop_locked(&mut g);
        }
    }

    fn stop_locked(&self, g: &mut Inner) {
        g.generation += 1;
        if let Some(mut child) = g.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(self.home.join("run/llama.pid"));
        g.phase = Phase::Idle;
    }

    /// 就绪后子进程意外退出：回到 Idle，下次使用时重新启动。
    fn refresh(&self, g: &mut Inner) {
        if matches!(g.phase, Phase::Ready(_)) {
            let alive = g.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
            if !alive {
                crate::log!("[llm] llama-server 意外退出");
                g.child = None;
                g.phase = Phase::Idle;
            }
        }
    }

    fn start(&self, generation: u64, bin: &Path, model: &Path, backends: &[Backend]) {
        for &backend in backends {
            match self.try_backend(generation, bin, model, backend) {
                Some(true) => return,
                Some(false) => crate::log!("[llm] {} 启动失败", backend.name()),
                None => return, // 已被 stop() 作废
            }
        }
        let mut g = self.lock();
        if g.generation == generation {
            g.phase = Phase::Failed(Instant::now());
        }
    }

    fn try_backend(&self, generation: u64, bin: &Path, model: &Path, backend: Backend) -> Option<bool> {
        let Some(port) = free_port() else { return Some(false) };
        let endpoint = format!("http://127.0.0.1:{port}");
        let api_key = random_key();
        let started = Instant::now();
        {
            let mut g = self.lock();
            if g.generation != generation {
                return None;
            }
            let child = match server_command(bin, model, port, &api_key, backend).spawn() {
                Ok(c) => c,
                Err(e) => {
                    crate::log!("[llm] 无法运行 llama-server: {e}");
                    return Some(false);
                }
            };
            process::adopt(&child);
            let run = self.home.join("run");
            let _ = std::fs::create_dir_all(&run);
            let _ = std::fs::write(run.join("llama.pid"), child.id().to_string());
            g.child = Some(child);
        }
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(500)).build();
        // /props 需要 api key：能通过说明端口上确实是我们启动的那个进程，而不是别的服务。
        let probe = || {
            agent
                .get(&format!("{endpoint}/props"))
                .set("Authorization", &format!("Bearer {api_key}"))
                .call()
                .is_ok()
        };
        loop {
            let ready = probe();
            let mut g = self.lock();
            if g.generation != generation {
                return None;
            }
            let exited = !g.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
            if exited || (!ready && started.elapsed() > self.start_timeout) {
                if let Some(mut c) = g.child.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                return Some(false);
            }
            if ready {
                g.endpoint = endpoint;
                g.api_key = api_key;
                g.phase = Phase::Ready(backend);
                g.last_used = Instant::now();
                crate::log!("[llm] 就绪: {} {}ms", backend.name(), started.elapsed().as_millis());
                return Some(true);
            }
            drop(g);
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    fn server_bin(&self) -> Option<PathBuf> {
        let name = exe_name("llama-server");
        let mut dirs = vec![self.home.join("llama")];
        if cfg!(target_os = "macos") {
            // launchd 的 PATH 不含 Homebrew，显式补上。
            dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        dirs.extend(std::env::var_os("QINGYU_LLAMA_DIR").map(PathBuf::from));
        dirs.into_iter().map(|d| d.join(&name)).find(|p| p.is_file())
    }

    fn model_path(&self, tier: ModelTier) -> Option<PathBuf> {
        let dir = self.home.join("models");
        let wanted = dir.join(tier.filename()?);
        if wanted.is_file() {
            return Some(wanted);
        }
        // 选的档位没下载，就用用户放进来的任意 .gguf
        let mut others: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "gguf"))
            .collect();
        others.sort();
        others.into_iter().next()
    }
}

impl Drop for LlmManager {
    fn drop(&mut self) {
        self.stop();
    }
}

fn server_command(bin: &Path, model: &Path, port: u16, api_key: &str, backend: Backend) -> Command {
    let threads = std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(2, 4));
    let mut cmd = Command::new(bin);
    cmd.arg("-m").arg(model);
    cmd.args(["--host", "127.0.0.1", "--port", &port.to_string()]);
    // 两个槽位：续写在跑时，重排不用排队。
    cmd.args(["-c", "2048", "-np", "2", "-t", &threads.to_string()]);
    cmd.args(["--no-webui", "--alias", ALIAS]);
    match backend {
        Backend::Gpu => cmd.args(["-ngl", "99"]),
        Backend::Cpu => cmd.args(["-ngl", "0", "--device", "none"]),
    };
    // 走环境变量，避免密钥出现在进程列表里。
    cmd.env("LLAMA_API_KEY", api_key);
    if let Some(dir) = bin.parent() {
        cmd.current_dir(dir);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    process::hide_window(&mut cmd);
    cmd
}

fn free_port() -> Option<u16> {
    Some(TcpListener::bind("127.0.0.1:0").ok()?.local_addr().ok()?.port())
}

/// 标准库的 RandomState 由系统随机源播种，拿来生成一次性本地密钥足够，不必引入 rand。
fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..2)
        .map(|_| format!("{:016x}", std::collections::hash_map::RandomState::new().build_hasher().finish()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dir;

    #[test]
    fn command_line_per_backend() {
        let args = |b| {
            server_command(Path::new("/x/llama-server"), Path::new("/m.gguf"), 9, "secret", b)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let (gpu, cpu) = (args(Backend::Gpu), args(Backend::Cpu));
        assert!(gpu.contains("-ngl 99") && !gpu.contains("--device"));
        assert!(cpu.contains("-ngl 0 --device none"));
        assert!(gpu.contains(ALIAS) && !gpu.contains("secret"));
    }

    #[test]
    fn unavailable_without_model_and_when_off() {
        let home = test_dir("llm-none");
        let m = LlmManager::new(home.clone(), Settings::default());
        assert!(!m.available());
        assert!(m.client().is_none());
        assert_eq!(m.status().0, "idle");
        std::fs::create_dir_all(home.join("models")).unwrap();
        std::fs::write(home.join("models/custom.gguf"), "x").unwrap();
        assert_eq!(m.model_name().as_deref(), Some("custom.gguf"));
        m.update_settings(|s| s.tier = ModelTier::Off);
        assert!(!m.available());
        assert_eq!(Settings::load(&home.join("config.json")).tier, ModelTier::Off);
    }

    #[test]
    fn keys_are_unique() {
        assert_ne!(random_key(), random_key());
        assert_eq!(random_key().len(), 32);
    }

    #[cfg(unix)]
    fn fake_home(script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let home = test_dir("llm-fake");
        for d in ["llama", "models"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        std::fs::write(home.join("models/m.gguf"), "x").unwrap();
        let bin = home.join("llama/llama-server");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        home
    }

    #[cfg(unix)]
    #[test]
    fn crashing_server_falls_back_to_cpu_then_backs_off() {
        let home = fake_home("#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/calls\"\nexit 1\n");
        let m = LlmManager::new(home.clone(), Settings::default());
        let t = Instant::now();
        assert!(m.client().is_none());
        assert!(t.elapsed() < Duration::from_millis(500), "启动不能阻塞调用方");
        assert!(m.wait_client(Duration::from_secs(10), || false).is_none());
        assert_eq!(m.status().0, "failed");
        let calls = std::fs::read_to_string(home.join("llama/calls")).unwrap();
        assert_eq!(calls.lines().count(), 2);
        assert!(calls.lines().nth(1).unwrap().contains("--device none"));
        // 冷却期内不反复拉起
        assert!(m.client().is_none());
        assert_eq!(m.status().0, "failed");
    }

    #[cfg(unix)]
    #[test]
    fn stop_while_loading_kills_child() {
        let home = fake_home("#!/bin/sh\nexec sleep 30\n");
        let m = LlmManager::new(home.clone(), Settings::default());
        m.client();
        let pid_file = home.join("run/llama.pid");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !pid_file.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        m.stop();
        assert_eq!(m.status().0, "idle");
        let alive = Command::new("/bin/kill").args(["-0", pid.trim()]).stderr(Stdio::null()).status().unwrap();
        assert!(!alive.success(), "子进程应已结束");
    }

    #[cfg(unix)]
    #[test]
    fn startup_timeout_gives_up() {
        let home = fake_home("#!/bin/sh\nexec sleep 30\n");
        let settings = Settings { device: DeviceMode::Cpu, ..Settings::default() };
        let m = LlmManager::with_timing(home, settings, Duration::from_millis(200), Duration::from_secs(60));
        assert!(m.wait_client(Duration::from_secs(5), || false).is_none());
        assert_eq!(m.status().0, "failed");
    }
}
