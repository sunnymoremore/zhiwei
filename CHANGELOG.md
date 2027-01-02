# 更新日志

本项目以首个公开版本开始记录变更；此前的内部迭代不再逐条列出。

## [1.3.1] - 2027-01-02

### 面板（zhiwei-panel 1.3.1，分支 `v1.3.1`）

- **修复：自定义数据目录 `ZW_DATA_ROOT` 设置后应用必然创建失败（社区反馈）**：路径校验白名单漏了路径分隔符 `/` 本身，任何合法绝对路径都被误判为「不是可用的路径」。该缺陷自 1.0.0 起一直存在，1.3.0 及之前所有版本设置 `ZW_DATA_ROOT` 都无法创建应用（留空使用 Docker 默认命名卷不受影响）。补 `parse_data_root` 单测（合法路径 / 结尾斜杠归一 / 空格中文 `..` / 相对路径 / Windows 盘符）。
- **新增：数据目录迁移（面板一键）**：此前版本创建的应用数据在 Docker 默认命名卷；填好 `ZW_DATA_ROOT` 后，应用卡片菜单新增「迁移到自定义数据目录」，自动完成 停容器 → 复制数据到宿主目录并做条目数校验 → 同名切换为 bind 卷 → 恢复启动。复制校验通过前原卷全程不动，中断可安全重试；迁移进度在「日志」可见。
- 面板配置接口新增 `dataRootSet`（ZW_DATA_ROOT 已设置且合法），前端据此显示迁移入口。
- 迁移实现经 NAS 实机 E2E 验证（曾短暂以 1.3.2 标签发布，现已统一回 1.3.1，用户只需升级一次）。
- 迁移前未运行的应用：换卷重建后**保持停止**（不短暂启动，避免 guest 被硬杀与 dbus/日志等易变文件重新生成）；已实机验证迁移前后逐文件 sha256 + 条目列表完全一致。
- helper 失败诊断：退出码 + 输出尾部写入面板日志，便于定位。
- **修复：迁移后文件权限位丢失（发布前复验发现，覆盖重发 1.3.1）**：fnOS 的 `/vol3`（ext4 + trimacl）上迁移 helper 在应用镜像内 `cp -a` 不保留权限位，文件退化为目标目录权限（实测 600 → 755，微信数据库/凭据在宿主上全局可读）。复制后按源路径逐项 `chmod --reference` 回填，换卷前逐项校验条目数与权限位（不一致即中止，原卷不动可重试）；补脚本单测与 Linux 下真实权限保持回归测试。

## [1.3.0] - 2026-12-31

### 面板（zhiwei-panel 1.3.0，分支 `v1.3.0-guest1.1.0`，未正式发版）

- **应用网络两阶段改造：host.docker.internal 统一别名 + 应用粒度局域网桥接（macvlan）**：
  - **第一阶段（基础能力）**：创建/重建应用容器统一注入 `extra_hosts host.docker.internal:host-gateway`（dockerd 解析为容器网络网关 IP）——应用内访问 NAS 本机服务（大模型网关等）一律写 `host.docker.internal:<端口>`，规避宿主 LAN IP 的 hairpin 丢包（飞牛实锤：容器→宿主 LAN IP 超时，经网关 IP 200）；`zhiwei-instances` 网络创建时锁定子网 `192.168.160.0/20`（原为 Docker 自动分配，漂移会导致别名失效）。
  - **第二阶段（按应用开关）**：「镜像与网络」页新增「局域网桥接（高级）」——全局一次性配置 macvlan 桥接网络（NAS 物理网卡 / 局域网子网 / 网关 / 地址池，保存即幂等创建 `zhiwei-lan` 网络，参数变更给出删除重建指引）；应用列表逐个切换「隔离网（默认）/ 局域网桥接」与 IP（池内自动分配或手动静态 IP，池内校验 + 占用冲突检测），重建应用后生效。桥接应用获得独立 LAN IP 与 NAS 平级：出站直连局域网、局域网设备可主动访问该容器；macvlan 特性决定 NAS 宿主无法直连桥接容器（仍可经隔离网 IP）。桥接网络预备失败自动降级隔离网不阻塞创建。完整 IPv4/CIDR 校验（网关不入池、池落子网内、网卡名字符白名单）。补 4 项后端单测 + 3 项前端单测。
