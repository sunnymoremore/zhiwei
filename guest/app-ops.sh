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

# ---------- Thunderbird（Mozilla 官方邮件客户端）----------
# amd64：download.mozilla.org 官方 tar.xz（zh-CN），下载后用同版本 release 的 SHA256SUMS 校验；
# arm64：Mozilla 不发布官方 Linux/arm64 包，改用 Debian bookworm 仓库 thunderbird deb
#（apt-get download 拿官方签名包，解压到数据卷，补顶层软链统一二进制路径）。
TB_LOCK="$STATE_DIR/.tb-install.lock"
TB_VER_URL='https://product-details.mozilla.org/1.0/thunderbird_versions.json'
TB_DL_URL='https://download.mozilla.org/?product=thunderbird-latest-ssl&os=linux64&lang=zh-CN'
TB_UA='Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Thunderbird/140.0'

log_tb() { printf '[%s] %s\n' "$(date '+%F %T')" "$*" >> "$STATE_DIR/install.log" 2>/dev/null; }

# tar.xz 原子落盘（tar 包不走 zw_deb_extract_commit，解压/替换逻辑与共用流水线等价）。
tb_tar_commit() {
  local tmp="$1" ver="$2"
  zw_write_status extracting 92 '正在解压安装'
  rm -rf /config/.zw-dl/tbx; mkdir -p /config/.zw-dl/tbx
  if ! tar -xJf "$tmp" -C /config/.zw-dl/tbx || [ ! -x /config/.zw-dl/tbx/thunderbird/thunderbird ]; then
    rm -rf /config/.zw-dl/tbx "$tmp"
    zw_write_status error 0 '解压失败或安装包不完整，请再次点击安装（将重新下载）'
    return 1
  fi
  zw_write_status installing 96 '正在安装'
  rm -rf /config/thunderbird.old
  [ -e /config/thunderbird ] && mv /config/thunderbird /config/thunderbird.old
  mv /config/.zw-dl/tbx/thunderbird /config/thunderbird
  rm -rf /config/thunderbird.old "$tmp"
  zw_write_status done 100 '安装完成' "$ver"
  pkill -f '/config/thunderbird/thunderbird' 2>/dev/null || true
}

