#!/bin/bash
# 轻语输入法 macOS 安装脚本（鼠须管 + 雾凇拼音 + 轻语 AI）。可重复运行，用于升级或修复。
#   ./install-macos.sh                安装，并下载 AI 模型（约 400 MB）
#   ./install-macos.sh --with-voice   同时下载离线语音模型（约 240 MB）
#   ./install-macos.sh --no-models    不下载模型，先当纯雾凇拼音用
#   ./install-macos.sh --files-only   只放文件：不装鼠须管、不注册后台（测试用）
set -euo pipefail

SQUIRREL_VERSION=1.1.2
SQUIRREL_URL=https://github.com/rime/squirrel/releases/download/1.1.2/Squirrel-1.1.2.pkg
SQUIRREL_SHA256=614746013212937623d5bbab9901e9c43d1ec937aa32307d6b6092a05e308287
QWEN_URL=https://huggingface.co/unsloth/Qwen3-0.6B-GGUF/resolve/main/Qwen3-0.6B-Q4_K_M.gguf
QWEN_SHA256=ac2d97712095a558e31573f62f466a3f9d93990898b0ec79d7c974c1780d524a
ASR_BASE=https://huggingface.co/csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17/resolve/main
ASR_MODEL_SHA256=c71f0ce00bec95b07744e116345e33d8cbbe08cef896382cf907bf4b51a2cd51
ASR_TOKENS_SHA256=f449eb28dc567533d7fa59be34e2abca8784f771850c78a47fb731a31429a1dc
LABEL=org.qingyu.daemon

models=1; voice=0; files_only=0
for arg in "$@"; do
  case $arg in
    --with-voice) voice=1 ;;
    --no-models) models=0 ;;
    --files-only) files_only=1 ;;
    *) sed -n '2,6p' "$0"; exit 2 ;;
  esac
done

