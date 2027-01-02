//! 空闲自动休眠调度（1.4.0，配置项化，默认关闭）。
//!
//! 设计目标：在「常驻占资源」与「完全关停」之间，给长期无人观看的桌面应用释放内存/CPU，
//! 同时保留数据卷里的微信登录态与聊天记录，用户再次打开时无感唤醒（免扫码）。
//!
//! 配置位于 registry.settings.panelConfig（全局开关，默认关闭，不影响现有行为）：
//!   idleSleepEnabled: bool        总开关，默认 false
//!   idleSleepMinutes: u32         无 viewer 连续空闲分钟数，默认 30（钳制 1..=1440）
//!   idleSleepExcludeIds: string[] 永不自动休眠的应用 id 列表（如需要后台保活的微信）
//!
//! 活跃判定直接复用 remote_viewers::has_viewer（15s 前端心跳、45s stale 自动释放），
//! 无需改 guest：没有 viewer 只代表「没人在看桌面」，连续空闲达阈值才休眠。
//! 休眠 = docker_lifecycle::stop_instance（全释内存/CPU，卷保留登录态）；休眠前把
//! appStatus 快照持久化到 <PANEL_DATA 目录>/idle-sleep.json，供 list_apps 在容器停止期间
//! 回填 installed=true + sleeping=true，避免前端误报「未安装/去系统管理下载安装」。
//! 唤醒 = docker_lifecycle::ensure_running（原地 start_container，10–30s，免扫码），
//! 由 POST /api/apps/{id}/wake 与 /remote/{id} 反代入口共同触发（幂等、并发互斥）。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

use crate::docker_lifecycle::{ensure_running, stop_instance};
use crate::journal;
use crate::state::AppState;

const DEFAULT_IDLE_MINUTES: u32 = 30;
pub const MIN_IDLE_MINUTES: u32 = 1;
pub const MAX_IDLE_MINUTES: u32 = 1440; // 24h
const TICK_SECS: u64 = 60;
/// 唤醒等待容器启动的最长时间（与 night_restart 重建尺度一致；实际原地 start 通常 10–30s）。
const WAKE_BOOT_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleSleepConfig {
    pub enabled: bool,
    pub idle_minutes: u32,
    pub exclude_ids: Vec<String>,
}

impl Default for IdleSleepConfig {
    fn default() -> Self {
        Self { enabled: false, idle_minutes: DEFAULT_IDLE_MINUTES, exclude_ids: Vec::new() }
    }
}

/// 从 panelConfig 解析配置（缺省/非法值一律回落到安全默认：关闭）。
pub fn config_from_settings(settings: &Value) -> IdleSleepConfig {
    let pc = settings.get("panelConfig");
    let enabled = pc.and_then(|v| v.get("idleSleepEnabled")).and_then(|v| v.as_bool()).unwrap_or(false);
    let raw_min = pc.and_then(|v| v.get("idleSleepMinutes")).and_then(|v| v.as_u64()).unwrap_or(DEFAULT_IDLE_MINUTES as u64);
    let idle_minutes = (raw_min as u32).clamp(MIN_IDLE_MINUTES, MAX_IDLE_MINUTES);
    let exclude_ids = pc
        .and_then(|v| v.get("idleSleepExcludeIds"))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    IdleSleepConfig { enabled, idle_minutes, exclude_ids }
}

pub fn config_of(s: &AppState) -> IdleSleepConfig {
    config_from_settings(&s.ai_settings.settings_public())
}

/// 休眠前的应用状态快照（重启期间 list_apps 回填，避免误报未安装）。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SleepEntry {
    at_ms: u64,
    status: Value,
}

#[derive(Default, Serialize, Deserialize)]
struct SleepFile {
    #[serde(default)]
    sleeping: HashMap<String, SleepEntry>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn state_file() -> std::path::PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".to_string());
    std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("/data"))
        .join("idle-sleep.json")
}

fn sleeping() -> &'static Mutex<SleepFile> {
    static M: OnceLock<Mutex<SleepFile>> = OnceLock::new();
    M.get_or_init(|| {
        let loaded = std::fs::read_to_string(state_file())
            .ok()
            .and_then(|s| serde_json::from_str::<SleepFile>(&s).ok())
            .unwrap_or_default();
        Mutex::new(loaded)
    })
}

