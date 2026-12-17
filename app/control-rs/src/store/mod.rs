//! 持久层抽象：把「具名文档存在哪、怎么写」从「业务怎么用」里分离出来。
//!
//! 当前阶段（S1）只提供骨架与开关：
//!  - `ZW_STORE=json`（缺省）→ 行为与今天完全一致，业务仍各自读写 JSON 文件；
//!  - `ZW_STORE=sqlite`     → 本模块可开库、建表、做具名文档往返，但**业务读写尚未接线**。
//! 之所以先落抽象再接线：Node→Rust 换栈时整块漏掉 SQLite 层，直接教训是
//! 「持久层默认值变更必须可回滚、可对照」，所以这里坚持「先并存、再切默认」。
//!
//! 文档名与现网文件名一一对应（见 `json::file_for`），将来切后端等于换实现、不换路径，
//! 备份口径（整目录拷贝面板数据目录）与人工排查习惯都不变。
use crate::config::Config;
use crate::error::ApiResult;
use serde_json::Value;
use std::sync::Arc;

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

/// 按配置打开后端。`sqlite` 只负责开库建表；失败必须回显给运维，
/// 不允许静默退化为 json —— 那会让「以为在用数据库、其实在用文件」这种状态难以察觉。
pub fn open(config: &Config) -> ApiResult<Arc<dyn DocStore>> {
    use crate::config::StoreBackend;
    let store: Arc<dyn DocStore> = match config.store_backend {
        StoreBackend::Json => Arc::new(json::JsonDocStore::new(config.data_dir.clone())),
        StoreBackend::Sqlite => Arc::new(sqlite::SqliteDocStore::open(&config.sqlite_file())?),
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
}
