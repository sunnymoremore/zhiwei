# 剪贴板图片取回 + 重启演练阶段：逐字节一致校验与优雅收尾（冻结模拟慢退出）。
# 依赖 e2e-lib.sh 的 HTTP/容器原语。

chromium_exit_type() { # <ws-id> → last exit_type recorded in the guest profile
  docker run --rm --network none -v "$(e2e_ws_volume "$1"):/prof:ro" --entrypoint sh "$WORKSPACE_IMG" -c \
    "grep -o '\"exit_type\":\"[A-Za-z]*\"' /prof/chromium/Default/Preferences 2>/dev/null | head -1 | cut -d'\"' -f4"
}

stage_clipboard() {
  echo "== 剪贴板图片取回 =="
  code=$(e2e_status "$(e2e_url "/api/apps/$WS_ID/share-image")")
  e2e_expect_eq "$code" 422 "空剪贴板取图被拒绝（422）"
  PX='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=='
  printf '%s' "$PX" | base64 -d > "$SCRATCH/ref.png"
  docker cp -q "$SCRATCH/ref.png" "$WS_C:/tmp/e2e.png"
  docker exec -u abc "$WS_C" sh -c 'DISPLAY=:1 xclip -selection clipboard -t image/png -i /tmp/e2e.png >/dev/null 2>&1 &'
  sleep 1
  e2e_json -o "$SCRATCH/back.png" "$(e2e_url "/api/apps/$WS_ID/share-image")"
  if cmp -s "$SCRATCH/ref.png" "$SCRATCH/back.png"; then e2e_pass "取回位图与注入位图逐字节相同"
  else e2e_fail "取回位图与注入位图不一致"; fi
}

stage_restart() {
  echo "== 重启演练（冻结 Chromium 模拟退出慢） =="
  e2e_wait_until 60 e2e_guest_exec test -f /config/chromium/Default/Preferences
  sleep 5
  WS_LOG="$SCRATCH/state/logs/$WS_ID.log"
  snapshots() { grep -c '保留上一容器最后日志' "$WS_LOG" 2>/dev/null || true; }
  before=$(snapshots)
  CPID=$(e2e_guest_exec pgrep -o -x chromium)
  e2e_guest_exec kill -STOP "$CPID"
  e2e_status -X POST "$(e2e_url "/api/admin/apps/$WS_ID/restart")" > "$SCRATCH/restart.code" &
  RSP=$!
  froze=0
  n=0
  while [ "$n" -lt 300 ]; do
    [ "$(snapshots)" != "$before" ] && froze=1 && break
    n=$((n + 1)); sleep 0.1
  done
  sleep 1.5
  e2e_guest_exec kill -CONT "$CPID" 2>/dev/null
  if [ "$froze" = 1 ]; then e2e_pass "收尾阶段浏览器被挂起（模拟慢退出）"
  else e2e_fail "未观察到控制面进入重建，重启结论不可靠"; fi
  kinds=""
  deadline=$(( $(date +%s) + 30 ))
  while [ "$(date +%s)" -lt "$deadline" ]; do
    v=$(chromium_exit_type "$WS_ID")
    case " $kinds " in *" $v "*) ;; *) kinds="$kinds $v" ;; esac
    case "$v" in Normal|SessionEnded) break ;; esac
    kill -0 "$RSP" 2>/dev/null || break
  done
  wait
  restart_code=$(cat "$SCRATCH/restart.code")
  e2e_expect_eq "$restart_code" 200 "重启指令被接受（200）"
  case "$kinds" in *Normal*|*SessionEnded*) e2e_pass "浏览器在重启中正常收尾（$kinds）" ;;
    *) e2e_fail "浏览器未正常收尾（exit_type:$kinds）" ;; esac
  if e2e_ws_up "$WS_ID" 90; then e2e_pass "重启后工作区回到运行态"; else e2e_fail "重启后工作区未恢复"; fi
  e2e_guest_exec test -f /config/Desktop/e2e-up.bin && e2e_pass "重启后数据卷内容保留" || e2e_fail "重启后数据卷内容缺失"
}
