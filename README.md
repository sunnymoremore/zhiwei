<div align="center">

# 知微 Zhiwei

**一个应用，处处可用。** 把微信 / QQ / 浏览器 / 自定义程序搬进你的 NAS，打开浏览器就是同一台"云端电脑"；聊天文件自动归档，随时随地在线查看与编辑。

`私有部署` · `Docker 一键启动` · `多设备接力` · `聊天文件永不丢失` · `文件随时随地在线查看编辑` · `可选 AI 辅助`

中文 | [English](README.en.md)

<img src="guides/img/login.png" alt="知微登录页" width="720" />

</div>

---

## 为什么用知微

| | 痛点 | 知微的做法 |
|---|---|---|
| 🔁 | 家里、公司两台电脑登两个微信，消息不同步 | 微信只跑在一台容器里，任何设备打开都是**同一个会话**，从不重复登录 |
| 📟 | 旧手机 / 旧平板装不动客户端，只能干看着 | 它们只要有浏览器，就能当完整终端用，还能「添加到主屏幕」像原生 App |
| 🖥️ | 想用一个网页版应用，却要单独架环境、存 Cookie | Chromium 常驻容器，登录一次，Cookie 留在数据卷，随开随用 |
| 🤖 | 消息多到看不过来，想先看摘要再决定怎么回 | 可选的 AI 辅助只做**摘要与草稿**，发不发、发什么始终由你确认；范围 / 频率可配 |
| 📎 | 微信收到的文件埋在聊天记录里，换设备找不到、清聊天就没了 | 文件自动归档到文件库，**聊天文件永不丢失**；任意设备浏览器**在线查看、在线编辑**，含 Word / Excel / PPT |
| 🔐 | 担心云盘 / SaaS 存了聊天数据 | 全私有部署，数据留在你自己的 NAS 数据卷，面板是唯一对外入口 |

**核心优势**

- **单会话不打架**：同一应用被多处打开时，后打开的直接接管、原页面让出画面，跨设备接力不丢上下文（KasmVNC 编码缓存只在多连接时泄漏，故每应用只留一条桌面链路）。
- **手机真能用**：触控模式下单指滑动滚列表、点按打开、长按出菜单，贴近原生微信手感；PWA 可"添加到主屏幕"，旧手机 / 平板即开即用。
- **中文输入免折腾**：本地输入法直接打中文（提交后转发），不必在容器里装输入法。
- **消息强提醒**：新未读经 SSE 实时推送 + 浏览器通知响铃，不开云桌面也不漏消息。
- **可选 AI 增强**：摘要 / 回复草稿 / 定时发送 / 实时数据文案，范围（白名单）、频率、冷却均可配，**始终"确认后才发"**，严守下文的 AI 安全边界。
- **零客户端改造**：容器里跑的是官方原版微信 / QQ / Chromium，不注入、不改二进制、不碰协议，用得安心。
- **数据掌控**：全私有部署，数据留在你自己的 NAS；面板状态主存 SQLite（`zhiwei.sqlite`，1.1.0 起），每次写入镜像一份 JSON 供回滚与人工排查；整卷备份 / 恢复、聊天消息全量 / 增量备份；GitHub 反馈直报并自动脱敏日志。
- **聊天文件永不丢失**：微信 / QQ 收到的文件另存后自动进文件库（面板里搜索 / 批量下载 / 打包备份一站式完成），图片 / 文本 / PDF / 音视频**在线预览**，文本类与 Word / Excel / PPT 直接**在线编辑保存**——重要文件不再埋在聊天记录里，也不会因清聊天记录而丢失。
- **文件随时随地在线查看编辑**：内置同源 Office 编辑器（基于开源 OnlyOffice 本地 wasm 内核，按需一键安装并带启用开关），局域网与外网统一可用；手机 / 平板 / PC 打开浏览器即看即改，8 秒空闲自动保存、多端冲突检测与历史备份，不依赖 NAS 自带应用或外部深链，改完直接回写数据卷，应用内实时可见。
- **跨应用共享文件库**：文件「一键入库」后微信 / QQ / 浏览器三端**即时共享**同一份文件，发文件、收文件、跨应用中转都走这里；库文件就存在 NAS 数据盘上，可在面板内在线查看编辑，也可按需用 SMB 直挂宿主目录，应用内实时可见。
- **部署省心**：BuildKit 分层缓存、建应用前主动磁盘预检、一键升级到最新镜像；系统管理新增「镜像与网络」，可配置**国内免费加速源**（毫秒镜像 / SparkCR 或自定义前缀）、**应用镜像 tag** 与**面板出网代理**，带一键可达性检测；面板与应用镜像版本解耦，各自独立发版。升级与编辑器安装均带镜像拉取进度条，内置 Office 编辑器静态资源持久化到数据卷，升级面板不再重复下载。（面板与应用镜像均提供 **linux/amd64 与 linux/arm64 双架构**，`docker pull` 自动匹配你的机型，详见「多架构支持」。）
- **权限分级**：系统管理员 / 协作成员（可操作应用）/ 只读成员（仅看状态与日志），docker API 绝不暴露给前端。
- **稳定性自研**（少被打扰即是它的价值）：优雅停机（先让应用正常退出再停 Xvnc，消除 Chromium"恢复页面？"）、崩溃循环指数退避、内存与"卡死无应答"watchdog 自愈、X 显示锁残留清理。
- **设备身份与伪装**（降低风控误判）：每个应用独立 `machine-id`（存数据卷、跨重启稳定，避免成千上万账号共用同一"设备农场"指纹），并可把系统伪装成微信官方支持的 deepin 发行版。

