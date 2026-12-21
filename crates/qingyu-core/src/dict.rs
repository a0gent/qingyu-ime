use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct DictEntry {
    pub word: String,
    pub freq: u64,
}

#[derive(Debug, Clone)]
struct AbbrevEntry {
    word: String,
    pinyin: String,
    freq: u64,
}

/// Fast in-memory Chinese Full Pinyin dictionary with exact, abbreviation, prefix,
/// Viterbi sentence decoding, and online user-frequency learning.
pub struct Dictionary {
    /// Exact space-separated pinyin -> sorted entries (desc freq)
    exact: HashMap<String, Vec<DictEntry>>,
    /// Initial-letter key (e.g. "n h") -> top frequent multi-char entries (with full pinyin for prefix filtering)
    abbrev: HashMap<String, Vec<AbbrevEntry>>,
    /// Single-syllable prefix (e.g. "zh", "j") -> top frequent single chars
    prefix_char: HashMap<String, Vec<DictEntry>>,
    /// Multi-char phrase keyed by pinyin where only the LAST syllable is truncated
    /// to a prefix (e.g. "yu ce xuan z" -> ["预测选择" (ze), "预测选址" (zhi)]).
    suffix_prefix: HashMap<String, Vec<DictEntry>>,
    /// User-learned boost table: (pinyin_space_sep, word) -> extra boost count
    user_boost: HashMap<(String, String), u64>,
    max_word_len: usize,
    log_total_freq: f64,
}

const FALLBACK_DICT: &str = "\
ni\t你\t500000
hao\t好\t450000
ni hao\t你好\t300000
wo\t我\t600000
men\t们\t300000
wo men\t我们\t250000
jin\t今\t100000
tian\t天\t250000
jin tian\t今天\t200000
qi\t气\t120000
tian qi\t天气\t180000
zhen\t真\t150000
zhen hao\t真好\t90000
zhong\t中\t300000
guo\t国\t280000
zhong guo\t中国\t260000
shu\t输\t80000
ru\t入\t110000
fa\t法\t140000
shu ru fa\t输入法\t120000
ce\t测\t90000
shi\t试\t110000
ce shi\t测试\t150000
xi\t西\t120000
an\t安\t130000
xi an\t西安\t140000
xian\t先\t150000
xian\t现\t145000
";

impl Dictionary {
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, std::io::Error> {
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        Ok(Self::from_lines(reader.lines().map_while(Result::ok)))
    }

    pub fn load_fallback() -> Self {
        Self::from_lines(FALLBACK_DICT.lines().map(String::from))
    }

