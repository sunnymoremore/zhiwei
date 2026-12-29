#!/bin/bash
# 应用启动定义（被 autostart 与 app-ops.sh source）。
#
# 从原先的单一大 case 拆成「二进制 / 启动参数 / 显示名」三个正交查询函数：
# 新增应用只需在三处各加一项，且每项可单独验证；zw_app_def 对外契约保持不变，
# 仍设置 APP_BIN（就绪判定）、APP_LAUNCH（启动命令）、APP_NAME（日志文案）。
#
# 约束：APP_LAUNCH 由 autostart 按 word-split 执行，参数不能含空格。
# 缺省/未知类型一律回退微信，保证老应用零改动。

zw_normalize_app() {
  case "${1:-wechat}" in
    wechat | chromium | qq | github | thunderbird | betterbird | workbuddy | custom) printf '%s' "$1" ;;
    *) printf '%s' wechat ;;
  esac
}

# Thunderbird 二进制路径：Mozilla tar.xz 解出 /config/thunderbird/thunderbird；
# arm64 走 Debian deb 解出 usr/lib/thunderbird/thunderbird，安装时补顶层软链统一到前者。
# 未安装时兜底返回 tar.xz 布局路径（ zw_is_installed 以它判定安装态）。
zw_tb_bin() {
  if [ -x /config/thunderbird/thunderbird ]; then printf '%s' /config/thunderbird/thunderbird;
  elif [ -x /config/thunderbird/usr/lib/thunderbird/thunderbird ]; then printf '%s' /config/thunderbird/usr/lib/thunderbird/thunderbird;
  else printf '%s' /config/thunderbird/thunderbird; fi
}

zw_app_binary() {
  case "$(zw_normalize_app "$1")" in
    chromium | github) printf '%s' /usr/bin/chromium ;;
    qq) printf '%s' /config/qq/opt/QQ/qq ;;
    thunderbird) zw_tb_bin ;;
    betterbird) printf '%s' /config/betterbird/betterbird ;;
    workbuddy) printf '%s' /config/workbuddy/opt/WorkBuddy/workbuddy ;;
    custom) printf '%s' "${ZW_CUSTOM_BIN:-}" ;;
    *) printf '%s' /config/wechat/opt/wechat/wechat ;;
  esac
}

zw_app_display_name() {
  case "$(zw_normalize_app "$1")" in
    chromium) printf '%s' Chromium ;;
    github) printf '%s' GitHub ;;
    qq) printf '%s' QQ ;;
    thunderbird) printf '%s' Thunderbird ;;
    betterbird) printf '%s' Betterbird ;;
    workbuddy) printf '%s' WorkBuddy ;;
    custom) printf '%s' 自定义应用 ;;
    *) printf '%s' 微信 ;;
  esac
}

