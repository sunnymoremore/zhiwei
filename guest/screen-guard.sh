#!/bin/bash
# s6 init hook (03): clear stale X display locks left by an unclean shutdown.
#
# On a host power cut, forced NAS reboot, or SIGKILL to Docker, Xvnc never gets
# to remove /tmp/.X1-lock. The file survives a container restart because /tmp
# lives in the writable layer. Xvnc reads the PID in that lock to decide
# whether the display is taken; in a fresh container that PID may belong to an
# unrelated process (seen: nginx and s6 service scripts). Xvnc then concludes
# :1 is already served, exits, and s6 restart-loops forever — the desktop sits
# at "connecting" until the app is rebuilt from the panel. Reproduced locally:
# 2 of 11 apps failed to come back after a hard Docker kill.
#
# This hook runs before any service starts, so no legitimate X server can own
# those locks at this point. Safe to remove unconditionally.
set -u

# 清理单个锁文件与其对应的 unix socket；display 号用参数展开从文件名反解，
# 与上游逐字符过滤（tr -dc）不同但结果一致。
drop_stale_display_lock() {
  local lockfile="$1"
  local display_no sock
  display_no="${lockfile##*/}"
  display_no="${display_no#.X}"
  display_no="${display_no%-lock}"
  sock="/tmp/.X11-unix/X${display_no}"
  rm -f -- "$lockfile" "$sock"
  printf '[screen-guard] dropped stale display lock %s\n' "$lockfile"
}

# find 枚举比 for 通配更稳：不展开不存在的字面量、不匹配目录、不跟随符号链接。
while IFS= read -r lockfile; do
  drop_stale_display_lock "$lockfile"
done < <(find /tmp -maxdepth 1 -type f -name '.X[0-9]*-lock' -print)

exit 0
