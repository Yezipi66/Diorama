#!/usr/bin/env bash
# 把 Tauri 产物打成**便携包**：一个文件夹，解开就能跑，不装。
#
#     Linux  ->  diorama-ui-<version>-x86_64-unknown-linux-gnu.tar.gz
#     Windows->  diorama-ui-<version>-x86_64-pc-windows-msvc.zip
#
# 只有这两种。没有 macOS、没有 iOS、没有 .deb / .rpm / .AppImage / .msi / 安装器 ——
# owner 定死的分发模型，所以这个脚本不碰 `tauri build` 的 bundle 阶段
# （`--no-bundle`），只吃 `target/{triple}/release/` 里的裸可执行文件。
#
# `tauri.conf.json` 里 `bundle.active` 也已经关了（关 = 「只输出可执行文件」）。
# 两层是分开的：这一层的 `--no-bundle` 管的是**这条**发布路线，那一层管的是别人
# 裸跑 `npm run tauri build` 时会得到什么。少了后者，任何人在工作树里跑一次普通
# build 就会在 target/ 里长出 .deb 和 AppImage —— 分发模型不是靠一个脚本守住的。
#
# # 包里的形状就是解析器认得的形状
#
# 见 `crates/dio_core/src/paths.rs`：exe 同级有 `.portable` 文件**或**有 `data/`
# 目录，config / data / cache 三根就全部指向 `<exe_dir>/data`（原样使用，不追加
# `diorama` 子目录）。所以 staged 目录固定是：
#
#     diorama-ui[.exe]      可执行文件
#     .portable             便携标记（内容的意义是「指令」，不是「目录里有东西」）
#     data/                 空目录 —— 第一次运行前它就该是空的
#     dist/                 前端产物
#
# `.portable` 和 `data/` 两个标记各自都够用，这里两个都给：`data/` 是空的，
# 某些解压器（或只解文件的脚本）会跳过空目录，标记文件就不该依赖目录能落地。
# 反过来，`dir_is_writable()` 自己会 `create_dir_all`，所以标记才是承重的那一个。
#
# # 闸门（这个脚本存在的主要理由）
#
# 便携包是**别人机器上的一个文件夹**。开发树里 `<repo>/data`（dev.sh 设的
# `DIORAMA_HOME`）装着真实世界：`memory.db`、`cards/`、后台队列、`ui-dump.txt`
# 里完整的提示词与模型输出，`keys.toml` 里是 API key。这些一旦跟错进包里，
# 泄露的是**别人的存档和凭据**，而且发出去就收不回来。
#
# 所以打包前逐个文件扫 staged 目录，命中任何一条就 exit 非 0 并指出是哪个文件。
# 闸门只认文件名与目录内容，不认「这是我造的还是他造的」—— 因为它跑的地方
# 既可能是 CI 的干净 target/，也可能是某个人刚跑过 dev 的工作树。
#
# `--self-test` 不需要构建产物：它自己造一个脏 staged 目录和一个干净 staged
# 目录，证明前者被拦住（且报出文件名）、后者被放行。CI 每次跑，所以闸门本身
# 是有回归的 —— 改坏了规则会被看见，而不是等到某次发布把 keys.toml 带出去。
#
# # 用法
#
#     scripts/package-portable.sh                       # 本机 target，构建 + 打包
#     scripts/package-portable.sh --target x86_64-pc-windows-msvc
#     scripts/package-portable.sh --no-build            # 只打包已有产物
#     scripts/package-portable.sh --self-test           # 只测闸门，不构建
#
# 产物落在 `$OUT_DIR`（默认 `<repo>/target/portable`，被 .gitignore 的 /target 覆盖）。

set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
FRONTEND="$REPO/frontend"
SRC_TAURI="$FRONTEND/src-tauri"
OUT_DIR="${OUT_DIR:-$REPO/target/portable}"
VERSION="$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$SRC_TAURI/tauri.conf.json" | head -1)"
TARGET="${TAURI_TARGET:-}"
DO_BUILD=1
MODE=package

