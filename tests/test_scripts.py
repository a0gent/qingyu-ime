#!/usr/bin/env python3
"""安装、卸载、打包脚本的测试。全部在临时目录里跑，不碰真实的输入法配置。

    cargo build --release && python3 scripts/fetch_rime_ice.py --out dist/rime
    python3 tests/test_scripts.py
"""
import importlib.util
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "scripts"
WINDOWS = sys.platform == "win32"
# 可指向解开的发布包，直接测最终产物
INSTALL_DIR = Path(os.environ.get("QINGYU_PACKAGE", SCRIPTS)).resolve()
EXE = ".exe" if WINDOWS else ""

spec = importlib.util.spec_from_file_location("package", SCRIPTS / "package.py")
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def snapshot(root: Path) -> dict:
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*") if p.is_file()}


class Static(unittest.TestCase):
    def test_model_hashes_agree_everywhere(self):
        mac = (SCRIPTS / "install-macos.sh").read_text("utf-8")
        win = (SCRIPTS / "install-windows.ps1").read_text("utf-8-sig")
        for _, name, _, digest in package.MODELS:
            self.assertIn(digest, mac, name)
            self.assertIn(digest, win, name)

    def test_powershell_scripts_have_bom(self):
        for f in SCRIPTS.glob("*.ps1"):
            self.assertTrue(f.read_bytes().startswith(b"\xef\xbb\xbf"), f"{f.name} 缺 BOM，PowerShell 5.1 会乱码")

    def test_bash_variables_are_braced_before_chinese(self):
        # macOS 自带的 bash 3.2 会把紧跟变量名的中文字节并进变量名，报 unbound variable
        for f in SCRIPTS.glob("*.sh"):
            self.assertEqual(re.findall(r"\$[A-Za-z_][A-Za-z0-9_]*[^\x00-\x7f]", f.read_text("utf-8")), [], f.name)

    def test_every_packaged_script_exists(self):
        for rt in package.RUNTIMES.values():
            for name in rt["scripts"]:
                self.assertTrue((SCRIPTS / name).is_file(), name)

    def test_readme_mentions_current_version_scripts(self):
        readme = (ROOT / "README.md").read_text("utf-8")
        for rt in package.RUNTIMES.values():
            self.assertIn(rt["scripts"][0], readme)


class RoundTrip(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="轻语 & test ")  # 中文、空格、& 都要扛得住
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name) / "Qingyu"
        self.rime = Path(tmp.name) / "Rime"
        self.rime.mkdir()
        self.env = {**os.environ, "HOME": tmp.name, "QINGYU_HOME": str(self.home), "RIME_USER_DIR": str(self.rime)}

    def script(self, action: str, *flags: str) -> str:
        if WINDOWS:
            shell = os.environ.get("QINGYU_POWERSHELL", "powershell")
            names = {"--no-models": "-NoModels", "--files-only": "-FilesOnly", "--purge": "-Purge"}
            cmd = [shell, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                   str(INSTALL_DIR / f"{action}-windows.ps1"), *(names[f] for f in flags)]
        else:
            cmd = ["/bin/bash", str(INSTALL_DIR / f"{action}-macos.sh"), *flags]
        r = subprocess.run(cmd, env=self.env, capture_output=True, timeout=300)
        out = (r.stdout + r.stderr).decode("utf-8", "replace")
        self.assertEqual(r.returncode, 0, out)
        return out

    def install(self):
        return self.script("install", "--no-models", "--files-only")

    def test_fresh_install_then_uninstall_leaves_nothing(self):
        self.install()
        self.assertTrue((self.home / f"bin/qingyu-daemon{EXE}").is_file())
        for f in ("rime_ice.schema.yaml", "default.custom.yaml", "lua/qingyu_ai.lua", "qingyu-manifest.json"):
            self.assertTrue((self.rime / f).is_file(), f)
        self.script("uninstall", "--files-only", "--purge")
        self.assertEqual(snapshot(self.rime), {})
        self.assertFalse(self.home.exists())

    def test_existing_config_and_user_data_survive(self):
        (self.rime / "default.custom.yaml").write_text("patch:\n  menu/page_size: 9\n", "utf-8")
        (self.rime / "rime_ice.userdb").mkdir()
        (self.rime / "rime_ice.userdb/000003.log").write_bytes(b"my words")
        before = snapshot(self.rime)
        self.install()
        self.install()  # 重复安装等于修复，不能把第一次的备份冲掉
        self.assertEqual((self.rime / "rime_ice.userdb/000003.log").read_bytes(), b"my words")
        self.script("uninstall", "--files-only")
        after = {k: v for k, v in snapshot(self.rime).items() if not k.startswith("qingyu-backup/")}
        self.assertEqual(after, before)

    def test_uninstall_keeps_models_unless_purged(self):
        self.install()
        model = self.home / "models/some.gguf"
        model.parent.mkdir(exist_ok=True)
        model.write_bytes(b"x")
        self.script("uninstall", "--files-only")
        self.assertTrue(model.exists())
        self.script("uninstall", "--files-only", "--purge")
        self.assertFalse(self.home.exists())

    @unittest.skipIf(WINDOWS, "bash")
    def test_unknown_flag_is_rejected(self):
        r = subprocess.run(["/bin/bash", str(INSTALL_DIR / "install-macos.sh"), "--nope"], env=self.env, capture_output=True)
        self.assertEqual(r.returncode, 2)
        self.assertFalse(self.home.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
