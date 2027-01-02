# 聊天备份恢复阶段（1.4.0 修复回归）：
#   修复点：恢复从「整读进内存 + 解到容器根」改为「流式 tar -xzf - -C /config」，
#   并在恢复前自动打一条 guard 保护备份、恢复后删除备份点之后新增的文件。
# 覆盖：
#   1) 全量备份（链上 1 条 full）
#   2) 改动/新增/删除文件后恢复到该 full：内容回到备份点、新增文件被清掉、应用重新运行
#   3) 链上新增 guard 条目且原 full 未被保留策略清掉（KEEP=0 也不清）
#   4) 应用处于停止态时恢复：数据恢复成功且恢复后仍保持停止
# 依赖 e2e-lib.sh 与 constraints.sh 的 open_workspace。kind=chromium 应用走默认（非 qq）备份目标集。

cb_exec() { docker exec -u root "$CB_C" "$@"; }

cb_poll_job() { # cb_poll_job <appId> <jobId> [tries] -> prints job json; rc 0 done / 1 error / 2 timeout
  local id="$1" job="$2" tries="${3:-240}" n=0 out
  while [ "$n" -lt "$tries" ]; do
    out=$(e2e_json "$(e2e_url "/api/admin/apps/$id/chat-backup/jobs/$job")")
    case "$out" in
      *'"state":"done"'*) printf '%s' "$out"; return 0 ;;
      *'"state":"error"'*) printf '%s' "$out"; return 1 ;;
    esac
    n=$((n + 1)); sleep 1
  done
  printf '{"state":"timeout"}'
  return 2
}

cb_job_id() { sed -n 's/.*"job":"\([^"]*\)".*/\1/p'; }

cb_chain() { # prints one line per entry: kind<TAB>id
  e2e_json "$(e2e_url "/api/admin/apps/$1/chat-backup")" |
    python3 -c 'import json,sys; d=json.load(sys.stdin); print("\n".join(e["kind"]+"\t"+e["id"] for e in d.get("entries",[])))'
}

