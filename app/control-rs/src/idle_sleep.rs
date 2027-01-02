//! 空闲自动休眠调度（1.4.0，配置项化，默认关闭）。
//!
//! 设计目标：在「常驻占资源」与「完全关停」之间，给长期无人观看的桌面应用释放内存/CPU，
//! 同时保留数据卷里的微信登录态与聊天记录，用户再次打开时无感唤醒（免扫码）。
//!
//! 全局配置位于 registry.settings.panelConfig（默认关闭，不影响现有行为）：
//!   idleSleepEnabled: bool        空闲休眠总开关，默认 false
//!   idleSleepMinutes: u32         无 viewer 连续空闲分钟数，默认 30（钳制 1..=1440）
//!   idleSleepExcludeIds: string[] 全局永不休眠的应用 id 列表（仅对 inherit 应用生效）
//!
//! 定时休眠/唤醒只存在于应用级策略（registry.apps[].idleSleep）：
//!   mode: "inherit"（默认，跟随全局空闲休眠）| "off"（永不休眠）| "custom"（独立设置）
//!   custom 下 idleMinutes / sleepAt / wakeAt 任一非空即生效，且全局开关关闭时也可单独生效。
//!
//! ── 多种动作叠加的优先级（同 tick 内执行顺序自上而下，互有幂等保护）──────────
//! 1) 定时唤醒 > 定时休眠 > 空闲休眠：同一分钟既是 sleepAt 又是 wakeAt 时只唤醒
//!    （前端禁止同值，后端兜底跳过该分钟的休眠动作）。
//! 2) 已休眠应用碰到自己的定时休眠点：容器已停，sleepable_status 返回 None，保持休眠
//!    不动作（当天记去重，不会反复尝试）。
//! 3) 已休眠应用碰到定时唤醒点：无论它此前因空闲休眠还是定时休眠进入休眠态，一律唤醒。
//! 4) 正在被观看（有 viewer）时到达定时休眠点：本次跳过（记去重），用户离开后由
//!    空闲计时兜底休眠——绝不在有人使用时打断。
//! 5) 定时唤醒后无人使用：idle_since 计时已清零，重新按 idle_minutes 空闲计时，
//!    达到阈值后再次休眠（节能优先，属预期行为）。
//! 6) 手动停用/未安装/创建安装中的应用：不参与任何休眠与定时唤醒动作
//!    （定时唤醒只遍历 sleeping 标记，即休眠系统自己停掉的应用）。
//! 7) "off" 永不休眠覆盖一切休眠动作；custom 的空闲与定时相互独立、先到先触发。
//!
//! 定时任务每天每应用每类最多触发一次（按应用 id + 本地日期去重，持久化到
//! idle-sleep.json，面板重启不会重复触发）。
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

use chrono::{Datelike, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;

use crate::docker_lifecycle::{ensure_running, stop_instance};
use crate::journal;
use crate::state::AppState;
use crate::zwtime;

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

/// 校验并归一 "HH:MM"（24 小时制，补零）；空/非法一律 None（不启用定时任务）。
pub fn parse_hhmm(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let (h, m) = s.split_once(':')?;
    if !(1..=2).contains(&h.len()) || m.len() != 2 || !h.bytes().all(|b| b.is_ascii_digit()) || !m.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
    if h > 23 || m > 59 {
        return None;
    }
    Some(format!("{h:02}:{m:02}"))
}

/// 从 panelConfig 解析配置（缺省/非法值一律回落到安全默认：关闭）。
/// 旧版全局 idleSleepAt/idleWakeAt 已废弃（定时下沉到应用级），此处不再读取；
/// registry 中残留值由 routes_ops::panel_config_set 保存时顺带清除。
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

/// 单应用最终生效的休眠策略（应用级优先，回落全局）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePolicy {
    pub mode: &'static str,
    pub idle_enabled: bool,
    pub idle_minutes: u32,
    pub sleep_at: Option<String>,
    pub wake_at: Option<String>,
}

