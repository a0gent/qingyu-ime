//! 重排 / 续写的业务逻辑。邮箱和 HTTP 两个入口都走这里，共用缓存。

use crate::llm_manager::LlmManager;
use crate::voice::Voice;
use qingyu_core::ai::{tail_chars, MAX_CANDIDATES};
use qingyu_core::{LruCache, Prediction, RerankResult};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONTEXT_CHARS: usize = 160;

type RerankKey = (String, Vec<String>);

/// `None` 结果同样缓存：同一个问题模型答不出来，再问一遍也一样。
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<T> {
    Done { value: Option<T>, cached: bool },
    /// 模型没装、被关掉、还在加载或请求被取消。调用方应直接降级。
    Unavailable,
}

pub struct DownloadStatus {
    pub active: bool,
    pub target: String,
    pub message: String,
}

pub struct Service {
    pub llm: Arc<LlmManager>,
    pub voice: Voice,
    home: std::path::PathBuf,
    download: Arc<Mutex<DownloadStatus>>,
    context: Arc<Mutex<String>>,
    reranks: Mutex<LruCache<RerankKey, Option<RerankResult>>>,
    predictions: Mutex<LruCache<String, Option<Prediction>>>,
    last_latency_ms: AtomicU64,
}

impl Service {
    pub fn new(llm: Arc<LlmManager>, home: std::path::PathBuf) -> Arc<Self> {
        let context = Arc::new(Mutex::new(String::new()));
        let sink = context.clone();
        Arc::new(Self {
            llm,
            voice: Voice::new(home.clone(), move |text| push_context(&sink, text)),
            home,
            download: Arc::new(Mutex::new(DownloadStatus {
                active: false,
                target: String::new(),
                message: String::new(),
            })),
            context,
            reranks: Mutex::new(LruCache::new(256)),
            predictions: Mutex::new(LruCache::new(128)),
            last_latency_ms: AtomicU64::new(0),
        })
    }

    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    pub fn model_presence(&self) -> (bool, bool) {
        let models = self.home.join("models");
        (
            models.join("Qwen3-0.6B-Q4_K_M.gguf").is_file(),
            models.join("LFM2-350M-Q4_0.gguf").is_file(),
        )
    }

    pub fn download_status(&self) -> (bool, String, String) {
        let d = self.download.lock().unwrap();
        (d.active, d.target.clone(), d.message.clone())
    }

    pub fn start_download(&self, target: &str) -> Result<(), &'static str> {
        let files: Vec<(&'static str, std::path::PathBuf)> = match target {
            "smart" => vec![(
                "https://huggingface.co/unsloth/Qwen3-0.6B-GGUF/resolve/main/Qwen3-0.6B-Q4_K_M.gguf",
                self.home.join("models").join("Qwen3-0.6B-Q4_K_M.gguf"),
            )],
            "light" => vec![(
                "https://huggingface.co/LiquidAI/LFM2-350M-GGUF/resolve/main/LFM2-350M-Q4_0.gguf",
                self.home.join("models").join("LFM2-350M-Q4_0.gguf"),
            )],
            "voice" => vec![
                (
                    "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/model.int8.onnx",
                    self.home.join("asr").join("model.int8.onnx"),
                ),
                (
                    "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/tokens.txt",
                    self.home.join("asr").join("tokens.txt"),
                ),
            ],
            _ => return Err("未知的下载目标"),
        };
        {
            let mut d = self.download.lock().unwrap();
            if d.active {
                return Err("已有下载任务正在进行");
            }
            d.active = true;
            d.target = target.to_string();
            d.message = "正在连接...".to_string();
        }
        let state = self.download.clone();
        let target_name = target.to_string();
        std::thread::spawn(move || {
            let res = download_files(&files, &state);
            let mut d = state.lock().unwrap();
            d.active = false;
            d.message = match res {
                Ok(()) => format!("{target_name} 下载完成"),
                Err(e) => format!("下载失败：{e}"),
            };
        });
        Ok(())
    }

    pub fn rerank(
        &self,
        context: &str,
        candidates: &[String],
        wait: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Outcome<RerankResult> {
        let pool = &candidates[..candidates.len().min(MAX_CANDIDATES)];
        let key = (context.to_string(), pool.to_vec());
        if let Some(value) = self.reranks.lock().unwrap().get(&key) {
            return Outcome::Done { value, cached: true };
        }
        if pool.len() < 2 || context.trim().is_empty() {
            return Outcome::Done { value: None, cached: false };
        }
        let Some(client) = self.llm.wait_client(wait, cancelled) else {
            return Outcome::Unavailable;
        };
        let value = client.rerank(context, pool);
        if let Some(r) = &value {
            self.last_latency_ms.store(r.latency_ms, Ordering::Relaxed);
            self.reranks.lock().unwrap().put(key, value.clone());
        }
        Outcome::Done { value, cached: false }
    }

    pub fn predict(&self, context: &str, wait: Duration, cancelled: impl Fn() -> bool) -> Outcome<Prediction> {
        let key = context.to_string();
        if let Some(value) = self.predictions.lock().unwrap().get(&key) {
            return Outcome::Done { value, cached: true };
        }
        let Some(client) = self.llm.wait_client(wait, cancelled) else {
            return Outcome::Unavailable;
        };
        let value = client.predict(context);
        if let Some(p) = &value {
            self.last_latency_ms.store(p.latency_ms, Ordering::Relaxed);
            self.predictions.lock().unwrap().put(key, value.clone());
        }
        Outcome::Done { value, cached: false }
    }

    /// 换模型后旧答案作废。
    pub fn clear_cache(&self) {
        self.reranks.lock().unwrap().clear();
        self.predictions.lock().unwrap().clear();
    }

    pub fn last_latency_ms(&self) -> u64 {
        self.last_latency_ms.load(Ordering::Relaxed)
    }

    pub fn context(&self) -> String {
        self.context.lock().unwrap().clone()
    }

    pub fn set_context(&self, text: &str) {
        *self.context.lock().unwrap() = tail_chars(text, CONTEXT_CHARS).to_string();
    }

    pub fn append_context(&self, text: &str) {
        push_context(&self.context, text);
    }
}

