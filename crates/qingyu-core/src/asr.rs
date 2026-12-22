//! `sherpa-onnx-offline` 输出解析。
//!
//! 识别结果是一行 JSON，但写到哪个流随版本变化：v1.10.40 全部写 **stderr**
//! （与配置、耗时日志混在一起，stdout 为空），较新版本改写 stdout。两路都要找，
//! 而且只认带 `text` 字段的 JSON 行 —— 找不到就返回 None，绝不能把日志当成识别结果打进用户文档。

use serde_json::Value;

pub fn parse_transcript(stdout: &str, stderr: &str) -> Option<String> {
    find_text(stdout)
        .or_else(|| find_text(stderr))
        .map(|t| clean_text(&t))
        .filter(|t| !t.is_empty())
}

fn find_text(stream: &str) -> Option<String> {
    stream.lines().rev().find_map(|line| {
        let line = line.trim();
        if !line.starts_with('{') {
            return None;
        }
        match serde_json::from_str::<Value>(line).ok()?.get("text")? {
            Value::String(s) => Some(s.clone()),
            _ => None,
        }
    })
}

/// 去掉 SenseVoice 的 `<|zh|>` 类控制标记；中文之间的空格去掉，英文单词间保留一个。
pub fn clean_text(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<|") {
        text.push_str(&rest[..start]);
        match rest[start..].find("|>") {
            Some(end) => rest = &rest[start + end + 2..],
            None => {
                rest = "";
            }
        }
    }
    text.push_str(rest);

    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        let glue = match (out.chars().last(), word.chars().next()) {
            (Some(a), Some(b)) => a.is_ascii() && b.is_ascii(),
            _ => false,
        };
        if glue {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // sherpa-onnx v1.10.40 的真实输出形态：全部在 stderr。
    const V1_STDERR: &str = r#"OfflineRecognizerConfig(feat_config=FeatureExtractorConfig(sampling_rate=16000), ...)
Creating recognizer ...
Started
Done!

/tmp/voice.wav
{"lang": "<|zh|>", "emotion": "<|NEUTRAL|>", "event": "<|Speech|>", "text": "开放时间早上9点至下午5点。", "timestamps": [0.72, 0.96], "tokens":["开", "放"], "words": []}
----
num threads: 2
decoding method: greedy_search
Elapsed seconds: 0.093 s
"#;

    #[test]
    fn reads_json_from_stderr_when_stdout_is_empty() {
        assert_eq!(
            parse_transcript("", V1_STDERR).as_deref(),
            Some("开放时间早上9点至下午5点。")
        );
    }

    #[test]
    fn reads_json_from_stdout_of_newer_builds() {
        let out = r#"{"lang": "<|zh|>", "text": "你好世界"}"#;
        assert_eq!(
            parse_transcript(out, "Done!\n/tmp/voice.wav\n----\n").as_deref(),
            Some("你好世界")
        );
    }

    #[test]
    fn never_returns_log_lines_as_text() {
        assert_eq!(parse_transcript("", "Failed to read '/tmp/voice.wav'\nErrors in config!\n"), None);
        assert_eq!(parse_transcript("", r#"{"text": ""}"#), None);
        assert_eq!(parse_transcript("{broken", "{\"other\": 1}"), None);
        assert_eq!(parse_transcript("", ""), None);
    }

    #[test]
    fn cleans_tags_and_spacing() {
        assert_eq!(clean_text("<|zh|><|NEUTRAL|>今天 天气真好"), "今天天气真好");
        assert_eq!(clean_text(" open  the door "), "open the door");
        assert_eq!(clean_text("用 Rust 写"), "用Rust写");
        assert_eq!(clean_text("a < b"), "a < b");
        assert_eq!(clean_text("好<|unclosed"), "好");
    }
}