pub fn effective_policy(inst: &crate::apps::AppRecord, global: &IdleSleepConfig) -> EffectivePolicy {
    match inst.idle_sleep.as_ref().map(|c| c.mode.as_str()).unwrap_or("inherit") {
        "off" => EffectivePolicy {
            mode: "off",
            idle_enabled: false,
            idle_minutes: global.idle_minutes,
            sleep_at: None,
            wake_at: None,
        },
        "custom" => {
            let c = inst.idle_sleep.as_ref().unwrap();
            let minutes = c.idle_minutes.unwrap_or(global.idle_minutes).clamp(MIN_IDLE_MINUTES, MAX_IDLE_MINUTES);
            EffectivePolicy {
                mode: "custom",
                idle_enabled: c.idle_minutes.is_some(),
                idle_minutes: minutes,
                sleep_at: c.sleep_at.as_deref().and_then(parse_hhmm),
                wake_at: c.wake_at.as_deref().and_then(parse_hhmm),
            }
        }
        _ => {
            let excluded = global.exclude_ids.iter().any(|x| x == &inst.id);
            EffectivePolicy {
                mode: "inherit",
                idle_enabled: global.enabled && !excluded,
                idle_minutes: global.idle_minutes,
                // 全局已无定时计划：inherit 应用只继承空闲休眠，定时仅 custom 可设
                sleep_at: None,
                wake_at: None,
            }
        }
    }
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
    /// 兼容旧版全局当日去重字段（保留，不再作为新调度依据）
    #[serde(default)]
    last_sleep_date: Option<String>,
    #[serde(default)]
    last_wake_date: Option<String>,
    /// 定时任务按应用 id + 本地日期 YYYY-MM-DD 去重，面板重启不重复触发
    #[serde(default)]
    last_sleep_dates: HashMap<String, String>,
    #[serde(default)]
    last_wake_dates: HashMap<String, String>,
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

/// 停掉一个应用并写入休眠快照（空闲休眠与定时休眠共用）。
async fn do_sleep(inst: &crate::apps::AppRecord, status: Value, reason: &str) -> bool {
    journal::append_instance(&inst.id, reason);
    if let Err(e) = stop_instance(inst).await {
        journal::append_instance(&inst.id, &format!("[idle-sleep] 休眠失败：{}", crate::txt::trunc_chars(&e, 160)));
        return false;
    }
    {
        let mut f = sleeping().lock().unwrap();
        f.sleeping.insert(inst.id.clone(), SleepEntry { at_ms: now_ms(), status });
        persist_locked(&f);
    }
    idle_since().lock().unwrap().remove(&inst.id);
    true
}

/// 应用当前是否适合休眠：非创建安装中、容器运行、客户端已安装、无 viewer。
/// 排除与策略已由 effective_policy 统一判定；返回休眠前 appStatus 快照供 list_apps 回填。
async fn sleepable_status(inst: &crate::apps::AppRecord, is_provisioning: bool) -> Option<Value> {
    if is_provisioning {
        return None;
    }
    if crate::docker_shared::instance_runtime(&inst.container_name).await != "running" {
        return None;
    }
    if crate::remote_viewers::has_viewer(&inst.id) {
        return None;
    }
    let status = crate::app_status::app_status(&inst).await;
    if status.get("installed").and_then(|v| v.as_bool()) != Some(true) {
        return None;
    }
    Some(status)
}

/// 每日定时唤醒 / 定时休眠（面板本地时区 zwtime，按应用生效策略、每天每应用每类最多一次）。
/// sleep_at/wake_at 只来自应用级 custom 策略（inherit 恒为 None，即全局无定时）。
/// 叠加优先级见模块注释 1)–7)：定时唤醒只恢复 sleeping 标记中的应用；
/// 已休眠应用碰到定时休眠点保持休眠；正在观看的应用跳过休眠、由空闲计时兜底。
async fn tick_scheduled(s: &AppState, cfg: &IdleSleepConfig) {
    let now = zwtime::now();
    let today = format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day());
    let hhmm = format!("{:02}:{:02}", now.hour(), now.minute());
    let apps = s.apps.list();
    let policies: HashMap<String, EffectivePolicy> = apps.iter().map(|a| (a.id.clone(), effective_policy(a, cfg))).collect();

    // 1) 定时唤醒优先于定时休眠，避免同一分钟「先醒后睡」。
    let mut woke = 0usize;
    let mut wake_failed = 0usize;
    for id in sleeping_ids() {
        if policies.get(&id).and_then(|p| p.wake_at.as_deref()) != Some(hhmm.as_str()) {
            continue;
        }
        if sleeping().lock().unwrap().last_wake_dates.get(&id).map(|s| s.as_str()) == Some(today.as_str()) {
            continue;
        }
        {
            let mut f = sleeping().lock().unwrap();
            f.last_wake_dates.insert(id.clone(), today.clone());
            persist_locked(&f);
        }
        if let Some(inst) = apps.iter().find(|a| a.id == id) {
            match wake(inst).await {
                Ok(true) => woke += 1,
                Ok(false) => {}
                Err(e) => {
                    wake_failed += 1;
                    journal::append_instance(&id, &format!("[idle-sleep] 定时唤醒失败：{}", crate::txt::trunc_chars(&e, 160)));
                }
            }
        }
    }
    if woke + wake_failed > 0 {
        journal::append_panel("INFO", &format!("[idle-sleep] 定时唤醒 {hhmm} 触发：成功 {woke} 个，失败 {wake_failed} 个"));
    }

    // 2) 定时休眠：按各自生效 sleep_at 触发；若该应用同一时刻设有 wake_at 则跳过，防止刚唤醒又被停止。
    let provisioning = s.provisioning.lock().await.clone();
    let mut slept = 0usize;
    for inst in &apps {
        let Some(p) = policies.get(&inst.id) else { continue };
        if p.sleep_at.as_deref() != Some(hhmm.as_str()) || p.wake_at.as_deref() == Some(hhmm.as_str()) {
            continue;
        }
        if sleeping().lock().unwrap().last_sleep_dates.get(&inst.id).map(|s| s.as_str()) == Some(today.as_str()) {
            continue;
        }
        {
            let mut f = sleeping().lock().unwrap();
            f.last_sleep_dates.insert(inst.id.clone(), today.clone());
            persist_locked(&f);
        }
        if let Some(status) = sleepable_status(inst, provisioning.contains_key(&inst.id)).await {
            let reason = format!("[idle-sleep] 定时休眠 {hhmm} 触发（{}策略），自动休眠（释放内存/CPU，数据卷与登录态保留）", p.mode);
            if do_sleep(inst, status, &reason).await {
                slept += 1;
            }
        }
    }
    if slept > 0 {
        journal::append_panel("INFO", &format!("[idle-sleep] 定时休眠 {hhmm} 触发：休眠 {slept} 个应用"));
    }
}

