#!/usr/bin/env python3
"""把已编译的 daemon、Rime 配置包和推理运行时组装成发布包。

    cargo build --release
    python3 scripts/fetch_rime_ice.py --out dist/rime
    python3 scripts/package.py --platform macos-arm64 [--full]

lite 不含模型（安装脚本会按需下载）；full 内置 Qwen3-0.6B 与 SenseVoice，离线可装。
所有下载都按 SHA-256 锁定。
"""
import argparse
import hashlib
import re
import shutil
import tarfile
import time
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CACHE = ROOT / "target/downloads"
LLAMA = "https://github.com/ggml-org/llama.cpp/releases/download/b13435/"
SHERPA = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v1.10.40/"
SENSEVOICE = "https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main/"

RUNTIMES = {
    "windows-x64": {
        "exe": ".exe",
        "llama": ("llama-b13435-bin-win-vulkan-x64.zip",
                  "3944d9c22ea564b768eff65086dd701686912b9d4c4f88306dff6fe9c35fffc4"),
        "sherpa": ("sherpa-onnx-v1.10.40-win-x64-static.tar.bz2",
                   "c503a0c9c9d3f40a06231eb8865a56450834b7e084c99d8dd6b70feea77b1fde"),
        "scripts": ["install-windows.ps1", "uninstall-windows.ps1", "install.bat", "uninstall.bat"],
    },
    "macos-arm64": {
        "exe": "",
        "llama": ("llama-b13435-bin-macos-arm64.tar.gz",
                  "b8fc9481304339d3cc5f65765c15a586ac23685a889e7f1c0d72a2e3218240b4"),
        "sherpa": ("sherpa-onnx-v1.10.40-osx-universal2-static-no-tts.tar.bz2",
                   "2e1a29847d98698d084b58d1044333d750530b9767cbfdcb2e2c36611ac8cfca"),
        "scripts": ["install-macos.sh", "uninstall-macos.sh"],
    },
}
MODELS = [  # (子目录, 文件名, 地址, sha256)，与安装脚本保持一致，由 tests/test_scripts.py 校验
    ("models", "Qwen3-0.6B-Q4_K_M.gguf",
     "https://huggingface.co/unsloth/Qwen3-0.6B-GGUF/resolve/main/Qwen3-0.6B-Q4_K_M.gguf",
     "ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a"),
    ("asr", "model.int8.onnx", SENSEVOICE + "model.int8.onnx",
     "c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51"),
    ("asr", "tokens.txt", SENSEVOICE + "tokens.txt",
     "f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc"),
]


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        while chunk := f.read(1 << 20):
            h.update(chunk)
    return h.hexdigest()


def fetch(url: str, want: str) -> Path:
    CACHE.mkdir(parents=True, exist_ok=True)
    dest = CACHE / f"{want[:12]}-{url.rsplit('/', 1)[1]}"
    if dest.exists() and sha256(dest) == want:
        return dest
    part = dest.with_name(dest.name + ".part")
    for attempt in range(1, 5):
        try:
            with urllib.request.urlopen(url, timeout=120) as r, part.open("wb") as f:
                shutil.copyfileobj(r, f, 1 << 20)
            break
        except OSError as err:
            if attempt == 4:
                raise SystemExit(f"下载失败 {url}: {err}")
            time.sleep(3 * attempt)
    got = sha256(part)
    if got != want:
        raise SystemExit(f"校验失败 {url}\n  期望 {want}\n  实际 {got}")
    part.replace(dest)
    return dest


def extract_llama(archive: Path, dest: Path) -> None:
    """只取 llama-server 和它依赖的动态库。"""
    dest.mkdir(parents=True)
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as z:
            for info in z.infolist():
                name = Path(info.filename).name
                if name == "llama-server.exe" or name.endswith(".dll") or name.startswith("LICENSE"):
                    (dest / name).write_bytes(z.read(info))
        return
    with tarfile.open(archive) as t:
        for m in t:
            name = Path(m.name).name
            if not (name == "llama-server" or name.endswith(".dylib") or name == "LICENSE"):
                continue
            if m.issym():
                if "/" in m.linkname:
                    raise SystemExit(f"意外的符号链接 {m.name} -> {m.linkname}")
                (dest / name).symlink_to(m.linkname)
            elif m.isfile():
                (dest / name).write_bytes(t.extractfile(m).read())
                (dest / name).chmod(0o755)


def extract_sherpa(archive: Path, exe: str, dest: Path) -> None:
    dest.mkdir(parents=True)
    name = "sherpa-onnx-offline" + exe
    with tarfile.open(archive) as t:
        for m in t:
            if m.isfile() and m.name.endswith("/bin/" + name):
                (dest / name).write_bytes(t.extractfile(m).read())
                (dest / name).chmod(0o755)
                return
    raise SystemExit(f"{archive} 里没有 {name}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--platform", choices=RUNTIMES, required=True)
    ap.add_argument("--full", action="store_true", help="内置模型")
    ap.add_argument("--daemon", type=Path)
    args = ap.parse_args()

    rt = RUNTIMES[args.platform]
    version = re.search(r'^version = "(.+)"', (ROOT / "Cargo.toml").read_text("utf-8"), re.M)[1]
    daemon = args.daemon or ROOT / f"target/release/qingyu-daemon{rt['exe']}"
    rime = ROOT / "dist/rime"
    for path, hint in ((daemon, "cargo build --release"), (rime / "rime_ice.schema.yaml", "scripts/fetch_rime_ice.py")):
        if not path.exists():
            raise SystemExit(f"缺少 {path}，请先运行 {hint}")

    name = f"QingyuIME-{version}-{args.platform}-{'full' if args.full else 'lite'}"
    stage = ROOT / "dist/stage" / name
    shutil.rmtree(stage, ignore_errors=True)
    (stage / "bin").mkdir(parents=True)
    shutil.copy2(daemon, stage / "bin")
    shutil.copytree(rime, stage / "rime")
    extract_llama(fetch(LLAMA + rt["llama"][0], rt["llama"][1]), stage / "llama")
    extract_sherpa(fetch(SHERPA + rt["sherpa"][0], rt["sherpa"][1]), rt["exe"], stage / "asr")
    if args.full:
        for sub, file, url, digest in MODELS:
            (stage / sub).mkdir(exist_ok=True)
            shutil.copy2(fetch(url, digest), stage / sub / file)
    for script in rt["scripts"]:
        shutil.copy2(ROOT / "scripts" / script, stage)
    shutil.copy2(ROOT / "README.md", stage)

    if args.platform.startswith("windows"):
        out = ROOT / "dist" / f"{name}.zip"
        with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as z:
            for p in sorted(stage.rglob("*")):
                if p.is_file():
                    z.write(p, Path(name) / p.relative_to(stage))
    else:
        out = ROOT / "dist" / f"{name}.tar.gz"  # tar 才能保留可执行位和符号链接
        with tarfile.open(out, "w:gz", compresslevel=6) as t:
            t.add(stage, name)
    out.with_name(out.name + ".sha256").write_text(f"{sha256(out)}  {out.name}\n")
    print(f"{out}  {out.stat().st_size / 1e6:.0f} MB")


if __name__ == "__main__":
    main()
