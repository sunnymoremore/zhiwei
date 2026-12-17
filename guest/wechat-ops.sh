#!/bin/bash
# 微信安装/状态控制。面板经 docker exec --user abc 调用（文件归属与运行用户一致）：
#   status            输出状态 JSON 供面板轮询
#   install / update  下载官方 deb → 校验 → 解压 → 原子替换 → 通知常驻循环用新版重启
# 通用状态机、磁盘预检、进度计算交给 ops-common.sh；本脚本只负责微信特有的下载源与包布局。
set -u

STATE_DIR="${ZW_STATE_DIR:-/config/.zw-state}"
STATUS_FILE="$STATE_DIR/status.json"
INSTALL_DIR="/config/wechat"          # dpkg-deb -x 解压根；二进制位于 opt/wechat/wechat
WORK_DIR="/config/.zw-dl"             # 与安装目录同卷，保证 mv 是原子操作
VERSION_FILE="$INSTALL_DIR/.zw-version"
LOCK_DIR="$STATE_DIR/.install.lock"   # 必须是全局：EXIT trap 执行时函数内 local 已出作用域（旧版踩坑）

CDN_MAIN="${WECHAT_CDN:-https://dldir1v6.qq.com/weixin/Universal/Linux}"
CDN_FALLBACK="${WECHAT_CDN_FALLBACK:-https://dldir1.qq.com/weixin/Universal/Linux}"
UA='Mozilla/5.0'
MAX_ROUNDS=6                          # 总轮次：每轮把主备两个源各试一遍

# shellcheck source=/dev/null
. /zw/ops-common.sh

wechat_bin() { printf '%s' "$INSTALL_DIR/opt/wechat/wechat"; }
zw_is_installed() { [ -x "$(wechat_bin)" ]; }
zw_current_version() { [ -f "$VERSION_FILE" ] && cat "$VERSION_FILE" || echo ''; }

log() { printf '[%s] %s\n' "$(date '+%F %T')" "$*" >> "$STATE_DIR/install.log" 2>/dev/null; }

# 架构 → 官方 deb 文件名（查表代替 case）
DEB_BY_ARCH='
  amd64|WeChatLinux_x86_64.deb
  arm64|WeChatLinux_arm64.deb
'
deb_filename() {
  local arch row a f
  arch="$(dpkg --print-architecture 2>/dev/null)"
  # 表里每行有前导缩进空格，而 IFS='|' 不剥空格 → 必须 trim key，否则 "  amd64" 永不等于 "amd64"
  # （这正是全新安装报"不支持的架构"的根因；旧应用是 case 版代码装的，未暴露）。
  while IFS='|' read -r a f; do
    a="${a//[[:space:]]/}"
    [ "$a" = "$arch" ] && { printf '%s' "$f"; return; }
  done <<< "$DEB_BY_ARCH"
  printf '%s' ''
}

# curl 退出码 → 用户可读原因（查表代替 case）
REACH_REASONS='
  6|域名解析失败（DNS）
  7|连接被拒绝
  28|连接超时
  35|TLS 握手失败
'
unreachable_reason() {
  local row code text
  while IFS='|' read -r code text; do
    code="${code//[[:space:]]/}"
    [ "$code" = "$1" ] && { printf '%s' "$text"; return; }
  done <<< "$REACH_REASONS"
  printf '%s' '未知网络错误'
}

print_status() {
  local installed=false
  zw_is_installed && installed=true
  zw_read_status "$installed" "$(zw_current_version)"
}

# 取包体大小：主备两个 CDN 各 HEAD 一次，命中即止（通用 zw_content_length 已带超时）。
probe_total_size() {
  local file="$1" base total=''
  for base in "$CDN_MAIN" "$CDN_FALLBACK"; do
    total="$(zw_content_length "$base/$file" "$UA")"
    [ "$total" != 0 ] && break
  done
  printf '%s' "${total:-0}"
}

# 单次 curl + 每秒刷新进度（交给通用 zw_resume_download）。返回 curl 退出码（经全局 CURL_RC）。
download_once() {
  zw_resume_download "$1" "$2" "$3" "$UA" '正在下载微信安装包' "$STATE_DIR/curl.err"
  CURL_RC=$ZW_DL_RC
}

check_arch() { # → deb 文件名；不支持时写错误并返回非 0
  local file
  file="$(deb_filename)"
  if [ -z "$file" ]; then
    zw_write_status error 0 '不支持的架构：微信仅提供 x86_64 / arm64'
    return 1
  fi
  printf '%s' "$file"
}

# 磁盘预检交给通用 zw_ensure_space（口径一致），本处只补一条本地诊断日志。
ensure_space() {
  local total="$1"
  if ! zw_ensure_space "$total" "$WORK_DIR"; then
    log "磁盘空间不足：$WORK_DIR 需要约 $(( $(zw_required_kb "$total") / 1024 ))MB"
    return 1
  fi
  return 0
}