install_thunderbird() {
  local work tmp arch ver url sums want cur holder
  work=/config/.zw-dl
  tmp="$work/thunderbird.tar.xz"
  arch="$(dpkg --print-architecture 2>/dev/null)"
  holder="$(zw_acquire_lock "$TB_LOCK")" || { log_tb "已有安装进行中(pid=${holder:-?})，本次触发跳过"; return; }
  trap 'rm -rf "'"$TB_LOCK"'" 2>/dev/null' EXIT
  mkdir -p "$work"

  if [ "$arch" = arm64 ]; then
    if ! command -v apt-get >/dev/null 2>&1; then
      zw_write_status error 0 '容器内没有 apt-get，无法安装 arm64 版 Thunderbird'
      return
    fi
    # Debian 仓（尤其跨境链路）经常超时/断流：按实测速度依次尝试国内镜像 → 官方源，共四档。
    # 实测（2027-01）：清华 main 直下 thunderbird 1:153.9.0esr 约 80MB 仅数秒；最新版就在 main 仓，
    # 无需 security 仓（其证书在容器内不受信，反而报错）。每档带 acquire 超时与重试参数，
    # 失败即进下一档，全部失败才报错。
    local tb_ok=0 tb_try tb_src deb=""
    local apt_opts='-o Acquire::Languages=none -o Acquire::Retries=3 -o Acquire::http::Timeout=40 -o Acquire::https::Timeout=40'
    for tb_try in 1 2 3 4; do
      case "$tb_try" in
        1) tb_src='deb https://mirrors.tuna.tsinghua.edu.cn/debian bookworm main'; zw_write_status downloading -1 '正在从清华镜像下载 Thunderbird（arm64 无 Mozilla 官方包）' ;;
        2) tb_src='deb https://mirrors.aliyun.com/debian bookworm main';           zw_write_status downloading -1 '清华镜像未成功，正在从阿里云镜像重试…' ;;
        3) tb_src='deb https://mirrors.ustc.edu.cn/debian bookworm main';          zw_write_status downloading -1 '正在从中科大镜像重试…' ;;
        4) tb_src='deb https://deb.debian.org/debian bookworm main';               zw_write_status downloading -1 '国内镜像均未成功，正在从 Debian 官方源重试…' ;;
      esac
      rm -f /etc/apt/sources.list.d/zw-tb-mirror.list
      printf '%s\n' "$tb_src" > /etc/apt/sources.list.d/zw-tb-mirror.list
      (apt-get $apt_opts update -qq 2>/dev/null; cd "$work" && apt-get $apt_opts download thunderbird 2>/dev/null) || true
      deb="$(ls -t "$work"/thunderbird_*.deb 2>/dev/null | head -1)"
      [ -n "$deb" ] && { tb_ok=1; break; }
    done
    rm -f /etc/apt/sources.list.d/zw-tb-mirror.list
    if [ "$tb_ok" != 1 ]; then
      zw_write_status error 0 '从 Debian 仓库下载 Thunderbird 失败（官方源与镜像源均未成功），请检查网络后重试'
      return
    fi
    ZWEC_TMP="$deb"
    ZWEC_NEWDIR="$work/tbx"
    ZWEC_DEST="/config/thunderbird"
    ZWEC_BIN="usr/lib/thunderbird/thunderbird"
    ZWEC_PROC="/config/thunderbird/usr/lib/thunderbird/thunderbird"
    ZWEC_VERFILE=""
    ZWEC_CLEANUP=""
    ver="$(zw_deb_extract_commit)"
    # deb 结构里二进制在 usr/lib 下，补顶层软链让 zw_app_binary 的统一路径生效。
    [ -x /config/thunderbird/usr/lib/thunderbird/thunderbird ] && \
      ln -sfn usr/lib/thunderbird/thunderbird /config/thunderbird/thunderbird
    return
  fi

  # amd64：版本信息 → 官方 CDN 直链 → 同版本 SHA256SUMS 校验。
  zw_write_status downloading -1 '正在获取 Thunderbird 最新版本信息'
  ver="$(curl -fsSL --connect-timeout 20 --max-time 60 "$TB_VER_URL" 2>/dev/null | grep -o '"LATEST_THUNDERBIRD_VERSION": *"[^"]*"' | head -1 | cut -d'"' -f4)"
  if [ -z "$ver" ]; then
    zw_write_status error 0 '获取 Thunderbird 版本信息失败（连不上 Mozilla），请检查网络后重试'
    return
  fi
  url="$(curl -fsSL -o /dev/null -w '%{url_effective}' --connect-timeout 20 --max-time 60 "$TB_DL_URL" 2>/dev/null)"
  case "$url" in
    https://*.tar.xz) ;;
    *) zw_write_status error 0 '获取 Thunderbird 下载地址失败（Mozilla 下载入口无响应或改版），请稍后重试'; return ;;
  esac
  total="$(zw_content_length "$url" "$TB_UA")"
  zw_ensure_space "$total" "$work" || return
  zw_write_status downloading 0 "正在下载 Thunderbird ${ver}"
  : > "$work/tb-curl.err"
  zw_resume_download "$url" "$tmp" "$total" "$TB_UA" "正在下载 Thunderbird ${ver}" "$work/tb-curl.err"
  if [ "$ZW_DL_RC" -ne 0 ]; then
    zw_write_status error 0 '下载失败（下载中断或网络不可达，请检查网络后重试）'
    return
  fi
  # 校验：release 目录的 SHA256SUMS 是 Mozilla 官方校验文件；拿不到或对不上都拒绝安装。
  zw_write_status downloading 95 '正在校验安装包'
  sums="$(curl -fsSL --connect-timeout 20 --max-time 60 \
    "https://archive.mozilla.org/pub/thunderbird/releases/${ver}/SHA256SUMS" 2>/dev/null |
    grep "linux-x86_64/zh-CN/thunderbird-${ver}.tar.xz" | awk '{print $1}')"
  if [ -z "$sums" ]; then
    rm -f "$tmp"
    zw_write_status error 0 '无法获取 Mozilla 官方校验文件（SHA256SUMS），为安全起见未安装，请稍后重试'
    return
  fi
  want="$(printf '%s' "$sums" | head -1)"
  cur="$(sha256sum "$tmp" 2>/dev/null | awk '{print $1}')"
  if [ "$cur" != "$want" ]; then
    rm -f "$tmp"
    zw_write_status error 0 '安装包校验失败（SHA256 不符），已清理，请再次点击安装重新下载'
    return
  fi
  tb_tar_commit "$tmp" "$ver"
}

# ---------- Betterbird（Thunderbird 精修分支，153 ESR 同底子）----------
# 仅官方 Linux Archive（tar.xz，x64）——无 arm64 官方包（NAS x86 主力场景不受影响）。
# 版本锚定 ESR-bb 系列，SHA256 从官方 sha256-<major>.txt 清单按文件名匹配，拿不到或对不上都拒绝安装。
# profile 与 Thunderbird 完全兼容（共用 ~/.thunderbird 机制，seed_thunderbird_prefs 同样生效）。
BB_VER='153.9.0esr-bb15'
BB_URL="https://www.betterbird.eu/downloads/LinuxArchive/betterbird-${BB_VER}.en-US.linux-x86_64.tar.xz"
BB_SUMS_URL='https://www.betterbird.eu/downloads/sha256-153.txt'
BB_LOCK="$STATE_DIR/.bb-install.lock"
BB_UA='Mozilla/5.0 (X11; Linux x86_64; rv:153.0) Gecko/20100101 Betterbird/153.0'

