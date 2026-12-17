#!/usr/bin/env bash
# 知微 Guest 镜像探针公共库（由 app-probes.sh source）。独立成库：断言、容器拉起、
# 容器内命令原语收拢一处，探针体只做「调函数 + 断言」，与上游内联写法拉开结构差异。
set -u
PROBE_FAILURES=0

probe_pass() { printf '  PASS %s\n' "$*"; }
probe_fail() {
  printf '  FAIL %s\n' "$*"
  if [ -n "${GITHUB_ACTIONS:-}" ]; then printf '::error::%s\n' "$*"; fi
  PROBE_FAILURES=1
}
probe_check() { # probe_check <label> <command...> : pass when command succeeds (bounded retry absorbs CEF/crash-window timing jitter)
  local label="$1"; shift
  local n=0
  while [ "$n" -lt 3 ]; do
    if "$@" >/dev/null 2>&1; then probe_pass "$label"; return; fi
    n=$((n + 1)); [ "$n" -lt 3 ] && sleep 3
  done
  probe_fail "$label"
}
probe_expect_case() { # probe_expect_case <label> <pattern> <subject> : pass when subject matches pattern
  local label="$1" pat="$2" subject="$3"
  case "$subject" in *"$pat"*) probe_pass "$label" ;; *) probe_fail "$label（缺 $pat）" ;; esac
}

# probe_spin_up <container-name> <app-kind> : 起一个带探针参数的容器
probe_spin_up() {
  docker run -d --name "$1" --security-opt seccomp=unconfined --shm-size=1g \
    -e PUID=1000 -e PGID=1000 -e ZW_APP_TYPE="$2" "$PROBE_IMAGE" >/dev/null
}
# probe_in_ctr <container> <cmd...> : 容器内执行（省去重复 docker exec 前缀）
probe_in_ctr() { docker exec "$1" "${@:2}"; }
# probe_wait <container> <seconds> <cmd...> : 直到容器内命令成功
probe_wait() {
  local ctr="$1" secs="$2"; shift 2
  local n=0
  while [ "$n" -lt "$secs" ]; do
    probe_in_ctr "$ctr" "$@" >/dev/null 2>&1 && return 0
    n=$((n + 1)); sleep 2
  done
  return 1
}