# 可执行文件的名字来自 tauri.conf.json 的 productName，别硬编码字符串。
PRODUCT_NAME="$(sed -n 's/.*"productName": *"\([^"]*\)".*/\1/p' "$SRC_TAURI/tauri.conf.json" | head -1)"

usage() {
  cat <<'EOF'
用法：scripts/package-portable.sh [选项]

  --target <triple>   要打的 target triple（默认取 `rustc -vV` 的 host）
                      x86_64-unknown-linux-gnu -> tar.gz
                      x86_64-pc-windows-msvc   -> zip
  --out <dir>         产物目录（默认 <repo>/target/portable，被 .gitignore 覆盖）
  --no-build          跳过 `tauri build`，只打包已有的 release 产物
  --self-test         不构建：造一个脏 staged 目录和一个干净 staged 目录，
                      证明闸门拦得住前者（并点名文件）、放得行后者
  -h, --help          这条

环境变量：OUT_DIR、TAURI_TARGET 分别等价于 --out、--target。
EOF
  exit "${1:-0}"
}

while [ $# -gt 0 ]; do
  case "$1" in
    --target)   TARGET="${2:?--target 需要一个 target triple}"; shift 2 ;;
    --out)      OUT_DIR="${2:?--out 需要一个目录}"; shift 2 ;;
    --no-build) DO_BUILD=0; shift ;;
    --self-test) MODE=self-test; shift ;;
    -h|--help)  usage 0 ;;
    *) echo "未知参数：$1" >&2; usage 2 ;;
  esac
done

# ---------------------------------------------------------------------------
# 闸门
# ---------------------------------------------------------------------------

# 一条规则一次调用：命中就把「相对路径 + 规则名」打到 stdout，函数返回命中数。
# 之所以是「列出所有命中」而不是「撞到第一条就退」：CI 日志里一次看全比一轮
# 修一条快，而且漏报的代价是不对称的 —— 多报只多读一行，漏报是把别人的存档发出去。
#
# 输出格式："<相对路径>\t<规则>"
gate_findings() {
  local stage="$1"
  local rel

  # 1) 凭据与配置覆盖。keys.toml 是模型 key，env.conf 是环境覆盖。
  while IFS= read -r -d '' rel; do
    printf '%s\t%s\n' "${rel#./}" "密钥/配置覆盖"
  done < <(cd "$stage" && find . \( -name keys.toml -o -name env.conf \) -print0)

  # 2) 世界数据：任何 sqlite 库文件，以及它的 WAL / SHM / journal 边车。
  #    `*.db` 已经盖住 memory.db 与队列的 {stem}.jobs.db；`memory.db*` 单列一条是
  #    为了规则名能说话（「这就是某人的世界」），不是为了让匹配更广。
  #    边车那几个后缀看着像垃圾，但 memory.db-wal 里是**还没合并进主库的对话**。
  while IFS= read -r -d '' rel; do
    printf '%s\t%s\n' "${rel#./}" "世界数据（数据库或其边车）"
  done < <(cd "$stage" && find . \( \
      -name '*.db' -o -name '*.db-wal' -o -name '*.db-shm' -o -name '*.db-journal' \
      -o -name 'memory.db-*' -o -name 'ui-dump.txt' \) -print0)

  # 3) 后台队列目录：不管空不空都拦。包里出现 memory.jobs/ 只有一个来源 ——
  #    这个目录被当成发布源用过，那它旁边还能有什么谁也说不好。
  while IFS= read -r -d '' rel; do
    printf '%s\t%s\n' "${rel#./}" "后台队列目录"
  done < <(cd "$stage" && find . -type d -name 'memory.jobs' -print0)

  # 4) 角色卡 = 用户内容。空的 cards/ 放行（那是包本来就该带的目录形状），
  #    有文件就拦。
  while IFS= read -r -d '' rel; do
    if [ -n "$(ls -A "$stage/$rel" 2>/dev/null)" ]; then
      printf '%s\t%s\n' "${rel#./}" "非空的角色卡目录"
    fi
  done < <(cd "$stage" && find . -type d -name 'cards' -print0)

  # 5) 备份与向量索引。上面几条都只认「当前那一份」的名字，而一次跑过的树还会
  #    留下 `memory.db.bak-<日期>`、`cards.bak-<日期>`、`memory.db.vectors/` ——
  #    旧库存着整个世界的对话，向量索引存着每个人记忆的嵌入，两者都是用户内容。
  #    漏掉它们的后果是：有人手工清掉了显眼的 memory.db，闸门放行，包却照旧带着
  #    别人的存档出门。
  while IFS= read -r -d '' rel; do
    printf '%s\t%s\n' "${rel#./}" "存档备份或向量索引"
  done < <(cd "$stage" && find . \( \
      -name '*.bak' -o -name '*.bak-*' -o -name '*.vectors' \) -print0)

  # 6) 非空的 archive/：doctor 的「遗留」段就是冲它写的，一个便携包里没有任何理由
  #    带着它，哪怕里面只有一个文件。
  while IFS= read -r -d '' rel; do
    if [ -n "$(ls -A "$stage/$rel" 2>/dev/null)" ]; then
      printf '%s\t%s\n' "${rel#./}" "非空的归档目录"
    fi
  done < <(cd "$stage" && find . -type d -name 'archive' -print0)
}

