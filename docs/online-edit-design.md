# 文件库在线编辑 —— 完整设计（v1.2.0）

> 1.2.0 已落地的 v0：文本文件 `<textarea>` 编辑 + 原名重传覆盖（fetch+Blob URL 预览，后端零改动）。
> 本设计把编辑升级为「安全写回 + 冲突感知 + 专业编辑器 + 可回滚」的完整方案。

## 0. v0 的差距清单

| # | 问题 | 风险 |
|---|------|------|
| 1 | 保存 = docker put archive 直接同名覆盖 | 非原子：容器内读者可能读到半个文件；保存前原件直接丢失 |
| 2 | 无并发/冲突检测 | 应用容器（微信等）、另一端面板同改一个文件时静默互相覆盖 |
| 3 | 无未保存守卫 | 关闭弹窗 / Esc / 切换应用 → 编辑内容静默丢失 |
| 4 | 只有 UTF-8 解码 | 微信转来的 GBK 文件显示乱码且编辑保存会以 UTF-8 覆盖原编码 |
| 5 | CRLF / BOM 不保留 | Windows 换行与 BOM 被静默改写，git/脚本类文件受损 |
| 6 | textarea 无行号/高亮/查找 | 编辑体验弱，大文件（接近 1MB）卡顿 |
| 7 | 无历史版本 | 改错了无法回退 |

## 1. 依赖的既有能力（已核实）

- `exec_capture` 已存在（rm/find 都在用）→ 容器内 `cp`/`mv`/`ls` 无障碍；
- `list_instance_files` = `find <dir> -maxdepth 1 -type f` → **只列顶层文件**，隐藏备份子目录对文件列表天然隐身；
- 列表已返回 `name/size/mtime`（`%T@` 带小数秒）→ 冲突指纹数据现成，无需新端点做 stat；
- 上传已有临时目录清理先例（`UPLOAD_TMP_DIR` + `-mmin +180 -delete`）。

## 2. 核心设计

### 2.1 安全写回：三步保存管道（替代直接同名覆盖）

每次保存（后端新端点 `POST /api/apps/{id}/save-file?name=`，共享区为 `save-shared-file`）：

1. **备份原件**：容器内 `mkdir -p .zw-edit-backups && cp -p <name> .zw-edit-backups/<name>.bak-<unix_ts>`
   —— 隐藏子目录 + `maxdepth 1` 双保险，文件列表永远看不到；每文件保留最近 10 份，超出的按 ts 删除。
2. **上传临时文件**：正文以 `put_file_stream` 写入 `<name>.zwtmp-<ts>`（复用既有流式上传与 `assert_safe_name`，tmp 名同样过白名单）。
3. **原子改名**：容器内 `mv -f <name>.zwtmp-<ts> <name>`。同目录 rename 原子性由内核保证，容器内读者要么看到旧完整文件、要么看到新完整文件。

失败兜底：任一步失败即删除 tmp 残留并返回明确错误；步骤 1 失败不阻塞保存（可配 `ZW_EDIT_BACKUP=0` 关闭备份）。

### 2.2 冲突感知：乐观锁指纹

- 打开编辑时记录「指纹 = (mtime, size)」（来自列表数据）；
- 保存时后端先比对当前指纹与请求携带的 `&expect_mtime=&expect_size=`；
- 不一致 → 返回 409 + 当前指纹，前端弹冲突对话框：**重载（丢弃我的修改）/ 仍要覆盖 / 取消**；
- 保存成功后前端更新指纹，后续保存继续乐观锁。
- 指纹用 mtime+size 而非内容哈希：足够覆盖「另一端改过」场景，避免为每个保存多一次容器内 sha256。

### 2.3 前端编辑器：CodeMirror 6 懒加载

