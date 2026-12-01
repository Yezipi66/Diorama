#!/usr/bin/env bash
# 打安卓安装包。
#
# 这一步只负责「出裸包」：`tauri android build` 产出一个 universal APK。
#
# - 默认 `--debug`：`libdiorama_ui_lib.so` 带全部调试符号（约 376 MB）。瘦身与
#   重新打包在 `scripts/package-android.sh` 里 —— 想做能装进手机的包就走那一个。
# - `--release`：发布包，AGP 自己 strip，**并且必须签名**。签名凭据从
#   `scripts/lib/android-signing.sh` 约定的位置读（默认 `~/.diorama-signing/`），
#   仓库里不出现密钥。没有凭据时直接失败，不产出一个「看着像发布包」的未签名包。
#
# 用法：
#   scripts/build-android.sh                # aarch64，调试包
#   scripts/build-android.sh --release      # aarch64，发布包
#   scripts/build-android.sh --target all   # 四种 ABI 都打（很慢，包也大）
#
# 注意 `--release` 是本脚本的参数，不是 tauri CLI 的：tauri 以 release 为默认，
# 只认 `--debug`。这里转换一层，免得调用方记住哪边是默认值。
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
PROFILE="debug"
EXTRA=()
while [ $# -gt 0 ]; do
  case "$1" in
    --target) TARGET="$2"; shift 2 ;;
    --target=*) TARGET="${1#*=}"; shift ;;
    --release) PROFILE="release"; shift ;;
    --debug) PROFILE="debug"; shift ;;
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
echo "profile        = $PROFILE"

if [ "$PROFILE" = "release" ]; then
  # shellcheck source=lib/android-signing.sh
  source "$ROOT/scripts/lib/android-signing.sh"
  android_prepare_signing
fi

cd "$ROOT/frontend"
# tauri CLI 没有 `--release`：release 是默认行为，`--debug` 才是开关。传 `--release`
# 会被当成多余参数直接报 `unexpected argument`，所以在数组里显式分支。
PROFILE_FLAG=()
if [ "$PROFILE" = "debug" ]; then
  PROFILE_FLAG=(--debug)
fi
exec env \
  "CC_aarch64-linux-android=$TC/aarch64-linux-android${MIN_SDK}-clang" \
  "CXX_aarch64-linux-android=$TC/aarch64-linux-android${MIN_SDK}-clang++" \
  "AR_aarch64-linux-android=$TC/llvm-ar" \
  "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$TC/aarch64-linux-android${MIN_SDK}-clang" \
  npx --no-install tauri android build "${PROFILE_FLAG[@]+"${PROFILE_FLAG[@]}"}" --target "$TARGET" --apk "${EXTRA[@]+"${EXTRA[@]}"}"