say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31m错误：\033[0m%s\n' "$*" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || die "这是 macOS 安装脚本，Windows 请用 install-windows.ps1"
[ "$(id -u)" -ne 0 ] || die "请不要用 sudo 运行；需要管理员权限的步骤会单独询问"

here=$(cd "$(dirname "$0")" && pwd)
home=${QINGYU_HOME:-$HOME/Library/Application Support/Qingyu}
rime_user=${RIME_USER_DIR:-$HOME/Library/Rime}
agent=$HOME/Library/LaunchAgents/$LABEL.plist
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT

# 发布包里文件就在脚本旁边；在源码仓库里则用编译产物。
if [ -x "$here/bin/qingyu-daemon" ]; then
  pkg=$here; daemon=$here/bin/qingyu-daemon; payload=$here/rime
else
  repo=$(cd "$here/.." && pwd); pkg=; daemon=$repo/target/release/qingyu-daemon; payload=$repo/dist/rime
  [ -x "$daemon" ] || die "没有找到 ${daemon}，请先运行 cargo build --release"
  [ -f "$payload/rime_ice.schema.yaml" ] || python3 "$here/fetch_rime_ice.py" --out "$payload"
fi
# 浏览器下载的文件带隔离标记。先去掉，否则系统会拒绝运行未公证的后台程序。
xattr -dr com.apple.quarantine "$(dirname "$daemon")" ${pkg:+"$pkg/llama" "$pkg/asr"} 2>/dev/null || true
"$daemon" --version >/dev/null 2>&1 || die "qingyu-daemon 无法在这台 Mac 上运行（发布包仅支持 Apple 芯片；Intel 请从源码编译）"

download() { # url sha256 dest
  if [ -f "$3" ] && echo "$2  $3" | shasum -a 256 -c - >/dev/null 2>&1; then return; fi
  mkdir -p "$(dirname "$3")"
  curl -fL --retry 4 --retry-delay 3 --progress-bar "$1" -o "$3.part" || die "下载失败：$1"
  echo "$2  $3.part" | shasum -a 256 -c - >/dev/null || { rm -f "$3.part"; die "文件校验失败：$1"; }
  mv "$3.part" "$3"
}

find_squirrel() {
  for d in "/Library/Input Methods/Squirrel.app" "$HOME/Library/Input Methods/Squirrel.app"; do
    [ -d "$d" ] && { echo "$d"; return; }
  done
  # 未安装时返回空路径，让调用方进入首次安装流程。
  return 0
}
older_than() { [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -1)" = "$1" ]; }

if [ $files_only = 0 ]; then
  app=$(find_squirrel)
  current=$([ -n "$app" ] && /usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist" || echo 0)
  if older_than "$current" "$SQUIRREL_VERSION"; then
    say "安装官方鼠须管 ${SQUIRREL_VERSION}（需要管理员密码）"
    download "$SQUIRREL_URL" "$SQUIRREL_SHA256" "$tmp/Squirrel.pkg"
    pkgutil --check-signature "$tmp/Squirrel.pkg" >/dev/null || die "鼠须管安装包签名无效"
    sudo installer -pkg "$tmp/Squirrel.pkg" -target /
    app=$(find_squirrel); [ -n "$app" ] || die "鼠须管安装后仍未找到"
  else
    say "已安装鼠须管 $current"
  fi
  launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
fi

say "安装轻语后台到 $home"
mkdir -p "$home/bin"
# 先写新文件再改名：直接覆盖正在使用的可执行文件，会让 macOS 因签名缓存杀掉新进程。
cp "$daemon" "$home/bin/.qingyu-daemon.new" && mv -f "$home/bin/.qingyu-daemon.new" "$home/bin/qingyu-daemon"
if [ -n "$pkg" ]; then
  rm -rf "$home/llama"; cp -R "$pkg/llama" "$home/llama"
  mkdir -p "$home/asr"; cp -R "$pkg/asr/." "$home/asr/"
  if [ -d "$pkg/models" ]; then mkdir -p "$home/models"; cp -R "$pkg/models/." "$home/models/"; fi
elif [ ! -x "$home/llama/llama-server" ] && [ ! -x /opt/homebrew/bin/llama-server ]; then
  say "未找到 llama-server：AI 功能不会启用。可运行 brew install llama.cpp"
fi

if [ $models = 1 ]; then
  say "检查 AI 模型 Qwen3-0.6B"
  download "$QWEN_URL" "$QWEN_SHA256" "$home/models/Qwen3-0.6B-Q4_K_M.gguf"
fi
if [ $voice = 1 ]; then
  say "检查离线语音模型 SenseVoiceSmall"
  download "$ASR_BASE/model.int8.onnx" "$ASR_MODEL_SHA256" "$home/asr/model.int8.onnx"
  download "$ASR_BASE/tokens.txt" "$ASR_TOKENS_SHA256" "$home/asr/tokens.txt"
fi

say "部署雾凇拼音与轻语配置"
"$home/bin/qingyu-daemon" deploy --source "$payload" --user-dir "$rime_user"
if [ $files_only = 1 ]; then say "仅部署文件，完成"; exit 0; fi

say "注册后台开机自启"
mkdir -p "$(dirname "$agent")"
xml_home=$(printf '%s' "$home" | sed 's/&/\&amp;/g; s/</\&lt;/g')
cat > "$agent" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key><array><string>$xml_home/bin/qingyu-daemon</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
PLIST
plutil -lint "$agent" >/dev/null || die "生成的 LaunchAgent 无效"
# bootout 是异步的，旧实例没退干净时 bootstrap 会失败，等一等再试。
for i in 1 2 3 4 5 6; do
  launchctl bootstrap "gui/$(id -u)" "$agent" 2>/dev/null && break
  [ "$i" = 6 ] && die "无法启动后台服务，请查看 $home/logs/daemon.log"
  sleep 1
done
for i in 1 2 3 4 5 6 7 8 9 10; do
  curl -fs -m 1 http://127.0.0.1:18766/health >/dev/null && break
  [ "$i" = 10 ] && say "提醒：后台暂未响应，不影响打字，可查看 $home/logs/daemon.log"
  sleep 0.5
done

say "通知鼠须管重新部署（首次编译词库约需 10–30 秒）"
"$app/Contents/MacOS/Squirrel" --reload
cat <<'DONE'

安装完成。
  · 第一次安装鼠须管：请注销并重新登录，再到「系统设置 → 键盘 → 输入法」添加「鼠须管」。
  · Shift 切中英，- / = 翻页，Ctrl+. 切中英标点，Ctrl+/ 唤出 AI，F4 方案菜单。
  · 语音 Ctrl+Option+V：首次使用需允许麦克风；直接上屏还需在「辅助功能」里允许 qingyu-daemon。
DONE
