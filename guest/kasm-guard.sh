#!/bin/sh
# KasmVNC 健康看护（s6 longrun）：把"卡死要人工发现"变成"30 秒内自动恢复"。
#
# 背景：KasmVNC 1.5.2 有已知缺陷 kasmtech/KasmVNC#371——多 ws 连接并存时编码缓存
# 泄漏/死锁，Xvnc 半死（进程在、6901 能 accept 但会话秒断、6900 web 层不回包）。
# 面板侧的 remote_heal 只能靠隧道失败计数，对"干净建立又干净断开"的形态是盲区；
# 本看护在 guest 内部直接探测 Xvnc 自己的 web 端口，故障早于用户感知即恢复。
#
# 策略（全部保守，宁迟勿误杀）：
#   - 启动静默期 KASM_GUARD_GRACE 秒（默认 180）：Xvnc 冷启动 6900 绑定晚（实测 >40s），
#     静默期内只采样不判定。
#   - 探测 127.0.0.1:6900/vnc/index.html（Xvnc 带 -disableBasicAuth，本机免鉴权）；
#     连续 KASM_GUARD_FAILS 次（默认 2）非 200 且 Xvnc 进程在 → s6 重启 svc-kasmvnc。
#     Xvnc 不在（仍在启动/正在重启）不计失败。
#   - 恢复语义（2026-12-10 实测定型）：TERM/重启 Xvnc 会让本容器干净退出（exit 0），
#     而 guest 内仅重启 Xvnc（-k 强杀）会因半就绪状态复发卡死——故依赖"容器干净退出 +
#     docker restart: unless-stopped 自动拉起"完成完全干净启动（实测 10s 内 6900 即 200）。
#     面板 run_instance 创建的容器本就带 unless-stopped；旧容器由 docker update 补齐。
#   - 重启后回到静默期，杜绝重启循环。
#   - KASM_GUARD_DRYRUN=1 只记录不执行（验证期用）。
#
# 采样写入 /config/logs/kasm-guard.log（数据卷持久）：卡死复现时有完整的 RSS 增长曲线，
# 可据此向上游 #371 提交确凿证据。

INTERVAL=30
GRACE=${KASM_GUARD_GRACE:-180}
FAILS_LIMIT=${KASM_GUARD_FAILS:-2}
RSS_LIMIT=${KASM_GUARD_RSS_MB:-1500}
DRYRUN=${KASM_GUARD_DRYRUN:-0}
LOG=/config/logs/kasm-guard.log

log() {
  # 简单轮转：>2MB 截留尾部 256KB，防止长期增长
  if [ -f "$LOG" ] && [ "$(wc -c < "$LOG")" -gt 2097152 ]; then
    tail -c 262144 "$LOG" > "$LOG.tmp" 2>/dev/null && mv -f "$LOG.tmp" "$LOG"
  fi
  echo "[$(date '+%Y-%m-%d %T')] $*" >> "$LOG"
}

xvnc_pid() {
  # 取主 Xvnc 进程 PID；不在返回空
  pidof Xvnc 2>/dev/null | awk '{print $1}'
}

xvnc_rss_kb() {
  p="$(xvnc_pid)"
  [ -n "$p" ] && awk '/^VmRSS:/{print $2}' "/proc/$p/status" 2>/dev/null
}

probe_web() {
  # 6900 是 Xvnc 自己的 http 端口（nginx 3000 只是反代）：探测它 = 探测 Xvnc 真身
  curl -s -o /dev/null -w '%{http_code}' --max-time 5 "http://127.0.0.1:6900/vnc/index.html" 2>/dev/null
}

restart_stack() {
  if [ "$DRYRUN" = "1" ]; then
    log "DRYRUN 本应重启 svc-kasmvnc（$1）"
  else
    log "重启桌面栈：$1 → s6-svc -r svc-kasmvnc"
    s6-svc -r /run/service/svc-kasmvnc 2>/dev/null \
      || s6-svc -r /run/s6/service/svc-kasmvnc 2>/dev/null \
      || { pkill -TERM -x Xvnc 2>/dev/null; log "s6-svc 不可用，已对 Xvnc 发 TERM（s6 supervise 会拉起新实例）"; }
  fi
  # 重启后回静默期，等桌面栈完全起来再恢复判定
  grace_until=$(( $(date +%s) + GRACE ))
  fails=0
  rss_fails=0
}

