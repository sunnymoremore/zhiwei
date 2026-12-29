#!/bin/bash
# s6 init hook (02): persist the selected app type into the data volume as
# /config/.zw-app so the desktop-session autostart (running as abc) can read
# it. Executed as root before the desktop services start.
# Legacy apps with no ZW_APP_TYPE leave the marker absent and autostart falls
# back to WeChat, preserving full backward compatibility.

ALLOWED_KINDS='wechat chromium qq github thunderbird betterbird workbuddy custom'
marker=/config/.zw-app

# 仅允许已知的简单标识，杜绝写入异常内容；未知或空一律不写。
resolve_kind() {
  local kind="${ZW_APP_TYPE:-}"
  [ -z "$kind" ] && return 0
  case " $ALLOWED_KINDS " in
    *" $kind "*) printf '%s' "$kind" ;;
    *) return 0 ;;
  esac
}

# 自定义应用的启动命令由面板经环境传入（admin 设定）；用单引号包裹，转义内部单引号。
escape_launch() {
  local cmd="${ZW_CUSTOM_LAUNCH:-}"
  [ -z "$cmd" ] && return 0
  printf '%s' "${cmd//\'/\'\\\'\'}"
}

write_marker() {
  local kind="$1" launch="$2" staging="${marker}.staging"
  {
    printf "ZW_APP_TYPE='%s'\n" "$kind"
    if [ -n "$launch" ]; then
      printf "ZW_CUSTOM_LAUNCH='%s'\n" "$launch"
    fi
  } > "$staging"
  mv -f "$staging" "$marker"
  chown abc:abc "$marker" 2>/dev/null || true
}

kind=$(resolve_kind)
[ -z "$kind" ] && exit 0
launch=$(escape_launch)
write_marker "$kind" "$launch"
printf '[boot-apps] app kind recorded: %s\n' "$kind"
