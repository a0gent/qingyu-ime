#!/usr/bin/env python3
"""用官方 Squirrel 1.1.2 自带的 librime + librime-lua 真实部署并敲键验证。

    tests/rime/setup.sh && python3 scripts/fetch_rime_ice.py --out dist/rime
    python3 tests/rime/test_rime.py
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ENV = Path(os.environ.get("QINGYU_RIME_TEST", ROOT / "target/rime-test"))
DRIVER = Path(os.environ.get("QINGYU_RIME_DRIVER", ENV / "driver"))
PAYLOAD = Path(os.environ.get("QINGYU_RIME_PAYLOAD", ROOT / "dist/rime"))
MARK = "✦"


def esc(s):
    return s.replace("\\", "\\\\").replace("\n", "\\n").replace("\t", "\\t").replace("\r", "\\r")


def unesc(s):
    return re.sub(r"\\(.)", lambda m: {"n": "\n", "t": "\t", "r": "\r"}.get(m[1], m[1]), s)


class FakeDaemon:
    """按邮箱协议应答的假后台，便于精确控制延迟和内容。"""

    def __init__(self, home, rerank=None, predict=None, delay=0.0, answer=True):
        self.ipc = Path(home) / "ipc"
        self.ipc.mkdir(parents=True, exist_ok=True)
        self.rerank, self.predict, self.delay, self.answer = rerank, predict, delay, answer
        self.seen, self.stop = [], threading.Event()
        self.beat()
        self.thread = threading.Thread(target=self.loop, daemon=True)
        self.thread.start()

    def beat(self):
        now = int(time.time())
        if now != getattr(self, "beat_at", 0):      # 与真 daemon 一样：低频 + 原子改名
            self.beat_at = now
            tmp = self.ipc / "alive.tmp"
            tmp.write_text(f"{now} rerank,predict,voice\n")
            tmp.replace(self.ipc / "alive")

    def loop(self):
        last = {}
        pending = {}
        while not self.stop.is_set():
            self.beat()
            for slot in ("rerank", "predict", "voice"):
                try:
                    raw = (self.ipc / f"{slot}.req").read_text()
                except (FileNotFoundError, UnicodeDecodeError):
                    continue
                lines = raw.rstrip("\n").split("\n")
                if len(lines) < 2 or lines[-1] != "END\t" + lines[0].split("\t")[-1]:
                    continue
                seq = lines[0].split("\t")[1]
                if last.get(slot) == seq:
                    continue
                last[slot] = seq
                req = [(k, unesc(v)) for k, v in (l.split("\t", 1) for l in lines[1:-1])]
                self.seen.append((slot, req))
                if not self.answer or slot == "voice":
                    continue
                fn = self.rerank if slot == "rerank" else self.predict
                texts = fn(dict(req), [v for k, v in req if k == "cand"]) if fn else []
                body = "".join(f"text\t{esc(t)}\n" for t in texts)
                pending[slot] = (time.monotonic() + self.delay, f"QY1\t{seq}\n{body}END\t{seq}\n")
            # 和真后台一样，各槽位独立应答，旧请求不会占用最新请求的等待预算。
            for slot, (due, reply) in list(pending.items()):
                if time.monotonic() < due:
                    continue
                tmp = self.ipc / f"{slot}.tmp"
                tmp.write_text(reply)
                tmp.replace(self.ipc / f"{slot}.res")
                del pending[slot]
            time.sleep(0.002)

    def close(self):
        self.stop.set()
        self.thread.join()
        shutil.rmtree(self.ipc, ignore_errors=True)


class Rime:
    def __init__(self, user, home):
        env = dict(os.environ, QINGYU_HOME=str(home))
        self.p = subprocess.Popen([str(DRIVER), str(ENV / "shared"), str(user)], env=env, text=True,
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        assert self.p.stdout.readline().strip() == "READY"

    def send(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def keys(self, seq, sleep=0):
        self.send("keys " + seq)
        if sleep:
            self.send(f"sleep {sleep}")
        return self.show()

    def show(self):
        self.send("show")
        out = {"cands": [], "comments": [], "page": 0, "hl": 0, "preedit": "", "commit": ""}
        while (line := self.p.stdout.readline().rstrip("\n")) != ".":
            if not line:
                raise AssertionError("驱动已退出")
            kind, _, rest = line.partition("|")
            if kind == "C":
                out["commit"] = rest
            elif kind == "P":
                out["preedit"] = rest
            elif kind == "H":
                out["page"], out["hl"] = map(int, rest.split("|"))
            elif kind == "K":
                _, text, comment = rest.split("|", 2)
                out["cands"].append(text)
                out["comments"].append(comment)
            elif kind == "A":
                out["ascii"], out["ascii_punct"] = (v == "1" for v in rest.split("|"))
        return out

    def close(self):
        self.send("quit")
        self.p.wait(10)
        self.p.stdin.close()
        self.p.stdout.close()


SHIFT_L = "{Shift_L}{Release+Shift_L}"
SHIFT_R = "{Shift_R}{Release+Shift_R}"


class Base(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp(prefix="qingyu-rime-"))
        cls.user, cls.home = cls.tmp / "user", cls.tmp / "home"
        shutil.copytree(PAYLOAD, cls.user)
        cls.home.mkdir()
        cls.daemon = None

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def setUp(self):
        self.rime = None

    def start(self, primed=False, **daemon):
        if daemon:
            self.daemon = FakeDaemon(self.home, **daemon)
            self.addCleanup(self.daemon.close)
        self.rime = Rime(self.user, self.home)
        self.addCleanup(self.rime.close)
        if primed:                       # 重排需要上文，先上屏一个词
            self.rime.keys("women{space}", sleep=30)
        return self.rime


class DefaultsTest(Base):
    def test_deploy_without_errors(self):
        self.start()
        logs = "".join(p.read_text(errors="replace") for p in self.user.glob("*.log*"))
        errors = [l for l in logs.splitlines() if l.startswith("E") and "Error building" not in l]
        self.assertEqual(errors, [])
        squirrel = (self.user / "build/squirrel.yaml").read_text()
        weasel = (self.user / "build/weasel.yaml").read_text()
        self.assertIn("candidate_list_layout: linear", squirrel)
        self.assertIn("com.microsoft.VSCode", squirrel)
        self.assertRegex(weasel, r"horizontal: true")
        self.assertRegex(weasel, r'"?code\.exe"?:\s*\n\s+ascii_mode: true')
        self.assertRegex(weasel, r'"?cmd\.exe"?:\s*\n\s+ascii_mode: true')
        for text in (squirrel, weasel):
            self.assertIn("color_scheme: qingyu_light", text)
            self.assertIn("color_scheme_dark: qingyu_dark", text)
            self.assertNotIn("/+", text)

    def test_basic_typing_and_page_size(self):
        r = self.start()
        s = r.keys("nihao")
        self.assertEqual(s["cands"][0], "你好")
        self.assertEqual(len(s["cands"]), 6)
        self.assertNotIn("👋", s["cands"])
        self.assertEqual(r.keys("{space}")["commit"], "你好")

    def test_shift_toggles(self):
        r = self.start()
        for shift in (SHIFT_L, SHIFT_R):
            self.assertTrue(r.keys(shift)["ascii"])
            self.assertFalse(r.keys(shift)["ascii"])

    def test_shift_while_composing_commits_letters(self):
        r = self.start()
        s = r.keys("hello" + SHIFT_L)
        self.assertEqual((s["commit"], s["ascii"], s["cands"]), ("hello", True, []))

    def test_punctuation_never_pages(self):
        r = self.start()
        self.assertEqual(r.keys("nihao{comma}")["commit"], "你好，")
        self.assertEqual(r.keys("nihao{period}")["commit"], "你好。")
        self.assertEqual(r.keys("{comma}{period}{question}{exclam}")["commit"], "，。？！")

    def test_minus_equal_page(self):
        r = self.start()
        self.assertEqual(r.keys("shi{equal}")["page"], 1)
        self.assertEqual(r.keys("{minus}")["page"], 0)

    def test_ctrl_period_toggles_punct(self):
        r = self.start()
        self.assertTrue(r.keys("{Control+period}")["ascii_punct"])
        self.assertEqual(r.keys("{comma}")["commit"] or ",", ",")
        self.assertFalse(r.keys("{Control+period}")["ascii_punct"])


class AiTest(Base):
    @staticmethod
    def second(_req, cands):
        return cands[1:2]

    def baseline(self, seq):
        r = Rime(self.user, self.home)
        try:
            return r.keys(seq)
        finally:
            r.close()

    def test_no_daemon_is_identical_and_silent(self):
        r = self.start()
        s = r.keys("jintiantianqi")
        self.assertNotIn(MARK, "".join(s["comments"]))
        self.assertEqual(s["cands"], self.baseline("jintiantianqi")["cands"])
        self.assertEqual(r.keys("{Escape}{Control+slash}")["cands"], [])

    def test_rerank_marks_without_moving(self):
        before = self.baseline("shishi")
        r = self.start(primed=True, rerank=self.second)
        r.keys("shishi", sleep=60)
        s = r.keys("{Release+i}")               # Windows：抬键即刷新
        self.assertEqual(s["cands"], before["cands"])
        self.assertEqual(s["comments"][0], "")
        self.assertEqual([c for c in s["comments"] if c == MARK], [MARK])

    def test_no_context_means_no_request(self):
        r = self.start(rerank=self.second)
        r.keys("shishi", sleep=60)
        self.assertEqual([s for s, _ in self.daemon.seen if s == "rerank"], [])

    def test_hotkey_pulls_result_while_composing(self):
        r = self.start(primed=True, rerank=self.second, delay=0.05)
        first = r.keys("shishi")
        s = r.keys("{Control+slash}")
        self.assertIn(MARK, s["comments"])
        self.assertEqual(s["cands"][0], first["cands"][0])

    def test_agreeing_ai_stays_quiet(self):
        r = self.start(primed=True, rerank=lambda _q, c: c[:1])
        r.keys("shishi", sleep=60)
        self.assertNotIn(MARK, r.keys("{Release+i}")["comments"])

    def test_refresh_keeps_users_selection(self):
        r = self.start(primed=True, rerank=self.second)
        s = r.keys("shishi{Down}{Down}", sleep=60)
        self.assertEqual(r.keys("{Release+Down}")["hl"], s["hl"])
        self.assertEqual(s["hl"], 2)

    def test_hung_daemon_never_blocks(self):
        r = self.start(primed=True, answer=False)
        r.keys("a{Escape}")
        t = time.time()
        for _ in range(20):
            r.keys("shishi{Escape}")
        self.assertLess((time.time() - t) / 140, 0.03)

    def test_context_and_prediction(self):
        r = self.start(rerank=self.second, predict=lambda _q, _c: ["天气真好，适合出门", "天气真好"])
        r.keys("jintian{space}", sleep=60)
        s = r.keys("{Control+slash}")
        self.assertEqual(s["cands"], ["天气真好，适合出门", "天气真好"])
        self.assertEqual(r.keys("2", sleep=60)["commit"], "天气真好")
        ctx = [dict(q)["ctx"] for slot, q in self.daemon.seen if slot == "predict"]
        self.assertEqual(ctx, ["今天", "今天天气真好"])

    def test_typing_through_panel_closes_it(self):
        r = self.start(predict=lambda _q, _c: ["天气真好"])
        r.keys("jintian{space}", sleep=60)
        r.keys("{Control+slash}")
        s = r.keys("nihao")
        self.assertEqual((s["cands"][0], s["commit"]), ("你好", ""))
        r.keys("{Escape}{Control+slash}")
        s = r.keys("{Return}")
        self.assertEqual((s["cands"], s["commit"]), ([], ""))

    def test_continuation_joins_last_slot(self):
        r = self.start(predict=lambda _q, _c: ["天气真好"])
        r.keys("jintian{space}", sleep=60)
        s = r.keys("tianqi")
        self.assertEqual(s["cands"][0], "天气")
        self.assertEqual((s["cands"][-1], s["comments"][-1]), ("天气真好", MARK))
        self.assertLessEqual(len(s["cands"]), 6)
        self.assertEqual(r.keys(str(len(s["cands"])))["commit"], "天气真好")

    def test_ascii_mode_leaves_hotkey_alone(self):
        r = self.start(predict=lambda _q, _c: ["天气真好"])
        r.keys("jintian{space}", sleep=60)
        self.assertEqual(r.keys(SHIFT_L + "{Control+slash}")["cands"], [])

    def test_voice_hotkey_reaches_daemon(self):
        r = self.start()
        d = FakeDaemon(self.home)
        self.addCleanup(d.close)
        time.sleep(1.1)
        r.keys("{Control+Alt+v}", sleep=60)
        self.assertIn(("voice", [("op", "toggle")]), d.seen)


if __name__ == "__main__":
    if not DRIVER.exists() or not (PAYLOAD / "rime_ice.schema.yaml").exists():
        sys.exit(__doc__)
    unittest.main(verbosity=2)
