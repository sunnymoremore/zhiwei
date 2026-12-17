//! JSON 后端：每个具名文档对应面板数据目录下的一个文件。
//!
//! 文件名严格沿用现网既有名字（registry.json / scheduled-sends.json / …），
//! 这样切到 SQLite 之前，「读文件排查」「手工应急改文件」这些习惯完全不变；
//! 反过来，SQLite 出问题要退回 JSON 时也不需要任何数据搬迁。
use super::DocStore;
use crate::error::{ApiError, ApiResult};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub struct JsonDocStore {
    dir: PathBuf,
}

impl JsonDocStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// 文档名 → 磁盘文件名。命名与历史保持一致，勿随意改动（会破坏既有实例）。
    pub fn file_for(dir: &Path, doc: &str) -> ApiResult<PathBuf> {
        let name = match doc {
            super::DOC_REGISTRY => "registry.json",
            super::DOC_SCHEDULED => "scheduled-sends.json",
            super::DOC_HISTORY => "auto-reply-history.json",
            super::DOC_STYLE => "style-samples.json",
            super::DOC_SESSIONS => "auth-sessions.zw.json",
            super::DOC_CLIPBOARD => "clipboard-history.zw.json",
            other => {
                return Err(ApiError::Internal(format!(
                    "未知的文档名 {other:?}（新增域请先登记到 store::ALL_DOCS）"
                )))
            }
        };
        Ok(dir.join(name))
    }
}

impl DocStore for JsonDocStore {
    fn backend(&self) -> &'static str {
        "json"
    }

    fn load_doc(&self, doc: &str) -> ApiResult<Option<Value>> {
        let path = Self::file_for(&self.dir, doc)?;
        match std::fs::read_to_string(&path) {
            Ok(raw) if raw.trim().is_empty() => Ok(Some(Value::Null)),
            Ok(raw) => serde_json::from_str::<Value>(&raw)
                .map(Some)
                .map_err(|e| ApiError::Internal(format!("解析 {} 失败: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(ApiError::Internal(format!("读取 {} 失败: {e}", path.display()))),
        }
    }

    fn save_doc(&self, doc: &str, value: Value) -> ApiResult<()> {
        let path = Self::file_for(&self.dir, doc)?;
        // 统一走 fsutil：tmp → fsync → rename → 目录 fsync（本文件此前不存在，逻辑与旧手写一致）。
        crate::fsutil::write_json_atomic(&path, &value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let d = std::env::temp_dir().join(format!("zw-json-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn file_names_match_production_layout() {
        // 这些名字来自现网存量数据文件，改一个就等于让老实例「看起来数据丢了」。钉死。
        let d = Path::new("/data");
        assert_eq!(JsonDocStore::file_for(d, super::super::DOC_REGISTRY).unwrap(), PathBuf::from("/data/registry.json"));
        assert_eq!(JsonDocStore::file_for(d, super::super::DOC_SCHEDULED).unwrap(), PathBuf::from("/data/scheduled-sends.json"));
        assert_eq!(JsonDocStore::file_for(d, super::super::DOC_HISTORY).unwrap(), PathBuf::from("/data/auto-reply-history.json"));
        assert_eq!(JsonDocStore::file_for(d, super::super::DOC_STYLE).unwrap(), PathBuf::from("/data/style-samples.json"));
        assert_eq!(JsonDocStore::file_for(d, super::super::DOC_SESSIONS).unwrap(), PathBuf::from("/data/auth-sessions.zw.json"));
        assert_eq!(JsonDocStore::file_for(d, super::super::DOC_CLIPBOARD).unwrap(), PathBuf::from("/data/clipboard-history.zw.json"));
    }

    #[test]
    fn unknown_doc_name_is_rejected_not_silently_written() {
        let d = dir("unknown");
        let s = JsonDocStore::new(d.clone());
        assert!(s.save_doc("secrets", serde_json::json!({})).is_err());
        assert!(s.load_doc("secrets").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_is_none_and_corrupt_is_error() {
        let d = dir("states");
        let s = JsonDocStore::new(d.clone());
        assert_eq!(s.load_doc(super::super::DOC_STYLE).unwrap(), None);
        std::fs::write(d.join("style-samples.json"), "{ broken").unwrap();
        assert!(s.load_doc(super::super::DOC_STYLE).is_err(), "损坏必须显式报错，不能当空数据放行");
        let _ = std::fs::remove_dir_all(&d);
    }
}