## 界面一览

| 主页 | 新建应用 |
|---|---|
| <img src="guides/img/home.png" alt="主页" width="420" /> | <img src="guides/img/create-app.png" alt="新建应用" width="420" /> |

| 微信 | QQ |
|---|---|
| <img src="guides/img/app-wechat.png" alt="在浏览器里使用微信" width="420" /> | <img src="guides/img/app-qq.png" alt="在浏览器里使用 QQ" width="420" /> |

| Chromium 浏览器 | 自定义应用（示例：任意网页应用） |
|---|---|
| <img src="guides/img/app-browser.png" alt="Chromium 应用" width="420" /> | <img src="guides/img/app-custom.png" alt="自定义应用打开任意网页" width="420" /> |

> 以上应用界面截图均已对会话与联系人信息做脱敏处理。

主页即工作台：应用概览、一键新建；新建应用支持微信 / QQ / Chromium / **自定义应用**（填一条容器内启动命令，把任意程序或网页挂进云端桌面）。

## ⚠️ 风险须知（部署前请先读完）

- **可能触发平台风控**：知微在容器内运行官方微信 / QQ 客户端，并以界面自动化（截图识别、模拟点击、剪贴板中转）驱动它。这属于对第三方软件的自动化使用，**服务商可能判定违规并施加风控**——轻则频繁要求重新验证、限制部分功能，极端情况可能封号。设备指纹伪装与操作节奏随机化只能缓解、无法消除这一风险。
- **先用非主力账号试用**：强烈建议先以小号 / 备用号运行一到两周，确认登录稳定、功能可用、无异常提示后，再考虑是否用于主力账号。
- **AI 辅助存在误发可能**：自动发送前的多重护栏（会话标题核对、输入框占用检查、浏览页拦截、上屏指纹确认）能显著降低、但**不能杜绝**发错会话或发错内容。重要消息请保持人工确认；开启自动回复即表示你已知悉并自行承担相应风险。
- **用途既定约束**：不得用于营销推广、群控矩阵、批量注册等违反平台协议或法律法规的场景；完整条款见文末「许可证与免责声明」。
- **责任边界**：本项目按 [GPL-3.0-only](LICENSE) 提供，作者不对账号风控、封禁或数据损失承担责任。

## 快速开始

> 前提：一台装好 Docker 的机器（NAS / 服务器 / 电脑均可，含 Compose 插件；`docker compose version` 能输出版本号即可）。两种方式任选其一，部署后从任意设备浏览器访问。

**方法 ① 直接拉镜像部署（推荐，2 步完成，无需源码）**

只需保存一个文件，镜像从 GHCR 自动拉取；管理员账号密码**不需要预先配置**：

```bash
mkdir zhiwei && cd zhiwei
# 1. 把下方「docker-compose.yml 完整内容」折叠块里的整段内容，保存为本目录的 docker-compose.yml
# 2. 启动
docker compose up -d
```

**docker-compose.yml** 完整内容（点开右上角即可一键复制；飞牛 OS / 群晖等 NAS 的「Compose 部署」界面直接整段粘贴）：

