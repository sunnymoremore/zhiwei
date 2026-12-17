#!/bin/bash
# 应用安装控制器的公共能力（被 app-ops.sh / wechat-ops.sh source，不直接执行）。
#
# 抽出这层的动因：原先微信与各应用的 install/status 各自维护一份状态写入、残留锁判定、
# 断点续传进度和磁盘预检实现，改一处容易漏另一处（issue #142/#144 都是这类不一致）。
# 公共库只管「通用的状态机与系统交互」，各应用保留自己的下载地址、包格式与安装步骤。
#
# 调用方约定（source 之前或之后定义均可，函数调用时读取）：
#   STATE_DIR      状态目录（默认 /config/.zw-state）
#   STATUS_FILE    状态文件（默认 $STATE_DIR/status.json）
#   zw_is_installed      返回 0 表示应用已安装（各应用实现）
#   zw_current_version   输出当前版本串（可选，缺省空串）
set -u

ZW_STATE_DIR="${ZW_STATE_DIR:-/config/.zw-state}"
ZW_STATUS_FILE="${ZW_STATUS_FILE:-$ZW_STATE_DIR/status.json}"

# 把任意文本转义成合法 JSON 字符串内容：反斜杠、双引号、控制字符。
# 旧写法用 %s 直插 message/version，文案一旦含引号/反斜杠/换行就产出非法 JSON，面板轮询解析直接崩。
zw_json_escape() {
  local s=$1
  s=${s//\\/\\\\}
  s=${s//\"/\\\"}
  s=${s//$'\n'/\\n}
  s=${s//$'\r'/\\r}
  s=${s//$'\t'/\\t}
  printf '%s' "$s"
}

# 输出统一的状态 JSON。字段顺序固定，面板解析与日志比对都依赖它。
zw_status_json() {
  local phase="$1" percent="$2" installed="$3" version="$4" message="$5"
  printf '{"phase":"%s","percent":%s,"installed":%s,"version":"%s","message":"%s","updatedAt":%s}\n' \
    "$phase" "$percent" "$installed" "$(zw_json_escape "$version")" "$(zw_json_escape "$message")" "$(date +%s)"
}

# 写入状态前先落临时文件再原子替换：面板轮询与安装进程并发时不会读到半截 JSON。
zw_write_status() {
  local phase="$1" percent="$2" message="$3" version="${4:-}"
  local installed=false
  zw_is_installed && installed=true
  [ -n "$version" ] || version="$(zw_current_version 2>/dev/null || true)"
  mkdir -p "$ZW_STATE_DIR"
  zw_status_json "$phase" "$percent" "$installed" "$version" "$message" > "$ZW_STATUS_FILE.tmp"
  mv -f "$ZW_STATUS_FILE.tmp" "$ZW_STATUS_FILE"
}

# 安装进程识别模式：实际入口是 app-ops.sh / wechat-ops.sh（被本库 source 的调用方），带 install/update 子命令。
# 历史遗留写成 `ctl\.sh`（上游改名前的名字），改名后永不匹配 → 活安装被误判为「已中断」、活锁被当残留抢走。
ZW_INSTALLER_PATTERN='(app-ops|wechat-ops)\.sh .*(install|update)'

# 容器内是否还有安装进程在跑。读状态的进程自身不是安装进程，无需排除。
# 没有 pgrep 时无从判断，按「在跑」处理：宁可不纠正，也别把真在装的误报成中断（issue #144）。
zw_installer_running() {
  command -v pgrep >/dev/null 2>&1 || return 0
  pgrep -f "$ZW_INSTALLER_PATTERN" >/dev/null 2>&1
}

# 读取状态并处理「持久卷上残留的进行中」：状态在容器重启/升级后停在中途，进程却已不在，
# 面板在 busy 阶段禁用按钮 → 用户无法重试。只改输出、不回写文件，避免与刚启动的安装抢写。
# 用法：zw_read_status <installed> <version>
zw_read_status() {
  local installed="$1" version="$2" now
  now="$(date +%s)"
  if [ ! -f "$ZW_STATUS_FILE" ]; then
    if [ "$installed" = true ]; then
      zw_status_json done 100 true "$version" '已安装' "$now"
    else
      zw_status_json idle 0 false '' '未安装' "$now"
    fi
    return
  fi
  local s
  s="$(cat "$ZW_STATUS_FILE")"
  if printf '%s' "$s" | grep -Eq '"phase":"(downloading|extracting|installing)"' && ! zw_installer_running; then
    # 读状态与查进程不在同一刻：安装可能恰好在两步之间写完终态，再读一次确认。
    s="$(cat "$ZW_STATUS_FILE")"
    if printf '%s' "$s" | grep -Eq '"phase":"(downloading|extracting|installing)"'; then
      zw_status_json error 0 "$installed" "$version" '上次安装被中断（容器重启或升级），请重新点击安装' "$now"
      return
    fi
  fi
  printf '%s\n' "$s"
}

# pid 是否为【另一个活着的安装进程】。锁在持久卷上，容器重建后 pid 可能被无关进程复用；
# 只靠 kill -0 会误判「安装进行中」，一次误判就永久卡住重试（issue #142），必须核对 cmdline。
zw_is_installer_pid() {
  local pid="$1"
  { [ -n "$pid" ] && [ "$pid" != "$$" ] && kill -0 "$pid" 2>/dev/null; } || return 1
  tr '\0' ' ' < "/proc/$pid/cmdline" 2>/dev/null | grep -Eq "$ZW_INSTALLER_PATTERN"
}

# curl 退出码 → 是否属于「根本连不上服务器」（DNS / 拒绝 / 超时 / TLS 握手失败）
zw_is_unreachable_rc() { case "$1" in 6 | 7 | 28 | 35) return 0 ;; *) return 1 ;; esac; }

# 下载进度：预留前 90% 给下载，后 10% 留给解压/落盘；total 未知时用 -1 表示不确定。
zw_progress_pct() {
  local current="$1" total="$2"
  [ "$total" -gt 0 ] 2>/dev/null || { printf '%s' -1; return; }
  local pct=$((current * 90 / total))
  [ "$pct" -gt 90 ] && pct=90
  printf '%s' "$pct"
}

zw_file_size() { stat -c%s "$1" 2>/dev/null || echo 0; }

# —— 通用 deb 解压→完整性校验→原子替换→完成通知（wechat-ops / app-ops 共用，消除两处重复的安装尾段）——
# 调用前由调用方设置这些全局（避免把长参数串传来传去）：
#   ZWEC_TMP      下载到的 deb 临时文件
#   ZWEC_NEWDIR   解压目标临时目录（原子替换的源）
#   ZWEC_DEST     最终安装目录（旧目录会被移到 ${DEST}.old 再删除）
#   ZWEC_BIN      解压树内相对可执行路径（如 opt/wechat/wechat），用于校验包完整且含程序
#   ZWEC_PROC     运行中的进程匹配串（安装完 pkill，让常驻循环用新版重拉）
#   ZWEC_VERFILE  非空则把完整版本号写入该文件（微信用；QQ 留空，版本走状态字段）
#   ZWEC_CLEANUP  空格分隔的额外清理路径（如各自的工作目录/临时元数据）
# 成功：写 done 状态、打印版本号、返回 0；失败：写 error 状态、返回 1。
zw_deb_extract_commit() {
  local ver
  zw_write_status extracting 92 '正在解压安装'
  # dpkg-deb 能读出版本才算完整包，半包会解压失败或装出坏程序。
  if ! ver="$(dpkg-deb -f "$ZWEC_TMP" Version 2>/dev/null)"; then
    rm -f "$ZWEC_TMP"
    zw_write_status error 0 '安装包不完整或损坏，已清理，请再次点击安装（将重新下载）'
    return 1
  fi
  rm -rf "$ZWEC_NEWDIR"; mkdir -p "$ZWEC_NEWDIR"
  if ! dpkg-deb -x "$ZWEC_TMP" "$ZWEC_NEWDIR" 2>/dev/null || [ ! -x "$ZWEC_NEWDIR/$ZWEC_BIN" ]; then
    rm -rf "$ZWEC_NEWDIR" $ZWEC_CLEANUP
    zw_write_status error 0 '解压失败或安装包里没有可执行文件，请重试'
    return 1
  fi
  # 原子替换：新目录就位后旧目录即刻退役，全程不留半装状态。
  zw_write_status installing 96 '正在安装'
  rm -rf "${ZWEC_DEST}.old"
  [ -e "$ZWEC_DEST" ] && mv "$ZWEC_DEST" "${ZWEC_DEST}.old"
  mv "$ZWEC_NEWDIR" "$ZWEC_DEST"
  [ -n "$ZWEC_VERFILE" ] && printf '%s' "$ver" > "$ZWEC_VERFILE"
  rm -rf "${ZWEC_DEST}.old" $ZWEC_CLEANUP
  zw_write_status done 100 '安装完成' "${ver%%-*}"
  pkill -f "$ZWEC_PROC" 2>/dev/null || true
  printf '%s' "$ver"
}

# —— 通用 deb 安装辅助（wechat-ops / app-ops 共用，消除逐字重复的下载/预检/进度样板）——
# HEAD 取包体大小；必须带超时，否则 CDN 不可达时每个地址能挂好几分钟（issue #142）。
zw_content_length() {
  local url="$1" ua="$2" total
  total="$(curl -fsSLI --connect-timeout 10 --max-time 20 -A "$ua" "$url" 2>/dev/null | tr -d '\r' |
    awk 'BEGIN{IGNORECASE=1} /^content-length/{v=$2} END{print v}')"
  printf '%s' "${total:-0}"
}

# 磁盘预检：需求 ≈ 包体 4 倍（zw_required_kb），并设不低于 900MB 的兜底；不足写 error 返回 1。
zw_ensure_space() {
  local total="$1" work="$2" need avail
  need="$(zw_required_kb "$total")"
  avail="$(zw_disk_available_kb "$work")"
  if [ -n "$avail" ] && [ "$avail" -lt "$need" ] 2>/dev/null; then
    zw_write_status error 0 "磁盘空间不足：约需 $((need/1024))MB 空闲，当前仅 $((avail/1024))MB。请在宿主清理磁盘/旧镜像（docker image prune）后重试"
    return 1
  fi
  return 0
}

# 单次断点续传下载 + 每秒刷新进度；curl 退出码经 ZW_DL_RC 传出。label 为进度文案（含版本/产品名由调用方给定）。
zw_resume_download() {
  local url="$1" tmp="$2" total="$3" ua="$4" label="$5" errfile="$6" pid cur
  ZW_DL_RC=1
  curl -fSL -C - --speed-limit 1024 --speed-time 60 --connect-timeout 20 \
    -A "$ua" -o "$tmp" "$url" 2>>"$errfile" & pid=$!
  while kill -0 "$pid" 2>/dev/null; do
    if [ "$total" -gt 0 ] 2>/dev/null; then
      cur="$(zw_file_size "$tmp")"
      zw_write_status downloading "$(zw_progress_pct "$cur" "$total")" "$label"
    else
      zw_write_status downloading -1 "$label"
    fi
    sleep 1
  done
  wait "$pid"
  ZW_DL_RC=$?
}

# 安装前磁盘预检：NAS 小盘写满是「卡进度/没进度」的头号原因。需求按包体 4 倍
# （本体 + 解压 3 倍 + 新旧并存余量），并设置不低于 900MB 的兜底。
# 用法：zw_check_disk <目录> <预期字节数> → 0 空间足够 / 1 不足（不足时输出到 stderr 的 KB 数由调用方组织文案）
zw_disk_available_kb() { df -Pk "$1" 2>/dev/null | awk 'NR==2{print $4}'; }
zw_required_kb() {
  local bytes="$1" kb need
  kb=$(( ( bytes > 0 ? bytes : 200000000 ) / 1024 ))
  need=$((kb * 4))
  [ "$need" -lt 921600 ] && need=921600
  printf '%s' "$need"
}

# 安装锁：mkdir 原子抢锁；已有活着的安装直接让行，容器重启遗留的死 pid 锁则接管。
# 调用方需提供锁目录，并在抢到锁后设置 EXIT trap 清理。
zw_acquire_lock() {
  local lock="$1" pid
  mkdir -p "$(dirname "$lock")" 2>/dev/null || true
  if ! mkdir "$lock" 2>/dev/null; then
    pid="$(cat "$lock/pid" 2>/dev/null || echo)"
    # 对方刚 mkdir 还没写 pid 的瞬间：稍等再读，别把正在起步的安装当残留锁清掉。
    [ -z "$pid" ] && { sleep 1; pid="$(cat "$lock/pid" 2>/dev/null || echo)"; }
    if zw_is_installer_pid "$pid"; then
      printf '%s' "$pid"
      return 1
    fi
    rm -rf "$lock"
    mkdir "$lock" 2>/dev/null || return 1
  fi
  printf '%s' "$$" > "$lock/pid"
  printf '%s' "$$"
  return 0
}