/// 应用是否应处于「空闲计时」状态：容器必须正在运行（已休眠/已停止时挂钟不计入空闲）、
/// 策略允许空闲休眠、且不在创建安装中或有人观看。纯函数便于单测。
pub fn should_track_idle(running: bool, idle_enabled: bool, busy: bool) -> bool {
    running && idle_enabled && !busy
}

/// 单轮调度：定时唤醒/休眠 + 空闲休眠。
/// 空闲部分按每应用有效策略判定（应用级优先、全局回落），无 viewer 且连续空闲达阈值 → stop；
/// 同时负责清理「已被手动启动」的休眠标记，以及无策略应用复位计时。
pub async fn tick(s: &AppState, cfg: &IdleSleepConfig) {
    tick_scheduled(s, cfg).await;
    let apps = s.apps.list();
    // 全局关闭且无应用单独启用空闲休眠、也无休眠标记时，零 Docker 调用直接返回。
    let any_idle = cfg.enabled || apps.iter().any(|a| effective_policy(a, cfg).idle_enabled);
    if !any_idle && sleeping().lock().unwrap().sleeping.is_empty() {
        idle_since().lock().unwrap().clear();
        return;
    }
    let provisioning = s.provisioning.lock().await.clone();
    for inst in apps {
        let policy = effective_policy(&inst, cfg);
        let running = crate::docker_shared::instance_runtime(&inst.container_name).await == "running";
        // 若此前休眠、现在容器已在运行（管理员手动启动 / 外部 docker start，未经面板唤醒）：
        // 清掉休眠标记恢复常态，并**把空闲计时清零**——否则会拿着休眠前（或休眠期间累计）的
        // 空闲时间，在外部拉起后下一轮 tick（60s 内）立刻又把它休眠回去。
        if running && sleeping().lock().unwrap().sleeping.contains_key(&inst.id) {
            {
                let mut f = sleeping().lock().unwrap();
                clear_sleeping_locked(&mut f, &inst.id, true);
            }
            idle_since().lock().unwrap().remove(&inst.id);
        }
        let busy = provisioning.contains_key(&inst.id) || crate::remote_viewers::has_viewer(&inst.id);
        // 容器未运行（已休眠/已停止）时不累计空闲时间：休眠期间挂钟照走，若继续计时，
        // 容器只要被外部拉起就会立刻满足「连续空闲达阈值」再次被休眠。
        if !should_track_idle(running, policy.idle_enabled, busy) {
            idle_since().lock().unwrap().remove(&inst.id);
            continue;
        }
        let threshold = Duration::from_secs(policy.idle_minutes as u64 * 60);
        let idle_long_enough = {
            let mut m = idle_since().lock().unwrap();
            let entry = m.entry(inst.id.clone()).or_insert_with(Instant::now);
            entry.elapsed() >= threshold
        };
        if !idle_long_enough {
            continue;
        }
        let Some(status) = sleepable_status(&inst, false).await else {
            continue;
        };
        // 二次确认无 viewer（防止判定窗口内用户刚好点开桌面）
        if crate::remote_viewers::has_viewer(&inst.id) {
            idle_since().lock().unwrap().remove(&inst.id);
            continue;
        }
        let reason = format!("[idle-sleep] 连续空闲 {} 分钟无人观看（{}策略），自动休眠（释放内存/CPU，数据卷与登录态保留）", policy.idle_minutes, policy.mode);
        do_sleep(&inst, status, &reason).await;
    }
}

