# 微信模式探针：没有用户数据时必须明确停在「等待安装」。
probe_wechat_mode() {
  probe_spin_up "$CTR_WECHAT" wechat
  ok=0
  n=0
  while [ "$n" -lt 30 ]; do
    docker logs "$CTR_WECHAT" 2>&1 | grep -q "尚未安装" && ok=1 && break
    n=$((n + 1)); sleep 2
  done
  if [ "$ok" = 1 ]; then probe_pass "微信模式走到「尚未安装」"; else probe_fail "微信模式没走到「尚未安装」"; fi
}
