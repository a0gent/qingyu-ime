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

    /// Rerank / correct a full-pinyin input using preceding context and fast-track candidates.
    ///
    /// Starts at two syllables whenever non-empty context is available so short
    /// phrases can still benefit from the contextual slow-track pass.
    pub fn rerank_pinyin(
        &self,
        context: &str,
        syllables: &[String],
        fast_candidates: &[String],
    ) -> Option<AiRerankResult> {
        if !self.config.enable_rerank || fast_candidates.is_empty() {
            return None;
        }
        let has_context = !context.trim().is_empty();
        if syllables.len() < 3 && !(syllables.len() >= 2 && has_context) {
            return None;
        }
        let started = Instant::now();
        // Widen the pool so prefix-matched / lower-ranked Viterbi candidates can
        // still be rescued by the LLM using context. Prefer multi-char candidates
        // when typing multi-syllable phrases so single chars don't crowd the pool.
        let mut candidates: Vec<&str> = fast_candidates
            .iter()
            .map(String::as_str)
            .filter(|text| {
                text.chars().all(is_cjk)
                    && (syllables.len() < 2 || text.chars().count() >= 2)
            })
            .take(8)
            .collect();
        if candidates.len() < 2 {
            candidates = fast_candidates
                .iter()
                .map(String::as_str)
                .filter(|text| text.chars().all(is_cjk))
                .take(8)
                .collect();
        }
        if candidates.len() < 2 {
            return None;
        }

        let options = candidates.join("、");
        let context_tail = tail_chars(context, 80);
        let prompt = if has_context {
            format!(
                "你是中文输入法助手。根据上文语境和拼音，从候选中选出最自然、最通顺的一个词语，只输出该词语本身。\n上文：{}\n拼音：{}\n候选：{}\n最合适的词语：",
                context_tail,
                syllables.join(" "),
                options
            )
        } else {
            format!(
                "你是中文输入法助手。根据拼音从候选中选出最常用、最自然的一个中文词语，只输出该词语本身。\n拼音：{}\n候选：{}\n最合适的词语：",
                syllables.join(" "),
                options
            )
        };
        // Constrain generation directly to the exact candidate strings via GBNF
        // so the language model scores the Chinese words themselves instead of
        // arbitrary option numbers (which tiny 0.6B models frequently mis-index).
        let grammar = build_choice_grammar(&candidates);
        let max_chars = candidates
            .iter()
            .map(|c| c.chars().count())
            .max()
            .unwrap_or(4);
        let max_tokens = (max_chars * 3 + 4).min(48);
        let output = self.chat(&prompt, max_tokens, Some(&grammar))?;
        let cleaned = output.trim();
        if !candidates.contains(&cleaned) {
            return None;
        }

        Some(AiRerankResult {
            text: cleaned.to_string(),
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Predict Copilot-style inline ghost text continuation from recent surrounding context.
    pub fn predict_ghost(&self, context: &str) -> Option<AiRerankResult> {
        if !self.config.enable_ghost {
            return None;
        }
        let ctx_tail = tail_chars(context, 120);
        if ctx_tail.chars().count() < 2 {
            return None;
        }
        let started = Instant::now();

        let prompt = format!(
            "你是中文输入法续写助手。根据上文续写最自然的后续内容，只输出 2 到 14 个汉字的续写文字，不要重复上文，不要解释。\n上文：{}",
            ctx_tail
        );
        let output = self.chat(&prompt, 32, None)?;
        let cleaned = ghost_continuation(&output, ctx_tail);
        let len = cleaned.chars().count();
        if !(2..=14).contains(&len) || !cleaned.chars().any(is_cjk) {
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

fn build_choice_grammar(candidates: &[&str]) -> String {
    let alts: Vec<String> = candidates
        .iter()
        .map(|cand| {
            let escaped = cand.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{}\"", escaped)
        })
        .collect();
    format!("root ::= {}", alts.join(" | "))
}

pub fn sanitize_cjk_output(raw: &str) -> String {
    let trimmed = strip_think_tags(raw);
    trimmed
        .trim()
        .trim_matches(|c| matches!(c, '"' | '\'' | '\u{201c}' | '\u{201d}' | '\u{300c}' | '\u{300d}' | '\u{ff1a}' | ':'))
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
    let line = line.trim_matches(|c| {
        matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{300c}' | '\u{300d}' | '\u{ff1a}' | ':')
    });
    let line = strip_repeated_tail(line, context);
    line.trim_start()
        .chars()
        .take(14)
        .collect::<String>()
        .trim_end()
        .to_string()
}

/// Remove any trailing substring of `context` that the model echoed at the
/// start of `line`, so ghost text never repeats the tail of the surrounding text.
fn strip_repeated_tail<'a>(line: &'a str, context: &str) -> &'a str {
    if context.is_empty() {
        return line;
    }
    let ctx_chars: Vec<char> = context.chars().collect();
    let line_chars: Vec<char> = line.chars().collect();
    // Cap the overlap we consider so a long context cannot swallow a legitimate continuation.
    let max = ctx_chars.len().min(line_chars.len()).min(16);
    let mut best = 0usize;
    for len in 1..=max {
        if ctx_chars[ctx_chars.len() - len..] == line_chars[..len] {
            best = len;
        }
    }
    if best == 0 {
        return line;
    }
    match line.char_indices().nth(best) {
        Some((idx, _)) => &line[idx..],
        None => "",
    }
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
            sanitize_cjk_output(" \u{201c}今天天气真好\u{201d}\n解释..."),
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

    #[test]
    fn test_ghost_strips_repeated_context_tail() {
        // The model echoes the last two characters of context before continuing.
        let context = "我想去北京";
        let cleaned = ghost_continuation("北京旅游", context);
        assert_eq!(cleaned, "旅游");

        // No overlap: unchanged.
        assert_eq!(ghost_continuation("天气不错", context), "天气不错");
    }

    #[test]
    fn test_ghost_length_is_capped() {
        let long = "一二三四五六七八九十一二三四五六七八九十";
        assert!(ghost_continuation(long, "").chars().count() <= 14);
    }

    #[test]
    fn test_build_choice_grammar_constrains_exact_candidates() {
        let g = build_choice_grammar(&["不太性", "不太行", "不太星"]);
        assert_eq!(g, r#"root ::= "不太性" | "不太行" | "不太星""#);
    }
}