    pub fn from_lines<I: IntoIterator<Item = String>>(lines: I) -> Self {
        let mut exact: HashMap<String, Vec<DictEntry>> = HashMap::new();
        let mut abbrev: HashMap<String, Vec<AbbrevEntry>> = HashMap::new();
        let mut prefix_char: HashMap<String, Vec<DictEntry>> = HashMap::new();
        let mut suffix_prefix: HashMap<String, Vec<DictEntry>> = HashMap::new();
        let mut max_word_len = 1usize;
        let mut total_freq = 0.0;

        for line in lines {
            let mut parts = line.split('\t');
            let Some(py) = parts.next() else { continue };
            let Some(word) = parts.next() else { continue };
            let freq: u64 = parts
                .next()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(10);

            if py.is_empty() || word.is_empty() {
                continue;
            }
            total_freq += freq as f64 + 1.0;
            let syl_count = py.split(' ').count();
            if syl_count > max_word_len {
                max_word_len = syl_count;
            }

            exact.entry(py.to_string()).or_default().push(DictEntry {
                word: word.to_string(),
                freq,
            });

            if syl_count >= 2 && syl_count <= 6 && freq >= 50 {
                let abbr: String = py
                    .split(' ')
                    .filter_map(|s| s.chars().next())
                    .map(|c| c.to_string())
                    .collect::<Vec<_>>()
                    .join(" ");
                abbrev.entry(abbr).or_default().push(AbbrevEntry {
                    word: word.to_string(),
                    pinyin: py.to_string(),
                    freq,
                });
            } else if syl_count == 1 && freq >= 200 {
                for len in 1..py.len() {
                    let pref = &py[..len];
                    prefix_char
                        .entry(pref.to_string())
                        .or_default()
                        .push(DictEntry {
                            word: word.to_string(),
                            freq,
                        });
                }
            }

            // Multi-char phrase: index every prefix of the LAST syllable so an
            // incomplete trailing syllable (e.g. "yu ce xuan z") still matches
            // the full word ("预测选择" = yu ce xuan ze).
            if syl_count >= 2 {
                let syllables: Vec<&str> = py.split(' ').collect();
                if let Some((&last, head)) = syllables.split_last() {
                    for plen in 1..last.len() {
                        let mut key = head.join(" ");
                        if !key.is_empty() {
                            key.push(' ');
                        }
                        key.push_str(&last[..plen]);
                        suffix_prefix
                            .entry(key)
                            .or_default()
                            .push(DictEntry {
                                word: word.to_string(),
                                freq,
                            });
                    }
                }
            }
        }

        for list in exact.values_mut() {
            list.sort_by(|a, b| b.freq.cmp(&a.freq));
        }
        for list in abbrev.values_mut() {
            list.sort_by(|a, b| b.freq.cmp(&a.freq));
            list.truncate(48);
        }
        for list in prefix_char.values_mut() {
            list.sort_by(|a, b| b.freq.cmp(&a.freq));
            list.truncate(16);
        }
        for list in suffix_prefix.values_mut() {
            list.sort_by(|a, b| b.freq.cmp(&a.freq));
            list.truncate(16);
        }

        Self {
            exact,
            abbrev,
            prefix_char,
            suffix_prefix,
            user_boost: HashMap::new(),
            max_word_len: max_word_len.min(8),
            log_total_freq: total_freq.max(1.0).ln(),
        }
    }

    pub fn load_user_dict<P: AsRef<Path>>(&mut self, path: P) {
        if let Ok(file) = File::open(path) {
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                let mut parts = line.split('\t');
                let (Some(py), Some(word), Some(cnt)) = (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if let Ok(c) = cnt.trim().parse::<u64>() {
                    self.user_boost
                        .insert((py.to_string(), word.to_string()), c);
                }
            }
        }
    }

    pub fn save_user_dict<P: AsRef<Path>>(&self, path: P) -> Result<(), std::io::Error> {
        let mut f = File::create(path)?;
        for ((py, word), cnt) in &self.user_boost {
            writeln!(f, "{}\t{}\t{}", py, word, cnt)?;
        }
        Ok(())
    }

    pub fn record_commit(&mut self, pinyin_key: &str, word: &str) {
        if pinyin_key.is_empty() || word.is_empty() {
            return;
        }
        let entry = self
            .user_boost
            .entry((pinyin_key.to_string(), word.to_string()))
            .or_insert(0);
        *entry = entry.saturating_add(1);
    }

    fn effective_freq(&self, py: &str, word: &str, base: u64) -> u64 {
        let boost = self
            .user_boost
            .get(&(py.to_string(), word.to_string()))
            .copied()
            .unwrap_or(0);
        base.saturating_add(boost.saturating_mul(250_000))
    }

    pub fn lookup_exact(&self, py: &str, limit: usize) -> Vec<(String, u64)> {
        let mut res = Vec::new();
        if let Some(list) = self.exact.get(py) {
            for e in list.iter().take(limit * 2) {
                res.push((e.word.clone(), self.effective_freq(py, &e.word, e.freq)));
            }
        }
        // Also include user-learned entries not in base dict
        for ((upy, uword), &cnt) in &self.user_boost {
            if upy == py && !res.iter().any(|(w, _)| w == uword) {
                res.push((uword.clone(), cnt.saturating_mul(250_000)));
            }
        }
        res.sort_by(|a, b| b.1.cmp(&a.1));
        res.truncate(limit);
        res
    }

    pub fn lookup_abbrev(&self, syllables: &[String], limit: usize) -> Vec<(String, u64)> {
        if syllables.len() < 2 {
            return Vec::new();
        }
        let key: String = syllables
            .iter()
            .filter_map(|s| s.chars().next())
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let Some(list) = self.abbrev.get(&key) else {
            return Vec::new();
        };
        list.iter()
            .filter(|e| {
                let mut e_syls = e.pinyin.split(' ');
                syllables.iter().all(|s| {
                    e_syls
                        .next()
                        .map(|es| es.starts_with(s.as_str()))
                        .unwrap_or(false)
                })
            })
            .take(limit)
            .map(|e| (e.word.clone(), e.freq))
            .collect()
    }

