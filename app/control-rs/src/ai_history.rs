//! AI 自动回复审计历史（对齐 Node ai/autoReply.ts 历史域 + ai/reply/dedupe.ts 准入策略）。
//! 存储文件：data_dir/auto-reply-history.json（对齐 Node HISTORY_FILE = dirname(PANEL_DATA)/auto-reply-history.json）。
//! 加载时一次性清洗：字段归一化 + 旧版越界行剔除（v0.7.12 scope guard）。
use crate::store::DocStore;
use crate::chat_names::{chat_names_match, is_same_chat_target, normalize_name};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const HISTORY_LIMIT: usize = 200;

/// 每条记录允许的聊天类型（P6b-3c 引擎回写时用，先有单测锚定）。
#[allow(dead_code)]
pub fn resolve_chat_type(contact: &str, speaker: &str) -> &'static str {
    let c = normalize_name(contact);
    let s = normalize_name(speaker);
    if !s.is_empty() && !c.is_empty() && s != c {
        return "group";
    }
    if !c.is_empty() {
        return "direct";
    }
    "unknown"
}

/// 历史准入策略（dedupe.ts HistoryPolicy，nameHit 由本模块匹配器注入）。
#[derive(Clone, Debug, Default)]
pub struct HistoryPolicy {
    pub allow_group: bool,
    pub allow_direct: bool,
    pub ignore_official: bool,
    pub whitelist: Vec<String>,
}

/// 策略解析器：app_id + 该条目的 chatType → 策略（由 AppState 注入，读 autoReply 配置）。
pub type PolicyFn = Arc<dyn Fn(&str, &str) -> HistoryPolicy + Send + Sync>;

/// dedupe.ts shouldRecordHistory：拦截回合（切会话/预核对失败/白名单拒绝）不入库。
pub fn should_record_history(status: &str, reason: &str) -> bool {
    if status != "skipped" && status != "error" {
        return true;
    }
    // 可解释性改版：所有"评估过但未发送"的路径（含护栏拦截、目标漂移、白名单外）
    // 都进回复记录（status=未回复+原因），洪泛由 auto_reply 侧 5 分钟去重门控制。
    let _ = reason;
    true
}

/// dedupe.ts isHistoryRecordAllowed：reason 关 + 范围关（关掉的类型/公众号/白名单外不落库）。
pub fn is_history_record_allowed(
    status: &str,
    reason: &str,
    chat_type: &str,
    contact: &str,
    policy: Option<&HistoryPolicy>,
) -> bool {
    if !should_record_history(status, reason) {
        return false;
    }
    let Some(p) = policy else { return true };
    if chat_type == "official" && p.ignore_official {
        return false;
    }
    if chat_type == "group" && !p.allow_group {
        return false;
    }
    if chat_type == "direct" && !p.allow_direct {
        return false;
    }
    if !p.whitelist.is_empty() {
        let contact = contact.trim();
        if contact.is_empty() {
            return false;
        }
        if !p
            .whitelist
            .iter()
            .any(|name| is_same_chat_target(contact, name) || chat_names_match(contact, name))
        {
            return false;
        }
    }
    true
}

