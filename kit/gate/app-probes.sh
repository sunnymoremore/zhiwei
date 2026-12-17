#!/usr/bin/env bash
# Guest-image gate probe (thin orchestrator, behavior unchanged), shared by local builds and CI.
# 各探针封装在 kit/gate/probes/*.sh，公共原语在 kit/gate/probes-lib.sh；
# 全部通过退出 0，否则打印失败项与容器日志尾部并退出 1。
# Usage: kit/gate/app-probes.sh <guest-image>
set -u
IMAGE="${1:?usage: $0 <guest-image>}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=./probes-lib.sh
. "$SCRIPT_DIR/probes-lib.sh"
for f in chromium crash-loop kasmvnc hooks wechat; do
  # shellcheck source=./probes/$f.sh
  . "$SCRIPT_DIR/probes/$f.sh"
done

CTR_CHROMIUM=zhiwei-gate-chrome
CTR_WECHAT=zhiwei-gate-wx
PROBE_IMAGE="$IMAGE"

cleanup_probes() { docker container rm -f "$CTR_CHROMIUM" "$CTR_WECHAT" >/dev/null 2>&1 || true; }
trap cleanup_probes EXIT
cleanup_probes

main() {
  probe_chromium_base
  probe_crash_loop
  probe_kasmvnc
  probe_zw_hooks
  probe_wechat_mode
  if [ "$PROBE_FAILURES" != 0 ]; then
    echo "--- chromium 容器日志（尾部）"; docker logs "$CTR_CHROMIUM" 2>&1 | tail -30
    echo "应用镜像探针：失败"; exit 1
  fi
  echo "应用镜像探针：全部通过"
}
main
