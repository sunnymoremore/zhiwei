//! SQLite 后端（S2/S3）：主存 + JSON 镜像双写，migrations 驱动 schema 升级。
//!
//! `docs(name, updated_at, data)` 保留整份文档往返，保证与 JSON 镜像逐域对得上账、可回滚；
//! S3 起增加 `docs_fts` 全文检索索引（FTS5 unicode61 + CJK 空格归一化，支持两字中文词）
//! 与 `status()` 运维诊断，由 `migrations` 表按序执行，旧库打开时自动回填索引。
//!
//! 备份口径提醒（重要）：WAL 模式下 `zhiwei.sqlite-wal` 里可能还有未合并进主库的写入。
//! 「整目录拷贝数据」要成立，必须在面板优雅停机时做一次 `PRAGMA wal_checkpoint(TRUNCATE)`
//! （已在 main.rs 停机钩子接线），或备份时把 `-wal`/`-shm` 一并拷走。
use super::DocStore;
use crate::error::{ApiError, ApiResult};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

/// 当前 schema 版本，写进 `meta`，后续迁移按它判断从哪版升上来。
/// 1 = docs 表骨架；2 = docs_fts 全文索引（CJK 空格归一化）。
pub const SCHEMA_VERSION: &str = "2";

const PRAGMAS: &str = "\
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;";

const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS docs (name TEXT PRIMARY KEY, updated_at INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, applied_at INTEGER NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(doc UNINDEXED, name UNINDEXED, body, tokenize='unicode61');";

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
        let mut conn = Connection::open(path)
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
        run_migrations(&conn)?;
        // 旧库（v1）升级到 v2 时回填 FTS 索引；幂等（重建前先清空）。
        rebuild_fts(&mut conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// WAL 检查点：把 -wal 合回主库。优雅停机钩子调用，保证整目录备份拿到完整数据。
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

    /// 读取 schema 版本（诊断/迁移用）。
    pub fn schema_version(&self) -> ApiResult<Option<String>> {
        self.get_meta("schema_version")
    }

    /// 全文检索：CJK 空格归一化 + FTS5 短语匹配，支持两字中文词。
    /// 返回命中的文档名与原文命中片段（不返回整份文档，避免一次拉出大文档）。
    pub fn search(&self, query: &str, limit: usize) -> ApiResult<Vec<SearchHit>> {
        let q = fts_query(query);
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let cap = limit.clamp(1, 50);
        let conn = self.lock();
        let mut stmt = conn
            .prepare("SELECT doc FROM docs_fts WHERE docs_fts MATCH ?1 ORDER BY rank LIMIT ?2")
            .map_err(|e| ApiError::Internal(format!("FTS 查询编译失败: {e}")))?;
        let docs: Vec<String> = stmt
            .query_map(params![q, cap as i64], |r| r.get(0))
            .map_err(|e| ApiError::Internal(format!("FTS 查询失败: {e}")))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| ApiError::Internal(format!("FTS 读取失败: {e}")))?;
        drop(stmt);
        let mut out = Vec::new();
        for doc in docs {
            let data: Option<String> = conn.query_row("SELECT data FROM docs WHERE name=?1", params![doc], |r| r.get(0)).optional()
                .map_err(|e| ApiError::Internal(format!("读取文档 {doc} 失败: {e}")))?;
            if let Some(data) = data {
                out.push(SearchHit { doc, snippet: snippet_around(&data, query, 80) });
            }
        }
        Ok(out)
    }

    /// 运维诊断快照：后端、schema 版本、已应用迁移、各文档行数与字节、FTS 条目、WAL 大小。
    pub fn status(&self) -> ApiResult<Value> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT name, updated_at, length(data) FROM docs ORDER BY name")
            .map_err(|e| ApiError::Internal(format!("查询 docs 失败: {e}")))?;
        let docs: Vec<Value> = stmt.query_map([], |r| {
            let name: String = r.get(0)?;
            let updated_at: i64 = r.get(1)?;
            let bytes: i64 = r.get(2)?;
            Ok(serde_json::json!({ "name": name, "updatedAt": updated_at, "bytes": bytes }))
        })
        .map_err(|e| ApiError::Internal(format!("读取 docs 列表失败: {e}")))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| ApiError::Internal(format!("读取 docs 行失败: {e}")))?;
        drop(stmt);
        let migrations: Vec<String> = {
            let mut stmt = conn.prepare("SELECT name FROM migrations ORDER BY id")
                .map_err(|e| ApiError::Internal(format!("查询 migrations 失败: {e}")))?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| ApiError::Internal(format!("读取 migrations 失败: {e}")))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| ApiError::Internal(format!("读取 migrations 行失败: {e}")))?;
            rows
        };
        let fts_rows: i64 = conn.query_row("SELECT count(*) FROM docs_fts", [], |r| r.get(0)).unwrap_or(0);
        let journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap_or_else(|_| "unknown".into());
        let schema_version: Option<String> = conn.query_row("SELECT v FROM meta WHERE k='schema_version'", [], |r| r.get(0)).optional()?;
        let wal_bytes: u64 = conn.path()
            .and_then(|p| std::path::PathBuf::from(format!("{p}-wal")).metadata().ok())
            .map(|m| m.len()).unwrap_or(0);
        Ok(serde_json::json!({
            "backend": "sqlite",
            "schemaVersion": schema_version,
            "migrations": migrations,
            "docs": docs,
            "ftsRows": fts_rows,
            "journalMode": journal_mode,
            "walBytes": wal_bytes,
        }))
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
        let mut conn = self.lock();
        let tx = conn.transaction().map_err(|e| ApiError::Internal(format!("开启事务失败: {e}")))?;
        tx.execute(
            "INSERT INTO docs(name, updated_at, data) VALUES(?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET updated_at = excluded.updated_at, data = excluded.data",
            params![doc, now_ms(), text],
        )
        .map_err(|e| ApiError::Internal(format!("写入文档 {doc} 失败: {e}")))?;
        // 同步 FTS 索引（同事务）：覆盖写先删旧行，保证旧内容不再命中。
        tx.execute("DELETE FROM docs_fts WHERE doc = ?1", params![doc])
            .map_err(|e| ApiError::Internal(format!("清理 FTS 索引失败: {e}")))?;
        tx.execute(
            "INSERT INTO docs_fts(doc, name, body) VALUES(?1, ?2, ?3)",
            params![doc, doc, fts_body(&text)],
        )
        .map_err(|e| ApiError::Internal(format!("写入 FTS 索引失败: {e}")))?;
        tx.commit().map_err(|e| ApiError::Internal(format!("提交事务失败: {e}")))?;
        Ok(())
    }
}