- 仅在进入编辑态时 `import()` 动态加载编辑器 chunk（vite 代码分割，主包不增重）；
- 能力：行号、语法高亮（按 `previewKind` 对应 lang 包，其余走 `legacy-modes`）、括号匹配、查找替换（Ctrl+F/H）、大文件虚拟化渲染（上限可从 1MB 放宽到 10MB）；
- 中文 IME 由 CodeMirror 官方处理；主题用仓库现有 CSS 变量接亮/暗双主题。

### 2.4 数据保真细节

- **编码**：打开时 `TextDecoder('utf-8', { fatal: true })` 严格解码；
  - 成功 → 可编辑，保存以 UTF-8 写回；
  - 失败 → 降级 `gb18030` 只读预览 + 提示「非 UTF-8，已只读预览；编辑请先在桌面端转码」。绝不让编辑静默改写文件编码。
- **换行**：加载时探测 CRLF/LF/CR 并记录，保存时按原样写回（textarea/CM 统一内部用 `\n`）。
- **BOM**：探测并剥离后展示，保存时原样补回。
- **未保存守卫**：编辑态下 Esc/关闭/切换应用/beforeunload 一律先弹「未保存的修改将丢失」；Ctrl+S 保存。
- **只读场景**：文件超预览上限、二进制（含 NUL）、非 UTF-8、共享库只读挂载——都只给预览不给编辑按钮。

### 2.5 编辑历史（可回滚）

预览弹窗头部新增「历史」入口（仅存在备份时显示）：

- `GET /api/apps/{id}/edit-backups?name=`：列出 `.zw-edit-backups/<name>.bak-*`（ts + size）；
- 恢复：走保存管道同款（备份当前 → tmp 上传备份内容 → mv），恢复本身也可再回滚；
- 下载：备份内容直接流式下载；支持删除单份历史。

### 2.6 编辑入口分层适配（复用 NAS 能力，适配不同客户形态）

关键支点：**应用数据目录与共享库目录都是宿主机本地文件**（`{ZW_DATA_ROOT}/volumes/<卷名>` 与 `ZW_SHARED_DIR`，共享库是 bind mount）——NAS 文件管理天然可直达，编辑保存即容器内实时生效，不需要任何上传链路。

按客户部署形态分三层，全部自动降级、互不依赖：

| 层 | 入口 | 适用客户 | 说明 |
|----|------|----------|------|
| 1 | **内置在线编辑**（本文 2.1-2.5） | 所有形态兜底：纯 Docker 主机 / VPS / 任何 NAS | 零依赖，文本类全覆盖 |
| 2 | **NAS 文件管理深链** | 有 NAS 且配置 `ZW_HOST_FILEAPP_URL`（模板含 `{path}` 占位） | 既有「在文件管理打开」按钮；规划升级为**按文件深链**（`{path}` 解析到具体文件而非目录），重型编辑（Office / 图片处理）直接借 NAS 编辑器补足我们明确不做的部分 |
| 3 | **SMB / WebDAV 直挂** | NAS 已共享数据目录的用户 | 数据目录当本地盘挂载，用本机任意编辑器；适合批量/大文件 |

各品牌适配口径（文档引导，不做硬编码探测）：

- **飞牛 fnOS**：文件管理支持文本在线编辑；深链模板形如 `https://<nas>:5666/#/file?path={path}`（按实际版本调整）；
- **群晖 DSM**：File Station + Text Editor 套件；`/webman/3rdparty/FileStation/...` 类模板；
- **QNAP / 绿联 / 极空间**：各自文件管理 app，配置对应模板即可；
- **TrueNAS / OMV**：无内置编辑器，引导走层 3（SMB）；
- **纯 VPS**：仅层 1。

设置页与 README 给出各品牌模板示例表；未配置深链时按钮不出现（现状行为不变），配置错误 `{path}` 占位时深链按目录打开不报错。



## 3. 工程落地清单（按 CONTRIBUTING 约定）

