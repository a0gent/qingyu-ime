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
            timeout_ms: 8_000,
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
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    messages: [ChatMessage<'a>; 1],
    max_tokens: usize,
    temperature: f32,
    chat_template_kwargs: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    grammar: Option<&'a str>,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatContent,
}

#[derive(Deserialize)]
struct ChatContent {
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
            .timeout(timeout)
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

    fn chat(&self, prompt: &str, max_tokens: usize, grammar: Option<&str>) -> Option<String> {
        let request = ChatRequest {
            messages: [ChatMessage {
                role: "user",
                content: prompt,
            }],
            max_tokens,
            temperature: 0.0,
            chat_template_kwargs: serde_json::json!({"enable_thinking": false}),
            grammar,
        };
        let url = format!("{}/v1/chat/completions", self.config.endpoint);
        let result = self
            .agent
            .post(&url)
            .send_json(&request)
            .and_then(|response| response.into_json::<ChatResponse>().map_err(Into::into));
        match result {
            Ok(response) => response
                .choices
                .into_iter()
                .next()
                .map(|choice| choice.message.content),
            Err(err) => {
                eprintln!("[llm] chat request failed: {}", err);
                None
            }
        }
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
        let candidates: Vec<_> = fast_candidates
            .iter()
            .filter(|text| text.chars().count() == syllables.len() && text.chars().all(is_cjk))
            .take(5)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let options = candidates
            .iter()
            .enumerate()
            .map(|(i, text)| format!("{}. {}", i + 1, text))
            .collect::<Vec<_>>()
            .join("\n");
        let prompt = format!(
            "根据上文和拼音，选择最自然的中文候选，只回答候选编号。\n上文：{}\n拼音：{}\n{}",
            tail_chars(context, 40),
            syllables.join(" "),
            options
        );
        let grammar = format!("root ::= [{}]", &"12345"[..candidates.len()]);
        let output = self.chat(&prompt, 4, Some(&grammar))?;
        let index = output.trim().parse::<usize>().ok()?.checked_sub(1)?;
        let cleaned = candidates.get(index)?.to_string();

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

        let prompt = format!(
            "接着写完下面的中文，只给出后续几个汉字，不要重复原文，不要解释。\n{}",
            ctx_tail
        );
        let output = self.chat(&prompt, 24, None)?;
        let cleaned = ghost_continuation(&output, ctx_tail);
        let len = cleaned.chars().count();
        if len < 2 || !cleaned.chars().any(is_cjk) {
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
    ghost_continuation(raw, "")
}

fn ghost_continuation(raw: &str, context: &str) -> String {
    let trimmed = strip_think_tags(raw);
    let line = trimmed.trim().lines().next().unwrap_or("");
    let line = line.trim_matches(|c| matches!(c, '"' | '“' | '”' | '「' | '」'));
    line.strip_prefix(context)
        .unwrap_or(line)
        .trim_start()
        .chars()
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
        assert_eq!(
            sanitize_cjk_output(" “今天天气真好”\n解释..."),
            "今天天气真好"
        );
        assert_eq!(
            sanitize_cjk_output("<think>hmm</think>你好世界"),
            "你好世界"
        );
        assert_eq!(
            ghost_continuation("今天天气真好，阳光明媚", "今天天气真好"),
            "，阳光明媚"
        );
        assert_eq!(
            sanitize_ghost_output("我觉得可以试试\n第二行"),
            "我觉得可以试试"
        );
    }
}
