//! 与 `rime/lua/qingyu_ai.lua` 之间的文件邮箱编解码。
//!
//! ```text
//! QY1<TAB>序号
//! 键<TAB>值        值中的 \ 换行 回车 制表符 需转义
//! END<TAB>序号     首尾序号一致才算完整，读到写了一半的文件会被判为无效
//! ```

pub const MAGIC: &str = "QY1";
/// 正常请求不到 2 KB；超出视为损坏。
pub const MAX_BYTES: u64 = 32 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub seq: u64,
    pub fields: Vec<(String, String)>,
}

impl Message {
    pub fn new(seq: u64) -> Self {
        Self {
            seq,
            fields: Vec::new(),
        }
    }

    pub fn with(mut self, key: &str, value: &str) -> Self {
        self.fields.push((key.to_string(), value.to_string()));
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn all(&self, key: &str) -> Vec<String> {
        self.fields
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .collect()
    }

    pub fn encode(&self) -> String {
        let mut out = format!("{MAGIC}\t{}\n", self.seq);
        for (k, v) in &self.fields {
            out.push_str(k);
            out.push('\t');
            escape_into(&mut out, v);
            out.push('\n');
        }
        out.push_str(&format!("END\t{}\n", self.seq));
        out
    }

    pub fn decode(raw: &str) -> Option<Self> {
        let body = raw.strip_suffix('\n')?;
        let mut lines = body.split('\n');
        let seq: u64 = lines.next()?.strip_prefix(MAGIC)?.strip_prefix('\t')?.parse().ok()?;
        let mut msg = Message::new(seq);
        let mut end = None;
        for line in lines {
            if end.is_some() {
                return None;
            }
            let (k, v) = line.split_once('\t')?;
            if k == "END" {
                end = Some(v.parse::<u64>().ok()?);
            } else {
                msg.fields.push((k.to_string(), unescape(v)));
            }
        }
        (end == Some(seq)).then_some(msg)
    }
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_special_characters() {
        let msg = Message::new(42)
            .with("ctx", "第一行\n第二\t行\\n 反斜杠\r")
            .with("cand", "是")
            .with("cand", "事");
        let back = Message::decode(&msg.encode()).unwrap();
        assert_eq!(back, msg);
        assert_eq!(back.all("cand"), ["是", "事"]);
        assert_eq!(back.get("missing"), None);
    }

    #[test]
    fn rejects_every_truncation() {
        let full = Message::new(7).with("ctx", "今天天气").with("cand", "真好").encode();
        for (cut, _) in full.char_indices() {
            assert!(Message::decode(&full[..cut]).is_none(), "cut at {cut}");
        }
        assert!(Message::decode(&full).is_some());
    }

    #[test]
    fn rejects_mismatched_or_trailing_data() {
        assert!(Message::decode("QY1\t1\nEND\t2\n").is_none());
        assert!(Message::decode("QY1\t1\nEND\t1\nx\ty\n").is_none());
        assert!(Message::decode("QY9\t1\nEND\t1\n").is_none());
        assert!(Message::decode("").is_none());
    }
}
