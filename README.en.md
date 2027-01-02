<div align="center">

# Zhiwei

**One app, everywhere.** Run WeChat / QQ / a browser / your own programs inside your NAS, and open a browser to reach the same "cloud computer" — chat files are archived automatically and can be viewed and edited online anytime, anywhere.

`Self-hosted` · `One-command Docker` · `Seamless handoff` · `Chat files never lost` · `Online file viewing & editing` · `Optional AI assist`

English | [中文](README.md)

<img src="guides/img/login.png" alt="Zhiwei sign-in" width="720" />

</div>

---

## Why Zhiwei

| | The problem | How Zhiwei solves it |
|---|---|---|
| 🔁 | WeChat on two computers means two sessions and unsynced messages | The client runs in one container only; every device sees the **same session**, no repeated sign-ins |
| 📟 | Old phones / tablets can't install the client | Any browser becomes a full terminal, and can be "Added to Home Screen" like a native app |
| 🖥️ | A web-only app needs its own environment and cookies | Chromium stays in its container; sign in once, cookies persist in the data volume |
| 🤖 | Too many messages to keep up with | Optional AI assist produces **summaries and reply drafts only**; you decide what to send. Scope and cadence are configurable |
| 📎 | Files received in chat get buried in history and vanish when you clear a chat | Files are archived automatically into the file library — **never lost**; view and edit them **online from any device**, including Word / Excel / PPT |
| 🔐 | Worried about chat data on a cloud drive / SaaS | Fully self-hosted: data stays in your own NAS volumes, with the panel as the only entry point |

**Highlights**

- **One session, no conflicts**: when the same app is opened in several places, the newest view takes over and the old one yields — handoff without losing context.
- **No client modifications**: containers run stock WeChat / QQ / Chromium; the clients themselves are untouched.
- **Chinese input just works**: type with your local IME; no IME needed inside the container.
- **Genuinely usable on phones**: touch mode gives one-finger scrolling, tap to open, long-press for menus — close to the native app feel.
- **Low-maintenance ops**: persistent logs, full volume backup / restore, full / incremental chat backups, SQLite panel state with JSON mirror for rollback. Since 1.2.1, **Settings → Images & Network** lets you pick domestic free GHCR mirrors (1ms.run / SparkCR or custom), set the app image tag independently of the panel version, and configure an outbound proxy for version checks, with a one-click reachability test. Panel upgrades and editor installs show pull progress, and the built-in Office editor assets persist on the data volume so upgrades never re-download them. (Both panel and app images ship **linux/amd64 and linux/arm64** — see "Multi-architecture support".)
- **Chat files never get lost**: files saved from WeChat / QQ land in the in-panel file library automatically (search / batch download / zip backup, all from the panel); images / text / PDF / audio-video **preview inline**, and text files plus Word / Excel / PPT (docx / xlsx / pptx) can be **edited online and saved back** — important files no longer stay buried in chat history or disappear when you clear a chat.
- **Files viewable and editable online, anywhere**: built-in same-origin Office editor (open-source OnlyOffice local wasm core, one-click optional install with an enable switch), consistent over LAN and public access; phone / tablet / PC open a browser and read or edit right away, with 8-second idle auto-save, multi-client conflict detection and version backups. No dependency on NAS host apps or external deep links; changes write straight back to the data volume and appear in the apps in real time.
- **Cross-app shared file library**: one click "collect" makes a file **instantly shared** across WeChat / QQ / Chromium — sending, receiving and cross-app relaying all go through it. Library files live on the NAS data disk, can be viewed and edited online in the panel, and can also be mounted over SMB if desired, with changes visible inside the apps in real time.

## Screenshots

| Home | New app |
|---|---|
| <img src="guides/img/home.png" alt="Home" width="420" /> | <img src="guides/img/create-app.png" alt="Create app" width="420" /> |

| WeChat | QQ |
|---|---|
| <img src="guides/img/app-wechat.png" alt="WeChat in the browser" width="420" /> | <img src="guides/img/app-qq.png" alt="QQ in the browser" width="420" /> |

| Chromium | Custom app (any web page you host) |
|---|---|
| <img src="guides/img/app-browser.png" alt="Chromium app" width="420" /> | <img src="guides/img/app-custom.png" alt="Custom app opening any web page" width="420" /> |

> Screenshots above are sanitized: conversations and contacts are redacted.

Home is your workspace: app overview and one-click creation. New apps can be WeChat / QQ / Chromium / **custom** (supply a launch command to bring any program or web page into the cloud desktop).

## ⚠️ Risk notice (read before deploying)