    pub fn lookup_prefix_char(&self, prefix: &str, limit: usize) -> Vec<(String, u64)> {
        self.prefix_char
            .get(prefix)
            .map(|list| {
                list.iter()
                    .take(limit)
                    .map(|e| (e.word.clone(), e.freq))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Look up multi-char phrases whose pinyin matches `py` except that the
    /// last syllable may be only a prefix (e.g. "yu ce xuan z" -> "预测选择").
    pub fn lookup_phrase_prefix(&self, py: &str, limit: usize) -> Vec<(String, u64)> {
        self.suffix_prefix
            .get(py)
            .map(|list| {
                list.iter()
                    .take(limit)
                    .map(|e| (e.word.clone(), e.freq))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Viterbi / DP decoder over a sequence of syllables to produce top-K full-sentence candidates.
    pub fn decode_sentence(&self, syllables: &[String], top_k: usize) -> Vec<(String, f64)> {
        let n = syllables.len();
        if n == 0 {
            return Vec::new();
        }

        // dp[i] holds top-K (decoded_text, score) up to syllable i
        let mut dp: Vec<Vec<(String, f64)>> = vec![Vec::new(); n + 1];
        dp[0].push((String::new(), 0.0));

        for i in 0..n {
            if dp[i].is_empty() {
                continue;
            }
            let max_span = (n - i).min(self.max_word_len);
            let mut found_any = false;

            for span in 1..=max_span {
                let span_syls = &syllables[i..i + span];
                let key = span_syls.join(" ");
                let mut matches = self.lookup_exact(&key, if span == 1 { 6 } else { 4 });
                let mut penalty = 0.0f64;

                // Allow single-char prefix matches for any incomplete syllable
                // (including mid-sentence abbreviations like "zen m dou s"),
                // with a penalty so multi-char phrase matches take precedence.
                if matches.is_empty() && span == 1 && !crate::pinyin::is_valid_syllable(&key) {
                    matches = self.lookup_prefix_char(&key, 4);
                    penalty = -4.0;
                }
                // Allow multi-syllable prefix/mixed-abbreviation matches anywhere
                // in the sentence (e.g. "zen m" -> "怎么", "dou s" -> "都是",
                // "bu tai xi" -> "不太行", "yu ce xuan z" -> "预测选择").
                if matches.is_empty() && span >= 2 {
                    let has_partial = span_syls
                        .iter()
                        .any(|s| !crate::pinyin::is_valid_syllable(s));
                    let covers_end = i + span == n;
                    if has_partial || covers_end {
                        matches = self.lookup_phrase_prefix(&key, 6);
                        penalty = -0.5;
                        if matches.is_empty() && has_partial {
                            matches = self.lookup_abbrev(span_syls, 6);
                            penalty = -1.0;
                        }
                    }
                }
                if matches.is_empty() {
                    continue;
                }
                found_any = true;

                let prev_states = dp[i].clone();
                for (prev_text, prev_score) in &prev_states {
                    for (word, freq) in &matches {
                        // Compare word probabilities, since summing raw log counts rewards extra splits.
                        let score =
                            prev_score + (*freq as f64 + 1.0).ln() - self.log_total_freq + penalty;
                        let mut text = String::with_capacity(prev_text.len() + word.len());
                        text.push_str(prev_text);
                        text.push_str(word);
                        dp[i + span].push((text, score));
                    }
                }
            }

            // Fallback: if syllable has no dictionary match, emit raw syllable with penalty
            if !found_any {
                let raw = &syllables[i];
                let prev_states = dp[i].clone();
                for (prev_text, prev_score) in prev_states {
                    dp[i + 1].push((format!("{}{}", prev_text, raw), prev_score - 15.0));
                }
            }

            // Prune reachable states
            for j in (i + 1)..=(i + max_span).min(n) {
                if dp[j].len() > top_k * 3 {
                    dp[j].sort_by(|a, b| b.1.total_cmp(&a.1));
                    let mut seen = HashSet::new();
                    dp[j].retain(|(t, _)| seen.insert(t.clone()));
                    dp[j].truncate(top_k * 2);
                }
            }
        }

        let mut res = std::mem::take(&mut dp[n]);
        res.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut seen = HashSet::new();
        res.retain(|(t, _)| seen.insert(t.clone()));
        res.truncate(top_k);
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pinyin::segment_pinyin;

    #[test]
    fn test_viterbi_sentence_decode() {
        let dict = Dictionary::load_fallback();
        let syls = segment_pinyin("jintiantianqizhenhao");
        let cands = dict.decode_sentence(&syls, 3);
        assert!(!cands.is_empty());
        assert_eq!(cands[0].0, "今天天气真好");
    }

    #[test]
    fn sentence_decoding_prefers_common_words_to_high_frequency_single_chars() {
        let entries = [
            "jin\t进\t2706350",
            "jin\t今\t1337566",
            "tian\t天\t6797499",
            "qi\t起\t5819918",
            "qi\t气\t3227369",
            "zhen\t真\t3314815",
            "hao\t好\t7259684",
            "jin tian\t今天\t501272",
            "tian qi\t天气\t492855",
            "zhen hao\t真好\t98920",
            "de\t的\t76938354",
            "shi\t是\t31422712",
        ];
        let dict = Dictionary::from_lines(entries.into_iter().map(String::from));
        let syllables = segment_pinyin("jintiantianqizhenhao");
        assert_eq!(dict.decode_sentence(&syllables, 1)[0].0, "今天天气真好");
    }

    #[test]
    fn test_abbrev_lookup() {
        let dict = Dictionary::load_fallback();
        let syls = segment_pinyin("nh");
        let cands = dict.lookup_abbrev(&syls, 5);
        assert!(cands.iter().any(|(w, _)| w == "你好"));
    }

    #[test]
    fn test_user_learning_boost() {
        let mut dict = Dictionary::load_fallback();
        dict.record_commit("xian", "现");
        let cands = dict.lookup_exact("xian", 3);
        assert_eq!(cands[0].0, "现");
    }

    #[test]
    fn test_phrase_prefix_matches_truncated_last_syllable() {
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

        let hits = dict.lookup_phrase_prefix("yu ce xuan z", 8);
        assert!(hits.iter().any(|(w, _)| w == "预测选择"));
        assert!(hits.iter().any(|(w, _)| w == "预测选址"));

        // Full-syllable input still resolves exactly.
        let full = dict.decode_sentence(&["yu".into(), "ce".into(), "xuan".into(), "ze".into()], 3);
        assert!(full.iter().any(|(w, _)| w == "预测选择"));

        // Truncated last syllable now surfaces the full phrase via Viterbi.
        let partial = dict.decode_sentence(&["yu".into(), "ce".into(), "xuan".into(), "z".into()], 5);
        let words: Vec<&str> = partial.iter().map(|(w, _)| w.as_str()).collect();
        assert!(words.contains(&"预测选择"), "expected 预测选择 in {:?}", words);
    }

    #[test]
    fn test_mid_sentence_abbreviation_decodes_without_raw_letters() {
        let entries = [
            "zen me\t怎么\t500000",
            "dou shi\t都是\t450000",
            "zen\t怎\t200000",
            "me\t么\t300000",
            "dou\t都\t400000",
            "shi\t是\t600000",
            "bu tai xing\t不太行\t120000",
            "bu tai\t不太\t180000",
            "xi\t洗\t90000",
        ];
        let dict = Dictionary::from_lines(entries.into_iter().map(String::from));

        let syls = segment_pinyin("zenmdous");
        assert_eq!(syls, vec!["zen", "m", "dou", "s"]);
        let cands = dict.decode_sentence(&syls, 5);
        assert_eq!(cands[0].0, "怎么都是", "got {:?}", cands);

        let partial_btx = segment_pinyin("butaixi");
        let btx_cands = dict.decode_sentence(&partial_btx, 5);
        assert!(
            btx_cands.iter().any(|(w, _)| w == "不太行"),
            "expected 不太行 in {:?}",
            btx_cands
        );
    }
}