# 一轮 = 两个镜像源各试一次；成功（rc=0）立即短路返回。
try_mirrors() {
  local file="$1" tmp="$2" total="$3" base
  for base in "$CDN_MAIN" "$CDN_FALLBACK"; do
    download_once "$base/$file" "$tmp" "$total"
    if [ "$CURL_RC" -eq 0 ]; then return 0; fi
    log "curl 退出码 $CURL_RC（base=$base），已下 $(zw_file_size "$tmp") 字节"
  done
  return 1
}

# 断点续传拉取：不用 curl --retry（它重试前会截掉已下部分、从本次起点重下），
# 由这里每次按已下字节继续，并在主备 CDN 间轮换；卡住 60 秒无 1KB 即中断。
fetch_installer() {
  local file="$1" tmp="$2" total="$3" round=1 rc=1 unreachable=0 cur
  while [ "$round" -le "$MAX_ROUNDS" ]; do
    if try_mirrors "$file" "$tmp" "$total"; then rc=0; break; fi
    cur="$(zw_file_size "$tmp")"
    if [ "$total" -gt 0 ] && [ "$cur" -ge "$total" ]; then rc=0; break; fi
    # 前两轮一个字节没拿到且是连接类错误 → 这台机器压根连不上，续传重试没意义（issue #142）。
    if [ "$round" -ge 2 ] && [ "$cur" -eq 0 ] && zw_is_unreachable_rc "$CURL_RC"; then
      unreachable=1
      break
    fi
    zw_write_status downloading -1 "下载中断，正在续传重试（$round/$MAX_ROUNDS）"
    sleep 2
    round=$((round + 1))
  done
  log "下载结束 rc=$rc，已下 $(zw_file_size "$tmp")/$total"
  [ "$unreachable" -eq 1 ] && { explain_unreachable "$rc"; return 1; }
  [ "$rc" -ne 0 ] && { explain_download_failure "$rc"; return 1; }
  return 0
}

# 两个源都连不上：快速失败并解释（顺带说明镜像不含微信本体，用户常以为拉好镜像就该有微信）。
explain_unreachable() {
  local why; why="$(unreachable_reason "$1")"
  log "两个下载地址均连不上（rc=$1 $why），快速失败"
  zw_write_status error 0 "连不上腾讯微信下载服务器 dldir1.qq.com（${why}）。知微镜像不含微信本体，首次需从腾讯官方地址下载，请确认这台机器能访问 dldir1.qq.com（检查 DNS、防火墙或代理）后重试"
}

# 下载失败归因：rc=23 是本地写失败，几乎总是盘写满；再 df 复查，别误导用户去查网络。
explain_download_failure() {
  local avail
  avail="$(zw_disk_available_kb "$WORK_DIR")"
  if [ "$1" -eq 23 ] || { [ -n "$avail" ] && [ "${avail:-0}" -lt 51200 ] 2>/dev/null; }; then
    log "判定为磁盘空间不足（rc=$1，可用 ${avail:-?}KB）"
    zw_write_status error 0 '磁盘空间不足，下载无法写入。请在宿主清理磁盘/旧镜像（docker image prune）后重试'
    return
  fi
  zw_write_status error 0 '下载失败（多次续传仍未完成，请检查网络/镜像后重试）'
}

do_install() {
  local file tmp total holder
  file="$(check_arch)" || return
  mkdir -p "$STATE_DIR" "$WORK_DIR"
  # 重复点击安装时后来的直接让行：让正在跑的续传自己下完，不要每次删掉下到一半的包。
  holder="$(zw_acquire_lock "$LOCK_DIR")" || {
    log "已有安装进行中(pid=${holder:-?})，本次触发跳过"
    return
  }
  trap 'rm -rf "$LOCK_DIR" 2>/dev/null' EXIT
  log "开始安装 file=$file pid=$holder"
  tmp="$WORK_DIR/wechat.deb"
  : > "$STATE_DIR/curl.err"

  total="$(probe_total_size "$file")"
  ensure_space "$total" || return

  zw_write_status downloading 0 '正在下载微信安装包'
  fetch_installer "$file" "$tmp" "$total" || return

  # 解压/校验/原子替换交给通用流水线（wechat-ops 与 app-ops 共用）。
  ZWEC_TMP="$tmp"
  ZWEC_NEWDIR="$WORK_DIR/new"
  ZWEC_DEST="$INSTALL_DIR"
  ZWEC_BIN="opt/wechat/wechat"
  ZWEC_PROC="$INSTALL_DIR/opt/wechat/wechat"
  ZWEC_VERFILE="$VERSION_FILE"
  ZWEC_CLEANUP="$WORK_DIR"
  zw_deb_extract_commit >/dev/null || return
}

main() {
  case "${1:-status}" in
    status) print_status ;;
    install | update) do_install ;;
    *) printf '用法: %s {install|update|status}\n' "$0" >&2; exit 1 ;;
  esac
}

main "$@"
