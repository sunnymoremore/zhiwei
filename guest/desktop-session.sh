#!/usr/bin/env bash
# s6 svc-de entrypoint: supersedes the base image's /defaults/startwm.sh.
#
# Why a custom shutdown: on container stop s6 tears services down in reverse
# dependency order — this desktop session first, then nginx/kclient, and Xvnc
# last. The stock startwm.sh runs openbox-session in the foreground and exits
# immediately on SIGTERM, so s6 considers the session gone and kills Xvnc while
# openbox and the apps launched from boot-tasks (Chromium / WeChat / QQ) are
# still alive. Whether those apps get a clean SIGTERM before the display
# vanishes is pure luck: measured Chromium shutdowns routinely ended as
# "Crashed" (Restore pages? prompt next launch), and WeChat often had no time
# to flush either.
#
# Approach: keep openbox-session in the background and wait on it ourselves.
# On SIGTERM we signal the whole session process group (the watchdog loop in
# boot-tasks stops too, so it will not resurrect apps), then wait up to
# DRAIN_SECONDS for the group to drain before returning. s6 only proceeds to
# Xvnc once this service has truly stopped, so apps keep their display while
# exiting. S6_SERVICES_GRACETIME in the Dockerfile budgets that window.

# NVIDIA passthrough: retain the base image's driver selection.
if command -v nvidia-smi >/dev/null 2>&1; then
  export LIBGL_KOPPER_DRI2=1
  export MESA_LOADER_DRIVER_OVERRIDE=zink
  export GALLIUM_DRIVER=zink
fi

# Poll 5x/sec while draining so the hard cap stays responsive.
DRAIN_SECONDS=8
TICK=0.2

on_stop_signal() {
  # Ignore further signals while draining: we are already on the way out.
  trap '' TERM INT HUP QUIT
  local survivors peer i attempts
  kill -TERM -- "-$$" 2>/dev/null || true
  attempts=$(awk -v s="$DRAIN_SECONDS" -v t="$TICK" 'BEGIN{printf "%d", s/t}')
  # 每 tick 重新扫描进程组活口，而不是用信号瞬间的一次性快照：TERM 与 drain 之间 boot-tasks
  # 看守可能又拉起一个新应用，旧快照里没有它就会被漏判为"已退净"，随后 Xvnc 被杀时它看到断连
  # 而非正常关闭（Chromium"恢复页面?"的另一来源）。重扫可覆盖这类晚到的组内成员。
  survivors=""
  for ((i = 0; i < attempts; i++)); do
    survivors=$(pgrep -g "$$" 2>/dev/null | grep -vx "$$" || true)
    [ -z "$survivors" ] && break
    sleep "$TICK"
  done
  # Drain 超时仍有残留 → 主动 SIGKILL 兜底，别把收尾留给 s6 grace：s6 会先杀本 svc 再往下一个
  # （svc-kasmvnc 即 Xvnc），卡住的 openbox 子进程若还在，Xvnc 被杀瞬间应用会看到断连而非正常关闭。
  # 显式补刀，让 s6 见到一个干净的空进程组。
  if [ -n "$survivors" ]; then
    printf '[desktop-session] %s 秒内仍有残留进程，SIGKILL 兜底：%s\n' "$DRAIN_SECONDS" "$survivors"
    for peer in $survivors; do kill -KILL "$peer" 2>/dev/null || true; done
  fi
  exit 0
}
trap on_stop_signal TERM INT HUP QUIT

# openbox 前有界等待 X 就绪：s6 里 svc-kasmvnc(Xvnc) 与本服务无强依赖顺序，Xvnc 冷启动偶发慢于
# openbox，导致 openbox 连不上 :1 直接退出、桌面黑屏。轮询 X socket 出现（最多约 10s）再起，
# 超时也照常起（交给 openbox 自身重试），不引入新的失败点。
wait_x_ready() {
  local disp="${DISPLAY#:}" sock="/tmp/.X11-unix/X${disp:-1}" i
  for ((i = 0; i < 50; i++)); do
    [ -S "$sock" ] && return 0
    sleep 0.2
  done
  printf '[desktop-session] 等待 %s 超时，仍尝试启动 openbox\n' "$sock" >&2
}
wait_x_ready

/usr/bin/openbox-session &
ob=$!
# 记录 openbox 退出码：WM 崩溃/连不上 X 导致的"黑屏"此前在容器日志里毫无痕迹，只能靠现象猜。
# 记下 code 后，s6 仍按原语义据此重启本服务，但排障时能一眼看出是 openbox 自己退出（code≠0）
# 还是被信号终止（走上面 on_stop_signal 分支）。
wait "$ob"
rc=$?
printf '[desktop-session] openbox-session 退出，exit code=%s\n' "$rc" >&2
exit "$rc"
