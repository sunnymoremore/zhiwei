#!/bin/sh
# 部署前端口体检：探测 ZW_PORT（默认 28888）是否被占，冲突则 +1 顺延（至多 +20），
# 把结果写回 .env 并打印实际使用端口。用法：sh kit/port-check.sh [/path/to/.env]
ENV="${1:-.env}"
MAX_PLUS=20
LINE="ZW_PORT"
cur=$(grep -E "^${LINE}=" "$ENV" 2>/dev/null | tail -1 | cut -d= -f2)
port=${cur:-28888}
in_use() {
  if command -v lsof >/dev/null 2>&1; then lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1
  elif command -v ss >/dev/null 2>&1; then ss -ltn 2>/dev/null | grep -qE "[:.]${port}\b"
  elif command -v netstat >/dev/null 2>&1 && netstat -an 2>/dev/null | grep -qi LISTEN; then netstat -an 2>/dev/null | grep -qiE "[:.]${port}\b.*LISTEN"
  else (exec 3<>/dev/tcp/127.0.0.1/"$port") 2>/dev/null && { exec 3>&- ; return 0; } || return 1
  fi
}
start=$port; tries=0
while in_use; do
  tries=$((tries+1)); [ "$tries" -gt "$MAX_PLUS" ] && { echo "错误：$start 起连续 $((MAX_PLUS+1)) 个端口都被占用，请手动设 $LINE" >&2; exit 1; }
  port=$((port+1))
done
if [ "$port" != "$start" ]; then echo "提示：端口 $start 被占用，已顺延到 $port"; fi
if [ -f "$ENV" ] && grep -qE "^${LINE}=" "$ENV"; then
  sed -e "s/^${LINE}=.*/${LINE}=${port}/" "$ENV" > "$ENV.tmp" && mv "$ENV.tmp" "$ENV"
elif [ -f "$ENV" ]; then
  printf '%s=%s\n' "$LINE" "$port" >> "$ENV"
else
  printf '%s=%s\n' "$LINE" "$port" > "$ENV"
fi
echo "实际使用端口 $port（已写入 $ENV 的 $LINE）"
