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
