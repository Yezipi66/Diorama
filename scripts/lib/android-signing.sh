#!/usr/bin/env bash
# 安卓发布签名的准备 —— 由 `build-android.sh --release` source。
#
# 只做一件事：把签名凭据落成 `gen/android/keystore.properties`，供
# `app/build.gradle.kts` 里的 `signingConfigs` 读取。
#
# # 为什么凭据不写进 gradle 文件
#
# 应用身份 = 包名 + 证书指纹。证书一旦入库，任何拿到仓库的人都能签出「同一个
# 应用」的安装包；指纹一旦换了，已安装的用户升级会被系统以
# `INSTALL_FAILED_UPDATE_INCOMPATIBLE` 拒绝，只能卸载重装（本地数据全丢）或换
# 包名重发（两条并存，用户仍需重装）。所以证书与口令只存在于两处：本机的
# `~/.diorama-signing/`，和 GitHub 的仓库 secret。
#
# # 凭据格式
#
# `$DIORAMA_SIGNING_DIR/credentials.txt`（默认 `~/.diorama-signing/`），四行
# `键=值`，键名与 `keystore.properties` 一致，只是 `keystore` 在这里指路径：
#
#   keystore=/home/<user>/.diorama-signing/diorama-release.jks
#   storePassword=<hex>
#   keyAlias=diorama
#   keyPassword=<hex>
#
# CI 不走这个文件 —— 它从 secret 直接写出 `keystore.properties`。两条路产出同一份
# `keystore.properties`，gradle 侧只有一套读取逻辑，不会分叉。

# 校验一份 keystore.properties 能真的打开证书。口令错时 gradle 要到签名阶段才报，
# 报的还是「keystore 解析失败」，看不出是口令问题 —— 这里几十毫秒就能说清。
_android_signing_verify() {
  local props="$1" ks storepass alias keytool
  ks=$(sed -n 's/^storeFile=//p' "$props" | head -1)
  storepass=$(sed -n 's/^storePassword=//p' "$props" | head -1)
  alias=$(sed -n 's/^keyAlias=//p' "$props" | head -1)
  keytool="$JAVA_HOME/bin/keytool"

  if [ ! -f "$ks" ]; then
    echo "签名证书不存在：$ks" >&2
    echo "证书丢了就无法给已安装的用户升级 —— 先确认是不是路径写错，不要重新生成一张。" >&2
    return 1
  fi
  if [ -x "$keytool" ]; then
    if ! "$keytool" -list -keystore "$ks" -storepass "$storepass" -alias "$alias" >/dev/null 2>&1; then
      echo "打不开证书：$ks（口令或别名不对）。" >&2
      echo "用 keytool -list -v 逐个字段确认后再重试。" >&2
      return 1
    fi
  fi
  echo "签名凭据：$ks（别名 $alias）"
}

# 生成/覆盖 gen/android/keystore.properties。失败返回非零并说明下一步动作。
#
# 该文件已存在时直接复用并校验 —— CI 就是这条路：它从 secret 写出这个文件，
# 手上并没有 `credentials.txt`。两条路共用同一份 `keystore.properties` 契约。
android_prepare_signing() {
  local sigdir="${DIORAMA_SIGNING_DIR:-$HOME/.diorama-signing}"
  local cred="$sigdir/credentials.txt"
  local target="$ROOT/frontend/src-tauri/gen/android/keystore.properties"

  if [ -f "$target" ] && grep -q '^storeFile=' "$target" \
     && grep -q '^storePassword=' "$target" && grep -q '^keyAlias=' "$target"; then
    _android_signing_verify "$target"
    return $?
  fi

  if [ ! -f "$cred" ]; then
    echo "找不到签名凭据：$cred" >&2
    echo "发布包必须用固定证书签名，否则已安装的用户无法覆盖升级。" >&2
    echo "把 credentials.txt 放进 $sigdir（或用 DIORAMA_SIGNING_DIR 指到别处）再重试。" >&2
    return 1
  fi

  # 值里可能有 `=`（十六进制口令不会有，但不假设），所以按第一个 `=` 切。
  local ks storepass alias keypass
  ks=$(sed -n 's/^keystore=//p' "$cred" | head -1)
  storepass=$(sed -n 's/^storePassword=//p' "$cred" | head -1)
  alias=$(sed -n 's/^keyAlias=//p' "$cred" | head -1)
  keypass=$(sed -n 's/^keyPassword=//p' "$cred" | head -1)

  local missing=()
  [ -n "$ks" ] || missing+=("keystore")
  [ -n "$storepass" ] || missing+=("storePassword")
  [ -n "$alias" ] || missing+=("keyAlias")
  [ -n "$keypass" ] || missing+=("keyPassword")
  if [ "${#missing[@]}" -gt 0 ]; then
    echo "$cred 缺字段：${missing[*]}" >&2
    return 1
  fi

  # 0600 + 先建空文件再写，避免中途被读到半个文件。`umask` 只在子 shell 里改。
  ( umask 077; : > "$target" )
  {
    echo "storeFile=$ks"
    echo "storePassword=$storepass"
    echo "keyAlias=$alias"
    echo "keyPassword=$keypass"
  } > "$target"

  _android_signing_verify "$target"
}
