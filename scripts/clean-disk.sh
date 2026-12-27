#!/usr/bin/env bash
# 磁盘清理（分层、默认预览）。
#
# 背景：这台机器 110G 根分区多次被 cargo 编译产物吃满。谁在涨：
#   target/debug/incremental   增量编译缓存，纯加速用，删了下次编译重算（慢几分钟，无其他代价）
#   target/debug/deps          测试二进制 + 依赖产物，删了下次 host 测试要全量重编（慢几十分钟）
#   frontend/src-tauri/target  安卓构建缓存，删了下次 APK 从头编（慢 25 分钟以上）
#   .workbuddy/tmp/*           gradle / apk 打包的临时产物，可随时删
#
# 所以分三层，代价从零到大：
#   basic  —— 只删可再生且重生成很便宜的东西：incremental、workbuddy tmp、旧 daemon 日志
#   deep   —— basic + agent 会话临时目录里的 old 日志/杂项（不动本回话受保护文件）
#   reset  —— deep + 整个 host target 或 android target（要全量重编，强烈建议只在换锁/换分支大改后用）
#
# 用法：
#   scripts/clean-disk.sh              # 预览：显示每层会删什么、能腾多少
#   scripts/clean-disk.sh --run basic  # 执行 basic
#   scripts/clean-disk.sh --run deep   # 执行 basic+deep
#   scripts/clean-disk.sh --run reset-host    # deep + 删整个 host target（下次测试全量重编）
#   scripts/clean-disk.sh --run reset-android # deep + 删 android target（下次 APK 全量重编）
#
# 永远不会动的：
#   .workbuddy/cargo-home* .workbuddy/gradle-build   构建工具链缓存（删了要重新下载全部依赖包）
#   frontend/node_modules                            前端依赖
#   .git / dist-android / *.apk                      产物与仓库
#   .box-agent-scratch                               会话临时目录由会话自己回收，脚本不碰
#   任何未跟踪的文档（docs/ 下你自己的笔记）

set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

RUN=0
TIER=""
for arg in "$@"; do
  case "$arg" in
    --run) RUN=1 ;;
    basic|deep|reset-host|reset-android) TIER="$arg" ;;
    *)
      echo "未知参数: $arg" >&2
      echo "用法: scripts/clean-disk.sh [--run basic|deep|reset-host|reset-android]" >&2
      exit 2
      ;;
  esac
done

size() { du -sh "$1" 2>/dev/null | cut -f1; }
df_free() { df -h / | awk 'NR==2{print $4" 可用 ("$5" 已用)"}'; }

echo "仓库: $ROOT"
echo "当前: $(df_free)"
echo

# ── basic：增量缓存 + gradle/apk 临时产物 + daemon 日志 ──────────────────────
BASIC_ITEMS=(
  target/debug/incremental
  .workbuddy/tmp/retired
  .workbuddy/tmp/apk-stage
  .workbuddy/tmp/dist-stale-*
  .workbuddy/tmp/kotlin-daemon.*.log
  .workbuddy/tmp/hsperfdata*
)
# deep 在 basic 基础上追加（都是可再生杂质）：
# 注意：仓库根的 tmp/ 里混有任务笔记（task*.md、salvage/ 等），不进清理清单。
DEEP_ITEMS=(
  .box-agent-scratch/*.log
)

clean_items() {
  # $@ = glob 模式列表；逐个展开、删除、累计字节
  local total=0 p f
  for p in "$@"; do
    for f in $p; do
      [ -e "$f" ] || continue
      local s
      s=$(du -sk "$f" 2>/dev/null | cut -f1)
      total=$((total + s))
      fmt() { [ "$1" -ge 1024 ] && echo "$(( $1 / 1024 )) MiB" || echo "$1 KiB"; }
      if [ "$RUN" = 1 ]; then
        rm -rf "$f" && echo "  已删: $f ($(fmt "$s"))" >&2
      else
        echo "  将删: $f ($(fmt "$s"))" >&2
      fi
    done
  done
  echo "$total"
}

echo "== basic 层 =="
BASIC_KB=$(clean_items "${BASIC_ITEMS[@]}" | tail -1)
echo "  小计: $((BASIC_KB / 1024)) MiB"
echo

if [ -z "$TIER" ] || [ "$TIER" = "basic" ]; then
  echo "$(if [ "$RUN" = 1 ]; then echo '清理完成'; else echo '（以上是预览，加 --run 执行）'; fi)"
  [ "$RUN" = 1 ] && echo "现在: $(df_free)"
  exit 0
fi

echo "== deep 层 =="
DEEP_KB=$(clean_items "${DEEP_ITEMS[@]}" | tail -1)
echo "  小计: $((DEEP_KB / 1024)) MiB"
echo

if [ "$TIER" = "deep" ]; then
  if [ "$RUN" = 1 ]; then
    echo "清理完成。现在: $(df_free)"
  else
    echo "（以上是预览，加 --run 执行）"
  fi
  exit 0
fi

# ── reset 层：整目录删除，代价大，必须交互确认 ───────────────────────────────
confirm_reset() {
  if [ "$RUN" != 1 ]; then
    echo "  （预览：reset 需 --run 执行）"
    return 1
  fi
  read -r -p "  确认清空 $1？下次构建将全量重编（很慢）。输入 yes 继续: " a
  [ "$a" = "yes" ]
}

case "$TIER" in
  reset-host)
    echo "== reset-host: host target（$(size target 2>/dev/null)） =="
    echo "  代价：下次 host cargo test/workspace 全量重编（30-60 分钟）"
    if confirm_reset "target/"; then
      rm -rf target && echo "  已删 target/"
      echo "完成。现在: $(df_free)"
    else
      echo "  已取消"
    fi
    ;;
  reset-android)
    echo "== reset-android: android target（$(size frontend/src-tauri/target 2>/dev/null)） =="
    echo "  代价：下次 APK 全量重编（25 分钟以上，gradle 依赖已缓存在 .workbuddy 会保留）"
    if confirm_reset "frontend/src-tauri/target"; then
      rm -rf frontend/src-tauri/target && echo "  已删 frontend/src-tauri/target"
      echo "完成。现在: $(df_free)"
    else
      echo "  已取消"
    fi
    ;;
esac