# 命中就打印每一个文件并 exit 1。调用方是「打包」流程时，包不会生成。
gate_stage() {
  local stage="$1"
  local findings

  if [ ! -d "$stage" ]; then
    echo "GATE FAIL  staged 目录不存在：$stage" >&2
    return 1
  fi

  findings="$(gate_findings "$stage")"
  if [ -n "$findings" ]; then
    echo "GATE FAIL  以下内容不允许进包（命中 $(printf '%s\n' "$findings" | wc -l) 个）：" >&2
    while IFS=$'\t' read -r path rule; do
      [ -n "$path" ] || continue
      printf '  %s\n      原因：%s\n' "$stage/${path#./}" "$rule" >&2
    done <<< "$findings"
    echo >&2
    echo "  包是从一个跑过的目录里长出来的。换一个干净的 staged 目录，" >&2
    echo "  或者把 $stage 里这些文件删掉 —— 不要绕过这个闸门。" >&2
    return 1
  fi
  echo "GATE OK    $stage"
}

# ---------------------------------------------------------------------------
# 闸门的自检：不构建，人造两个 staged 目录
# ---------------------------------------------------------------------------
self_test() {
  local tmp rc=0
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/dio-package-selftest-XXXXXX")"
  trap 'rm -rf "$tmp"' RETURN

  # 一个「像样」的干净包：exe + .portable + 空 data/ + dist/。
  local clean="$tmp/clean"
  mkdir -p "$clean/data" "$clean/dist/assets"
  printf '#!/bin/sh\necho fake\n' > "$clean/diorama-ui"
  chmod +x "$clean/diorama-ui"
  : > "$clean/.portable"
  printf '<html>ok</html>\n' > "$clean/dist/index.html"

  # 一个把开发树数据原样抄进来的脏包：每条规则都塞一个样本，外加一个
  # `keys.toml` 在 data/ 里（闸门必须往子目录里看，不能只看顶层）。
  local dirty="$tmp/dirty"
  cp -a "$clean" "$dirty"
  printf 'api_key = "sk-LEAKME"\n'        > "$dirty/keys.toml"
  printf 'DIORAMA_HOME=/elsewhere\n'      > "$dirty/data/env.conf"
  printf 'SQLite format 3'              > "$dirty/data/memory.db"
  printf 'wal\n'                          > "$dirty/data/memory.db-wal"
  printf 'queued\n'                       > "$dirty/data/ui-dump.txt"
  mkdir -p "$dirty/data/cards" "$dirty/data/memory.jobs"
  printf '{"name":"someone"}\n'           > "$dirty/data/cards/someone.json"
  # 只有「当前那一份」会被前几条规则点名的东西：备份、向量索引、归档目录。
  mkdir -p "$dirty/data/memory.db.vectors" "$dirty/data/archive/cards.bak-20261018"
  printf 'index\n'                        > "$dirty/data/memory.db.vectors/BINDING"
  printf 'SQLite format 3'              > "$dirty/data/archive/memory.db.bak-20261018"
  printf '{"name":"someone"}\n'           > "$dirty/data/archive/cards.bak-20261018/char_00000001.json"

  echo "== self-test: 脏目录必须被拦住 =="
  local out
  if out="$(gate_stage "$dirty" 2>&1)"; then
    echo "FAIL  脏目录被放行了 —— 闸门是坏的" >&2
    rc=1
  else
    echo "PASS  脏目录被拦住"
    # 拦住还不够，还得**报出文件名** —— 只说「不行」的闸门没法用来查问题。
    local must
    for must in keys.toml data/memory.db data/env.conf data/ui-dump.txt data/cards data/memory.jobs \
      data/memory.db.vectors data/archive/memory.db.bak-20261018 data/archive/cards.bak-20261018 data/archive; do
      if printf '%s\n' "$out" | grep -q "$must"; then
        echo "PASS  点名 $must"
      else
        echo "FAIL  没有点名 $must：" >&2
        printf '%s\n' "$out" | sed 's/^/        /' >&2
        rc=1
      fi
    done
  fi

  echo "== self-test: 空的 cards/ 放行，非空的拦住 =="
  local empty_cards="$tmp/empty-cards"
  cp -a "$clean" "$empty_cards"
  mkdir -p "$empty_cards/data/cards"
  if gate_stage "$empty_cards" >/dev/null 2>&1; then
    echo "PASS  空的 cards/ 放行"
  else
    echo "FAIL  空的 cards/ 被拦了（包里本来就有空目录）" >&2
    rc=1
  fi

  echo "== self-test: 干净目录必须放行 =="
  if gate_stage "$clean" >/dev/null 2>&1; then
    echo "PASS  干净目录放行"
  else
    echo "FAIL  干净目录被拦了" >&2
    gate_stage "$clean" || true
    rc=1
  fi

  echo "== self-test: $( [ "$rc" -eq 0 ] && echo 全绿 || echo 有红 ) =="
  return "$rc"
}