- 后端：`routes_desktop.rs` 新增 `save_file` / `edit_backups` 系列端点 → 同步 `main.rs` 路由表与 `openapi.rs` → `cargo run -- --dump-openapi` 重新生成前端类型 → `main.rs` integration_tests 补 oneshot 测试（鉴权门 + tmp 清理 + 备份轮转断言）。
- 前端：`desktopUtils.ts` 增加 `detectEncoding/lineEnding/bom` 纯函数（单测覆盖）；FilesPanel 编辑态改造；`api.ts` 新增 saveFile/editBackups 方法。
- CI：OpenAPI 漂移检查自动把关类型同步。

## 4. 分期

- **P0（无后端改动，先落地）**：未保存守卫、Ctrl+S、CRLF/BOM 探测保留、非 UTF-8 只读降级、冲突指纹前端比对（保存前重新拉列表比对 mtime+size，不一致弹确认）。
- **P1（后端小改动）**：三步保存管道端点 + 备份轮转 + 历史列表/恢复/下载 + CodeMirror 6 懒加载编辑器。
- **P2（锦上添花）**：Markdown 分屏实时预览（markdown-it + sanitize）、JSON 一键格式化、新建文本文件、CSV 只读表格视图、预览上限放宽至 10MB。

## 5. 明确不做

- 面板内置 Office（docx/xlsx/pptx）二进制编辑：需引入重型依赖（ONLYOFFICE / LibreOffice，1.5GB+ 内存或数百 MB 镜像）且保真风险高，保持「新标签页 + NAS 文档应用 / 本机 Office 分层编辑」（见第 6 节）；
- 富文本所见即所得编辑；
- 文件锁/编辑会话管理：产品是单管理员+少量成员场景，乐观锁指纹已覆盖实际并发面；
- NAS 品牌自动探测/硬编码：模板引导即可，避免为每个 NAS 版本维护探测逻辑。

## 6. 预览增强：内联 MIME、新标签页与 Office 分层（1.2.0 snapshot 增补）

### 6.1 PDF 预览根因与修法

原实现用 `fetch(url)` + `res.blob()` + `URL.createObjectURL()` 塞进 `<iframe>`，两处同时失效：

1. 下载端点为安全复用统一返回 `application/octet-stream` + `Content-Disposition: attachment`，`res.blob()` 继承 `application/octet-stream`，Chrome 内置 PDF 查看器不渲染该 MIME（空白或直接下载）；
2. SPA 的 CSP 为 `frame-src 'self'`，默认不放行 `blob:` frame，iframe 直接被 CSP 拦掉。

修法：`GET /api/apps/{id}/export-file` 与 `shared-file` 新增 `?inline=1`，按扩展名返回准确 MIME（pdf→`application/pdf`、Office/图片/音视频同理）+ `Content-Disposition: inline` + `nosniff`；CSP 放宽为 `frame-src 'self' blob:`；前端 PDF / 图片 / 音视频统一改为同源 `inlineUrl` 直连，流式加载、零整文件内存拷贝，下载链路（`attachment`）与鉴权保持不变。

### 6.2 新标签页全屏布局

- `/file-view?app=<id>&name=<name>&scope=desktop|shared`：经 `AccessGate` 鉴权，独立于 `AppShell`，不受侧栏与桌面串流容器挤压；与弹窗共用 `FilePreviewModal`（`layout='page'`），继承文本编辑、历史回滚、Ctrl+S、Esc 分层与 `beforeunload` 未保存守卫。
- 触发策略：`previewKind === 'office'` 或文件 >32MB 时点眼睛直接新标签页打开；其余走弹窗，弹窗头部提供「新标签页打开」；`window.open` 被拦截时降级同标签页跳转。

### 6.3 Office 可行性分层结论

