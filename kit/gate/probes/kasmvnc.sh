# KasmVNC 探针：官方包、单连接、不取 PNG 剪贴板、前端补丁。
probe_kasmvnc() {
  KV=$(probe_in_ctr "$CTR_CHROMIUM" sh -c 'dpkg-query -W -f "\${Version}" kasmvncserver 2>/dev/null')
  if [ -n "$KV" ]; then probe_pass "KasmVNC $KV"; else probe_fail "没装官方 kasmvncserver 包"; fi
  ARGV=$(probe_in_ctr "$CTR_CHROMIUM" sh -c 'tr "\0" " " < /proc/$(pgrep -x Xvnc | head -1)/cmdline' 2>/dev/null)
  probe_expect_case "Xvnc -NeverShared" "-NeverShared" "$ARGV"
  probe_expect_case "Xvnc -DLP_ClipTypes text/html" "-DLP_ClipTypes text/html" "$ARGV"
  probe_check "web 客户端补丁" probe_in_ctr "$CTR_CHROMIUM" sh -c 'grep -q "ZW-IME" /usr/share/kasmvnc/www/assets/ui-*.js'
}
