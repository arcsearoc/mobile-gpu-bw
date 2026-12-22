#!/usr/bin/env bash
# =============================================================================
# build-all.sh — mobile_gpu_bw 三端一键出包
#
#   dist/macos/mobile_gpu_bw.app     universal (x86_64 + arm64) .app，ad-hoc 签名
#   dist/linux/mobile_gpu_bw         x86_64 ELF
#   dist/linux/mobile-gpu-bw_1.0_amd64.deb
#   dist/windows/mobile_gpu_bw.exe   mingw 交叉编译
#
# 脚本内容：
#   1. android-helper/gpu_hwc 缺失时用 NDK 现编
#   2. assets/icons/logo-1024.png → AppIcon.iconset → AppIcon.icns（iconutil）
#   3. cargo build --release 两架构 macOS + lipo 合并 + .app 打包 + codesign
#   4. cargo build Linux（x86_64-linux-gnu-gcc 链接）+ desktop/hicolor + dpkg-deb
#   5. cargo build Windows（mingw gcc 链接）
#   6. 字节级搜索验证三端产物都内嵌 gpu_hwc 的 15,136 字节序列
#
# 用法：./scripts/build-all.sh [macos|linux|windows]
# =============================================================================
set -uo pipefail
cd "$(dirname "$0")/.."

ONLY="${1:-}"
DIST="dist"
PKG_NAME="mobile_gpu_bw"
DEB_NAME="mobile-gpu-bw"
VERSION="1.0"
ARCH="amd64"

GREEN='\033[0;32m'; RED='\033[0;31m'; YELLOW='\033[1;33m'; NC='\033[0m'
ok()   { echo -e "${GREEN}✅ $*${NC}"; }
bad()  { echo -e "${RED}❌ $*${NC}"; }
warn() { echo -e "${YELLOW}⚠ $*${NC}"; }

rm -rf "$DIST"
mkdir -p "$DIST"

# -----------------------------------------------------------------------------
# 0. android-helper/gpu_hwc（aarch64 ELF，15,136 B）——缺失就现编
# -----------------------------------------------------------------------------
if [[ ! -f android-helper/gpu_hwc ]]; then
  echo "🔧 gpu_hwc 不存在，尝试 NDK 交叉编译…"
  ./scripts/build-android.sh || warn "gpu_hwc 编译失败（内嵌块将为空）"
fi
[[ -f android-helper/gpu_hwc ]] || bad "android-helper/gpu_hwc 缺失！"
HELPER_SIZE=$(stat -f%z android-helper/gpu_hwc 2>/dev/null || stat -c%s android-helper/gpu_hwc)
echo "📦 gpu_hwc：$HELPER_SIZE 字节"

# -----------------------------------------------------------------------------
# 1. AppIcon.icns（macOS .app 图标）
# -----------------------------------------------------------------------------
ICNS="$DIST/AppIcon.icns"
if [[ -f assets/icons/logo-1024.png ]]; then
  ICONSET="$DIST/AppIcon.iconset"
  rm -rf "$ICONSET"; mkdir -p "$ICONSET"
  for s in 16 32 64 128 256 512; do
    # logo-<s>.png 已存在；@2x 用两倍尺寸文件顶替（iconutil 要求命名规则）
    cp "assets/icons/logo-${s}.png"      "$ICONSET/icon_${s}x${s}.png"
    case $s in
      16)  cp assets/icons/logo-32.png   "$ICONSET/icon_16x16@2x.png" ;;
      32)  cp assets/icons/logo-64.png   "$ICONSET/icon_32x32@2x.png" ;;
      128) cp assets/icons/logo-256.png  "$ICONSET/icon_128x128@2x.png" ;;
      256) cp assets/icons/logo-512.png  "$ICONSET/icon_256x256@2x.png" ;;
      512) cp assets/icons/logo-1024.png "$ICONSET/icon_512x512@2x.png" ;;
    esac
  done
  # 64px 是 logo 特有尺寸，iconset 不需要它（128@2x 已覆盖）
  rm -f "$ICONSET/icon_64x64.png"
  iconutil -c icns "$ICONSET" -o "$ICNS" && ok "AppIcon.icns 生成" || warn "icns 生成失败，.app 用默认图标"
  rm -rf "$ICONSET"
else
  warn "assets/icons/logo-1024.png 缺失，跳过 icns"
fi

# -----------------------------------------------------------------------------
# 2. macOS：两架构 release + lipo + .app + ad-hoc 签名
# -----------------------------------------------------------------------------
build_macos() {
  echo ""
  echo "================ macOS (universal) ================"
  local fail=0
  for t in aarch64-apple-darwin x86_64-apple-darwin; do
    if ! cargo build --release --target "$t" 2>&1 | tail -3; then
      warn "$t 编译失败（rustup target add $t？）"; fail=1
    fi
  done
  [[ $fail -eq 0 ]] || return 1

  local app="$DIST/macos/${PKG_NAME}.app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  lipo -create \
    "target/aarch64-apple-darwin/release/$PKG_NAME" \
    "target/x86_64-apple-darwin/release/$PKG_NAME" \
    -output "$app/Contents/MacOS/$PKG_NAME" || return 1

  [[ -f "$ICNS" ]] && cp "$ICNS" "$app/Contents/Resources/AppIcon.icns"

  cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>            <string>mobile_gpu_bw</string>
  <key>CFBundleDisplayName</key>     <string>GPU Bandwidth</string>
  <key>CFBundleIdentifier</key>      <string>com.mobile.gpu.bw</string>
  <key>CFBundleVersion</key>         <string>1.0</string>
  <key>CFBundleShortVersionString</key><string>1.0</string>
  <key>CFBundleExecutable</key>      <string>mobile_gpu_bw</string>
  <key>CFBundleIconFile</key>        <string>AppIcon</string>
  <key>CFBundlePackageType</key>     <string>APPL</string>
  <key>LSMinimumSystemVersion</key>  <string>11.0</string>
  <key>NSHighResolutionCapable</key> <true/>
</dict>
</plist>
PLIST

  codesign --force --deep -s - "$app" && ok "macOS .app 签名完成" || warn "codesign 失败（继续）"
  lipo -info "$app/Contents/MacOS/$PKG_NAME"
}