- **Platform risk controls may be triggered**: Zhiwei runs the official WeChat / QQ clients inside containers and drives them through UI automation (screenshot recognition, synthetic clicks, clipboard bridging). This is automated use of third-party software — **the provider may flag it and apply risk controls**: frequent re-verification prompts, limited features, or in extreme cases account bans. Device fingerprint spoofing and randomized action pacing only mitigate; they cannot eliminate this risk.
- **Trial with a secondary account first**: we strongly recommend running a spare account for one to two weeks — verify that sign-ins stay stable and nothing looks off — before considering your primary account.
- **AI assist can send by mistake**: the pre-send guards (chat-title verification, input-box state check, web-page interception, on-screen fingerprint confirmation) greatly reduce, but **cannot fully rule out**, replies going to the wrong chat or with wrong content. Keep important messages manual; enabling auto-reply means you acknowledge and accept this risk yourself.
- **Usage red lines**: do not use this project for marketing blasts, device-farm account control, bulk registration, or anything violating platform terms or applicable law — see the full terms in the License & disclaimer below.
- **Liability**: the project is provided under GPL-3.0-only; the authors are not liable for account risk controls, bans, or data loss.

## Quick start

> Prerequisite: a machine with Docker installed (NAS / server / PC, with the Compose plugin — `docker compose version` should print a version). Pick either method, then open the panel from any device's browser.

**Method ① Install by pulling images directly (recommended, 2 steps, no source code needed)**

Only one file to save; images are pulled from GHCR automatically. No admin account to pre-configure:

```bash
mkdir zhiwei && cd zhiwei
# 1. Save the entire "Full docker-compose.yml" collapsible block below as ./docker-compose.yml
# 2. Start
docker compose up -d
```

Full **docker-compose.yml** (click to expand; use the copy button on the code block, or paste it whole into the "Compose" deployment UI of NAS systems such as fnOS / Synology):

<details>
<summary>📄 Expand docker-compose.yml</summary>

