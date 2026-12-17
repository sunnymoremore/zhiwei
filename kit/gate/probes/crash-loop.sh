# 崩溃循环探针：干净的 30 秒窗口内应用退出次数为 0。
probe_crash_loop() {
  sleep 30
  XCOUNT=$(docker logs --since 30s "$CTR_CHROMIUM" 2>&1 | grep -c '已退出' || true)
  if [ "$XCOUNT" -eq 0 ]; then probe_pass "30 秒内应用退出 0 次"; else probe_fail "30 秒内应用退出 $XCOUNT 次（崩溃循环）"; fi
}
