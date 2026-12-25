# 知微自己的启动钩子与桌面规则探针。
probe_zw_hooks() {
  probe_check "X 显示锁清理钩子" probe_in_ctr "$CTR_CHROMIUM" test -x /custom-cont-init.d/03-screen-guard
  probe_check "小程序窗口不强制最大化" probe_in_ctr "$CTR_CHROMIUM" grep -q 'application class="" type="normal"' /etc/xdg/openbox/rc.xml
  probe_check "Chromium 状态：已就绪" sh -c "docker exec '$CTR_CHROMIUM' /zw/app-ops.sh chromium status | grep -q '\"installed\":true'"
  # QQ 安装入口 set -u 冒烟：1.0.0 曾因 local work=... tmp="$work/qq.deb" 同行展开顺序
  # 在 set -u 下触发 work: unbound variable，点击下载进度闪一下就退回「待安装」。
  probe_check "QQ 安装入口无未绑定变量" probe_in_ctr "$CTR_CHROMIUM" bash -c '
    set -u
    APP=qq ACTION=status; . /zw/app-ops.sh
    zw_acquire_lock() { printf 1; return 1; }
    install_qq
  '
}