/// 归一化一条历史记录（对齐 Node load 时的 map）。raw 必须含数字 at。
fn normalize_item(x: &Value) -> Option<Value> {
    let obj = x.as_object()?;
    let at = obj.get("at")?.as_f64()?;
    let mut o = Map::new();
    let id = obj.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    o.insert("id".into(), json!(id));
    o.insert("at".into(), json!(at as i64));
    let contact = obj.get("contact").and_then(|v| v.as_str()).unwrap_or("").to_string();
    o.insert("contact".into(), json!(contact));
    let ct_raw = obj.get("chatType").and_then(|v| v.as_str()).unwrap_or("unknown");
    let chat_type = if matches!(ct_raw, "group" | "direct" | "official" | "unknown") { ct_raw } else { "unknown" };
    o.insert("chatType".into(), json!(chat_type));
    o.insert("speaker".into(), json!(obj.get("speaker").and_then(|v| v.as_str()).unwrap_or("")));
    o.insert("message".into(), json!(obj.get("message").and_then(|v| v.as_str()).unwrap_or("")));
    let context: Vec<Value> = obj
        .get("context")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().take(16).cloned().collect())
        .unwrap_or_default();
    o.insert("context".into(), json!(context));
    o.insert("reply".into(), json!(obj.get("reply").and_then(|v| v.as_str()).unwrap_or("")));
    o.insert("reason".into(), json!(obj.get("reason").and_then(|v| v.as_str()).unwrap_or("")));
    let status_raw = obj.get("status").and_then(|v| v.as_str()).unwrap_or("sent");
    let status = if matches!(status_raw, "sent" | "skipped" | "error" | "draft") { status_raw } else { "sent" };
    o.insert("status".into(), json!(status));
    o.insert("tagged".into(), json!(obj.get("tagged").and_then(|v| v.as_bool()).unwrap_or(false)));
    o.insert("tagText".into(), json!(obj.get("tagText").and_then(|v| v.as_str()).unwrap_or("")));
    let source = if obj.get("source").and_then(|v| v.as_str()) == Some("manual") { "manual" } else { "auto" };
    o.insert("source".into(), json!(source));
    o.insert("model".into(), json!(obj.get("model").and_then(|v| v.as_str()).unwrap_or("")));
    o.insert("elapsedMs".into(), json!(obj.get("elapsedMs").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64));
    let tok = obj.get("tokens").cloned().unwrap_or_else(|| json!({}));
    let num = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0) as i64;
    o.insert("tokens".into(), json!({ "prompt": num(&tok, "prompt"), "completion": num(&tok, "completion"), "total": num(&tok, "total") }));
    Some(Value::Object(o))
}

pub struct AiHistory {
    file: PathBuf,
    store: OnceLock<Mutex<HashMap<String, Vec<Value>>>>,
    policy: PolicyFn,
    /// 审计模式（连环冻结教训的统一收口）：状态锁内只 clone，落盘在 IO 锁段，
    /// generation 门防止乱序旧快照覆盖新快照——磁盘卡死时永远不会把状态锁钉住饿死读者。
    io: Mutex<()>,
    gen: AtomicU64,
    applied: AtomicU64,
}

impl AiHistory {
    pub fn new(file: PathBuf, policy: PolicyFn) -> Self {
        Self { file, store: OnceLock::new(), policy, io: Mutex::new(()), gen: AtomicU64::new(0), applied: AtomicU64::new(0) }
    }

    /// 冻结诊断：历史存储锁是否被持有（watchdog 线程调用）。
    pub fn probe_held(&self) -> bool { self.store.get().map(|m| m.try_lock().is_err()).unwrap_or(false) }

    fn mutex(&self) -> &Mutex<HashMap<String, Vec<Value>>> {
        self.store.get_or_init(|| Mutex::new(self.load_from_disk()))
    }

