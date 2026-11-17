#!/usr/bin/env bash
# 只读诊断：Linux + fcitx5 + Tauri(WebKit2GTK) 中文输入链路。
# 不修改任何系统状态，不启动/关闭任何进程，可反复运行。
#
# 用法：
#   scripts/check-linux-ime.sh
#   GTK_IM_MODULE=xim scripts/check-linux-ime.sh
#
# 背景（2026-11-14 本机实测）：fcitx5 核心是 5.1.12-2，但 fcitx5-frontend-gtk3 /
# libfcitx5gclient2 停留在 5.1.3-3。版本错配下 GTK 原生 fcitx immodule 接不上
# fcitx5 daemon —— 英文/拼音按键直接明文上屏、候选窗不出现；改用 XIM
# （GTK_IM_MODULE=xim）后预编辑与候选窗正常。见 dev.sh 顶部说明。
set -uo pipefail

GTK_IM_DIR="/usr/lib/x86_64-linux-gnu/gtk-3.0/3.0.0/immodules"

pass()  { printf '  [ OK ] %s\n' "$*"; }
warn()  { printf '  [WARN] %s\n' "$*"; }
fail()  { printf '  [FAIL] %s\n' "$*"; }
info()  { printf '         %s\n' "$*"; }
head_() { printf '\n== %s ==\n' "$*"; }

XIM_OK=0
XIM_MODULE_OK=0
GTK_IMMODULE_BROKEN=0

head_ "1. 会话与 IM 环境变量"
printf '  DISPLAY=%s  XDG_SESSION_TYPE=%s\n' "${DISPLAY:-<unset>}" "${XDG_SESSION_TYPE:-<unset>}"
printf '  GTK_IM_MODULE=%s\n' "${GTK_IM_MODULE:-<unset>}"
printf '  QT_IM_MODULE=%s  SDL_IM_MODULE=%s  XMODIFIERS=%s\n' \
  "${QT_IM_MODULE:-<unset>}" "${SDL_IM_MODULE:-<unset>}" "${XMODIFIERS:-<unset>}"

case "${GTK_IM_MODULE:-}" in
  xim)
    pass "GTK_IM_MODULE=xim：走 XIM 通道，绕开 GTK fcitx immodule"
    ;;
  fcitx|fcitx5)
    warn "GTK_IM_MODULE=${GTK_IM_MODULE}：走 GTK fcitx immodule；若第 3/4 步报版本错配，中文将切不出来"
    ;;
  "")
    fail "GTK_IM_MODULE 未设置：WebKit2GTK 会回落 GtkIMContextSimple，中文不可用"
    ;;
  *)
    warn "GTK_IM_MODULE=${GTK_IM_MODULE}：非 fcitx/xim，请确认这是你有意为之"
    ;;
esac

if [ "${XMODIFIERS:-}" != "@im=fcitx" ]; then
  warn "XMODIFIERS 不是 @im=fcitx（当前=${XMODIFIERS:-<unset>}），XIM 可能连不上 fcitx5"
fi

head_ "2. XIM server / fcitx5 守护进程"
xim_servers="$(DISPLAY="${DISPLAY:-:0}" xprop -root XIM_SERVERS 2>/dev/null || true)"
if printf '%s' "$xim_servers" | grep -q '@server=fcitx'; then
  XIM_OK=1
  pass "XIM server 已注册：${xim_servers#*= }"
else
  warn "没读到 @server=fcitx；XIM 后端需要 fcitx5 正在运行并注册 XIM server"
  info "原始输出：${xim_servers:-<empty>}"
fi
if command -v fcitx5-remote >/dev/null 2>&1; then
  im_state="$(fcitx5-remote 2>/dev/null || echo '?')"
  pass "fcitx5-remote 状态=$im_state（0=关闭 1=英文 2=中文）"
else
  warn "fcitx5-remote 不可用，无法确认 fcitx5 是否存活"
fi