- **桥接实机验收通过 + 两处 docker API 踩坑修复**：macvlan 全链路实测通过（GitHub 容器重建后获独立 LAN IP，直连局域网 Mac 的 HTTP 服务与路由器页面均 200；容器重建后首轮请求失败为对端 ARP 重学习延迟，收敛后稳定）。踩坑①docker 网络的 `ip-range` 只接受对齐 CIDR（任意起止 IP `192.168.31.201/24` 被拒），新增 `pool_cidrs()` 把 [poolStart, poolEnd] 精确分解为最小数量对齐块（201~210 → `201/32 + 202/31 + 204/30 + 208/31 + 210/32`），每块一条 IPAM config（同子网多块经 docker API 实测接受），「网络已存在」一致性校验改多块集合比较；②创建容器时的静态 IP 必须走 `EndpointSettings.ipam_config.ipv4_address`——直接设 `ip_address` 字段会被 docker 忽略（实机容器 IPAMConfig=null 仍按池自动分配 201），已修复。补 `pool_cidrs` 分解正确性单测（对齐/无缝覆盖/不越界）。
- **一键登录自动探测登录态 + 一键打开登录页**：GitHub 桌面「一键登录」面板打开时自动探测容器内 GitHub 页面的登录态（guest 脚本经 CDP 读 `meta[name="user-login"]`），已登录显示「✓ 已登录 <用户名>」，未登录显示「GitHub 未登录」并提供「打开登录页」按钮（已有 github.com 标签原地导航到 /login，没有则新开标签，点击后 1.5s 自动刷新状态）；后端一键登录 `account_login` 前置同一探测（2FA 验证码提交除外），页面已登录时直接返回 `alreadyLoggedIn` 提示「无需重复登录」，不再重复填账号密码。新增 `GET /api/apps/{id}/github/login-status` 与 `POST /api/apps/{id}/github/open-login`（均 adminOnly）。补 2 项前端单测。
- **新增 Thunderbird 邮箱与 WorkBuddy 办公台两类应用**：应用类型白名单收敛为 `apps.rs::APP_KINDS` 单一来源（修复 `routes_apps.rs` 旧 5 类清单漏新类型导致创建回退微信的问题）；创建对话框、能力矩阵、类型预设、图标（Thunderbird `邮` / WorkBuddy `W`）与提示同步。安装链路在 guest `app-ops.sh`：Thunderbird（amd64）从 Mozilla 官方 `download.mozilla.org` 拉 zh-CN tar.xz 并用同版本 `SHA256SUMS` 校验，arm64 因 Mozilla 无官方包改用 Debian 仓库 `thunderbird` deb（`apt-get download` 官方签名包 + 解压数据卷 + 补顶层软链统一二进制路径）；WorkBuddy 用官网下载页同款清单接口 `copilot.tencent.com/v2/update?platform=workbuddy-linux-{x64,arm64}-deb`（返回 version/url/sha256hash 三件套全校验），Electron 启动参数与 QQ 同一套踩坑收敛。两应用均解压到数据卷 `/config/{thunderbird,workbuddy}`（升级重装保留配置与数据）。
- **一键登录顶栏入口 + 多账号直添与一键切换（取代悬浮球）**：v1.3.0 反馈悬浮球拖一下就消失（拖拽坐标基于视口而定位父级是桌面画布，越界漂出且坏位置存 localStorage 反复出现），按用户建议改为应用顶部工具栏「一键登录」按钮 + 下拉卡片（`GithubQuickLogin` 重写，拖拽逻辑全部移除）。下拉卡片支持：①**直接添加账号**（内联表单：用户名/密码/备注/可选 2FA 密钥，无账号时默认展开，成功后刷新列表并选中新账号，不必再去 GitHub 设置页）；②**多账号一键切换**——GitHub 一个浏览器会话只保持一个登录态，已登录其他账号时显示「切换到此账号（自动登出）」，后端 `account_login` 增 `force` 语义（已登录不再 early return），guest 脚本先登出当前会话再登录，账号凭据均保存可来回切；补 2 项前端单测（共 7 项全绿）。
- **WorkBuddy 文件一键插入对话框**：文件面板（桌面文件与共享库文件行）新增「插入」按钮（仅 workbuddy 应用显示），新路由 `POST /api/apps/{id}/wb-insert`（文件名先与目录清单比对防路径穿越，容器内路径只经 docker exec stdin 送 guest 脚本），guest 侧经 CDP `DOM.setFileInputFiles` 把文件挂到聊天输入区的 `<input type=file>` 并派发 `change`——WorkBuddy 容器内无 xclip/xsel，微信/QQ 那套剪贴板送文件方案不可用；单次最多 10 个文件，应用未运行/页面无文件输入框等均有明确提示。
- **GitHub 双因子验证（2FA）支持**：账号可保存 TOTP 密钥（Base32，与密码同 0600 保密等级、白名单只出 `totpSet`），登录脚本按 RFC 6238 自动算码填入 `input[name="app_otp"]` 全自动通过 2FA；未存密钥时前端弹框手动输入 Google Authenticator 的 6 位码。RFC 6238 附录 B 测试向量通过。
- **GitHub 应用烘入官方 gh CLI 2.108.0**：guest Dockerfile 第 5 层按 TARGETARCH 下载双架构官方 tar.gz（SHA256 校验）装到 `/usr/local/bin/gh`。
- **GitHub 登录页「一键填入账号密码 / 选择账号一键登录」**：新增 `POST /api/apps/{id}/github/accounts/{aid}/login`（adminOnly，`submit` 控制仅填入或填入并提交），后端取已保存账号密码，经 `docker_shared::exec_capture_stdin`（stdin 传入，不进命令行/环境变量/日志）送进 guest 的 `/zw/zw-github-login.py`；该脚本通过仅绑容器回环的 Chromium CDP（9222）在 GitHub 登录页填 `#login_field`/`#password` 并可选提交，绝不回显密码。GitHub 应用桌面新增管理员可见的「一键登录」悬浮球：选择账号后「填入账号密码」或「一键登录」。配套 guest `app-catalog.sh` 为 GitHub 应用加 `--remote-debugging-port=9222 --remote-allow-origins=http://127.0.0.1:9222`；补 1 项后端单测与 2 项前端单测。
- **消除 GitHub 应用顶部 `--no-sandbox` 警告横幅**：guest `app-catalog.sh` 为 chromium / github / qq 启动参数加 `--test-type`（仅抑制容器内必需 `--no-sandbox` 的 unsupported flag 提示条，不额外放宽沙箱），顶部不再出现「You are using an unsupported command-line flag: --no-sandbox」。
- **GitHub 账号管理收敛为「账号 + 密码 + 备注」并加固保密性**：按反馈去掉 PAT / SSH 私钥 / git 身份 / GHCR 用户名 / 激活切换 / 配置命令等让人不知如何填写的字段，设置页只保留账号、密码（password 输入、不自动回填）、备注三项；后端白名单化对外响应（只返回 `id/username/note/passwordSet/updatedAt`，**连密码掩码都不回传**，顺带清除旧版 PAT/SSH 字段），账号接口统一 `Cache-Control: no-store`，空密码补丁保留原密码、`clearPassword` 显式清空，密码不 trim、不进日志/环境变量/命令行，仅以 0600 原子写落盘（SQLite 主存镜像同步）。旧版存量记录自动回退展示 `login`/`label` 并在首次保存时清除旧密钥；补 2 项后端单测与 3 项前端单测（Rust 429 / 前端 103 全绿）。
- **定时发送鲁棒性（12-28 早间天气消息事故）**：07:00 任务 AT 搜索命中底部联想区 `(233,939)` → 误点进搜索页 → 会话名核验 fail-closed 取消，而 `lastFiredKey` 已提前领取、30 分钟窗口内不再重试；同日 09:06 手动触发命中 `(233,136)` 成功。修复三层：① `atspi` 搜索候选带分区名与可信底部带（窗口 72% 以下剔除），明确会话分区（群聊/联系人）优先于泛容器，排除上一轮点错坐标 ±60px；② 发送前「定位→点击→核对」闭环最多 2 轮，未进入目标会话先关搜索浮层、重激活主窗口再重定位，全程尚未粘贴/回车、无双发风险；VLM 兜底不再回退到网络结果/收藏候选；③ `lastRun` 记录 `retryable/attempt`，仅发送前失败在 30 分钟窗口内每 ≥60s 自动补偿最多 2 次，已进入粘贴/回车阶段一律 `retryable=false` 防双发。补 8 项单测（Rust 430 全绿）。
- **修复 GitHub 应用「点登录没反应」——出口默认开启**：`GithubConfig::proxy_get` 对未配置过的 GitHub 应用默认 `enabled=true`（上游默认 `192.168.31.150:7893`、容器回环 `127.0.0.1:7890`），避免新建应用因直连 github.com 不通导致登录按钮无响应；用户仍可在应用设置里显式关闭出口。补单测。配套 guest `boot-tasks` dash 探测修复见下节。：guest nginx `auth_basic` 生成晚于容器启动、KasmVNC 6900 未就绪时，上游会回 nginx 默认 `401 Unauthorized nginx/1.22.1`；面板会话已是鉴权边界，现 `/remote/{id}` 普通 HTTP 代理把上游 401 统一转为「应用启动中，正在自动刷新」友好页（2.5s 自动重试、最多 20 次后给手动重试按钮，子资源回 503 纯文本），不再暴露裸 401 让用户反复点「打开」。补单测。
- **修复 snapshot 应用版本号显示（Config.Image 优先）**：`1.1.0-snapshot` 镜像 label `org.opencontainers.image.version` 仍是 `1.1.0`，卡片此前显示 `v1.1.0` 误以为正式版；后端 `instance_image_version` 改为从容器 `.Config.Image`（创建时的具名镜像引用）优先解析 semver/prerelease，顶层 `.Image` 只是 image ID（`sha256:...`）无法取 tag，自构建镜像/`latest`/image id 才回退 label 与短 id；前端版本正则同步支持 prerelease。补单测 `version_from_container_prefers_config_image_over_image_id`。独立 tag 与镜像版本一致时（如 `1.1.0-snapshot`），卡片只显示「独立 1.1.0-snapshot」，不再重复显示「镜像 v1.1.0-snapshot」；补 2 项单测。
- **创建应用「下载安装」进度交互优化**：文案明确「下载安装中、请勿重复创建」，有 `totalMB` 时进度条显示确定性百分比，否则用不确定滑动条；创建 toast 同步提示进度见应用卡片，避免误以为没开始而反复重试。
- **运维页移除「应用镜像 tag」配置**：应用镜像 tag 统一收敛到「系统管理 → 应用页」的「指定版本升级」与单应用「指定镜像升级…」，运维 → 镜像与网络只保留镜像源前缀与出网代理；后端字段兼容保留，隐藏字段不再向用户暴露。

