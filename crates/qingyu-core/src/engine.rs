use std::collections::HashSet;

use crate::dict::Dictionary;
use crate::pinyin::{segment_pinyin_top_k, Segmentation};

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub max_candidates: usize,
    pub max_context_chars: usize,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            max_candidates: 40,
            max_context_chars: 160,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub text: String,
    pub comment: String,
    pub is_ai: bool,
}

#[derive(Debug, Clone)]
pub struct QueryResult {
    pub preedit: String,
    pub syllables: Vec<String>,
    pub candidates: Vec<Candidate>,
    pub total: usize,
}

pub struct ImeEngine {
    pub dict: Dictionary,
    pub config: EngineConfig,
    context: String,
}

impl ImeEngine {
    pub fn new(dict: Dictionary, config: EngineConfig) -> Self {
        Self {
            dict,
            config,
            context: String::new(),
        }
    }

    pub fn context(&self) -> &str {
        &self.context
    }

    pub fn set_context(&mut self, ctx: &str) {
        if !ctx.is_empty() {
            self.context = take_last_chars(ctx, self.config.max_context_chars);
        }
    }

    pub fn append_context(&mut self, text: &str) {
        self.context.push_str(text);
        if self.context.chars().count() > self.config.max_context_chars {
            self.context = take_last_chars(&self.context, self.config.max_context_chars);
        }
    }

    pub fn clear_context(&mut self) {
        self.context.clear();
    }

    /// Ultra-fast (<2ms) pure-CPU Full Pinyin candidate generation.
    pub fn query_fast(&self, raw_pinyin: &str, page: usize, page_size: usize) -> QueryResult {
        let segs: Vec<Segmentation> = segment_pinyin_top_k(raw_pinyin, 3);
        if segs.is_empty() {
            return QueryResult {
                preedit: raw_pinyin.to_string(),
                syllables: vec![],
                candidates: vec![],
                total: 0,
            };
        }

        let primary = &segs[0].syllables;
        let preedit = primary.join("'");
        let mut all_cands: Vec<Candidate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        let mut push_unique = |text: String, comment: String| {
            if !text.is_empty() && seen.insert(text.clone()) {
                all_cands.push(Candidate {
                    text,
                    comment,
                    is_ai: false,
                });
            }
        };

        // 1. Exact phrase matches across top-K segmentations
        for (seg_idx, seg) in segs.iter().enumerate() {
            let key = seg.syllables.join(" ");
            let limit = if seg_idx == 0 { 10 } else { 4 };
            for (word, _) in self.dict.lookup_exact(&key, limit) {
                push_unique(word, String::new());
            }
        }

        // 2. Viterbi full-sentence decoding on primary segmentation (when multi-syllable)
        if primary.len() >= 2 {
            for (sent, _) in self.dict.decode_sentence(primary, 6) {
                push_unique(sent, String::new());
            }
            // Also try second segmentation if present (e.g. "xian" -> "xi an")
            if let Some(alt) = segs.get(1) {
                if alt.syllables.len() >= 2 {
                    for (sent, _) in self.dict.decode_sentence(&alt.syllables, 3) {
                        push_unique(sent, String::new());
                    }
                }
            }
        }

        // 3. Prefix-filtered abbreviation matches (e.g. "nh" -> "你好", "zen m" -> "怎么")
        if primary.len() >= 2
            && primary
                .iter()
                .any(|s| !crate::pinyin::is_valid_syllable(s) || s.len() <= 2)
        {
            for (word, _) in self.dict.lookup_abbrev(primary, 8) {
                push_unique(word, String::new());
            }
        }

        // 4. Prefix phrase matches (leading 2..len-1 syllables) for partial selection
        if primary.len() >= 3 {
            for cut in (2..primary.len()).rev() {
                let sub_key = primary[..cut].join(" ");
                for (word, _) in self.dict.lookup_exact(&sub_key, 3) {
                    push_unique(word, String::new());
                }
            }
        }

        // 5. Leading single character candidates so user can always pick char-by-char
        if let Some(first_syl) = primary.first() {
            let exact_chars = self.dict.lookup_exact(first_syl, 16);
            if !exact_chars.is_empty() {
                for (ch, _) in exact_chars {
                    push_unique(ch, String::new());
                }
            } else {
                for (ch, _) in self.dict.lookup_prefix_char(first_syl, 12) {
                    push_unique(ch, String::new());
                }
            }
        }

        // 5b. Trailing partial-syllable single chars (e.g. last syllable "z" -> 在/这/择/址)
        // so an incomplete final syllable still offers char-by-char choices in
        // addition to the prefix-matched full phrases above.
        if primary.len() >= 2 {
            if let Some(last_syl) = primary.last() {
                if !crate::pinyin::is_valid_syllable(last_syl) {
                    for (ch, _) in self.dict.lookup_prefix_char(last_syl, 12) {
                        push_unique(ch, String::new());
                    }
                }
            }
        }

        // 6. Fallback raw pinyin so user can always commit English/raw text
        push_unique(raw_pinyin.to_string(), "raw".to_string());

        all_cands.truncate(self.config.max_candidates);
        let total = all_cands.len();
        let page_size = page_size.max(1);
        let start = page.saturating_mul(page_size);
        let page_cands = if start < total {
            all_cands[start..(start + page_size).min(total)].to_vec()
        } else {
            vec![]
        };

        QueryResult {
            preedit,
            syllables: primary.clone(),
            candidates: page_cands,
            total,
        }
    }