# ---------------------------------------------------------------------------
# 构建与打包
# ---------------------------------------------------------------------------

# target triple：没给就用本机 host（`rustc -vV` 的 host: 行，不猜）。
resolve_target() {
  if [ -n "$TARGET" ]; then
    printf '%s\n' "$TARGET"
    return
  fi
  if command -v rustc >/dev/null 2>&1; then
    rustc -vV | sed -n 's/^host: //p'
  else
    echo "找不到 rustc，无法确定 target triple；用 --target 显式给一个。" >&2
    return 1
  fi
}

# `tauri build --no-bundle` 的产物位置：带 --target 时多一层 triple 目录。
find_release_binary() {
  local target="$1" dir
  for dir in "$SRC_TAURI/target/$target/release" "$SRC_TAURI/target/release"; do
    if [ -x "$dir/${PRODUCT_NAME}.exe" ]; then
      printf '%s\n' "$dir/${PRODUCT_NAME}.exe"
      return 0
    fi
    if [ -x "$dir/${PRODUCT_NAME}" ]; then
      printf '%s\n' "$dir/${PRODUCT_NAME}"
      return 0
    fi
  done
  echo "找不到 release 产物（${PRODUCT_NAME}[.exe]）。先跑不带 --no-build 的构建，" >&2
  echo "或检查 target triple 是否与产物一致：$SRC_TAURI/target/{release,$target/release}" >&2
  return 1
}

make_archive() {
  local stage="$1" out_base="$2" kind="$3" parent name
  parent="$(dirname "$stage")"
  name="$(basename "$stage")"

  mkdir -p "$out_base"
  rm -f "$out_base/$name.tar.gz" "$out_base/$name.zip"

  if [ "$kind" = linux ]; then
    # tar.gz：从父目录打包，所以包内根是包名而不是散文件。
    tar -czf "$out_base/$name.tar.gz" -C "$parent" "$name"
    printf '%s\n' "$out_base/$name.tar.gz"
    return 0
  fi

  # zip。Windows runner 上不一定有 `zip`，所以三条路都试：zip、7z（镜像自带）、
  # bsdtar（Windows 自带的 tar 支持 -a 按扩展名选格式）。
  if command -v zip >/dev/null 2>&1; then
    (cd "$parent" && zip -qr9 "$out_base/$name.zip" "$name")
  elif command -v 7z >/dev/null 2>&1; then
    (cd "$parent" && 7z a -tzip -bso0 -bsp0 "$out_base/$name.zip" "$name" >/dev/null)
  elif tar --help 2>&1 | grep -q -- '-a'; then
    tar -caf "$out_base/$name.zip" -C "$parent" "$name"
  else
    echo "没有 zip / 7z / bsdtar，打不出 zip。" >&2
    return 1
  fi
  printf '%s\n' "$out_base/$name.zip"
}

