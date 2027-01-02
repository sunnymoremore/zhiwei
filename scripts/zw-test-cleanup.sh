#!/usr/bin/env bash
# 共享 Docker 宿主上安全清理「知微」E2E 测试资源。
#
# 设计原则：只认本次测试显式登记的 app id，拒绝通配符/模糊匹配；
# 生产应用与测试应用共用 zhiwei-app-<id>/zhiwei-data-<id> 命名，任何按前缀批量清理都会误删生产数据。
# 规则说明见 docs/shared-host-e2e-safety.md。
#
# 用法:
#   scripts/zw-test-cleanup.sh --app-ids "4ce213c460,a7ca424ea2" \
#       [--panel-container zhiwei-panel-verify131] \
#       [--data-root /vol3/1000/app/zhiwei-verify-131/data-root] \
#       [--dry-run]
set -euo pipefail

usage() {
  cat <<'USAGE'
用法: scripts/zw-test-cleanup.sh --app-ids "<id1>,<id2>" [选项]

必填:
  --app-ids <ids>          本次测试创建的应用 id，逗号分隔（只允许 8-24 位十六进制）
可选:
  --panel-container <名>   本次测试面板容器名（必须以 zhiwei-panel- 开头，禁止 zhiwei-panel）
  --data-root <目录>       测试用 ZW_DATA_ROOT（只删除 <目录>/zhiwei-data-<id>）
  --dry-run                只打印将删除的资源，不执行
  -h, --help               显示帮助
USAGE
}

APP_IDS=""
PANEL=""
DATA_ROOT=""
DRY_RUN=0

while [ $# -gt 0 ]; do
  case "$1" in
    --app-ids) [ $# -ge 2 ] || { echo "缺少 --app-ids 的值" >&2; exit 2; }; APP_IDS=$2; shift 2 ;;
    --panel-container) [ $# -ge 2 ] || { echo "缺少 --panel-container 的值" >&2; exit 2; }; PANEL=$2; shift 2 ;;
    --data-root) [ $# -ge 2 ] || { echo "缺少 --data-root 的值" >&2; exit 2; }; DATA_ROOT=$2; shift 2 ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "未知参数: $1" >&2; usage >&2; exit 2 ;;
  esac
done

refuse() { echo "拒绝: $*" >&2; exit 2; }

[ -n "$APP_IDS" ] || refuse "必须通过 --app-ids 显式指定应用 id（不支持空值/通配符清理）"

# 解析并校验 app id，拒绝任何通配或可疑写法
CLEAN_IDS=()
IFS=',' read -r -a RAW_IDS <<< "$APP_IDS"
for raw in "${RAW_IDS[@]}"; do
  id="${raw//[[:space:]]/}"
  [ -n "$id" ] || continue
  case "$id" in
    *'*'*|*'?'*|*'['*|*']'*|*'$'*|*'('*|*')'*|*'|'*|*'&'*|*';'*|*'/'*|*'.'*)
      refuse "app id 含非法字符或通配符: $id" ;;
  esac
  [[ "$id" =~ ^[0-9a-fA-F]{8,24}$ ]] || refuse "app id 格式不合法（需 8-24 位十六进制）: $id"
  CLEAN_IDS+=("$id")
done
[ "${#CLEAN_IDS[@]}" -gt 0 ] || refuse "未解析到任何有效 app id"

if [ -n "$PANEL" ]; then
  [ "$PANEL" != "zhiwei-panel" ] || refuse "禁止清理生产面板容器 zhiwei-panel"
  [[ "$PANEL" == zhiwei-panel-* ]] || refuse "--panel-container 只接受 zhiwei-panel- 前缀的测试容器名: $PANEL"
  case "$PANEL" in
    *'*'*|*'?'*|*'/'*|*' '*) refuse "panel 容器名含非法字符: $PANEL" ;;
  esac
fi

if [ -n "$DATA_ROOT" ]; then
  [ "$DATA_ROOT" != "/" ] || refuse "--data-root 不能是 /"
  [[ "$DATA_ROOT" == /* ]] || refuse "--data-root 必须是绝对路径: $DATA_ROOT"
  case "$DATA_ROOT" in
    *'/../'*|*'/..'|*'/./'*|*'/.'*) refuse "--data-root 不允许包含 . 或 ..: $DATA_ROOT" ;;
    /vol1/docker/volumes*|/var/lib/docker*|/vol1|/vol3|/vol2|/vol1/docker|/vol3/1000)
      refuse "--data-root 指向 Docker 卷目录或卷根，禁止使用: $DATA_ROOT" ;;
  esac
fi

echo "将只清理以下显式资源："
[ -n "$PANEL" ] && echo "  容器 $PANEL"
for id in "${CLEAN_IDS[@]}"; do
  echo "  容器 zhiwei-app-$id"
  echo "  卷   zhiwei-data-$id"
  [ -n "$DATA_ROOT" ] && echo "  目录 $DATA_ROOT/zhiwei-data-$id"
done

if command -v docker >/dev/null 2>&1; then
  echo "（提示）当前宿主上其他知微应用容器（不会被本脚本触碰）："
  docker ps -a --format '{{.Names}}' 2>/dev/null | grep -E '^zhiwei-app-' | while read -r n; do
    keep=1
    for id in "${CLEAN_IDS[@]}"; do [ "$n" = "zhiwei-app-$id" ] && keep=0; done
    [ "$keep" -eq 1 ] && echo "  $n"
  done || true
fi

if [ "$DRY_RUN" -eq 1 ]; then
  echo "dry-run：未执行任何删除"
  exit 0
fi

if [ -n "$PANEL" ]; then
  docker rm -f "$PANEL" >/dev/null 2>&1 || true
fi
for id in "${CLEAN_IDS[@]}"; do
  docker rm -f "zhiwei-app-$id" >/dev/null 2>&1 || true
  docker volume rm "zhiwei-data-$id" >/dev/null 2>&1 || true
  if [ -n "$DATA_ROOT" ] && [ -d "$DATA_ROOT/zhiwei-data-$id" ]; then
    rm -rf -- "$DATA_ROOT/zhiwei-data-$id"
  fi
done
echo "清理完成（仅限上述显式资源）"
