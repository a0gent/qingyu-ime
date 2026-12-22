use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const MAX_CANDIDATES: usize = 8;
const RERANK_CONTEXT: usize = 80;
const PREDICT_CONTEXT: usize = 120;
const MAX_PREDICTION_CHARS: usize = 14;

#[derive(Debug, Clone)]
pub struct AiConfig {
    pub endpoint: String,
    pub api_key: Option<String>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RerankResult {
    /// 选中的候选在请求 `candidates` 中的下标。
    pub index: usize,
    pub text: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prediction {
    /// 从长到短：完整续写，以及第一个标点前的短语。
    pub texts: Vec<String>,
    pub latency_ms: u64,
}

#[derive(Serialize)]
struct CompletionRequest<'a> {
    prompt: &'a str,
    n_predict: usize,
    temperature: f32,
    cache_prompt: bool,
    stop: [&'a str; 1],
    #[serde(skip_serializing_if = "Option::is_none")]
    grammar: Option<&'a str>,
}

#[derive(Deserialize)]
struct CompletionResponse {
    content: String,
    #[serde(default)]
    stop_type: String,
}

pub struct LlmClient {
    config: AiConfig,
    agent: ureq::Agent,
}

impl LlmClient {
    pub fn new(config: AiConfig) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_millis(300))
            .timeout(config.timeout)
            .build();
        Self { config, agent }
    }

    /// 直接让模型往下写，不套聊天模板。
    ///
    /// 小模型做「从列表里选一个」的指令题很差：Qwen3-0.6B 在 32 组同音词 × 3 种乱序上只对 59/96，
    /// 还明显偏爱列表首位；同样的题改成「接着上文写，但只许写出候选之一」对 90/96，且与顺序无关。
    fn complete(&self, prompt: &str, n_predict: usize, grammar: Option<&str>) -> Option<CompletionResponse> {
        let request = CompletionRequest {
            prompt,
            n_predict,
            temperature: 0.0,
            cache_prompt: true,
            stop: ["\n"],
            grammar,
        };
        let mut call = self.agent.post(&format!("{}/completion", self.config.endpoint));
        if let Some(key) = &self.config.api_key {
            call = call.set("Authorization", &format!("Bearer {key}"));
        }
        call.send_json(&request).ok()?.into_json().ok()
    }