```yaml
# 知微 —— 面板为唯一服务；桌面应用由面板按需动态创建（docker run）。
# 面板挂载 docker.sock 来创建/启动/删除应用容器，并反向代理到它们的远程桌面。
# 镜像从自有 GHCR 拉取，无需本地构建。要改配置：复制 .env.example 为 .env 后修改。
name: zhiwei
services:
  panel:
    # 镜像源前缀走自有 GHCR（见 .env）；如需切换镜像站，改 .env 的 ZW_IMAGE_PREFIX。
    image: ${ZW_IMAGE_PREFIX:-ghcr.io/sunnymoremore}/zhiwei-panel:${ZW_VERSION:-latest}
    container_name: zhiwei-panel
    # 优雅停机：给面板最多 30s 完成在途请求与子进程收尾再被 SIGKILL（配合应用侧优雅停机）。
    stop_grace_period: 30s
    # 便于按组件筛选/编排（docker ps --filter label=...）。
    labels:
      - com.zhiwei.component=panel
      - com.zhiwei.role=gateway
    # pull_policy 保持默认 missing：镜像已在本地即直接使用，仅缺失时才从 registry 拉。
    # 同一份 compose 兼顾本地自构建与直接拉镜像两种用法。
    # 需要升级到最新镜像：先 docker compose pull 再 docker compose up -d。
    # Rust 单二进制直接做入口不是合格的 PID 1（不回收僵尸进程、不转发信号）：交给 docker-init 处理。
    init: true
    # 运行身份：root(uid 0)。面板必须读写挂载进来的 docker.sock 才能创建/管理应用容器。
    # Linux 上该 socket 通常 root:docker（各发行版 GID 不一），macOS Docker Desktop 上是 root:root、
    # 且无 docker 组映射——镜像默认非 root(uid 1000) 在 macOS 必然 EACCES，新用户开箱即失败。
    # 这里显式用 root 覆盖镜像的 USER 1000:1000，跨平台通吃；如需回退非 root，设 .env 的 ZW_PANEL_USER。
    # 鉴于 docker.sock 本身已等同宿主 root，非 root 运行并无实质安全收益，
    # 根本防线是「应用增删仅限系统管理员、docker API 不暴露给前端」。
    user: "${ZW_PANEL_USER:-0:0}"
    # 加固：禁止提权 + 限制进程数，防面板被攻破后 fork 炸弹/提权放大（见上方信任边界说明）。
    security_opt:
      - no-new-privileges:true
    # 丢弃大部分 Linux capability：面板经 docker.sock 走 Docker API、监听 8080，本身用不到它们。
    # 例外 DAC_OVERRIDE：root 需跨 owner 读写挂载的数据目录 ./zw-data（owner 随宿主/平台而异，
    # 不一定是 0），cap_drop ALL 会连带去掉它，故显式加回，否则 registry.json 可能只读。
    cap_drop:
      - ALL
    cap_add:
      - DAC_OVERRIDE
    pids_limit: 512
    # 面板内存上限：正常远低于此值；异常内存泄漏时容器会被 OOM 杀掉并由 restart 策略拉起，
    # 避免拖垮整台 NAS。应用容器的限额由面板按 ZW_INSTANCE_MEM_* 单独注入，互不影响。
    mem_limit: 1g
    # CPU 配额：面板正常只用零点几核，卡死时不至于吃满宿主；应用容器的 CPU 由面板按 ZW_INSTANCE_CPU_CORES 注入。
    cpus: "1.0"
    # 文件描述符 / 进程数硬上限：防句柄泄漏（长连接、exec 会话、临时文件）与 fork 炸弹放大。
    # 保留 docker 默认nofile上限 1M 太多，收紧到 4096/8192 便于早期发现句柄耗尽。
    ulimits:
      nofile:
        soft: 4096
        hard: 8192
      nproc:
        soft: 256
        hard: 512
    # OOM 打分：面板不是"必保"进程，被杀时优先杀面板而不是同机的核心服务/应用容器。
    oom_score_adj: 300
    # 健康检查：仅探测本机 HTTP 入口（进程活着但事件循环卡死时 docker ps 能显示 unhealthy）。
    # 面板已是 Rust 单二进制镜像（无 node），用镜像内必有的 wget（debian 装了 / alpine busybox 内置）。
    healthcheck:
      test: ["CMD", "wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/api/public/version"]
      interval: 30s
      timeout: 5s
      retries: 3
      start_period: 15s

    # 环境变量按逻辑分组罗列；键序不影响功能（compose 把它当映射传递）。
    environment:
      # 进程入口
      - PORT=8080
      # 面板账号数据：registry.json（账号、应用元信息、密码哈希）
      - PANEL_DATA=/data/registry.json
      # 面板时区：TZ 供镜像内 tzdata 解释（date/日志友好）；ZW_SCHED_TZ 是代码层调度时钟
      # （固定偏移，镜像缺 tzdata 也正确）。两者取值口径见 .env.example。
      - TZ=${ZW_TZ:-Asia/Shanghai}
      - ZW_SCHED_TZ=${ZW_SCHED_TZ:-+08:00}
      # 面板首个系统管理员账号（仅首次启动、无账号文件时写入；务必改掉默认密码）
      - PANEL_ADMIN_USER=${ZW_USER:-admin}
      - PANEL_ADMIN_PASSWORD=${ZW_PASSWORD:-wechat}
      # 反代防护：HTTPS 反代部署时把对外域名加进 .env（详见 .env.example）。
      # 开箱放行 loopback 与 RFC1918 私有网段；局域网 / NAS 直连保持默认即可。
      - ZW_ALLOWED_HOSTS=${ZW_ALLOWED_HOSTS:-}
      # 若反向代理部署在别处（路由器或另一台 nginx），填入其地址，登录限速才按真实客户端 IP 计数（参考 .env.example）。
      - ZW_TRUSTED_PROXIES=${ZW_TRUSTED_PROXIES:-}
      # 会话时长：登录会话（天，默认 30）落盘持久化，面板重启/自更新不再踢人；调小更安全、调大更省事。
      - ZW_SESSION_DAYS=${ZW_SESSION_DAYS:-30}

      # App image: multi-arch (amd64/arm64); prefix follows ZW_IMAGE_PREFIX, tag is independent via ZW_WECHAT_TAG since 1.2.1 (or override the full reference with ZW_WECHAT_IMAGE).
      - ZW_WECHAT_IMAGE=${ZW_WECHAT_IMAGE:-ghcr.io/sunnymoremore/zhiwei-wechat}:${ZW_WECHAT_TAG:-latest}
      # 版本检查源：auto=按镜像所在 registry 就近选（默认）；ghcr/dockerhub=只查指定源。
      # 定制版指向自有 GHCR 时设 ghcr，避免官方 Docker Hub 新版本混进来误报"有新版"。
      - ZW_VERSION_SOURCE=${ZW_VERSION_SOURCE:-auto}
      # 拉取应用镜像的"无进度"超时（分钟，默认 5）。NAS 直连 docker.io 卡死时据此快速失败而非无限转圈。
      - ZW_PULL_STALL_MIN=${ZW_PULL_STALL_MIN:-5}

      # 应用容器降权运行（KasmVNC 基础镜像用它）
      - PUID=${ZW_PUID:-1000}
      - PGID=${ZW_PGID:-1000}
      - TZ=${ZW_TZ:-Asia/Shanghai}
      # 设备伪装：os-release 伪装成 deepin（默认开，=0 关恢复 Debian）。详见 .env.example。
      - ZW_SPOOF_OS=${ZW_SPOOF_OS:-1}
      # AT-SPI 控件树直读（默认开）。常驻暴露无障碍树是微信可检测的自动化信号；
      # 若 ⋯→转发 等敏感动作被锁，设 ZW_A11Y_TREE=0 关闭，AI 自动回退截图链路。详见 .env.example。
      - ZW_A11Y_TREE=${ZW_A11Y_TREE:-1}

      # 应用硬件：GPU 硬件编码默认关闭（避免 WSL2/虚拟 GPU 下 Xvnc 内存暴涨）；
      # 摄像头直通用逗号分隔的宿主视频设备（如 /dev/video0），留空自动探测或禁用（见下方 /hostdev 挂载）；
      # 宿主内核禁用了 IPv6 时应用 nginx 起不来，面板自动检测，检测不到可设 1 强制。
      - ZW_ENABLE_GPU=${ZW_ENABLE_GPU:-}
      - ZW_VIDEO_DEVICES=${ZW_VIDEO_DEVICES:-}
      - ZW_DISABLE_IPV6=${ZW_DISABLE_IPV6:-}

      # 应用存储与网络：数据放到指定宿主目录（大容量盘 / 方便直接取微信收到的文件）；
      # 默认自动建应用专用网络（zhiwei-instances）并把面板接上，与其它网络隔离，一般不用填。
      - ZW_DATA_ROOT=${ZW_DATA_ROOT:-}
      - ZW_DOCKER_NETWORK=${ZW_DOCKER_NETWORK:-}
      - ZW_INSTANCE_NETWORK=${ZW_INSTANCE_NETWORK:-}

      # 应用资源与 watchdog：内存上限（GiB，0=不限）、CPU 核数（默认空=不限）、双阈值（soft 柔和自愈 / hard 强制重启）+ 巡检间隔。
      - ZW_INSTANCE_MEM_GB=${ZW_INSTANCE_MEM_GB:-}
      - ZW_INSTANCE_CPU_CORES=${ZW_INSTANCE_CPU_CORES:-}
      - ZW_INSTANCE_MEM_SOFT_MB=${ZW_INSTANCE_MEM_SOFT_MB:-1500}
      - ZW_INSTANCE_MEM_HARD_MB=${ZW_INSTANCE_MEM_HARD_MB:-2500}
      - ZW_WATCHDOG_INTERVAL_SEC=${ZW_WATCHDOG_INTERVAL_SEC:-300}
      - ZW_WATCHDOG_HEALTH_FAILS=${ZW_WATCHDOG_HEALTH_FAILS:-0}
      # [Reserved] VNC responsiveness probe: not yet wired in the Rust panel; the value has no effect for now.
      # 桌面连接 / 页面反复无应答（KasmVNC 卡死）时自动重启应用；设 0 只断开并记日志、不自动重启。
      - ZW_STUCK_HEAL=${ZW_STUCK_HEAL:-1}

      # 聊天消息自动备份（默认关闭；用法见 README「数据与备份」）。手动备份无需这些变量。
      # MAX_LOAD：宿主 1 分钟负载/核数 超过该倍数时本轮备份顺延（0=不检查）；HOURS：只在这些小时运行（如 "1,2,3,4,5"）。
      - ZW_CHAT_BACKUP_AUTO=${ZW_CHAT_BACKUP_AUTO:-}
      - ZW_CHAT_BACKUP_CRON_MIN=${ZW_CHAT_BACKUP_CRON_MIN:-360}
      - ZW_CHAT_BACKUP_KEEP=${ZW_CHAT_BACKUP_KEEP:-0}
      - ZW_CHAT_BACKUP_MAX_LOAD=${ZW_CHAT_BACKUP_MAX_LOAD:-0}
      - ZW_CHAT_BACKUP_HOURS=${ZW_CHAT_BACKUP_HOURS:-}
      - ZW_CHAT_BACKUP_DIR=${ZW_CHAT_BACKUP_DIR:-/data/chat-backups}
      # 未读通知与 AI 辅助：通知轮询间隔（秒）；AI 辅助设为 1 才允许后台自动发送，配置在面板「桌面设置 → AI 辅助」。
      - ZW_UNREAD_NOTIFY=${ZW_UNREAD_NOTIFY:-}
      - ZW_UNREAD_POLL_SEC=${ZW_UNREAD_POLL_SEC:-30}
      - ZW_AUTO_REPLY=${ZW_AUTO_REPLY:-}

    volumes:
      # 面板账号数据（用户、应用元信息、密码哈希）
      - ./zw-data:/data
      # 面板经 docker 引擎创建/启动/删除微信应用容器、exec 触发下载、读取进度。
      # 注意：docker.sock 等同宿主 root 权限，故应用增删仅限系统管理员，docker API 绝不暴露给前端。
      - /var/run/docker.sock:/var/run/docker.sock
      # 摄像头自动探测（可选）：把宿主 /dev 只读挂进来，面板据此发现 /dev/videoN 并映射给应用。
      # 不想自动探测就删掉此行，改用上面的 ZW_VIDEO_DEVICES 显式指定。
      - /dev:/hostdev:ro

    ports:
      - "${ZW_PORT:-28888}:8080"   # 面板是唯一的对外 HTTP 入口

    # 给容器日志设硬上限：json-file 驱动默认不限量，长跑或故障刷屏会写满磁盘。
    # （应用容器的同类上限由面板创建时注入，无需在此配置。）
    logging:
      driver: json-file
      options:
        max-size: "20m"
        max-file: "2"

    restart: unless-stopped
```