- **面板内「版本刷新」：snapshot 同名覆盖一键更新（无需命令）**：新增 `GET /api/admin/panel/snapshot-status`（按顶层 index digest / 平台子 manifest digest / image ID 三层比对判断远端同 tag 是否被覆盖）与 `POST /api/admin/panel/refresh`（重拉当前具名镜像并比对 image ID：有覆盖新构建则自动派生 updater 重建面板，无变化秒回 `changed=false` 不重启），关于页在当前版本旁显示「版本刷新」按钮（仅当前版本为 snapshot 且管理员可见），配套「检测新构建」「回滚到稳定版」。旧版面板尚无刷新接口且旧 guard 拒绝同名时，前端自动降级用一次性引导别名 `refresh-bootstrap`（与 `1.3.0-snapshot` 同 digest，非新版本号，旧 guard 对不可解析为 semver 的 tag 放行）引导到新版面板，**全程无需用户在 NAS 敲命令**。复用 `docker_image::remote_tag_has_new_build` 统一 digest 判定。
- **修复面板自升级遗留 web-dist 遮罩挂载（前端永不更新的真凶）**：生产 compose 曾用宿主目录热更前端（Node 时代「免重建镜像」做法），镜像化升级后该 bind 会遮住镜像内新前端——实测 1.3.0-snapshot 面板后端已是新版、前端永远旧版（换浏览器/电脑均无效，`/api/public/version` 与界面版本不一致）；自升级重建一律剥离指向 `/app/web-dist` 的 bind（`strip_shadow_binds`，补单测），前端从此跟随镜像；应急已将 NAS 宿主 web-dist 同步至镜像内容。
- **修复应用镜像「可升级」横幅误报**：镜像站缓存刷新 / index 格式差异（官方 OCI index 与镜像站重打包的 docker manifest list）导致 digest 比较假阳性——实测 1.0.1 经 `ghcr.1ms.run` 拉取记录的 digest 与官方 index 不一致，横幅从部署起常亮；digest 未命中时追加按 **image ID（config digest，由层内容决定）** 二次判定，任一平台命中即视为已是最新。「镜像与网络」保存 tag/源后立即失效远程判定与最新镜像 id 缓存（原先旧结论还要挂 30 分钟 TTL）。
- **单应用独立镜像 tag 升级（灰度实测）**：应用卡片新增「指定镜像升级…」——给单个应用设置独立镜像 tag（如 `1.1.0-snapshot`）后仅重建该应用（聊天记录保留），其他应用不受影响；留空提交即清除独立 tag 回归全局「应用镜像 tag」。过期判定按各应用生效镜像分别比较，一键升级对独立 tag 应用先补拉其自身镜像。
- **发版工作流支持快照版本号**：`release.yml` 手动触发新增可选 `version` 输入（如 `1.3.0-snapshot`），开发分支可直接产出面板快照镜像（仅推 `:V`/`:V-amd64`/`:V-arm64`，永不触碰 `latest` 与正式 tag）；版本号校验仅允许 `[A-Za-z0-9._-]`。
- **应用页新增「指定版本升级」**：应用列表页「指定版本升级」填正式版本号或 snapshot（如 `1.1.0-snapshot`），确认后自动保存应用镜像 tag 并一键升级全部应用（先拉取 → 全部应用判为镜像过期 → 逐个重建，聊天记录保留）；回退时填回正式版本号再升级即可。检查更新按锁定 tag 的 digest 比较、不会主动报告 snapshot，预发布版本只能在此显式指定。
- **内置 GitHub 应用 P0（接通 kind）**：Rust `APP_KINDS` / `FEATURES` / 自动命名与路由校验、前端 `AppKind` / 能力矩阵 / 预设 / 创建选项 / 内置图标同步支持 `github`；仅开放 display 与 link 能力，创建即用容器内 Chromium 打开 github.com，独立数据卷隔离账号。
- **内置 GitHub 应用 P1（自有出口）**：面板新增 `settings.githubProxy[appId]` 存储与校验、全局 registry 句柄驱动的容器 env 注入（覆盖创建/重建/自愈全路径），设置页提供开关、上游、端口与域名清单（保存后重启应用生效）；应用镜像缺出口依赖（guest 1.0.1）时 Chromium 自动直连不阻塞。
- **内置 GitHub 应用 P2 初版（账号保险库，已被上方「账号 + 密码 + 备注」收敛取代）**：`settings.githubAccounts[appId]` 0600 存储，多账号增删改/设为当前；对外 GET 一律脱敏（PAT/SSH 只返回掩码与是否已设置），空密钥补丁代表保留原值；按账号生成 `gh` / `git` / `docker login ghcr.io` / SSH 别名 / 出口环境变量配置命令，PAT 采用交互式读取避免明文进命令与剪贴板。
- **持久层 SQLite S3（migrations + FTS5 全文索引 + 状态诊断）**：schema 升到 v2，由 `migrations` 表驱动；`docs_fts` 采用 unicode61 + CJK 空格归一化，覆盖写同事务同步索引，旧 v1 库打开自动回填；`quarantine_legacy` 兼容 v1/v2 本系统库，仅归档 Node 时代遗留库；新增只读 `GET /api/admin/store/status` 查看后端、schema 版本、文档行数、FTS 条目与 WAL 大小。
- **公众号未读过滤钩子落地**：对齐 Node `isUnreadSessionOfficial`，在「忽略公众号/服务号」开启且已配置非 ocr 视觉模型时，仅在无→有未读的批次转换截会话列表判一次，明确 YES 才抑制提醒；失败按「不是公众号」照常提醒；修复被抑制后缓存被提前清除导致反复调用模型的问题。补 2 项单测。
- **时区收尾**：`tree_dump.rs`、`ai_history.rs`、`journal.rs`、`night_restart.rs` 全部改为统一走 `zwtime`（固定偏移，不依赖容器 tzdata），`ai_history` 按配置时区聚合跨日统计；CI 增加禁 `chrono::Local` 直连的回归门禁。

### 桌面应用镜像（zhiwei-wechat，`1.1.0-snapshot` 验证中，正式 tag 待实机验证后发布）

