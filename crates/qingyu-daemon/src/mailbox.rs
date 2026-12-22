//! Lua 邮箱的服务端：轮询请求文件、合并连击、写回结果。
//!
//! 轮询间隔随活跃度变化：正在打字 5 ms，刚停手 25 ms，长时间空闲 120 ms。
//! 每个槽位只保留最新请求，用户连续敲键时中间状态直接丢弃，不会排队。

use crate::paths::{private_dir, write_atomic};
use crate::process::quitting;
use crate::service::{Outcome, Service};
use qingyu_core::mailbox::{Message, MAX_BYTES};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HEARTBEAT: Duration = Duration::from_secs(2);
/// 冷启动时等模型加载多久。期间用户继续打字会产生新请求，旧请求随即作废。
const COLD_START_WAIT: Duration = Duration::from_secs(20);

/// 只留最新一条的单格队列。
struct Latest {
    slot: Mutex<Option<Message>>,
    ready: Condvar,
    newest: AtomicU64,
}

impl Latest {
    fn new() -> Self {
        Self {
            slot: Mutex::new(None),
            ready: Condvar::new(),
            newest: AtomicU64::new(0),
        }
    }

    fn put(&self, msg: Message) {
        self.newest.store(msg.seq, Ordering::SeqCst);
        *self.slot.lock().unwrap() = Some(msg);
        self.ready.notify_one();
    }

    fn take(&self) -> Option<Message> {
        let mut g = self.slot.lock().unwrap();
        while g.is_none() {
            if quitting() {
                return None;
            }
            g = self.ready.wait_timeout(g, Duration::from_millis(500)).unwrap().0;
        }
        g.take()
    }

    fn stale(&self, seq: u64) -> bool {
        quitting() || self.newest.load(Ordering::SeqCst) != seq
    }
}

pub struct Mailbox {
    dir: PathBuf,
    service: Arc<Service>,
}

impl Mailbox {
    pub fn new(home: &Path, service: Arc<Service>) -> std::io::Result<Self> {
        let dir = home.join("ipc");
        private_dir(&dir)?;
        // 清掉上次遗留的请求：否则重启后台会重放旧的语音开关。
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
        Ok(Self { dir, service })
    }

    /// 阻塞运行，直到收到退出信号。
    pub fn run(&self) {
        let rerank = Arc::new(Latest::new());
        let predict = Arc::new(Latest::new());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while let Some(req) = rerank.take() {
                    self.answer_rerank(&req, || rerank.stale(req.seq));
                }
            });
            scope.spawn(|| {
                while let Some(req) = predict.take() {
                    self.answer_predict(&req, || predict.stale(req.seq));
                }
            });
            self.poll(&rerank, &predict);
        });
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }

    fn poll(&self, rerank: &Latest, predict: &Latest) {
        let mut seen = [0u64; 3];
        let mut active = Instant::now() - Duration::from_secs(3600).min(uptime_floor());
        let mut beat: Option<Instant> = None;
        while !quitting() {
            if beat.is_none_or(|t| t.elapsed() >= HEARTBEAT) {
                self.heartbeat();
                beat = Some(Instant::now());
            }
            for (i, name) in ["rerank", "predict", "voice"].iter().enumerate() {
                let Some(msg) = self.read(name).filter(|m| m.seq != seen[i]) else {
                    continue;
                };
                seen[i] = msg.seq;
                active = Instant::now();
                match i {
                    0 => rerank.put(msg),
                    1 => predict.put(msg),
                    _ => {
                        if let Err(e) = self.service.voice.toggle() {
                            crate::log!("[voice] {e}");
                        }
                    }
                }
            }
            std::thread::sleep(match active.elapsed().as_secs() {
                0..=2 => Duration::from_millis(5),
                3..=59 => Duration::from_millis(25),
                _ => Duration::from_millis(120),
            });
        }
    }

    fn heartbeat(&self) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut flags = Vec::new();
        if self.service.llm.available() {
            flags.extend(["rerank", "predict"]);
        }
        if self.service.voice.available() {
            flags.push("voice");
        }
        let _ = write_atomic(&self.dir.join("alive"), format!("{now} {}\n", flags.join(",")).as_bytes());
    }

    fn read(&self, slot: &str) -> Option<Message> {
        let path = self.dir.join(format!("{slot}.req"));
        if std::fs::metadata(&path).ok()?.len() > MAX_BYTES {
            return None;
        }
        Message::decode(&std::fs::read_to_string(path).ok()?)
    }

    fn reply(&self, slot: &str, msg: Message) {
        if let Err(e) = write_atomic(&self.dir.join(format!("{slot}.res")), msg.encode().as_bytes()) {
            crate::log!("[ipc] 写回 {slot} 失败: {e}");
        }
    }

    fn answer_rerank(&self, req: &Message, stale: impl Fn() -> bool) {
        let got = self.service.rerank(
            req.get("ctx").unwrap_or(""),
            &req.all("cand"),
            COLD_START_WAIT,
            &stale,
        );
        if stale() {
            return;
        }
        let mut res = Message::new(req.seq);
        if let Outcome::Done { value: Some(r), .. } = got {
            res = res.with("text", &r.text);
        }
        self.reply("rerank", res);
    }

    fn answer_predict(&self, req: &Message, stale: impl Fn() -> bool) {
        let got = self.service.predict(req.get("ctx").unwrap_or(""), COLD_START_WAIT, &stale);
        if stale() {
            return;
        }
        let mut res = Message::new(req.seq);
        if let Outcome::Done { value: Some(p), .. } = got {
            for text in &p.texts {
                res = res.with("text", text);
            }
        }
        self.reply("predict", res);
    }
}

