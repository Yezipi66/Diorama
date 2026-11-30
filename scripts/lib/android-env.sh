#!/usr/bin/env bash
# 安卓构建的环境准备 —— 由 `build-android.sh`（出裸包）与 `package-android.sh`
# （瘦身 + 重新打包）共同 source。
#
# 只做两件事：定位工具链（JDK / SDK / NDK）、绕开本机已知的四个坑。**不改 shell
# 选项、不 exec、不切目录** —— 调用方仍自己决定跑什么。
#
# 为什么单独成文件：出包是两步，两步都要同一套 `JAVA_HOME` / `ANDROID_HOME` /
# `GRADLE_USER_HOME` / `LD_PRELOAD` 才跑得起来。抄两份的下场是改了一处忘了另一处，
# 而报错长得像构建失败，不像是环境没设对。
#
# ── 四个坑（都只在这台开发机上出现，判据写在这里，不散在调用方）─────────────
#
# 1. cargo 的 registry 不能落在 `~/.cargo`（root 所有、改不了时间戳），
#    解包 crate 会失败 → `CARGO_HOME` 进项目内。
# 2. Gradle 的 `transforms/<hash>/metadata.bin` 无论怎么建都被拒（同目录换个
#    文件名就正常）→ `GRADLE_USER_HOME` 进项目内，并关掉文件系统监视（要写
#    workspace metadata 的正是 VFS 监视那条路）。
# 3. 内核拒绝「按指定时间戳改文件时间」：同一个 `utimensat`，传 NULL 放行、
#    传显式 timespec 就 EPERM。AGP 合并资源用 `Files.copy(..., COPY_ATTRIBUTES)`，
#    于是 `:app:package*Resources` 整段挂掉，报的却是 `values.xml: 不允许的操作`。
#    → 预加载 `scripts/android-utime-shim.c`，它只把这个 EPERM 咽掉。
#    **要不要启用靠探测**（见下），不靠机器名：CI 上 `touch -d` 能成功，就不启用。
# 4. `$ANDROID_HOME/source.properties` 一旦存在，AGP 与 sdkmanager 都会把 SDK 根
#    当成一个 legacy 包解析成功，于是**不再往下扫** platforms/ 与 build-tools/，
#    报 `Failed to find target with hash string 'android-36'`。→ 启动前挪走。
#
# 坑 1 / 2 的解法在 CI 上也成立（都是写进项目目录），坑 3 靠探测，坑 4 只在文件
# 真存在时才动 —— 所以 runner 上跑同一份脚本，不需要为它改一行。

ROOT="${ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"
TOOLS="${DIORAMA_ANDROID_TOOLS:-$HOME/.workbuddy/toolchains}"

export JAVA_HOME="${JAVA_HOME:-$TOOLS/jdk-17.0.2}"
export ANDROID_HOME="${ANDROID_HOME:-$TOOLS/android-sdk}"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export NDK_HOME="${NDK_HOME:-$ANDROID_HOME/ndk/27.3.13750724}"
export CARGO_HOME="${CARGO_HOME:-$ROOT/.workbuddy/cargo-home}"
export GRADLE_USER_HOME="${GRADLE_USER_HOME:-$ROOT/.workbuddy/gradle-build}"
export GRADLE_OPTS="${GRADLE_OPTS:-} -Dorg.gradle.vfs.watch=false -Dorg.gradle.configuration-cache=false"
# 本机 /tmp 是 10M 的 tmpfs，cargo 与 gradle 的临时文件会把它撑满。
export TMPDIR="${DIORAMA_ANDROID_TMPDIR:-$ROOT/.workbuddy/tmp}"
# Gradle 默认把 ~ 当 /root（`/root/.android` 不可写），显式指回来。
export JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$TMPDIR -Duser.home=$HOME"
export PATH="$JAVA_HOME/bin:$PATH"

RETIRED="$TMPDIR/retired"
mkdir -p "$CARGO_HOME" "$GRADLE_USER_HOME" "$TMPDIR" "$RETIRED"

# 坑 4：SDK 根上的 source.properties 会让整棵 SDK 失明。挪而不是删：它可能是
# 装 SDK 时留下的，删掉不可逆。
if [ -f "$ANDROID_HOME/source.properties" ]; then
  echo "注意：挪走 $ANDROID_HOME/source.properties（它会让 platforms/ 不被识别）"
  mv "$ANDROID_HOME/source.properties" "$RETIRED/android-sdk-source.properties" 2>/dev/null || true
fi

# 坑 3：先探测这台机器到底会不会拒。`touch -d` 走的就是「显式 timespec 的
# utimensat」—— 它成功就说明不需要 shim（CI runner 就是这种情况），失败才编。
if [ -z "${LD_PRELOAD:-}" ] || [[ "${LD_PRELOAD:-}" != *utime-shim* ]]; then
  probe="$TMPDIR/.utime-probe"
  if : > "$probe" 2>/dev/null; then
    if ! touch -d "2020-01-01T00:00:00" "$probe" 2>/dev/null; then
      SHIM_SRC="$ROOT/scripts/android-utime-shim.c"
      SHIM_SO="$TMPDIR/android-utime-shim.so"
      if command -v cc >/dev/null 2>&1; then
        # 源码没变就不重编，省掉每次几秒。
        if [ ! -f "$SHIM_SO" ] || [ "$SHIM_SRC" -nt "$SHIM_SO" ]; then
          cc -O2 -shared -fPIC -o "$SHIM_SO" "$SHIM_SRC" -ldl
        fi
        export LD_PRELOAD="$SHIM_SO"
        echo "注意：这台机器的 utimensat 需要 shim（已预加载）"
      else
        echo "警告：没有 C 编译器，utime shim 未启用；资源合并很可能失败（见文件头坑 3）" >&2
      fi
    fi
    rm -f "$probe" 2>/dev/null || true
  fi
fi

# 用户级 gradle.properties：项目里那份已经写了 configuration-cache=true 与
# -Xmx2048m，本机内存不够，改项目那份压不住，只补「不写 workspace metadata」。
if ! grep -qs '^org.gradle.vfs.watch=' "$GRADLE_USER_HOME/gradle.properties"; then
  echo 'org.gradle.vfs.watch=false' >> "$GRADLE_USER_HOME/gradle.properties"
fi

# 调用方要用到的几个常量：NDK 的 clang 必须显式指给 cc / ring（安卓的 clang
# 不在 PATH 上，不指就会在 `ring` 的构建脚本里报「找不到 C 编译器」）。
ANDROID_LLVM_BIN="$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
# 与 gen/android/app/build.gradle.kts 的 minSdk 一致。
ANDROID_MIN_SDK=24
export ANDROID_LLVM_BIN ANDROID_MIN_SDK
