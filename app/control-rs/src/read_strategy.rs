//! 读取层抽象（对齐 Node ai/readStrategy.ts）：
//! - 会话名查询（contacts）：容器内 bridge 只读查询，10min 缓存 + single-flight；
//! - 结构化快照（data 直读通道）解析 + 用户指令组装（P6b-3c 引擎用）。
//! 全程只读、不碰 UI、不落明文；任何失败静默降级（空列表/null），绝不阻塞主流程。
use crate::apps::AppRecord;
use crate::docker_shared::exec_capture;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const BRIDGE_SCRIPT: &str = "/zw/bridge-svc.py";
const READ_TIMEOUT_MS: u64 = 8_000;
const CONTACTS_TTL_MS: i64 = 10 * 60 * 1000;
const CONTACTS_CACHE_MAX: usize = 300;
#[allow(dead_code)] // P6b-3c 引擎接入后消费
const MAX_TURNS: usize = 16;
#[allow(dead_code)] // P6b-3c 引擎接入后消费
const MAX_TEXT: usize = 4_000;

struct CacheEntry {
    at: i64,
    items: Vec<Value>,
}

static CONTACTS_CACHE: Mutex<Option<HashMap<String, CacheEntry>>> = Mutex::new(None);

#[allow(dead_code)] // P6b-3c 引擎接入后消费
fn clamp_text(v: Option<&str>, max: usize) -> String {
    v.unwrap_or("").trim().chars().take(max).collect()
}

/// 会话名查询（定时发送目标 / 白名单下拉）。要求关键字（空关键字返回空），
/// 上限 30 条。bridge 不可用 → 空数组降级（前端保持手工输入可用）。
pub async fn query_contacts(inst: &AppRecord, keyword: &str, kind: &str) -> Vec<Value> {
    let kw = keyword.trim().chars().take(60).collect::<String>();
    if kw.is_empty() {
        return vec![];
    }
    let key = format!("{}:{}:{}", inst.id, if kind.is_empty() { "all" } else { kind }, kw.to_lowercase());
    // 缓存命中直接返回
    {
        let mut guard = CONTACTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(HashMap::new);
        if let Some(hit) = cache.get(&key) {
            if now_ms() - hit.at < CONTACTS_TTL_MS {
                return hit.items.clone();
            }
        }
    }
    let items = bridge_contacts(inst, &kw, kind).await;
    // bridge 不可用（items 为空的两种来源无法区分）——Node：正常应答（ok:false/空结果）缓存、
    // 异常不缓存。bridge_contacts 内部异常已转空数组，这里对「查询成功但空」与「失败」统一
    // 为：有应答即缓存。为对齐 Node 语义，bridge_contacts 返回 Option：None=失败不缓存。
    if let Some(items) = items {
        let mut guard = CONTACTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(HashMap::new);
        if cache.len() >= CONTACTS_CACHE_MAX {
            // 最近逐出（Node 删第一个 key，近似最旧）
            if let Some(oldest_key) = cache.keys().next().cloned() {
                cache.remove(&oldest_key);
            }
        }
        cache.insert(key, CacheEntry { at: now_ms(), items: items.clone() });
        items
    } else {
        vec![]
    }
}

/// bridge 查询：Some=正常应答（可为空列表，可缓存）；None=异常（不缓存）。
async fn bridge_contacts(inst: &AppRecord, kw: &str, kind: &str) -> Option<Vec<Value>> {
    let args = ["python3", BRIDGE_SCRIPT, "--query", "contacts", kw, kind];
    let raw = tokio::time::timeout(Duration::from_millis(READ_TIMEOUT_MS), exec_capture(&inst.container_name, &args, "abc")).await.ok()?.ok()?;
    let last = raw.trim().split('\n').next_back().unwrap_or("null");
    let parsed: Value = serde_json::from_str(last).ok()?;
    if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return Some(vec![]);
    }
    let Some(items) = parsed.get("items").and_then(|v| v.as_array()) else { return Some(vec![]) };
    let mut out = Vec::new();
    for it in items {
        let name = it.get("name").and_then(|v| v.as_str()).map(|s| s.trim().chars().take(80).collect::<String>()).unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let chat_type = if it.get("chatType").and_then(|v| v.as_str()) == Some("group") { "group" } else { "direct" };
        out.push(json!({ "name": name, "chatType": chat_type }));
        if out.len() >= 30 {
            break;
        }
    }
    Some(out)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------- 结构化快照（data 直读通道） ----------