/// `Instant` 不能早于系统启动时刻，刚开机就减一小时会 panic。
fn uptime_floor() -> Duration {
    let now = Instant::now();
    (0..=12)
        .map(|i| Duration::from_secs(3600 >> i))
        .find(|d| now.checked_sub(*d).is_some())
        .unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm_manager::LlmManager;
    use crate::settings::Settings;

    fn mailbox() -> Mailbox {
        let home = crate::paths::test_dir("mailbox");
        let llm = LlmManager::new(home.clone(), Settings::default());
        Mailbox::new(&home, Service::new(llm, home.clone())).unwrap()
    }

    #[test]
    fn latest_request_wins() {
        let q = Latest::new();
        q.put(Message::new(1));
        q.put(Message::new(2));
        assert!(q.stale(1) && !q.stale(2));
        assert_eq!(q.take().unwrap().seq, 2);
        assert!(q.slot.lock().unwrap().is_none());
    }

    #[test]
    fn stale_requests_are_dropped_on_startup() {
        let home = crate::paths::test_dir("mailbox-stale");
        std::fs::create_dir_all(home.join("ipc")).unwrap();
        std::fs::write(home.join("ipc/voice.req"), Message::new(5).encode()).unwrap();
        let llm = LlmManager::new(home.clone(), Settings::default());
        let mb = Mailbox::new(&home, Service::new(llm, home.clone())).unwrap();
        assert!(mb.read("voice").is_none());
    }

    #[test]
    fn degraded_reply_is_empty_and_flags_reflect_capabilities() {
        let mb = mailbox();
        let req = Message::new(9).with("ctx", "他说的都是").with("cand", "实时").with("cand", "事实");
        mb.answer_rerank(&req, || false);
        let raw = std::fs::read_to_string(mb.dir.join("rerank.res")).unwrap();
        assert_eq!(Message::decode(&raw).unwrap(), Message::new(9));
        mb.heartbeat();
        let alive = std::fs::read_to_string(mb.dir.join("alive")).unwrap();
        let (ts, flags) = alive.trim_end_matches('\n').split_once(' ').unwrap();
        assert!(ts.parse::<u64>().unwrap() > 1_700_000_000);
        assert_eq!(flags, "");
    }

    #[test]
    fn superseded_answers_are_not_written() {
        let mb = mailbox();
        mb.answer_predict(&Message::new(3).with("ctx", "今天"), || true);
        assert!(!mb.dir.join("predict.res").exists());
    }

    #[test]
    fn partial_and_oversized_files_are_ignored() {
        let mb = mailbox();
        let full = Message::new(4).with("ctx", "今天").encode();
        std::fs::write(mb.dir.join("predict.req"), &full[..full.len() - 3]).unwrap();
        assert!(mb.read("predict").is_none());
        std::fs::write(mb.dir.join("predict.req"), "x".repeat(MAX_BYTES as usize + 1)).unwrap();
        assert!(mb.read("predict").is_none());
        std::fs::write(mb.dir.join("predict.req"), &full).unwrap();
        assert_eq!(mb.read("predict").unwrap().seq, 4);
    }

    #[cfg(unix)]
    #[test]
    fn directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&mailbox().dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}