fn push_context(ctx: &Mutex<String>, text: &str) {
    let mut g = ctx.lock().unwrap();
    g.push_str(text);
    *g = tail_chars(&g, CONTEXT_CHARS).to_string();
}

fn download_files(files: &[(&str, std::path::PathBuf)], state: &Mutex<DownloadStatus>) -> Result<(), String> {
    use std::io::{Read, Write};
    for (url, dest) in files {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        state.lock().unwrap().message = format!("正在下载 {name}...");
        let resp = ureq::get(url)
            .timeout(Duration::from_secs(30))
            .call()
            .map_err(|e| e.to_string())?;
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let part = dest.with_extension("part");
        let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut reader = resp.into_reader();
        let mut buf = [0u8; 64 * 1024];
        let mut done: u64 = 0;
        loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            done += n as u64;
            if let Some(pct) = (done * 100).checked_div(total) {
                state.lock().unwrap().message = format!("{name} {pct}% ({} MB)", done / 1_048_576);
            } else {
                state.lock().unwrap().message = format!("{name} 已下载 {} MB", done / 1_048_576);
            }
        }
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        std::fs::rename(&part, dest).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use qingyu_core::ai::RerankResult;

    fn service() -> Arc<Service> {
        let home = crate::paths::test_dir("service");
        Service::new(LlmManager::new(home.clone(), Settings::default()), home)
    }

    #[test]
    fn degrades_without_model() {
        let s = service();
        let c = vec!["实时".to_string(), "事实".to_string()];
        assert_eq!(s.rerank("上文", &c, Duration::ZERO, || false), Outcome::Unavailable);
        assert_eq!(s.predict("今天天气", Duration::ZERO, || false), Outcome::Unavailable);
        assert_eq!(
            s.rerank("上文", &c[..1], Duration::ZERO, || false),
            Outcome::Done { value: None, cached: false }
        );
        assert_eq!(
            s.rerank(" ", &c, Duration::ZERO, || false),
            Outcome::Done { value: None, cached: false },
            "没有上文就不该启动模型"
        );
    }

    #[test]
    fn cache_answers_even_when_model_is_gone() {
        let s = service();
        let c = vec!["实时".to_string(), "事实".to_string()];
        let r = RerankResult { index: 1, text: "事实".into(), latency_ms: 9 };
        s.reranks.lock().unwrap().put(("上文".into(), c.clone()), Some(r.clone()));
        assert_eq!(
            s.rerank("上文", &c, Duration::ZERO, || false),
            Outcome::Done { value: Some(r), cached: true }
        );
        assert_eq!(s.rerank("别的上文", &c, Duration::ZERO, || false), Outcome::Unavailable);
        s.clear_cache();
        assert_eq!(s.rerank("上文", &c, Duration::ZERO, || false), Outcome::Unavailable);
    }

    #[test]
    fn context_is_bounded() {
        let s = service();
        s.append_context(&"字".repeat(500));
        assert_eq!(s.context().chars().count(), CONTEXT_CHARS);
        s.append_context("尾");
        assert!(s.context().ends_with('尾'));
        s.set_context("");
        assert_eq!(s.context(), "");
    }
}
