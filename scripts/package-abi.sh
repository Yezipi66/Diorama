#!/usr/bin/env bash
# 出核心 ABI 包：动态库 + 静态库 + 头文件 + 协议文档 + 示例 → target/abi/diorama-abi-<ver>-<target>.{tar.gz,zip}
#
# 用法：scripts/package-abi.sh --target <triple>
#   x86_64-unknown-linux-gnu / x86_64-pc-windows-msvc / aarch64-linux-android
#
# 安卓需要 NDK：读 ANDROID_NDK_HOME（或 ANDROID_HOME/ndk/<版本>），minSdk 24
# 与 gen/android/app/build.gradle.kts 一致。
set -euo pipefail

target=""
while [ $# -gt 0 ]; do
  case "$1" in
    --target) target="$2"; shift 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
done
[ -n "$target" ] || { echo "--target is required" >&2; exit 2; }

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

if [ "$target" = "aarch64-linux-android" ]; then
  ndk="${ANDROID_NDK_HOME:-}"
  if [ -z "$ndk" ] && [ -n "${ANDROID_HOME:-}" ]; then
    ndk="$(ls -d "$ANDROID_HOME"/ndk/* 2>/dev/null | sort | tail -1)"
  fi
  [ -n "$ndk" ] && [ -d "$ndk" ] || { echo "NDK not found (set ANDROID_NDK_HOME)" >&2; exit 1; }
  host="linux-x86_64"
  bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android24-clang"
  export CC_aarch64_linux_android="$bin/aarch64-linux-android24-clang"
  export AR_aarch64_linux_android="$bin/llvm-ar"
fi

cargo build -p dio_ffi --release --target "$target"

out="target/$target/release"
name="diorama-abi-$version-$target"
stage="target/abi/$name"
rm -rf "$stage"
mkdir -p "$stage/lib" "$stage/include" "$stage/examples"

case "$target" in
  *windows*)
    cp "$out/diorama.dll" "$stage/lib/"
    cp "$out/diorama.dll.lib" "$stage/lib/" 2>/dev/null || true
    cp "$out/diorama.lib" "$stage/lib/diorama_static.lib"
    ;;
  *)
    cp "$out/libdiorama.so" "$stage/lib/"
    cp "$out/libdiorama.a" "$stage/lib/"
    ;;
esac
cp crates/dio_ffi/include/diorama.h "$stage/include/"
cp crates/dio_ffi/examples/* "$stage/examples/"
cp docs/design/ENGINE_PROTOCOL.md "$stage/"
cp LICENSE "$stage/" 2>/dev/null || true

cd target/abi
case "$target" in
  *windows*) (command -v 7z >/dev/null && 7z a -tzip "$name.zip" "$name" >/dev/null) || powershell -NoProfile -Command "Compress-Archive -Path '$name' -DestinationPath '$name.zip' -Force" ;;
  *) tar czf "$name.tar.gz" "$name" ;;
esac
ls -l "$name".*
