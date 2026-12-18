#!/usr/bin/env python3
"""
Builds a compact, high-coverage Full Pinyin Chinese dictionary (qingyu_dict.tsv)
from open-source rime-ice dictionaries (8105.dict.yaml + base.dict.yaml).

Output format (TSV):
  pinyin_space_sep\tword\tfreq
"""
import os
import sys
import urllib.request
from collections import defaultdict

URLS = [
    "https://raw.githubusercontent.com/iDvel/rime-ice/main/cn_dicts/8105.dict.yaml",
    "https://raw.githubusercontent.com/iDvel/rime-ice/main/cn_dicts/base.dict.yaml",
]

MAX_MULTI_CHAR_ENTRIES = 65000


def fetch_lines(url: str):
    print(f"Fetching {url} ...", flush=True)
    req = urllib.request.Request(url, headers={"User-Agent": "QingyuIME-DictBuilder/0.1"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return resp.read().decode("utf-8", errors="ignore").splitlines()


def parse_rime_yaml(lines):
    in_body = False
    for line in lines:
        if not in_body:
            if line.strip() == "...":
                in_body = True
            continue
        if not line or line.startswith("#"):
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        word = parts[0].strip()
        py = parts[1].strip().lower()
        if not word or not py:
            continue
        # Only keep pure CJK words and valid ascii pinyin
        if not all("\u4e00" <= ch <= "\u9fff" for ch in word):
            continue
        syls = py.split()
        if len(syls) != len(word):
            continue
        if not all(s.isalpha() and s.isascii() for s in syls):
            continue
        freq = 10
        if len(parts) >= 3:
            raw_f = parts[2].strip().rstrip("%")
            try:
                freq = max(1, int(float(raw_f)))
            except ValueError:
                freq = 10
        yield " ".join(syls), word, freq


def main():
    out_path = sys.argv[1] if len(sys.argv) > 1 else "data/qingyu_dict.tsv"
    os.makedirs(os.path.dirname(out_path) or ".", exist_ok=True)

    single_chars = {}
    multi_words = {}

    for url in URLS:
        lines = fetch_lines(url)
        for py, word, freq in parse_rime_yaml(lines):
            key = (py, word)
            if len(word) == 1:
                if freq > single_chars.get(key, 0):
                    single_chars[key] = freq
            else:
                if freq > multi_words.get(key, 0):
                    multi_words[key] = freq

    # Keep all single chars + top frequent multi-char words
    sorted_multi = sorted(multi_words.items(), key=lambda kv: kv[1], reverse=True)[:MAX_MULTI_CHAR_ENTRIES]

    all_entries = list(single_chars.items()) + sorted_multi
    # Sort by pinyin then descending freq
    all_entries.sort(key=lambda kv: (kv[0][0], -kv[1], kv[0][1]))

    with open(out_path, "w", encoding="utf-8") as f:
        for (py, word), freq in all_entries:
            f.write(f"{py}\t{word}\t{freq}\n")

    size_kb = os.path.getsize(out_path) / 1024.0
    print(
        f"Wrote {len(all_entries)} entries ({len(single_chars)} chars + {len(sorted_multi)} words) "
        f"to {out_path} ({size_kb:.1f} KB)",
        flush=True,
    )


if __name__ == "__main__":
    main()
