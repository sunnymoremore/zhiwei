# 知微应用镜像：微信 / QQ / Chromium / GitHub 共用的桌面运行时。
# 版本锚点在 guest/VERSION，与面板 VERSION 独立演进（自 1.2.1 起两产物版本解耦）。
# 基底是 linuxserver 的 KasmVNC（Debian bookworm）：自带 openbox、nginx、kclient 与 s6 编排；
# KasmVNC 用官方发布包替换基底里的旧编译版。客户端应用不在构建期下载，
# 由面板点击安装后解压到数据卷 /config（见 /zw/wechat-ops.sh、/zw/app-ops.sh）。

# 构建加速（可选）：apt 源 / snapshot.debian.org / GitHub 全在境外，全量构建曾耗时约 29 分钟。
# http_proxy/https_proxy/no_proxy 是 Docker 预定义 ARG：BuildKit 把它们注入为 RUN 的环境变量，
# apt 与 curl 自动读取；只在构建期生效，不会固化进镜像 ENV。
# FROM 之前声明一次让基础镜像拉取也走代理；FROM 之后重新声明让 RUN 指令继续可见。
ARG http_proxy
ARG https_proxy
ARG no_proxy
# 基底镜像按 digest 固定（可复现构建 + 供应链防漂移）：linuxserver 镜像在 lscr.io 与
# ghcr.io 为同一 manifest（本次已双仓核验 digest 一致），该 OCI index 含 linux/amd64 与
# linux/arm64，CI 双架构原生构建经 buildx 按平台解析子 manifest。
# 升级基底：docker buildx imagetools inspect lscr.io/linuxserver/baseimage-kasmvnc:debianbookworm
# 取 Digest 替换下方 @sha256:，再跑 kit/gate/ 下的发布探针。
FROM lscr.io/linuxserver/baseimage-kasmvnc:debianbookworm@sha256:c6129530811450448ab760064b27e111fb3351fc3222af652f605a48eb518ed7
ARG http_proxy
ARG https_proxy
ARG no_proxy

# 版本锚定：浏览器与 VNC 都不能跟随上游滚动更新——旧版在本容器栈（Xvnc + 软件渲染）
# 上验证过，新版曾造成 SIGTRAP 黑屏与 DPI 崩溃。升级必须同步改版本与校验值，
# 并跑通 kit/gate/ 探针；kit/chromium-bump.py 可自动挑出双架构齐全的快照。
ARG CHROMIUM_SNAPSHOT=20260925T171425Z
ARG CHROMIUM_VERSION=154.0.8037.57-1~deb12u1
ARG KASMVNC_VERSION=1.5.2
ARG KASMVNC_SHA256_AMD64=5f4bfda43e89178782eac37ae463b1d95d16ac5e45da8b7989ec75404e764993
ARG KASMVNC_SHA256_ARM64=b847429cbcf95736fdd5c3be682eea38cae4d689f012eec9c2d5f221b175d1c2
# GitHub 应用 per-instance 出口内核（sing-box，仅绑容器回环，final=direct）。
# 与 PoC 一致的 1.14.11；双架构包按 SHA256 校验，升级须同步改版本与校验值。
ARG SING_BOX_VERSION=1.14.11
ARG SING_BOX_SHA256_AMD64=4ee312005becc6cdb9315508f42238d2908eac62cde895d2000aa278ec7feeec
ARG SING_BOX_SHA256_ARM64=ec4d676f4f92b6f75065eb9b8e5ea9a3f4181d0624ba1517b5bebd4409bf4182
# GitHub 官方 CLI（gh）：烘进镜像供内置 GitHub 应用终端/自动化使用；下载按 SHA256 校验。
ARG GH_VERSION=2.108.0
ARG GH_SHA256_AMD64=09e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691e
ARG GH_SHA256_ARM64=46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02
ARG TARGETARCH
# 语义化版本由 CI 注入；供 OCI 元数据与"面板版本 API"使用。
ARG APP_VERSION=dev

# OCI 元数据：docker inspect / cosign 追溯用。
LABEL org.opencontainers.image.title="zhiwei-wechat" \
      org.opencontainers.image.description="Zhiwei desktop runtime (WeChat/QQ/Chromium/GitHub on KasmVNC)" \
      org.opencontainers.image.vendor="sunnymoremore" \
      org.opencontainers.image.licenses="MIT" \
      org.opencontainers.image.version="${APP_VERSION}" \
      org.opencontainers.image.base.name="lscr.io/linuxserver/baseimage-kasmvnc:debianbookworm"

