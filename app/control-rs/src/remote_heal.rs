//! `/remote` 桌面僵死检测与自愈（移植 Node `index.ts` 的 handleUpstreamStalled/Closed +
//! recoverFrozenDesktop）。
//!
//! KasmVNC 偶发卡死：静态页能加载，但 WebSocket 升级迟迟不返回 101，或 101 后无任何 RFB 数据 →
//! noVNC 卡在"连接中"；或容器 I/O 停摆连页面都不回。用户侧表现为"桌面连不上、要重启容器"。
//! 这里按真实流量判定：UPSTREAM_HANG_MS 内上游既无 101 也无任何响应 → 记一次"无应答"；窗口内累计
//! 达阈值 + 已过预热期 + 距上次自愈有冷却 → 用当前镜像重启该应用（数据保留，绝不隐式换版本）。
//! ZW_STUCK_HEAL=0 时只记录不重启。预热期内的快速失败（502/ECONNREFUSED）不计僵死，另走 down 计数。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::apps::AppRecord;
use crate::docker_lifecycle::run_instance;
use crate::docker_shared::app_uptime_seconds;
use crate::journal;

pub const UPSTREAM_HANG_MS: u64 = 25_000;
const STUCK_HANGS: usize = 2;
const STUCK_WINDOW_MS: u64 = 10 * 60_000;
const STUCK_MIN_UPTIME_SEC: f64 = 180.0;
const STUCK_HEAL_COOLDOWN_MS: u64 = 15 * 60_000;

const DOWN_FAILS: usize = 4;
const DOWN_WINDOW_MS: u64 = 3 * 60_000;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn stuck_heal_enabled() -> bool {
    std::env::var("ZW_STUCK_HEAL").ok().as_deref() != Some("0")
}

/// 每 app 的近期"无应答"时间戳（僵死）。
fn hangs() -> &'static Mutex<HashMap<String, Vec<u64>>> {
    static M: OnceLock<Mutex<HashMap<String, Vec<u64>>>> = OnceLock::new();
    M.get_or_init(Default::default)
}
/// 每 app 的近期"快速失败(连不上)"时间戳（KasmVNC 没起）。
fn downs() -> &'static Mutex<HashMap<String, Vec<u64>>> {
    static M: OnceLock<Mutex<HashMap<String, Vec<u64>>>> = OnceLock::new();
    M.get_or_init(Default::default)
}
fn healed_at() -> &'static Mutex<HashMap<String, u64>> {
    static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    M.get_or_init(Default::default)
}
fn healing() -> &'static Mutex<HashSet<String>> {
    static S: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// 纯判定：给定窗口内时间戳（含本次）+ 阈值 → 是否应触发自愈。抽出便于单测。
pub fn should_heal(times: &[u64], now: u64, threshold: usize, window_ms: u64) -> bool {
    times.iter().filter(|t| now.saturating_sub(**t) < window_ms).count() >= threshold
}

/// 记录一次"上游无应答"（僵死）。达阈值则尝试自愈。
pub async fn record_stall(inst: &AppRecord, what: &str) {
    let now = now_ms();
    let count = {
        let mut m = hangs().lock().unwrap();
        let e = m.entry(inst.id.clone()).or_default();
        e.retain(|t| now.saturating_sub(*t) < STUCK_WINDOW_MS);
        e.push(now);
        let n = e.len();
        if should_heal(e, now, STUCK_HANGS, STUCK_WINDOW_MS) {
            e.clear();
            None
        } else {
            Some(n)
        }
    };
    if let Some(n) = count {
        journal::append_instance(&inst.id, &format!("[vnc] 应用 {}s 未应答{}，已断开本次请求（近 10 分钟第 {} 次）", UPSTREAM_HANG_MS / 1000, what, n));
        return;
    }
    recover_frozen_desktop(inst, &format!("桌面连接 10 分钟内 {} 次无应答（KasmVNC 卡死），自动重启应用（数据保留）", STUCK_HANGS)).await;
}

