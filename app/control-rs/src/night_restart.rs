//! 夜间定时重启调度（移植 Node `instances/nightRestart.ts`，v0.5.13，每 app 开关、默认关）。
//!
//! 到 stopAt 停容器（保留数据卷），到 startAt 用当前镜像重建启动。目的：清理长时间运行导致的
//! 状态劣化（自发掉登录、内存堆积、Xvnc 卡顿）。风险：会打断远程会话，微信能否免扫码回来由微信
//! 自己决定，面板不保证。执行记录按天持久化（与 registry 同目录 night-restart.json），面板重启
//! 后当天同一 stop/start 不会重复执行。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use chrono::{Local, NaiveDateTime, Timelike};

use crate::apps::AppStore;
use crate::docker_lifecycle::{run_instance, stop_instance};
use crate::journal;
use crate::state::AppState;

const WINDOW_MIN: i32 = 30; // 计划时间后 30 分钟内仍执行（覆盖面板短暂未运行）；超过则跳过不补跑。

fn state_file() -> std::path::PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".to_string());
    let dir = std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("/data"));
    dir.join("night-restart.json")
}

/// instId -> { "stop"|"start" -> "YYYY-MM-DD:HH:MM" }
fn fired() -> &'static Mutex<HashMap<String, HashMap<String, String>>> {
    static M: OnceLock<Mutex<HashMap<String, HashMap<String, String>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(load()))
}

fn load() -> HashMap<String, HashMap<String, String>> {
    std::fs::read_to_string(state_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn persist() {
    let json = serde_json::to_string_pretty(&*fired().lock().unwrap()).unwrap_or_default();
    let path = state_file();
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::write(&tmp, json);
    let _ = std::fs::rename(&tmp, &path);
}

fn today(now: &NaiveDateTime) -> String {
    now.format("%Y-%m-%d").to_string()
}

fn parse_hhmm(s: &str) -> Option<(i32, i32)> {
    // ^([01]\d|2[0-3]):[0-5]\d$
    let bytes = s.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    let h: i32 = str::from_utf8(&bytes[0..2]).ok()?.parse().ok()?;
    let m: i32 = str::from_utf8(&bytes[3..5]).ok()?.parse().ok()?;
    if (0..=23).contains(&h) && (0..=59).contains(&m) {
        Some((h, m))
    } else {
        None
    }
}

/// 是否处于 HH:MM 执行窗口内且当天该动作尚未执行；返回可认领的 key，否则 None。
fn due(inst_id: &str, kind: &str, hhmm: Option<&str>, now: &NaiveDateTime) -> Option<String> {
    let hhmm = hhmm?;
    let (h, m) = parse_hhmm(hhmm)?;
    let target = h * 60 + m;
    let cur = now.hour() as i32 * 60 + now.minute() as i32;
    if cur < target || cur >= target + WINDOW_MIN {
        return None;
    }
    let key = format!("{}:{}", today(now), hhmm);
    let f = fired().lock().unwrap();
    if f.get(inst_id).and_then(|r| r.get(kind)).map(|v| *v == key).unwrap_or(false) {
        return None;
    }
    Some(key)
}

fn mark(inst_id: &str, kind: &str, key: &str) {
    fired()
        .lock()
        .unwrap()
        .entry(inst_id.to_string())
        .or_default()
        .insert(kind.to_string(), key.to_string());
    persist();
}

/// 单轮调度：遍历启用夜间重启的应用，到点先 stop、否则到点 start（同一 tick 不同时做两件事）。
pub async fn tick(apps: &AppStore) {
    let now = crate::zwtime::now().naive_local();
    for inst in apps.list() {
        let Some(cfg) = &inst.night_restart else { continue };
        if cfg.enabled != Some(true) {
            continue;
        }
        if let Some(key) = due(&inst.id, "stop", cfg.stop_at.as_deref(), &now) {
            mark(&inst.id, "stop", &key);
            journal::append_instance(&inst.id, &format!("[night-restart] 到点 {}，停止容器（数据卷保留）", cfg.stop_at.as_deref().unwrap_or("")));
            if let Err(e) = stop_instance(&inst).await {
                journal::append_instance(&inst.id, &format!("[night-restart] 停止失败：{}", crate::txt::trunc_chars(&e, 160)));
            }
            continue; // 同一 tick 不既停又起
        }
        if let Some(key) = due(&inst.id, "start", cfg.start_at.as_deref(), &now) {
            mark(&inst.id, "start", &key);
            journal::append_instance(&inst.id, &format!("[night-restart] 到点 {}，重建启动容器（保留数据卷）", cfg.start_at.as_deref().unwrap_or("")));
            if let Err(e) = run_instance(&inst, true).await {
                // keepImage=true：幂等，保留当前镜像，绝不隐式换版本
                journal::append_instance(&inst.id, &format!("[night-restart] 启动失败：{}", crate::txt::trunc_chars(&e, 160)));
            }
        }
    }
}

/// 启动夜间重启调度器（60s tick，默认无 app 开启即无操作）。对齐 Node startNightRestartScheduler。
pub fn start(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            tick(&state.apps).await;
        }
    });
    journal::append_panel("INFO", "[night-restart] 夜间定时重启调度已启用（60s tick，默认关闭）");
}

/// 向 lock_probe 注册本模块全局 std Mutex 探针。
pub fn register_probes() {
    crate::lock_probe::register("night_restart.fired", || fired().try_lock().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> NaiveDateTime {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().naive_local()
    }

    #[test]
    fn parse_hhmm_validates() {
        assert_eq!(parse_hhmm("03:30"), Some((3, 30)));
        assert_eq!(parse_hhmm("23:59"), Some((23, 59)));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("3:30"), None);
        assert_eq!(parse_hhmm("03:60"), None);
    }

    #[test]
    fn due_window_and_dedup() {
        reset_fired_for_test();
        // 用唯一 inst id 避免与其它测试串扰（fired 是全局）
        let inst = "nrtest-window";
        let now = at(2026, 12, 8, 3, 40); // 计划 03:30，窗口 [03:30,04:00)
        // 未到点（03:20）
        assert!(due(inst, "stop", Some("03:30"), &at(2026, 12, 8, 3, 20)).is_none());
        // 窗口内
        let k = due(inst, "stop", Some("03:30"), &now);
        assert_eq!(k.as_deref(), Some("2026-12-08:03:30"));
        // 超出窗口（04:00 起）
        assert!(due(inst, "stop", Some("03:30"), &at(2026, 12, 8, 4, 0)).is_none());
        // 认领并标记后，同 key 当天不再触发
        if let Some(key) = k {
            mark(inst, "stop", &key);
            assert!(due(inst, "stop", Some("03:30"), &now).is_none());
        }
    }

    /// 测试自隔离：fired() 是 OnceLock 全局且经 PANEL_DATA 指向的 night-restart.json 懒初始化，
    /// 其它测试（如 clipboard_history）会全局改写 PANEL_DATA 且目录跨运行残留——全量并行跑时
    /// 本测试可能读到上次运行 persist 的同 inst 记录，导致 due() 误判「当天已执行」。
    /// 这里指向全新目录并在拿到全局锁后清空，保证确定性。
    #[cfg(test)]
    fn reset_fired_for_test() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("zw-nr-test-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("PANEL_DATA", dir.join("registry.json"));
        *fired().lock().unwrap() = Default::default();
        let _ = std::fs::remove_dir_all(&dir); // persist 会静默失败，本测试不再依赖文件
    }
}
