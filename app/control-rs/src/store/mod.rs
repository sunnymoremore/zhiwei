//! 持久层抽象：把「具名文档存在哪、怎么写」从「业务怎么用」里分离出来。
//!
//! 当前阶段（S2/S3）：
//!  - `ZW_STORE=sqlite`（缺省）→ SQLite 为主存，6 份具名文档由各业务域双写 JSON 镜像，
//!    启动自动从 JSON 导入（哈希水印幂等），FTS5 全文索引 + migrations 版本升级；
//!  - `ZW_STORE=json` → 纯 JSON 主存，用于回退与对照。
//! 坚持「先并存、再切默认」，保证任意时刻可回退到 JSON 且不丢数据。
//!
//! 文档名与现网文件名一一对应（见 `json::file_for`），将来切后端等于换实现、不换路径，
//! 备份口径（整目录拷贝面板数据目录）与人工排查习惯都不变。
use crate::config::Config;
use crate::error::ApiResult;
use serde_json::Value;
use std::path::Path;
use std::sync::{Arc, OnceLock};

pub mod json;
pub mod sqlite;

/// registry 主档（users / apps / settings 同处一份文档，与现网 registry.json 同构）。
pub const DOC_REGISTRY: &str = "registry";
/// 定时发送任务。
pub const DOC_SCHEDULED: &str = "scheduled";
/// 自动回复审计历史。
pub const DOC_HISTORY: &str = "history";
/// 说话风格样本。
pub const DOC_STYLE: &str = "style";
/// 登录会话。
pub const DOC_SESSIONS: &str = "sessions";
/// 剪贴板历史索引。
pub const DOC_CLIPBOARD: &str = "clipboard";

/// 已知文档（S2 逐域接管时的清单，也用于导入/校验遍历）。
pub const ALL_DOCS: [&str; 6] = [
    DOC_REGISTRY,
    DOC_SCHEDULED,
    DOC_HISTORY,
    DOC_STYLE,
    DOC_SESSIONS,
    DOC_CLIPBOARD,
];

/// 具名文档存储。实现必须线程安全（被 `Arc` 持有于 `AppState`）。
pub trait DocStore: Send + Sync {
    /// 后端标识，写进启动日志与 journal，便于事后判断某个实例当时用的是哪套。
    fn backend(&self) -> &'static str;

    /// 读取文档；`None` 表示该后端里还没有这份数据（不同于「内容是 null」）。
    fn load_doc(&self, doc: &str) -> ApiResult<Option<Value>>;

    /// 写入文档，要求原子且持久（实现内部负责 fsync / 事务提交）。
    fn save_doc(&self, doc: &str, value: Value) -> ApiResult<()>;

    /// 该文档是否已存在（导入/校验用）。
    fn has_doc(&self, doc: &str) -> ApiResult<bool> {
        Ok(self.load_doc(doc)?.is_some())
    }
}

/// 全局 SQLite 句柄（ZW_STORE=sqlite 时由 open() 装配；json / 测试内存模式为 None）。
/// 业务域以它判定「主存 = sqlite、JSON 文件 = 镜像」；None 时业务域保持原有文件行为零改动。
static SQLITE_GLOBAL: OnceLock<Option<std::sync::Arc<sqlite::SqliteDocStore>>> = OnceLock::new();

/// sqlite 主存模式的全局句柄；None 表示当前以 JSON 为主存。
pub fn global_sqlite() -> Option<&'static std::sync::Arc<sqlite::SqliteDocStore>> {
    SQLITE_GLOBAL.get().and_then(|o| o.as_ref())
}