/// 全文检索命中（文档名 + 原文片段）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct SearchHit {
    pub doc: String,
    pub snippet: String,
}

/// 已应用的 schema 迁移清单；新增版本时在此追加，open() 按序补记并执行回填。
const MIGRATIONS: [(i32, &str); 2] = [(1, "001_initial_docs"), (2, "002_fts_docs")];

fn run_migrations(conn: &Connection) -> ApiResult<()> {
    for (id, name) in MIGRATIONS {
        let applied: Option<i64> = match conn.query_row("SELECT id FROM migrations WHERE id = ?1", [id], |r| r.get(0)) {
            Ok(v) => Some(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(ApiError::Internal(format!("查询迁移记录失败: {e}"))),
        };
        if applied.is_none() {
            conn.execute(
                "INSERT INTO migrations(id, name, applied_at) VALUES(?1, ?2, ?3)",
                params![id, name, now_ms()],
            )
            .map_err(|e| ApiError::Internal(format!("记录迁移 {name} 失败: {e}")))?;
        }
    }
    conn.execute(
        "INSERT INTO meta(k, v) VALUES('schema_version', ?1)
         ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        params![SCHEMA_VERSION],
    )
    .map_err(|e| ApiError::Internal(format!("更新 schema_version 失败: {e}")))?;
    Ok(())
}

/// 从 docs 全量重建 FTS 索引（启动时幂等执行，保证旧库升级与异常中断后索引始终一致）。
fn rebuild_fts(conn: &mut Connection) -> ApiResult<()> {
    let tx = conn.transaction().map_err(|e| ApiError::Internal(format!("开启 FTS 重建事务失败: {e}")))?;
    tx.execute_batch("DELETE FROM docs_fts;")
        .map_err(|e| ApiError::Internal(format!("清空 FTS 索引失败: {e}")))?;
    let rows: Vec<(String, String)> = {
        let mut stmt = tx.prepare("SELECT name, data FROM docs")
            .map_err(|e| ApiError::Internal(format!("读取 docs 失败: {e}")))?;
        let iter = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| ApiError::Internal(format!("查询 docs 失败: {e}")))?;
        iter.collect::<Result<Vec<_>, _>>()
            .map_err(|e| ApiError::Internal(format!("遍历 docs 失败: {e}")))?
    };
    for (doc, data) in rows {
        tx.execute(
            "INSERT INTO docs_fts(doc, name, body) VALUES(?1, ?2, ?3)",
            params![doc, doc, fts_body(&data)],
        )
        .map_err(|e| ApiError::Internal(format!("回填 {doc} 的 FTS 索引失败: {e}")))?;
    }
    tx.commit().map_err(|e| ApiError::Internal(format!("提交 FTS 重建失败: {e}")))?;
    Ok(())
}

/// CJK 字符两侧加空格：unicode61 默认把连续汉字当成一个 token，
/// 加空格后两字中文词（如「报销」）也能用短语精确命中（trigram 分词器做不到）。
fn fts_body(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&c) {
            out.push(' ');
            out.push(c);
            out.push(' ');
        } else if c.is_ascii_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// 把用户输入编译成 FTS MATCH 表达式：连续汉字合并为短语，其余按词加引号（防语法注入）。