    pub fn commit(&mut self, raw_pinyin: &str, text: &str) {
        let syls = crate::pinyin::segment_pinyin(raw_pinyin);
        if !syls.is_empty() && syls.len() == text.chars().count() {
            let key = syls.join(" ");
            self.dict.record_commit(&key, text);
        }
        self.append_context(text);
    }
}

fn take_last_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    s.chars().skip(count - max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fast_query_and_commit() {
        let dict = Dictionary::load_fallback();
        let mut engine = ImeEngine::new(dict, EngineConfig::default());
        let res = engine.query_fast("jintiantianqizhenhao", 0, 5);
        assert_eq!(res.preedit, "jin'tian'tian'qi'zhen'hao");
        assert_eq!(res.candidates[0].text, "今天天气真好");

        engine.commit("jintiantianqizhenhao", "今天天气真好");
        assert_eq!(engine.context(), "今天天气真好");
    }

    #[test]
    fn test_ambiguity_xian() {
        let dict = Dictionary::load_fallback();
        let engine = ImeEngine::new(dict, EngineConfig::default());
        let res = engine.query_fast("xian", 0, 10);
        let texts: Vec<&str> = res.candidates.iter().map(|c| c.text.as_str()).collect();
        assert!(texts.contains(&"先"));
        assert!(texts.contains(&"西安"));
    }

    #[test]
    fn test_trailing_partial_syllable_surfaces_full_phrase() {
        let entries = [
            "yu ce xuan ze\t预测选择\t90000",
            "yu ce xuan zhi\t预测选址\t80000",
            "ze\t择\t300000",
            "zhi\t址\t250000",
            "yu\t预\t400000",
            "ce\t测\t350000",
            "xuan\t选\t400000",
            "zai\t在\t500000",
            "zhe\t这\t450000",
        ];
        let dict = Dictionary::from_lines(entries.into_iter().map(String::from));
        let engine = ImeEngine::new(dict, EngineConfig::default());
        let res = engine.query_fast("yucexuanz", 0, 40);
        assert_eq!(res.preedit, "yu'ce'xuan'z");
        let texts: Vec<&str> = res.candidates.iter().map(|c| c.text.as_str()).collect();
        assert!(
            texts.contains(&"预测选择"),
            "expected 预测选择 in fast-track candidates: {:?}",
            texts
        );
        // Single-char fallbacks (在 / 这) must remain available too.
        assert!(texts.contains(&"在"));
        assert!(texts.contains(&"这"));
    }
}
