use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub endpoint: String,
    pub timeout_ms: u64,
    pub enable_rerank: bool,
    pub enable_ghost: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://127.0.0.1:18765".to_string(),
            timeout_ms: 1500,
            enable_rerank: true,
            enable_ghost: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AiRerankResult {
    pub text: String,
    pub latency_ms: u64,
}

#[derive(Serialize)]
struct CompletionReq<'a> {
    prompt: &'a str,
    n_predict: usize,
    temperature: f32,
    top_p: f32,
    repeat_penalty: f32,
    stop: Vec<&'a str>,
    cache_prompt: bool,
}

#[derive(Deserialize)]
struct CompletionResp {
    content: String,
}

pub struct LlmClient {
    config: AiConfig,
    agent: ureq::Agent,
}

impl LlmClient {
    pub fn new(config: AiConfig) -> Self {
        let timeout = Duration::from_millis(config.timeout_ms.max(200));
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(300))
            .timeout_read(timeout)
            .timeout_write(Duration::from_millis(300))
            .build();
        Self { config, agent }
    }

    pub fn is_healthy(&self) -> bool {
        let url = format!("{}/health", self.config.endpoint);
        self.agent
            .get(&url)
            .call()
            .map(|r| r.status() == 200)
            .unwrap_or(false)
    }

    /// Rerank / correct a multi-syllable full-pinyin input using preceding context and fast-track candidates.
    pub fn rerank_pinyin(
        &self,
        context: &str,
        syllables: &[String],
        fast_candidates: &[String],
    ) -> Option<AiRerankResult> {
        if !self.config.enable_rerank || syllables.len() < 3 || fast_candidates.is_empty() {
            return None;
        }
        let started = Instant::now();
        let py_str = syllables.join(" ");
        let cand_list = fast_candidates
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(" / ");
        let ctx_tail = tail_chars(context, 40);

        let prompt = format!(
            "将拼音转为最自然的中文短句，只输出结果，不要解释。\n\
             上文：{ctx}\n\
             拼音：{py}\n\
             参考候选：{cands}\n\
             最佳结果：",
            ctx = if ctx_tail.is_empty() { "无" } else { ctx_tail },
            py = py_str,
            cands = cand_list
        );

        let req = CompletionReq {
            prompt: &prompt,
            n_predict: (syllables.len() * 3).min(32),
            temperature: 0.0,
            top_p: 0.9,
            repeat_penalty: 1.05,
            stop: vec!["\n", "。", " ", "（", "(", "<|"],
            cache_prompt: true,
        };

        let url = format!("{}/completion", self.config.endpoint);
        let resp: CompletionResp = self.agent.post(&url).send_json(&req).ok()?.into_json().ok()?;
        let cleaned = sanitize_cjk_output(&resp.content);

        // Guard: must be non-empty, pure CJK, and match expected syllable length
        let char_len = cleaned.chars().count();
        if char_len == 0 || char_len != syllables.len() {
            return None;
        }
        if !cleaned.chars().all(is_cjk) {
            return None;
        }

        Some(AiRerankResult {
            text: cleaned,
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Predict Copilot-style inline ghost text continuation from recent committed context.
    pub fn predict_ghost(&self, context: &str) -> Option<AiRerankResult> {
        if !self.config.enable_ghost {
            return None;
        }
        let ctx_tail = tail_chars(context, 80);
        if ctx_tail.chars().count() < 2 {
            return None;
        }
        let started = Instant::now();

        let req = CompletionReq {
            prompt: ctx_tail,
            n_predict: 14,
            temperature: 0.15,
            top_p: 0.85,
            repeat_penalty: 1.12,
            stop: vec!["\n", "。", "！", "？", "；", "<|", "```"],
            cache_prompt: true,
        };

        let url = format!("{}/completion", self.config.endpoint);
        let resp: CompletionResp = self.agent.post(&url).send_json(&req).ok()?.into_json().ok()?;
        let cleaned = sanitize_ghost_output(&resp.content);
        let len = cleaned.chars().count();
        if len < 2 || len > 16 {
            return None;
        }

        Some(AiRerankResult {
            text: cleaned,
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub fn tail_chars(s: &str, max_chars: usize) -> &str {
    let count = s.chars().count();
    if count <= max_chars {
        return s;
    }
    let skip = count - max_chars;
    s.char_indices()
        .nth(skip)
        .map(|(idx, _)| &s[idx..])
        .unwrap_or(s)
}

pub fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

pub fn sanitize_cjk_output(raw: &str) -> String {
    let trimmed = strip_think_tags(raw);
    trimmed
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '“' | '”' | '「' | '」' | '：' | ':'))
        .chars()
        .take_while(|&c| is_cjk(c))
        .collect()
}

pub fn sanitize_ghost_output(raw: &str) -> String {
    let trimmed = strip_think_tags(raw);
    let line = trimmed.lines().next().unwrap_or("").trim_start();
    line.chars()
        .take(16)
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn strip_think_tags(raw: &str) -> &str {
    if let Some(end) = raw.find("</think>") {
        &raw[end + "</think>".len()..]
    } else if raw.contains("<think>") {
        ""
    } else {
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitize_outputs() {
        assert_eq!(sanitize_cjk_output(" “今天天气真好”\n解释..."), "今天天气真好");
        assert_eq!(sanitize_cjk_output("<think>hmm</think>你好世界"), "你好世界");
        assert_eq!(sanitize_ghost_output("我觉得可以试试\n第二行"), "我觉得可以试试");
    }
}