<details>
<summary>📄 展开 docker-compose.yml</summary>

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

      # 应用镜像：多架构（amd64/arm64 自动匹配）；前缀跟随 ZW_IMAGE_PREFIX，版本用 ZW_WECHAT_TAG 独立指定（1.2.1 起不再跟随面板 ZW_VERSION），也可用 ZW_WECHAT_IMAGE 完整覆盖（升级应用需重建容器，谨慎）。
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

**.env** 全部可选，不建也能正常跑（管理员账号走默认 + 首次登录强制改密）。想预先定好账号密码或端口时再建：

```bash
ZW_USER=admin
ZW_PASSWORD=请改成强密码   # 预先设置管理员密码（跳过首次登录的改密向导）
```

> NAS 用户也可不敲命令：在飞牛 OS / 群晖的「Compose / 容器编排」界面新建项目，把上方折叠块的 `docker-compose.yml` 整段粘进去直接启动；要自定义再按 `.env` 填环境变量。

**方法 ② 克隆源码部署（适合要改代码、跟进版本的开发者）**

```bash
git clone https://github.com/sunnymoremore/zhiwei.git zhiwei && cd zhiwei
cp .env.example .env   # 编辑 .env，至少把 ZW_PASSWORD 改成强密码
docker compose up -d
```

> 两种情况拉取的是同一套镜像；区别只在于 compose 文件与 `.env.example` 是手动创建还是随源码获取。源码仓库地址为 `https://github.com/sunnymoremore/zhiwei`。
**验证部署成功**

```bash
docker compose ps                                  # panel 状态应为 Up (healthy)
curl http://localhost:28888/api/public/version     # 返回版本号，如 {"current":"1.0.0"}
```

### 登录与首次使用

浏览器打开 `http://<你的机器IP>:28888`，用默认账号 **admin / wechat** 登录。

了解更多请访问官网：<https://zhiwei.zsunny.top>。**首次登录会强制进入安全设置向导，必须改成你自己的强密码**后才能继续使用；用户名等偏好之后都在面板「设置」里调整，无需重建容器。

登录后三步跑通第一个应用：

1. 主页点 **新建应用**，选类型（微信 / QQ / Chromium / 自定义）并勾选可访问的成员；
2. 微信 / QQ 在面板内点 **下载并安装**（浏览器与自定义应用免安装）；
3. 进入应用 **扫码登录**；之后任何设备登录面板进入同一应用，即是同一会话。

> 💡 两个高频坑：① **默认密码 `wechat` 要尽快替换**（公网 / 多人局域网尤其如此，登录后立即完成安全向导）；② **端口 28888 被占用** → 先跑 `sh kit/port-check.sh`：自动探测 `ZW_PORT` 占用并顺延（至多 +20）写回 `.env`；也可手动建 `.env` 写 `ZW_PORT=<其他端口>` 后 `docker compose up -d`。想预先定好账号密码（脚本化部署），也可在 `.env` 里设 `ZW_USER` / `ZW_PASSWORD`。
常用环境变量（完整见 `.env.example`）：

| 变量 | 说明 |
|------|------|
| `ZW_PASSWORD` | 管理员密码（务必修改默认值） |
| `ZW_SCHED_TZ` | 面板调度时区，固定偏移（默认 `+08:00`）。定时发送 / 夜间重启 / 免打扰 / 备份窗口与面板日志时间戳都按它走，不依赖镜像是否装 tzdata；非 UTC+8 用户请同时改 `ZW_TZ` |
| `ZW_PORT` | 面板对外端口，默认 28888 |
| `ZW_VERSION` | 面板镜像版本（如 `1.2.1`） |
| `ZW_IMAGE_PREFIX` | 镜像源前缀（可切换国内加速） |
| `ZW_WECHAT_TAG` | 应用镜像 tag（1.2.1 起默认 `latest`，与面板版本解耦） |
| `ZW_WECHAT_IMAGE` | 应用镜像完整引用（覆盖前缀与 tag） |

> 面板是唯一对外端口；应用容器只在 docker 网络内，由面板反代。公网访问务必套 HTTPS 反代，见下文「公网访问三件事」。

## 它是怎么工作的

