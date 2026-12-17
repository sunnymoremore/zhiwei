//! 【1.8.0】AI auto-reply failure alerts: when consecutive failures hit a threshold, push to the
//! panel via SSE; the frontend shows a desktop notification. Kept separate from unread
//! notifications: unread = "new message arrived", this = "auto reply / link fetch is broken".
//! Consecutive-failure counting is keyed by app+kind; a success resets it to zero, and after
//! alerting it resets too (so the same failure doesn't spam every round).
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use tokio::sync::broadcast;

/// SSE 告警通道（对齐 addAlertClient/broadcastAlert）：每订阅者独立 Receiver，按 app 无关的全局流广播。
static ALERT_TX: LazyLock<broadcast::Sender<Value>> = LazyLock::new(|| broadcast::channel(64).0);

/// 注册告警订阅者；返回 Receiver（SSE 流转发用）。
pub fn add_alert_client() -> broadcast::Receiver<Value> {
    ALERT_TX.subscribe()
}

pub fn broadcast_alert(payload: Value) {
    let _ = ALERT_TX.send(payload);
}

/// 连续失败计数：key = instanceId + '|' + kind
static STREAKS: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 记录一次失败；达到阈值时广播一次并清零。返回当前连续失败次数。
pub fn report_failure(instance_id: &str, kind: &str, reason: &str, enabled: bool, threshold: i64) -> i64 {
    let key = format!("{instance_id}|{kind}");
    let n = {
        let mut m = STREAKS.lock().unwrap_or_else(|e| e.into_inner());
        let n = *m.entry(key.clone()).or_insert(0) + 1;
        m.insert(key, n);
        n
    };
    if n >= threshold {
        // 达到阈值：无论是否启用广播都清零，防止同一故障每轮刷屏；广播才受 enabled 门控。
        STREAKS.lock().unwrap_or_else(|e| e.into_inner()).remove(&format!("{instance_id}|{kind}"));
        if enabled {
            broadcast_alert(json!({
                "instanceId": instance_id,
                "kind": kind,
                "reason": reason.chars().take(200).collect::<String>(),
                "failures": n,
                "at": now_ms(),
            }));
        }
    }
    n
}

/// 记录一次成功：清零该 app+kind 的连续失败计数。
pub fn clear_failures(instance_id: &str, kind: &str) {
    STREAKS.lock().unwrap_or_else(|e| e.into_inner()).remove(&format!("{instance_id}|{kind}"));
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streak_counts_and_resets() {
        let id = format!("t-alert-{}", std::process::id());
        assert_eq!(report_failure(&id, "reply", "r1", false, 3), 1);
        assert_eq!(report_failure(&id, "reply", "r2", false, 3), 2);
        assert_eq!(report_failure(&id, "reply", "r3", false, 3), 3);
        // 达到阈值后清零
        assert_eq!(report_failure(&id, "reply", "r4", false, 3), 1);
        clear_failures(&id, "reply");
        assert_eq!(report_failure(&id, "reply", "r5", false, 3), 1);
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("ai_alert.STREAKS", || { STREAKS.try_lock().is_err() }); }
