#!/usr/bin/env bash
# 打安卓安装包（调试签名，可直接装到手机上试）。
#
# 这一步只负责「出裸包」：`tauri android build` 产出一个 universal debug APK，
# 里面的 `libdiorama_ui_lib.so` 带着全部调试符号（约 376 MB）。瘦身与重新打包
# 在 `scripts/package-android.sh` 里 —— 想做能装进手机的包就走那一个。
#
# 用法：
#   scripts/build-android.sh                # aarch64，调试包
#   scripts/build-android.sh --target all   # 四种 ABI 都打（很慢，包也大）
#
# 环境（JDK / SDK / NDK 定位，以及本机四个坑的绕法）全在
# `scripts/lib/android-env.sh`：同一份逻辑被打包脚本复用，所以两处不会分叉。
# 换机器时用 `DIORAMA_ANDROID_TOOLS` 或逐项 `JAVA_HOME` / `ANDROID_HOME` /
# `NDK_HOME` 覆盖即可。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/android-env.sh
source "$ROOT/scripts/lib/android-env.sh"

TARGET="aarch64"
EXTRA=()
while [ $# -gt 0 ]; do
  case "$1" in
    --target) TARGET="$2"; shift 2 ;;
    --target=*) TARGET="${1#*=}"; shift ;;
    *) EXTRA+=("$1"); shift ;;
  esac
done

TC="$ANDROID_LLVM_BIN"
MIN_SDK="$ANDROID_MIN_SDK"

echo "JAVA_HOME      = $JAVA_HOME"
echo "ANDROID_HOME   = $ANDROID_HOME"
echo "NDK_HOME       = $NDK_HOME"
echo "GRADLE_USER_HOME = $GRADLE_USER_HOME"
echo "LD_PRELOAD     = ${LD_PRELOAD:-<未启用>}"
echo "target         = $TARGET"

cd "$ROOT/frontend"
exec env \
  "CC_aarch64-linux-android=$TC/aarch64-linux-android${MIN_SDK}-clang" \
  "CXX_aarch64-linux-android=$TC/aarch64-linux-android${MIN_SDK}-clang++" \
  "AR_aarch64-linux-android=$TC/llvm-ar" \
  "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$TC/aarch64-linux-android${MIN_SDK}-clang" \
  npx --no-install tauri android build --debug --target "$TARGET" --apk "${EXTRA[@]+"${EXTRA[@]}"}"
