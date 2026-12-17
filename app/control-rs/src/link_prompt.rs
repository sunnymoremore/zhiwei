//! 链接提醒（对齐 Node `ai/linkPrompt.ts` + `http/routes/ai.ts` link-prompt 段）。
//!
//! 公众号文章链接在微信内置浏览器被检测到后，不自动打开，而是通过 SSE 推给该应用的
//! 前端订阅者，由用户选择「用 Chromium 打开 / 忽略」。只推 URL + 域名，绝不推会话内容；
//! 权限复用 canAccess。一次性 token：前端只回传 token，服务端据此找回原始 URL 与目标窗口，
//! 防篡改前端借此 API 打开任意链接；token 10 分钟过期且用后即焚。
use crate::docker_shared::exec_capture;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::broadcast;

const TOKEN_TTL_MS: u64 = 10 * 60_000;

#[derive(Clone)]
struct PendingLink {
    instance_id: String,
    url: String,
    window_id: String,
    browser_id: String,
    close_builtin: bool,
    at: u64,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// 每应用一个 broadcast 通道（SSE 订阅者从各自的 Receiver 读 link-found 事件）。
fn clients() -> &'static Mutex<HashMap<String, broadcast::Sender<Value>>> {
    static C: std::sync::OnceLock<Mutex<HashMap<String, broadcast::Sender<Value>>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}
fn pending() -> &'static Mutex<HashMap<String, PendingLink>> {
    static P: std::sync::OnceLock<Mutex<HashMap<String, PendingLink>>> = std::sync::OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or("");
    rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase()
}

/// 新增订阅者；返回 Receiver（SSE 流由它驱动）。
pub fn add_client(id: &str) -> broadcast::Receiver<Value> {
    let mut m = clients().lock().unwrap();
    let tx = m.entry(id.to_string())
        .or_insert_with(|| broadcast::channel(16).0)
        .clone();
    tx.subscribe()
}

/// 当前在线订阅者数（broadcast 存活 Receiver 数）。
pub fn client_count(id: &str) -> usize {
    clients().lock().unwrap().get(id).map(|tx| tx.receiver_count()).unwrap_or(0)
}

/// 注册「检测到链接」事件并推给该应用订阅者，返回一次性 token；无订阅者在线则不入账（避免 pending 堆积）。
/// 由 linkOpen 轮询器消费（切流补齐轮询器后接入）。
#[allow(dead_code)]
pub fn issue_link_prompt(
    instance_id: &str,
    url: &str,
    window_id: &str,
    browser_id: &str,
    close_builtin: bool,
) -> Option<Value> {
    if !(url.starts_with("http://") || url.starts_with("https://")) || host_of(url).is_empty() {
        return None;
    }
    let delivered = client_count(instance_id);
    if delivered == 0 {
        return None;
    }
    let token = format!("{}-{}", now_ms() as u128, uuid::Uuid::new_v4().simple());
    let at = now_ms();
    pending().lock().unwrap().insert(token.clone(), PendingLink {
        instance_id: instance_id.to_string(),
        url: url.to_string(),
        window_id: window_id.to_string(),
        browser_id: browser_id.to_string(),
        close_builtin,
        at,
    });
    // 顺带清理过期项
    let mut p = pending().lock().unwrap();
    p.retain(|_, v| now_ms().saturating_sub(v.at) < TOKEN_TTL_MS);

    let event = json!({
        "instanceId": instance_id,
        "token": token,
        "url": url,
        "host": host_of(url),
        "at": at,
    });
    if let Some(tx) = clients().lock().unwrap().get(instance_id) {
        let _ = tx.send(event.clone());
    }
    crate::journal::append_instance(instance_id, &format!("[link-open] 检测到链接 {}，已弹窗询问用户是否打开", host_of(url)));
    Some(json!({ "token": token, "delivered": delivered }))
}

/// 用户点「忽略」：作废 token，不执行任何打开动作。
pub fn dismiss_link_prompt(token: &str, instance_id: &str) -> bool {
    let mut p = pending().lock().unwrap();
    match p.get(token) {
        Some(v) if v.instance_id == instance_id => {
            p.remove(token);
            true
        }
        _ => false,
    }
}

/// 用户点「用 Chromium 打开」：校验 token → 打开 → 按需关闭内置窗口 → 烧掉 token。
pub async fn confirm_link_prompt(
    token: &str,
    instance_id: &str,
    state: &crate::state::AppState,
) -> Result<Value, String> {
    let p = {
        let mut m = pending().lock().unwrap();
        let p = m.get(token).cloned();
        // 过期即无效；用后即焚（防双击）
        match &p {
            Some(v) if v.instance_id == instance_id && now_ms().saturating_sub(v.at) < TOKEN_TTL_MS => {
                m.remove(token);
                p
            }
            _ => None,
        }
    };
    let p = p.ok_or_else(|| "链接提醒已过期或无效，请重新打开一次链接".to_string())?;
    if !(p.url.starts_with("http://") || p.url.starts_with("https://")) || host_of(&p.url).is_empty() {
        return Err("链接地址无效".to_string());
    }
    let browser = state.apps.find(&p.browser_id)
        .ok_or_else(|| "目标浏览器应用不存在或已被删除".to_string())?;
    if browser.kind() != "chromium" {
        return Err("目标浏览器应用不存在或已被删除".to_string());
    }
    crate::docker_input::open_url_in_instance(&browser, &p.url).await.map_err(|e| e)?;
    crate::journal::append_instance(instance_id, &format!("[link-open] 用户确认后已在浏览器打开：{}", crate::txt::trunc_chars(&p.url, 100)));
    // 这条链接是用户「复制来打开」的，不是要留存的复制内容 → 从剪贴板历史移除。
    crate::clipboard_history::remove_entry_by_text(&p.url);
    if p.close_builtin && !p.window_id.is_empty() && p.window_id.chars().all(|c| c.is_ascii_digit()) {
        crate::journal::append_instance(instance_id, &format!("[win-act] link-prompt no-op：用户同意关内置浏览器窗 id={}，但自动关窗已物理移除（不执行任何关窗命令），请手动关闭", p.window_id));
    }
    Ok(json!({ "ok": true, "url": p.url, "browserId": p.browser_id }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_of_parses() {
        assert_eq!(host_of("https://mp.weixin.qq.com/s/abc"), "mp.weixin.qq.com");
        assert_eq!(host_of("http://a.b/c?x=1#y"), "a.b");
        assert_eq!(host_of("not-a-url"), "");
    }

    #[test]
    fn dismiss_burns_token() {
        // 无订阅者时 issue 不入账；直接测 dismiss 对不存在 token 返回 false
        assert!(!dismiss_link_prompt("nonexistent", "app1"));
    }

    #[test]
    fn issue_requires_subscriber() {
        let r = issue_link_prompt("app1", "https://a.b/x", "12", "chromium-app", true);
        assert!(r.is_none(), "无订阅者时不应入账");
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("link_prompt.pending+clients", || { pending().try_lock().is_err() || clients().try_lock().is_err() }); }