# -----------------------------------------------------------------------------
# 3. Linux：x86_64 release + desktop/hicolor + deb
# -----------------------------------------------------------------------------
build_linux() {
  echo ""
  echo "================ Linux (x86_64) ================"
  if ! cargo build --release --target x86_64-unknown-linux-gnu 2>&1 | tail -3; then
    warn "Linux 编译失败（需要 messense/macos-cross-toolchains）"; return 1
  fi

  local bin="$DIST/linux/$PKG_NAME"
  mkdir -p "$DIST/linux"
  cp "target/x86_64-unknown-linux-gnu/release/$PKG_NAME" "$bin"

  # ---- deb 打包 ----
  local root="$DIST/deb-root"
  rm -rf "$root"; mkdir -p \
    "$root/usr/local/bin" \
    "$root/usr/share/applications" \
    "$root/usr/share/icons/hicolor/256x256/apps" \
    "$root/DEBIAN"

  cp "$bin" "$root/usr/local/bin/$PKG_NAME"

  cat > "$root/usr/share/applications/mobile-gpu-bw.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=GPU Bandwidth
Comment=Android GPU bandwidth monitor (Adreno KGSL / Mali kbase)
Exec=/usr/local/bin/mobile_gpu_bw
Icon=mobile-gpu-bw
Terminal=false
Categories=Development;Monitor;
DESKTOP

  [[ -f assets/icons/logo-256.png ]] && cp assets/icons/logo-256.png \
    "$root/usr/share/icons/hicolor/256x256/apps/mobile-gpu-bw.png"

  cat > "$root/DEBIAN/control" <<CONTROL
Package: $DEB_NAME
Version: $VERSION
Architecture: $ARCH
Maintainer: xiaohei <xiaohei@local>
Description: Android GPU bandwidth monitor (egui)
 Adreno KGSL group 13/16 + Mali kbase HWCNT. Embeds gpu_hwc helper,
 pushes to /data/local/tmp over adb and plots busy/read/write in real time.
CONTROL

  dpkg-deb --build --root-owner-group "$root" \
    "$DIST/linux/${DEB_NAME}_${VERSION}_${ARCH}.deb" && ok "deb 打包完成" || return 1
  rm -rf "$root"
}

# -----------------------------------------------------------------------------
# 4. Windows：mingw 交叉编译
# -----------------------------------------------------------------------------
build_windows() {
  echo ""
  echo "================ Windows (x86_64 mingw) ================"
  if ! cargo build --release --target x86_64-pc-windows-gnu 2>&1 | tail -3; then
    warn "Windows 编译失败（brew install mingw-w64）"; return 1
  fi
  mkdir -p "$DIST/windows"
  cp "target/x86_64-pc-windows-gnu/release/$PKG_NAME.exe" "$DIST/windows/$PKG_NAME.exe"
}

# -----------------------------------------------------------------------------
# 5. 字节级验证：三端产物都含 gpu_hwc 完整序列（python bytes find）
# -----------------------------------------------------------------------------
verify_embedded() {
  echo ""
  echo "================ 内嵌 gpu_hwc 校验 ================"
  python3 - "$HELPER_SIZE" <<'PYEOF'
import sys, pathlib
size = int(sys.argv[1])
helper = pathlib.Path("android-helper/gpu_hwc").read_bytes()
assert len(helper) == size, f"helper {len(helper)} != {size}"

targets = [
    ("macOS",  "dist/macos/mobile_gpu_bw.app/Contents/MacOS/mobile_gpu_bw"),
    ("Linux",  "dist/linux/mobile_gpu_bw"),
    ("Windows","dist/windows/mobile_gpu_bw.exe"),
]
fail = False
for name, path in targets:
    p = pathlib.Path(path)
    if not p.exists():
        print(f"  ✗ {name}: {path} 不存在"); fail = True; continue
    blob = p.read_bytes()
    off = blob.find(helper)
    if off >= 0:
        print(f"  ✓ {name}: {len(blob):,} B，gpu_hwc 完整内嵌 @ offset {off:,}")
    else:
        # 退化：找 ELF 头做部分匹配提示
        head = helper[:64]
        hint = blob.find(head)
        print(f"  ✗ {name}: 未找到完整 {size} B 序列（ELF 头 @ {hint:,}）"); fail = True
sys.exit(1 if fail else 0)
PYEOF
}

# -----------------------------------------------------------------------------
# 执行
# -----------------------------------------------------------------------------
[[ -z "$ONLY" || "$ONLY" == "macos" ]]   && build_macos   || true
[[ -z "$ONLY" || "$ONLY" == "linux" ]]   && build_linux   || true
[[ -z "$ONLY" || "$ONLY" == "windows" ]] && build_windows || true

if [[ -z "$ONLY" ]]; then
  verify_embedded || warn "有产物缺内嵌块！"
fi

echo ""
echo "================ 产物清单 ================"
find "$DIST" -type f \( -name "$PKG_NAME" -o -name "*.exe" -o -name "*.deb" -o -name "*.icns" \) -exec ls -la {} \;
ok "build-all.sh 完成"