# 会话环境：中文 locale、软件渲染、s6 停服宽限、微信 Qt 无障碍桥。
ENV DEBIAN_FRONTEND=noninteractive \
    LANG=zh_CN.UTF-8 \
    LC_ALL=zh_CN.UTF-8 \
    LIBGL_ALWAYS_SOFTWARE=1 \
    S6_SERVICES_GRACETIME=10000 \
    QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 \
    ZW_APP_VERSION="${APP_VERSION}"

# 分三层装，各自独立缓存：改 Chromium/字体只失效第 1 层，改 KasmVNC 版本只失效第 2 层，
# 本地化在第 1 层末尾。原先一整条巨型 RUN 让任一版本变动都重跑全部（曾耗时约 29 分钟）。
# BuildKit cache mount：apt 下载缓存与索引落在构建器持久卷，重构建秒级完成，镜像文件系统内不留 apt 缓存。
# 第 1 层：临时只留 Debian main/security + Chromium 快照源（QEMU 模拟 arm64 时 apt 解析多余源会 OOM），
# 装齐运行期依赖与锚定版 Chromium，并生成中文 locale。
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    set -eux; \
    aptstage=/opt/zw-apt-stage; \
    mkdir -p "$aptstage"; \
    cp -a /etc/apt/sources.list "$aptstage/"; \
    mv /etc/apt/sources.list.d/docker.list /etc/apt/sources.list.d/nodesource.list "$aptstage/" 2>/dev/null || true; \
    { \
      echo "deb http://deb.debian.org/debian bookworm main contrib non-free non-free-firmware"; \
      echo "deb http://deb.debian.org/debian bookworm-updates main contrib non-free non-free-firmware"; \
      echo "deb http://security.debian.org/debian-security/ bookworm-security main contrib non-free non-free-firmware"; \
    } > /etc/apt/sources.list; \
    echo "deb [check-valid-until=no] https://snapshot.debian.org/archive/debian-security/${CHROMIUM_SNAPSHOT}/ bookworm-security main" \
      > /etc/apt/sources.list.d/zw-chromium-pin.list; \
    printf 'Package: chromium*\nPin: version %s\nPin-Priority: 1001\n' "${CHROMIUM_VERSION}" \
      > /etc/apt/preferences.d/zw-chromium-pin; \
    apt-get -o Acquire::Languages=none -o Acquire::Retries=3 update; \
    apt-get install -y --no-install-recommends \
        curl ca-certificates locales dpkg \
        fonts-wqy-zenhei fonts-wqy-microhei fonts-noto-cjk fonts-noto-color-emoji \
        libnss3 libgbm1 libasound2 libxss1 \
        xz-utils \
        chromium="${CHROMIUM_VERSION}" \
        xdotool xclip \
        libatomic1 libxdamage1 libxkbcommon-x11-0 \
        libxcb-icccm4 libxcb-image0 libxcb-keysyms1 libxcb-render-util0 libxcb-xkb1 libxcb-cursor0 \
        libgtk-3-0 libatk1.0-0 libatk-bridge2.0-0 libatspi2.0-0 libcups2 \
        at-spi2-core gir1.2-atspi-2.0 \
        libxcomposite1 libxrandr2 libxfixes3 libxtst6 libxshmfence1 libdrm2; \
    chromium --version; \
    sed -i 's/# zh_CN.UTF-8 UTF-8/zh_CN.UTF-8 UTF-8/' /etc/locale.gen; \
    locale-gen

# 第 2 层：KasmVNC 官方 deb 覆盖基底自带旧版（旧版装在 /usr/local 并用软链指向 /usr/share，
# 不先拆掉会让 dpkg 顺着软链混写新旧 web 客户端）。下载按架构校验 SHA256，装完断言 Xvnc 与前端就位。
RUN --mount=type=cache,target=/var/cache/apt,sharing=locked \
    --mount=type=cache,target=/var/lib/apt/lists,sharing=locked \
    set -eux; \
    arch="${TARGETARCH:-$(dpkg --print-architecture)}"; \
    case "$arch" in \
      amd64) vsha="${KASMVNC_SHA256_AMD64}" ;; \
      arm64) vsha="${KASMVNC_SHA256_ARM64}" ;; \
      *) echo "不支持的架构：$arch" >&2; exit 1 ;; \
    esac; \
    vdeb="/tmp/kasmvncserver_${KASMVNC_VERSION}_${arch}.deb"; \
    curl -fsSL --retry 3 -o "$vdeb" \
      "https://github.com/kasmtech/KasmVNC/releases/download/v${KASMVNC_VERSION}/kasmvncserver_debian_bookworm_${KASMVNC_VERSION}_${arch}.deb"; \
    echo "${vsha}  ${vdeb}" | sha256sum -c -; \
    rm -f /usr/share/kasmvnc /etc/kasmvnc /usr/lib/kasmvncserver; \
    rm -rf /usr/local/share/kasmvnc /usr/local/lib/kasmvnc /usr/local/bin/KasmVNC; \
    rm -f /usr/local/bin/Xvnc /usr/local/bin/vncserver /usr/local/bin/vncconfig /usr/local/bin/vncpasswd \
          /usr/local/bin/kasmvncpasswd /usr/local/bin/kasmxproxy; \
    apt-get -o Acquire::Languages=none -o Acquire::Retries=3 update; \
    apt-get install -y --no-install-recommends "$vdeb"; \
    rm -f "$vdeb"; \
    ln -s /usr/bin/Xkasmvnc /usr/local/bin/Xvnc; \
    ln -s /usr/share/kasmvnc /usr/local/share/kasmvnc; \
    mkdir -p /usr/share/kasmvnc/www/Downloads; \
    chown 1000:1000 /usr/share/kasmvnc/www/Downloads; \
    dpkg-query -W kasmvncserver; \
    test -x /usr/local/bin/Xvnc && test -f /usr/share/kasmvnc/www/index.html

