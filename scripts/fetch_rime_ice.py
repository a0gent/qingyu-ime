#!/usr/bin/env python3
"""下载锁定版本的雾凇拼音，叠加本仓库 rime/ 配置，生成可直接部署的 Rime 配置包。

    python3 scripts/fetch_rime_ice.py --out dist/rime

升级雾凇：改 COMMIT，运行一次 `--print-digest`，把输出填回 CONTENT_SHA256。
校验的是解包后的文件内容而不是压缩包本身，GitHub 重新打包不会误报。
"""
import argparse
import hashlib
import io
import shutil
import sys
import tarfile
import time
import urllib.request
from pathlib import Path, PurePosixPath

REPO = "iDvel/rime-ice"
COMMIT = "a324536f15d62f0f46315c4ee93f58d01d294342"  # 2026-12-14
CONTENT_SHA256 = "210a4a9b46ee2d60d9bbbdcfdfdd448efc154306dfa715d17833491b7f67dec3"

# 皮肤直接沿用小狼毫 / 鼠须管官方默认并由我们打补丁，不用雾凇自带的旧副本；
# 九宫格只用于手机；其余是文档和仓库杂项。
SKIP = {
    "weasel.yaml", "squirrel.yaml", "t9.schema.yaml", "README.md", "AGENTS.md",
    "recipe.yaml", "recipe.toml", "lua/t9_preedit.lua",
}
SKIP_DIRS = {"others", "build", ".github", "lua/cold_word_drop"}
OVERLAY = Path(__file__).resolve().parent.parent / "rime"


def wanted(rel: str) -> bool:
    if rel in SKIP or any(rel == d or rel.startswith(d + "/") for d in SKIP_DIRS):
        return False
    return not PurePosixPath(rel).name.startswith(".")


def download(url: str) -> bytes:
    for attempt in range(1, 5):
        try:
            with urllib.request.urlopen(url, timeout=60) as resp:
                return resp.read()
        except OSError as err:
            if attempt == 4:
                raise SystemExit(f"下载失败：{url}\n{err}")
            print(f"第 {attempt} 次下载失败（{err}），重试…", file=sys.stderr)
            time.sleep(2 * attempt)
    raise AssertionError


def read_tree(archive: bytes) -> dict:
    files = {}
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar:
            if not member.isfile():
                continue
            rel = member.name.split("/", 1)[1]
            if ".." in PurePosixPath(rel).parts or rel.startswith("/"):
                raise SystemExit(f"压缩包含非法路径：{member.name}")
            if wanted(rel):
                files[rel] = tar.extractfile(member).read()
    return files


def digest(files: dict) -> str:
    h = hashlib.sha256()
    for rel in sorted(files):
        h.update(f"{rel}\0{hashlib.sha256(files[rel]).hexdigest()}\n".encode())
    return h.hexdigest()


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, default=Path("dist/rime"))
    ap.add_argument("--archive", type=Path, help="使用本地已下载的 tar.gz")
    ap.add_argument("--print-digest", action="store_true")
    args = ap.parse_args()

    url = f"https://codeload.github.com/{REPO}/tar.gz/{COMMIT}"
    files = read_tree(args.archive.read_bytes() if args.archive else download(url))
    actual = digest(files)
    if args.print_digest:
        print(actual)
        return
    if actual != CONTENT_SHA256:
        raise SystemExit(f"内容校验失败\n  期望 {CONTENT_SHA256}\n  实际 {actual}")

    files["LICENSE.rime-ice"] = files.pop("LICENSE")
    marker = args.out / "rime_ice.schema.yaml"
    if args.out.exists() and any(args.out.iterdir()) and not marker.exists():
        raise SystemExit(f"{args.out} 非空且不是本脚本生成的目录，已停止")
    shutil.rmtree(args.out, ignore_errors=True)
    for rel, data in files.items():
        dest = args.out / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(data)
    for src in sorted(p for p in OVERLAY.rglob("*") if p.is_file() and not p.name.startswith(".")):
        dest = args.out / src.relative_to(OVERLAY)
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(src.read_bytes())
    print(f"rime-ice {COMMIT[:12]} + 轻语配置 -> {args.out}（{len(files)} 个上游文件）")


if __name__ == "__main__":
    main()