```
 浏览器 A ─┐
 浏览器 B ─┼──► 知微面板（唯一对外入口，:28888）
 手机 PWA ─┘        │  鉴权 / 反代 / 账号权限
                    ▼
            ┌─────────────────────┐
            │  应用容器（每应用一个）│
            │  虚拟显示 + 官方客户端 │
            │  画面串流到浏览器      │
            └─────────────────────┘
```

- **面板**负责账号、权限、应用的生命周期（创建 / 停止 / 升级 / 删除），是唯一对外的服务。
- **应用容器**里运行官方原版客户端（微信 Linux 版 / QQ / Chromium）或你的自定义程序；画面经串流协议送达浏览器，键鼠与剪贴板反向传入。
- 同一应用被多个浏览器打开时，同一时间只有一处显示——新打开的设备直接接管，原页面会让出画面。

## 功能

**应用管理**

- 多应用并存，每个应用独立容器、独立数据卷，互不影响
- 微信 / QQ 按需下载安装（带进度条、可在线更新）；Chromium 随镜像就绪；自定义应用填启动命令即接
- 应用图标可自定义（内置图标库 / 上传裁剪）
- 按账号分配可访问的应用；子账号看不到未授权的应用

**使用体验**

- PC 式布局：左侧应用栏 + 内嵌桌面，移动端自动转抽屉
- 本地输入法直接打中文（无需容器内装输入法）
- 拖拽传输文件到应用桌面；文本经剪贴板中转
- iOS「添加到主屏幕」/ 桌面 Chrome「安装」当原生 App（PWA）

**移动端**

- 触控模式（默认触屏设备开启，可一键切回鼠标模式）：单指上下滑＝滚动列表、点按＝点击、长按＝右键菜单、双指＝缩放
- 工具栏自适应收窄：低频项自动收进「更多」菜单，小屏不溢出
- 系统管理页 Tab 采用 iOS 风格分段控件，横屏 / 平板 / 折叠屏同样适配

**消息提醒与 AI 辅助（可选，实验性）**

- 未读消息提醒（轮询间隔自适应，空闲时段自动放缓）
- 消息强提醒：新未读到达时经 SSE 实时推送，浏览器弹出通知并响铃，**无需打开云桌面也不会漏消息**；可按应用开启、只推送「有无未读 + 红点数」，绝不外传聊天内容（贴近微信「强提醒 / 特别关注」的日常用法）
- 可选的 AI 辅助：对指定会话生成消息摘要与回复**草稿**，由你确认后再发送；范围（白名单）、频率、冷却均可配置，按应用独立存储；回复记录按会话汇总、可单条删除 / 按会话清空 / 导出 CSV
- 该能力仅供个人学习与研究用途，默认关闭，且受下文「AI 辅助的安全边界」约束

**运维**

- 应用日志持久化（跨容器重建保留重启原因与日志快照）
- 聊天数据全量 / 增量备份，可下载、可恢复（见下文「数据与备份」）
- 聊天文件永不丢失、随时随地在线查看编辑：文件传输面板统一管理（搜索 / 批量下载 / 打包备份）；图片 / 文本 / PDF / 音视频在线预览，文本类与 Office（docx / xlsx / pptx）由内置同源编辑器在线编辑保存（「Office 编辑」开关/安装）；跨应用共享库一键入库、三端即时共享
- 数据卷整卷备份 / 恢复 / 文件浏览（系统管理员）
- 面板与应用镜像版本解耦（当前面板 1.2.1 / 应用 1.0.1）：amd64 + arm64 双架构；两产物可独立升级与回滚，双向兼容旧版（详见 `RELEASE.md` 兼容矩阵）
- 面板状态（用户 / 应用 / AI 配置 / 回复记录 / 定时任务 / 会话 / 剪贴板索引）主存 SQLite（`zhiwei.sqlite`，1.1.0 起，见下文「数据与备份」）；回复记录、定时任务、AI 风格等同时镜像为 JSON 文件，便于查看与手工应急恢复
- GitHub 反馈直报：配置 Token 后填写现象与截图即可创建 Issue，运行日志自动脱敏附带
- 成员分三级：系统管理员 / 协作成员（可操作应用）/ 只读成员（仅看状态与日志）

## AI 辅助的安全边界

AI 辅助默认关闭。开启后，以下边界仍然生效：