# 卡死取证：首次探测失败时调用，为根因分析留证据（写阻塞/死锁的实锤）。
# - 6901/6900 各连接的 Send-Q/Recv-Q：某条连接 Send-Q 堆满 = KasmVNC 被半死客户端的
#   零窗口写阻塞（手机锁屏/断网半开连接），即服务循环冻结的直接原因。
# - Xvnc 各线程内核等待态分布：futex/epoll/poll 停留定位卡住的线程。
forensics() {
  log "---- 取证开始 ----"
  ss -tn state established 2>/dev/null | grep -E ':690[01]' >> "$LOG" || log "（无 6900/6901 established 连接）"
  p="$(xvnc_pid)"
  if [ -n "$p" ]; then
    log "Xvnc pid=$p threads=$(ls /proc/$p/task 2>/dev/null | wc -l)"
    for t in /proc/$p/task/*/; do
      tid=${t%/}
      tid=${tid##*/}
      w=$(cat "$t/wchan" 2>/dev/null)
      s=$(awk '/^State:/{print $2}' "$t/status" 2>/dev/null)
      log "  tid=$tid state=$s wchan=${w:-?}"
    done
  fi
  log "---- 取证结束 ----"
}

mkdir -p /config/logs
log "kasm-guard 启动 interval=${INTERVAL}s grace=${GRACE}s fails=${FAILS_LIMIT} rss=${RSS_LIMIT}MB dryrun=${DRYRUN}"

nginx_fixed=0
fix_nginx_auth() {
  # 关闭 guest nginx 的 auth_basic（面板已不发送认证头，认证收敛到面板会话层）。
  # 该配置在容器启动时由基底生成，且生成可能晚于本看护启动（s6 并行）——故放进主循环
  # 持续检测，生成后即修复（幂等）；user_file 行注释掉（nginx 禁止同上下文重复指令）。
  if [ "$nginx_fixed" = "0" ] && grep -q 'auth_basic' /etc/nginx/sites-available/default 2>/dev/null; then
    if grep -q '"Login"' /etc/nginx/sites-available/default; then
      sed -i 's/^\(  \)auth_basic_user_file.*/\1#auth_basic_user_file/' /etc/nginx/sites-available/default
      sed -i 's/^\(  \)auth_basic.*/\1auth_basic               off;/' /etc/nginx/sites-available/default
      if nginx -t >/dev/null 2>&1; then
        nginx -s reload 2>/dev/null || s6-svc -r /run/service/svc-nginx 2>/dev/null || true
        log "已关闭 guest nginx auth_basic（面板无认证头链路）"
        nginx_fixed=1
      else
        log "nginx -t 校验失败，跳过本轮 auth 修复（下轮重试）"
      fi
    fi
  fi
}

fails=0
rss_fails=0
grace_until=$(( $(date +%s) + GRACE ))

while :; do
  sleep "$INTERVAL"
  now=$(date +%s)
  rss=$(xvnc_rss_kb)
  code=$(probe_web)

  # nginx auth 修复（幂等，处理启动竞态）
  fix_nginx_auth

  if [ "$now" -lt "$grace_until" ]; then
    log "静默期 probe=${code:-000} rss=${rss:-?}kB"
    continue
  fi

  # Xvnc 进程不在：正在启动/正在被 s6 拉起，不计失败
  if [ -z "$(xvnc_pid)" ]; then
    log "Xvnc 进程不存在（启动/重启中），probe=${code:-000}"
    continue
  fi

  # web 层健康判定
  if [ "${code:-000}" = "200" ]; then
    fails=0
  else
    fails=$(( fails + 1 ))
    [ "$fails" -eq 1 ] && forensics
  fi

  # 泄漏护栏判定
  if [ -n "$rss" ] && [ "$rss" -gt $(( RSS_LIMIT * 1024 )) ]; then
    rss_fails=$(( rss_fails + 1 ))
  else
    rss_fails=0
  fi

  log "probe=${code:-000} rss=${rss:-?}kB fails=$fails rss_fails=$rss_fails"

  if [ "$fails" -ge "$FAILS_LIMIT" ]; then
    restart_stack "web 层连续 $FAILS_LIMIT 次探测失败（卡死形态）"
    continue
  fi
  if [ "$rss_fails" -ge 2 ]; then
    restart_stack "Xvnc RSS 连续 2 次超 ${RSS_LIMIT}MB（#371 泄漏护栏）"
    continue
  fi
done
