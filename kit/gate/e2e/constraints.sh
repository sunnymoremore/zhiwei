# 应用创建与部署约束阶段：新建 Chromium 工作区，验证日志上限 / 网络隔离 / 面板访问被拒。
# 依赖 e2e-lib.sh 的容器原语。

open_workspace() { # prints the new app id
  # 建应用接口契约是嵌套体 {app:{name,kind}}（见 admin-instances.ts 读 req.body.app）；
  # 早先这里发的是扁平 {name,kind}，后端取不到 app → 名称空、kind 缺省成 wechat，
  # 于是建出默认「微信 1」而非 chromium「e2e」，e2e_ws_up 必然超时。
  e2e_json -d "{\"app\":{\"name\":\"$1\",\"kind\":\"chromium\"}}" "$(e2e_url /api/admin/apps)" \
    | sed -n 's/.*"app":{[^}]*"id":"\([0-9a-f]*\)".*/\1/p'
}

stage_constraints() {
  echo "== 应用创建与容器约束 =="
  WS_ID=$(open_workspace e2e)
  [ -n "$WS_ID" ] && TRACKED_IDS+=("$WS_ID")
  if [ -z "$WS_ID" ] || ! e2e_ws_up "$WS_ID" 120; then
    e2e_fail "浏览器工作区创建失败"; e2e_json "$(e2e_url /api/apps)" | head -c 600; echo; return 1
  fi
  e2e_pass "已创建浏览器工作区 $WS_ID 且进入运行态"
  WS_C="$(e2e_ws_container "$WS_ID")"
  E2E_WORKSPACE="$WS_C"
  LC=$(e2e_log_cfg "$WS_ID")
  case "$LC" in *max-size*) e2e_pass "工作区日志轮转上限生效（$LC）" ;; *) e2e_fail "工作区日志未被限容" ;; esac
  e2e_expect_eq "$(e2e_attached_nets "$WS_ID")" "$WS_NET" "工作区仅挂载隔离网段 $WS_NET"
  code=$(e2e_guest_exec curl -sS -o /dev/null -m 5 -w '%{http_code}' "http://$CTL_NAME:8080/" 2>/dev/null)
  e2e_expect_eq "$code" 403 "工作区访问控制面被网关拒绝（403）"
}
