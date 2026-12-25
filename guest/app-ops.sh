#!/bin/bash
# 多应用安装/状态控制（面板经 docker exec --user abc 调用）：
#   app-ops.sh <appType> <install|update|status>
# 微信仍完全委托 wechat-ops.sh（它在主备 CDN、版本文件和错误文案上更细致）；
# 其余应用共用一份状态格式与通用控制能力（ops-common.sh），面板轮询逻辑无需区分类型。
set -u

APP="${1:-wechat}"
ACTION="${2:-status}"

# 微信：原样委托，保证老应用与旧调用路径零行为变化。
if [ "$APP" = wechat ]; then exec /zw/wechat-ops.sh "$ACTION"; fi

# shellcheck source=/dev/null
. /zw/app-catalog.sh
zw_app_def "$APP"

STATE_DIR="${ZW_STATE_DIR:-/config/.zw-state}"
STATUS_FILE="$STATE_DIR/status.json"
# 下载/解压工作目录（与 wechat-ops 同路径同卷，保证 mv 原子）。此前 qq_try_once 引用 $WORK_DIR 却未定义，
# 在 set -u 下会让 QQ 安装一进入即 unbound 崩溃——补上全局定义修复。
WORK_DIR="/config/.zw-dl"
# shellcheck source=/dev/null
. /zw/ops-common.sh

zw_is_installed() { [ -n "${APP_BIN:-}" ] && [ -x "$APP_BIN" ]; }
zw_current_version() { printf '%s' ''; }

print_status() {
  local installed=false v=''
  zw_is_installed && installed=true
  # Chromium 随镜像装好，没有下载安装；每次现查包版本，面板卡片上能一眼看出升级是否生效。
  if [ "$APP" = chromium ] && [ "$installed" = true ]; then
    v="$(dpkg-query -W -f='${Version}' chromium 2>/dev/null)"; v="${v%%-*}"
    zw_status_json done 100 true "$v" 'Chromium 随镜像就绪' "$(date +%s)"
    return
  fi
  zw_read_status "$installed" "$v"
}

# ---------- QQ（Linux 官方版 QQNT）----------
# 下载地址取自官网 Linux 页面所用的 linuxConfig.js（按架构选 deb），解压到数据卷 /config/qq；
# 更新即重新下载覆盖。腾讯对裸链做了实时签名校验，不带签名一律 403（大陆网络也一样，#153），
# 所以每次下载（含每次续传重试）都现签、不复用、不落盘。
QQ_CONFIG_URL="${QQ_CONFIG_URL:-https://cdn-go.cn/qq-web/im.qq.com_new/latest/rainbow/linuxConfig.js}"
QQ_SIGN_URL="${QQ_SIGN_URL:-https://im.qq.com/http2rpc/gotrpc/noauth/trpc.qqntv2.urlsign.UrlSign/GetSign}"
QQ_UA='Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/154.0.0.0 Safari/537.36'
QQ_LOCK="$STATE_DIR/.qq-install.lock"
QQ_MAX_ROUNDS=6

log_qq() { printf '[%s] %s\n' "$(date '+%F %T')" "$*" >> "$STATE_DIR/install.log" 2>/dev/null; }

# 架构 → linuxConfig.js 里的下载字段（查表代替 case）
QQ_KEY_BY_ARCH='
  amd64|x64DownloadUrl
  arm64|armDownloadUrl
'
qq_deb_key() {
  local arch row a k
  arch="$(dpkg --print-architecture 2>/dev/null)"
  while IFS='|' read -r a k; do
    a="${a//[[:space:]]/}"   # 同 deb_filename：表有缩进空格，IFS=| 不剥，必须 trim 才匹配得上
    [ "$a" = "$arch" ] && { printf '%s' "$k"; return; }
  done <<< "$QQ_KEY_BY_ARCH"
  printf '%s' ''
}

