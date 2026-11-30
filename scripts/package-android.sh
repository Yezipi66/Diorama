#!/usr/bin/env bash
# 出一个能装进手机的 arm64 调试包：裸包 → 剥离调试符号 → 重新打包 → 校验。
#
# # 为什么要剥离
#
# debug 的 Rust 动态库带全部调试符号（约 367 MiB），`tauri android build` 直接
# 产出的 universal APK 是 376 MB —— 装得上，但传不动、也看不出是不是这次构建的。
# `llvm-strip --strip-debug` 之后 78 MB，APK 约 87 MB。
#
# **这一步只对 debug 包有意义**：release 构建 AGP 自己会 strip。所以这条链刻意
# 不带 `--release`；正式的发布包要走签名配置那条路，别在这里加一个看着像
# release 其实是 debug 签名的分支。
#
# # 为什么要重新打包，而不是改 APK
#
# debug 构建里 `jniLibs.keepDebugSymbols` 把 `.so` 原样打进包，唯一干净的入口是
# 换掉 `jniLibs` 里的文件、让 AGP 再打一次。于是这里跑
# `assembleUniversalDebug` 并**跳过 rust 任务** —— 不跳过的话，它们会用 `target/`
# 里那份未剥离的库覆盖回来，产物又变回 376 MB。
#
# 任务名不写死：`rustBuild<Abi><Profile>` 由 tauri 的 gradle 插件注册，插件升级
# 会改名。这里从 `gradlew :app:tasks --all` 现查现排；查不到就报错停下 ——
# 静默产出一个 376 MB 的包比失败更糟。
#
# # 用法
#
#   scripts/package-android.sh              # 全链：出裸包 → 瘦身 → 打包 → 校验
#   scripts/package-android.sh --no-build   # 复用已有的裸包与 .so（改打包逻辑时用）
#   scripts/package-android.sh --out DIR    # 产物目录，默认 dist-android
#
# 环境全在 `scripts/lib/android-env.sh`，与 `build-android.sh` 共用。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# shellcheck source=lib/android-env.sh
source "$ROOT/scripts/lib/android-env.sh"

DO_BUILD=1
OUT="$ROOT/dist-android"
while [ $# -gt 0 ]; do
  case "$1" in
    --no-build) DO_BUILD=0; shift ;;
    --out) OUT="$2"; shift 2 ;;
    --out=*) OUT="${1#*=}"; shift ;;
    -h|--help) sed -n '1,30p' "$0"; exit 0 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

ANDROID_DIR="$ROOT/frontend/src-tauri/gen/android"
APP_DIR="$ANDROID_DIR/app"
JNI_DIR="$APP_DIR/src/main/jniLibs/arm64-v8a"
SO_NAME="libdiorama_ui_lib.so"
SO_SRC="$ROOT/frontend/src-tauri/target/aarch64-linux-android/debug/$SO_NAME"
APK_OUT="$APP_DIR/build/outputs/apk/universal/debug/app-universal-debug.apk"
STAGE="$TMPDIR/apk-stage"

human() { du -h "$1" | cut -f1; }

# dist 落后于源码就停下。这一条来自一次真实的失误：改完文案直接 `--no-build`
# 打包，包里带的还是上一次的界面，而验收（包名 / 权限 / 哈希在库）全绿。
# 在剥离之前查一次，`--no-build` 时几秒就能红；全链路径在构建之后还有一次。
check_dist_fresh() {
  [ -d "$ROOT/frontend/src" ] || return 0
  [ -f "$ROOT/frontend/dist/index.html" ] || return 0
  local stale
  stale=$(find "$ROOT/frontend/src" -newer "$ROOT/frontend/dist/index.html" -type f \
    \( -name '*.ts' -o -name '*.tsx' -o -name '*.css' \) -print -quit)
  if [ -n "$stale" ]; then
    echo "frontend/dist 落后于源码：${stale#"$ROOT/"} 比 dist 新。" >&2
    echo "先跑 npm run build（去掉 --no-build 时脚本会自己跑），否则包里是旧界面。" >&2
    exit 1
  fi
}