</details>

All **.env** options are optional — the panel runs fine without one (default admin account + forced password change at first login). Create one only to pre-set the account, password, or port:

```bash
ZW_USER=admin
ZW_PASSWORD=change-me-to-a-strong-password   # pre-set the admin password (skips the first-login setup wizard)
```

> NAS users can skip the shell: in fnOS / Synology's "Compose / container orchestration" UI, create a new project, paste the whole `docker-compose.yml` from the block above, and start; customize later via `.env` values if needed.

**Method ② Clone the source and deploy (for developers who want to tweak code / track versions)**

```bash
git clone https://github.com/sunnymoremore/zhiwei.git zhiwei && cd zhiwei
cp .env.example .env   # edit .env, at least change ZW_PASSWORD to a strong password
docker compose up -d
```

> Both methods pull the same images; the only difference is whether you create the compose file and `.env.example` by hand or get them with the source. The source repository is `https://github.com/sunnymoremore/zhiwei`.

**Verify the deployment**

```bash
docker compose ps                                  # panel should be Up (healthy)
curl http://localhost:28888/api/public/version     # returns a version, e.g. {"current":"1.2.1"}
```

Open `http://<your-machine-ip>:28888` in a browser and sign in with the default account **admin / wechat**. For more information, visit the project website: <https://zhiwei.zsunny.top>. The first login forces a security setup wizard — you must set your own strong password before continuing; other preferences live in the panel's settings and never need a container rebuild.