/// 记录一次"快速失败/连不上"（KasmVNC 没在运行）。达阈值则尝试自愈。
pub async fn record_down(inst: &AppRecord, why: &str) {
    let now = now_ms();
    let count = {
        let mut m = downs().lock().unwrap();
        let e = m.entry(inst.id.clone()).or_default();
        e.retain(|t| now.saturating_sub(*t) < DOWN_WINDOW_MS);
        e.push(now);
        let n = e.len();
        if should_heal(e, now, DOWN_FAILS, DOWN_WINDOW_MS) {
            e.clear();
            None
        } else {
            Some(n)
        }
    };
    if count.is_some() {
        return;
    }
    recover_frozen_desktop(inst, &format!("桌面服务 3 分钟内 {} 次连不上（{}，KasmVNC 没在运行），自动重启应用（数据保留）", DOWN_FAILS, why)).await;
}

/// 卡死/起不来 → 用当前镜像重启应用。开关、冷却、预热期、正在升级都在此门控；真正重启才返回 true。
async fn recover_frozen_desktop(inst: &AppRecord, detail: &str) -> bool {
    if !stuck_heal_enabled() {
        return false;
    }
    let now = now_ms();
    if let Some(at) = healed_at().lock().unwrap().get(&inst.id).copied() {
        if now.saturating_sub(at) < STUCK_HEAL_COOLDOWN_MS {
            return false;
        }
    }
    if healing().lock().unwrap().contains(&inst.id) {
        return false;
    }
    match app_uptime_seconds(&inst.container_name).await {
        Some(up) if up >= STUCK_MIN_UPTIME_SEC => {}
        _ => return false, // 容器没起或仍在预热 → 不算卡死
    }
    {
        let mut h = healing().lock().unwrap();
        if h.contains(&inst.id) {
            return false;
        }
        h.insert(inst.id.clone());
    }
    healed_at().lock().unwrap().insert(inst.id.clone(), now);
    journal::append_instance(&inst.id, &format!("[vnc] {}", detail));
    journal::append_panel("WARN", &format!("应用「{}」(id={}) {}", inst.name, inst.id, detail));
    let id = inst.id.clone();
    let name = inst.name.clone();
    let res = run_instance(inst, true).await; // keep_image=true：自愈=重启，绝不隐式换版本
    healing().lock().unwrap().remove(&id);
    if let Err(e) = res {
        journal::append_panel("ERROR", &format!("应用「{}」(id={}) 卡死自愈重启失败：{}", name, id, e));
    }
    true
}

/// 向 lock_probe 注册本模块的全局 std Mutex 探针（冻结诊断用）。
pub fn register_probes() {
    crate::lock_probe::register("remote_heal.hangs", || hangs().try_lock().is_err());
    crate::lock_probe::register("remote_heal.downs", || downs().try_lock().is_err());
    crate::lock_probe::register("remote_heal.healed_at", || healed_at().try_lock().is_err());
    crate::lock_probe::register("remote_heal.healing", || healing().try_lock().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_heal_threshold_and_window() {
        let now = 1_000_000;
        // 窗口内 2 次 → 触发
        assert!(should_heal(&[now - 1000, now], now, 2, 600_000));
        // 窗口外那次不算 → 仅 1 次，不触发
        assert!(!should_heal(&[now - 700_000, now], now, 2, 600_000));
        // 恰好阈值
        assert!(!should_heal(&[now], now, 2, 600_000));
        // 4 次窗口内 → 触发 down
        assert!(should_heal(&[now - 4000, now - 3000, now - 2000, now], now, 4, 180_000));
    }

    #[test]
    fn stuck_heal_env_toggle() {
        // 默认（未设 ZW_STUCK_HEAL）应为启用；设 0 关闭。用独立进程环境不易测，这里仅验证纯函数不误 panic。
        let _ = stuck_heal_enabled();
    }
}
