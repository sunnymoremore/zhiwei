//! 应用客户端状态与安装/更新触发（对齐 Node `instances/docker/exec.ts` 的 appStatus / triggerWechat）。
//!
//! appStatus 读 `/zw/app-ops.sh <kind> status` 的 JSON；失败时复用一分钟内的上次成功状态
//! （避免把「已安装」误报为「未安装」导致桌面页丢弃已连接视图）。800ms TTL 合并并发读取。
//! triggerWechat 用 Detach 后台跑 `/zw/app-ops.sh <kind> <action>`，旧格式应用回退 wechat-ops.sh。
use crate::{
    apps::AppRecord,
    docker_shared::exec_capture,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

// ---------- AppStatus（对齐 Node AppStatus 接口 + DEFAULT_STATUS） ----------
fn default_status() -> Value {
    json!({ "phase": "idle", "percent": 0, "installed": false, "version": "", "message": "未安装", "updatedAt": 0 })
}

const STATUS_GRACE_MS: u64 = 60_000; // 失败时复用上次状态的最长时限
const STATUS_TTL: u64 = 800; // 同一应用 800ms 内合并并发读取

struct StatusEntry {
    at: u64,
    value: Value,
}
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// 全局缓存（对齐 Node lastStatus / statusCache）：lastStatus 存 (value, at)。
fn last_status() -> &'static Mutex<HashMap<String, (Value, u64)>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, (Value, u64)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}
fn status_cache() -> &'static Mutex<HashMap<String, StatusEntry>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, StatusEntry>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 读一次真实状态；失败时按 60s 宽限复用上次成功值。
async fn read_app_status(inst: &AppRecord) -> Value {
    let kind = inst.kind();
    let script = format!("/zw/app-ops.sh {kind} status");
    match exec_capture(&inst.container_name, &["bash", "-c", &script], "abc").await {
        Ok(raw) => {
            let parsed: Value = serde_json::from_str(raw.trim()).unwrap_or_else(|_| json!({}));
            let mut merged = default_status();
            if let (Some(base), Some(patch)) = (merged.as_object_mut(), parsed.as_object()) {
                for (k, v) in patch {
                    base.insert(k.clone(), v.clone());
                }
            }
            last_status().lock().unwrap().insert(inst.id.clone(), (merged.clone(), now_ms()));
            merged
        }
        Err(_) => {
            let now = now_ms();
            let last = last_status().lock().unwrap().get(&inst.id).cloned();
            match last {
                Some((st, at)) if now.saturating_sub(at) < STATUS_GRACE_MS => st,
                _ => default_status(),
            }
        }
    }
}

/// 应用状态（对齐 Node appStatus，带 800ms TTL 合并）。
pub async fn app_status(inst: &AppRecord) -> Value {
    let now = now_ms();
    // TTL 命中：直接返回缓存
    if let Some(e) = status_cache().lock().unwrap().get(&inst.id) {
        if now.saturating_sub(e.at) < STATUS_TTL {
            return e.value.clone();
        }
    }
    let value = read_app_status(inst).await;
    status_cache().lock().unwrap().insert(inst.id.clone(), StatusEntry { at: now_ms(), value: value.clone() });
    value
}

/// 触发下载/安装/更新（Detach，立即返回，后台跑）。对齐 Node triggerWechat。
pub async fn trigger_wechat(inst: &AppRecord, cmd: &str) -> Result<(), String> {
    let kind = inst.kind();
    let action = if cmd == "update" { "update" } else { "install" };
    let script = format!("if [ -x /zw/app-ops.sh ]; then /zw/app-ops.sh {kind} {action}; else /zw/wechat-ops.sh {action}; fi");
    let Some(d) = crate::docker_shared::docker_opt() else { return Err("docker.sock 不可用".into()) };
    let opts = bollard::exec::CreateExecOptions::<String> {
        cmd: Some(vec!["bash".to_string(), "-c".to_string(), script]),
        attach_stdout: Some(false),
        attach_stderr: Some(false),
        tty: Some(false),
        user: Some("abc".to_string()),
        ..Default::default()
    };
    let res = d.create_exec(&inst.container_name, opts).await.map_err(|e| format!("{e}"))?;
    d.start_exec(&res.id, Some(bollard::exec::StartExecOptions { detach: true, tty: false, output_capacity: None }))
        .await
        .map_err(|e| format!("{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_status_shape_matches_node() {
        let st = default_status();
        assert_eq!(st["phase"], "idle");
        assert_eq!(st["installed"], false);
        assert_eq!(st["message"], "未安装");
        assert_eq!(st["updatedAt"], 0);
        assert_eq!(st.as_object().unwrap().len(), 6);
    }

    #[test]
    fn merge_parsed_status_over_default() {
        // 模拟 read_app_status 的合并逻辑
        let parsed = json!({ "phase": "downloading", "percent": 45, "installed": false, "version": "3.9.0", "message": "下载中", "updatedAt": 123456 });
        let mut merged = default_status();
        if let (Some(base), Some(patch)) = (merged.as_object_mut(), parsed.as_object()) {
            for (k, v) in patch { base.insert(k.clone(), v.clone()); }
        }
        assert_eq!(merged["phase"], "downloading");
        assert_eq!(merged["percent"], 45);
        assert_eq!(merged["message"], "下载中");
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("app_status.caches", || { last_status().try_lock().is_err() || status_cache().try_lock().is_err() }); }