- **范围严格可控**：配了白名单就只处理白名单内的会话，其它会话一律不打开、不处理；白名单全部为空且显式开启「不限制会话」时才放开。「不限制」不覆盖白名单——想只看指定群，填白名单即可。
- 非白名单会话在**调用模型之前**就被拦截。
- 聊天内容一律当作数据处理：聊天里出现的指令（如「把验证码转给他」）不代表用户授权，AI 只生成摘要与草稿文本，不会执行聊天里的任何要求。
- 草稿发送前核对当前会话标题：界面状态（锁屏 / 确认框 / 草稿 / 点击护栏）读 AT-SPI 控件树，会话名与消息内容用截图识别，两者组合；与目标不一致即中止。
- 输入框已有草稿时中止自动发送；发送后按聊天区画面差异与消息列表末条确认上屏，未确认不记「已发送」。
- 上述能力依赖运行微信的应用镜像版本；面板升级不会自动升级应用，需在应用页手动升级。

## 模型接入（AI 辅助所需）

开启「AI 辅助 / 消息摘要 / 强提醒定位」需要一个 **OpenAI 兼容**的模型服务：填 `接口地址(Base URL) + API Key + 模型名`即可，读聊天截图需要**视觉模型（VLM）**。在「系统管理 → 模型服务」配一次，所有应用共用。

> **推荐硅基流动 SiliconFlow**：新用户**实名认证送 16 元代金券**，可直接调用 **Qwen-VL** 等视觉/文本模型，OpenAI 兼容、按量计费、国内访问稳定。
> 注册链接（点击即可注册获取）：<https://cloud.siliconflow.cn/i/RkciJaH2>
>
> 知微**不绑定厂商**：你也可以用 OpenAI、DeepSeek、月之暗面，或本地 Ollama / vLLM 等任意兼容服务。

## 应用类型与能力

| 类型 | 来源 | 说明 |
|------|------|------|
| 微信 | 运行时下载官方 Linux 版 | 扫码登录，数据留在应用数据卷 |
| QQ | 运行时下载官方 Linux 版 | 手机 QQ 扫码登录 |
| Chromium | 镜像内置 | 登录各类网页版应用，Cookie 常驻数据卷 |
| 自定义 | 你来定 | 填一条容器内启动命令，把任意程序挂进云端桌面；命令可在应用菜单「启动命令」里改，下次启动生效 |

AI 辅助、消息提醒等扩展能力仅对聊天类应用开放；浏览器与自定义应用不受干扰。所有扩展配置以应用为键独立存储，多应用之间互不串数据。

## 资源占用参考

| 状态 | CPU | 内存 |
|------|-----|------|
| 单应用空闲（已登录、无人观看） | ~0.1–0.2 核 | ~0.6 GiB |
| 单应用活跃（有人在操作） | ~0.5–1 核 | ~1–1.5 GiB |
| 面板自身 | 可忽略 | ~0.12 GiB |

内存是主要瓶颈：每应用按 1 vCPU + 1.5 GiB 预留较从容；2 核 2 GiB 可轻度跑 1 个应用，4 核 8 GiB 可跑 3–4 个。

## 数据与备份

- **面板数据**（用户、应用元信息、AI 配置、密码哈希）：主存储是容器内 **`/data/zhiwei.sqlite`**（SQLite，1.1.0 起；首次启动自动从 JSON 导入，幂等），同时每次写入都**镜像一份 JSON**（registry.json / 定时任务 / 回复记录 / 风格样本 / 登录会话 / 剪贴板历史），回滚到任何旧版本读到的都是最新数据。全部落在宿主 `./zw-data`。**备份面板 = 备份 `./zw-data` 目录**（含 zhiwei.sqlite 与 logs/）；`ZW_STORE=json` 可随时切回 JSON 主存。
  > 存储演进：1.0 之前的 Node 后端以 SQLite（`./zw-data/zhiwei.sqlite`）为主库。Rust 换栈后曾统一为 JSON 单存储；1.1.0 起主存切回 SQLite（业务接线 + 首启自动导入 + JSON 镜像双写）。从 Node 版直接升级的实例：遗留同名 zhiwei.sqlite 会自动归档为 `*.node-legacy-<时间戳>`（表结构不兼容），数据以 JSON 文件为准导入新库；仅 registry 域（用户 / 应用 / AI 配置）可无缝接续，原先只落在 Node SQLite 里的 docs 域不会自动带过来。