qq_sign_url() {
  local resp
  resp="$(curl -fsS --connect-timeout 20 --max-time 40 -X POST "$QQ_SIGN_URL" \
    -H 'Content-Type: application/json' \
    -H 'x-oidb: {"uint32_command":"0x9b8e","uint32_service_type":1}' \
    -H 'Origin: https://im.qq.com' -H 'Referer: https://im.qq.com/new/' \
    -A "$QQ_UA" -d "{\"url\":\"$1\"}" 2>/dev/null)" || return 0
  printf '%s' "$resp" | grep -q '"retcode":0' || return 0
  # 接口把 / 转义成 \/，提取后必须还原，否则 curl 报 URL using bad/illegal format。
  printf '%s' "$resp" | grep -o '"url":"[^"]*"' | head -1 | cut -d'"' -f4 | sed 's|\\/|/|g'
}

QQ_SIGN_FAILED='获取 QQ 下载授权失败（腾讯签名接口无响应或已变更），请稍后重试；持续失败请把面板日志发给我们'

# 拉最新版本信息，取出 deb 直链与版本号。
qq_latest() { # 打印 "url|version"；失败返回 1
  local key="$1" cfg url ver
  cfg="$(curl -fsSL --connect-timeout 20 --max-time 60 -A "$QQ_UA" "$QQ_CONFIG_URL" 2>/dev/null | tr -d '\r\n')"
  url="$(printf '%s' "$cfg" | grep -o "\"$key\":{[^}]*}" | grep -o '"deb":"[^"]*"' | head -1 | cut -d'"' -f4)"
  ver="$(printf '%s' "$cfg" | grep -o '"version":"[^"]*"' | head -1 | cut -d'"' -f4)"
  case "$url" in
    http://*.deb | https://*.deb) printf '%s|%s' "$url" "$ver"; return 0 ;;
    *) zw_write_status error 0 '获取 QQ 下载地址失败（连不上腾讯官网或页面改版），请检查网络后重试'; return 1 ;;
  esac
}

# 单轮尝试：现签一次 URL，然后用通用 zw_resume_download 断点续传（进度文案带版本号）。
# 返回 0=成功；1=签名失败；2=403 被拒；4=其他失败。QQ_TRY_RC 经全局传出 curl 退出码。
qq_try_once() {
  local url="$1" tmp="$2" total="$3" ver="$4" dl cur
  QQ_TRY_RC=1
  dl="$(qq_sign_url "$url")"
  [ -z "$dl" ] && return 1
  : > "$WORK_DIR/qq-curl.err"
  zw_resume_download "$dl" "$tmp" "$total" "$QQ_UA" "正在下载 QQ ${ver}" "$WORK_DIR/qq-curl.err"
  QQ_TRY_RC=$ZW_DL_RC
  [ "$QQ_TRY_RC" -eq 0 ] && return 0
  cur="$(zw_file_size "$tmp")"
  if [ "$total" -gt 0 ] && [ "$cur" -ge "$total" ]; then QQ_TRY_RC=0; return 0; fi
  grep -q 'error: 403' "$WORK_DIR/qq-curl.err" 2>/dev/null && return 2
  return 4
}

qq_fetch() { # 断点续传拉取 deb（每次重签）
  local url="$1" tmp="$2" total="$3" ver="$4" round=1 cur
  while [ "$round" -le "$QQ_MAX_ROUNDS" ]; do
    qq_try_once "$url" "$tmp" "$total" "$ver"
    case $? in
      0) return 0 ;;
      1) zw_write_status error 0 "$QQ_SIGN_FAILED"; return 1 ;;
      2) zw_write_status error 0 '腾讯 QQ 下载服务器拒绝了请求（HTTP 403）：签名已失效或腾讯又改了下载校验，请再次点击安装（会重新签名）；持续失败请把面板日志发给我们'; return 1 ;;
    esac
    # 前两轮一个字节没拿到且是连接类错误 → 这台机器压根连不上，续传重试没意义（同 #142 思路）。
    cur="$(zw_file_size "$tmp")"
    if [ "$round" -ge 2 ] && [ "$cur" -eq 0 ] && zw_is_unreachable_rc "$QQ_TRY_RC"; then
      zw_write_status error 0 "连不上腾讯 QQ 下载服务器（curl 退出码 $QQ_TRY_RC），请检查 DNS、防火墙或代理后重试"
      return 1
    fi
    zw_write_status downloading -1 "下载中断，正在续传重试（$round/$QQ_MAX_ROUNDS）"
    sleep 2
    round=$((round + 1))
  done
  zw_write_status error 0 '下载失败（多次续传仍未完成，请检查网络后重试）'
  return 1
}

