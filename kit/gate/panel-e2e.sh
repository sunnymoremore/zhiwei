#!/usr/bin/env bash
# 知微控制面端到端门禁（thin orchestrator，行为不变）。
# 覆盖：日志上限与网络隔离、桌面反代对超大异域 cookie 的韧性、流式上传、剪贴板图片取回、
# 重启时优雅收尾、ZW_DATA_ROOT 误配硬失败、删除即清卷。各阶段封装在 kit/gate/e2e/*.sh，
# 由底部 main 统一编排；资源一律 zhiwei-e2e-* 前缀，退出时整组清理。
# 用法：kit/gate/panel-e2e.sh <panel-image> <guest-image>
# 共享宿主（含生产 NAS）清理规则见 docs/shared-host-e2e-safety.md：只按已登记的 app id 清理，禁止模糊匹配。
set -u
PANEL_IMG="${1:?need: $0 <panel-image> <guest-image>}"
WORKSPACE_IMG="${2:?need: $0 <panel-image> <guest-image>}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=./e2e-lib.sh
. "$SCRIPT_DIR/e2e-lib.sh"
for f in boot constraints proxy-upload clipboard-restart delete-dataroot; do
  # shellcheck source=./e2e/$f.sh
  . "$SCRIPT_DIR/e2e/$f.sh"
done

GATE_PORT="${ZW_E2E_PORT:-36199}"
CTL_NAME=zhiwei-e2e-panel
WS_NET=zhiwei-e2e-instances
# 面板把应用容器命名为 zhiwei-app-<id>（早期部署才用 zhiwei-wx-）；e2e 经面板 API 建应用，
# 校验容器状态必须用面板实际使用的这个名字前缀，否则 e2e_ws_up 永远查不到容器而超时。
WS_PREFIX=zhiwei-app
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/zhiwei-e2e.XXXXXX")"
ADMIN_USER=admin
ADMIN_PASS=e2e-secret-913

E2E_URL="http://127.0.0.1:$GATE_PORT"
E2E_JAR="$SCRATCH/cookies"
E2E_WORKSPACE_PREFIX="$WS_PREFIX"
E2E_GUEST_IMAGE="$WORKSPACE_IMG"

TRACKED_IDS=()
WS_ID=
WS_C=
E2E_WORKSPACE=

cleanup() {
  for id in "${TRACKED_IDS[@]}"; do
    e2e_status -X DELETE "$(e2e_url "/api/admin/apps/$id?purge=1")" >/dev/null 2>&1 || true
  done
  docker container rm -f "$CTL_NAME" >/dev/null 2>&1 || true
  for id in "${TRACKED_IDS[@]}"; do
    docker container rm -f "$(e2e_ws_container "$id")" >/dev/null 2>&1 || true
    docker volume rm "$(e2e_ws_volume "$id")" >/dev/null 2>&1 || true
  done
  docker network rm "$WS_NET" >/dev/null 2>&1 || true
  rm -rf "$SCRATCH" 2>/dev/null || true
}
trap cleanup EXIT

main() {
  stage_boot || exit 1
  stage_constraints || exit 1
  stage_desktop_proxy
  stage_upload
  stage_clipboard
  stage_restart
  stage_delete
  stage_dataroot
  echo
  if [ "$E2E_FAILED" != 0 ]; then
    echo "--- 面板日志（尾部）"
    docker logs "$CTL_NAME" 2>&1 | grep -v '"level":30' | tail -30
    echo "面板 e2e：$E2E_PASSED 项通过，$E2E_FAILED 项失败"; exit 1
  fi
  echo "面板 e2e：$E2E_PASSED 项全部通过"
}
main
