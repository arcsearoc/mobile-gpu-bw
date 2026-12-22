#!/usr/bin/env bash
# 交叉编译 android-helper/gpu_hwc.c → aarch64 Android 二进制。
# 需要 NDK（r25+）。产物：rust-gpu-bw/android-helper/gpu_hwc
set -euo pipefail
cd "$(dirname "$0")/.."

SRC="android-helper/gpu_hwc.c"
OUT="android-helper/gpu_hwc"

# 找 NDK
NDK="${ANDROID_NDK_HOME:-${ANDROID_NDK:-}}"
if [[ -z "$NDK" ]]; then
  for d in "$HOME/Library/Android/sdk/ndk" "$HOME/Android/Sdk/ndk" /opt/android-ndk; do
    if [[ -d "$d" ]]; then
      NDK="$(ls -1d "$d"/* 2>/dev/null | sort -V | tail -1)"
      break
    fi
  done
fi
if [[ -z "$NDK" || ! -d "$NDK" ]]; then
  echo "❌ 找不到 NDK。设置 ANDROID_NDK_HOME 或安装到 ~/Library/Android/sdk/ndk/" >&2
  exit 1
fi

PREBUILT="$NDK/toolchains/llvm/prebuilt"
case "$(uname -s)" in
  Darwin) HOST=darwin-x86_64 ;;
  Linux)  HOST=linux-x86_64 ;;
  *)      HOST=darwin-x86_64 ;;
esac
CC="$PREBUILT/$HOST/bin/aarch64-linux-android28-clang"
if [[ ! -x "$CC" ]]; then
  echo "❌ 找不到 $CC" >&2
  exit 1
fi

echo "→ NDK: $NDK"
"$CC" -O2 -pie -fPIE \
  -Wl,-z,max-page-size=16384 \
  -o "$OUT" "$SRC" -ldl
chmod 755 "$OUT"
echo "✅ $OUT ($(du -h "$OUT" | cut -f1))"
file "$OUT" 2>/dev/null || true