| 路径 | 预览 | 编辑 | 代价与适用 |
|---|---|---|---|
| 面板内置 JS 库（mammoth/SheetJS 等） | Word 文字尚可，Excel/PPT 保真差 | 不可靠 | 不采用 |
| LibreOffice headless 转 PDF | 三类高保真 | 不支持 | 镜像 +400~800MB、CPU 峰值高，仅适合只读预览刚需 |
| 独立 ONLYOFFICE Document Server | 三类高保真 | 三类高保真 + 协同，回调写回原文件 | 约 1.5~2.5GB 内存；NAS 内存吃紧时建议另置机器，可作为可选 compose profile 扩展 |
| **复用 NAS 自带 Office / 文件管理 + SMB/WebDAV** | 飞牛 fnOS「Office 应用 / 预览应用」已支持 Word/Excel/PPT 在线预览与编辑 | 同左；或 SMB 直挂后用本机 WPS/Office 编辑，容器内实时生效 | **零新增容器，推荐** |

本版本落地第 4 层：`GET /api/apps/{id}/host-dir` 增加 `?name=&scope=`（文件名白名单 + scope 校验防穿越），返回具体文件的宿主路径与 `ZW_HOST_FILEAPP_URL` 深链；Office 预览页据此提供「在 NAS 文件管理中打开 / 编辑」「下载后用本机 Office / WPS 编辑」，未配置深链时给出 `ZW_HOST_FILEAPP_URL` 与 SMB/WebDAV 引导。若后续需要面板内自有 Office 编辑，再以可选 ONLYOFFICE 服务接入，不影响现有分层。

### 6.4 打开方式映射与飞牛深链实探（1.2.0 snapshot 增补二）

**打开方式映射（`openModes(name)`，按扩展名）**：每个文件可有一种或多种打开方式，预览头部以分段按钮切换，第一位为默认：

| 扩展名 | 打开方式 | 实现 |
|---|---|---|
| md / markdown | 渲染（默认）/ 文本 | marked（懒加载独立 chunk）→ `sandbox=""` 沙箱 iframe，脚本与导航全禁 |
| html / htm | 网页（默认）/ 文本 | 文本 → `text/html` Blob → `sandbox="allow-scripts allow-popups"`（opaque origin，脚本可跑但触不到面板 Cookie/接口） |
| svg | 预览（默认）/ 文本 | 图像与 XML 文本双形态 |
| 其余文本 | 文本 | 查看 + CodeMirror 编辑 |
| 图片 / PDF / 音视频 | 预览 | 同源 inline 端点流式加载 |
| Office | 外部编辑器分层 | 见 6.3；`blob.bin` 等无模式，提示下载 |

**飞牛 fnOS 深链实探结论**（对本机 fnOS 6.x 网关逆向确认，非社区猜测）：

- 系统 web 桌面 = nginx 5666 网关 SPA，启动时解析 `location.hash` 中 `?` 后参数调用 `openApp(appName, {params})`；系统文件管理应用名为 `trim.file-manager` → 深链 `http://<NAS>:5666/#/trim.file-manager?path=<URL编码绝对路径>`。
- 第三方应用经 `/app/<appname>/` 由 trim_http_cgi 分发（需浏览器已有 fnOS 登录会话）；`app/ui/index.cgi` 直接输出 SPA HTML，SPA 用 `URLSearchParams` 读 `path` → 万能编辑器（all.editor v2.1.5，内置 OnlyOffice 内核，支持 doc/docx/xls/xlsx/ppt/pptx + pdf + 几十种文本/代码格式预览与编辑）深链 `http://<NAS>:5666/app/all.editor/index.cgi?path=<URL编码绝对路径>`。
- 记事本（techfunway-notepad）为多用户笔记应用、自管存储，不适合打开 NAS 任意文件，不适配。

**管理端配置（系统管理 → 运维 → 文件打开方式）**：

