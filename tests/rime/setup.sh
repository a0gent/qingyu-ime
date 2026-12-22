#!/usr/bin/env bash
# 下载官方 Squirrel 1.1.2（取其 librime / librime-lua / 共享数据）与 librime 头文件，
# 编译测试驱动。产物全部放进 $1（默认 target/rime-test），不安装任何东西。
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
out=${1:-$root/target/rime-test}
mkdir -p "$out"; out=$(cd "$out" && pwd)

fetch() { # url sha256 file
  [ -f "$out/$3" ] && echo "$2  $out/$3" | shasum -a 256 -c - >/dev/null 2>&1 && return
  curl -fL --retry 4 --retry-delay 3 -sS "$1" -o "$out/$3.part"
  echo "$2  $out/$3.part" | shasum -a 256 -c - >/dev/null || { echo "校验失败: $1" >&2; exit 1; }
  mv "$out/$3.part" "$out/$3"
}
fetch https://github.com/rime/squirrel/releases/download/1.1.2/Squirrel-1.1.2.pkg \
  614746013212937623d5bbab9901e9c43d1ec937aa32307d6b6092a05e308287 squirrel.pkg
fetch https://github.com/rime/librime/releases/download/1.16.0/rime-a251145-macOS-universal.tar.bz2 \
  e4c9a8767a456f2550f1242921b7656c6e6be088c89a921274bd5d4404f58b99 librime.tar.bz2
# Rust 的 CI 缓存可能只恢复 target 下展开目录的一部分，始终从校验过的安装包重新展开。
rm -rf "$out/pkg"
pkgutil --expand-full "$out/squirrel.pkg" "$out/pkg"
tar -xjf "$out/librime.tar.bz2" -C "$out" dist/include
app=$(find "$out/pkg" -maxdepth 4 -name Squirrel.app | head -1)

rm -rf "$out/shared"; cp -R "$app/Contents/SharedSupport" "$out/shared"
cp "$root/tests/rime/weasel-0.18.0.yaml" "$out/shared/weasel.yaml"   # 让两端皮肤补丁都真实编译一遍
clang -O1 -Wall -I"$out/dist/include" "$root/tests/rime/rime_driver.c" \
  "$app/Contents/Frameworks/librime.1.dylib" -Wl,-rpath,"$app/Contents/Frameworks" -o "$out/driver"
echo "$out"