# 往 staged 目录写一份前置说明。
#
# 只列运行时真正需要的库（`ldd` 能看到的），不写构建依赖：用户拿到的是二进制，
# 装 rust / node 对他没有意义。包名以发行版为准，所以同时给一条能自查的命令 ——
# 命令比包名可靠，各发行版改包名不必改这份说明。
write_readme() {
  local stage="$1" kind="$2"

  if [ "$kind" = windows ]; then
    cat > "$stage/README.txt" <<'WINDOWS_EOF'
Diorama 便携包

本目录可直接运行 diorama-ui.exe，无需安装。
数据保存在本目录的 data\ 下，不写入系统其他位置；整个目录可以整体复制或删除。

运行需要系统提供 WebView2 运行时。Windows 11 与保持更新的 Windows 10 通常已自带。
若启动后窗口空白或进程立即退出，安装 Microsoft Edge WebView2 Runtime 后重试。
WINDOWS_EOF
    return 0
  fi

  cat > "$stage/README.txt" <<'LINUX_EOF'
Diorama 便携包

本目录可直接运行 diorama-ui，无需安装。
数据保存在本目录的 data/ 下，不写入系统其他位置；整个目录可以整体复制或删除。

运行需要系统提供以下运行库（它们属于发行版，不随包分发）：

    libwebkit2gtk-4.1    界面渲染
    libgtk-3             窗口与控件
    libsoup-3.0          网络

完整桌面发行版通常已自带；最小安装与服务器版需要手动安装。常见发行版的安装方式：

    Debian / Ubuntu   sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0 libsoup-3.0-0
    Fedora            sudo dnf install webkit2gtk4.1 gtk3 libsoup3
    Arch              sudo pacman -S webkit2gtk-4.1 gtk3 libsoup3

包名以所用发行版为准。缺少运行库时程序启动即退出，下面这条命令列出缺少的库：

    ldd ./diorama-ui | grep "not found"

glibc 要求 2.35 或更高，对应 Ubuntu 22.04、Debian 12 及更新的发行版。
LINUX_EOF
  return 0
}

package() {
  local target kind exe bin_name stage archive
  target="$(resolve_target)" || return 1
  case "$target" in
    *windows*) kind=windows ;;
    *android*) echo "Android 走的是 APK，不是便携包：见 tauri android build。" >&2; return 1 ;;
    *) kind=linux ;;
  esac

  if [ "$DO_BUILD" = 1 ]; then
    echo "==> tauri build --no-bundle --target $target"
    # --no-bundle：安装包这条路线整个退掉了，只要裸可执行文件。
    ( cd "$FRONTEND" && npm run tauri build -- --no-bundle --target "$target" )
  fi

  exe="$(find_release_binary "$target")" || return 1
  bin_name="$(basename "$exe")"

  stage="$OUT_DIR/${PRODUCT_NAME}-${VERSION}-${target}"
  rm -rf "$stage"
  mkdir -p "$stage/data"

  echo "==> stage $stage"
  cp "$exe" "$stage/$bin_name"
  chmod +x "$stage/$bin_name"
  : > "$stage/.portable"

  # 前端产物。Tauri 已经把 dist 编进二进制里了，这里再放一份是包布局的一部分
  # （见模块头）：它同时也是「这次发布的前端长什么样」的可读快照。
  if [ -d "$FRONTEND/dist" ]; then
    cp -a "$FRONTEND/dist" "$stage/dist"
  else
    echo "找不到 $FRONTEND/dist —— 前端没构建。" >&2
    return 1
  fi

  # 前置说明。便携包不等于零依赖：Linux 上的界面由系统的 WebKitGTK 渲染，
  # 那是发行版的包而不是这里的东西。没有这份说明，缺库的表现就是「双击没反应」，
  # 终端里只有一句 error while loading shared libraries。
  write_readme "$stage" "$kind" || return 1

  # ⭐ 闸门：命中就不可能出包。放在打归档**之前**，扫的就是将要进包的那棵树。
  gate_stage "$stage" || return 1

  archive="$(make_archive "$stage" "$OUT_DIR" "$kind")" || return 1
  echo "==> 产物：$archive"
  ls -l "$archive"
}

case "$MODE" in
  self-test) self_test ;;
  package)   package ;;
esac