zw_app_launch_cmd() {
  case "$(zw_normalize_app "$1")" in
    chromium)
      # Chromium 随镜像安装，参数针对极简容器做了长期踩坑收敛：
      #   · --no-sandbox / --disable-gpu：容器内无 user namespace 与 GPU，走软件渲染；
      #   · --password-store=basic：免 keyring 弹窗；
      #   · --disable-background-networking：关掉 GCM/组件更新/变体下载等后台 phone-home，
      #     否则受限网络（NAS / 被墙）下会反复刷 "gcm ConnectionHandler failed net error: -2"；
      #   · --force-device-scale-factor=1（关键，修复升级后黑屏回归）：新版 Chromium（≥149）在
      #     Xvnc 尚无客户端连接时读到退化分辨率/DPI，合成器算出不可逆变换矩阵 → GPU 进程连崩 →
      #     浏览器退出 → autostart 每 2s 拉起 → 死循环黑屏。强制缩放为 1 从根上消除；
      #   · --disable-metrics* / --disable-crash-reporter / --disable-breakpad：避免无头容器把
      #     延迟指标与崩溃缓存长期写进数据卷（曾见 DeferredBrowserMetrics 膨胀到数百 GiB）。
      #   · --test-type：仅抑制容器内必需的 --no-sandbox 顶部警告条（不额外放宽沙箱）；
      printf '%s' '/usr/bin/chromium --no-sandbox --test-type --no-first-run --no-default-browser-check --start-maximized --password-store=basic --disable-gpu --force-device-scale-factor=1 --disable-background-networking --disable-metrics --disable-metrics-reporting --disable-crash-reporter --disable-breakpad --user-data-dir=/config/chromium'
      ;;
    github)
      # GitHub 应用：复用镜像内置的 Chromium，独立 user-data-dir（每实例=每账号隔离），
      # --app 直达 github.com。--proxy-server 由 phase-2 的 per-instance 出口注入（ZW_GITHUB_PROXY 为空则直连）。
      # --test-type 抑制 --no-sandbox 顶部警告；--remote-debugging-port 仅绑容器回环，
      # 供面板「一键填入账号密码 / 一键登录」经 /zw/zw-github-login.py 填登录表单。
      _gh='/usr/bin/chromium --no-sandbox --test-type --no-first-run --no-default-browser-check --start-maximized --password-store=basic --disable-gpu --force-device-scale-factor=1 --disable-background-networking --disable-metrics --disable-metrics-reporting --disable-crash-reporter --disable-breakpad --user-data-dir=/config/github --app=https://github.com --remote-debugging-port=9222 --remote-allow-origins=http://127.0.0.1:9222'
      [ -n "${ZW_GITHUB_PROXY:-}" ] && _gh="${_gh} --proxy-server=${ZW_GITHUB_PROXY}"
      printf '%s' "$_gh"
      ;;
    qq)
      # QQ Linux 官方版（QQNT/Electron）：app-ops.sh 下载 deb 后解压到 /config/qq。
      # --no-sandbox / --disable-gpu 与 Chromium 同理；--test-type 抑制 --no-sandbox 警告；
      # --force-device-scale-factor=1 针对同一 DPI 退化问题（新版 Chromium 内核），缺了它会在无 VNC 客户端时黑屏。
      printf '%s' '/config/qq/opt/QQ/qq --no-sandbox --test-type --disable-gpu --password-store=basic --force-device-scale-factor=1'
      ;;
    thunderbird)
      # Thunderbird（Mozilla 官方邮件客户端）：app-ops.sh 下载 tar.xz（amd64）或 Debian deb（arm64）
      # 解压到数据卷 /config/thunderbird。GTK 应用无需 --no-sandbox；profile 落 HOME=/config（数据卷）持久。
      printf '%s' "$(zw_tb_bin)"
      ;;
    betterbird)
      # Betterbird（Thunderbird 精修分支，153 ESR 同底子）：app-ops.sh 下载官方 tar.xz（仅 x64）
      # 解压到数据卷 /config/betterbird。与 TB 共享 profile 机制（~/.thunderbird，见 seed_thunderbird_prefs）。
      printf '%s' /config/betterbird/betterbird
      ;;
    workbuddy)
      # WorkBuddy（腾讯官方 AI 办公台，Electron）：app-ops.sh 下载官方 deb 解压到 /config/workbuddy。
      # Electron 参数与 QQ 同一套踩坑收敛。
      # --remote-debugging-port=9223：CDP 用于面板「文件一键插入对话框」（DOM.setFileInputFiles），
      # 只监听容器内 localhost，--remote-allow-origins 限定本机 origin 防外部页面操控。
      printf '%s' '/config/workbuddy/opt/WorkBuddy/workbuddy --no-sandbox --test-type --disable-gpu --password-store=basic --force-device-scale-factor=1 --remote-debugging-port=9223 --remote-allow-origins=http://127.0.0.1:9223'
      ;;
    custom)
      # 自定义应用的启动命令由面板写入 /config/.zw-app 的 ZW_CUSTOM_LAUNCH。
      printf '%s' "${ZW_CUSTOM_LAUNCH:-}"
      ;;
    *)
      printf '%s' /config/wechat/opt/wechat/wechat
      ;;
  esac
}

zw_app_def() {
  local app
  app="$(zw_normalize_app "${1:-wechat}")"
  APP_BIN="$(zw_app_binary "$app")"
  APP_LAUNCH="$(zw_app_launch_cmd "$app")"
  APP_NAME="$(zw_app_display_name "$app")"
}