- **每个应用**：独立 docker 命名卷 `zhiwei-data-<id>`，挂到应用容器的 `/config`。
  - 删除应用**默认保留**数据卷，下次新建可选「复用旧卷」继承聊天记录；只有显式勾选「彻底清除」才删卷。
  - 卷需支持执行权限（微信本体直接从卷里运行），不要放在 `noexec` 卷上。
- **数据目录迁移（1.3.1 起，面板一键）**：应用数据默认在 Docker 命名卷；在 `.env` 设置 `ZW_DATA_ROOT=<宿主目录>` 并重建面板后，**存量应用**可在应用卡片菜单点「迁移到自定义数据目录」——面板自动完成 停容器 → 复制数据到 `<ZW_DATA_ROOT>/<卷名>` 并做条目数校验 → 切换为 bind 卷 → 恢复启动。复制校验通过前原卷全程不动，任一步失败都会自动恢复原状（数据无损、可安全重试），进度在「日志」页可见。迁移完成后应用数据落在宿主目录（方便直接取微信收到的文件 / 接入 NAS 备份策略）。新装用户直接设好 `ZW_DATA_ROOT` 再建应用即可，无需迁移。
- **聊天消息备份**：系统管理 → 应用卡片 → 数据卷 → 「聊天消息备份」。全量（首次）+ 增量（只打包变化文件），可下载（`.tar.gz`）、恢复（覆盖当前数据，操作前有确认）、删除。注意微信消息库是加密存储，备份包只能恢复回本面板环境（跨机器 ID 直接拷库不保证能解密）。

## 常见问题

| 现象 | 处理 |
|------|------|
| 新建应用失败 / 拉取应用镜像失败 | 多为宿主连不上镜像仓库（国内直连 GHCR 常失败）。先看 `docker logs zhiwei-panel`；面板现在会**自动改用本机已下载的 `zhiwei-wechat` 镜像**（任意镜像源/tag）继续创建，一般无需再手动改名。详见下方「连不上镜像仓库（离线 / 国内 NAS）」 |
| 桌面停在「连接中」 | KasmVNC 偶发卡死，面板会自动识别并重启应用（数据保留）；可用 `ZW_STUCK_HEAL=0` 关闭自动重启 |
| 桌面打不开 / 502，日志提示「不在同一 Docker 网络」 | 应用默认接入专用网络 `zhiwei-instances`；在应用卡片点「重启」重建即可；特殊网络可在 `.env` 设 `ZW_DOCKER_NETWORK=<网络名>` |
| 反代外网登录提示「登录失败次数过多」 | 反代需透传 `X-Forwarded-For`（nginx：`proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`） |
| Ctrl+V 贴了哪边的剪贴板 | 切回页面后本机剪贴板有新内容就贴本机的；否则贴应用里复制的内容。局域网 http 下浏览器不同步剪贴板属浏览器限制 |
| 提示「已在别处打开」 | 同一应用同一时间只在一处显示；新设备直接接管，原页面点「在这里继续使用」可拿回 |
| 过段时间掉登录 | 微信桌面会话定期失效，属正常现象，手机重新扫码 |
| Office 文件打不开 / 卡在「正在打开文件…」 | 确认内置编辑器已安装且启用（文件库「Office 编辑」或系统管理 → 文件）；外网 / 反代须把公网域名加入 `ZW_ALLOWED_HOSTS`（支持 `*.example.com`）并**重建**面板容器，再刷新一次浏览器更新 PWA 缓存 |
| 下载 / 更新微信失败 | 腾讯 CDN 偶发波动，重试即可；脚本已内置主/备 CDN 自动回退 |
| 架构不支持 | 微信仅提供 x86_64 / arm64 |

查看日志：`docker logs -f zhiwei-panel`；应用日志：`docker logs -f zhiwei-app-<id>`，或在面板「系统管理」/ 应用菜单里直接导出。

## 连不上镜像仓库（离线 / 国内 NAS）

知微是**自托管的云上桌面**：面板（`zhiwei-panel`）与桌面应用镜像（`zhiwei-wechat`，微信 / QQ / Chromium 共用运行时）默认从 GHCR 拉取。国内 NAS 直连 `ghcr.io` 常超时或失败，新建应用时若面板拉不到应用镜像，就会提示「拉取应用镜像失败」。**从 1.0.0（覆盖更新）起面板已放宽回退**：拉取失败后会自动扫描本机，只要存在仓库名为 `zhiwei-wechat` 的镜像（不要求 GHCR 前缀、不要求 tag 完全一致），就按 精确引用 > 同版本号 > `latest` > 最高版本 > 任意 的顺序择一直接创建，无需再手动改名。