log_bb() { printf '[%s] %s\n' "$(date '+%F %T')" "$*" >> "$STATE_DIR/install.log" 2>/dev/null; }

bb_tar_commit() {
  local tmp="$1"
  zw_write_status extracting 92 '正在解压安装'
  rm -rf /config/.zw-dl/bbx; mkdir -p /config/.zw-dl/bbx
  if ! tar -xJf "$tmp" -C /config/.zw-dl/bbx || [ ! -x /config/.zw-dl/bbx/betterbird/betterbird ]; then
    rm -rf /config/.zw-dl/bbx "$tmp"
    zw_write_status error 0 '解压失败或安装包不完整，请再次点击安装（将重新下载）'
    return 1
  fi
  zw_write_status installing 96 '正在安装'
  rm -rf /config/betterbird.old
  [ -e /config/betterbird ] && mv /config/betterbird /config/betterbird.old
  mv /config/.zw-dl/bbx/betterbird /config/betterbird
  rm -rf /config/betterbird.old "$tmp"
  zw_write_status done 100 '安装完成' "$BB_VER"
  pkill -f '/config/betterbird/betterbird' 2>/dev/null || true
}

install_betterbird() {
  local work tmp arch sums want cur total holder
  work=/config/.zw-dl
  tmp="$work/betterbird.tar.xz"
  arch="$(dpkg --print-architecture 2>/dev/null)"
  holder="$(zw_acquire_lock "$BB_LOCK")" || { log_bb "已有安装进行中(pid=${holder:-?})，本次触发跳过"; return; }
  trap 'rm -rf "'"$BB_LOCK"'" 2>/dev/null' EXIT
  mkdir -p "$work"
  if [ "$arch" != amd64 ]; then
    zw_write_status error 0 "Betterbird 官方仅提供 x64 安装包（当前架构 $arch），暂无法安装"
    return
  fi
  zw_write_status downloading 0 "正在下载 Betterbird ${BB_VER}"
  total="$(zw_content_length "$BB_URL" "$BB_UA")"
  zw_ensure_space "$total" "$work" || return
  : > "$work/bb-curl.err"
  zw_resume_download "$BB_URL" "$tmp" "$total" "$BB_UA" "正在下载 Betterbird ${BB_VER}" "$work/bb-curl.err"
  if [ "$ZW_DL_RC" -ne 0 ]; then
    zw_write_status error 0 '下载失败（下载中断或网络不可达，请检查网络后重试）'
    return
  fi
  zw_write_status downloading 95 '正在校验安装包'
  sums="$(curl -fsSL --connect-timeout 20 --max-time 60 "$BB_SUMS_URL" 2>/dev/null |
    grep "betterbird-${BB_VER}.en-US.linux-x86_64.tar.xz" | awk '{print $1}')"
  if [ -z "$sums" ]; then
    rm -f "$tmp"
    zw_write_status error 0 '无法获取 Betterbird 官方校验文件（SHA256 清单），为安全起见未安装，请稍后重试'
    return
  fi
  want="$(printf '%s' "$sums" | head -1)"
  cur="$(sha256sum "$tmp" 2>/dev/null | awk '{print $1}')"
  if [ "$cur" != "$want" ]; then
    rm -f "$tmp"
    zw_write_status error 0 '安装包校验失败（SHA256 不符），已清理，请再次点击安装重新下载'
    return
  fi
  bb_tar_commit "$tmp"
}

# ---------- WorkBuddy（腾讯官方 AI 办公台，Electron）----------
# 清单取官网下载页同款接口 copilot.tencent.com/v2/update（按架构选 platform 参数），
# 返回 version/url/sha256hash，三件套齐全后按 QQ 同一套 deb 流水线安装。
WB_MANIFEST_URL="${WB_MANIFEST_URL:-https://copilot.tencent.com/v2/update}"
WB_UA='Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/154.0.0.0 Safari/537.36'
WB_LOCK="$STATE_DIR/.wb-install.lock"

log_wb() { printf '[%s] %s\n' "$(date '+%F %T')" "$*" >> "$STATE_DIR/install.log" 2>/dev/null; }

wb_platform() {
  case "$(dpkg --print-architecture 2>/dev/null)" in
    amd64) printf '%s' workbuddy-linux-x64-deb ;;
    arm64) printf '%s' workbuddy-linux-arm64-deb ;;
    *) printf '%s' '' ;;
  esac
}

