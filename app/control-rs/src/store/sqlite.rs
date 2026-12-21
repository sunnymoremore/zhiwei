//! SQLite 后端（S1 骨架）：开库、建表、具名文档往返。
//!
//! 与 Node 版的差异说明：Node 把 docs 域整份 JSON 塞进 `docs(name,data)` 一行，
//! 等于只换了个容器。本骨架暂时保留同样的 `docs` 表用于「先并存、可对照、可回滚」，
//! 真正的行式表（定时任务 / 回复记录 / 会话 / 剪贴板逐行 + 索引 + FTS）在 S2 逐域引入，
//! 由 `migrations` 表驱动版本升级。
//!
//! 备份口径提醒（重要）：WAL 模式下 `zhiwei.sqlite-wal` 里可能还有未合并进主库的写入。
//! 「整目录拷贝数据」要成立，必须在面板优雅停机时做一次 `PRAGMA wal_checkpoint(TRUNCATE)`，
//! 或备份时把 `-wal`/`-shm` 一并拷走。S2 接线时实现停机钩子。
use super::DocStore;
use crate::error::{ApiError, ApiResult};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

/// 当前 schema 版本，写进 `meta`，后续迁移按它判断从哪版升上来。
pub const SCHEMA_VERSION: &str = "1";

const PRAGMAS: &str = "\
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;";

const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS docs (name TEXT PRIMARY KEY, updated_at INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, applied_at INTEGER NOT NULL);";

pub struct SqliteDocStore {
    /// rusqlite::Connection 不是 Sync，面板写频极低，单共享连接 + Mutex 足够
    /// （与 Node 版「单一共享连接」同构；真要并发再上连接池）。
    conn: Mutex<Connection>,
}

impl SqliteDocStore {
    pub fn open(path: &Path) -> ApiResult<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| ApiError::Internal(format!("创建数据目录 {} 失败: {e}", dir.display())))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| ApiError::Internal(format!("打开 SQLite {} 失败: {e}", path.display())))?;
        conn.execute_batch(PRAGMAS)
            .map_err(|e| ApiError::Internal(format!("SQLite PRAGMA 失败: {e}")))?;
        conn.execute_batch(SCHEMA)
            .map_err(|e| ApiError::Internal(format!("SQLite 建表失败: {e}")))?;
        conn.execute(
            "INSERT INTO meta(k, v) VALUES('schema_version', ?1)
             ON CONFLICT(k) DO NOTHING",
            params![SCHEMA_VERSION],
        )
        .map_err(|e| ApiError::Internal(format!("写入 schema_version 失败: {e}")))?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// WAL 检查点：把 -wal 合回主库。备份前 / 优雅停机时调用。
    /// S1 骨架阶段尚未接线（业务读写仍走 JSON），S2 接线时在优雅停机钩子里启用。
    #[allow(dead_code)]
    pub fn checkpoint(&self) -> ApiResult<()> {
        let conn = self.lock();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(|e| ApiError::Internal(format!("wal_checkpoint 失败: {e}")))?;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        // Mutex 中毒只可能是上一次 panic 留在持锁期间；降级继续用连接，
        // 比让面板整体 panic 更合适（数据一致性由 SQLite 事务保证）。
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 读取 schema 版本（诊断/迁移用）。S1 骨架阶段未被业务调用，S2 迁移判断时启用。
    #[allow(dead_code)]
    pub fn schema_version(&self) -> ApiResult<Option<String>> {
        self.get_meta("schema_version")
    }

    /// 读取 meta 表键值（无该键返回 None）。导入水印等内部状态用。
    pub fn get_meta(&self, key: &str) -> ApiResult<Option<String>> {
        let conn = self.lock();
        conn.query_row("SELECT v FROM meta WHERE k=?1", [key], |r| r.get::<_, String>(0))
            .optional()
    }

    /// 写入 meta 表键值（upsert）。
    pub fn set_meta(&self, key: &str, value: &str) -> ApiResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO meta(k, v) VALUES(?1, ?2)
             ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            rusqlite::params![key, value],
        )
        .map_err(|e| ApiError::Internal(format!("写入 meta {key} 失败: {e}")))?;
        Ok(())
    }
}

/// 把 rusqlite 的查询结果映射成 Option，区分「没有这行」与「真出错」。
trait OptionalRow {
    fn optional(self) -> ApiResult<Option<String>>;
}

impl OptionalRow for rusqlite::Result<String> {
    fn optional(self) -> ApiResult<Option<String>> {
        match self {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(ApiError::Internal(format!("查询失败: {e}"))),
        }
    }
}

