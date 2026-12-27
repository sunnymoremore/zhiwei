#!/bin/bash
# zw-github-proxy-gen.sh —— 知微 github 应用 per-instance 出口配置生成器（设计文档附录 A）。
# 由 guest autostart 在 github 应用且 ZW_PROXY_ENABLED=1 时调用；env 驱动，生成 sing-box 1.14 配置。
# 安全红线：只绑容器回环（127.0.0.1）、final=direct、私网直连、仅域名清单走上游出口。
# PoC：sing-box 1.14.11 `sing-box check` 已通过（见 ghforward 设计文档 §10）。
set -eu

: "${ZW_PROXY_UPSTREAM:=192.168.31.150:7893}"      # 上游 "host:port"（socks5/mixed）
: "${ZW_PROXY_PORT:=7890}"                          # 容器内 mixed 入口端口
: "${ZW_PROXY_BIND:=127.0.0.1}"                     # 严禁监听 0.0.0.0，避免局域网复用
: "${ZW_PROXY_OUT:=/config/.zw-github-proxy.json}"
: "${ZW_PROXY_DOMAINS:=github.com githubusercontent.com githubassets.com githubusercontent.net ghcr.io gist.github.com codeload.github.com objects.githubusercontent.com raw.githubusercontent.com api.github.com cap.github.com npm.pkg.github.com desktop.githubusercontent.com copilot-proxy.githubusercontent.com alive.github.com}"

# 只绑容器回环：任何异常/非法值一律收敛到 127.0.0.1。
case "$ZW_PROXY_BIND" in
  127.0.0.1 | ::1) ;;
  *) ZW_PROXY_BIND=127.0.0.1 ;;
esac

# 上游必须是 host:port 且端口合法；host 只允许域名/IP 字符，防 JSON 注入。
case "$ZW_PROXY_UPSTREAM" in
  *:*) ;;
  *) echo "[zw-github-proxy] 非法上游地址（需 host:port）" >&2; exit 1 ;;
esac
up_host="${ZW_PROXY_UPSTREAM%%:*}"
up_port="${ZW_PROXY_UPSTREAM##*:}"
case "$up_host" in
  '' | *[!a-zA-Z0-9._-]*) echo "[zw-github-proxy] 非法上游主机" >&2; exit 1 ;;
esac
case "$up_port" in
  '' | *[!0-9]*) echo "[zw-github-proxy] 非法上游端口" >&2; exit 1 ;;
esac
if [ "$up_port" -lt 1 ] || [ "$up_port" -gt 65535 ]; then
  echo "[zw-github-proxy] 上游端口越界" >&2; exit 1
fi
case "$ZW_PROXY_PORT" in
  '' | *[!0-9]*) echo "[zw-github-proxy] 非法监听端口" >&2; exit 1 ;;
esac
if [ "$ZW_PROXY_PORT" -lt 1 ] || [ "$ZW_PROXY_PORT" -gt 65535 ]; then
  echo "[zw-github-proxy] 监听端口越界" >&2; exit 1
fi

# 域名清单只允许合法域名字母/数字/点/连字符，过滤后至少留一个。
dom_json=""
dom_count=0
for d in $ZW_PROXY_DOMAINS; do
  case "$d" in
    '' | *[!a-z0-9.-]*) continue ;;
  esac
  dom_json="$dom_json,\"$d\""
  dom_count=$((dom_count + 1))
done
if [ "$dom_count" -eq 0 ]; then
  echo "[zw-github-proxy] 域名清单为空，放弃生成出口配置" >&2; exit 1
fi
dom_json="${dom_json:1}"

mkdir -p "$(dirname "$ZW_PROXY_OUT")"
cat > "$ZW_PROXY_OUT" <<JSON
{
  "log": {"level":"info","timestamp":true},
  "dns": {
    "servers":[
      {"tag":"local","type":"udp","server":"223.5.5.5"},
      {"tag":"remote","type":"https","server":"dns.google","detour":"proxy"}
    ],
    "rules":[{"action":"route","domain_suffix":[$dom_json],"server":"remote"}],
    "final":"local","strategy":"prefer_ipv4"
  },
  "inbounds":[
    {"type":"mixed","tag":"mixed-in","listen":"$ZW_PROXY_BIND","listen_port":$ZW_PROXY_PORT}
  ],
  "outbounds":[
    {"type":"socks","tag":"proxy","server":"$up_host","server_port":$up_port,"version":"5","domain_resolver":"local"},
    {"type":"direct","tag":"direct"}
  ],
  "route":{
    "rules":[
      {"action":"sniff"},
      {"action":"route","ip_is_private":true,"outbound":"direct"},
      {"action":"route","domain_suffix":[$dom_json],"outbound":"proxy"}
    ],
    "final":"direct",
    "default_domain_resolver":"local"
  },
  "experimental":{"cache_file":{"enabled":true,"path":"/config/.zw-github-proxy.db"}}
}
JSON
echo "[zw-github-proxy] wrote $ZW_PROXY_OUT (bind=$ZW_PROXY_BIND:$ZW_PROXY_PORT upstream=$up_host:$up_port domains=$dom_count)"
