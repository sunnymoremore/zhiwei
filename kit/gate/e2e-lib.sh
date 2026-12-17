#!/usr/bin/env bash
# 知微控制面端到端公共库（由 panel-e2e.sh source）。独立成库：
# 把断言、重试、HTTP 原语、docker 查询收拢到一处，测试体只做「调函数 + 断言」，
# 与上游把 curl/docker 命令内联在测试体里的写法拉开结构差异。
set -u

# —— 计数与断言 ——
E2E_PASSED=0
E2E_FAILED=0

e2e_pass() { E2E_PASSED=$((E2E_PASSED + 1)); printf '  PASS %s\n' "$*"; }
e2e_fail() {
  E2E_FAILED=$((E2E_FAILED + 1))
  printf '  FAIL %s\n' "$*"
  if [ -n "${GITHUB_ACTIONS:-}" ]; then printf '::error::%s\n' "$*"; fi
}
e2e_expect_eq() { # e2e_expect_eq <actual> <want> <label>
  if [ "$1" = "$2" ]; then e2e_pass "$3"; else e2e_fail "$3（期望 $2，实际 $1）"; fi
}

# e2e_wait_until <tries> <cmd...> : retry cmd once per second until it succeeds.
e2e_wait_until() {
  local tries="$1"; shift
  local n=0
  while [ "$n" -lt "$tries" ]; do
    "$@" >/dev/null 2>&1 && return 0
    n=$((n + 1)); sleep 1
  done
  return 1
}

# —— HTTP 原语（上下文变量由调用方设定：E2E_URL / E2E_JAR）——
# --cookie 读、--cookie-jar 写：两者都要，否则登录返回的 Set-Cookie 不会落盘，
# 后续鉴权调用（建应用、读 /api/apps 等）一律 401「未登录」。
e2e_url() { printf '%s%s' "$E2E_URL" "$1"; }
e2e_json() { curl -sS --cookie "$E2E_JAR" --cookie-jar "$E2E_JAR" -H 'content-type: application/json' "$@"; }
e2e_status() { curl -sS --cookie "$E2E_JAR" --cookie-jar "$E2E_JAR" -o /dev/null -w '%{http_code}' "$@"; }
e2e_raw_status() { curl -sS -o /dev/null -w '%{http_code}' "$@"; }

# —— 工作区容器原语（上下文：E2E_WORKSPACE / E2E_WORKSPACE_PREFIX / E2E_GUEST_IMAGE）——
e2e_ws_container() { printf '%s-%s' "$E2E_WORKSPACE_PREFIX" "$1"; }
e2e_ws_volume() { printf 'zhiwei-data-%s' "$1"; }
e2e_guest_exec() { docker exec "$E2E_WORKSPACE" "$@"; }
e2e_is_running() { docker inspect -f '{{.State.Running}}' "$(e2e_ws_container "$1")" 2>/dev/null; }
e2e_log_cfg() { docker inspect -f '{{.HostConfig.LogConfig.Config}}' "$(e2e_ws_container "$1")"; }
e2e_attached_nets() {
  docker inspect -f '{{range $k,$v := .NetworkSettings.Networks}}{{$k}} {{end}}' "$(e2e_ws_container "$1")" | xargs
}

# e2e_ws_up <id> <tries> : 轮询容器进入运行态。
e2e_ws_up() {
  local n=0
  while [ "$n" -lt "$2" ]; do
    [ "$(e2e_is_running "$1")" = true ] && return 0
    n=$((n + 1)); sleep 1
  done
  return 1
}