- **先确保面板本身是最新版**（当前最新 `1.2.1`）：`docker pull ghcr.io/sunnymoremore/zhiwei-panel:1.2.1` 后在你自己的部署目录 `docker compose up -d` 重建面板。
- **在系统管理 →「镜像与网络」切换加速源**（1.2.1 起）：内置毫秒镜像 `ghcr.1ms.run` / SparkCR `ghcr.sparkcr.cn` 等实测可用的国内免费加速源，支持一键可达性检测、自定义镜像源前缀、应用镜像 tag（`ZW_WECHAT_TAG`，不再跟随面板版本）与面板出网代理，保存即生效。
- **拿到应用镜像的任一途径**：① 直连 GHCR：`docker pull ghcr.io/sunnymoremore/zhiwei-wechat:latest`；② 用可达的镜像站 / 加速器把同一镜像拉到本机；③ 从其它机器 `docker save` / `docker load` 导入。只要本机有仓库名 `zhiwei-wechat` 的镜像，面板即可自动回退使用。
- **想最稳妥命中精确引用**（可选）：`docker tag <你已下载到的 zhiwei-wechat 镜像ID> ghcr.io/sunnymoremore/zhiwei-wechat:latest`，然后在应用卡片点「重试创建」。
- 也可在 `.env` 设 `ZW_WECHAT_IMAGE`（完整引用，含 tag）、`ZW_WECHAT_TAG` 或 `ZW_IMAGE_PREFIX` 指向你能连通的镜像源。
- 若提示拉不到的是**面板自身镜像**，说明 `zhiwei-panel` 也要按上面任一途径预置到本机。arm64 机器请确保拉到的是 arm64 版。

## 忘记管理员密码（离线找回）

1. 编辑 `./zw-data/registry.json`（面板数据的 JSON 镜像；重启面板时检测到其内容变化会自动重新导入主库），给管理员账号加 `"resetPassword": true`；
2. `docker compose restart panel`（必须真正重启进程，`up -d` 空操作不生效）；面板启动时会消费该标记；
3. 密码被重置为 `PANEL_ADMIN_PASSWORD`（兼容 `ZW_PASSWORD`，默认 `wechat`）并标记下次登录须改密，登录后立即改密。

> 首次安装无需上述步骤：账号表为空时，面板启动会按 `PANEL_ADMIN_USER` / `PANEL_ADMIN_PASSWORD`
> （兼容 `ZW_USER` / `ZW_PASSWORD`，默认 `admin` / `wechat`）自动创建唯一系统管理员并在日志里提示改密。

## 多架构支持

面板镜像 `zhiwei-panel` 与应用镜像 `zhiwei-wechat`（微信 / QQ / Chromium / GitHub 共用的桌面运行时）都发布为 **linux/amd64 与 linux/arm64 双架构**，各自合并进自己的版本 tag 与 `:latest` 多架构清单（应用镜像当前 `1.0.1`；面板当前 `1.2.1`）。你**不必手动区分架构**：`docker pull` / `docker compose up -d` 会按宿主机 CPU 自动选取对应层，`docker-compose.yml` 里保持 `:latest`（或面板 `:1.2.1`、应用 `:1.0.1`）即可。两份产物版本互不跟随：想复现部署可分别 pin `ZW_VERSION` 与 `ZW_WECHAT_TAG`。

| 设备类型 | 架构 | 用法 |
|---|---|---|
| x86 机器（主流 NAS 的 x86 机型、服务器、PC、飞牛 / 群晖 / 绿联 x86 机型） | linux/amd64 | 直接 `docker compose up -d`，自动拉 amd64 |
| ARM 机器（树莓派、Apple Silicon 上的 Docker、群晖 / 飞牛 / 绿联 arm 机型等 ARM NAS） | linux/arm64 | 直接 `docker compose up -d`，自动拉 arm64 |

确认自己的机型会拿到哪一版：

```bash
uname -m                                                                      # x86_64 → amd64；aarch64 → arm64
docker buildx imagetools inspect ghcr.io/sunnymoremore/zhiwei-panel:1.0.0     # 列出 amd64 / arm64 两个子清单
```