/// 隔离外来 / 遗留 SQLite 库（Node 时代的 zhiwei.sqlite 与本系统同路径同名，但 docs 表列不同）。
/// 判据（打不开 / 读不到 schema_version / 版本不符 / docs 缺 updated_at 列，任一即归档）：
/// 若直接在其上 CREATE TABLE IF NOT EXISTS，同名旧表不会被重建，写入会报错，
/// 更危险的是导入逻辑会误判「数据已存在」而跳过 → 面板启动即读到 Node 时代的旧数据。
fn quarantine_legacy(path: &Path) {
    use rusqlite::OpenFlags;
    if !path.exists() {
        return;
    }
    let ours = (|| -> Option<bool> {
        let c = rusqlite::Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
        let ver: String = c
            .query_row("SELECT v FROM meta WHERE k = 'schema_version'", [], |r| r.get(0))
            .ok()?;
        let n: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('docs') WHERE name = 'updated_at'",
                [],
                |r| r.get(0),
            )
            .ok()?;
        // 本系统 v1/v2 库都要认作自家库（v1 打开时自动迁移到 v2 并回填 FTS），
        // 只有非数字版本 / 无 meta 表 / docs 缺 updated_at 列的 Node 遗留库才归档。
        let ver_num: i32 = ver.parse().ok()?;
        let cur: i32 = sqlite::SCHEMA_VERSION.parse().unwrap_or(2);
        Some(ver_num > 0 && ver_num <= cur && n > 0)
    })()
    .unwrap_or(false);
    if ours {
        return;
    }
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("zhiwei.sqlite");
    let ts = chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f");
    let dest = path.with_file_name(format!("{name}.node-legacy-{ts}"));
    match std::fs::rename(path, &dest) {
        Ok(_) => {
            // WAL / SHM 伴生文件一并归档
            for ext in ["-wal", "-shm"] {
                let side = std::path::PathBuf::from(format!("{}{ext}", path.display()));
                if side.exists() {
                    let _ = std::fs::rename(&side, side.with_file_name(format!("{name}.node-legacy-{ts}{ext}")));
                }
            }
            crate::journal::append_panel(
                "INFO",
                &format!("[store] 检测到非本系统 SQLite 库（Node 遗留），已归档为 {}，将建新库并从 JSON 导入", dest.display()),
            );
        }
        Err(e) => {
            // 归档失败绝不带病开库：后续 open 会因旧表结构冲突显式报错，由运维介入
            crate::journal::append_panel(
                "ERROR",
                &format!("[store] 遗留 SQLite 库归档失败（{e}），拒绝在其上开库：{}", path.display()),
            );
        }
    }
}

/// sqlite 模式首次启动：逐域从 JSON 导入（sqlite 里还没有该文档时才导）。
/// 幂等：已有文档一律跳过；JSON 缺失 / 为空 → 跳过；JSON 损坏 → 告警并跳过（保持文件为准，不吞数据）。
/// 导入水印 meta 键前缀：`import:<doc>` 存上次导入的 JSON 文件内容哈希。
/// 只用「文件内容没变」做跳过判据，而不是「sqlite 里已有文档」——
/// 回滚场景（1.1.0 导入过 → 回退 1.0.1 继续写 JSON → 再次升级）sqlite 里
/// 是旧快照，按「已存在就跳过」会把回滚期间的 JSON 增量永久丢掉。
fn import_watermark_key(doc: &str) -> String {
    format!("import:{doc}")
}

fn json_sha256(raw: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(raw.as_bytes());
    format!("{:x}", h.finalize())
}

fn import_from_json(s: &sqlite::SqliteDocStore, data_dir: &Path) {
    for doc in ALL_DOCS {
        let Ok(path) = json::JsonDocStore::file_for(data_dir, doc) else { continue };
        let Ok(raw) = std::fs::read_to_string(&path) else { continue };
        if raw.trim().is_empty() {
            continue;
        }
        // 幂等：文件内容与上次导入一致（哈希相同）才跳过；内容变了就重新导入。
        // 同一文档反复导入是覆盖写（save_doc），sqlite 主存与 JSON 镜像天然收敛。
        let hash = json_sha256(&raw);
        match s.get_meta(&import_watermark_key(doc)) {
            Ok(Some(prev)) if prev == hash => continue,
            Ok(_) => {}
            Err(e) => {
                tracing::error!("[store] 读取 {doc} 导入水印失败，跳过导入：{e}");
                continue;
            }
        }
        let v: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("[store] {} 损坏（{e}），跳过 {doc} 导入，保持文件为准", path.display());
                continue;
            }
        };
        match s.save_doc(doc, v) {
            Ok(_) => {
                if let Err(e) = s.set_meta(&import_watermark_key(doc), &hash) {
                    tracing::error!("[store] 写入 {doc} 导入水印失败：{e}（下次启动会重新导入，幂等无害）");
                }
                crate::journal::append_panel("INFO", &format!("[store] 已从 {} 导入 {doc} 到 SQLite", path.display()))
            }
            Err(e) => tracing::error!("[store] 导入 {doc} 到 SQLite 失败：{e}"),
        }
    }
}