# 磁盘预检交给通用 zw_ensure_space（口径与微信一致）。
ensure_qq_space() { zw_ensure_space "$1" "$2"; }

# HEAD 拿包体大小交给通用 zw_content_length（已带超时）。
qq_content_length() { zw_content_length "$1" "$QQ_UA"; }

install_qq() {
  # bash 在一条 local 语句中先展开所有右值再赋值，tmp="$work/qq.deb" 与 work= 同行
  # 会在 set -u 下触发 work: unbound variable，导致 QQ 一进入安装即崩溃（进度闪一下回待安装）。
  local key work cfg url ver dl total tmp holder
  work=/config/.zw-dl
  tmp="$work/qq.deb"
  key="$(qq_deb_key)"
  if [ -z "$key" ]; then
    zw_write_status error 0 "QQ 官方只提供 x86_64 / arm64 版本，当前架构（$(dpkg --print-architecture 2>/dev/null)）不支持"
    return
  fi

  # 重复点击安装时后来的直接让行。
  holder="$(zw_acquire_lock "$QQ_LOCK")" || {
    log_qq "已有安装进行中(pid=${holder:-?})，本次触发跳过"
    return
  }
  trap 'rm -rf "'"$QQ_LOCK"'" 2>/dev/null' EXIT

  mkdir -p "$work"
  zw_write_status downloading -1 '正在获取 QQ 最新版本信息'
  cfg="$(qq_latest "$key")" || return
  url="${cfg%%|*}"; ver="${cfg#*|}"
  # 只有同一个安装包才续传；版本变了就重下（裸链每次一样，签名链每次不同，不能拿来比）。
  [ "$(cat "$work/qq.url" 2>/dev/null)" = "$url" ] || rm -f "$tmp"
  printf '%s' "$url" > "$work/qq.url"
  dl="$(qq_sign_url "$url")"
  if [ -z "$dl" ]; then zw_write_status error 0 "$QQ_SIGN_FAILED"; return; fi

  total="$(qq_content_length "$dl")"
  ensure_qq_space "$total" "$work" || return

  zw_write_status downloading 0 "正在下载 QQ ${ver}"
  qq_fetch "$url" "$tmp" "$total" "$ver" || return
  # 解压/校验/原子替换交给通用流水线（wechat-ops 与 app-ops 共用）。
  ZWEC_TMP="$tmp"
  ZWEC_NEWDIR="$work/qqx"
  ZWEC_DEST="/config/qq"
  ZWEC_BIN="opt/QQ/qq"
  ZWEC_PROC="/config/qq/opt/QQ/qq"
  ZWEC_VERFILE=""
  ZWEC_CLEANUP="$tmp $work/qq.url $work/qq-curl.err"
  zw_deb_extract_commit >/dev/null
}

run_action() {
  case "$ACTION" in
    status) print_status ;;
    install | update)
      case "$APP" in
        qq) install_qq ;;
        chromium) zw_write_status done 100 'Chromium 随镜像就绪' ;;
        custom)
          if zw_is_installed; then zw_write_status done 100 '就绪'; else zw_write_status error 0 '请先在「数据卷」上传并配置自定义应用'; fi ;;
        *) printf '未知应用: %s\n' "$APP" >&2; exit 1 ;;
      esac ;;
    *) printf '用法: %s <appType> {install|update|status}\n' "$0" >&2; exit 1 ;;
  esac
}

run_action