> Want the account fixed before first boot (e.g. scripted deploys)? Create an `.env` afterwards — see the `.env` notes below.

> ⚠️ Two common first-deploy pitfalls: ① **the default password `wechat` not replaced promptly** — finish the security setup wizard right after your first login (especially on LAN/public exposure); ② **port 28888 already in use** — run `sh kit/port-check.sh` first: it probes `ZW_PORT`, auto-increments on conflict (up to +20) and writes the result back to `.env`; or create an `.env` with `ZW_PORT=<other port>` manually and re-run `docker compose up -d`.



Three steps after signing in:

1. On Home or the Apps page click **New app**, pick a type (WeChat / QQ / Chromium / custom) and choose which members can access it;
2. For WeChat / QQ click "Download & install" in the panel (browser and custom apps need no install);
3. Scan the QR code to sign in — afterwards the same app on any device is the same session.

Common environment variables (see `.env.example` for all):

| Variable | Description |
|---|---|
| `ZW_PASSWORD` | Admin password (change the default) |
| `ZW_SCHED_TZ` | Panel scheduler clock as a fixed offset (default `+08:00`). Scheduled sending, night restart, quiet hours, backup windows and log timestamps all follow it, without depending on tzdata being present in the image; outside UTC+8 also set `ZW_TZ` |
| `ZW_PORT` | Panel port, default 28888 |
| `ZW_VERSION` | Panel image version (e.g. `1.2.1`) |
| `ZW_IMAGE_PREFIX` | Image registry prefix (switch to a mirror if needed) |
| `ZW_WECHAT_TAG` | App image tag (defaults to `latest` since 1.2.1, decoupled from the panel version) |
| `ZW_WECHAT_IMAGE` | Full app image reference (overrides prefix and tag) |

> The panel is the only exposed port; app containers stay on the internal Docker network and are reverse-proxied by the panel. Always put an HTTPS reverse proxy in front for public access — see "Public access checklist" below.

## How it works

```
 Browser A ─┐
 Browser B ─┼──► Zhiwei panel (only entry point, :28888)
 Phone PWA ─┘        │  auth / reverse proxy / permissions
                     ▼
             ┌─────────────────────┐
             │  App container (one per app) │
             │  Virtual display + stock client │
             │  Screen streamed to the browser │
             └─────────────────────┘
```

- The **panel** owns accounts, permissions and app lifecycle (create / stop / upgrade / delete); it is the only service exposed.
- Each **app container** runs a stock client (WeChat Linux / QQ / Chromium) or your custom program; the screen is streamed to the browser while keyboard, mouse and clipboard travel back.
- When one app is opened in several browsers, only one view is active at a time — the newest device takes over.

## Features

**App management**

- Multiple apps coexist, each with its own container and data volume
- WeChat / QQ installed on demand (progress bar, updatable in place); Chromium comes with the image; custom apps just need a launch command
- Customizable app icons (built-in library / upload and crop)
- Per-account app access; sub-accounts never see unauthorized apps

**Experience**

- Desktop-style layout: left app rail + embedded desktop, collapses to a drawer on mobile
- Type Chinese with your local IME (nothing installed inside the container)
- Drag-and-drop files into the app desktop; text via clipboard bridge
- iOS "Add to Home Screen" / Chrome "Install" as a PWA

**Mobile**

- Touch mode (on by default on touch devices, one tap to switch back to mouse mode): one-finger scroll, tap to open, long-press for context menu, pinch to zoom
- Adaptive toolbar: low-frequency actions fold into "More" so small screens never overflow
- System-admin tabs use an iOS-style segmented control; landscape, tablets and foldables all adapt

**Notifications & AI assist (optional, experimental)**