/// 按配置打开后端。`sqlite` 只负责开库建表；失败必须回显给运维，
/// 不允许静默退化为 json —— 那会让「以为在用数据库、其实在用文件」这种状态难以察觉。
pub fn open(config: &Config) -> ApiResult<Arc<dyn DocStore>> {
    use crate::config::StoreBackend;
    let store: Arc<dyn DocStore> = match config.store_backend {
        StoreBackend::Json => Arc::new(json::JsonDocStore::new(config.data_dir.clone())),
        StoreBackend::Sqlite => {
            quarantine_legacy(&config.sqlite_file());
            let s = Arc::new(sqlite::SqliteDocStore::open(&config.sqlite_file())?);
            import_from_json(&s, &config.data_dir);
            // 测试进程不装配全局句柄：测试各自开临时库又随手删目录，
            // 若污染全局句柄会让其它测试的 sqlite 主存写入失败（生产语义正确、测试互踩）。
            // 生产 main.rs 恰好只 open 一次，句柄随进程生效。
            if !cfg!(test) {
                let _ = SQLITE_GLOBAL.set(Some(s.clone()));
            }
            s
        }
    };
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, StoreBackend};
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn tmp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("zw-store-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn open_respects_backend_selection() {
        let mut cfg = Config::with_data_dir(tmp_dir("select"));
        assert_eq!(cfg.store_backend, StoreBackend::Json);
        assert_eq!(open(&cfg).unwrap().backend(), "json");
        cfg.store_backend = StoreBackend::Sqlite;
        assert_eq!(open(&cfg).unwrap().backend(), "sqlite");
        let _ = std::fs::remove_dir_all(&cfg.data_dir);
    }

    /// 两个后端对同一份 Value 的存取必须等价——这是将来逐域切流能对得上账的前提。
    #[test]
    fn both_backends_round_trip_identically() {
        let dir = tmp_dir("equiv");
        let mut cfg = Config::with_data_dir(dir.clone());
        let sample = json!({
            "schema": "zhiwei-1",
            "apps": [{ "id": "a1", "name": "微信", "containerName": "zhiwei-app-a1", "nightRestart": null }],
            "settings": { "autoReply": { "a1": { "enabled": true, "whitelist": ["爸", "工作群"] } } },
        });
        for backend in [StoreBackend::Json, StoreBackend::Sqlite] {
            cfg.store_backend = backend;
            let s = open(&cfg).unwrap();
            s.save_doc(DOC_REGISTRY, sample.clone()).unwrap();
            let back = s.load_doc(DOC_REGISTRY).unwrap().expect("刚写入必须读得到");
            assert_eq!(back, sample, "后端 {} 往返不一致", s.backend());
            assert!(s.has_doc(DOC_REGISTRY).unwrap());
            assert!(s.load_doc(DOC_HISTORY).unwrap().is_none(), "未写过的文档必须是 None 而不是 null");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 每个登记过的文档都必须有唯一的目标文件。
    /// 防的是 S2 逐域接线时的静默丢数据坑：加了文档常量却没在 file_for 登记文件名，
    /// 或两个文档撞同一个文件——那时写入会互相覆盖且毫无报错。
    #[test]
    fn every_registered_doc_maps_to_a_unique_file() {
        use std::collections::HashSet;
        let mut seen = HashSet::new();
        for doc in ALL_DOCS {
            let path = json::JsonDocStore::file_for(Path::new("/data"), doc)
                .unwrap_or_else(|e| panic!("文档 {doc} 未在 json::file_for 登记：{e}"));
            assert!(seen.insert(path.clone()), "文档 {doc} 与其它文档共用 {path:?}，写入会互相覆盖");
        }
        assert_eq!(seen.len(), ALL_DOCS.len());
    }

    /// Node 遗留库必须被隔离归档，且 JSON 数据被完整导入新库。
    /// 防的是最危险的启动事故：遗留 zhiwei.sqlite 与新库同路径，若不隔离，
    /// 导入逻辑会误判「数据已存在」跳过导入 → 面板启动即读到 Node 时代旧数据。
    #[test]
    fn legacy_node_db_is_quarantined_and_json_imported() {
        use rusqlite::Connection;
        let dir = tmp_dir("quarantine");
        let data = json!({ "schema": "zhiwei-1", "users": [{ "username": "admin" }], "apps": [] });
        std::fs::write(dir.join("registry.json"), serde_json::to_string(&data).unwrap()).unwrap();
        // 伪造 Node 遗留库：docs(name, data) 无 updated_at 列，塞入过期假数据
        {
            let conn = Connection::open(dir.join("zhiwei.sqlite")).unwrap();
            conn.execute_batch("CREATE TABLE docs (name TEXT PRIMARY KEY, data TEXT NOT NULL);").unwrap();
            conn.execute("INSERT INTO docs(name, data) VALUES('registry', '{\"stale\": \"node-era\"}')", []).unwrap();
        }
        let mut cfg = Config::with_data_dir(dir.clone());
        cfg.store_backend = StoreBackend::Sqlite;
        let s = open(&cfg).unwrap();
        // 遗留库已归档（不在原路径），假数据没有进入新库
        let back = s.load_doc(DOC_REGISTRY).unwrap().expect("JSON 数据必须已导入");
        assert_eq!(back, data, "必须导入的是 JSON 现网数据，而不是 Node 遗留库旧数据");
        let archived: Vec<_> = std::fs::read_dir(&dir).unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".node-legacy-"))
            .collect();
        assert_eq!(archived.len(), 1, "遗留库必须被改名归档");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 1.0.0 直接跨版本升到 1.2.0 的迁移演练：1.0.0 是纯 JSON 主存（6 个文件），
    /// 1.1.0 起 SQLite 为默认主存。首启必须把 6 份 JSON 原样导入 SQLite，且不受
    /// Node 时代同名遗留 zhiwei.sqlite 干扰；之后 SQLite 与 JSON 镜像双写，
    /// 因此回退 1.0.0/1.0.1 再升级也不会丢数据。
    #[test]
    fn direct_1_0_0_to_1_2_0_json_to_sqlite_migration() {
        use rusqlite::Connection;
        let dir = tmp_dir("jump100");
        let samples = [
            (DOC_REGISTRY, "registry.json", json!({"schema": "zhiwei-1", "users": [{"username": "admin"}], "apps": [{"id": "a1", "name": "微信"}]})),
            (DOC_SCHEDULED, "scheduled-sends.json", json!({"a1": [{"id": "s1", "text": "早安"}]})),
            (DOC_HISTORY, "auto-reply-history.json", json!({"a1": [{"msg": "hi"}]})),
            (DOC_STYLE, "style-samples.json", json!({"a1": [{"style": "温和"}]})),
            (DOC_SESSIONS, "auth-sessions.zw.json", json!({"tok": {"username": "admin"}})),
            (DOC_CLIPBOARD, "clipboard-history.zw.json", json!({"items": [{"text": "hello"}]})),
        ];
        for (_, file, val) in &samples {
            std::fs::write(dir.join(file), serde_json::to_string(val).unwrap()).unwrap();
        }
        // Node 时代遗留同名库（结构不同），必须被隔离而不是被误读
        {
            let conn = Connection::open(dir.join("zhiwei.sqlite")).unwrap();
            conn.execute_batch("CREATE TABLE docs (name TEXT PRIMARY KEY, data TEXT NOT NULL);").unwrap();
            conn.execute("INSERT INTO docs(name, data) VALUES('registry', '{\"stale\": true}')", []).unwrap();
        }
        let mut cfg = Config::with_data_dir(dir.clone());
        cfg.store_backend = StoreBackend::Sqlite;
        let s = open(&cfg).unwrap();
        for (doc, _, expected) in &samples {
            assert_eq!(s.load_doc(doc).unwrap().as_ref(), Some(expected), "文档 {doc} 必须完整迁移到 SQLite");
        }
        let c = Connection::open(dir.join("zhiwei.sqlite")).unwrap();
        let ver: String = c.query_row("SELECT v FROM meta WHERE k = 'schema_version'", [], |r| r.get(0)).unwrap();
        assert_eq!(ver, sqlite::SCHEMA_VERSION);
        assert!(std::fs::read_dir(&dir).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains(".node-legacy-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v1 本系统库（schema_version=1）升级时必须原地迁移，不得被误判为 Node 遗留库归档。
    #[test]
    fn v1_sqlite_db_is_migrated_in_place_not_quarantined() {
        use rusqlite::Connection;
        let dir = tmp_dir("v1-inplace");
        let data = json!({ "schema": "zhiwei-1", "users": [{ "username": "admin" }], "apps": [] });
        std::fs::write(dir.join("registry.json"), serde_json::to_string(&data).unwrap()).unwrap();
        {
            let c = Connection::open(dir.join("zhiwei.sqlite")).unwrap();
            c.execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
                 CREATE TABLE docs (name TEXT PRIMARY KEY, updated_at INTEGER NOT NULL, data TEXT NOT NULL);
                 CREATE TABLE migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, applied_at INTEGER NOT NULL);
                 INSERT INTO meta(k,v) VALUES('schema_version','1');
                 INSERT INTO migrations(id,name,applied_at) VALUES(1,'001_initial_docs',1);
                 INSERT INTO docs(name,updated_at,data) VALUES('registry',1,'{\"stale\":\"v1\"}');",
            ).unwrap();
        }
        let mut cfg = Config::with_data_dir(dir.clone());
        cfg.store_backend = StoreBackend::Sqlite;
        let s = open(&cfg).unwrap();
        assert!(std::fs::read_dir(&dir).unwrap()
            .all(|e| !e.unwrap().file_name().to_string_lossy().contains(".node-legacy-")),
            "v1 本系统库绝不可归档");
        assert_eq!(s.load_doc(DOC_REGISTRY).unwrap().unwrap(), data, "JSON 变化后应重新导入覆盖 v1 旧快照");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 导入幂等（内容哈希水印）：
    ///  - JSON 文件未变时重启不得用旧 JSON 回灌 sqlite（运行期 sqlite 已推进）；
    ///  - JSON 变了必须重新导入——回滚场景（导入过 → 回退旧版本继续写 JSON → 再升级）
    ///    sqlite 里是旧快照，按「文档已存在就跳过」会把回滚期间的 JSON 增量永久丢掉。
    #[test]
    fn import_watermark_reimports_only_when_json_changed() {
        let dir = tmp_dir("idempotent");
        std::fs::write(dir.join("registry.json"), r#"{"v":1}"#).unwrap();
        let mut cfg = Config::with_data_dir(dir.clone());
        cfg.store_backend = StoreBackend::Sqlite;
        let s = open(&cfg).unwrap();
        assert_eq!(s.load_doc(DOC_REGISTRY).unwrap().unwrap(), json!({"v":1}));
        // sqlite 里推进到 v2（模拟运行期写入，JSON 文件未变）——重启不得回灌
        s.save_doc(DOC_REGISTRY, json!({"v":2})).unwrap();
        let s2 = open(&cfg).unwrap();
        assert_eq!(s2.load_doc(DOC_REGISTRY).unwrap().unwrap(), json!({"v":2}), "重启不得用旧 JSON 回灌 sqlite");
        // 回滚场景：旧版本继续把 JSON 推进到 v3，再升级时必须重新导入
        std::fs::write(dir.join("registry.json"), r#"{"v":3}"#).unwrap();
        let s3 = open(&cfg).unwrap();
        assert_eq!(s3.load_doc(DOC_REGISTRY).unwrap().unwrap(), json!({"v":3}), "JSON 变化后必须重新导入，防回滚期间增量丢失");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