    /// 读盘 + 一次性清洗（字段归一化 + 越界行剔除，对齐 Node load）。
    /// sqlite 主存模式优先读库（序列化回字符串复用同一套清洗逻辑），无则回退文件。
    fn load_from_disk(&self) -> HashMap<String, Vec<Value>> {
        let raw = match crate::store::global_sqlite() {
            Some(st) => match st.load_doc(crate::store::DOC_HISTORY) {
                Ok(Some(v)) => serde_json::to_string(&v).unwrap_or_default(),
                _ => std::fs::read_to_string(&self.file).unwrap_or_default(),
            },
            None => std::fs::read_to_string(&self.file).unwrap_or_default(),
        };
        let parsed: Value = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => return HashMap::new(),
        };
        let Some(map) = parsed.as_object() else { return HashMap::new() };
        let mut out: HashMap<String, Vec<Value>> = HashMap::new();
        let mut changed = false;
        for (k, v) in map {
            let Some(arr) = v.as_array() else { continue };
            let mut list: Vec<Value> = Vec::new();
            for x in arr.iter().rev().take(HISTORY_LIMIT).rev() {
                let Some(item) = normalize_item(x) else { continue };
                let ct = item.get("chatType").and_then(|s| s.as_str()).unwrap_or("unknown");
                let policy = (self.policy)(k, ct);
                let status = item.get("status").and_then(|s| s.as_str()).unwrap_or("");
                let reason = item.get("reason").and_then(|s| s.as_str()).unwrap_or("");
                let contact = item.get("contact").and_then(|s| s.as_str()).unwrap_or("");
                if !is_history_record_allowed(status, reason, ct, contact, Some(&policy)) {
                    continue;
                }
                list.push(item);
            }
            if list.len() != arr.len() {
                changed = true;
            }
            out.insert(k.clone(), list);
        }
        if changed {
            persist(&self.file, &out);
        }
        out
    }

    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, Vec<Value>>) -> R) -> R {
        let mut guard = self.mutex().lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    fn persist(&self, store: &HashMap<String, Vec<Value>>) {
        persist(&self.file, store);
    }

    /// 引擎回写一条（P6b-3c 用）；超限截断到 HISTORY_LIMIT。
    pub fn push_history(&self, id: &str, item: Value) {
        self.with(|store| {
            let list = store.entry(id.to_string()).or_default();
            list.push(item);
            if list.len() > HISTORY_LIMIT {
                list.drain(0..list.len() - HISTORY_LIMIT);
            }
        });
        self.persist_store();
    }

    fn persist_store(&self) {
        let (gen, snap) = {
            let g = self.mutex().lock().unwrap_or_else(|e| e.into_inner());
            let gen = self.gen.fetch_add(1, Ordering::Relaxed) + 1;
            (gen, g.clone())
        };
        let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
        if gen <= self.applied.load(Ordering::Relaxed) {
            return; // 已有更新快照排队或已落盘，旧快照跳过
        }
        self.persist(&snap);
        self.applied.store(gen, Ordering::Relaxed);
    }

    pub fn get_history(&self, id: &str, limit: usize) -> Vec<Value> {
        let n = limit.clamp(1, HISTORY_LIMIT);
        self.with(|store| {
            let list = store.get(id).cloned().unwrap_or_default();
            list.iter().rev().take(n).cloned().collect()
        })
    }

    /// GET /auto-reply/history：contact=会话名子串、q=全文、status=精确、limit 条数。
    pub fn query(&self, id: &str, contact: &str, q: &str, status: &str, limit: usize) -> Vec<Value> {
        let n = limit.clamp(1, HISTORY_LIMIT);
        let contact = contact.trim().to_lowercase();
        let q = q.trim().to_lowercase();
        let status = status.trim();
        self.with(|store| {
            let list: Vec<Value> = store.get(id).cloned().unwrap_or_default();
            let mut list: Vec<Value> = list.into_iter().rev().collect(); // 最新在前
            if !contact.is_empty() {
                list.retain(|x| x.get("contact").and_then(|v| v.as_str()).unwrap_or("").to_lowercase().contains(&contact));
            }
            if !status.is_empty() {
                list.retain(|x| x.get("status").and_then(|v| v.as_str()) == Some(status));
            }
            if !q.is_empty() {
                list.retain(|x| {
                    let mut fields: Vec<String> = vec![];
                    for k in ["contact", "speaker", "message", "reply", "reason"] {
                        fields.push(x.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string());
                    }
                    if let Some(ctx) = x.get("context").and_then(|v| v.as_array()) {
                        for c in ctx {
                            fields.push(c.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string());
                        }
                    }
                    fields.iter().any(|f| f.to_lowercase().contains(&q))
                });
            }
            list.into_iter().take(n).collect()
        })
    }

    /// 按会话汇总：total/sent/skipped/error + 最新消息与时间。
    pub fn summary(&self, id: &str) -> Vec<Value> {
        self.with(|store| {
            let items = store.get(id).cloned().unwrap_or_default();
            let mut order: Vec<String> = Vec::new();
            let mut map: HashMap<String, Value> = HashMap::new();
            for it in &items {
                let contact = it.get("contact").and_then(|v| v.as_str()).unwrap_or("");
                let key = {
                    let n = normalize_name(contact);
                    if n.is_empty() { contact.to_string() } else { n }
                };
                let chat_type = it.get("chatType").and_then(|v| v.as_str()).unwrap_or("unknown");
                let status = it.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let at = it.get("at").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
                let message = it.get("message").and_then(|v| v.as_str()).unwrap_or("");
                let reply = it.get("reply").and_then(|v| v.as_str()).unwrap_or("");
                let e = map.entry(key.clone()).or_insert_with(|| {
                    order.push(key.clone());
                    json!({ "contact": contact, "chatType": chat_type, "total": 0, "sent": 0, "skipped": 0, "error": 0, "lastAt": 0, "lastMessage": "" })
                });
                let obj = e.as_object_mut().unwrap();
                *obj.get_mut("total").unwrap() = json!(obj["total"].as_i64().unwrap_or(0) + 1);
                match status {
                    "sent" => *obj.get_mut("sent").unwrap() = json!(obj["sent"].as_i64().unwrap_or(0) + 1),
                    "skipped" => *obj.get_mut("skipped").unwrap() = json!(obj["skipped"].as_i64().unwrap_or(0) + 1),
                    "error" => *obj.get_mut("error").unwrap() = json!(obj["error"].as_i64().unwrap_or(0) + 1),
                    _ => {}
                }
                if at >= obj["lastAt"].as_i64().unwrap_or(0) {
                    *obj.get_mut("lastAt").unwrap() = json!(at);
                    *obj.get_mut("lastMessage").unwrap() =
                        json!(if message.is_empty() { reply } else { message });
                }
                if chat_type != "unknown" {
                    *obj.get_mut("chatType").unwrap() = json!(chat_type);
                }
            }
            let mut rows: Vec<Value> = order.into_iter().filter_map(|k| map.remove(&k)).collect();
            rows.sort_by_key(|r| -r["lastAt"].as_i64().unwrap_or(0));
            rows
        })
    }

    /// Token 用量汇总：按本地时区日聚合，近 30 天。
    pub fn usage(&self, id: &str) -> Value {
        self.with(|store| {
            let items = store.get(id).cloned().unwrap_or_default();
            let mut calls = 0i64;
            let mut prompt_t = 0i64;
            let mut completion_t = 0i64;
            let mut total_t = 0i64;
            let mut by_day: Vec<(String, i64, i64, i64, i64)> = Vec::new(); // day, calls, prompt, completion, total
            for it in &items {
                if it.get("status").and_then(|v| v.as_str()) == Some("draft") {
                    continue;
                }
                let tok = it.get("tokens").cloned().unwrap_or_else(|| json!({}));
                let p = tok.get("prompt").and_then(|v| v.as_i64()).unwrap_or(0);
                let c = tok.get("completion").and_then(|v| v.as_i64()).unwrap_or(0);
                let t = tok.get("total").and_then(|v| v.as_i64()).unwrap_or(p + c);
                calls += 1;
                prompt_t += p;
                completion_t += c;
                total_t += t;
                let at_ms = it.get("at").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
                let day = local_day(at_ms);
                if let Some(row) = by_day.iter_mut().find(|r| r.0 == day) {
                    row.1 += 1;
                    row.2 += p;
                    row.3 += c;
                    row.4 += t;
                } else {
                    by_day.push((day, 1, p, c, t));
                }
            }
            by_day.sort_by(|a, b| b.0.cmp(&a.0));
            let by_day: Vec<Value> = by_day
                .into_iter()
                .take(30)
                .map(|(day, calls, prompt, completion, total)| {
                    json!({ "day": day, "calls": calls, "prompt": prompt, "completion": completion, "total": total })
                })
                .collect();
            json!({ "calls": calls, "prompt": prompt_t, "completion": completion_t, "total": total_t, "byDay": by_day })
        })
    }

    pub fn delete_one(&self, id: &str, rid: &str) -> bool {
        let removed = self.with(|store| {
            let Some(list) = store.get_mut(id) else { return false };
            let before = list.len();
            list.retain(|x| x.get("id").and_then(|v| v.as_str()) != Some(rid));
            list.len() != before
        });
        if removed {
            self.persist_store();
        }
        removed
    }

    pub fn clear(&self, id: &str, contact: &str) -> usize {
        let removed = self.with(|store| {
            let list = store.get(id).cloned().unwrap_or_default();
            let before = list.len();
            let kept: Vec<Value> = if contact.is_empty() {
                Vec::new()
            } else {
                list.iter().filter(|x| x.get("contact").and_then(|v| v.as_str()) != Some(contact)).cloned().collect()
            };
            if kept.is_empty() && contact.is_empty() {
                store.remove(id);
            } else {
                store.insert(id.to_string(), kept.clone());
            }
            before - kept.len()
        });
        self.persist_store();
        removed
    }
}