    /// 根据上文从候选里选最通顺的一个，只会返回候选之一。
    /// 没有上文时返回 None：此时模型只剩先验，不如词库词频可靠。
    pub fn rerank(&self, context: &str, candidates: &[String]) -> Option<RerankResult> {
        let pool = &candidates[..candidates.len().min(MAX_CANDIDATES)];
        let context = tail_chars(context.trim(), RERANK_CONTEXT);
        if pool.len() < 2 || context.is_empty() {
            return None;
        }
        let started = Instant::now();
        let longest = pool.iter().map(|c| c.chars().count()).max()?;
        let output = self.complete(context, (longest * 3 + 4).min(48), Some(&choice_grammar(pool)))?;
        let index = pool.iter().position(|c| c == output.content.trim())?;
        Some(RerankResult {
            index,
            text: pool[index].clone(),
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// 续写上文。返回 1–2 个候选，从长到短。
    pub fn predict(&self, context: &str) -> Option<Prediction> {
        let context = tail_chars(context.trim(), PREDICT_CONTEXT);
        if context.chars().count() < 2 {
            return None;
        }
        let started = Instant::now();
        let output = self.complete(context, 14, None)?;
        let texts = prediction_variants(&output.content, output.stop_type == "limit");
        (!texts.is_empty()).then(|| Prediction {
            texts,
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub fn tail_chars(s: &str, max: usize) -> &str {
    let count = s.chars().count();
    if count <= max {
        return s;
    }
    s.char_indices()
        .nth(count - max)
        .map_or("", |(idx, _)| &s[idx..])
}

pub fn is_cjk(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}

/// 用 GBNF 把输出限制为候选原文之一：小模型选「编号」经常选错，直接选词可靠得多。
fn choice_grammar(candidates: &[String]) -> String {
    let alts: Vec<String> = candidates
        .iter()
        .map(|c| {
            let mut quoted = String::from("\"");
            for ch in c.chars() {
                match ch {
                    '"' | '\\' => {
                        quoted.push('\\');
                        quoted.push(ch);
                    }
                    '\n' => quoted.push_str("\\n"),
                    '\r' => quoted.push_str("\\r"),
                    ch => quoted.push(ch),
                }
            }
            quoted.push('"');
            quoted
        })
        .collect();
    format!("root ::= {}", alts.join(" | "))
}

fn is_clause_mark(c: char) -> bool {
    matches!(c, '，' | '。' | '！' | '？' | '；' | '：' | '、' | ',' | '.' | '!' | '?' | ';' | ':')
}

/// 把模型的自由续写裁成适合放进候选框的短句。`truncated` 表示模型话没说完就到了长度上限。
fn prediction_variants(raw: &str, truncated: bool) -> Vec<String> {
    let line = raw.trim_start().split(['\n', '<', '\u{fffd}']).next().unwrap_or("");
    let truncated = truncated || line.chars().count() > MAX_PREDICTION_CHARS;
    let mut full: String = line.chars().take(MAX_PREDICTION_CHARS).collect();
    // 开头可能是「，」这类承接标点，裁剪位置要从正文算起。
    let lead = full.len() - full.trim_start_matches(is_clause_mark).len();
    let marks: Vec<(usize, char)> = full[lead..]
        .char_indices()
        .filter(|(_, c)| is_clause_mark(*c))
        .map(|(i, c)| (lead + i, c))
        .collect();
    let sentence_end = marks.iter().find(|(_, c)| matches!(c, '。' | '！' | '？' | '!' | '?'));
    if let Some(&(i, c)) = sentence_end {
        // 问号和感叹号有语气，保留；句号留给用户自己决定。
        full.truncate(if c == '。' { i } else { i + c.len_utf8() });
    } else if let (true, Some(&(i, _))) = (truncated, marks.last()) {
        full.truncate(i);
    }
    let full = full.trim_end().to_string();

    let usable = |s: &str| s.chars().count() >= 2 && s.chars().any(is_cjk);
    let mut out: Vec<String> = Vec::new();
    if usable(&full) {
        if let Some(&(i, _)) = marks.first() {
            let short = full.get(..i).unwrap_or("").to_string();
            if usable(&short) && short != full.trim_end_matches(is_clause_mark) {
                out.push(short);
            }
        }
        out.insert(0, full);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// 只应答一次的假 llama-server，返回收到的请求原文供断言。
    fn fake_llm(content: &str) -> (LlmClient, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let body = serde_json::json!({"content": content, "stop_type": "eos"}).to_string();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = sock.read(&mut chunk).unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let len = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                        .unwrap_or(0);
                    if rest.len() >= len || n == 0 {
                        tx.send(text).unwrap();
                        break;
                    }
                }
            }
            write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let client = LlmClient::new(AiConfig {
            endpoint,
            api_key: Some("k".into()),
            timeout: Duration::from_secs(3),
        });
        (client, rx)
    }

    #[test]
    fn rerank_returns_index_and_sends_grammar() {
        let (llm, rx) = fake_llm("不太行");
        let got = llm.rerank("这个方案", &s(&["不太性", "不太行"])).unwrap();
        assert_eq!((got.index, got.text.as_str()), (1, "不太行"));
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /completion "));
        assert!(req.contains("Authorization: Bearer k"));
        assert!(req.contains(r#"root ::= \"不太性\" | \"不太行\""#));
        assert!(req.contains(r#""prompt":"这个方案""#));
    }

    #[test]
    fn rerank_rejects_hallucinated_choice() {
        let (llm, _rx) = fake_llm("完全无关");
        assert_eq!(llm.rerank("他说的都是", &s(&["实时", "事实"])), None);
    }

    #[test]
    fn unusable_requests_and_dead_server_yield_none() {
        let llm = LlmClient::new(AiConfig {
            endpoint: "http://127.0.0.1:1".into(),
            api_key: None,
            timeout: Duration::from_millis(300),
        });
        assert_eq!(llm.rerank("上文", &s(&["实时"])), None);
        assert_eq!(llm.rerank("", &s(&["实时", "事实"])), None);
        assert_eq!(llm.rerank("上文", &s(&["实时", "事实"])), None);
        assert_eq!(llm.predict("今天天气"), None);
        assert_eq!(llm.predict("今"), None);
    }

    #[test]
    fn predict_offers_full_and_first_clause() {
        let (llm, _rx) = fake_llm("天气真好，适合出门。\n解释");
        assert_eq!(llm.predict("今天").unwrap().texts, ["天气真好，适合出门", "天气真好"]);
    }

    #[test]
    fn predictions_are_trimmed_to_natural_units() {
        let v = |raw: &str, truncated| prediction_variants(raw, truncated);
        assert_eq!(v("吃火锅？我需要准备什么？  作为一位", true), ["吃火锅？"]);
        assert_eq!(v("，我需要在下周前完成，所以需要提前准备材料。", true), ["，我需要在下周前完成"]);
        assert_eq!(v("在尝试过，但可能需要更深入的分析", true), ["在尝试过"]);
        assert_eq!(v("去公园散步", false), ["去公园散步"]);
        assert_eq!(v("2023年", false), ["2023年"]);
        for junk in ["", "，", "OK then", "<think>嗯", "好"] {
            assert!(v(junk, false).is_empty(), "{junk}");
        }
        let long = v("一二三四五六七八九十一二三四五六七八", true);
        assert_eq!(long[0].chars().count(), MAX_PREDICTION_CHARS);
    }

    #[test]
    fn grammar_escapes_specials() {
        assert_eq!(choice_grammar(&s(&["a\"b", "c\\d"])), r#"root ::= "a\"b" | "c\\d""#);
    }

    #[test]
    fn tail_chars_respects_utf8() {
        assert_eq!(tail_chars("今天天气", 2), "天气");
        assert_eq!(tail_chars("ab", 5), "ab");
        assert_eq!(tail_chars("ab", 0), "");
    }
}