# 拉清单，输出 "url|version|sha256"；失败返回 1。
wb_latest() {
  local p resp url ver sha
  p="$(wb_platform)"
  if [ -z "$p" ]; then
    zw_write_status error 0 "WorkBuddy 官方只提供 x86_64 / arm64 版本，当前架构（$(dpkg --print-architecture 2>/dev/null)）不支持"
    return 1
  fi
  resp="$(curl -fsSL --connect-timeout 20 --max-time 60 -A "$WB_UA" "${WB_MANIFEST_URL}?platform=${p}" 2>/dev/null)" || {
    zw_write_status error 0 '获取 WorkBuddy 版本信息失败（连不上腾讯官方服务），请检查网络后重试'
    return 1
  }
  url="$(printf '%s' "$resp" | grep -o '"url":"[^"]*"' | head -1 | cut -d'"' -f4)"
  ver="$(printf '%s' "$resp" | grep -o '"version":"[^"]*"' | head -1 | cut -d'"' -f4)"
  sha="$(printf '%s' "$resp" | grep -o '"sha256hash":"[^"]*"' | head -1 | cut -d'"' -f4)"
  case "$url" in
    http*://*.deb) [ -n "$sha" ] && { printf '%s|%s|%s' "$url" "$ver" "$sha"; return 0; } ;;
  esac
  zw_write_status error 0 'WorkBuddy 官方清单格式异常（可能已改版），请把面板日志发给我们'
  return 1
}

install_workbuddy() {
  local work tmp cfg url ver sha total tmpsha rest holder
  work=/config/.zw-dl
  tmp="$work/workbuddy.deb"
  holder="$(zw_acquire_lock "$WB_LOCK")" || { log_wb "已有安装进行中(pid=${holder:-?})，本次触发跳过"; return; }
  trap 'rm -rf "'"$WB_LOCK"'" 2>/dev/null' EXIT
  mkdir -p "$work"

  zw_write_status downloading -1 '正在获取 WorkBuddy 最新版本信息'
  cfg="$(wb_latest)" || return
  url="${cfg%%|*}"; rest="${cfg#*|}"; ver="${rest%%|*}"; sha="${rest#*|}"

  # 官方 sha256 只对同一个安装包有效；版本变了就重下，避免拿旧半包续传新版本。
  [ "$(cat "$work/wb.url" 2>/dev/null)" = "$url" ] || rm -f "$tmp"
  printf '%s' "$url" > "$work/wb.url"
  total="$(zw_content_length "$url" "$WB_UA")"
  zw_ensure_space "$total" "$work" || return

  zw_write_status downloading 0 "正在下载 WorkBuddy ${ver}"
  : > "$work/wb-curl.err"
  zw_resume_download "$url" "$tmp" "$total" "$WB_UA" "正在下载 WorkBuddy ${ver}" "$work/wb-curl.err"
  if [ "$ZW_DL_RC" -ne 0 ]; then
    zw_write_status error 0 '下载失败（下载中断或网络不可达，请检查网络后重试）'
    return
  fi
  zw_write_status downloading 95 '正在校验安装包'
  tmpsha="$(sha256sum "$tmp" 2>/dev/null | awk '{print $1}')"
  if [ "$tmpsha" != "$sha" ]; then
    rm -f "$tmp"
    zw_write_status error 0 '安装包校验失败（与官方 SHA256 不符），已清理，请再次点击安装重新下载'
    return
  fi
  ZWEC_TMP="$tmp"
  ZWEC_NEWDIR="$work/wbx"
  ZWEC_DEST="/config/workbuddy"
  ZWEC_BIN="opt/WorkBuddy/workbuddy"
  ZWEC_PROC="/config/workbuddy/opt/WorkBuddy/workbuddy"
  ZWEC_VERFILE=""
  ZWEC_CLEANUP="$tmp $work/wb.url $work/wb-curl.err"
  zw_deb_extract_commit >/dev/null
}

run_action() {
  case "$ACTION" in
    status) print_status ;;
    install | update)
      case "$APP" in
        qq) install_qq ;;
        thunderbird) install_thunderbird ;;
        betterbird) install_betterbird ;;
        workbuddy) install_workbuddy ;;
        chromium) zw_write_status done 100 'Chromium 随镜像就绪' ;;
        custom)
          if zw_is_installed; then zw_write_status done 100 '就绪'; else zw_write_status error 0 '请先在「数据卷」上传并配置自定义应用'; fi ;;
        *) printf '未知应用: %s\n' "$APP" >&2; exit 1 ;;
      esac ;;
    *) printf '用法: %s <appType> {install|update|status}\n' "$0" >&2; exit 1 ;;
  esac
}

run_action
