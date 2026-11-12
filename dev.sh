#!/usr/bin/env bash
# 启动开发环境。
#
# 必须带上 fcitx5 的 IM 环境变量：否则 webkit2gtk 会回落到 GTK 的
# "simple" IM context —— 英文能直接打，但中文输入法完全切不出来。
# （症状：英文正常、fcitx 触发键无反应、候选窗不出现。）
#
# 从桌面终端启动时这些变量本来就有；但从裸 shell / CI / 工具里启动会丢，
# 所以这里显式兜底。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"

# 开发树的世界数据跟着仓库走：`<repo>/data`（gitignore 里）。
#
# DIORAMA_HOME 是解析器的扁平根开关：数据、缓存直接落到这里，config 只有在这个目录
# 里已经有 keys.toml 或 env.conf 时才跟着过来（按内容收养，见 dio_core::paths 的模块
# 头），否则仍然回 ~/.config/diorama —— 所以光设这个变量不会让谁的密钥忽然读不到，
# 外发这个目录也不会把凭据一起发出去，除非你确实把凭据复制了进去。已经设了
# DIORAMA_HOME 就用你设的：worktree 各带一份数据，正是靠这一行显式区分。
export DIORAMA_HOME="${DIORAMA_HOME:-$ROOT/data}"

cd "$ROOT/frontend"

# 可选：把 nvm 里的 node 带上（没有 nvm 就沿用当前 PATH）。
if [ -s "$HOME/.nvm/nvm.sh" ]; then
  # shellcheck disable=SC1091
  . "$HOME/.nvm/nvm.sh"
  nvm use 24 >/dev/null 2>&1 || true
fi

export GTK_IM_MODULE="${GTK_IM_MODULE:-fcitx}"
export QT_IM_MODULE="${QT_IM_MODULE:-fcitx}"
export XMODIFIERS="${XMODIFIERS:-@im=fcitx}"
export SDL_IM_MODULE="${SDL_IM_MODULE:-fcitx}"

exec npx tauri dev "$@"
