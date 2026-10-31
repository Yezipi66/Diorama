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

cd "$(dirname "$0")/frontend"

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