fn persist(file: &PathBuf, store: &HashMap<String, Vec<Value>>) {
    let value = json!(store);
    // sqlite 主存：写库失败必须可见；JSON 文件同步镜像写（回滚通道）。
    if let Some(st) = crate::store::global_sqlite() {
        if let Err(e) = st.save_doc(crate::store::DOC_HISTORY, value.clone()) {
            tracing::error!("[history] 回复记录写入 SQLite 失败：{e}");
        }
    }
    // 原先是 write→rename 且 is_ok() 后直接丢弃失败（写不进去面板毫不知情）。
    if let Err(e) = crate::fsutil::write_json_atomic(file, &value) {
        tracing::error!("[history] 回复记录落盘失败：{e}");
    }
}

/// 本地时区 YYYY-MM-DD（对齐 Node getFullYear/getMonth/getDate 聚合）。
/// 统一走 zwtime 固定偏移，不依赖容器系统 tz 数据库（alpine 无 tzdata 时 Local 会退化为 UTC）。
fn local_day(at_ms: i64) -> String {
    local_day_in(at_ms, crate::zwtime::tz())
}

fn local_day_in(at_ms: i64, offset: chrono::FixedOffset) -> String {
    use chrono::Datelike;
    let d = chrono::DateTime::from_timestamp_millis(at_ms)
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&offset);
    format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_day_uses_configured_offset_not_system_tz() {
        // UTC 2026-12-11T16:30Z = 北京时间 2026-12-12 00:30；按 UTC 聚合会错归到前一天。
        let at_ms = chrono::DateTime::parse_from_rfc3339("2026-12-11T16:30:00Z").unwrap().timestamp_millis();
        let east8 = crate::zwtime::parse_offset("+08:00").unwrap();
        let utc = crate::zwtime::parse_offset("UTC").unwrap();
        assert_eq!(local_day_in(at_ms, east8), "2026-12-12");
        assert_eq!(local_day_in(at_ms, utc), "2026-12-11");
    }

    fn no_policy() -> PolicyFn {
        Arc::new(|_id: &str, _ct: &str| HistoryPolicy::default())
    }

    fn strict_policy() -> PolicyFn {
        Arc::new(|_id: &str, ct: &str| HistoryPolicy {
            allow_group: ct == "group",
            allow_direct: ct == "direct",
            ignore_official: true,
            whitelist: vec!["测试群".into()],
        })
    }

    fn item(id: &str, contact: &str, chat_type: &str, status: &str, reason: &str, msg: &str) -> Value {
        json!({
            "id": id, "at": 1_700_000_000_000i64, "contact": contact, "chatType": chat_type,
            "speaker": "张三", "message": msg, "context": [], "reply": "好的收到",
            "reason": reason, "status": status, "tagged": false, "tagText": "",
            "source": "auto", "model": "gpt-test", "elapsedMs": 800,
            "tokens": { "prompt": 100, "completion": 20, "total": 120 }
        })
    }

    #[test]
    fn resolve_chat_type_rules() {
        assert_eq!(resolve_chat_type("测试群", "张三"), "group");
        assert_eq!(resolve_chat_type("张三", "张三"), "direct");
        assert_eq!(resolve_chat_type("张三", ""), "direct");
        assert_eq!(resolve_chat_type("", ""), "unknown");
    }

    #[test]
    fn should_record_filters_interceptions() {
        assert!(should_record_history("sent", ""));
        assert!(should_record_history("skipped", "命中停止词，转人工"));
        // 口径：护栏/漂移/白名单外也留痕（未回复可解释），洪泛由 push 侧去重门控制
        assert!(should_record_history("skipped", "期间切换了会话"));
        assert!(should_record_history("error", "联系人/群不在白名单（会话=x）"));
        assert!(should_record_history("skipped", "目标核对失败"));
    }

    #[test]
    fn scope_guard_blocks_disabled_types_and_official() {
        let p = HistoryPolicy { allow_group: false, allow_direct: true, ignore_official: true, whitelist: vec![] };
        assert!(!is_history_record_allowed("sent", "", "group", "任意群", Some(&p)));
        assert!(is_history_record_allowed("sent", "", "direct", "某人", Some(&p)));
        assert!(!is_history_record_allowed("sent", "", "official", "某公众号", Some(&p)));
        // unknown 类型不被开关拦截
        assert!(is_history_record_allowed("sent", "", "unknown", "", Some(&p)));
    }

    #[test]
    fn whitelist_gate_uses_tolerant_matching() {
        let p = HistoryPolicy { allow_group: true, allow_direct: true, ignore_official: true, whitelist: vec!["泛东亚地区无敌群".into()] };
        assert!(is_history_record_allowed("sent", "", "group", "泛东亚地区无敌群", Some(&p)));
        // 白名单拒绝形态
        assert!(!is_history_record_allowed("sent", "", "group", "别的群", Some(&p)));
        assert!(!is_history_record_allowed("sent", "", "group", "", Some(&p)));
    }

    #[test]
    fn normalize_item_defaults() {
        let raw = json!({ "at": 123, "chatType": "bogus", "status": "weird" });
        let n = normalize_item(&raw).unwrap();
        assert_eq!(n["chatType"], "unknown");
        assert_eq!(n["status"], "sent");
        assert!(n["id"].as_str().unwrap().len() >= 8);
        // 缺 at → 丢弃
        assert!(normalize_item(&json!({ "id": "x" })).is_none());
    }

    #[test]
    fn query_filter_and_usage() {
        let dir = std::env::temp_dir().join(format!("zw-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("auto-reply-history.json");
        let h = AiHistory::new(file.clone(), no_policy());
        h.push_history("a1", item("r1", "测试群", "group", "sent", "", "你好"));
        h.push_history("a1", item("r2", "测试群", "group", "skipped", "命中停止词，转人工", "广告"));
        h.push_history("a1", item("r3", "李四", "direct", "error", "模型超时", "在吗"));
        assert_eq!(h.query("a1", "", "", "", 200).len(), 3);
        assert_eq!(h.query("a1", "测试", "", "", 200).len(), 2);
        assert_eq!(h.query("a1", "", "李四", "", 200).len(), 1);
        assert_eq!(h.query("a1", "", "", "sent", 200).len(), 1);
        // 汇总
        let sum = h.summary("a1");
        assert_eq!(sum.len(), 2);
        assert_eq!(sum[0]["contact"], "测试群"); // lastAt 相同取后插入顺序稳定
        // 用量：draft 排除
        let u = h.usage("a1");
        assert_eq!(u["calls"], 3);
        assert_eq!(u["total"], 360);
        // 单删
        assert!(h.delete_one("a1", "r2"));
        assert!(!h.delete_one("a1", "r2"));
        assert_eq!(h.query("a1", "", "", "", 200).len(), 2);
        // 按会话清空
        assert_eq!(h.clear("a1", "测试群"), 1);
        assert_eq!(h.query("a1", "", "", "", 200).len(), 1);
        assert_eq!(h.clear("a1", ""), 1);
        assert!(h.query("a1", "", "", "", 200).is_empty());
        // 越界行在加载时被剔除（严格策略 + 白名单外）
        let raw = json!({ "a2": [ item("r1", "测试群", "group", "sent", "", "你好"), item("r2", "野群", "group", "sent", "", "广告") ] });
        std::fs::write(&file, raw.to_string()).unwrap();
        let h2 = AiHistory::new(file, strict_policy());
        assert_eq!(h2.query("a2", "", "", "", 200).len(), 1);
        assert_eq!(h2.query("a2", "", "", "", 200)[0]["contact"], "测试群");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