impl DocStore for SqliteDocStore {
    fn backend(&self) -> &'static str {
        "sqlite"
    }

    fn load_doc(&self, doc: &str) -> ApiResult<Option<Value>> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row("SELECT data FROM docs WHERE name = ?1", params![doc], |r| r.get(0))
            .optional()
            .map_err(|e| ApiError::Internal(format!("读取文档 {doc} 失败: {e}")))?;
        match raw {
            None => Ok(None),
            Some(s) => serde_json::from_str::<Value>(&s)
                .map(Some)
                .map_err(|e| ApiError::Internal(format!("解析文档 {doc} 失败: {e}"))),
        }
    }

    fn save_doc(&self, doc: &str, value: Value) -> ApiResult<()> {
        let text = serde_json::to_string(&value)
            .map_err(|e| ApiError::Internal(format!("序列化文档 {doc} 失败: {e}")))?;
        let conn = self.lock();
        conn.execute(
            "INSERT INTO docs(name, updated_at, data) VALUES(?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET updated_at = excluded.updated_at, data = excluded.data",
            params![doc, now_ms(), text],
        )
        .map_err(|e| ApiError::Internal(format!("写入文档 {doc} 失败: {e}")))?;
        Ok(())
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!("zw-sq-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    use std::path::PathBuf;

    #[test]
    fn open_creates_schema_and_round_trips_doc() {
        let d = tmp("basic");
        let p = d.join("zhiwei.sqlite");
        {
            let s = SqliteDocStore::open(&p).unwrap();
            assert_eq!(s.schema_version().unwrap().as_deref(), Some(SCHEMA_VERSION));
            assert_eq!(s.load_doc("registry").unwrap(), None, "未写入前必须是 None");
            let v = json!({ "schema": "zhiwei-1", "apps": [{ "id": "a1", "name": "微信" }] });
            s.save_doc("registry", v.clone()).unwrap();
            assert_eq!(s.load_doc("registry").unwrap(), Some(v));
            // 覆盖写：主键冲突走 UPSERT，不允许重复行
            s.save_doc("registry", json!({ "apps": [] })).unwrap();
            assert_eq!(s.load_doc("registry").unwrap(), Some(json!({ "apps": [] })));
            let n: i64 = s.lock().query_row("select count(*) from docs", [], |r| r.get(0)).unwrap();
            assert_eq!(n, 1);
            s.checkpoint().unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn data_survives_reopen() {
        // 真实场景就是容器重启：关连接再开，数据必须在，且 WAL 已合回主库文件。
        let d = tmp("reopen");
        let p = d.join("zhiwei.sqlite");
        {
            let s = SqliteDocStore::open(&p).unwrap();
            s.save_doc("sessions", json!({ "tok": { "userId": "u1", "expires": 9 } })).unwrap();
            s.checkpoint().unwrap();
        }
        let s2 = SqliteDocStore::open(&p).unwrap();
        assert_eq!(
            s2.load_doc("sessions").unwrap(),
            Some(json!({ "tok": { "userId": "u1", "expires": 9 } }))
        );
        assert!(p.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn doc_name_is_bound_not_interpolated() {
        // 文档名来自代码常量，但这里仍验证参数绑定不会被当成 SQL 语法。
        let d = tmp("bind");
        let p = d.join("zhiwei.sqlite");
        let s = SqliteDocStore::open(&p).unwrap();
        let evil = "registry'); DROP TABLE docs; --";
        s.save_doc(evil, json!({ "x": 1 })).unwrap();
        assert_eq!(s.load_doc(evil).unwrap(), Some(json!({ "x": 1 })));
        assert_eq!(s.load_doc("registry").unwrap(), None, "注入名不得污染正常文档");
        let n: i64 = s.lock().query_row("select count(*) from docs", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 设计决策的回归锁：bundled 构建必须带 FTS5，且中文检索走
    /// 「汉字间加空格 + unicode61 短语」而不是 trigram（trigram 要求查询 ≥3 字符，
    /// 两字中文词会全搜不到——实测过，这里把它钉在用例里）。
    #[test]
    fn fts5_available_and_cjk_needs_space_normalization() {
        let d = tmp("fts");
        let p = d.join("zhiwei.sqlite");
        let s = SqliteDocStore::open(&p).unwrap();
        let conn = s.lock();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE fts_probe USING fts5(body, tokenize='unicode61');
             CREATE VIRTUAL TABLE tri_probe USING fts5(body, tokenize='trigram');",
        )
        .expect("FTS5（含 trigram 分词器）必须可用，否则说明 bundled 构建没带全文检索");

        let raw = "今天开会讨论一下报销流程";
        let spaced = raw.chars().fold(String::new(), |mut acc, c| {
            if ('\u{4e00}'..='\u{9fff}').contains(&c) {
                acc.push(' ');
                acc.push(c);
                acc.push(' ');
            } else {
                acc.push(c);
            }
            acc
        });
        conn.execute("INSERT INTO fts_probe(rowid, body) VALUES(1, ?1)", params![spaced]).unwrap();
        conn.execute("INSERT INTO tri_probe(rowid, body) VALUES(1, ?1)", params![raw]).unwrap();

        let hits = |tbl: &str, q: &str| -> i64 {
            conn.query_row(
                &format!("SELECT count(*) FROM {tbl} WHERE {tbl} MATCH ?1"),
                params![q],
                |r| r.get(0),
            )
            .unwrap_or(0)
        };
        // 两字中文词：trigram 搜不到，空格归一化 + 短语能搜到
        assert_eq!(hits("tri_probe", "报销"), 0, "trigram 对 2 字中文查询应无命中（已知限制）");
        assert_eq!(hits("fts_probe", "\"报 销\""), 1, "CJK 空格归一化必须支持两字检索");
        drop(conn);
        let _ = std::fs::remove_dir_all(&d);
    }
}
