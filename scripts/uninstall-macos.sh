#!/bin/bash
# 卸载轻语。鼠须管本体、你的词频和用户词典都会保留；安装前的配置会被恢复。
#   ./uninstall-macos.sh           保留已下载的模型
#   ./uninstall-macos.sh --purge   连模型一起删除
#   （--files-only：不动后台服务和鼠须管，测试用）
set -euo pipefail
purge=0; files_only=0
for arg in "$@"; do
  case $arg in
    --purge) purge=1 ;;
    --files-only) files_only=1 ;;
    *) sed -n '2,5p' "$0"; exit 2 ;;
  esac
done
LABEL=org.qingyu.daemon
home=${QINGYU_HOME:-$HOME/Library/Application Support/Qingyu}
rime_user=${RIME_USER_DIR:-$HOME/Library/Rime}
[ -n "$home" ] && [ "$home" != / ] && [ "$home" != "$HOME" ] || { echo "QINGYU_HOME 不合法" >&2; exit 1; }

if [ $files_only = 0 ]; then
  launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
  rm -f "$HOME/Library/LaunchAgents/$LABEL.plist"
fi
if [ -x "$home/bin/qingyu-daemon" ]; then
  "$home/bin/qingyu-daemon" undeploy --user-dir "$rime_user"
elif [ -f "$rime_user/qingyu-manifest.json" ]; then
  echo "找不到 $home/bin/qingyu-daemon，无法清理 ${rime_user}；请先重新运行安装脚本再卸载" >&2; exit 1
fi
for d in bin llama ipc run logs; do rm -rf "${home:?}/$d"; done
rm -f "$home/config.json" "$home/asr/sherpa-onnx-offline"
rmdir "$home/asr" 2>/dev/null || true
if [ $purge = 1 ]; then
  rm -rf "${home:?}/models" "${home:?}/asr"
elif [ -d "$home/models" ]; then
  echo "模型保留在 ${home}（加 --purge 可一并删除）"
fi
rmdir "$home" 2>/dev/null || true
if [ $files_only = 0 ]; then
  for app in "/Library/Input Methods/Squirrel.app" "$HOME/Library/Input Methods/Squirrel.app"; do
    if [ -d "$app" ]; then "$app/Contents/MacOS/Squirrel" --reload; fi
  done
fi
echo "轻语已卸载。鼠须管仍可正常使用。"