fn fts_query(query: &str) -> String {
    let norm = fts_body(query);
    let mut out = String::new();
    let mut cjk_phrase: Vec<&str> = Vec::new();
    let flush = |phrase: &mut Vec<&str>, out: &mut String| {
        if !phrase.is_empty() {
            out.push('"');
            for t in phrase.drain(..) {
                out.push_str(t);
                out.push(' ');
            }
            out.pop();
            out.push_str("\" ");
        }
    };
    for tok in norm.split_whitespace().filter(|s| !s.is_empty()) {
        if tok.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
            cjk_phrase.push(tok);
        } else {
            flush(&mut cjk_phrase, &mut out);
            out.push('"');
            out.push_str(&tok.replace('"', "\"\""));
            out.push_str("\" ");
        }
    }
    flush(&mut cjk_phrase, &mut out);
    out.trim().to_string()
}

/// 从原文截取命中词附近的短片段（失败时取开头，仅供诊断展示）。
fn snippet_around(raw: &str, query: &str, radius: usize) -> String {
    let needle = query.trim();
    let pos = raw.find(needle).unwrap_or(0);
    let start = pos.saturating_sub(radius);
    let end = (pos + radius * 2).min(raw.len());
    let slice = &raw[start..end];
    let mut s = if start > 0 { format!("…{slice}") } else { slice.to_string() };
    if end < raw.len() {
        s.push('…');
    }
    s.chars().take(radius * 3 + 4).collect()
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

    /// v1 旧库（只有 docs 表，无 FTS）打开后自动建索引并回填，schema_version 升到 2。
    #[test]
    fn v1_db_migrates_to_v2_and_backfills_fts() {
        let d = tmp("v1mig");
        let p = d.join("zhiwei.sqlite");
        {
            let c = Connection::open(&p).unwrap();
            c.execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL);
                 CREATE TABLE docs (name TEXT PRIMARY KEY, updated_at INTEGER NOT NULL, data TEXT NOT NULL);
                 CREATE TABLE migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, applied_at INTEGER NOT NULL);
                 INSERT INTO meta(k,v) VALUES('schema_version','1');
                 INSERT INTO migrations(id,name,applied_at) VALUES(1,'001_initial_docs',1);
                 INSERT INTO docs(name,updated_at,data) VALUES('registry',1,'{\"note\":\"报销流程\"}');",
            ).unwrap();
        }
        let s = SqliteDocStore::open(&p).unwrap();
        assert_eq!(s.schema_version().unwrap().as_deref(), Some(SCHEMA_VERSION));
        let hits = s.search("报销", 10).unwrap();
        assert_eq!(hits.len(), 1, "v1 存量文档必须回填进 FTS");
        assert_eq!(hits[0].doc, "registry");
        assert_eq!(s.status().unwrap()["ftsRows"], 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 全文检索：覆盖写同步 FTS（旧内容不再命中）；特殊字符不触发 FTS 语法错误。
    #[test]
    fn fts_search_stays_in_sync_on_overwrite_and_handles_special_chars() {
        let d = tmp("fts-sync");
        let s = SqliteDocStore::open(&d.join("zhiwei.sqlite")).unwrap();
        s.save_doc("history", json!({ "a1": [{ "text": "今天开会讨论报销流程" }] })).unwrap();
        assert_eq!(s.search("报销", 10).unwrap().len(), 1);
        assert!(s.search("报销", 10).unwrap()[0].snippet.contains("报销"));

        s.save_doc("history", json!({ "a1": [{ "text": "明天去杭州出差" }] })).unwrap();
        assert_eq!(s.search("报销", 10).unwrap().len(), 0, "覆盖写后旧内容必须不再命中");
        assert_eq!(s.search("杭州", 10).unwrap().len(), 1);
        assert_eq!(s.status().unwrap()["ftsRows"], 1, "FTS 不累积重复行");

        for evil in ["\" OR docs_fts MATCH *", "(", "NEAR/10", ""] {
            assert!(s.search(evil, 10).is_ok(), "FTS 查询 {evil:?} 不得报错或注入");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn status_reports_backend_migrations_and_docs() {
        let d = tmp("status");
        let s = SqliteDocStore::open(&d.join("zhiwei.sqlite")).unwrap();
        s.save_doc("registry", json!({ "users": [] })).unwrap();
        let st = s.status().unwrap();
        assert_eq!(st["backend"], "sqlite");
        assert_eq!(st["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(st["migrations"].as_array().unwrap().len(), MIGRATIONS.len());
        assert_eq!(st["docs"].as_array().unwrap().len(), 1);
        assert_eq!(st["docs"][0]["name"], "registry");
        assert_eq!(st["journalMode"], "wal");
        assert_eq!(st["ftsRows"], 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