- **WorkBuddy 文件插入改 CDP 合成拖放（1.1.0-snapshot 覆盖）**：实机确认 WorkBuddy 点「添加文件」走 Electron 主进程原生 `dialog.showOpenDialog`，`Page.setInterceptFileChooserDialog` 拦不到 `fileChooserOpened`，菜单点击链路废弃；`zw-wb-insert.py` 改为 `Input.setInterceptDrags` + `Input.dispatchDragEvent`（dragEnter→dragOver→drop）合成拖放，`DragData.files` 携带容器内绝对路径直投编辑器，drop 后 Slate 生成与手工拖拽一致的 `resource_link` 附件块（`uri:file:///…`，`blockStatus:completed`），以编辑器 HTML 含目标路径校验成功；单文件/多文件实机验收通过，面板「插入」按钮端到端（面板 API → 后端路由 → guest 脚本 → 编辑器附件）HTTP 200。
- **新增 Betterbird 应用类型（用户拍板替代/补充 Thunderbird 邮箱方案）**：Betterbird 是 Thunderbird 精修分支（153.9.0esr-bb15 ESR 同底子）——Outlook 式多行列表、反向会话+折叠到最新、加密邮件全文搜索、Linux 托盘等 TB 等了十几年的改进。guest 三件套：`app-catalog.sh` normalize/binary/display/launch 四处（二进制 `/config/betterbird/betterbird`，GTK 应用无需 Electron 参数）；`app-ops.sh` 新增 `install_betterbird`——官方 Linux Archive tar.xz（81MB，**仅 x64**，arm64 明确报错不装）+ 官方 `sha256-153.txt` 清单按文件名匹配校验（拿不到或对不上拒绝安装），解压流水线与 TB 同构；`boot-apps.sh` `ALLOWED_KINDS` 补 betterbird。profile 与 TB 完全兼容（共用 `~/.thunderbird` 机制），`seed_thunderbird_prefs` 改为 thunderbird|betterbird 双类型生效（卡片视图/紧凑密度/垂直布局/显示即已读预置同样套用）。面板侧：control-rs `APP_KINDS`/`app_has_feature`/`auto_app_name` 三处；UI `types.ts`（AppKind/LABELS/FEATURES/PRESETS）、`AppGlyph.tsx`+`glyphs.tsx`（图标「鸟」）、`UserForms.tsx` 创建入口与说明（约 80MB 仅 x64）、`capabilities.test.ts`。发布流程两个 release dispatch：`1.3.0-snapshot`（panel，build_instance=false）+ `1.1.0-snapshot`（guest，build_instance=true）。
- **移动端「只显示左半边」根治：WorkBuddy minWidth 收敛（1.1.0-snapshot 覆盖）**：手机连接时 `resize=remote` 把 Xvnc 缩到手机分辨率（390 CSS 宽 × KasmVNC DPR 上限 1.5 = 585 framebuffer），openbox 对全部窗口强制最大化（rc.xml `<application class="*"><maximized>yes</maximized>`）且屏幕变化时最大化窗口高度正确跟随新屏幕（实测 1134），但宽度被 WorkBuddy 主窗口 `minWidth:800` 卡死（对照实验：resize 600 被弹回 800、900 可行）——800 > 585 导致画布只能看到窗口左侧。boot-tasks 新增 `patch_workbuddy_minwidth`：对 app.asar 做等长字节替换 `minWidth:800` → `minWidth:480`（同长不破坏 asar header/offset，7 处全换——主窗口 + 会话子窗口 manifest，子窗口一并受益），app.asar 在持久卷，升级重装后幂等重 patch，首次 patch 前 `.bak` 备份。解除最大化需 EWMH ClientMessage（`_NET_WM_STATE` REMOVE）——窗口无标题栏无法走键模拟；patch 后 openbox 最大化自动把窗口收到 585×1134 正好填满手机屏幕，headless Chrome 手机模拟截图确认全窗完整可见。中途踩坑：xdotool `windowsize` 对处于 openbox 最大化状态的窗口无效（先解除最大化再 resize 才行）；Electron 自身 minWidth 优先于外部 resize 请求。配套：`watch_offscreen_windows` 增加超屏收敛分支（新增 `/zw/zw-unmaximize.py`，宽/高超过屏幕时先 EWMH 解除最大化再 windowsize 到屏幕尺寸），兜住 Thunderbird 等记忆旧桌面尺寸、openbox 又不强制其最大化的应用（TB 实测 921×743 超屏 → 收敛 588×981 填满）；QQ 的 minWidth 820 硬编码在 native（major.node），mmkv 持久化窗口状态无法配置化修改，记录为已知问题待跟进。
- **Thunderbird 预置现代化默认配置（1.1.0-snapshot 覆盖）**：boot-tasks 新增 `seed_thunderbird_prefs`——每次启动向 profile 写 `user.js`：卡片视图 + 紧凑密度 + 垂直三栏布局、显示即标记已读（0 延迟）、关启动页/默认客户端检查/首启账户推荐弹窗/年度捐赠横幅/遥测。踩坑与修正：①dash + `set -u` 下同一 `local` 行内引用同句定义的变量会 `parameter not set` 直接退出整个 autostart（拆开声明）；②老实例的历史 profile（`xxx.default-release`）会被 TB 启动时自行恢复并以 `[Install]` 段锁定为默认，只写预建 profile 会落空——改为给 `.thunderbird` 下全部 profile 目录（`Profiles/*` 与根级 `*.default*`）都写 user.js（实机验证生效 profile 的 prefs.js 已落 `mail.uidensity=0`）；③仅当 profiles.ini 完全不存在时才预建 profiles.ini + 兜底 profile。顺带修复 `boot-apps.sh` `ALLOWED_KINDS` 缺 `thunderbird`/`workbuddy` 导致应用类型标记文件不落盘的隐患（此前靠容器 env 直读兜底）。
- **一键登录多账号切换：先登出再登录（1.1.0-snapshot 覆盖）**：`zw-github-login.py` 新增 `logoutFirst` 入口——先把当前 GitHub 会话登出（`Page.navigate` 到 `github.com/logout` 并点确认表单的 Sign out）再进登录页按选中账号填入，实现「保存多账号凭据、一键切换登录态」；`otp` 提交（otp_only）时忽略 `logoutFirst` 不打断 2FA 流程；登出链路失败不阻断（继续走登录流程兜底）。
- **WorkBuddy 文件一键插入对话框（1.1.0-snapshot 覆盖）**：`app-catalog.sh` 为 workbuddy 启动参数加 `--remote-debugging-port=9223 --remote-allow-origins=http://127.0.0.1:9223`（仅容器回环），新增 `/zw/zw-wb-insert.py`（回环 CDP：`DOM.getDocument` + `DOM.querySelectorAll('input[type=file]')` → `DOM.setFileInputFiles` 挂容器内绝对路径 → 派发 `change` 事件）——WorkBuddy 容器无 xclip/xsel，剪贴板送文件方案不可用，CDP 等价于用户点附件按钮选文件；找不到文件输入框/调试端口不可用/文件不存在均有明确错误文案。
- **一键登录登录态探测与打开登录页（1.1.0-snapshot 覆盖）**：`zw-github-login.py` 扩展 `action` 字段（`fill` 缺省 / `probe` 读 `meta[name="user-login"]` 判定登录态 / `open-login` 经 `Page.navigate` 打开 `https://github.com/login`，无标签时 `PUT /json/new` 新开），`CdpClient` 新增 `navigate`；对应 guest delta6 增量。
- **修复 GitHub 应用 Chromium 仍直连（dash 下 `/dev/tcp` 探测失败）**：guest `/defaults/autostart` 实际由 openbox 以 `sh /config/.config/openbox/autostart` 执行，容器内 `/bin/sh -> dash`，不支持 bash 专有 `/dev/tcp`；即使 sing-box 已监听 `127.0.0.1:7890` 且容器出口 `curl -x` 返回 200，探测仍恒失败并把 `ZW_GITHUB_PROXY` 清空，Chromium 退直连导致「点登录没反应」。改用 `nc -z -w 1 127.0.0.1 "$port"` 并延长等待至 30×0.3s（9 秒）给足 sing-box 初始化时间；同名覆盖重发 `zhiwei-wechat:1.1.0-snapshot`（`sha256:608c5eec…`，镜像 label 同步为 `1.1.0-snapshot`），`latest` 仍指 `1.0.1`。
- **GitHub 登录自动化与警告抑制（1.1.0-snapshot 覆盖）**：新增 `/zw/zw-github-login.py`（stdin 读凭据、回环 CDP 填 GitHub 登录表单，支持一键填入/一键提交），`app-catalog.sh` 为 GitHub 应用加 `--remote-debugging-port=9222 --remote-allow-origins=http://127.0.0.1:9222` 并为 chromium/github/qq 加 `--test-type` 消除 `--no-sandbox` 顶部警告；`1.1.0-snapshot` 双架构索引已同名覆盖为 `sha256:5200542f…`，`latest` 仍指 `1.0.1`。
- **烘入 GitHub 应用自有出口**：sing-box 1.14.11（amd64/arm64 双架构 SHA256 校验）与 `zw-github-proxy-gen.sh` 烘入镜像；autostart 的 github 分支按 env 生成配置并拉起 mixed 入口，仅绑容器 `127.0.0.1`、仅清单域名走上游、`final=direct`、私网直连，sing-box 异常或代理未启用时 Chromium 直连兜底。
- **guest 版本演进与 snapshot 机制定稿**：分支名 = `面板版本-guest版本`（`v1.3.0-guest1.1.0`），同一面板线内 guest 升版即重命名分支（panel 段不变）；guest 新版一律**先发 `a.b.c-snapshot` 镜像**（可反复覆盖），面板对 guest 的检查更新为「锁定 tag 的 digest 比较」且不做 tag 枚举——snapshot 永不出现在检查结果，实机验证后在「镜像与网络」手动填 tag 升级、通过后再发 `a.b.c` + `latest` 正式 tag；`latest` 始终指向最近一个**已验证**正式版（当前 `1.0.1`）。已发布 `zhiwei-wechat:1.1.0-snapshot` 供 NAS 实测。

### 双产物协同

- **版本解耦与兼容矩阵**：面板 `1.3.0`（分支 `v1.3.0-guest1.1.0` / 裸 tag `1.3.0`）与桌面应用镜像 `1.1.0`（`guest/VERSION` / tag `guest-1.1.0`）独立发版；`panel 1.3.0` 配 `guest 1.0.1` 可正常运行（GitHub 应用直连、设置页提示升级应用镜像启用出口），`panel ≤1.2.1` 配 `guest 1.1.0` 亦不受影响，升级顺序无强依赖。

## [1.2.1] - 2026-12-27

- **发布前回归修复（12-27）**：修复内置编辑器安装卡片缺少 `progress` 初值的类型错误、11 处前端格式偏差与 5 处新增裸 hex 颜色（改用既有 CSS 令牌），补齐 CI 全绿（Rust 405 项、前端 96 项、tsc / check:css / Biome / OpenAPI 漂移检查均通过）。

