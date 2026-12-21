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

## 3. 工程落地清单（按 CONTRIBUTING 约定）

- 后端：`routes_desktop.rs` 新增 `save_file` / `edit_backups` 系列端点 → 同步 `main.rs` 路由表与 `openapi.rs` → `cargo run -- --dump-openapi` 重新生成前端类型 → `main.rs` integration_tests 补 oneshot 测试（鉴权门 + tmp 清理 + 备份轮转断言）。
- 前端：`desktopUtils.ts` 增加 `detectEncoding/lineEnding/bom` 纯函数（单测覆盖）；FilesPanel 编辑态改造；`api.ts` 新增 saveFile/editBackups 方法。
- CI：OpenAPI 漂移检查自动把关类型同步。

## 4. 分期

- **P0（无后端改动，先落地）**：未保存守卫、Ctrl+S、CRLF/BOM 探测保留、非 UTF-8 只读降级、冲突指纹前端比对（保存前重新拉列表比对 mtime+size，不一致弹确认）。
- **P1（后端小改动）**：三步保存管道端点 + 备份轮转 + 历史列表/恢复/下载 + CodeMirror 6 懒加载编辑器。
- **P2（锦上添花）**：Markdown 分屏实时预览（markdown-it + sanitize）、JSON 一键格式化、新建文本文件、CSV 只读表格视图、预览上限放宽至 10MB。

## 5. 明确不做

- Office（docx/xlsx/pptx）编辑：需引入重型依赖且保真风险高，保持「只预览/下载」；
- 富文本所见即所得编辑；
- 文件锁/编辑会话管理：产品是单管理员+少量成员场景，乐观锁指纹已覆盖实际并发面。
