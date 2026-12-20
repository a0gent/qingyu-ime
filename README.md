# 轻语输入法 (QingyuIME)

面向 **Windows 10/11 (x64)** 的原生 **TSF 离线轻量 AI 全拼输入法**，免外挂 Ollama，推理引擎与双档模型内置开箱即用。

## 核心特性
- **原生 Windows TSF 架构**：薄 C++20 TSF DLL (`qingyu_tsf.dll`) + Rust 后台预测引擎 (`qingyu-daemon.exe`)，通过 Windows Named Pipe 异步通信，不抢焦点、支持 UWP 与桌面应用。
- **快慢双轨预测（零卡手）**：
  - **快轨（<2ms，纯 CPU）**：全拼智能切分（支持 `'` 隔音、声母简拼、未输完前缀）+ 7.3 万词条开源现代汉语词库（基于 `rime-ice` 构建）+ Viterbi 整句解码 + 用户词频自学习。
  - **慢轨（内置 `llama.cpp`）**：异步进行**长句拼音语义重排/纠错**（候选带 `✦` 标记）+ 上屏后**光标旁灰字整句续写**（按 `Tab` 一键采纳）。
- **双档模型内置一键对比（右键托盘菜单切换）**：
  - **轻量极速档**：`LFM2-350M-Q4_0.gguf`（~209 MB）
  - **主力聪明档**：`Qwen3-0.6B-Q4_K_M.gguf`（~378 MB）
  - **关闭 AI**：纯快轨 <2ms 极简模式
- **算力兼容与省内存**：
  - 支持 **自动 Vulkan 显卡优先（核显/独显通吃，启动失败自动回退 CPU）** 与 **纯 CPU 模式** 一键切换。
  - 闲置 3 分钟 / 5 分钟自动卸载推理进程，释放内存归零。

## v0.2.0 新特性
- **离线语音输入（SenseVoiceSmall int8）**：`waveIn` 直接采集 16kHz/16bit 单声道（零外部音频 DLL），`sherpa-onnx-offline.exe` 本地识别，静音约 1.5s 自动结束；识别结果经 `SendInput` 注入当前输入框并回写 IME 上文。
- **真实上文语境 + 更强 AI 预测**：TSF 实时读取光标前约 80 字上文，快轨支持尾部不完整音节前缀匹配（如 `yucexuanz` → `预测选择`），AI 重排与 `Tab` 灰字续写都基于真实上下文。
- **悬浮触控条（进输入框显示）**：`WS_EX_NOACTIVATE` 不抢焦点，`⌨ 键盘` / `🎤 语音` 两键 + 拖动把手；托盘菜单可关闭（`悬浮触控按钮`，默认开启）。
- **屏幕键盘增强**：可任意拖动 + 八方向自由缩放（边框/四角约 8px，不抢焦点），可跟随焦点自动显隐（托盘菜单 `屏幕键盘仅在输入框显示`，默认开启），新增 `🎤 语音` 键。
- **全局快捷键**：
  - `Ctrl+Alt+V`：开关离线语音输入
  - `Ctrl+Alt+K`：开关屏幕键盘

### 语音模型目录（`asr/`）
- 完整包 `QingyuIME-win-x64-full.zip` 已内置 `asr/sherpa-onnx-offline.exe`、`asr/sherpa-onnx-c-api.dll`、`asr/model.int8.onnx`、`asr/tokens.txt`（模型约 230MB）。
- 轻量包 `QingyuIME-win-x64-lite.zip` 不含模型，向 `asr/` 放入 `model.int8.onnx` 与 `tokens.txt` 即可启用离线语音。

## 快速上手
1. 在 [Releases](../../releases) 下载 `QingyuIME-win-x64-full.zip`（内置引擎 + 词库 + 双档模型，解压即用）。
2. 双击 **`install.bat`**（自动请求管理员权限配置 UWP 沙盒只读权限并 `regsvr32` 注册 TSF，随后启动托盘后台）。
3. 按 `Win + Space` 切换到 **「轻语 AI 输入法 (QingyuIME)」** 即可开始全拼输入。
   - `Space` / `1-5`：选词上屏
   - `Enter`：英文/原串上屏
   - `-` / `=` 或 `,` / `.`：翻页
   - 单击 `Shift`：中/英切换
   - `Tab`：出现 `Tab ⇢ 续写内容` 灰字提示时一键采纳
4. 右键右下角托盘图标可实时切换模型档位、Vulkan/CPU 算力与闲置卸载时间。
5. 想直接对比两个模型速度与续写效果？双击 **`run-playground.bat`** 即可在控制台交互实测。
6. 卸载：双击 **`uninstall.bat`**。
