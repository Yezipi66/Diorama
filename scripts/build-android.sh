#!/usr/bin/env bash
# 打安卓安装包（调试签名，可直接装到手机上试）。
#
# 为什么要有这个脚本，而不是一条 `npx tauri android build`：
# 本机没有装 Android Studio，JDK / SDK / NDK 都在一个非标准目录里；再加上
# 本机内核有三处「不允许的操作」会逐条打穿构建链路（下面 TROUBLE 三条都踩过）。
# 这些都不该由下一个人重新发现一次，所以全部固化在这里。
#
# 用法：
#   scripts/build-android.sh                # aarch64，调试包
#   scripts/build-android.sh --target all   # 四种 ABI 都打（很慢，包也大）
#
# 前置：下面三个目录必须存在（默认值见 TOOLS）。换机器时用环境变量覆盖：
#   DIORAMA_ANDROID_TOOLS   JDK / SDK / NDK 所在的父目录
#   JAVA_HOME ANDROID_HOME NDK_HOME  逐项覆盖
#
# ── TROUBLE 1：cargo 的 registry 不能落在 ~/.cargo ────────────────────────────
# 本机 `~/.cargo` 属 root 且不可改时间戳，cargo 解包 crate 会失败。
#   → CARGO_HOME 指到项目内 .workbuddy/cargo-home。
#
# ── TROUBLE 2：Gradle 默认的 caches 目录写不进 metadata.bin ───────────────────
# 某些 transforms 子目录的 metadata.bin 无论怎么建都被拒（同目录换文件名就正常），
# 表现是 `Could not write workspace metadata to .../transforms/<hash>/metadata.bin`。
#   → GRADLE_USER_HOME 换到项目内 .workbuddy/gradle，并关掉文件系统监视
#     （要写 workspace metadata 的正是 VFS 监视那条路径）。
#
# ── TROUBLE 3：本机内核拒绝「按指定时间戳改文件时间」──────────────────────────
# 同一个 utimensat：传 NULL（改成当前时间）放行，传显式 timespec 就 EPERM；
# Java 走的是 futimens(fd)，必然失败。AGP 合并资源用
# `Files.copy(..., COPY_ATTRIBUTES)`，于是 `:app:package*Resources` 整段挂掉，
# 报的却是 `values.xml: 不允许的操作`，看不出和资源合并有关。
#   → scripts/android-utime-shim.c 编成 .so，LD_PRELOAD 进去，只把该调用的
#     EPERM 咽掉（其他 errno 原样返回，不掩盖真故障）。
#     同一个 shim 顺手治好 cargo 的 `failed to set mtime` 与 mv/cp -a 的时间戳报错。
#
# ── TROUBLE 4：Android SDK 目录自带一个「假」source.properties ───────────────
# `$ANDROID_HOME/source.properties` 一旦存在，AGP 与 sdkmanager 都会把 SDK 根
# 当成一个 legacy 包解析成功，于是**不再往下扫** platforms/ 与 build-tools/，
# 报 `Failed to find target with hash string 'android-36'`（配置里明明写着 36）。
#   → 这里启动前先把它挪走（不是删，见 RETIRED 目录）。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOOLS="${DIORAMA_ANDROID_TOOLS:-$HOME/.workbuddy/toolchains}"

export JAVA_HOME="${JAVA_HOME:-$TOOLS/jdk-17.0.2}"
export ANDROID_HOME="${ANDROID_HOME:-$TOOLS/android-sdk}"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export NDK_HOME="${NDK_HOME:-$ANDROID_HOME/ndk/27.3.13750724}"
# cargo 的 registry 必须落在可写处（TROUBLE 1）。
export CARGO_HOME="$ROOT/.workbuddy/cargo-home"
# Gradle 的 cache 根必须换掉，并关掉 VFS 监视（TROUBLE 2）。
export GRADLE_USER_HOME="$ROOT/.workbuddy/gradle-build"
export GRADLE_OPTS="${GRADLE_OPTS:-} -Dorg.gradle.vfs.watch=false -Dorg.gradle.configuration-cache=false"
# /tmp 是 10M 的 tmpfs，cargo 与 gradle 的临时文件会把它撑满。
export TMPDIR="$ROOT/.workbuddy/tmp"
# Gradle 默认把 ~ 当 /root（`/root/.android` 不可写），显式指回来。
export JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$TMPDIR -Duser.home=$HOME"

RETIRED="$TMPDIR/retired"
mkdir -p "$CARGO_HOME" "$GRADLE_USER_HOME" "$TMPDIR" "$RETIRED"

# TROUBLE 4：SDK 根上的 source.properties 会让整棵 SDK 失明。
if [ -f "$ANDROID_HOME/source.properties" ]; then
  echo "注意：挪走 $ANDROID_HOME/source.properties（它会让 platforms/ 不被识别）"
  mv "$ANDROID_HOME/source.properties" "$RETIRED/android-sdk-source.properties" 2>/dev/null || true
fi

# TROUBLE 3：把 utime shim 编出来并预加载。
SHIM_SRC="$ROOT/scripts/android-utime-shim.c"
SHIM_SO="$TMPDIR/android-utime-shim.so"
if command -v cc >/dev/null 2>&1; then
  # 源码没变就不重编，省掉每次几秒。
  if [ ! -f "$SHIM_SO" ] || [ "$SHIM_SRC" -nt "$SHIM_SO" ]; then
    cc -O2 -shared -fPIC -o "$SHIM_SO" "$SHIM_SRC" -ldl
  fi
  export LD_PRELOAD="$SHIM_SO"
else
  echo "警告：没有 C 编译器，utime shim 未启用；资源合并很可能失败（见文件头 TROUBLE 3）" >&2
fi

# 用户级 gradle.properties：项目里那份 gradle.properties 已经写了
# configuration-cache=true 与 -Xmx2048m，本机内存不够，改这里压不住，只补
# 「不写 workspace metadata」这一条。
if ! grep -qs '^org.gradle.vfs.watch=' "$GRADLE_USER_HOME/gradle.properties"; then
  echo 'org.gradle.vfs.watch=false' >> "$GRADLE_USER_HOME/gradle.properties"
fi

TARGET="aarch64"
EXTRA=()
while [ $# -gt 0 ]; do
  case "$1" in
    --target) TARGET="$2"; shift 2 ;;
    --target=*) TARGET="${1#*=}"; shift ;;
    *) EXTRA+=("$1"); shift ;;
  esac
done

# NDK 的 clang 必须显式指给 cc / ring：安卓的 clang 不在 PATH 上，
# 不指就会在 `ring` 的构建脚本里报「找不到 C 编译器」。
TC="$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
MIN_SDK=24   # 与 gen/android/app/build.gradle.kts 的 minSdk 一致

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
