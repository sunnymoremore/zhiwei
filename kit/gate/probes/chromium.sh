# Chromium 基础探针：验证 CEF/Chromium 启动存活（xsettingsd 已随外观功能移除，无 DPI 校验）。
probe_chromium_base() {
  printf 'Guest image probe: %s\n' "$PROBE_IMAGE"
  probe_spin_up "$CTR_CHROMIUM" chromium
  # 等待 X 显示就绪（Xvnc 监听 :1）——原 xsettingsd 等待兼任「X 就绪」门闩，移除后须显式等待，
  # 否则 CEF 探针在 X 未就绪时启动 chromium，连不上 :1 而误报「启动崩溃」。
  # 用「套接字存在 OR Xvnc 进程在跑」双保险：兼容文件套接字与抽象套接字两种模式。
  probe_wait "$CTR_CHROMIUM" 40 sh -c '[ -S /tmp/.X11-unix/X1 ] || pgrep -x Xvnc >/dev/null 2>&1 || pgrep -x Xkasmvnc >/dev/null 2>&1'
  # CEF 等价探针：裸 chromium、不带 scale flag 连跑两轮，第二轮走「非首次启动」路径。
  probe_check "CEF 探针两次启动存活" probe_in_ctr "$CTR_CHROMIUM" bash -c '
    for round in 1 2; do
      DISPLAY=:1 timeout 8 chromium --no-sandbox --disable-gpu --user-data-dir=/tmp/probe-gate about:blank >/dev/null 2>&1 &
      p=$!; sleep 7
      kill -0 $p 2>/dev/null || exit $round
      kill -9 $p 2>/dev/null; pkill -9 chromium 2>/dev/null; sleep 1
    done'
}