- `GET/POST /api/admin/file-open-config`（系统管理员）：`webTemplate` / `smbTemplate` / `fileTemplate`，占位符 `{path}`=绝对路径、`{rel}`=去前导 `/` 的路径、`{name}`=文件名；http/https 模板占位符自动 URL 编码，smb/file 保持原样。校验：仅允许 `http:// https:// smb:// file://` 前缀、禁 `..`、≤500 字符。持久化于数据目录 `file-open-config.json`。
- 预设按钮一键填入：飞牛·万能编辑器 / 飞牛·系统文件管理（基于面板当前访问地址自动推导 NAS 主机）/ Mac SMB / Windows 资源管理器；`ZW_HOST_FILEAPP_URL` 环境变量仍作 web 深链兜底，配置面板值优先。
- `GET /api/apps/{id}/host-dir` 返回 `url / smb / win / name` 多候选，Office 预览页按客户端 OS 呈现对应入口并提示 smb/file:// 可能被浏览器拦截；未配置时提示「前往系统管理 → 运维 → 文件打开方式」。

**新标签页修复**：`window.open(url, '_blank', 'noopener')` 按规范恒返回 `null`，旧实现误判「被拦截」降级 `window.location.assign`，导致原页面也跳转；已改为锚点元素点击（`target=_blank` + `rel=noopener noreferrer`）打开。

### 6.5 远程域名陷阱修正与列宽优化（1.2.0 snapshot 增补三）

**FN Connect 远程代理域名不能做深链主机（实测）**：`https://<id>-0.<xxx>.fnos.net` 是 fn Connect 隧道，只代理面板应用，访问 `/app/all.editor/…` 直接 403「FN Connect 访问提示」；且面板端口（如 2888x）上的 `/app/*` 会落到面板 SPA 而非飞牛 5666 网关。第一版预设用「面板当前访问地址」推导深链主机，远程访问与局域网访问两种场景下都会得到不可用的链接。修正：

- 配置页新增 **NAS 地址** 输入框（默认当前访问主机名）：检测到 `*.fnos.net` 立即红色提示改为局域网 IP；网页预设一律推导为 `http://<NAS地址>:5666/…`（自动补飞牛网关端口，不再复用面板端口），SMB/file 预设取 NAS 地址主机名。
- Office 预览页运行时检测：深链主机名与面板相同且为 `*.fnos.net` 时，在页面内给出红色警告与修复路径，不再让用户点了链接才看到 403。
- 正确用法：局域网内浏览器访问面板 → NAS 地址填局域网 IP（如 192.168.31.160）→ 点预设保存。

**文件面板列宽与文件名显示**：`.iv-files` 330px → 420px；`.files-name` 单行省略 → 最多两行折行（`-webkit-line-clamp: 2` + `word-break: break-all`），完整名悬停 title 可见。

### 6.6 外网（FN Connect 统一代理）深链实测（1.2.0 snapshot 增补四）

**结论：外网 Office 深链可行，目标是 FN Connect 桌面主域名**。实测区分两种 fnos.net 域名形态（`app/ui/src/pages/fnConnect.ts`）：

- **桌面主域名 `<user>.fnos.net`**（如 zx6658.fnos.net）：FN Connect 统一代理整个 5666 web 网关，`/app/all.editor/index.cgi`、`/#/trim.file-manager` 全部可达（未登录时返回应用层「invalid token」，浏览器登录桌面后即可），https 443 直达、**不能拼 ：5666**；外网 Office 深链用这个。
- **面板应用隧道子域名 `<hash>-<n>.<user>.fnos.net`**（如 863e…-0.zx6658.fnos.net）：只代理面板应用，访问网关一律 403「FN Connect 访问提示」，不能做深链主机。

实现：配置页 NAS 地址默认值遇到隧道子域名自动降级为桌面主域名；`webOriginOf` 对 fnos.net 主域名生成 `https://` 无端口、对局域网 IP 生成 `http://:5666`；Office 预览页只对隧道子域名告警，桌面主域名不再误报。生产配置已改为 `https://zx6658.fnos.net/app/all.editor/index.cgi?path={path}`（局域网 + 外网统一走代理）。