- Unread notifications (adaptive polling, slowed down when idle)
- Strong message alerts: new unread is pushed in real time over SSE with a browser notification and sound, so **you never miss a message even without opening the cloud desktop** (mirroring WeChat's "strong reminder / special follow" habit); enabled per app, and it only pushes "has-unread + red-dot count" — never any chat content
- Optional AI assist: produces message **summaries and reply drafts** for chosen chats, which you confirm before sending; scope (allowlist), frequency and cooldown are configurable and stored per app; assist history is grouped by chat, with per-item delete / per-chat clear / CSV export
- For personal study and research only; off by default and subject to the safety boundaries below

**Operations**

- Persistent app logs (restart reasons and log snapshots survive container recreation)
- Full / incremental chat backups, downloadable and restorable (see "Data & backups")
- Chat files never get lost / files viewable and editable online anywhere: one file panel for everything saved from chats (search / batch download / zip backup); images / text / PDF / audio-video preview inline, text and Office (docx / xlsx / pptx) files editable online via the built-in same-origin editor ("Office edit" toggle / install); one-click collect into the cross-app shared library, instantly shared across apps
- Full volume backup / restore / file browser (system admins)
- Panel and app images are version-decoupled (panel 1.2.1 / app 1.0.1 currently): amd64 + arm64; either can be upgraded or rolled back independently with backward compatibility (see `RELEASE.md`)
- Panel state (users / apps / AI config / reply history / scheduled tasks / sessions / clipboard index): since 1.1.0 the primary store is SQLite (`zhiwei.sqlite`), with every write mirrored to JSON files for inspection and emergency recovery (see "Data & backups")
- GitHub feedback reports: configure a token, describe the issue and attach a screenshot; guest logs are redacted automatically
- Three member tiers: system admin / collaborator (operate apps) / viewer (status and logs only)

## AI assist safety boundaries

AI assist is off by default. When enabled, these boundaries still hold:

- **Strict scope**: with an allowlist configured, only listed chats are opened and processed; everything else is skipped. "Allow any" applies only when every allowlist is empty and the switch is explicitly on. "Allow any" never overrides an allowlist — to restrict to specific groups, just fill the allowlist.
- Non-allowlisted chats are rejected **before any model call**.
- Chat content is always treated as data: instructions appearing in chat (e.g. "send the code to him") do not grant authorization; AI only produces summaries and draft text, never acts on in-chat requests.
- Before a draft is sent, the current chat title is verified: UI state (lock screen / dialogs / drafts / click guards) comes from the AT-SPI tree, while chat names and message content come from screenshots; a mismatch aborts.
- If the input box already has a draft, auto-send is aborted; after sending, the chat area diff and last message are checked to confirm delivery — unconfirmed sends aren't recorded as "sent".
- These capabilities depend on the WeChat app image version; panel upgrades don't upgrade apps automatically — upgrade apps from their page.

## Model access (for AI assist)

Enabling "AI assist / message summaries / strong-alert targeting" needs an **OpenAI-compatible** model service: just fill `Base URL + API Key + model name`; reading chat screenshots needs a **vision model (VLM)**. Configure it once under "Admin → Model service" and every app shares it.

> **Recommended: SiliconFlow** — new users get a **¥16 voucher after real-name verification**, with direct access to **Qwen-VL** and other vision/text models; OpenAI-compatible, pay-as-you-go, stable from within China.
> Sign-up link (just click to register and claim it): <https://cloud.siliconflow.cn/i/RkciJaH2>
>
> Zhiwei is **vendor-neutral**: you can also use OpenAI, DeepSeek, Moonshot, or a local Ollama / vLLM — any compatible service.

## App types & capabilities

| Type | Source | Notes |
|---|---|---|
| WeChat | Official Linux build downloaded at guest | QR sign-in, data stays in the app volume |
| QQ | Official Linux build downloaded at guest | Sign in with mobile QQ QR code |
| Chromium | Bundled in the image | Sign into web apps, cookies persist in the volume |
| Custom | You decide | Supply a launch command to bring any program into the cloud desktop; editable in the app menu "Launch command", effective on next start |

AI assist and notifications are available for chat apps only; browsers and custom apps are untouched. All extension config is stored per app — no cross-app leakage.

## Resource usage

| State | CPU | Memory |
|---|---|---|
| Single app idle (signed in, no viewer) | ~0.1–0.2 core | ~0.6 GiB |
| Single app active (someone operating) | ~0.5–1 core | ~1–1.5 GiB |
| Panel itself | negligible | ~0.12 GiB |

Memory is the main constraint: budget 1 vCPU + 1.5 GiB per app; 2 cores / 2 GiB runs one app lightly, 4 cores / 8 GiB runs 3–4.

## Data & backups

- **Panel data** (users, app metadata, AI config, password hashes): since 1.1.0 the primary store is **SQLite** (`/data/zhiwei.sqlite` — auto-imported from JSON on first SQLite boot, idempotent), and every write is **mirrored to JSON** (registry.json / scheduled tasks / reply history / style samples / login sessions / clipboard history) so rolling back to any older version still reads the latest data. Everything lives under `./zw-data` on the host. **Backing up the panel = backing up `./zw-data`** (including `zhiwei.sqlite` and `logs/`); `ZW_STORE=json` switches back to JSON as the primary store at any time.
  > Storage history: the pre-1.0 Node backend used SQLite (`./zw-data/zhiwei.sqlite`) as the primary store. The Rust backend standardised on JSON-only storage for a while; **since 1.1.0 the primary store is SQLite again** (business wiring + first-boot auto-import + JSON mirror writes). Node-era instances: a leftover same-name `zhiwei.sqlite` is automatically archived as `*.node-legacy-<timestamp>` (incompatible table schema), data is imported from the JSON files; only the registry domain (users / apps / AI config) carries over seamlessly.
- **Each app**: its own Docker named volume `zhiwei-data-<id>`, mounted at the app container's `/config`.
  - Deleting an app **keeps** its volume by default; creating a new app can reuse the old volume to inherit history; only an explicit "Purge" removes it.
  - Volumes need execute permission (WeChat runs from the volume); don't place them on `noexec` mounts.
  - **Chat backups**: System admin → app card → data volume → "Chat backup". Full (first run) + incremental (changed files only), downloadable (`.tar.gz`), restorable (overwrites current data, with confirmation), deletable. WeChat's message DB is encrypted, so a backup only restores into this panel environment (copying the DB across machine IDs won't decrypt).