if [ "$DO_BUILD" = "0" ]; then
  check_dist_fresh
fi

# ── 1. 出裸包 ────────────────────────────────────────────────────────────────
if [ "$DO_BUILD" = "1" ]; then
  echo "== 1/6 出裸包（tauri android build --debug --target aarch64）"
  bash "$ROOT/scripts/build-android.sh" --target aarch64
else
  echo "== 1/6 跳过出裸包（--no-build）"
fi

if [ ! -f "$SO_SRC" ]; then
  echo "找不到 $SO_SRC —— 先跑一次 scripts/build-android.sh，或者去掉 --no-build。" >&2
  exit 1
fi

# ── 2. 剥离（在副本上做，不动 target/ 里那份）────────────────────────────────
# 直接 strip 原件会让下一次 cargo 增量构建看到一个「被换过心脏」的产物；
# 而且 jniLibs 里那个是指向 target/ 的符号链接，就地写会顺着链接改到原件。
echo "== 2/6 剥离调试符号"
mkdir -p "$STAGE"
cp -f "$SO_SRC" "$STAGE/$SO_NAME"
BEFORE=$(stat -c %s "$STAGE/$SO_NAME")
STRIP="$ANDROID_LLVM_BIN/llvm-strip"
if [ ! -x "$STRIP" ]; then
  echo "找不到 llvm-strip：$STRIP（NDK_HOME 指错了？）" >&2
  exit 1
fi
"$STRIP" --strip-debug "$STAGE/$SO_NAME"
AFTER=$(stat -c %s "$STAGE/$SO_NAME")
echo "   $SO_NAME：$((BEFORE / 1024 / 1024)) MiB → $((AFTER / 1024 / 1024)) MiB"
if [ "$AFTER" -ge "$BEFORE" ]; then
  echo "剥离之后没有变小，说明 strip 没生效 —— 停下。" >&2
  exit 1
fi

# ── 3. 换掉 jniLibs 里那份（先删符号链接，再拷，避免写穿到 target）──────────
echo "== 3/6 换掉 jniLibs 里的库"
# 用 `/bin/rm` 而不是 `rm`：某些环境把 `rm` 包成「移入回收站」的包装器，
# 那样这一步会把 366 MiB 的库复制进回收站再复制回来，磁盘直接吃紧。
/bin/rm -f "$JNI_DIR/$SO_NAME"
cp -f "$STAGE/$SO_NAME" "$JNI_DIR/$SO_NAME"
if [ -L "$JNI_DIR/$SO_NAME" ]; then
  echo "$JNI_DIR/$SO_NAME 还是符号链接，拷贝没有落地 —— 停下。" >&2
  exit 1
fi

# ── 4. 重新打包（跳过 rust 任务）─────────────────────────────────────────────
echo "== 4/6 重新打包（assembleUniversalDebug）"
TASKS_LOG="$TMPDIR/gradle-tasks.log"
( cd "$ANDROID_DIR" && ./gradlew -q :app:tasks --all ) > "$TASKS_LOG" 2>&1 || true
# 不用进程替换（`< <(…)`）：有些受限环境没有 /dev/fd，读到的是空管道。
grep -oE '^rustBuild[A-Za-z0-9]+Debug' "$TASKS_LOG" | sort -u > "$TMPDIR/rust-tasks.txt" || true
mapfile -t RUST_TASKS < "$TMPDIR/rust-tasks.txt"
if [ "${#RUST_TASKS[@]}" -eq 0 ]; then
  echo "查不到 rustBuild*Debug 任务名，无法保证用剥离后的库（会把 target/ 里未剥离的那份打进去）。" >&2
  echo "任务清单见 $TASKS_LOG；插件改名后请更新这里的匹配。" >&2
  exit 1
fi
EXCLUDES=()
for task in "${RUST_TASKS[@]}"; do EXCLUDES+=(-x "$task"); done
echo "   跳过：${RUST_TASKS[*]}"
/bin/rm -f "$APK_OUT"
( cd "$ANDROID_DIR" && ./gradlew :app:assembleUniversalDebug "${EXCLUDES[@]}" )
if [ ! -f "$APK_OUT" ]; then
  echo "打包结束但没有产物：$APK_OUT" >&2
  exit 1