### 6.7 host-dir 宿主路径兜底修复（1.2.0 snapshot 增补五）

**未设 ZW_DATA_ROOT 的部署（如 fnOS 生产）host-dir 恒为空**：`app_host_data_dir` 只覆盖 bind 型卷场景，普通命名卷（Docker 自动建在 `{docker_root}/volumes/<卷>/_data`）返回 None，Office 预览页因此永远显示「尚未配置外部编辑器」，外链按钮不出现。修复：

- `app_host_data_dir` 在 ZW_DATA_ROOT 分支失败后，经 Docker API `inspect_volume` 取 **local 驱动卷的 Mountpoint**（即宿主真实路径，如 `/vol1/docker/volumes/<卷>/_data`）作为兜底，仅信任 `driver=local` 且路径以 `/` 开头；
- 顺带修正 ZW_DATA_ROOT 分支与 provision 的口径不一致（建卷 device=`{root}/{卷名}`，host-dir 原来算成 `{root}/volumes/{卷名}`）。

另：`/file-view` 是面板自身路由，只存在于面板地址（含 FN Connect 面板隧道子域名）上；在飞牛桌面主域名下访问必然 404——外链的正确用法是在面板 Office 预览页点「在外部编辑器（网页）中打开」，由 host-dir 按模板生成桌面主域名深链，而不是手改面板 URL。

### 6.8 host-dir 宿主路径口径修复：深链 not found（1.2.0 snapshot 增补六）

6.7 兜底上线后按钮出现、能跳到万能编辑器了，但编辑器报 **not found**：`host-dir` 的路径口径错了两处——

- **desktop**：数据卷在微信容器内整体挂 `/config`（`volume.rs VOL_ROOT`），容器 `/config/Desktop/x` 对应宿主 `<卷挂载点>/Desktop/x`；此前拼成 `<挂载点>/config/Desktop/x`，多了一层 `config/`，宿主上不存在该路径 → 深链必然 not found。修复：`vol_sub(TRANSFER_DIR)` = `TRANSFER_DIR.strip_prefix("/config")` = `Desktop`（ZW_DATA_ROOT bind 型卷同口径：bind 源直接映射 `/config`）。
- **shared**：`/shared` 是独立 bind（`ZW_SHARED_DIR[/created_by] → /shared`），与数据卷无关；此前拼成「卷挂载点 + /shared」。修复：取 `expected_shared_bind` 的 bind 源（`shared_host_dir`）；未配置共享时返回 None，前端优雅降级不出死链。

生产实测（fnOS，卷挂载点 `/vol1/docker/volumes/<卷>/_data`）：修复前深链 `path=…/_data/config/Desktop/金保信.docx` → not found；修复后 `path=…/_data/Desktop/金保信.docx` → 万能编辑器正常打开。回归测试 `vol_sub_strips_config_prefix_not_keeps_extra_level` / `shared_host_dir_uses_bind_source_not_volume_mountpoint`。

另：版本保护 `guard_not_downgrade` 对同版本重复升级会拦截，snapshot 迭代用 CI 构建的 `dev-<sha7>` tag（不可解析版本放行）或递增 `-snapshot.N` 序号。

### 6.9 内置 Office 编辑器（ranuts/document 同源 iframe；替代跨域深链）

**为什么换方案**：all.editor 深链依赖 `/app/<app>/` 路由 + `fnos-token` + 飞牛 `multiple-download` 服务。实测 FN Connect 边缘代理对**已登录会话**的 `/app/*` 请求直接 404（NAS 侧 trim_http_cgi / multiple-downloads 均无任何日志，请求根本没到达 NAS），远程场景无法闭环；不带登录态的请求反而能透传到 NAS（返回 invalid token）。已排除：深链格式正确（编辑器 UI 会读 `?path=`）、文件路径正确（CGI 直读实测 OK）、multiple-download 白名单（正则 `^/volN/` 放行 /vol1）。

