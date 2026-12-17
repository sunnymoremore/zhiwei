# 知微自己的启动钩子与桌面规则探针。
probe_zw_hooks() {
  probe_check "X 显示锁清理钩子" probe_in_ctr "$CTR_CHROMIUM" test -x /custom-cont-init.d/03-screen-guard
  probe_check "小程序窗口不强制最大化" probe_in_ctr "$CTR_CHROMIUM" grep -q 'application class="" type="normal"' /etc/xdg/openbox/rc.xml
  probe_check "Chromium 状态：已就绪" sh -c "docker exec '$CTR_CHROMIUM' /zw/app-ops.sh chromium status | grep -q '\"installed\":true'"
}
