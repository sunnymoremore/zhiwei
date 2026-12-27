//! 共享 registry.json 文档：users 与 apps 两个域共用同一份快照，避免各自写回时互相覆盖。
//! 对齐 Node `core/store/persist.ts` 的原子写（临时文件 + rename + 0600）。
use crate::store::DocStore;
use crate::error::ApiResult;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};

/// 生产进程的全局 registry 句柄（供 docker_provision 等无 AppState 的纯函数读取 per-app 配置）。
/// 测试不装配，避免并行测试互相污染。
static GLOBAL_REGISTRY: OnceLock<SharedRegistry> = OnceLock::new();

pub fn set_global(registry: SharedRegistry) {
    let _ = GLOBAL_REGISTRY.set(registry);
}

pub fn global() -> Option<&'static SharedRegistry> {
    GLOBAL_REGISTRY.get()
}

pub struct RegistryDoc {
    doc: RwLock<Value>,
    path: Option<PathBuf>,
}

impl RegistryDoc {
    /// 冻结诊断探针：registry 文档写锁被持有（try_read 失败）即 true。watchdog OS 线程调用。
    pub fn doc_held(&self) -> bool {
        self.doc.try_read().is_err()
    }

    /// 从磁盘载入完整文档（保留 apps/settings/schema 等所有域）。
    /// 缺失与损坏都不允许阻断启动：
    ///  - 文件不存在（全新安装本就没有该文件）→ 空文档，随后 UserStore::bootstrap_admin 会种子首管理员；
    ///  - JSON 损坏 → 先备份为 `registry.json.corrupt-<时间戳>`，再按空文档启动并 error 级告警。
    ///    旧行为是直接拒绝启动，与「忘记密码就靠手工改这个文件恢复」自相矛盾——文件一旦写坏，
    ///    面板起不来、手工也救不回，等于把实例变成砖。
    /// 真正的 IO 故障（只读盘 / 权限）留给写路径报错，不在读路径炸启动。
    pub fn load(path: PathBuf) -> Self {
        let empty = || Value::Object(serde_json::Map::new());
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("registry.json").to_string();
        // sqlite 主存模式：文档已在 store::open 时从 JSON 导入/写入，优先读库；
        // 库里没有（首启导入被跳过等）→ 回退文件逻辑。json 模式完全走原有文件行为。
        let from_file = |path: &PathBuf| -> Value {
            match std::fs::read_to_string(path) {
                Ok(raw) if raw.trim().is_empty() => empty(),
                Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|e| {
                    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
                    let backup = path.with_file_name(format!("{name}.corrupt-{stamp}"));
                    match std::fs::rename(path, &backup) {
                        Ok(_) => tracing::error!("[registry] JSON 损坏（{e}），原件已备份 {}，按空文档启动", backup.display()),
                        Err(be) => tracing::error!("[registry] JSON 损坏（{e}），备份失败 {be}，按空文档启动"),
                    }
                    empty()
                }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => empty(),
                Err(e) => {
                    tracing::error!("[registry] 读取 {} 失败（{e}），按空文档启动", path.display());
                    empty()
                }
            }
        };
        let doc = match crate::store::global_sqlite() {
            Some(st) => match st.load_doc(crate::store::DOC_REGISTRY) {
                Ok(Some(v)) if v.is_object() => v,
                _ => from_file(&path),
            },
            None => from_file(&path),
        };
        Self { doc: RwLock::new(doc), path: Some(path) }
    }

    /// 内存模式（测试用，不落盘）。
    pub fn memory() -> Self {
        Self { doc: RwLock::new(serde_json::json!({})), path: None }
    }

    /// 读取文档某个顶层键的克隆。
    pub fn get(&self, key: &str) -> Option<Value> {
        self.doc.read().unwrap().get(key).cloned()
    }

    /// 整个文档的克隆快照。
    pub fn snapshot(&self) -> Value {
        self.doc.read().unwrap().clone()
    }

    /// 写入文档某个顶层键并原子落盘。
    pub fn set_and_persist(&self, key: &str, value: Value) -> ApiResult<()> {
        {
            let mut doc = self.doc.write().unwrap();
            doc[key] = value;
            // Node 写快照时带 schema 标记。
            if doc.get("schema").is_none() {
                doc["schema"] = serde_json::json!("zhiwei-1");
            }
        }
        self.persist()
    }

    /// 原子落盘整个文档（统一走 fsutil：tmp → fsync → rename → 目录 fsync）。
    /// sqlite 主存模式：先写库（失败=真错误），再镜像写 JSON（尽力，失败仅告警）——
    /// 镜像保证任意时刻回滚到任何 JSON 版本读到的都是最新数据。
    pub fn persist(&self) -> ApiResult<()> {
        let snapshot = self.doc.read().unwrap().clone();
        if let Some(st) = crate::store::global_sqlite() {
            st.save_doc(crate::store::DOC_REGISTRY, snapshot.clone())?;
            if let Some(path) = &self.path {
                if let Err(e) = crate::fsutil::write_json_atomic(path, &snapshot) {
                    tracing::warn!("[registry] JSON 镜像写失败（SQLite 主存已写入，数据安全）：{e}");
                }
            }
            return Ok(());
        }
        let Some(path) = &self.path else { return Ok(()); };
        crate::fsutil::write_json_atomic(path, &snapshot)
    }
}

pub type SharedRegistry = Arc<RegistryDoc>;

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zw-reg-{tag}-{}-{}", std::process::id(), rand_suffix()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn rand_suffix() -> u32 {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0))
        .hash(&mut s);
        (s.finish() % 100_000) as u32
    }

    #[test]
    fn missing_file_loads_empty_instead_of_failing_boot() {
        // 全新安装：面板数据目录里根本没有 registry.json。旧实现 read_to_string 直接 Err →
        // AppState::load 失败 → 面板启动即退出（新用户第一分钟就卡死）。
        let dir = tmp_dir("missing");
        let path = dir.join("registry.json");
        assert!(!path.exists());
        let doc = RegistryDoc::load(path.clone());
        assert!(doc.get("users").is_none() && doc.get("apps").is_none());
        // 空文档必须能正常落盘（种子管理员走的就是这条路径）
        doc.set_and_persist("users", serde_json::json!([{ "username": "admin" }])).unwrap();
        assert!(path.exists(), "空文档首次写入必须成功");
        let back = RegistryDoc::load(path);
        assert_eq!(back.get("schema").unwrap(), "zhiwei-1");
        assert_eq!(back.get("users").unwrap().as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_backed_up_and_boot_continues() {
        let dir = tmp_dir("corrupt");
        let path = dir.join("registry.json");
        std::fs::write(&path, "{ \"users\": [  <-- 半截写入").unwrap();
        let doc = RegistryDoc::load(path.clone());
        assert!(doc.get("users").is_none(), "损坏内容不得被当作有效数据");
        assert!(!path.exists(), "损坏原件应被移走");
        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("registry.json.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "应留下一份可人工救回的备份：{backups:?}");
        // 备份里原文仍在（不是静默丢弃）
        let saved = std::fs::read_to_string(dir.join(&backups[0])).unwrap();
        assert!(saved.contains("半截写入"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_file_loads_empty() {
        // 0 字节文件是断电最常见的产物形态，serde_json 会报 "EOF while parsing"，
        // 但它是「没有数据」而不是「数据损坏」，直接按空文档处理。
        let dir = tmp_dir("zero");
        let path = dir.join("registry.json");
        std::fs::write(&path, "").unwrap();
        let doc = RegistryDoc::load(path);
        assert!(doc.get("apps").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