**新方案**：开源编辑器（OnlyOffice 本地 wasm 版，AGPL-3.0，ghcr.io/ranuts/document）作为**插件式静态站点**部署在面板 `web-dist/editor/`，由 `/editor` 路由（`editor_entry`）同源承载；`/file-view` 对 Office 文件内嵌 iframe：`document:open-buffer` 注入文件字节（面板 `export-file?inline=1` 拉取），`document:saved` 回调写回面板安全保存管道（expect 指纹冲突保护 + 空闲自动保存）。局域网与远程（隧道子域名）行为一致，不再依赖 NAS 应用深链。

**要点**：
- COOP=same-origin + COEP=require-corp 只加在 `/editor` 与 `/file-view`（wasm 线程依赖 SharedArrayBuffer，顶层页面必须隔离）；`/editor*` 跳过面板 CSP（编辑器自带 meta CSP 含 wasm-unsafe-eval，交集会拦 wasm）。
- 安装为后台任务：`POST /api/admin/office-editor/install` 拉取 `ghcr.io/ranuts/document:latest` → 临时容器 → bollard `download_from_container` 取 /public tar → `tar_read::extract_reader` 解包到 `web-dist/editor/`（路径穿越防护）。默认不随面板镜像分发（约 431MB），管理员在文件库按需一键安装。
- 入口：文件库面板 →「打开方式」（内置编辑器启用开关 + 一键安装 + 外部编辑器深链配置），系统管理旧入口移除。
- 保存上限 `EDIT_SAVE_LIMIT` 10MB → 100MB（整份二进制文档流式落盘，不占内存）。
- 端到端验证与三处启动阻断修复（6.9.1，Playwright 真浏览器逐一定位）：
  1. **嵌套 iframe 被 COEP 拦截**：COEP=require-corp 父文档下嵌套 iframe（navigable）**即使同源**也必须自带 COEP 头，内层 OnlyOffice（`/editor/web-apps/**`，由 `document:opened` 后动态创建）被 `ERR_BLOCKED_BY_RESPONSE` 拦截；仅补 CORP 无效。修复：`/editor` 前缀全部响应统一 COEP=require-corp + CORP=same-origin（`is_editor_scope`），顶层导航文档（/editor、/editor/、/file-view）额外 COOP。SAB 继承不受影响（实测 coi/sab 全 true）。
  2. **X2T 转换 worker 路径落空**：编辑器 bundle 硬编码根绝对路径 `/sdkjs/common/wasm/x2t/x2t.worker.js`，不挂 `/editor` 前缀；不路由则落 SPA 回退返回 text/html → "X2T module failed to instantiate: worker error"。修复：`nest_service("/sdkjs", ServeDir(editor/sdkjs))`（nest 自动剥前缀；route_service + 通配会把整个路径再拼进 root 导致 404）。
  3. **wasm 魔数错误**：分发包 `x2t.wasm.br` 实为 **gzip**（魔数 1f 8b），客户端 fetch 后直接把响应体喂 `WebAssembly.instantiateStreaming`、不做任何解压（官方站靠 Cloudflare 声明 `Content-Encoding` 让浏览器透明解码）。修复：对 `.br` 响应声明 `Content-Encoding: gzip`，浏览器自动解出 wasm。
  4. **document:ready 竞态**：编辑器的 ready 事件挂 window load，而 message 监听在异步初始化后才注册；缓存命中时 load 先到，ready 永远不发出。且重发 open-buffer 会以 "Document open superseded" 取消在途打开。前端握手改为 `document:get-state` 轮询（处理器可响应即就绪）→ 单次 open-buffer → 45s 超时重试（≤3 次）→ 就绪超时报错。
  验证结果（局域网 28888 生产容器）：docx 完整渲染（中文工具栏 + 文档内容）、保存接口 `/api/apps/{id}/save-file` 200、UI 状态"已保存"。