stage_chatbackup() {
  echo "== 聊天备份与恢复 =="
  CB_ID=$(open_workspace e2e-chatbk)
  [ -n "$CB_ID" ] && TRACKED_IDS+=("$CB_ID")
  if [ -z "$CB_ID" ] || ! e2e_ws_up "$CB_ID" 120; then
    e2e_fail "聊天备份测试工作区创建失败"
    return 1
  fi
  CB_C="$(e2e_ws_container "$CB_ID")"
  e2e_pass "已创建聊天备份测试工作区 $CB_ID"

  # —— 种子文件（备份目标集：xwechat_files / .xwechat / .zw-machine-id / Desktop）——
  cb_exec mkdir -p /config/xwechat_files/sub /config/.xwechat /config/Desktop
  cb_exec sh -c 'printf A1 > /config/xwechat_files/a.txt; printf B1 > /config/xwechat_files/sub/b.txt; printf C1 > /config/.xwechat/c.txt; printf D1 > /config/Desktop/d-chatbk.txt'

  # —— 1) 全量备份 ——
  out=$(e2e_json -d '{"mode":"full"}' "$(e2e_url "/api/admin/apps/$CB_ID/chat-backup")")
  job=$(printf '%s' "$out" | cb_job_id)
  if [ -n "$job" ] && cb_poll_job "$CB_ID" "$job" >/dev/null; then e2e_pass "全量聊天备份完成（job=$job）"
  else e2e_fail "全量聊天备份失败：$out"; return 1; fi

  chain=$(cb_chain "$CB_ID")
  full_id=$(printf '%s\n' "$chain" | awk -F'\t' '$1=="full"{print $2}' | head -1)
  if [ -n "$full_id" ] && [ "$(printf '%s\n' "$chain" | grep -c .)" = 1 ]; then e2e_pass "备份链出现全量基线 $full_id"
  else e2e_fail "备份链异常：$chain"; return 1; fi

  # —— 2) 改动数据：改内容 / 删文件 / 新增文件 ——
  cb_exec sh -c 'printf A2 > /config/xwechat_files/a.txt; rm -f /config/xwechat_files/sub/b.txt; printf NEW > /config/xwechat_files/new-after-backup.txt'

  out=$(e2e_json -X POST "$(e2e_url "/api/admin/apps/$CB_ID/chat-backup/$full_id/restore")")
  job=$(printf '%s' "$out" | cb_job_id)
  restore_ok=0
  if [ -n "$job" ]; then cb_poll_job "$CB_ID" "$job" 300 >/dev/null && restore_ok=1; fi
  [ "$restore_ok" = 1 ] && e2e_pass "恢复到 $full_id 成功" || { e2e_fail "恢复失败：$(cb_poll_job "$CB_ID" "${job:-none}" 1 2>/dev/null)"; return 1; }

  e2e_expect_eq "$(cb_exec cat /config/xwechat_files/a.txt 2>/dev/null)" "A1" "恢复后 a.txt 回到备份内容（A1）"
  cb_exec test -f /config/xwechat_files/sub/b.txt && e2e_pass "恢复后已删文件 sub/b.txt 回来了" || e2e_fail "恢复后 sub/b.txt 缺失"
  cb_exec test ! -e /config/xwechat_files/new-after-backup.txt && e2e_pass "恢复后备份点之后新增的文件被清掉" || e2e_fail "备份点之后新增的文件仍残留"
  e2e_expect_eq "$(cb_exec cat /config/.xwechat/c.txt 2>/dev/null)" "C1" "恢复后 .xwechat/c.txt 内容正确"
  e2e_expect_eq "$(cb_exec cat /config/Desktop/d-chatbk.txt 2>/dev/null)" "D1" "恢复后 Desktop/d-chatbk.txt 内容正确"

  # —— 3) 恢复前自动保护备份（guard）入链，且原 full 未被清 ——
  chain=$(cb_chain "$CB_ID")
  printf '%s\n' "$chain" | grep -q "^guard	" && e2e_pass "恢复前自动保护备份（guard）已入链" || e2e_fail "链上没有 guard 保护备份：$chain"
  printf '%s\n' "$chain" | grep -q "^full	$full_id$" && e2e_pass "原全量基线未被保留策略删除（guard 不触发清理）" || e2e_fail "原全量基线被清掉了：$chain"

  # 应用已重新运行
  e2e_wait_until 30 sh -c "[ \"$(e2e_is_running "$CB_ID")\" = true ]" && e2e_pass "恢复后应用重新运行" || e2e_fail "恢复后应用未运行"

  # —— 4) 停止态恢复：数据恢复且恢复后仍保持停止 ——
  cb_exec sh -c 'printf A3 > /config/xwechat_files/a.txt'
  code=$(e2e_status -X POST "$(e2e_url "/api/admin/apps/$CB_ID/stop")")
  e2e_expect_eq "$code" 200 "停止应用指令被接受（$code）"
  if e2e_wait_until 60 sh -c "[ \"$(e2e_is_running "$CB_ID")\" != true ]"; then e2e_pass "应用已停止"; else e2e_fail "应用未停止"; fi

  out=$(e2e_json -X POST "$(e2e_url "/api/admin/apps/$CB_ID/chat-backup/$full_id/restore")")
  job=$(printf '%s' "$out" | cb_job_id)
  restore_ok=0
  if [ -n "$job" ]; then cb_poll_job "$CB_ID" "$job" 300 >/dev/null && restore_ok=1; fi
  [ "$restore_ok" = 1 ] && e2e_pass "停止态恢复到 $full_id 成功" || e2e_fail "停止态恢复失败：$out"

  # 停止态下无法 docker exec 读文件：临时启容器验证？不破坏「保持停止」断言——
  # 先把运行态断言做完，再启容器读内容。
  e2e_expect_eq "$(e2e_is_running "$CB_ID")" "false" "停止态恢复后应用仍保持停止"
  docker start "$CB_C" >/dev/null 2>&1 || true
  e2e_wait_until 30 sh -c "[ \"$(e2e_is_running "$CB_ID")\" = true ]"
  e2e_expect_eq "$(cb_exec cat /config/xwechat_files/a.txt 2>/dev/null)" "A1" "停止态恢复后 a.txt 内容为备份点（A1）"
}