# 第 3 层：撤掉 Chromium 快照 pin、把 apt 源恢复成基底原样（运行期 apt 仍可用官方源），清理暂存目录。
RUN set -eux; \
    rm -f /etc/apt/sources.list.d/zw-chromium-pin.list /etc/apt/preferences.d/zw-chromium-pin; \
    mv /opt/zw-apt-stage/sources.list /etc/apt/sources.list; \
    mv /opt/zw-apt-stage/docker.list /opt/zw-apt-stage/nodesource.list /etc/apt/sources.list.d/ 2>/dev/null || true; \
    rm -rf /opt/zw-apt-stage
    # 不再 apt-get clean / rm -rf /var/lib/apt/lists —— 这些路径现在是 BuildKit
    # 的持久 cache 卷；清了下次重构建又要重下重解，反而丢掉 cache mount 的收益。

# 第 4 层：烘入 sing-box（GitHub 应用 per-instance 出口内核）。
# CGO disabled，二进制仅动态链接 libc，libcronet.so 无需随包安装；下载走构建期代理 ARG。
RUN set -eux; \
    arch="${TARGETARCH:-$(dpkg --print-architecture)}"; \
    case "$arch" in \
      amd64) ssha="${SING_BOX_SHA256_AMD64}" ;; \
      arm64) ssha="${SING_BOX_SHA256_ARM64}" ;; \
      *) echo "不支持的架构：$arch" >&2; exit 1 ;; \
    esac; \
    sb="/tmp/sing-box-${SING_BOX_VERSION}-linux-${arch}.tar.gz"; \
    curl -fsSL --retry 3 -o "$sb" \
      "https://github.com/SagerNet/sing-box/releases/download/v${SING_BOX_VERSION}/sing-box-${SING_BOX_VERSION}-linux-${arch}.tar.gz"; \
    echo "${ssha}  ${sb}" | sha256sum -c -; \
    tar -xzf "$sb" -C /tmp "sing-box-${SING_BOX_VERSION}-linux-${arch}/sing-box"; \
    install -m 755 "/tmp/sing-box-${SING_BOX_VERSION}-linux-${arch}/sing-box" /usr/local/bin/sing-box; \
    rm -rf "$sb" "/tmp/sing-box-${SING_BOX_VERSION}-linux-${arch}"; \
    sing-box version | grep -q "$SING_BOX_VERSION"

# 第 5 层：烘入 GitHub 官方 CLI（gh）。Go 静态二进制，tar.gz 按 SHA256 校验后仅取 bin/gh。
RUN set -eux; \
    arch="${TARGETARCH:-$(dpkg --print-architecture)}"; \
    case "$arch" in \
      amd64) gsha="${GH_SHA256_AMD64}" ;; \
      arm64) gsha="${GH_SHA256_ARM64}" ;; \
      *) echo "不支持的架构：$arch" >&2; exit 1 ;; \
    esac; \
    ghtgz="/tmp/gh_${GH_VERSION}_linux_${arch}.tar.gz"; \
    curl -fsSL --retry 3 -o "$ghtgz" \
      "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_${arch}.tar.gz"; \
    echo "${gsha}  ${ghtgz}" | sha256sum -c -; \
    tar -xzf "$ghtgz" -C /tmp "gh_${GH_VERSION}_linux_${arch}/bin/gh"; \
    install -m 755 "/tmp/gh_${GH_VERSION}_linux_${arch}/bin/gh" /usr/local/bin/gh; \
    rm -rf "$ghtgz" "/tmp/gh_${GH_VERSION}_linux_${arch}"; \
    gh --version | grep -q "$GH_VERSION"