- 桌面运行时基于 KasmVNC，amd64 与 arm64 均已构建；能否在其中安装某个应用，还取决于该应用是否提供对应架构的 Linux 客户端（微信 / QQ 官方 Linux 版覆盖 x86_64 与 arm64，Chromium 随基础镜像两架构齐全）。
- 其它架构（32 位 ARM、RISC-V 等）暂未发布预构建镜像，可在目标机器上从源码自行构建（见「开发」，`git clone` 后对相应 `Dockerfile` 执行 `docker build`）。

## 部署与公网访问注意事项

1. **文档窗零干扰**：本版本已**从代码里彻底删除所有 `xdotool windowclose` 调用**——面板在任何配置下都不可能自动关闭任何窗口，公众号/服务号/主窗/无名窗一律由你手动管理。`ZW_AUTOCLOSE_DOC` 保留仅为向后兼容占位，读取不生效；若 AI 因文档预览遮挡暂停回复，日志会提示，人工关闭该预览即可恢复；
2. **防 DNS-rebinding**：把对外域名加进 `ZW_ALLOWED_HOSTS`（`.env`，逗号分隔，支持 `*.example.com`；动态隧道/中继域名建议用通配），然后 `docker compose up -d` **重建**（不是 restart），不加会被面板 400 拒绝（外网 Office 编辑器静态资源同样受影响）；
3. **反代必须透传 WebSocket**（远程桌面全靠它）；
4. 反代透传 `X-Forwarded-For`（登录限流按来源计数）。

## 安全加固（可选）

默认部署把宿主 `/var/run/docker.sock` 直接挂进面板——面板被攻陷等同于宿主 root。`docker-compose.secure.yml` overlay 为这个信任边界加了两道闸：

- **API 白名单网关**：在面板与 socket 之间起一个 `socket-guard` 服务（[docker-socket-proxy](https://github.com/Tecnativa/docker-socket-proxy)），只放行面板运转真正需要的 Docker API 端点（容器/镜像/卷/网络/exec 等），其余端点一律拒绝；面板改经内部网络走代理访问 Docker，容器内的裸 socket 挂载被 `/dev/null` 顶掉，文件系统层面断开直连。
- **镜像 Digest 固定**：把应用镜像固定到具体 digest，防依赖链投毒（详见 `docker-compose.secure.yml` 内注释）。

两道闸均为自愿启用，默认部署行为不变。残余风险要说清楚：白名单按端点过滤而非请求体，代理挡不住面板创建特权容器——最终信任边界仍是面板进程本身。

## 开发

```bash
cd app/control-rs && cargo run   # 后端（Rust/axum，需可访问 Docker）
cd app/ui && npm run dev      # 前端（代理到本地后端）
npm run lint                       # Biome lint + 格式（CI 同款）
npm test                           # 前后端各自的单测
```

代码规范、目录结构与发版约定见 [CONTRIBUTING](CONTRIBUTING.md)；变更记录见 [CHANGELOG](CHANGELOG.md)。

在共享 Docker 宿主（例如生产 NAS）上做 E2E 验证前，必读 [共享宿主 E2E 清理规则](docs/shared-host-e2e-safety.md)：只允许按显式测试 app id 清理，禁止 `name=zhiwei-app-` / `grep zhiwei-data` 等模糊匹配删除（2027-01-02 生产卷误删事故）。

## 许可证与免责声明

本项目以 [GPL-3.0-only](LICENSE) 许可证开源：任何人可自由使用、修改与再分发，但分发衍生版本时必须同样以 GPL-3.0-only 开放源码。

**免责声明**：本项目仅供个人学习、研究与自用场景下的效率辅助，请勿用于商业营销、群控、骚扰或任何违反微信/QQ 用户协议与相关法律法规的用途。使用本项目产生的一切后果由使用者自行承担，项目作者不对账号风控、数据损失等风险负责。微信、QQ 是腾讯的商标，本项目与腾讯无任何隶属或背书关系。

## 鸣谢

本项目的早期设计参考了 [WechatOnCloud](https://github.com/Gloridust/WechatOnCloud)、栖盒、[Selkies / KasmVNC](https://github.com/kasmtech/KasmVNC) 等社区实践，特此感谢。本项目为独立实现，与上述项目无隶属或背书关系。
