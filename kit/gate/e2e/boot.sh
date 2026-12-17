# 控制面启动阶段：起临时面板容器并完成登录自检。
# 依赖 e2e-lib.sh 的 HTTP/重试原语；全局由 panel-e2e.sh 提供。

launch_control_plane() {
  docker container rm -f "$CTL_NAME" >/dev/null 2>&1 || true
  mkdir -p "$SCRATCH/state"
  docker run -d --name "$CTL_NAME" -p "127.0.0.1:$GATE_PORT:8080" \
    -e PORT=8080 -e ZW_WECHAT_IMAGE="$WORKSPACE_IMG" -e ZW_INSTANCE_NETWORK="$WS_NET" \
    -e PANEL_ADMIN_USER="$ADMIN_USER" -e PANEL_ADMIN_PASSWORD="$ADMIN_PASS" \
    -e PANEL_DATA=/data/registry.json \
    "$@" -v "$SCRATCH/state:/data" -v /var/run/docker.sock:/var/run/docker.sock "$PANEL_IMG" >/dev/null
  e2e_wait_until 60 sh -c "[ \"\$(curl -sS -o /dev/null -w '%{http_code}' '$(e2e_url /api/session/whoami)')\" = 401 ]"
  e2e_json -d "{\"username\":\"$ADMIN_USER\",\"password\":\"$ADMIN_PASS\"}" \
    "$(e2e_url /api/session/open)" | grep -q "\"username\":\"$ADMIN_USER\""
}

stage_boot() {
  echo "== 控制面启动 =="
  if launch_control_plane; then e2e_pass "控制面完成自检并可鉴权"; else
    e2e_fail "控制面未就绪或鉴权失败"; docker logs "$CTL_NAME" 2>&1 | tail -30; return 1
  fi
}
