use std::collections::HashSet;
use std::sync::OnceLock;

/// All standard Mandarin Full Pinyin syllables (with 'v' representing 'ü').
static SYLLABLES: OnceLock<HashSet<&'static str>> = OnceLock::new();

/// Valid syllable prefixes (for partial typing like "zh", "jint", etc.).
static PREFIXES: OnceLock<HashSet<&'static str>> = OnceLock::new();

const RAW_SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

fn syllable_set() -> &'static HashSet<&'static str> {
    SYLLABLES.get_or_init(|| RAW_SYLLABLES.iter().copied().collect())
}

fn prefix_set() -> &'static HashSet<&'static str> {
    PREFIXES.get_or_init(|| {
        let mut s = HashSet::new();
        for &syl in RAW_SYLLABLES {
            for len in 1..=syl.len() {
                s.insert(&syl[..len]);
            }
        }
        s
    })
}

pub fn is_valid_syllable(s: &str) -> bool {
    syllable_set().contains(s)
}

pub fn is_valid_prefix(s: &str) -> bool {
    prefix_set().contains(s)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segmentation {
    pub syllables: Vec<String>,
    pub score: i32,
}

/// Segment raw full-pinyin input (supports apostrophe `'` separators and partial trailing/initial syllables).
/// Returns top-K segmentations ordered by score (preferring fewer, complete syllables).
pub fn segment_pinyin_top_k(input: &str, k: usize) -> Vec<Segmentation> {
    let cleaned: String = input
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || *c == '\'')
        .collect();
    if cleaned.is_empty() {
        return vec![];
    }

    // Split on explicit apostrophe delimiters and segment each chunk
    let chunks: Vec<&str> = cleaned.split('\'').filter(|s| !s.is_empty()).collect();
    if chunks.is_empty() {
        return vec![];
    }

    let mut combined: Vec<Segmentation> = vec![Segmentation {
        syllables: Vec::new(),
        score: 0,
    }];

    for chunk in chunks {
        let chunk_segs = segment_chunk(chunk, k);
        let mut next_combined = Vec::new();
        for base in &combined {
            for seg in &chunk_segs {
                let mut syls = base.syllables.clone();
                syls.extend(seg.syllables.iter().cloned());
                next_combined.push(Segmentation {
                    syllables: syls,
                    score: base.score + seg.score,
                });
            }
        }
        next_combined.sort_by(|a, b| b.score.cmp(&a.score));
        next_combined.truncate(k);
        combined = next_combined;
    }

    combined
}

pub fn segment_pinyin(input: &str) -> Vec<String> {
    segment_pinyin_top_k(input, 1)
        .into_iter()
        .next()
        .map(|s| s.syllables)
        .unwrap_or_default()
}

fn segment_chunk(s: &str, k: usize) -> Vec<Segmentation> {
    let n = s.len();
    let mut dp: Vec<Vec<Segmentation>> = vec![Vec::new(); n + 1];
    dp[0].push(Segmentation {
        syllables: Vec::new(),
        score: 0,
    });

    for i in 0..n {
        if dp[i].is_empty() {
            continue;
        }
        let max_len = (n - i).min(6);
        let mut matched_full = false;

        for len in (1..=max_len).rev() {
            let sub = &s[i..i + len];
            let is_end = i + len == n;
            let step_score = if is_valid_syllable(sub) {
                matched_full = true;
                // Minimize syllable count: each valid syllable costs -100, with tiny bonus for length
                -100 + (len as i32) * 2
            } else if is_end && is_valid_prefix(sub) {
                // Partial syllable at the end of typing (e.g. "jint" -> "jin" + "t")
                -140 + (len as i32) * 2
            } else if len == 1 && matches!(sub, "b" | "p" | "m" | "f" | "d" | "t" | "n" | "l" | "g" | "k" | "h" | "j" | "q" | "x" | "r" | "z" | "c" | "s" | "y" | "w") {
                // Initial consonant abbreviation (e.g. "nh" -> "n" + "h", "zgm" -> "z" + "g" + "m")
                -180
            } else if len == 2 && matches!(sub, "zh" | "ch" | "sh") {
                // Digraph initial abbreviation (e.g. "zhg" -> "zh" + "g")
                -175
            } else {
                continue;
            };

            let prevs = dp[i].clone();
            for prev in prevs {
                let mut syls = prev.syllables;
                syls.push(sub.to_string());
                dp[i + len].push(Segmentation {
                    syllables: syls,
                    score: prev.score + step_score,
                });
            }
        }

        // Fallback if nothing matched at i (e.g. 'v' or 'u' or 'i' alone): consume 1 char with heavy penalty
        if !matched_full && dp[i + 1].is_empty() {
            let sub = &s[i..i + 1];
            let prevs = dp[i].clone();
            for prev in prevs {
                let mut syls = prev.syllables;
                syls.push(sub.to_string());
                dp[i + 1].push(Segmentation {
                    syllables: syls,
                    score: prev.score - 300,
                });
            }
        }

        // Prune beam at each reachable next index
        for j in (i + 1)..=(i + max_len).min(n) {
            if dp[j].len() > k * 2 {
                dp[j].sort_by(|a, b| b.score.cmp(&a.score));
                dp[j].truncate(k * 2);
            }
        }
    }

    let mut res = std::mem::take(&mut dp[n]);
    res.sort_by(|a, b| b.score.cmp(&a.score));
    // Deduplicate identical syllable sequences
    let mut seen = HashSet::new();
    res.retain(|seg| seen.insert(seg.syllables.join(" ")));
    res.truncate(k);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_full_pinyin() {
        assert_eq!(
            segment_pinyin("jintiantianqizhenhao"),
            vec!["jin", "tian", "tian", "qi", "zhen", "hao"]
        );
        assert_eq!(segment_pinyin("zhongguo"), vec!["zhong", "guo"]);
        assert_eq!(segment_pinyin("nihao"), vec!["ni", "hao"]);
    }

    #[test]
    fn test_apostrophe_and_ambiguity() {
        assert_eq!(segment_pinyin("xi'an"), vec!["xi", "an"]);
        let top = segment_pinyin_top_k("xian", 3);
        let strs: Vec<String> = top.iter().map(|s| s.syllables.join(" ")).collect();
        assert!(strs.contains(&"xian".to_string()));
        assert!(strs.contains(&"xi an".to_string()));
    }

    #[test]
    fn test_partial_and_abbrev() {
        assert_eq!(segment_pinyin("jint"), vec!["jin", "t"]);
        assert_eq!(segment_pinyin("nh"), vec!["n", "h"]);
        assert_eq!(segment_pinyin("zhg"), vec!["zh", "g"]);
    }
}