#[allow(dead_code)] // P6b-3c 引擎接入后消费
fn normalize_chat_type(v: Option<&str>) -> &'static str {
    let s = v.unwrap_or("").to_lowercase();
    if s.contains("group") || s.contains('群') || s.contains("chatroom") {
        return "group";
    }
    if s.contains("direct") || s.contains("single") || s.contains("私聊") || s.contains("单聊") || s.contains("contact") {
        return "direct";
    }
    if s.contains("official") || s.contains("公众号") || s.contains("服务号") || s.contains("subscription") {
        return "official";
    }
    "unknown"
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
fn normalize_turns(v: Option<&Vec<Value>>) -> Vec<Value> {
    let Some(arr) = v else { return vec![] };
    let mut out = Vec::new();
    for raw in arr {
        let Some(obj) = raw.as_object() else { continue };
        out.push(json!({
            "speaker": clamp_text(obj.get("speaker").and_then(|s| s.as_str()), 80),
            "text": clamp_text(obj.get("text").and_then(|s| s.as_str()), MAX_TEXT),
            "fromMe": obj.get("fromMe").and_then(|b| b.as_bool()).unwrap_or(false)
                || obj.get("fromMe").and_then(|b| b.as_str()) == Some("true"),
        }));
        if out.len() >= MAX_TURNS {
            break;
        }
    }
    out
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// bridge 的 JSON → ChatSnapshot。形状非法返回 None（触发回退 VLM）。
pub fn parse_snapshot(json: &Value) -> Option<Value> {
    let obj = json.as_object()?;
    if obj.get("ok").and_then(|v| v.as_bool()) == Some(false) || obj.get("error").is_some() {
        return None;
    }
    let snap = obj.get("snapshot").and_then(|v| v.as_object()).unwrap_or(obj);
    let message = clamp_text(snap.get("message").and_then(|v| v.as_str()), MAX_TEXT);
    if message.is_empty() {
        return None; // 无触发消息 = 不可用，回退 VLM
    }
    let version = snap.get("version").and_then(|v| v.as_f64()).filter(|n| n.is_finite()).unwrap_or(1.0);
    Some(json!({
        "chatType": normalize_chat_type(snap.get("chatType").and_then(|v| v.as_str())),
        "contact": clamp_text(snap.get("contact").and_then(|v| v.as_str()), 120),
        "speaker": clamp_text(snap.get("speaker").and_then(|v| v.as_str()), 80),
        "message": message,
        "context": normalize_turns(snap.get("context").and_then(|v| v.as_array())),
        "msgId": clamp_text(snap.get("msgId").and_then(|v| v.as_str()), 200),
        "version": version as i64,
        "source": "data",
    }))
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// bridge `recent` 直读：只读、不碰 UI、不落明文；任何失败返回 None → 回退 VLM。
pub async fn data_direct_read(inst: &AppRecord, hint: &str) -> Option<Value> {
    let hint_clamped = hint.chars().take(120).collect::<String>();
    let args = ["python3", BRIDGE_SCRIPT, "--query", "recent", hint_clamped.as_str()];
    let raw = tokio::time::timeout(Duration::from_millis(READ_TIMEOUT_MS), exec_capture(&inst.container_name, &args, "abc")).await.ok()?.ok()?;
    let last = raw.trim().split('\n').next_back().unwrap_or("null");
    let parsed: Value = serde_json::from_str(last).ok()?;
    parse_snapshot(&parsed)
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 是否尝试本地直读通道。vlm（默认）从不尝试，与 P2 前行为完全一致。
pub fn should_try_data_direct(mode: Option<&str>) -> bool {
    matches!(mode, Some("data-first") | Some("data-only"))
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 快照 → 文本模型的用户指令（对齐 snapshotToUserMessage）。
pub fn snapshot_to_user_message(snap: &Value, context_turns: usize) -> String {
    let turns = snap
        .get("context")
        .and_then(|v| v.as_array())
        .map(|a| {
            let skip = a.len().saturating_sub(context_turns.max(0));
            a.iter().skip(skip).cloned().collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let lines: Vec<String> = turns
        .iter()
        .filter_map(|t| {
            let from_me = t.get("fromMe").and_then(|v| v.as_bool()).unwrap_or(false);
            let speaker = if from_me { "我".to_string() } else { t.get("speaker").and_then(|v| v.as_str()).unwrap_or("对方").to_string() };
            let text = t.get("text").and_then(|v| v.as_str()).unwrap_or("");
            (!text.trim().is_empty()).then(|| format!("{speaker}：{text}"))
        })
        .collect();
    let mut parts: Vec<String> = Vec::new();
    parts.push("数据来源：本地会话记录（结构化读取，非截图）".into());
    parts.push(format!("会话：{}", snap.get("contact").and_then(|v| v.as_str()).unwrap_or("未知")));
    if !lines.is_empty() {
        parts.push(format!("最近对话：\n{}", lines.join("\n")));
    }
    parts.push(format!(
        "触发消息（{}）：{}",
        snap.get("speaker").and_then(|v| v.as_str()).unwrap_or("对方"),
        snap.get("message").and_then(|v| v.as_str()).unwrap_or("")
    ));
    parts.push("请据此判断是否需要回复并生成回复，严格按字段约定输出 JSON。".into());
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_snapshot_shapes() {
        // ok:false → None
        assert!(parse_snapshot(&json!({ "ok": false, "error": "x" })).is_none());
        // 无 message → None（回退 VLM）
        assert!(parse_snapshot(&json!({ "ok": true, "contact": "a" })).is_none());
        // 完整形状
        let snap = parse_snapshot(&json!({
            "ok": true,
            "snapshot": {
                "chatType": "群聊", "contact": " 测试群 ", "speaker": "张三", "message": "在吗",
                "context": [
                    { "speaker": "我", "text": "早", "fromMe": "true" },
                    { "speaker": "张三", "text": "  在吗  " },
                    { "bad": 1 }
                ],
                "msgId": "m1", "version": 2
            }
        }))
        .unwrap();
        assert_eq!(snap["chatType"], "group");
        assert_eq!(snap["contact"], "测试群");
        assert_eq!(snap["version"], 2);
        // Node 对 {bad:1} 同样生成一条空 turn（typeof object 即通过）
        assert_eq!(snap["context"].as_array().unwrap().len(), 3);
        assert_eq!(snap["context"][0]["fromMe"], true);
    }

    #[test]
    fn chat_type_normalization() {
        assert_eq!(normalize_chat_type(Some("group")), "group");
        assert_eq!(normalize_chat_type(Some("私聊")), "direct");
        assert_eq!(normalize_chat_type(Some("公众号消息")), "official");
        assert_eq!(normalize_chat_type(Some("")), "unknown");
        assert_eq!(normalize_chat_type(None), "unknown");
    }

    #[test]
    fn snapshot_user_message_layout() {
        let snap = json!({
            "contact": "测试群", "speaker": "张三", "message": "在吗",
            "context": [
                { "speaker": "我", "text": "早", "fromMe": true },
                { "speaker": "张三", "text": "在吗", "fromMe": false }
            ]
        });
        let msg = snapshot_to_user_message(&snap, 6);
        assert!(msg.contains("数据来源：本地会话记录"));
        assert!(msg.contains("会话：测试群"));
        assert!(msg.contains("我：早"));
        assert!(msg.contains("触发消息（张三）：在吗"));
        assert!(msg.contains("严格按字段约定输出 JSON"));
        // 空文本行被过滤
        let snap2 = json!({ "contact": "", "speaker": "", "message": "hi", "context": [{ "speaker": "x", "text": "  ", "fromMe": false }] });
        let msg2 = snapshot_to_user_message(&snap2, 6);
        assert!(!msg2.contains("最近对话"));
    }

    #[test]
    fn should_try_data_direct_modes() {
        assert!(!should_try_data_direct(Some("vlm")));
        assert!(!should_try_data_direct(None));
        assert!(should_try_data_direct(Some("data-first")));
        assert!(should_try_data_direct(Some("data-only")));
    }
}
