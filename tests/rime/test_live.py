#!/usr/bin/env python3
"""真 daemon + 真模型 + 真 librime 的端到端验证与延迟测量（需要本机已装模型，CI 不跑）。

    QINGYU_HOME=<含 models/ 的目录> python3 tests/rime/test_live.py [daemon 路径]
"""
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from test_rime import MARK, PAYLOAD, ROOT, Rime  # noqa: E402

HOME = Path(os.environ["QINGYU_HOME"])
DAEMON = sys.argv[1] if len(sys.argv) > 1 else str(ROOT / "target/release/qingyu-daemon")
PORT = "18799"


def api(path, body=None):
    data = None if body is None else json.dumps(body).encode()
    with urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", data), timeout=30) as r:
        return json.load(r)


CASES = [
    ("我们明天早上九点在公司", "kaihui", "开会", ["开会", "开回", "凯会"]),
    ("数据库的查询速度太慢，需要优化一下", "suoyin", "索引", ["所引", "索引", "锁印"]),
    ("这个方案我觉得", "butaixing", "不太行", ["不太性", "不太行", "不太星"]),
    ("他说的都是", "shishi", "事实", ["实时", "事实", "试试", "逝世"]),
    ("要不你先", "shishi", "试试", ["实时", "事实", "试试", "逝世"]),
    ("股票行情需要", "shishi", "实时", ["事实", "试试", "实时", "逝世"]),
    ("医生建议他多吃", "shucai", "蔬菜", ["书才", "蔬菜", "输财"]),
    ("程序运行时出现了", "yichang", "异常", ["一场", "异常", "易常"]),
]

daemon = subprocess.Popen([DAEMON], env=dict(os.environ, QINGYU_HTTP_PORT=PORT))
user = Path(tempfile.mkdtemp(prefix="qingyu-live-")) / "user"
try:
    time.sleep(0.5)
    t = time.time()
    while api("/v1/rerank", {"context": "现在", "candidates": ["开始", "开使"], "wait_ms": 10000})["degraded"]:
        assert time.time() - t < 60, "模型没起来"
    print(f"冷启动 {time.time() - t:.1f}s ", json.dumps(api("/v1/status")["llm"], ensure_ascii=False))
    ok, lat = 0, []
    for ctx, pinyin, want, cands in CASES:
        r = api("/v1/rerank", {"context": ctx, "candidates": cands, "wait_ms": 9000})
        lat.append(r.get("latency_ms", 0))
        ok += r["best"] == want
        print(f"  {'✓' if r['best'] == want else '✗'} {ctx} + {pinyin} -> {r['best']}（期望 {want}）{lat[-1]}ms")
    print(f"重排 {ok}/{len(CASES)}，中位延迟 {statistics.median(lat)}ms")
    for ctx in ("今天天气真好，我们", "这个问题我已经", "周末要不要一起去"):
        r = api("/v1/predict", {"context": ctx, "wait_ms": 9000})
        print("  续写", ctx, "->", r["texts"], f"{r.get('latency_ms')}ms")

    shutil.copytree(PAYLOAD, user)
    rime = Rime(user, HOME)
    for sentence, word in (("jintiantianqizhenhao", None), ("gupiaohangqingxuyao", "shishi"), ("tashuodedoushi", "shishi")):
        r = rime.keys(sentence + "{space}", sleep=600)
        if word is None:
            print("Rime 续写面板:", r["commit"], "->", rime.keys("{Control+slash}")["cands"])
        else:
            rime.keys(word, sleep=300)
            s = rime.keys("{Release+i}")
            print("Rime 候选:", r["commit"], "+", word, "->", [c + (MARK if m == MARK else "") for c, m in zip(s["cands"], s["comments"])])
        rime.keys("{Escape}{Left}")   # 方向键清空上文，各句互不影响

    def cost(label, n=30):
        ms = []
        for _ in range(n):
            for ch in "jintiantianqi":
                t0 = time.perf_counter()
                rime.keys(ch)
                ms.append((time.perf_counter() - t0) * 1000)
            rime.keys("{Escape}")
        ms.sort()
        print(f"单键耗时（{label}）中位 {ms[len(ms) // 2]:.2f}ms  P99 {ms[int(len(ms) * .99)]:.2f}ms  最大 {ms[-1]:.2f}ms")

    cost("daemon 运行")
    cpu = subprocess.run(["ps", "-o", "time=,rss=", "-p", str(daemon.pid)], capture_output=True, text=True).stdout.strip()
    print("daemon 累计 CPU / RSS(KB):", cpu)
    daemon.terminate()
    print("SIGTERM 退出码", daemon.wait(10))
    time.sleep(1.2)
    cost("daemon 已停")
    rime.close()
    left = subprocess.run(["pgrep", "-f", "qingyu-ime-llm"], capture_output=True, text=True).stdout.split()
    assert not left, f"残留 llama-server: {left}"
    print("无残留 llama-server；ipc 目录:", list((HOME / "ipc").iterdir()))
finally:
    if daemon.poll() is None:
        daemon.kill()
    shutil.rmtree(user.parent, ignore_errors=True)
