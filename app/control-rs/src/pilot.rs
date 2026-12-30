//! 桌面操作控制锁（对齐 Node `http/context.ts` 的 pilot 域）：
//! 心跳软锁（CONTROL_TTL 10s）、申请控制/强夺、单链接接管
//! （viewer 标识 + superseded 记忆）、AI 让路（AI_YIELD_TTL）。
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const CONTROL_TTL: i64 = 10_000;
#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 用户最后一次敲键后，AI（自动回复/开链接）继续让路的窗口；故意比 CONTROL_TTL 长。
pub const AI_YIELD_TTL: i64 = 15_000;

#[derive(Debug, Clone)]
pub struct ControlHolder {
    pub user_id: String,
    pub username: String,
    pub at: i64,
    pub key_at: i64,
}

#[derive(Debug, Clone)]
pub struct ReplacedBy {
    pub by: String,
    pub at: i64,
}

struct PilotState {
    holders: HashMap<String, ControlHolder>,
    superseded: HashMap<String, HashMap<String, ReplacedBy>>,
    key_at: HashMap<String, i64>, // 输入端点维护的 keyAt（AI 让路判断）
    sched_active: std::collections::HashSet<String>, // 定时发送占屏实例集
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
const SUPERSEDED_KEEP: usize = 32;

fn state() -> &'static Mutex<PilotState> {
    static S: OnceLock<Mutex<PilotState>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(PilotState { holders: HashMap::new(), superseded: HashMap::new(), key_at: HashMap::new(), sched_active: Default::default() }))
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// viewer 标识：完整页加载时生成，随 ws URL 与输入调用携带。
pub fn valid_viewer_id(v: &str) -> bool {
    !v.is_empty() && (8..=64).contains(&v.len()) && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 读 viewer：header x-zhiwei-viewer 或 query ?v=
pub fn viewer_from(headers: &axum::http::HeaderMap, query: &std::collections::HashMap<String, String>) -> Option<String> {
    if let Some(v) = headers.get("x-zhiwei-viewer").and_then(|h| h.to_str().ok()) {
        if valid_viewer_id(v) {
            return Some(v.to_string());
        }
    }
    let v = query.get("v")?;
    valid_viewer_id(v).then(|| v.clone())
}

pub fn taken_over_by(inst_id: &str, viewer: Option<&str>) -> Option<ReplacedBy> {
    let st = state().lock().unwrap();
    let v = viewer?;
    st.superseded.get(inst_id)?.get(v).cloned()
}

/// 页面被别的页面取代时记录（新页开启后旧页标记；容量裁剪最旧）。routes_remote 在 VNC 接管时调用。
pub fn mark_superseded(inst_id: &str, old_viewer: &str, by: &str) {
    let mut st = state().lock().unwrap();
    let m = st.superseded.entry(inst_id.to_string()).or_default();
    m.insert(old_viewer.to_string(), ReplacedBy { by: by.to_string(), at: now_ms() });
    while m.len() > SUPERSEDED_KEEP {
        if let Some(oldest) = m.keys().next().cloned() {
            m.remove(&oldest);
        } else {
            break;
        }
    }
}

/// 页面主动离开时清除自己的 superseded 记录（使旧页不再因残留标记而无法操作）。
pub fn forget_superseded(inst_id: &str, viewer: &str) {
    let mut st = state().lock().unwrap();
    if let Some(m) = st.superseded.get_mut(inst_id) {
        m.remove(viewer);
    }
}

pub fn superseded_busy(s: &ReplacedBy) -> Value {
    json!({
        "error": format!("「{}」已在别处打开这个应用，这个页面不能再操作；要在这里用，请点「在这里继续使用」", s.by),
        "code": "superseded",
    })
}

pub fn control_busy(holder: &str) -> Value {
    json!({
        "error": format!("「{holder}」正在操作，你当前为只读；要操作请先点「申请控制」"),
        "holder": holder,
    })
}

/// 操作端点控制检查（对齐 takeDesktopControl）：被取代页一律拒；他人持锁（TTL 内）拒；
/// 否则本次操作视为接管/续期。返回 Some(busy) = 拒绝。
pub fn take_desktop_control(user_id: &str, username: &str, inst_id: &str, viewer: Option<&str>) -> Option<Value> {
    if let Some(sup) = taken_over_by(inst_id, viewer) {
        return Some(superseded_busy(&sup));
    }
    let mut st = state().lock().unwrap();
    let now = now_ms();
    if let Some(h) = st.holders.get(inst_id) {
        if h.user_id != user_id && now - h.at <= CONTROL_TTL {
            return Some(control_busy(&h.username));
        }
    }
    st.holders.insert(inst_id.to_string(), ControlHolder { user_id: user_id.to_string(), username: username.to_string(), at: now, key_at: 0 });
    None
}

/// 键盘输入续 keyAt（对齐 beat kind=key：独立于控制心跳的"正在打字"时间）。
pub fn touch_key_at(inst_id: &str) {
    let mut st = state().lock().unwrap();
    if let Some(h) = st.holders.get_mut(inst_id) {
        h.key_at = now_ms();
    }
    st.key_at.insert(inst_id.to_string(), now_ms());
}

/// 定时发送占屏守卫（竞态修复）：sched 执行链持锁期间 ai-reply 让行，
/// 避免两条循环同窗抢键盘/剪贴板/浮层。Drop 自动释放，早退路径不泄漏。
pub struct SchedUiGuard {
    inst: String,
}

pub fn sched_ui_guard(inst_id: &str) -> SchedUiGuard {
    state().lock().unwrap().sched_active.insert(inst_id.to_string());
    SchedUiGuard { inst: inst_id.to_string() }
}

pub fn sched_ui_active(inst_id: &str) -> bool {
    state().lock().unwrap().sched_active.contains(inst_id)
}

impl Drop for SchedUiGuard {
    fn drop(&mut self) {
        state().lock().unwrap().sched_active.remove(&self.inst);
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// AI 是否应让路：最近 AI_YIELD_TTL 内用户仍在打字（对齐 aiIsYielding 语义）。
pub fn ai_is_yielding(inst_id: &str) -> bool {
    let st = state().lock().unwrap();
    let now = now_ms();
    if let Some(t) = st.key_at.get(inst_id) {
        if now - *t <= AI_YIELD_TTL {
            return true;
        }
    }
    if let Some(h) = st.holders.get(inst_id) {
        if now - h.key_at <= AI_YIELD_TTL && h.key_at > 0 {
            return true;
        }
    }
    false
}

/// pilot beat（对齐 POST /pilot/beat）：无人持有/超时/已是自己 → 直接接管。
pub fn beat(user_id: &str, username: &str, inst_id: &str, viewer: Option<&str>, kind: &str) -> Result<Value, (u16, Value)> {
    if let Some(sup) = taken_over_by(inst_id, viewer) {
        return Err((409, superseded_busy(&sup)));
    }
    let mut st = state().lock().unwrap();
    let now = now_ms();
    let prev = st.holders.get(inst_id).cloned();
    match prev {
        None => {
            st.holders.insert(inst_id.to_string(), ControlHolder { user_id: user_id.to_string(), username: username.to_string(), at: now, key_at: 0 });
            Ok(json!({ "mine": true, "holder": username }))
        }
        Some(h) if now - h.at > CONTROL_TTL || h.user_id == user_id => {
            let key_at = if kind == "key" {
                now
            } else if now - h.at <= CONTROL_TTL {
                h.key_at
            } else {
                0
            };
            st.holders.insert(inst_id.to_string(), ControlHolder { user_id: user_id.to_string(), username: username.to_string(), at: now, key_at });
            Ok(json!({ "mine": true, "holder": username }))
        }
        Some(h) => Ok(json!({ "mine": false, "holder": h.username })),
    }
}

/// pilot 只读视图（对齐 GET /pilot）：超 TTL 算空闲。
pub fn pilot_view(user_id: &str, inst_id: &str, viewer: Option<&str>) -> Value {
    let superseded = taken_over_by(inst_id, viewer);
    let st = state().lock().unwrap();
    let sup_json = superseded.map(|s| json!({ "by": s.by, "at": s.at }));
    match st.holders.get(inst_id) {
        None => json!({ "free": true, "mine": false, "holder": null, "superseded": sup_json }),
        Some(h) if now_ms() - h.at > CONTROL_TTL => {
            json!({ "free": true, "mine": false, "holder": null, "superseded": sup_json })
        }
        Some(h) => json!({ "free": false, "mine": h.user_id == user_id, "holder": h.username, "superseded": sup_json }),
    }
}

/// 强夺（对齐 POST /pilot/grab）：直接抢操作权。
pub fn grab(user_id: &str, username: &str, inst_id: &str, viewer: Option<&str>) -> Result<Value, (u16, Value)> {
    if let Some(sup) = taken_over_by(inst_id, viewer) {
        return Err((409, superseded_busy(&sup)));
    }
    let mut st = state().lock().unwrap();
    st.holders.insert(inst_id.to_string(), ControlHolder { user_id: user_id.to_string(), username: username.to_string(), at: now_ms(), key_at: 0 });
    Ok(json!({ "mine": true, "holder": username }))
}

/// 向 lock_probe 注册本模块全局 std Mutex 探针。
pub fn register_probes() {
    crate::lock_probe::register("pilot.state", || state().try_lock().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_id_rules() {
        assert!(valid_viewer_id("abcdefgh"));
        assert!(valid_viewer_id("A-b_c0123456789"));
        assert!(!valid_viewer_id("short"));
        assert!(!valid_viewer_id(&"a".repeat(65)));
        assert!(!valid_viewer_id("abc/def"));
    }

    #[test]
    fn control_lock_lifecycle() {
        // 抢锁 → 他人被拒（409 busy）→ 自己续期不受限
        assert!(take_desktop_control("u1", "alice", "app-x", None).is_none());
        let busy = take_desktop_control("u2", "bob", "app-x", None);
        assert!(busy.is_some());
        assert!(busy.unwrap().get("holder").and_then(|v| v.as_str()).unwrap().contains("alice"));
        assert!(take_desktop_control("u1", "alice", "app-x", None).is_none());
    }

    #[test]
    fn beat_grab_and_pilot_view() {
        let v = beat("u1", "alice", "app-y", None, "mouse").unwrap();
        assert_eq!(v["mine"], json!(true));
        // beat 认可同一用户
        let v2 = beat("u1", "alice", "app-y", None, "key").unwrap();
        assert_eq!(v2["mine"], json!(true));
        // 他人 beat 只读上报
        let v3 = beat("u2", "bob", "app-y", None, "mouse").unwrap();
        assert_eq!(v3["mine"], json!(false));
        assert_eq!(v3["holder"], json!("alice"));
        // grab 强夺成功
        let g = grab("u2", "bob", "app-y", None).unwrap();
        assert_eq!(g["mine"], json!(true));
        let view = pilot_view("u2", "app-y", None);
        assert_eq!(view["mine"], json!(true));
    }

    #[test]
    fn key_at_yielding() {
        // 无键入记录 → 不让路
        assert!(!ai_is_yielding("app-z"));
        touch_key_at("app-z");
        assert!(ai_is_yielding("app-z"));
    }

    #[test]
    fn sched_ui_guard_sets_and_releases() {
        assert!(!sched_ui_active("app-g"));
        {
            let _g = sched_ui_guard("app-g");
            assert!(sched_ui_active("app-g"));
            assert!(!sched_ui_active("app-h"));
        }
        assert!(!sched_ui_active("app-g"));
    }
}