fi

# ── 5. 校验 ─────────────────────────────────────────────────────────────────
echo "== 5/6 校验"
APKSIGNER=$(find "$ANDROID_HOME/build-tools" -maxdepth 2 -name apksigner -type f | sort -V | tail -1)
AAPT2=$(find "$ANDROID_HOME/build-tools" -maxdepth 2 -name aapt2 -type f | sort -V | tail -1)
if [ -z "$APKSIGNER" ] || [ -z "$AAPT2" ]; then
  echo "build-tools 里找不到 apksigner / aapt2，没法校验。" >&2
  exit 1
fi

"$APKSIGNER" verify --print-certs "$APK_OUT" | sed -n '1,3p'

BADGING="$TMPDIR/badging.txt"
"$AAPT2" dump badging "$APK_OUT" > "$BADGING"
PKG=$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" "$BADGING" | head -1)
LABEL=$(sed -n "s/^application-label:'\([^']*\)'.*/\1/p" "$BADGING" | head -1)
ABIS=$(sed -n "s/^native-code: \(.*\)/\1/p" "$BADGING" | head -1)
echo "   包名 = $PKG；名称 = $LABEL；ABI = ${ABIS:-<无>}"
if [ "$PKG" != "com.diorama.app" ] || [ "$LABEL" != "Diorama" ]; then
  echo "包名或名称不对：期望 com.diorama.app / Diorama。" >&2
  exit 1
fi
if [ "$ABIS" != "'arm64-v8a'" ]; then
  echo "ABI 不是单一的 arm64-v8a（$ABIS）—— 这个包不该有别的架构。" >&2
  exit 1
fi

# 权限闸门：多一条申请就是一次信任成本，且用户第一眼看到的就是它。
PERMS=$(sed -n "s/^uses-permission: name='\([^']*\)'.*/\1/p" "$BADGING")
echo "   权限：$(echo "$PERMS" | tr '\n' ' ')"
EXTRA_PERMS=$(echo "$PERMS" | grep -vE '^(android\.permission\.INTERNET|com\.diorama\.app\.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION)$' || true)
if [ -n "$EXTRA_PERMS" ]; then
  echo "出现了预期之外的权限：" >&2
  echo "$EXTRA_PERMS" >&2
  exit 1
fi

# 前端产物：APK 里的界面来自 .so 内嵌的 dist。构建顺序错了（比如先 cargo build
# 再 npm build）就会装进去一份旧界面，而包本身完全正常 —— 只有比对哈希看得出来。
# 这里再查一次 dist 是否落后于源码（全链路径刚构建过，这一步是为了 `--no-build`
# 与「构建之后又改了源码」两种情况）。
check_dist_fresh
ASSET=$(ls -1 "$ROOT"/frontend/dist/assets/index-*.js 2>/dev/null | head -1)
if [ -z "$ASSET" ]; then
  echo "找不到 frontend/dist/assets/index-*.js —— 前端还没构建。" >&2
  exit 1
fi
ASSET_NAME=$(basename "$ASSET")
if [ "$(grep -ac "$ASSET_NAME" "$STAGE/$SO_NAME" || true)" -eq 0 ]; then
  echo "APK 里嵌的界面不是当前 dist（找不到 $ASSET_NAME）。先 npm run build 再重新出包。" >&2
  exit 1
fi
echo "   前端产物 = $ASSET_NAME（已在库内）"

# ── 6. 落盘 ─────────────────────────────────────────────────────────────────
echo "== 6/6 落盘"
VERSION=$(python3 -c "import json,sys; print(json.load(open('$ROOT/frontend/src-tauri/tauri.conf.json'))['version'])" 2>/dev/null || echo "0.0.0")
mkdir -p "$OUT"
DEST="$OUT/Diorama-$VERSION-arm64-debug.apk"
cp -f "$APK_OUT" "$DEST"
echo
echo "产物：$DEST"
echo "      $(human "$DEST")　$(sha256sum "$DEST" | cut -d' ' -f1)"