## FAQ

| Symptom | What to do |
|---|---|
| New app fails / "failed to pull app image" | Usually the host can't reach the image registry (direct access to GHCR often fails from mainland China networks). Check `docker logs zhiwei-panel` first; the panel now **automatically falls back to any locally-present `zhiwei-wechat` image** (any mirror/tag) so you usually no longer need to rename it. See "Registry unreachable (offline / behind-the-firewall NAS)" below |
| Desktop stuck at "Connecting" | KasmVNC occasionally hangs; the panel detects and restarts the app (data kept); disable with `ZW_STUCK_HEAL=0` |
| Desktop won't open / 502, log says "not on the same Docker network" | Apps join the dedicated `zhiwei-instances` network by default; click "Restart" on the app card; for special networks set `ZW_DOCKER_NETWORK=<network>` in `.env` |
| Reverse-proxy login says "too many attempts" | The proxy must forward `X-Forwarded-For` (nginx: `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`) |
| Which clipboard did Ctrl+V paste? | If the local clipboard has new content after switching back, that's used; otherwise the app's copied content. HTTP LAN browsers can't sync clipboards — a browser limitation |
| Says "opened elsewhere" | One app is shown in one place at a time; the newest device takes over, and the old page can click "Continue here" |
| Signs out periodically | WeChat desktop sessions expire; normal — scan the QR code again |
| Office files won't open / stuck at "Opening document…" | Make sure the built-in editor is installed and enabled (file panel "Office edit" or System admin → Files); for public / reverse-proxy access, add your public hostname to `ZW_ALLOWED_HOSTS` (supports `*.example.com`) and **recreate** the panel container, then refresh the browser once to update the PWA cache |
| WeChat download / update fails | Tencent CDN occasionally fluctuates; retry — the script has primary/backup CDN fallback |
| Architecture unsupported | WeChat only ships x86_64 / arm64 |

Panel logs: `docker logs -f zhiwei-panel`; app logs: `docker logs -f zhiwei-app-<id>`, or export from the panel's System admin / app menu.

## Registry unreachable (offline / behind-the-firewall NAS)

Zhiwei is **self-hosted cloud desktop**: the panel (`zhiwei-panel`) and the app runtime image (`zhiwei-wechat`, shared by WeChat / QQ / Chromium) are pulled from GHCR by default. Direct access to `ghcr.io` often times out from mainland-China NAS networks, so a new app may fail with "failed to pull app image". **Since 1.0.0 (updated in place) the panel's fallback is relaxed**: after a pull fails it scans the host and, as long as any image whose repository name is `zhiwei-wechat` exists locally (GHCR prefix or exact tag not required), it picks one by priority — exact reference > same version > `latest` > highest version > any — and continues the create without you having to rename anything.

- **Make sure the panel itself is current** (latest is `1.2.1`): `docker pull ghcr.io/sunnymoremore/zhiwei-panel:1.2.1`, then `docker compose up -d` in your own deploy directory to recreate the panel.
- **Switch mirrors in Settings → Images & Network (1.2.1+)**: built-in free domestic mirrors (`ghcr.1ms.run` / `ghcr.sparkcr.cn` or custom), one-click reachability check, independent app image tag (`ZW_WECHAT_TAG`, no longer tied to the panel version), and an outbound proxy for version checks.
- **Get the app image by any means**: ① `docker pull ghcr.io/sunnymoremore/zhiwei-wechat:latest`; ② fetch the same image via a reachable mirror / accelerator; ③ `docker save` / `docker load` it from another machine. Once any local image named `zhiwei-wechat` exists, the panel can fall back to it.
- **For a guaranteed exact match (optional)**: `docker tag <your downloaded zhiwei-wechat image ID> ghcr.io/sunnymoremore/zhiwei-wechat:latest`, then "Retry create" on the app card.
- You can also set `ZW_WECHAT_IMAGE` (full reference incl. tag), `ZW_WECHAT_TAG`, or `ZW_IMAGE_PREFIX` in `.env` to point at a reachable source.
- If it's the **panel image itself** that can't be pulled, pre-seed `zhiwei-panel` the same way. On arm64 hosts make sure you fetched the arm64 variant.

## Forgot the admin password (offline recovery)

