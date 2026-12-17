//! pending-rebuild 登记表（交互化）：
//! 容器级参数（共享开关/只读/网络等）改动后，受影响应用在此登记"配置待生效"，
//! 重建成功后清除。持久化于数据目录 `pending-rebuild.json`（随 PANEL_DATA 走）。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::journal::panel_log_dir;

fn pending_file() -> PathBuf {
    panel_log_dir()
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/data"))
        .join("pending-rebuild.json")
}

fn registry() -> &'static Mutex<HashMap<String, String>> {
    static REG: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    REG.get_or_init(|| {
        let raw = std::fs::read_to_string(pending_file()).unwrap_or_default();
        let map: HashMap<String, String> = serde_json::from_str(&raw).unwrap_or_default();
        Mutex::new(map)
    })
}

fn flush(map: &HashMap<String, String>) {
    if let Ok(body) = serde_json::to_string_pretty(map) {
        let _ = std::fs::write(pending_file(), body);
    }
}

pub fn mark(id: &str, reason: &str) {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    map.insert(id.to_string(), reason.to_string());
    flush(&map);
}

pub fn clear(id: &str) {
    let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
    if map.remove(id).is_some() {
        flush(&map);
    }
}

pub fn get(id: &str) -> Option<String> {
    registry().lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_lifecycle_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("zw-pending-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).ok();
        std::env::set_var("PANEL_DATA", tmp.join("registry.json"));
        // registry 是 OnceLock：用独立 id 前缀保证幂等断言
        let id = format!("app-{}-{}", std::process::id(), line!());
        clear(&id);
        assert_eq!(get(&id), None, "初始无 pending");
        mark(&id, "共享设置变更");
        assert_eq!(get(&id).as_deref(), Some("共享设置变更"), "mark 后待重建");
        // 持久化：新文件应能读到
        let raw = std::fs::read_to_string(tmp.join("pending-rebuild.json")).unwrap_or_default();
        assert!(raw.contains(&id), "落盘含该 id");
        clear(&id);
        assert_eq!(get(&id), None, "clear 后清除");
        let raw2 = std::fs::read_to_string(tmp.join("pending-rebuild.json")).unwrap_or_default();
        assert!(!raw2.contains(&id), "落盘已清除");
    }
}
