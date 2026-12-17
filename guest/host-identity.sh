#!/usr/bin/with-contenv bash
# s6 启动钩子（root，各服务启动前执行）。给每个应用一个稳定且独立的设备身份：
# 基础镜像若把 machine-id 烤死在镜像层，所有实例的 /etc/machine-id 都会相同，
# 而微信会读它做风控，成千上万个账号共用同一指纹 = 典型「设备农场」特征，
# 会被批量判风险、登录即强制退出。
# 解法：在数据卷（/config）里存本实例专属随机 id，每次启动回写
# /etc/machine-id 与 /var/lib/dbus/machine-id。实例互不相同，重启/升级/重建不变；
# 仅当卷里缺失或损坏时才重新生成。
set -e

state_file=/config/.zw-machine-id
applied_file=/config/.zw-machine-id-applied

# 32 位小写十六进制：两个独立随机源各采一次，取较长者，避免单一源退化。
# 主源 /dev/urandom 原始字节；兜底内核 uuid（去连字符、转小写）。
sample_hex() {
  case "$1" in
    urandom) od -An -tx1 -N16 /dev/urandom | tr -d ' \n' ;;
    kernel) tr -d '-' < /proc/sys/kernel/random/uuid | tr 'A-F' 'a-f' | head -c 32 ;;
  esac
}

fresh_id() {
  local a b
  a=$(sample_hex urandom)
  b=$(sample_hex kernel)
  if [ "${#a}" -ge "${#b}" ]; then printf '%s' "$a"; else printf '%s' "$b"; fi
}

# 从卷里读出可用的 32 位十六进制（清洗非法字符后取前 32）。
read_stored() { tr -dc 'a-f0-9' < "$state_file" | head -c 32; }

resolve_identity() {
  local id
  if [ -s "$state_file" ]; then
    id=$(read_stored)
    if [ "${#id}" -ne 32 ]; then id=$(fresh_id); printf '%s\n' "$id" > "$state_file"; fi
  else
    id=$(fresh_id)
    printf '%s\n' "$id" > "$state_file"
  fi
  printf '%s' "$id"
}

machine_id=$(resolve_identity)

# 诊断：上一次我们写入 /etc/machine-id 的期望值。开机若见 /etc/machine-id 与之不一致，
# 说明基础镜像重烤 / 卷被迁移 / 有别的进程改回硬编码——都值得关注（微信风控对
# machine-id 复用敏感）。仅告警不改行为；canonical id 仍以 $state_file 为准。
detect_external_override() {
  [ -f "$applied_file" ] || return 0
  local prev cur
  prev=$(tr -dc 'a-f0-9' < "$applied_file" | head -c 32)
  cur=$(head -c 64 /etc/machine-id 2>/dev/null | tr -dc 'a-f0-9')
  [ -z "$prev" ] && return 0
  if [ "$cur" != "$prev" ]; then
    printf '[host-identity] WARN /etc/machine-id=%s 与上次应用值 %s 不一致（可能被外部覆盖/迁移）\n' "${cur:0:32}" "$prev" >&2
  fi
}
detect_external_override

apply_machine_id() {
  printf '%s\n' "$machine_id" > /etc/machine-id 2>/dev/null || true
  mkdir -p /var/lib/dbus
  printf '%s\n' "$machine_id" > /var/lib/dbus/machine-id 2>/dev/null || true
  # 记录本次应用值供下次启动自检。
  printf '%s\n' "$machine_id" > "$applied_file" 2>/dev/null || true
}
apply_machine_id

# 抹掉最明显的容器标记；/.dockerenv 由 docker 注入，删掉无副作用。
rm -f /.dockerenv 2>/dev/null || true

# 设备伪装：以 deepin 呈现（微信官方支持的发行版，本就 Debian 系，用户态自洽）。
# ZW_SPOOF_OS 控制（默认开，=0 关）。
spoof_release() {
  [ "${ZW_SPOOF_OS:-1}" = "1" ] || return 0
  local -a lines=(
    'PRETTY_NAME="deepin 23"'
    'NAME="deepin"'
    'VERSION_ID="23"'
    'VERSION="23"'
    'VERSION_CODENAME=beige'
    'ID=deepin'
    'ID_LIKE=debian'
    'HOME_URL="https://www.deepin.org/"'
    'BUG_REPORT_URL="https://bbs.deepin.org/"'
  )
  # 同时写 /etc 与 /usr/lib 两处 os-release：/etc 那个在多数镜像里是指向 /usr/lib 的软链，
  # 但若某镜像里它是真实文件，只写 /etc 会让读 /usr/lib（lsb_release、部分库）仍见 Debian → 自相矛盾。
  printf '%s\n' "${lines[@]}" > /etc/os-release
  printf '%s\n' "${lines[@]}" > /usr/lib/os-release 2>/dev/null || true
  # /etc/debian_version 是"其实还是 Debian"的强特征，与假 deepin 直接冲突；伪装时一并抹掉。
  rm -f /etc/debian_version 2>/dev/null || true
}
spoof_release

printf '[host-identity] per-app machine-id ready (persisted in volume); os spoof=%s\n' "${ZW_SPOOF_OS:-1}"