/// 启动休眠调度器（60s tick，空闲休眠默认关闭、定时计划默认空）。
pub fn start(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(TICK_SECS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let cfg = config_of(&state);
            tick(&state, &cfg).await;
        }
    });
    journal::append_panel("INFO", "[idle-sleep] 休眠调度已启用（60s tick，空闲休眠默认关闭、定时计划可在应用页配置）");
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
                "idleSleepExcludeIds": ["app-a", " app-b ", ""],
                // 旧版全局定时字段已废弃：即使残留也不影响解析
                "idleSleepAt": "23:00",
                "idleWakeAt": " 7:30 "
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
    fn hhmm_validation() {
        assert_eq!(parse_hhmm("0:05").as_deref(), Some("00:05"));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:60"), None);
        assert_eq!(parse_hhmm("abc"), None);
        assert_eq!(parse_hhmm(""), None);
        assert_eq!(parse_hhmm(" 08:0 ").as_deref(), None);
        assert_eq!(parse_hhmm("8:00").as_deref(), Some("08:00"));
        assert_eq!(parse_hhmm(" 08:05 ").as_deref(), Some("08:05"));
    }

    #[test]
    fn idle_timer_only_tracks_while_running() {
        // 正常：运行中、策略启用、无人观看 → 计时
        assert!(should_track_idle(true, true, false));
        // 已休眠/手动停止：不累计空闲时间（否则休眠期间挂钟照走，外部拉起即被判满 30 分钟又休眠回去）
        assert!(!should_track_idle(false, true, false));
        // 策略关闭 / 正在观看 / 安装中：不计时
        assert!(!should_track_idle(true, false, false));
        assert!(!should_track_idle(true, true, true));
    }

    #[test]
    fn sleeping_entry_roundtrip() {
        let f = SleepFile {
            sleeping: HashMap::from([(
                "inst-1".into(),
                SleepEntry { at_ms: 123, status: json!({ "installed": true, "phase": "idle" }) },
            )]),
            last_sleep_date: Some("2027-01-02".into()),
            last_wake_date: Some("2027-01-02".into()),
            last_sleep_dates: HashMap::from([("inst-1".into(), "2027-01-02".into())]),
            last_wake_dates: HashMap::from([("inst-1".into(), "2027-01-02".into())]),
        };
        let s = serde_json::to_string(&f).unwrap();
        let back: SleepFile = serde_json::from_str(&s).unwrap();
        assert_eq!(back.sleeping["inst-1"].status["installed"], true);
        assert_eq!(back.last_sleep_date.as_deref(), Some("2027-01-02"));
        assert_eq!(back.last_wake_date.as_deref(), Some("2027-01-02"));
        assert_eq!(back.last_sleep_dates["inst-1"], "2027-01-02");
        assert_eq!(back.last_wake_dates["inst-1"], "2027-01-02");
    }

    fn test_inst(id: &str, mode: Option<&str>, minutes: Option<u32>, sleep_at: Option<&str>, wake_at: Option<&str>) -> crate::apps::AppRecord {
        crate::apps::AppRecord {
            id: id.into(),
            name: id.into(),
            app_type: None,
            icon: None,
            container_name: format!("zw-{id}"),
            volume_name: format!("vol-{id}"),
            kasm_user: "u".into(),
            kasm_password: "p".into(),
            created_at: "2027-01-01T00:00:00Z".into(),
            created_by: "admin".into(),
            custom_launch: None,
            mem_soft_limit_mb: None,
            mem_hard_limit_mb: None,
            night_restart: None,
            create_error: None,
            create_error_hint: None,
            create_error_at: None,
            image_tag: None,
            idle_sleep: mode.map(|m| crate::apps::AppIdleSleep {
                mode: m.into(),
                idle_minutes: minutes,
                sleep_at: sleep_at.map(str::to_string),
                wake_at: wake_at.map(str::to_string),
            }),
        }
    }

    #[test]
    fn effective_policy_inherit_and_exclude() {
        // 全局配置残留旧定时字段也不下发：inherit 应用永远没有定时计划
        let g = config_from_settings(&json!({
            "panelConfig": { "idleSleepEnabled": true, "idleSleepMinutes": 40, "idleSleepExcludeIds": ["keep"], "idleSleepAt": "23:00", "idleWakeAt": "07:00" }
        }));
        let normal = effective_policy(&test_inst("a", None, None, None, None), &g);
        assert_eq!(normal, EffectivePolicy { mode: "inherit", idle_enabled: true, idle_minutes: 40, sleep_at: None, wake_at: None });

        let excluded = effective_policy(&test_inst("keep", None, None, None, None), &g);
        assert_eq!(excluded, EffectivePolicy { mode: "inherit", idle_enabled: false, idle_minutes: 40, sleep_at: None, wake_at: None });

        let off = effective_policy(&test_inst("b", Some("off"), None, None, None), &g);
        assert!(!off.idle_enabled && off.sleep_at.is_none() && off.wake_at.is_none());
    }

    #[test]
    fn effective_policy_custom_overrides_global_when_disabled() {
        let g = config_from_settings(&json!({ "panelConfig": { "idleSleepEnabled": false, "idleSleepExcludeIds": ["a"] } }));
        let custom = effective_policy(&test_inst("a", Some("custom"), Some(15), Some("22:30"), Some("6:05")), &g);
        assert_eq!(custom, EffectivePolicy { mode: "custom", idle_enabled: true, idle_minutes: 15, sleep_at: Some("22:30".into()), wake_at: Some("06:05".into()) });

        // custom 仅定时、无空闲时长时，空闲休眠不启用，但定时仍生效
        let sched_only = effective_policy(&test_inst("b", Some("custom"), None, Some("23:15"), None), &g);
        assert!(!sched_only.idle_enabled);
        assert_eq!(sched_only.sleep_at.as_deref(), Some("23:15"));
    }
}
