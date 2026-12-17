# 桌面反代与流式上传阶段：VNC 入口韧性（含 9KB 异域 cookie）+ 64MiB 落盘校验。
# 依赖 e2e-lib.sh 的 HTTP 原语。

stage_desktop_proxy() {
  echo "== 桌面反代 =="
  CK=$(awk '$6 ~ /^zhiwei/ {print $6"="$7}' "$E2E_JAR" | head -1)
  # 桌面反代真实前缀是 /remote/:id/（v0.7.4 从 /desktop/ 改名，见 desktopUtils.tsx 与 desktopUrl.test.ts）。
  # 早先这里没跟着改，/desktop/ 落到 SPA 兜底 sendFile(index.html) → 连匿名都返回 200，
  # 于是"已登录可达"和"匿名应被拦"都在测公开前端页而非 VNC 反代，是假通过。
  desk_url="$(e2e_url "/remote/$WS_ID/vnc/index.html")"
  code=000
  n=0
  while [ "$n" -lt 60 ]; do
    code=$(e2e_raw_status -H "Cookie: $CK" "$desk_url")
    [ "$code" = 200 ] && break
    n=$((n + 1)); sleep 2
  done
  e2e_expect_eq "$code" 200 "VNC 入口对已登录会话可达（200）"
  JUNK=$(head -c 6800 /dev/urandom | base64 -w0)
  code=$(e2e_raw_status -H "Cookie: $CK; other_stack_junk=$JUNK" "$desk_url")
  e2e_expect_eq "$code" 200 "塞入 9KB 外来 cookie 后 VNC 入口仍稳定（200）"
  code=$(e2e_raw_status "$desk_url")
  case "$code" in 302|401) e2e_pass "匿名访问 VNC 入口被守卫拦截（$code）" ;; *) e2e_fail "匿名访问 VNC 入口应被拦，实际：$code" ;; esac
}

stage_upload() {
  echo "== 流式上传 =="
  head -c $((64 * 1024 * 1024)) /dev/urandom > "$SCRATCH/up.bin"
  code=$(curl -sS --cookie "$E2E_JAR" -o /dev/null -w '%{http_code}' -H 'content-type: application/octet-stream' \
    --data-binary @"$SCRATCH/up.bin" "$(e2e_url "/api/apps/$WS_ID/import-file?name=e2e-up.bin")")
  src_md5=$(md5sum "$SCRATCH/up.bin" | awk '{print $1}')
  dst_md5=$(e2e_guest_exec sh -c 'md5sum < /config/Desktop/e2e-up.bin' 2>/dev/null | awk '{print $1}')
  if [ "$code" = 200 ] && [ "$src_md5" = "$dst_md5" ]; then e2e_pass "64MiB 流式落盘，两端摘要吻合"
  else e2e_fail "流式上传未通过（HTTP $code）"; fi
  owner=$(e2e_guest_exec stat -c %U /config/Desktop/e2e-up.bin 2>/dev/null)
  e2e_expect_eq "$owner" abc "落盘属主为工作区账号 abc"
}