head_ "3. fcitx5 包版本一致性"
core="$(dpkg-query -W -f='${Version}' fcitx5 2>/dev/null || echo unknown)"
gtk3="$(dpkg-query -W -f='${Version}' fcitx5-frontend-gtk3 2>/dev/null || echo unknown)"
gclient="$(dpkg-query -W -f='${Version}' libfcitx5gclient2 2>/dev/null || echo unknown)"
glib="$(dpkg-query -W -f='${Version}' libglib2.0-0t64:amd64 2>/dev/null || echo unknown)"
printf '  fcitx5(核心)          = %s\n' "$core"
printf '  fcitx5-frontend-gtk3  = %s\n' "$gtk3"
printf '  libfcitx5gclient2     = %s\n' "$gclient"
printf '  libglib2.0-0t64       = %s\n' "$glib"
core_ver="${core%%-*}"
gtk3_ver="${gtk3%%-*}"
if [ "$gtk3" = "unknown" ]; then
  warn "fcitx5-frontend-gtk3 未安装，GTK 原生 immodule 不可用"
elif [ "$gtk3_ver" != "$core_ver" ]; then
  warn "GTK 前端版本与核心不一致（$gtk3_ver vs $core_ver）—— 本机中文失效的根因"
  info "建议：把 fcitx5-frontend-gtk3 / libfcitx5gclient2 升到与核心一致的 $core_ver"
else
  pass "GTK 前端与核心版本一致"
fi

head_ "4. GTK immodule 可用性"
if [ -f "$GTK_IM_DIR/im-fcitx5.so" ]; then
  pass "im-fcitx5.so 存在（GTK3 原生 immodule 文件齐全）"
else
  warn "找不到 $GTK_IM_DIR/im-fcitx5.so，GTK 原生 fcitx 后端不可用"
fi
if [ -f "$GTK_IM_DIR/im-xim.so" ]; then
  XIM_MODULE_OK=1
  pass "im-xim.so 存在（XIM 后端可用）"
else
  fail "im-xim.so 缺失，GTK_IM_MODULE=xim 无法工作"
fi
if [ "$gtk3" != "unknown" ] && [ "$gtk3_ver" != "$core_ver" ]; then
  GTK_IMMODULE_BROKEN=1
  warn "版本错配 → 原生 immodule 实测接不上 fcitx5 daemon（拼音明文上屏、无候选框）"
  info "静态符号表看不出这层失败；LD_DEBUG=libs 里的 g_module_unload(fatal) 是"
  info "dlopen(RTLD_LAZY) 的符号解析探测输出，GTK4 模块也会出现，不是判据。"
  info "最可靠的验证：GTK_IM_MODULE=fcitx / xim 各起一个 Gtk.Entry 打拼音看候选框。"
fi

head_ "5. 结论与建议"
if [ "$GTK_IMMODULE_BROKEN" = "1" ]; then
  printf '  诊断：fcitx5 GTK 前端与核心版本错配，GTK 原生 immodule 实测不可用。\n'
  if [ "$XIM_OK" = "1" ] && [ "$XIM_MODULE_OK" = "1" ]; then
    printf '  方案：XIM 通道可用 —— 用仓库的 ./dev.sh 启动即可（X11 下默认 GTK_IM_MODULE=xim）。\n'
    printf '        显式指定：DIORAMA_IM_BACKEND=xim ./dev.sh\n'
    printf '        临时验证：GTK_IM_MODULE=xim <二进制> （GTK_IM_MODULE 只在进程启动时读取）\n'
  else
    printf '  方案：XIM 通道也不完整，请先启动 fcitx5 并确认 XIM_SERVERS / im-xim.so。\n'
  fi
  printf '  备选：把 fcitx5-frontend-gtk3 / libfcitx5gclient2 升到 %s 后，\n' "$core_ver"
  printf '        用 DIORAMA_IM_BACKEND=fcitx ./dev.sh 走回原生 immodule。\n'
elif [ "$XIM_OK" = "1" ] && [ "$XIM_MODULE_OK" = "1" ]; then
  printf '  诊断：未见版本错配；GTK 原生与 XIM 两条通道都具备。\n'
  printf '  若仍打不了中文，检查 Composer 的 isComposing / keyCode 229 守卫，以及窗口焦点。\n'
else
  printf '  诊断：XIM 通道不完整，请检查 fcitx5 是否运行、XMODIFIERS 是否为 @im=fcitx。\n'
fi
printf '  注意：本机有全局 HTTP_PROXY 且默认无 NO_PROXY，启动 Tauri 前需\n'
printf '        env -u http_proxy -u https_proxy NO_PROXY=localhost,127.0.0.1,::1 TAURI_DEV_HOST=127.0.0.1 ./dev.sh\n'
printf '        否则 WebView 加载 localhost:1420 会被代理拦成 502 → 白屏。\n'
