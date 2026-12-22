# 轻语输入法 QingyuIME

**完全离线、看得懂上文的中文输入法，支持 Windows 与 macOS。**

轻语把三样东西装到一起：官方的 [小狼毫](https://github.com/rime/weasel) / [鼠须管](https://github.com/rime/squirrel)，词库优秀的 [雾凇拼音](https://github.com/iDvel/rime-ice)，以及一个跑在你电脑上的小型 AI。打字的手感和速度来自前两者；AI 只在旁边提建议，**从不抢第 1 候选，从不让你等**。

- **✦ 同音词建议**：刚写完「股票行情需要」，再打 `shishi`，「实时」会标上 ✦。
- **✦ 续写**：按 `Ctrl+/`，从接下来可能要写的内容里选一条。
- **离线语音**：按 `Ctrl+Alt+V` 说话，说完自动上屏。
- **随时可以没有 AI**：后台没开、没下模型，它就是一个配置好的雾凇拼音。

## 安装

从 [Releases](../../releases) 下载对应的包并解压。`lite` 在安装时联网下载 AI 模型（约 400 MB）；`full` 已内置 AI 与语音模型。小狼毫 / 鼠须管本体由安装脚本从官方仓库下载并校验。

### Windows 10 / 11（x64）

双击 **`install.bat`**，在管理员授权窗口点「是」，完成后按 `Win+空格` 切换到「小狼毫」。

需要参数时用 PowerShell：

```powershell
powershell -ExecutionPolicy Bypass -File .\install-windows.ps1 -WithVoice   # 同时下载语音模型
powershell -ExecutionPolicy Bypass -File .\install-windows.ps1 -NoModels    # 不要 AI 模型
```

装过轻语 v0.2 的话，脚本会先注销旧组件。

### macOS（Apple 芯片）

```bash
cd ~/Downloads/QingyuIME-*-macos-arm64-lite
bash install-macos.sh                # 加 --with-voice 下载语音模型，--no-models 不要 AI 模型
```

首次安装鼠须管后请注销并重新登录，再到「系统设置 → 键盘 → 输入法」添加「鼠须管」。

语音首次使用时要允许麦克风。若想直接上屏，还需在「隐私与安全性 → 辅助功能」中允许 `qingyu-daemon`；不允许的话，识别结果会放进剪贴板。

## 快捷键

| 按键 | 作用 |
| --- | --- |
| `Shift` | 切换中英文；打到一半时，已输入的字母直接上屏并切到英文 |
| `-` / `=` | 上一页 / 下一页 |
| `，` `。` | 永远是标点，不翻页 |
| `Ctrl+.` | 切换中英文标点 |
| `Ctrl+/` | 打字时：立即取 AI 建议；空闲时：续写。也可以输入 `vxx` 续写 |
| `Ctrl+Alt+V` | 开始 / 结束语音（macOS 为 `Ctrl+Option+V`，需正在使用鼠须管） |
| `Ctrl+Alt+K` | 屏幕键盘（仅 Windows） |
| `F4` | 方案菜单：Emoji、简繁、全半角等 |

终端、VS Code、JetBrains 等开发工具默认英文，按一下 `Shift` 即可输入中文。

## 设置

**外观与按键**：编辑 Rime 用户目录（Windows `%APPDATA%\Rime`，macOS `~/Library/Rime`）里的 `*.custom.yaml`，然后「重新部署」。升级会保留你的修改。AI 相关开关在 `rime_ice.custom.yaml` 的 `qingyu_ai` 一节。

**模型与算力**：Windows 右键托盘图标。macOS 没有托盘，用命令切换：

```bash
curl http://127.0.0.1:18766/v1/status
curl http://127.0.0.1:18766/v1/config -d '{"tier":"off"}'               # smart / light / off
curl http://127.0.0.1:18766/v1/config -d '{"device":"cpu"}'             # auto / cpu
curl http://127.0.0.1:18766/v1/config -d '{"idle_unload_secs":0}'       # 0 = 常驻
```

默认模型是 Qwen3-0.6B。`light` 对应的 [LFM2-350M](https://huggingface.co/LiquidAI/LFM2-350M-GGUF) 不随包提供，下载 `LFM2-350M-Q4_0.gguf` 放进下面的 `models/` 即可；也可以放其他 `.gguf`。

程序与模型位置：Windows `%LOCALAPPDATA%\Qingyu`，macOS `~/Library/Application Support/Qingyu`。

## 卸载

Windows 双击 `uninstall.bat`；macOS 运行 `bash uninstall-macos.sh`。会恢复安装前的 Rime 配置，保留你的词频和小狼毫 / 鼠须管本体。连模型一起删：`-Purge` / `--purge`。

## 从源码构建

需要 Rust 1.89+ 和 Python 3.9+。

```bash
cargo test --workspace
cargo build --release
python3 scripts/fetch_rime_ice.py --out dist/rime            # 锁定版本的雾凇拼音 + 轻语配置
bash scripts/install-macos.sh                                # 或 scripts\install-windows.ps1

python3 scripts/package.py --platform macos-arm64            # 打包；加 --full 内置模型
tests/rime/setup.sh && python3 tests/rime/test_rime.py       # 在官方 librime 里真实敲键（macOS）
python3 tests/test_scripts.py                                # 安装与卸载脚本
```

| 目录 | 内容 |
| --- | --- |
| `rime/` | 双端共用的 Rime 配置与 Lua |
| `crates/qingyu-core` | 模型调用、缓存、协议、语音结果解析 |
| `crates/qingyu-daemon` | 后台程序：邮箱、HTTP、进程管理、语音、Windows 托盘 |
| `scripts/` | 安装、卸载、打包 |

设计取舍与通信协议见 [docs/ARCHITECTURE_RIME.md](docs/ARCHITECTURE_RIME.md)。

## 许可

发布包内含第三方组件，各自遵循原许可：雾凇拼音（GPL-3.0，见 `rime/LICENSE.rime-ice`）、llama.cpp（MIT）、sherpa-onnx（Apache-2.0）。小狼毫与鼠须管（GPL-3.0）由安装脚本从官方下载，不在包内。