/// 每应用「最近一次看到有 viewer」的时间点（内存态；面板重启后重新计时，保守不误休眠）。
fn idle_since() -> &'static Mutex<HashMap<String, Instant>> {
    static M: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 唤醒互斥（避免同一应用的多个 /remote 并发请求同时 start_container）。
fn wake_lock() -> &'static tokio::sync::Mutex<()> {
    static M: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    M.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn persist_locked(f: &SleepFile) {
    let json = serde_json::to_string_pretty(f).unwrap_or_default();
    let path = state_file();
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// 该应用是否处于「空闲休眠」状态（供 list_apps 注入 sleeping + 回填状态）。
pub fn is_sleeping(inst_id: &str) -> Option<Value> {
    sleeping().lock().unwrap().sleeping.get(inst_id).map(|e| e.status.clone())
}

/// 所有当前休眠应用 id（诊断/管理用）。
pub fn sleeping_ids() -> Vec<String> {
    sleeping().lock().unwrap().sleeping.keys().cloned().collect()
}

fn clear_sleeping_locked(f: &mut SleepFile, inst_id: &str, persist: bool) {
    if f.sleeping.remove(inst_id).is_some() && persist {
        persist_locked(f);
    }
}

/// 唤醒休眠应用（幂等）：容器已在运行则只清休眠标记；否则原地 start_container 并等待启动。
/// 从唤醒路径（/api/apps/{id}/wake 与 /remote/{id}）调用；返回 Err 时不清标记，便于重试。
pub async fn wake(inst: &crate::apps::AppRecord) -> Result<bool, String> {
    let _g = wake_lock().lock().await;
    let was_sleeping = sleeping().lock().unwrap().sleeping.contains_key(&inst.id);
    if !was_sleeping {
        return Ok(false);
    }
    // 先清计时，避免唤醒瞬间又被 tick 判定连续空闲
    idle_since().lock().unwrap().remove(&inst.id);
    ensure_running(inst).await?;
    // 等容器真正进入 running 且上游 KasmVNC(3000) HTTP 就绪：
    // 仅等 running 会让 /remote 兜底转发撞上「容器已起、桌面服务尚未就绪」的窗口，首帧 502/503
    // （生产实测 1.4.0-snapshot 复现：TCP 端口已通但 Express 仍返 503）。
    // 故用 HTTP GET / 探活，直到上游返回非 5xx，再放行反代。
    let deadline = Instant::now() + WAKE_BOOT_TIMEOUT;
    let probe_url = format!("http://{}:3000/", inst.container_name);
    let client = reqwest::Client::builder().timeout(Duration::from_secs(3)).build();
    let mut upstream_ready = false;
    while Instant::now() < deadline {
        if crate::docker_shared::instance_runtime(&inst.container_name).await == "running" {
            if let Ok(c) = &client {
                if let Ok(resp) = c.get(&probe_url).send().await {
                    if !resp.status().is_server_error() {
                        upstream_ready = true;
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
    }
    if !upstream_ready {
        return Err("容器启动超时，请稍后重试或查看日志".into());
    }
    {
        let mut f = sleeping().lock().unwrap();
        clear_sleeping_locked(&mut f, &inst.id, true);
    }
    journal::append_instance(&inst.id, "[idle-sleep] 应用已从休眠唤醒（原地启动，数据卷与登录态保留）");
    Ok(true)
}

/// 单轮休眠调度：遍历的应用中，无 viewer 且连续空闲达阈值、容器运行中、已安装、非排除项 → stop。
/// 同时负责清理「已被手动启动」的休眠标记，以及配置关闭时复位计时。
pub async fn tick(s: &AppState, cfg: &IdleSleepConfig) {
    if !cfg.enabled {
        // 关闭时清空计时表，避免下次打开开关立刻休眠尚未重新观测的应用。
        idle_since().lock().unwrap().clear();
        return;
    }
    let apps = s.apps.list();
    let provisioning = s.provisioning.lock().await.clone();
    for inst in apps {
        if cfg.exclude_ids.iter().any(|x| x == &inst.id) {
            idle_since().lock().unwrap().remove(&inst.id);
            continue;
        }
        // 若此前休眠、现在容器已在运行（例如管理员手动启动），清掉休眠标记恢复常态。
        if sleeping().lock().unwrap().sleeping.contains_key(&inst.id)
            && crate::docker_shared::instance_runtime(&inst.container_name).await == "running"
        {
            let mut f = sleeping().lock().unwrap();
            clear_sleeping_locked(&mut f, &inst.id, true);
        }
        // 正在创建/安装/拉取的应用不休眠
        if provisioning.contains_key(&inst.id) {
            idle_since().lock().unwrap().remove(&inst.id);
            continue;
        }
        if crate::remote_viewers::has_viewer(&inst.id) {
            idle_since().lock().unwrap().remove(&inst.id);
            continue;
        }
        let threshold = Duration::from_secs(cfg.idle_minutes as u64 * 60);
        let idle_long_enough = {
            let mut m = idle_since().lock().unwrap();
            let entry = m.entry(inst.id.clone()).or_insert_with(Instant::now);
            entry.elapsed() >= threshold
        };
        if !idle_long_enough {
            continue;
        }
        // 容器未运行 / 状态快照未安装（尚未装好客户端）都不休眠
        if crate::docker_shared::instance_runtime(&inst.container_name).await != "running" {
            continue;
        }
        let status = crate::app_status::app_status(&inst).await;
        if status.get("installed").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        // 二次确认无 viewer（防止判定窗口内用户刚好点开桌面）
        if crate::remote_viewers::has_viewer(&inst.id) {
            idle_since().lock().unwrap().remove(&inst.id);
            continue;
        }
        journal::append_instance(
            &inst.id,
            &format!("[idle-sleep] 连续空闲 {} 分钟无人观看，自动休眠（释放内存/CPU，数据卷与登录态保留）", cfg.idle_minutes),
        );
        if let Err(e) = stop_instance(&inst).await {
            journal::append_instance(&inst.id, &format!("[idle-sleep] 休眠失败：{}", crate::txt::trunc_chars(&e, 160)));
            continue;
        }
        {
            let mut f = sleeping().lock().unwrap();
            f.sleeping.insert(inst.id.clone(), SleepEntry { at_ms: now_ms(), status });
            persist_locked(&f);
        }
        idle_since().lock().unwrap().remove(&inst.id);
    }
}

/// 启动空闲自动休眠调度器（60s tick，默认关闭）。
pub fn start(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(TICK_SECS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let cfg = config_of(&state);
            if cfg.enabled {
                tick(&state, &cfg).await;
            } else {
                // 关闭态只做轻量复位，不碰 docker。
                idle_since().lock().unwrap().clear();
            }
        }
    });
    journal::append_panel("INFO", "[idle-sleep] 空闲自动休眠调度已启用（60s tick，默认关闭，可在系统管理配置）");
}

/// 向 lock_probe 注册本模块全局 std Mutex 探针。
pub fn register_probes() {
    crate::lock_probe::register("idle_sleep.state", || sleeping().try_lock().is_err() || idle_since().try_lock().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_to_disabled() {
        let c = config_from_settings(&json!({}));
        assert_eq!(c, IdleSleepConfig { enabled: false, idle_minutes: 30, exclude_ids: vec![] });
    }

    #[test]
    fn config_parses_and_clamps() {
        let c = config_from_settings(&json!({
            "panelConfig": {
                "idleSleepEnabled": true,
                "idleSleepMinutes": 45,
                "idleSleepExcludeIds": ["app-a", " app-b ", ""]
            }
        }));
        assert!(c.enabled);
        assert_eq!(c.idle_minutes, 45);
        assert_eq!(c.exclude_ids, vec!["app-a", "app-b"]);

        let c2 = config_from_settings(&json!({ "panelConfig": { "idleSleepMinutes": 99999 } }));
        assert_eq!(c2.idle_minutes, MAX_IDLE_MINUTES);
        let c3 = config_from_settings(&json!({ "panelConfig": { "idleSleepMinutes": 0 } }));
        assert_eq!(c3.idle_minutes, MIN_IDLE_MINUTES);
    }

    #[test]
    fn sleeping_entry_roundtrip() {
        let f = SleepFile {
            sleeping: HashMap::from([(
                "inst-1".into(),
                SleepEntry { at_ms: 123, status: json!({ "installed": true, "phase": "idle" }) },
            )]),
        };
        let s = serde_json::to_string(&f).unwrap();
        let back: SleepFile = serde_json::from_str(&s).unwrap();
        assert_eq!(back.sleeping["inst-1"].status["installed"], true);
    }
}
