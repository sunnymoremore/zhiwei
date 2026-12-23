# 跨版本升级与数据迁移保障

适用范围：1.0.x → 1.1.x → 1.2.x（含 snapshot）的面板自升级 / 手动升级与回滚。

## 1. 各版本存储形态

| 版本 | 主存 | JSON 文件 | 说明 |
|---|---|---|---|
| 1.0.0 / 1.0.1 | `registry.json` 等 6 个 JSON 文件 | 主存 | `ZW_STORE` 缺省 `json`；不读 SQLite |
| 1.1.0 / 1.2.0 | SQLite（`zhiwei.sqlite`） | 每次写入同步镜像 | `ZW_STORE` 缺省 `sqlite`；先写库（失败=真错误），再镜像写 JSON（失败仅告警） |

六个文档名自 1.0.0 起从未改动（由 `store/json.rs::file_for` 钉死并有单测）：

| 文档 | 文件名 |
|---|---|
| registry | `registry.json` |
| scheduled | `scheduled-sends.json` |
| history | `auto-reply-history.json` |
| style | `style-samples.json` |
| sessions | `auth-sessions.zw.json` |
| clipboard | `clipboard-history.zw.json` |

## 2. 1.0.0 直接升 1.2.0 会发生什么

无需逐版本逐级升级，首启自动完成迁移：

1. **隔离 Node 遗留库**：`store::quarantine_legacy()` 检查 `zhiwei.sqlite` 的 `schema_version` 与 `docs.updated_at` 列；不符合本系统 schema（例如 Node 时代同名库）即改名归档为 `zhiwei.sqlite.node-legacy-<时间戳>`，连 `-wal`/`-shm` 一并归档，避免误读旧数据。
2. **建新库**：`SqliteDocStore::open()` 建表并写入 `schema_version`。
3. **从 JSON 导入**：`import_from_json()` 遍历上述 6 个 JSON 文件，原样写入 SQLite `docs` 表，并以「JSON 文件内容 sha256」记录 `import:<doc>` 水印；损坏的 JSON 告警跳过、不覆盖、不删原件。
4. **业务读写切换**：各业务域检测到 `global_sqlite()` 后优先读 SQLite；写入时先写 SQLite，再原子写同名 JSON 镜像。因此**任意时刻回退到 1.0.x/1.0.1，读到的都是最新 JSON 数据**。

跨版本字段兼容性核查：`1.0.0..v1.2.0` 期间所有业务域均以 `serde_json::Value` 存取，无新增必填字段、无破坏性 schema 变更；变更集中在存储后端接线（`store/mod.rs`、`store/sqlite.rs` 与各域的双写分支）。回归用例 `direct_1_0_0_to_1_2_0_json_to_sqlite_migration` 以 1.0.0 全套 6 个 JSON 文件 + Node 遗留库演练直跳迁移，断言 6 份数据完整导入且遗留库被隔离。

## 3. 升级前与回滚保障

### 3.1 升级前自动记录（每次自升级都会执行）
- **稳定版镜像记录**：`panel-upgrade-history.json`（随数据卷持久化）。当前运行正式版时更新 `stable_version` / `stable_image`；当前已是 snapshot 时沿用上一次记录的稳定版；若历史为空（存量 snapshot 实例），自动从本地镜像清单或远端 tag 补录最高正式版。本地缺失该稳定版镜像时升级前 best-effort 预拉，保证失败自动回滚能直接回到稳定版。同时记录 `previous_version` / `previous_image`。
- **数据快照**：把 6 个 JSON 文档复制到 `<数据目录>/.zw-pre-upgrade/<时间戳>/`，保留最近 3 份。正常回滚**不自动还原快照**（避免丢掉 snapshot 期间的新数据）；只有在确认新版本做过破坏性数据迁移时，才需要人工从快照还原。

### 3.2 失败自动回滚
updater 在新面板未通过「健康 + HTTP 探活」稳定窗口时触发自动回滚：
- 目标为 **snapshot** 且记录了升级前稳定版镜像 → **优先回滚到稳定版**；
- 稳定版候选不可用（本地镜像缺失等）→ 自动回退 `old_image_id`（升级前镜像，预构建规格秒级恢复）；
- 全部失败才写 `failed` 状态，提示手动 `docker compose up -d` 恢复。

### 3.3 手动回滚到稳定版
运行 snapshot 时，关于页出现「**回滚到稳定版**」按钮（仅管理员），对应 `POST /api/admin/panel/rollback-stable`：读取升级历史中的稳定版 tag，按确切版本拉取并重建面板，**允许降级**（显式跳过 `guard_not_downgrade`），无需还原数据。若历史中无稳定版记录，会明确报错并引导使用「指定版本升级」。

### 3.4 为什么回滚通常不需要还原数据
1.1.0 起所有写入都同步 JSON 镜像，1.0.x 与 1.1.x/1.2.x 读取同一套 JSON 结构；SQLite 只是主存副本。回滚到旧版时旧版读 JSON、继续写 JSON；再次升级到新版时，`import_from_json` 的**内容哈希水印**会发现 JSON 变化并重新导入，回滚期间的增量不会丢失。

## 4. 残余风险与运维建议

- **JSON 镜像写失败仅告警**：主存已写入故数据安全，但若磁盘持续满导致镜像长期落后，期间回退旧版会读到偏旧 JSON。升级前确保数据卷有足够空间。
- **升级前整卷备份**：`panel-upgrade-history.json` 与 `.zw-pre-upgrade/` 都在数据卷内，随整卷备份一起保留；重大版本升级前仍建议手动整卷备份一次。
- **首次大版本跨跳后的核验**：查看面板日志中的 `[store] 已从 ... 导入 ... 到 SQLite` 与 `schema_version`，确认 6 个文档均已导入、管理员账号与应用列表完整。
- **snapshot 仅手动更新**：检查更新与自动升级只认正式版；snapshot 迭代和回滚都必须通过确切版本 tag 手动执行。