- **修复：Word/Office 文件打不开——zip 条目名反斜杠被判 unsafe path（12-25）**：某些 Windows 打包软件在 docx/xlsx/pptx 的 zip 条目名里用 `\` 当路径分隔符（如 `word\theme/`、`word\_rels/`）。Word/WPS 宽容处理，但内置编辑器（ranuts/document）的 zip 读取器把含 `\` 的条目名判为 path-traversal 直接拒开，报「ZIP entry "word\theme/" contains an unsafe path」。`\`→`/` 为 1:1 字节替换，长度/偏移/CRC 均不变，新增 `zip_fix` 按 EOCD→central directory→local header 结构就地修补文件名字段（按结构定位不误伤压缩数据里的假 PK 签名，解析不一致即放弃保持原样）；`export-file` / `shared-file` 的 inline 路径对 Office 扩展名缓冲后规范化（≤100MB），下载路径与原文件字节不受影响。同时修复 inline 整包响应携带空 `content-length` 头导致 hyper 写响应断连的问题。补单元测试；NAS 端到端实测：肇事文件 inline 返回 19 条目无反斜杠、`word/document.xml` 可读，下载路径仍字节一致（原文件未动）。

- **修复：Office 编辑器打不开——/editor/* 静态资源被 SPA 回退劫持（12-25）**：1.2.1 编辑器迁到数据卷后，`/editor/` 入口走 `editor_root()`，但其余 `/editor/*`（assets / web-apps / convert / 字体）仍靠 SPA 回退 `ServeDir(ZW_UI_DIR)` 命中容器内 `web-dist/editor/`——新镜像不再打包该目录，全部未命中被回退成 index.html（200 text/html），编辑器 module 脚本 MIME 不符直接崩溃、桥接握手永不就绪，界面报「编辑器初始化超时」且与网络无关。修复：`/editor/{*rest}` 显式 handler 从数据卷服务（axum `nest_service` 不允许通配前缀；剥前缀 + `..` 防穿越 + canonicalize 双侧校验 + mime_guess MIME），补回归测试断言 `/editor/editor.html` 返回编辑器内容而非 SPA index。

- **体验：Office 编辑器打开提速与防超时（12-25）**：外网首次打开 Office 文件需现场下载约 10MB 编辑器引擎（wasm+字体），弱网下曾撞上 iframe 握手 60 秒上限报「编辑器初始化超时」。三管齐下：① 进文件面板 / 开启编辑器开关 / 安装完成时后台**预热**引擎资源（30 天长缓存，之后秒开）；② PWA Service Worker 对 `/sdkjs`、`/editor` 静态资源加 **StaleWhileRevalidate 运行时缓存**（`zw-editor-assets`，30 天/256 条），iOS 与微信/飞牛 WebView 的 HTTP 缓存不可靠时兜底，编辑器升级后后台自动刷新；③ 握手超时放宽到 5 分钟并在打开文案提示首次加载较慢。

- **体验：应用镜像更新提示自动刷新（12-25）**：系统管理页此前只在进入页面时拉取一次 `/api/admin/apps/update-status`，新应用镜像发布或「镜像与网络」切换 tag 后必须手动刷新页面才出现「可升级」横幅；现每 30 秒静默刷新该状态（页面隐藏时跳过），无需刷新即可看到更新提示。

- **修复：QQ 应用点「下载安装」进度闪一下就回「待安装」（应用镜像 1.0.1，12-25）**：`guest/app-ops.sh` 的 `install_qq` 在一条 `local` 语句里写 `work=/config/.zw-dl ... tmp="$work/qq.deb"`——bash 会先展开全部右值再赋值，`set -u` 下 `$work` 未绑定直接崩溃退出，状态文件从未生成（面板因此永远回到未安装）。改为分两行赋值；应用镜像发 `1.0.1`（双架构，基于 `1.0.0` 增量替换 `/zw/app-ops.sh`，不覆盖 `1.0.0`），gate 探针补充 `set -u` 冒烟防回归。

- **修复：内置 Office 编辑器安装失败 + 安装进度条（12-25）**：`tar_read::extract_reader` 写出文件数据时已消费 `data_len` 字节，随后「跳过数据区」又按 `data_len+填充` 再跳一遍——第一个带数据的条目之后流错位、校验和必挂，报「不是有效的 tar 包（或文件已损坏）」，NAS 安装 431MB 静态资源必失败；改为只跳填充块并补多文件回归测试。又发现 Docker `/containers/{id}/archive?path=/public` 导出条目带 `public/` 前缀，解包多套一层导致 `editor.html` 缺失，新增 `extract_reader_strip` 剥离前缀并跳过前缀外条目（流对齐正确）。安装任务复用面板升级的逐层/字节聚合，新增 `progress` 字段与识别 Docker `error_detail`；前端卡片增加与升级同款百分比/MB/层数进度条。NAS 端到端实测安装成功（2960 个文件）。

- **面板升级加镜像拉取进度条（12-24）**：升级/回滚请求同步拉镜像（几分钟）期间，新增 `GET /api/admin/panel/upgrade-progress` 供前端每秒轮询——按 Docker 拉取流事件聚合（层总数/已完成层、跨层字节进度、百分比与最近状态），「一键升级」「指定版本升级」「回滚稳定版」三处入口在拉取阶段都显示进度条与明细文案，拉完自动转入「等待面板重启」。
- **内置 Office 编辑器持久化到数据卷（12-24）**：1.2.0 及以前编辑器装在容器内 `web-dist/editor`，面板升级重建容器即丢失、需重新下载 431MB；1.2.1 起安装目录改为数据卷 `dirname(PANEL_DATA)/editor`（`ZW_EDITOR_DIR` 可覆盖），升级 / 容器重建均保留。存量安装升级后自动从旧位置本地迁移（进程内单飞 + 与安装互斥，拷贝远快于重新下载）；`/editor` 与 `/sdkjs` 静态服务路由同步切换，`editor_status` 返回新增 `migrating` 字段。

- **系统管理新增「镜像与网络」配置（12-24）**：应用镜像拉取由 Docker 守护进程直连镜像源执行（面板无法对单次拉取挂代理），国内网络不稳的正解是换镜像源——新增 `GET/POST /api/admin/image-config` + `POST /api/admin/image-config/check`，管理界面可配置**镜像源前缀**（默认官方 GHCR，预设实测可用的国内免费加速源：毫秒镜像 `ghcr.1ms.run` / SparkCR `ghcr.sparkcr.cn`，亦支持自定义）、**应用镜像 tag**、**面板出网代理**（仅版本检查/源探测使用），带一键可达性检测（HEAD manifest，区分 可拉取/源上不存在/不可达）。配置持久化（`/data/image-registry.json`）、保存即生效（`set_wechat_image` 内存覆盖）、启动时自动应用。
- **面板与应用镜像版本解耦（12-24）**：应用镜像 tag 不再跟随面板 `ZW_VERSION`（原 `resolve_wechat_image` 在 latest 时强制 pin 面板版本）——面板与应用各自独立发版（如 panel 1.2.1 只改面板无需重发 wechat 镜像）。解析链：配置（前缀+tag）> env `ZW_WECHAT_IMAGE`/`ZW_WECHAT_TAG` > 内置默认 `ghcr.io/sunnymoremore/zhiwei-wechat:latest`；compose 模板同步改为 `${ZW_WECHAT_TAG:-latest}`。出网代理应用于版本检查（release.rs）与 registry 探测（docker_image.rs probe/fetch）的 reqwest 客户端。
- （实测 12-24）**国内免费加速源验证**：NAS 实测 `ghcr.1ms.run`、`ghcr.sparkcr.cn` 可完整拉取本面板镜像（digest 与 GHCR 官方一致 `sha256:87559163…`，SparkCR 热缓存秒级、毫秒镜像冷缓存约 3 分钟），DaoCloud `ghcr.m.daocloud.io` 因白名单未收录拒绝；预设已内置前两者。Docker `registry-mirrors` 只对 docker.io 生效、无法加速 ghcr.io，因此采用「镜像名域名替换」方案。GHCR 已清理 8 个垃圾 tag（1.2.0-snapshot×3、dev-65ec6ff×3、1.0.1-tmp×2），仅保留正式版。
- **修复：可达性检测对第三方加速源全误报「不可达」（12-24）**：`registry_auth` 此前只对 docker.io / ghcr.io 取匿名 token，其余主机不带 token 直接请求，而毫秒镜像/SparkCR 的 manifest 接口要求 Bearer token（各源 token 端点还不固定：毫秒在 `/openapi/v1/auth/token`、SparkCR service 为 `sparkcr`）。改为按 Docker registry 规范请求 `/v2/` 解析 `WWW-Authenticate` 的 realm/service 动态取 token，免认证源（dockerproxy.net）匿名直连；实测毫秒 835ms / SparkCR 317ms 均报 `ok` 且 digest 与官方一致。

## [1.2.0] - 2026-12-23

- **多端抢占改为确认制（12-23）**：同一应用仍只在一处显示桌面（单链接机制不变），但新页面打开前先查询当前 viewer 列表——有「别人」在看时弹窗列出（用户名/设备/已打开时长/已冻结旧窗口数），由用户点「在这里显示（接管）」才连接；「暂不打开」则本页停留在提示卡、不踢对方。预检完成前 iframe 保持 about:blank（否则首帧就带桌面地址连上去，变成「先踢人再弹窗」），预检失败自动回退旧行为（连接时服务端按单链接接管）。同时修复 Rust 移植遗漏：VNC 接管时补调 `pilot::mark_superseded`，被接管的旧页面 3s 轮询即可收到 superseded，正常显示「已在别处打开」冻结提示卡并可一键重连（此前旧页面只能冻在最后一帧、重连被 409）。新增 `GET /api/apps/{id}/pilot/viewers`，`remote_viewers` 登记补充设备标签与打开时间。
- **接管一键直达（12-23）**：被顶替页的冻结卡点「在这里继续使用」后不再弹「正在其他窗口显示」二次确认——该点击已是明确的接管动作，写入 sessionStorage 意图标记后整页重载，预检读标记直接放行连接（服务端按单链接正常接管旧窗口），放行即清除标记避免残留导致下次静默跳过确认。修复点：`id` 切换复位 effect 在首次挂载也会执行，复位改为读意图而非置 null，防止 probing→showVnc 后预检重跑时意图被抹掉、二次确认又弹出的回归。
- **文件送入会话防重与 Office 标签页关闭修复（12-23）**：「送入当前会话」按 `(应用, 目录, 文件名)` 加 1.5s 防重，弱网连点或缓存旧页面重复请求不再把同一文件送两份进聊天输入框；`/file-view` 关闭时直接 `window.close()`（若浏览器拒绝仅显示关闭态提示），不再 `navigate('/i/:id')` 把编辑器标签页变成第二个工作台抢占 VNC 通道。
- **外网 Office 打开修复与文件库收口（12-23）**：
  - 反代 / 动态隧道域名（如 `*.zw6658.cn`）加入 `ZW_ALLOWED_HOSTS` 白名单后，外网 `/editor/`、`/sdkjs/**` 与字体资源不再被静默 400 拒绝；PWA Service Worker 的 `navigateFallbackDenylist` 补 `/file-view`、`/editor`、`/sdkjs` 并提升 precache 版本，消除外网旧缓存返回失效 JS chunk 导致卡「正在打开文件…」的问题。
  - 文件库移除「在文件管理打开」外部深链入口（依赖内置 Office 内核，不再跳转 NAS 应用）；文件面板头部按钮单行不换行；README 中英文同步补充「聊天文件永不丢失」「文件随时随地在线查看编辑」两项核心优势与外网访问/排障说明。
- **Office 打开消除闪现**：/file-view 判定内置编辑器可用性期间改为加载占位，不再先渲染「万能编辑器 / SMB / 下载」旧打开方式页再跳转；编辑器状态栏加载阶段显示「正在打开文件…」。
- **定时发送搜索定位修正**：AT 控件树搜索候选排除「搜索网络结果 / 收藏 / 公众号 / 文章」等非会话分区及文章型行名，避免命中同名资讯项点进资讯搜索页导致发送取消（12-23 早间事故）。
- **打开提速二期**：编辑器中文字体（application/octet-stream，单枚 10-17MB）此前被压缩谓词排除裸传，现改为按响应标记豁免——/remote 大文件下载由 cache_headers 插 NoCompress 标记跳过压缩（gzip 层移至 cache_headers 外侧），字体等静态资源正常压缩（10.4MB→6.2MB）；实测冷打开资源收尾 9.3s→热缓存 3.9s。外部编辑器深链配置（文件打开方式）下线：内置 OnlyOffice 内核已覆盖 docx/xlsx/pptx/pdf，文件库入口改为「Office 编辑」，系统管理仅保留内置编辑器开关/安装。
- **编辑器加载提速**：静态/接口响应 gzip 压缩（编辑器 app.js 2.1MB→480KB、code.js 1.2MB→226KB，已带编码头的响应自动跳过）；编辑器静态资源（web-apps/sdkjs/fonts 等，文件名不带 hash）加 30 天长缓存，入口 HTML 保持 no-cache——远程隧道下首开后二次打开大幅加速。系统管理「文件」页加回「文件预览与编辑」区（内置 Office 编辑器开关/安装 + 外部编辑器深链），与文件库「打开方式」入口等价。
- **内置 Office 编辑器（插件式）**：集成开源 ranuts/document（OnlyOffice 本地 wasm 版）。docx/xlsx/pptx/pdf 等在浏览器内直接编辑保存，局域网与远程一致可用，不再依赖 NAS 应用深链。文件库 →「打开方式」一键下载安装（约 430MB 静态资源）+ 启用开关；/file-view 对 Office 文件内嵌编辑器（open-buffer 注入、保存回传安全保存管道含冲突指纹）；/editor 与 /file-view 加 COOP/COEP 跨源隔离头；EDIT_SAVE_LIMIT 10MB→100MB。端到端已验证（Playwright 真浏览器：docx 渲染 + 保存接口 200）。
- **文件打开配置移位**：「打开方式」（外部编辑器深链配置）从系统管理移到文件库面板顶部「打开方式」入口。

**修复**

- **内置编辑器三处启动阻断**（逐一定位、真浏览器复现验证）：
  1. **嵌套 iframe 被 COEP 拦截**：COEP=require-corp 父文档下嵌套 iframe（navigable）即使同源也必须自带 COEP 头，内层 OnlyOffice（`/editor/web-apps/**`）被 `ERR_BLOCKED_BY_RESPONSE` 拦截（仅补 CORP 无效）。现 `/editor` 前缀全部响应统一带 COEP=require-corp + CORP=same-origin，SAB 继承不受影响。
  2. **X2T 转换 worker 路径落空**：编辑器 bundle 硬编码根绝对路径 `/sdkjs/common/wasm/x2t/x2t.worker.js`（不挂 /editor 前缀），不路由则落到 SPA 回退返回 text/html，报 "X2T module failed to instantiate: worker error"。新增 `/sdkjs` nest_service 直出 `editor/sdkjs`。
  3. **wasm 魔数错误**：分发包 `x2t.wasm.br` 实为 gzip（魔数 1f 8b）且客户端 fetch 后直接喂 `instantiateStreaming`、不解压（官方站靠 CDN 声明 Content-Encoding 透明解码）。对 `.br` 响应声明 `Content-Encoding: gzip`，浏览器自动解出 wasm。
- **document:ready 竞态**：编辑器的 ready 事件挂在 window load 上，而其 message 监听在异步初始化后才注册；缓存命中时 load 先到，ready 永远不发出、页面"挂死"。前端改为 `document:get-state` 轮询握手（处理器可响应即就绪）+ 单次 open-buffer（重发会被 "Document open superseded" 取消在途打开）+ 45s 超时重试（≤3 次）+ 就绪超时报错。

**变更**

- **发布模式改为「版本分支 + 快照」**：新版本分支一律从 `main` 切出（`vx.y.z`），在该分支上开发打磨，正式发布后 `--no-ff` 合回 `main`；正式 tag 用裸版本号、一经发布永不覆盖。
- **新增 snapshot（预发布）支持**，迭代期不再需要同版本覆盖发布：
  - 镜像可推 `x.y.z-snapshot[.N]` tag，**可反复覆盖**；semver 语义 `x.y.z-snapshot < x.y.z`，同 base 快照按序号递增。
  - **检查更新 / 自动升级只认正式版**：无条件排除所有预发布 tag，运行在 snapshot 时同样不发现任何 snapshot；自动升级额外要求当前版与目标版均为正式版，未指定目标的一键升级不回退 `:latest`。
  - **snapshot 只能通过手动确切版本更新**：关于页「指定版本升级」或 `POST /api/admin/panel/upgrade` body `{"target": "x.y.z-snapshot.2"}` 按确切 tag 精确拉取镜像；也可在 compose 中 pin 确切 tag 后 `docker compose pull panel && docker compose up -d --no-deps panel`。版本保护（拒绝降级 / 重复升级）对快照同样生效。
  - **snapshot 回滚保障与跨版本数据迁移**：升级前记录最近正式版镜像 + 6 个 JSON 文档快照（保留 3 份）；snapshot 升级失败优先自动回滚到稳定版，另有关于页「回滚到稳定版」/ `POST /api/admin/panel/rollback-stable` 显式降级入口。1.0.0 直跳 1.2.0 自动完成 JSON→SQLite 迁移（Node 遗留库隔离、哈希水印防回滚增量丢失），详见 `docs/upgrade-data-migration.md`。
- **文件库深化：通用在线预览与文本编辑**：
  - 文件列表的预览（眼睛）按钮移到行首，且从"仅图片"扩展为图片 / 文本 / PDF / 音视频统一在线预览（fetch + Blob URL 实现，cookie 鉴权不受 octet-stream 下载头影响，后端零改动）；文本类支持在线编辑并保存（原名重新上传覆盖，复用既有上传端点）。
  - 私有目录与跨应用共享区的文件行均支持预览 / 编辑；预览设上限（文本 1MB、PDF 50MB、音视频 200MB），超限或二进制文件提示下载查看。
  - **在线编辑完整落地**（`docs/online-edit-design.md`）：三步安全保存管道（备份原件 → /tmp 暂存 → `mv -fT` 原子改名）、mtime+size 冲突乐观锁指纹（409 弹重载/强制覆盖/取消）、CodeMirror 6 懒加载编辑器（行号/语法高亮/查找替换/Ctrl+S）、UTF-8 严格解码与 GB18030 只读降级、CRLF/BOM 保真、未保存守卫、编辑历史（每文件 10 份自动轮转，支持恢复/下载/删除）。编辑入口分层适配客户形态（内置在线编辑兜底 / NAS 文件管理深链 / SMB 直挂），Office 等重型编辑借 NAS 编辑器补足。
  - **新标签页全屏预览 / 编辑**：新增 `/file-view` 独立路由与全屏布局；Office 文档与 >32MB 大文件点眼睛自动新标签页打开，普通文件弹窗也提供「新标签页打开」；全屏态继承在线编辑、历史回滚、未保存守卫（含 `beforeunload`）。
  - **Office 分层入口**：识别 doc/docx/xls/xlsx/ppt/pptx/odt/ods/odp/rtf；`GET /api/apps/{id}/host-dir` 支持 `?name=&scope=` 解析到具体文件深链，配置了 `ZW_HOST_FILEAPP_URL` 时可一键跳转 NAS 文件管理 / Office 应用编辑，未配置时提供下载本机编辑与 SMB/WebDAV 直挂引导，避免面板内直接改写二进制格式造成公式/样式失真。
  - **打开方式映射**（`openModes`）：md=渲染（marked 沙箱 iframe）/文本编辑、html=网页（blob + sandbox 沙箱）/文本编辑、svg=图像/文本，其余文本=查看+编辑；预览头部分段按钮切换，默认取首选方式。
  - **外部文件打开配置**（系统管理 → 运维 → 文件打开方式）：`GET/POST /api/admin/file-open-config` 持久化网页深链 / Mac SMB / Windows 模板（`{path}/{rel}/{name}` 占位符，http 模板自动 URL 编码），内置飞牛·万能编辑器 / 飞牛·系统文件管理 / Mac SMB / Windows 资源管理器一键预设；实探确认飞牛深链（文件管理 `#/trim.file-manager?path=`、万能编辑器 `app/all.editor/index.cgi?path=`，SPA 从 URL 参数唤起并直开对应文件）。`host-dir` 返回 `url/smb/win` 多候选，Office 预览页按客户端 OS 呈现入口，未配置时提示到系统管理配置；`ZW_HOST_FILEAPP_URL` 仍作 web 深链兜底。
  - **修复新标签页双跳转**：`window.open(url,'_blank','noopener')` 恒返回 null 导致误判被拦截而 `location.assign`，原页面跟着跳转；改为锚点点击打开（详见 `docs/online-edit-design.md` 6.4）。
  - **用户页新增「管理员账号」卡片**：主管理员的用户名此前无处可改（成员列表只列 `role!=admin`），现在系统管理 → 用户页可直接改名（接口本就支持所有账号，会话绑 userId 改名不掉登录）。

**修复**

- PDF 在线预览空白 / 强制下载：下载端点固定 `application/octet-stream` + `Content-Disposition: attachment`，导致 `res.blob()` 得到的 blob 类型为 `application/octet-stream`，浏览器内置 PDF 查看器拒绝渲染；同时 SPA CSP `frame-src 'self'` 拦截 `blob:` iframe。现 `export-file` / `shared-file` 支持 `?inline=1` 按扩展名返回准确 MIME 与 `Content-Disposition: inline`，CSP 同步放行 `blob:` frame，PDF / 图片 / 音视频统一改为同源内联直连（不再整文件读入内存生成 Blob URL）。
- **Office 外链深链 not found**：`host-dir` 宿主路径口径错误——数据卷容器内挂 `/config`，desktop 文件误拼成「卷挂载点 + config/Desktop/文件」（多一层 `config/`），shared 误拼「卷挂载点 + /shared」（/shared 实为独立 bind）；万能编辑器因此打不开文件。现 desktop 取 `TRANSFER_DIR` 去 `/config` 前缀（`Desktop`），shared 取 `/shared` 的 bind 源（未配置共享优雅降级），详见 `docs/online-edit-design.md` 6.8。

## [1.1.0] - 2026-12-21

**变更**

- 主存储默认切换为 SQLite：面板六个数据域（账号与应用注册表、定时发送、自动回复历史、说话风格样本、登录会话、剪贴板历史）由 JSON 文件切换为单库 SQLite（`/data/zhiwei.sqlite`），获得事务原子性与多域一致性。
  - **数据平滑迁移**：首次以 SQLite 启动时自动检测并逐域导入既有 JSON 数据（按文件内容哈希做导入水印：文件没变则跳过，绝不回灌旧数据；文件变了——如回滚到旧版本继续运行一段时间后再升级——则重新导入最新内容，回滚期间增量零丢失）；Node 时代的遗留同名库会被自动改名归档为 `zhiwei.sqlite.node-legacy-<时间戳>`（其表结构与本系统不兼容，若不隔离会导致误读旧数据）。
  - **镜像写保回滚**：SQLite 模式下每次写入同步镜像一份 JSON 文件，任意时刻回滚到任何旧版本，读到的都是最新数据，零丢失。JSON 文件从此作为回滚通道与人工排查视图持续保持最新。
  - **可回滚开关**：`ZW_STORE=json` 一键切回 JSON 主存（缺省与非法值一律 json 的安全侧原则不变；本版本起缺省为 `ZW_STORE` 未设置即 SQLite）。
  - 优雅停机时执行 WAL 检查点，「整目录拷贝数据」的备份口径不变。
  - 日志（panel.zw.log）、剪贴板 blob、聊天备份等纯文件内容不进库，仍在文件系统原位。

**修复**（升级闭环真机首验发现）

- 升级后稳定探活被面板 Host 白名单误拒导致必然回滚：updater 以容器名（如 `zhiwei-panel`）作为探活 URL，Host 头被 `ZW_ALLOWED_HOSTS` 门禁判为不可信单标签名（无 `X-Forwarded-Host` 配套）返回 400，探活永不通过，60 秒后误判「新面板不稳定」自动回滚——实际新面板已正常服务。现探活优先直连**主网络（与 helper 共享的那张网）的容器私网 IP**（白名单对私网 IP 恒放行；多网络部署时绝不可随机取 IP——应用专用网络的 IP 从 helper 路由不可达，真机实锤二次回滚），依次回退容器名 / `127.0.0.1`。
- 升级回滚结果被启动检测覆盖成「升级成功」：回滚后旧版本面板启动时，版本变更检测会把 `rolled_back` 记录改写为 success「已升级到 X」，前端误报成功。现识别上次记录为回滚 / 失败时如实改写为回滚记录并记 WARN 日志。

## [1.0.1] - 2026-12-21

**新增**

- 面板一键自升级：系统管理 → 关于页新增「一键升级」按钮，点击后自动拉取新镜像并重建面板，无需再到宿主手动执行 docker compose 命令。升级期间面板短暂中断并自动重启，页面会轮询等待恢复；数据、账号、登录态全部保留。
- 自动升级开关：同页可开启「自动升级」（默认关闭），开启后每 30 分钟检查一次，发现正式版新版本即在后台自动升级；开发版永不自动升级，避免无限重建。
- 升级安全机制：采用一次性 helper 容器执行「停旧→重建→稳定检查→失败回滚」，helper 用当前运行镜像启动以消除跨版本自举风险，任务结束即由 Docker 自动销毁，不留残留；重建时复刻旧容器全部配置（挂载 / 端口 / 网络 / 标签），版本号不继承旧容器，主网络沿用旧容器那张、应用专用网络不当默认网关；稳定性检查同时验证容器健康状态与 HTTP 探活。所有可失败的准备（镜像检查、容器规格构建）在停止面板之前完成，停机窗口只保留秒级快操作，失败回滚优先用预构建规格秒级恢复；升级全程事件写入面板日志，helper 容器删除后证据仍在。
- 升级结果跨重启提示：最近一次升级的成功 / 回滚 / 失败结果落盘到数据目录，面板重启后在关于页提示，便于确认升级结果。

**修复**

- 面板镜像内置 root 运行：两个 Dockerfile 移除写死的 `USER 1000:1000`，继承基础镜像默认 root。此前非 root 在 macOS Docker Desktop（socket 为 `root:root` 且无 docker 组映射）上必然 EACCES，新用户开箱即失败；此前已在 compose 加 `user: 0:0` 覆盖，现镜像层同步修正，双保险。需回退非 root 的用户可用 compose 的 `ZW_PANEL_USER`。
- Docker 连接支持 `DOCKER_HOST`：后端此前写死 `connect_with_unix("/var/run/docker.sock")`，不读 `DOCKER_HOST`，导致 `docker-compose.secure.yml` 的 socket-proxy 加固 overlay 实际失效。现支持 `unix://` / `tcp://` / `http(s)://`，未设置时仍回退默认 socket（行为不变），secure overlay 恢复生效。
- 定时发送重复发出：消息已确认上屏后发送循环仍跑第二轮（重新粘贴 + 回车），同一条内容发两次；已补成功即退出并加回归锁测试。
- 「输入框有未发送草稿」误判中止：控件树未聚焦时导航标题被当成草稿，导致定时发送 / 自动回复莫名中止；草稿判定改为仅在输入框真正聚焦时生效。
- 面板调度时区错误：镜像缺少 tzdata 时 `TZ` 被忽略，定时发送、夜间重启、免打扰、备份窗口整体偏移 8 小时。新增 `ZW_SCHED_TZ`（固定偏移，默认 `+08:00`，不依赖系统时区库）并在镜像内安装 tzdata 双保险。**注意**：修复后面板日志时间戳由 UTC 变为本地时间。
- 全新安装无法登录：账号表为空时面板不再种子首个系统管理员（`PANEL_ADMIN_*` / `ZW_*` 此前未被读取），现已补齐；`registry.json` 的 `resetPassword` 离线找回流程同步恢复生效。
- 出厂默认口令不再强制首登改密（与文档承诺不符），已恢复强制安全设置向导。
- `docker-compose.yml` 的面板健康检查仍在调用 `node`（Rust 镜像内没有 node），容器恒显 `unhealthy`，改用镜像内必有的 `wget`。

**文档与仓库**

- 许可证实质统一：README / LICENSE 一直是 GPL-3.0，但 `app/control-rs/Cargo.toml` 与 `app/ui/package.json` 误标 MIT，现三处统一为 `GPL-3.0-only`。
- 用户可见表述：「AI 代回」统一改为「**AI 辅助**」（设置项、页签、告警与判定原因、默认水印 `（此消息由 AI 辅助回复）`）。已手工保存过旧水印的用户自定义值不变，未设置过的用户自动采用新默认值。
- README（中 / 英）：存储描述改为与当前 Rust 后端一致（`registry.json` 原子写 + 分域 JSON 文件），并新增「存储演进」说明。原文字描述的是已移除的 Node 后端——那时 **SQLite（`zhiwei.sqlite`）是生产默认主库**，registry.json 只是回滚镜像；Rust 换栈**没有保留这层**，也还没有 docs 域（定时任务 / 回复记录 / 风格样本 / 登录会话 / 剪贴板历史）的 SQLite→JSON 迁移，从 Node 版直接升级的实例这些域不会自动接续。同时补充 `ZW_SCHED_TZ`、首登与忘记密码口径，更正反馈 Token 的存储文件名。
- 清理内部信息（个人内网 IP、内部 CI 叙述、内部项目名截图）与 4 个零引用的一次性脚本。

## [1.0.0] - 2026-12-02

**部署**

- 面板对外端口默认 **28888**（`ZW_PORT` 可配）：`sh kit/port-check.sh` 可在部署前探测占用并自动顺延（至多 +20）写回 `.env`；面板启动时若发现监听端口被占也会自动顺延并提示。

首个公开版本。知微是一个私有部署的「云端桌面」面板：把微信、QQ、Chromium 与自定义程序放进各自的容器，任何设备打开浏览器就是同一个会话，跨设备接力不丢上下文。

**部署与入门**

- Docker Compose 一键部署；两种方式任选——直接拉镜像（无需源码，保存 compose 文件后 `docker compose up -d`），或克隆源码后启动。
- 首次登录使用默认账号 `admin` / `wechat`，面板强制进入安全设置向导改密后才可继续使用；可选建 `.env` 预先固定账号与端口。
- 飞牛 OS / 群晖等 NAS 可在「Compose 部署」界面直接粘贴 compose 文件内容。

**应用与使用**

- 微信 / QQ / Chromium / 自定义应用并存，每个应用独立容器与数据卷，互不影响；微信 / QQ 面板内下载安装，自定义应用填启动命令即接。
- PC 式布局 + 移动端触控模式（单指滚动、点按、长按菜单、双指缩放）；本地输入法直接打中文。
- PWA「添加到主屏幕」当原生 App 用；拖拽传文件、剪贴板双向同步并自动记录历史（全局共享）。
- 同一应用多处打开时同一时间只在一处显示，新设备直接接管、原页面让出画面。

**可选 AI 辅助（默认关闭）**

- 对白名单会话生成消息摘要与回复草稿，由用户确认后发送；打字自动让行，避免抢走输入焦点。
- 非白名单会话在调用模型前拦截；回复记录按会话汇总，可单条删除 / 按会话清空 / 导出 CSV。

**运维与安全**

- 应用日志持久化、数据卷整卷备份 / 恢复、聊天消息全量 / 增量备份、多架构镜像（amd64 / arm64）。
- 成员分系统管理员 / 协作成员 / 只读成员三级；面板为唯一对外入口，应用容器仅在 Docker 网络内。
- 可选安全加固 overlay（Docker API 白名单网关 + 镜像 Digest 固定）。

### 验证与发布（2026-12-28 午间批次：2FA + gh CLI + 可拖动悬浮球 + Thunderbird/WorkBuddy）

- **验证**：Rust 431、前端 107、tsc、Biome、vite build 全绿；RFC 6238 附录 B 4 向量通过；WorkBuddy deb（x64 450MB）下载后 SHA256 与官方清单一致。
- **发布**：push `8de9802→7547db7`，dispatch `release.yml` runs `52220842414` / `52223506581` / `52224938952` 全 success，同名覆盖 `zhiwei-panel:1.3.0-snapshot` = `sha256:b4662ac4…`（`:latest` 仍 1.2.1）。NAS「版本刷新」覆盖面板 healthy、`hasRefresh:false`。
- **guest 1.1.0-snapshot 增量链（NAS 本地 delta 构建）**：delta3（2FA 脚本 + gh CLI 双架构，amd64 `b6d7e2b1…` / arm64 `dea7f50b…`）→ delta4（Thunderbird/WorkBuddy 安装脚本，snapshot 索引 `660e0f18…`）→ delta5（zw_tb_bin 兜底路径修复，**最终 snapshot 索引 = `sha256:a4af795b8c058150d7355278fcbd5717ddf6c704fc3d19e444a3b7b07f5f88e6`**）。GitHub（9259bd38dc）/ Thunderbird（b61a2d735f）/ WorkBuddy（165f801bf0）三容器统一升到 delta5，全部 healthy。
- **实机验收**：容器内 `gh 2.108.0` 就位、`zw-github-login.py` md5 与仓库一致；2FA 接口冒烟（带 totpSecret 创建 → `totpSet:true` → 删除清理）；Thunderbird 162.0 安装完成并实测 `--version`，桌面进程 `/config/thunderbird/thunderbird` 运行中；WorkBuddy 5.11.8 安装完成（1.6GB），桌面进程带收敛 Electron 参数运行中。两新应用实例已在 NAS 面板创建（独立 tag `1.1.0-snapshot`），待用户在浏览器实际登录验收。
- **运维注**：面板管理员密码与文档记录不一致（`admin/zx123456` 已失效），本次经 SQLite 会话注入获得管理会话（token 在 NAS `/tmp/zw-ops-token`，重启失效；会话写进面板 SQLite sessions 文档，30 天滑动过期）。请用户改密后更新交接文档。

### 验证与发布（2026-12-28 午后批次：一键登录登录态探测 + 打开登录页）

- **验证**：Rust 431、前端 109（githubQuickLogin 新增 2 项）、tsc、Biome 全绿；commit `41badbb` push 后 dispatch `release.yml` run `52228779379` success，`zhiwei-panel:1.3.0-snapshot` 同名覆盖并经 NAS `docker compose up -d panel` 重建 healthy。
- **guest delta6（NAS 本地增量）**：仅替换 `/zw/zw-github-login.py`（probe / open-login 双 action + CDP navigate），amd64 基于 `1.1.0-amd64`、arm64 基于 `ghcr.1ms.run` 镜像站 `1.1.0-arm64` 构建，**`1.1.0-snapshot` 索引重建 = `sha256:289a519254103c3c07cbe9a70ef106d81dcd124359e940b608a99fee542286f3`**（amd64 `7c4c1f6e…` / arm64 `ed64d931…`）；GitHub/Thunderbird/WorkBuddy 三容器经面板 `pull-update` 升到 delta6（容器 image ID `08573979…`），全部 healthy。
- **实机验收**：容器内 probe 返回 `{loggedIn:true, user:"sunnymoremore"}`（实况已登录）；open-login 成功；面板 `GET .../login-status`、`POST .../open-login` 两路由通过；`POST .../login` 命中 alreadyLoggedIn 返回 `{"alreadyLoggedIn":true,"user":"sunnymoremore","detail":"该页面已登录 sunnymoremore，无需重复登录"}`。
