#!/usr/bin/env bash
# 启动开发环境。
#
# 中文输入（Linux + fcitx5 + WebKit2GTK）见下面「IM 后端」一节；只读诊断用
# scripts/check-linux-ime.sh。
#
# 从裸 shell / CI / 工具里启动时，桌面会话自带的 IM 环境变量会丢，所以这里
# 显式兜底设置；否则 WebKit2GTK 会回落到 GTK 的 "simple" IM context —— 英文
# 能直接打，但中文输入法完全切不出来（英文正常、触发键无反应、候选窗不出现）。
#
# ── IM 后端：X11 下为什么默认 xim，而不是 GTK 原生的 fcitx immodule ──────
# 本机实测（2026-11-14）：fcitx5 核心是 5.1.12-2，但 fcitx5-frontend-gtk3 /
# libfcitx5gclient2 停留在 5.1.3-3（gtk2/gtk4 前端同样是旧版）。实测：
#   GTK_IM_MODULE=fcitx / fcitx5 → 拼音按键直接明文上屏，预编辑和候选窗都不出现；
#   GTK_IM_MODULE=xim           → 预编辑和 fcitx5 候选窗正常，中文可上屏并发送。
# 根因是前端与核心版本错配（GClient ↔ daemon 协议/ABI 对不上），不是模块加载
# 失败：GTK3 的 im-fcitx5.so 其实能加载（它的 g_module_check_init 只是
# glib_check_version(2,84,0)，本机 GLib 2.84.4 能通过）。LD_DEBUG=libs 里那些
#   undefined symbol: g_module_unload (fatal)
# 是 dlopen(RTLD_LAZY) 的符号解析探测输出，GTK4 模块上也会出现，不是致命错误，
# 别拿它当判断依据。
#
# fcitx5 同时注册了 XIM server（xprop -root XIM_SERVERS = @server=fcitx），
# 这条链路不依赖 GTK immodule / GClient，跨版本稳定。所以 X11 下默认
# GTK_IM_MODULE=xim，XMODIFIERS 仍指向 @im=fcitx。
#
# 若你的机器上 GTK 前端与核心版本一致、原生 immodule 正常，可显式覆盖：
#   DIORAMA_IM_BACKEND=fcitx ./dev.sh
# Wayland 没有 XIM，默认仍用 fcitx（此时应把 fcitx5-frontend-gtk3 /
# libfcitx5gclient2 升到与核心一致的 5.1.12）。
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

# X11 下默认 xim（绕开上面说的 GTK immodule ABI 错配）；Wayland 无 XIM，保持 fcitx。
# DIORAMA_IM_BACKEND 是显式逃生口，优先级最高。
if [ "${XDG_SESSION_TYPE:-x11}" = "x11" ]; then
  DEFAULT_IM_BACKEND="xim"
else
  DEFAULT_IM_BACKEND="fcitx"
fi
IM_BACKEND="${DIORAMA_IM_BACKEND:-$DEFAULT_IM_BACKEND}"

# 注意这里不写 ${GTK_IM_MODULE:-...}：从工具/IDE/CI 启动时环境里常常已经带了
# GTK_IM_MODULE=fcitx，那个值正是坏掉的后端，必须能被这里覆盖掉。
export GTK_IM_MODULE="$IM_BACKEND"
export QT_IM_MODULE="${QT_IM_MODULE:-$IM_BACKEND}"
export XMODIFIERS="${XMODIFIERS:-@im=fcitx}"
export SDL_IM_MODULE="${SDL_IM_MODULE:-$IM_BACKEND}"

echo "[dev.sh] IM backend: GTK_IM_MODULE=$GTK_IM_MODULE (XDG_SESSION_TYPE=${XDG_SESSION_TYPE:-unset})" >&2

# 没有 npx 时给一句能照着做的话：原样抛 `npx: command not found` 等于没说
# 下一步该干什么（本机就没有全局 node，只有 nvm 里的版本）。
if ! command -v npx >/dev/null 2>&1; then
  echo "[dev.sh] 找不到 npx：先把 node 放进 PATH（例如 nvm use 24），再重试。" >&2
  exit 1
fi

exec npx tauri dev "$@"
