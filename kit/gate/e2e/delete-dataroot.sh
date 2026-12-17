# 删除清理 + ZW_DATA_ROOT 误配守卫阶段。
# 依赖 e2e-lib.sh 的 HTTP/容器原语与 ./boot.sh 的 launch_control_plane。

stage_delete() {
  echo "== 删除与数据清理 =="
  code=$(e2e_status -X DELETE "$(e2e_url "/api/admin/apps/$WS_ID?purge=1")")
  e2e_expect_eq "$code" 200 "删除指令被接受（200）"
  sleep 2
  if docker inspect "$WS_C" >/dev/null 2>&1 || docker volume inspect "$(e2e_ws_volume "$WS_ID")" >/dev/null 2>&1; then
    e2e_fail "删除后仍有工作区容器或数据卷残留"
  else e2e_pass "删除后工作区容器与数据卷均已释放"; fi
}

stage_dataroot() {
  echo "== ZW_DATA_ROOT 误配守卫 =="
  launch_control_plane -e ZW_DATA_ROOT=E:/e2e-not-docker-desktop || e2e_fail "带 ZW_DATA_ROOT 的面板没起来"
  WS2=$(open_workspace e2e-dataroot)
  [ -n "$WS2" ] && TRACKED_IDS+=("$WS2")
  prov=""
  n=0
  while [ "$n" -lt 30 ]; do
    prov=$(e2e_json "$(e2e_url /api/apps)" | grep -o '"provision":{[^}]*}' | head -1)
    case "$prov" in *failed*) break ;; esac
    n=$((n + 1)); sleep 1
  done
  case "$prov" in
    *failed*ZW_DATA_ROOT*) e2e_pass "非法 ZW_DATA_ROOT 导致创建被拒且给出原因" ;;
    *) e2e_fail "非法 ZW_DATA_ROOT 未被拦截，实际：${prov:-无 provision 信息}" ;;
  esac
  docker volume inspect "zhiwei-data-$WS2" >/dev/null 2>&1 && e2e_fail "非法 ZW_DATA_ROOT 仍生成了 Docker 卷" \
    || e2e_pass "非法 ZW_DATA_ROOT 未生成 Docker 卷"
}