# 运行时脚本一次拷入；字体目录在会话 HOME=/config（数据卷）下，由 autostart 启动时创建。
COPY webview-tune.mjs runtime-tune.mjs wechat-ops.sh app-ops.sh app-catalog.sh ops-common.sh bridge-svc.py tree-probe.py kasm-guard.sh zw-github-proxy-gen.sh zw-github-login.py zw-wb-insert.py /zw/
COPY boot-tasks /defaults/autostart
COPY desktop-session.sh /defaults/startwm.sh
COPY host-identity.sh /custom-cont-init.d/00-host-identity
COPY boot-sync /custom-cont-init.d/01-boot-sync
COPY boot-apps.sh /custom-cont-init.d/02-boot-apps
COPY screen-guard.sh /custom-cont-init.d/03-screen-guard

# app-catalog/ops-common 只被 source，保持 644；其余为可执行入口。
# webview-tune.mjs 按特征串改 KasmVNC 的前端包：开 IME、避免拼音边打边发、
# 兜住剪贴板 getType() 抛错；客户端实现变了就构建失败，不会悄悄失效。
RUN chmod 644 /zw/app-catalog.sh /zw/ops-common.sh; \
    chmod 755 /zw/wechat-ops.sh /zw/app-ops.sh /zw/bridge-svc.py /zw/tree-probe.py \
          /zw/zw-github-proxy-gen.sh /zw/zw-github-login.py /zw/zw-wb-insert.py \
          /defaults/autostart /defaults/startwm.sh \
          /custom-cont-init.d/00-host-identity /custom-cont-init.d/01-boot-sync \
          /custom-cont-init.d/02-boot-apps /custom-cont-init.d/03-screen-guard; \
    node /zw/webview-tune.mjs

# KasmVNC 健康看护（s6 longrun）：探测 6900 web 层 + Xvnc RSS 泄漏护栏，连续异常即
# 原地重启桌面栈（Xvnc 死 → openbox 退 → svc-de 重启 → boot-tasks 重新拉起应用，
# /config 数据卷登录态保留）。治理 kasmtech/KasmVNC#371 的"半死需人工重启"，
# 采样落 /config/logs/kasm-guard.log 供事后取证（RSS 曲线可提交上游）。
# 恢复语义（2026-12-10 实测定型）：重启 Xvnc 使容器干净退出（exit 0），依赖
# restart: unless-stopped 自动拉起完成完全干净启动（实测 10s 内 6900 恢复 200）。
# guest nginx 的 auth_basic 由容器启动时生成（镜像文件本身没有），看护启动时自动关闭之
# （面板已不向上游发送认证头，认证收敛到面板会话层），故不在镜像层做 nginx sed。
RUN set -eux; \
    mkdir -p /etc/s6-overlay/s6-rc.d/kasmguard /etc/s6-overlay/s6-rc.d/user/contents.d; \
    printf 'longrun\n' > /etc/s6-overlay/s6-rc.d/kasmguard/type; \
    printf '#!/command/with-contenv sh\nexec /zw/kasm-guard.sh\n' > /etc/s6-overlay/s6-rc.d/kasmguard/run; \
    chmod 755 /zw/kasm-guard.sh /etc/s6-overlay/s6-rc.d/kasmguard/run; \
    touch /etc/s6-overlay/s6-rc.d/user/contents.d/kasmguard

# 运行期收敛（抽成 runtime-tune.mjs，与旧内联 sed 逐字节等价、可宿主 dry-run）：
#  (1) 剪贴板 DLP_ClipTypes 只留 text/html；(2) -AlwaysShared→-NeverShared；
#  (3) openbox 无 WM_CLASS 普通窗口不最大化豁免；(4) 断言 startwm 仍带 on_stop_signal。
# 任一条不满足即构建失败，不会悄悄丢补丁。
RUN node /zw/runtime-tune.mjs

# 3000 = HTTP web 客户端, 3001 = HTTPS
EXPOSE 3000 3001

# 容器级可见性：探测 KasmVNC 自己的 6900（免鉴权真身端口，与 kasm-guard 同一目标；
# 不探 nginx:3000 以免启动早期 auth 配置未收敛造成误报）。与 kasm-guard 分工：
#   - kasm-guard（容器内 s6 longrun）：连续探测失败 → 触发桌面栈重启，负责【自愈】；
#   - HEALTHCHECK（docker 层）：只把 unhealthy 状态暴露给 docker ps / 面板展示，负责【可见性】，
#     不联动重启（restart 由自愈与 restart 策略承担），因此不会与之互相触发。
# start-period 180s 按 wechat 冷启动实测（6900 绑定可晚于 60s）；连续 3 次×30s 失败才判死。
HEALTHCHECK --interval=30s --timeout=5s --start-period=180s --retries=3 \
  CMD curl -fsS -m 4 http://127.0.0.1:6900/vnc/index.html -o /dev/null || exit 1