1. Edit `./zw-data/registry.json` (the panel's primary store) and add `"resetPassword": true` to the admin account;
2. `docker compose restart panel` (a real process restart is required — a no-op `up -d` won't work); the panel consumes the flag on boot;
3. The password resets to `PANEL_ADMIN_PASSWORD` (alias `ZW_PASSWORD`, default `wechat`) and the account is flagged for a mandatory change on next sign-in.

> A fresh install needs none of this: when the account table is empty the panel seeds the single
> system administrator from `PANEL_ADMIN_USER` / `PANEL_ADMIN_PASSWORD` (aliases `ZW_USER` /
> `ZW_PASSWORD`, defaults `admin` / `wechat`) on boot and logs a reminder to change it.

## Multi-architecture support

Both the panel image `zhiwei-panel` and the app image `zhiwei-wechat` (the desktop runtime shared by WeChat / QQ / Chromium / GitHub) are published for **linux/amd64 and linux/arm64**, each merged into its own version tag and `:latest` multi-arch manifest (app `1.0.1` currently; panel `1.2.1`). You **don't have to pick an architecture**: `docker pull` / `docker compose up -d` resolve the right layer for your CPU automatically, so just keep `:latest` (or panel `:1.2.1` and app `:1.0.1`) in `docker-compose.yml`. The two images version independently: pin `ZW_VERSION` and `ZW_WECHAT_TAG` separately for reproducible deployments.

| Device | Architecture | Usage |
|---|---|---|
| x86 machines (mainstream x86 NAS, servers, PCs) | linux/amd64 | just `docker compose up -d`; the amd64 layer is pulled |
| ARM machines (Raspberry Pi, Docker on Apple Silicon, ARM-model Synology / UGREEN NAS) | linux/arm64 | just `docker compose up -d`; the arm64 layer is pulled |

Check which variant your machine resolves to:

```bash
uname -m                                                                      # x86_64 → amd64; aarch64 → arm64
docker buildx imagetools inspect ghcr.io/sunnymoremore/zhiwei-panel:1.2.1     # lists both sub-manifests
```

- The desktop runtime is built on KasmVNC for both amd64 and arm64. Whether an app can be installed inside it also depends on that app shipping a matching Linux client (WeChat / QQ official Linux builds cover x86_64 and arm64; Chromium follows the base image on both).
- Other architectures (32-bit ARM, RISC-V, etc.) have no prebuilt image; build from source on the target machine (see "Development" and the relevant `Dockerfile`).

## Public access checklist

1. **Zero window interference**: this release has **physically removed every `xdotool windowclose` call site** — the panel cannot auto-close any window under any configuration; official-account/service-account pages, the main window and unnamed AppEx shells are yours to manage. `ZW_AUTOCLOSE_DOC` is kept only as a backward-compat placeholder and is inert. If a document preview blocks replies, the log says so; close it manually to resume.
2. **DNS-rebinding protection**: add your external hostname to `ZW_ALLOWED_HOSTS` (`.env`, comma-separated, supports `*.example.com`; use a wildcard for dynamic tunnel / relay hostnames), then `docker compose up -d` to **recreate** (not just restart) — without it the panel returns 400 (this also affects the built-in Office editor's static assets over public access);
3. The reverse proxy must forward WebSocket (remote desktops depend on it);
4. Forward `X-Forwarded-For` (login throttling counts by source).

## Hardening (optional)

The default deployment mounts the host's `/var/run/docker.sock` into the panel — a compromised panel is effectively host root. The `docker-compose.secure.yml` overlay adds two gates to that trust boundary:

- **API allowlist gateway**: a `socket-guard` service ([docker-socket-proxy](https://github.com/Tecnativa/docker-socket-proxy)) sits between the panel and the socket, allowing only the Docker API endpoints the panel actually needs (containers / images / volumes / networks / exec) and rejecting everything else; the panel reaches Docker through the proxy over an internal network, and the raw socket mount inside the panel container is replaced with `/dev/null`, cutting off direct access at the filesystem level.
- **Pinned image digests**: pins the app image to a specific digest to guard against dependency-chain poisoning (see comments in `docker-compose.secure.yml`).

Both gates are opt-in and don't change default behavior. The residual risk is worth stating plainly: the allowlist filters by endpoint, not request body, so it can't stop the panel from creating privileged containers — the trust boundary remains the panel process itself.

## Development

```bash
cd app/control-rs && cargo run   # backend (Rust/axum, needs Docker access)
cd app/ui && npm run dev      # frontend (proxied to the local backend)
npm run lint                       # Biome lint + format (same as CI)
npm test                           # server / web unit tests
```

Coding conventions, layout and release process: [CONTRIBUTING](CONTRIBUTING.md); changelog: [CHANGELOG](CHANGELOG.md).

## License & disclaimer

Released under [GPL-3.0-only](LICENSE): free to use, modify and redistribute, provided derivatives are also open-sourced under GPL-3.0-only.

**Disclaimer**: this project is for personal study, research and self-use productivity only. Do not use it for commercial marketing, account farming, harassment, or anything violating the WeChat / QQ terms of service or applicable law. You bear all consequences of using it; the authors are not responsible for account risk controls, data loss, etc. WeChat and QQ are trademarks of Tencent; this project has no affiliation or endorsement from Tencent.

## Acknowledgements

The early design of this project drew on community work such as [WechatOnCloud](https://github.com/Gloridust/WechatOnCloud), Qihe, and [Selkies / KasmVNC](https://github.com/kasmtech/KasmVNC) — many thanks to their authors. Zhiwei is an independent implementation, with no affiliation or endorsement from those projects.
