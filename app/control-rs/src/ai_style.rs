//! 「学习我的说话风格」（对齐 Node ai/autoReply.ts 风格域，【1.8.1】）。
//! 语料：自动回复轮次中识别出的「我」侧气泡（fromMe）+ 历史回填。微信聊天库 SQLCipher
//! 加密，面板不解密不直读，只留本人发出的文本，绝不存对方消息。
//! 存储文件：data_dir/style-samples.json（对齐 Node STYLE_FILE）。
use crate::store::DocStore;
use crate::ai_history::AiHistory;
use crate::llm::{answer_text, compat_fetch, resolve_model_conn};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const STYLE_SAMPLE_LIMIT: usize = 600;
const STYLE_PROFILE_LIMIT: usize = 20;
const MAX_TEXT_BYTES: usize = 200; // Node slice(0, 200) 按字符；此处按字符截断

#[derive(Clone)]
struct StyleBucket {
    samples: Vec<Value>,   // { text, contact, at }
    profiles: Vec<Value>,  // { id, at, scope, contact, samples, style }
}

pub struct AiStyle {
    file: PathBuf,
    store: OnceLock<Mutex<HashMap<String, StyleBucket>>>,
    /// 审计模式（同 ai_history）：状态锁内只 clone，落盘在 IO 锁段 + generation 门。
    io: Mutex<()>,
    gen: AtomicU64,
    applied: AtomicU64,
}

impl AiStyle {
    pub fn new(file: PathBuf) -> Self {
        Self { file, store: OnceLock::new(), io: Mutex::new(()), gen: AtomicU64::new(0), applied: AtomicU64::new(0) }
    }

    fn mutex(&self) -> &Mutex<HashMap<String, StyleBucket>> {
        self.store.get_or_init(|| Mutex::new(self.load_from_disk()))
    }

    fn load_from_disk(&self) -> HashMap<String, StyleBucket> {
        let mut out: HashMap<String, StyleBucket> = HashMap::new();
        // sqlite 主存模式优先读库（序列化回字符串复用同一套解析），无则回退文件。
        let raw = match crate::store::global_sqlite() {
            Some(st) => match st.load_doc(crate::store::DOC_STYLE) {
                Ok(Some(v)) => serde_json::to_string(&v).unwrap_or_default(),
                _ => std::fs::read_to_string(&self.file).unwrap_or_default(),
            },
            None => std::fs::read_to_string(&self.file).unwrap_or_default(),
        };
        if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
            for (k, v) in map {
                    let Some(obj) = v.as_object() else { continue };
                    let mut samples = Vec::new();
                    if let Some(arr) = obj.get("samples").and_then(|v| v.as_array()) {
                        for s in arr {
                            if s.get("text").and_then(|t| t.as_str()).is_some() {
                                samples.push(json!({
                                    "text": clamp_chars(s["text"].as_str().unwrap_or(""), 200),
                                    "contact": s.get("contact").and_then(|t| t.as_str()).unwrap_or(""),
                                    "at": s.get("at").and_then(|t| t.as_f64()).unwrap_or(0.0) as i64,
                                }));
                            }
                        }
                    }
                    if samples.len() > STYLE_SAMPLE_LIMIT {
                        samples.drain(0..samples.len() - STYLE_SAMPLE_LIMIT);
                    }
                    let mut profiles = Vec::new();
                    if let Some(arr) = obj.get("profiles").and_then(|v| v.as_array()) {
                        for p in arr {
                            if p.get("style").and_then(|t| t.as_str()).is_some() {
                                profiles.push(json!({
                                    "id": p.get("id").and_then(|t| t.as_str()).unwrap_or(&uuid::Uuid::new_v4().to_string()),
                                    "at": p.get("at").and_then(|t| t.as_f64()).unwrap_or(0.0) as i64,
                                    "scope": p.get("scope").and_then(|t| t.as_str()).unwrap_or("all"),
                                    "contact": p.get("contact").and_then(|t| t.as_str()).unwrap_or(""),
                                    "samples": p.get("samples").and_then(|t| t.as_f64()).unwrap_or(0.0) as i64,
                                    "style": clamp_chars(p["style"].as_str().unwrap_or(""), 1200),
                                }));
                            }
                        }
                    }
                    if profiles.len() > STYLE_PROFILE_LIMIT {
                        profiles.drain(0..profiles.len() - STYLE_PROFILE_LIMIT);
                    }
                    out.insert(k, StyleBucket { samples, profiles });
                }
        }
        out
    }

    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, StyleBucket>) -> R) -> R {
        let mut guard = self.mutex().lock().unwrap_or_else(|e| e.into_inner());
        f(&mut guard)
    }

    fn persist(&self, store: &HashMap<String, StyleBucket>) {
        if let Some(parent) = self.file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut out = Map::new();
        for (k, b) in store {
            out.insert(k.clone(), json!({ "samples": b.samples, "profiles": b.profiles }));
        }
        if let Err(e) = crate::fsutil::write_json_atomic(&self.file, &Value::Object(out)) {
            tracing::error!("[style] 风格样本落盘失败：{e}");
        }
    }
}

fn clamp_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// 可用样本判定（usableSample）：太短/太长、纯表情标点、系统提示语一律不要。
pub fn usable_sample(text: &str) -> bool {
    let s = text.trim();
    let n = s.chars().count();
    if n < 2 || n > 200 {
        return false;
    }
    // 纯非中文/字母/数字（表情、标点）不要
    if !s.chars().any(|c| ('\u{4e00}'..='\u{9fa5}').contains(&c) || c.is_ascii_alphanumeric()) {
        return false;
    }
    // 系统占位语不要
    for p in ["图片", "语音", "文件", "视频", "表情", "系统消息", "撤回", "该消息已撤回"] {
        if s.starts_with(p) {
            return false;
        }
    }
    true
}

fn bucket_samples<'a>(store: &'a mut HashMap<String, StyleBucket>, id: &str) -> &'a mut StyleBucket {
    store.entry(id.to_string()).or_insert_with(|| StyleBucket { samples: Vec::new(), profiles: Vec::new() })
}

impl AiStyle {
/// 自动回复轮次回填「我」侧样本（P6b-3c 引擎用）。contact 为当轮识别出的会话名。
pub fn collect_style_samples(&self, id: &str, turns: &[Value], contact: &str) {
    let added = self.with(|store| {
        let mine: Vec<(&Value, &str)> = turns
            .iter()
            .filter(|t| t.get("fromMe").and_then(|v| v.as_bool()).unwrap_or(false))
            .filter_map(|t| {
                let text = t.get("text").and_then(|v| v.as_str()).unwrap_or("");
                usable_sample(text).then_some((t, text))
            })
            .collect();
        if mine.is_empty() {
            return 0;
        }
        let b = bucket_samples(store, id);
        let mut seen: HashSet<String> = b.samples.iter().map(|s| sample_key(s)).collect();
        let mut added = 0;
        for (_, text) in mine {
            let key = format!("{contact}|{text}");
            if seen.contains(&key) {
                continue;
            }
            seen.insert(key);
            b.samples.push(json!({ "text": text, "contact": contact, "at": now_ms() }));
            added += 1;
        }
        if added > 0 && b.samples.len() > STYLE_SAMPLE_LIMIT {
            b.samples.drain(0..b.samples.len() - STYLE_SAMPLE_LIMIT);
        }
        added
    });
    if added > 0 {
        self.persist_snapshot();
    }
}

/// 旧版本无样本文件时：从既有回复历史一次性回填，升级不从零开始。
fn backfill_from_history(&self, id: &str, history: &AiHistory) {
    let added = self.with(|store| {
        let b = bucket_samples(store, id);
        let mut seen: HashSet<String> = b.samples.iter().map(|s| sample_key(s)).collect();
        let mut added = 0;
        for h in history.get_history(id, 200) {
            let contact = h.get("contact").and_then(|v| v.as_str()).unwrap_or("");
            let at = h.get("at").and_then(|v| v.as_f64()).unwrap_or(now_ms() as f64) as i64;
            let Some(ctx) = h.get("context").and_then(|v| v.as_array()) else { continue };
            for t in ctx {
                if !t.get("fromMe").and_then(|v| v.as_bool()).unwrap_or(false) {
                    continue;
                }
                let text = t.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if !usable_sample(text) {
                    continue;
                }
                let key = format!("{contact}|{text}");
                if seen.contains(&key) {
                    continue;
                }
                seen.insert(key);
                b.samples.push(json!({ "text": text, "contact": contact, "at": at }));
                added += 1;
            }
        }
        if added > 0 {
            b.samples.sort_by_key(|s| s["at"].as_i64().unwrap_or(0));
            if b.samples.len() > STYLE_SAMPLE_LIMIT {
                b.samples.drain(0..b.samples.len() - STYLE_SAMPLE_LIMIT);
            }
        }
        added
    });
    if added > 0 {
        self.persist_snapshot();
    }
}

/// GET /style-samples：总览 + 按会话排行 Top20 + 最近 12 条 + 档案列表。
pub fn get_style_sample_info(&self, id: &str, history: &AiHistory) -> Value {
    self.backfill_from_history(id, history);
    self.with(|store| {
        let b = store.get(id);
        let samples = b.map(|b| b.samples.clone()).unwrap_or_default();
        let profiles = b.map(|b| b.profiles.clone()).unwrap_or_default();
        let mut map: HashMap<String, i64> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for s in &samples {
            let k = {
                let c = s.get("contact").and_then(|v| v.as_str()).unwrap_or("");
                if c.is_empty() { "未命名会话".to_string() } else { c.to_string() }
            };
            if !map.contains_key(&k) {
                order.push(k.clone());
            }
            *map.entry(k).or_insert(0) += 1;
        }
        let mut by_contact: Vec<(String, i64)> = map.into_iter().collect();
        by_contact.sort_by(|a, b| b.1.cmp(&a.1));
        let by_contact: Vec<Value> = by_contact
            .into_iter()
            .take(20)
            .map(|(contact, count)| json!({ "contact": contact, "count": count }))
            .collect();
        let recent: Vec<Value> = samples.iter().rev().take(12).cloned().collect();
        let profiles: Vec<Value> = profiles.into_iter().rev().collect();
        json!({ "count": samples.len(), "byContact": by_contact, "recent": recent, "profiles": profiles })
    })
}

/// 手工补充：聊天库加密，用户把聊天记录里自己的话批量粘进来。
pub fn add_style_samples(&self, id: &str, texts: &[String], contact: &str) -> usize {
    let added = self.with(|store| {
        let b = bucket_samples(store, id);
        let mut seen: HashSet<String> = b.samples.iter().map(|s| sample_key(s)).collect();
        let mut added = 0;
        for raw in texts {
            let line = raw.trim();
            if !usable_sample(line) {
                continue;
            }
            let line = clamp_chars(line, MAX_TEXT_BYTES);
            let key = format!("{contact}|{line}");
            if seen.contains(&key) {
                continue;
            }
            seen.insert(key);
            b.samples.push(json!({ "text": line, "contact": contact, "at": now_ms() }));
            added += 1;
        }
        if added > 0 && b.samples.len() > STYLE_SAMPLE_LIMIT {
            b.samples.drain(0..b.samples.len() - STYLE_SAMPLE_LIMIT);
        }
        added
    });
    if added > 0 {
        self.persist_snapshot();
    }
    added
}

pub fn clear_style_samples(&self, id: &str) {
    self.with(|store| {
        if let Some(b) = store.get_mut(id) {
            b.samples.clear();
        }
    });
    self.persist_snapshot();
}

/// POST /learn-style：按会话均匀抽样（单会话 ≤20、总量 ≤120、最新优先）→ LLM 总结。
pub async fn learn_reply_style(
    &self,
    id: &str,
    contact: &str,
    history: &AiHistory,
    settings: &crate::ai_settings::AiSettings,
    ai_app: &crate::ai_app_config::AppAiConfig,
) -> Result<Value, String> {
    self.backfill_from_history(id, history);
    let picked: Vec<Value> = self.with(|store| {
        let Some(b) = store.get(id) else { return Vec::new() };
        let mut samples: Vec<Value> = b.samples.clone();
        let contact = contact.trim();
        if !contact.is_empty() {
            samples.retain(|s| {
                let c = s.get("contact").and_then(|v| v.as_str()).unwrap_or("");
                c.contains(contact) || contact.contains(c)
            });
        }
        // 每会话均匀抽样，防止话痨群刷屏；最新优先，至多 120 条。
        let mut per: HashMap<String, usize> = HashMap::new();
        let mut picked = Vec::new();
        for s in samples.iter().rev() {
            let k = s.get("contact").and_then(|v| v.as_str()).unwrap_or("未命名").to_string();
            if per.get(&k).copied().unwrap_or(0) >= 20 {
                continue;
            }
            *per.entry(k).or_insert(0) += 1;
            picked.push(s.clone());
            if picked.len() >= 120 {
                break;
            }
        }
        picked
    });
    if picked.len() < 3 {
        return Err(format!(
            "可用于学习的「我」发言只有 {} 条，至少需要 3 条。先使用几次生成草稿/自动回复积累样本，再重新学习。",
            picked.len()
        ));
    }
    let Some(conn) = resolve_model_conn(settings, ai_app, id, "text") else {
        return Err("尚未配置模型".into());
    };
    let sys = [
        "你是中文聊天风格分析师。用户给你他本人在微信里发出的消息样本，请总结他的说话方式。",
        "只输出一段 120-260 字的中文指令，供另一个 AI 模仿他的语气回复。不要 JSON、不要 Markdown、不要解释、不要复述样本原文。",
        "必须覆盖：语气亲疏与强弱、句子长短、是否先结论后解释、是否爱反问或反驳、称呼习惯、口头禅与语气词、标点和表情符号习惯。",
        "只描述稳定可复用的风格，不要写入样本中的具体人名、公司名、事件细节。",
    ]
    .join("");
    // Node：编号从最旧到最新（i 从 picked.length-1 降到 0，n 递增），即最早样本编号 1。
    let mut numbered = Vec::new();
    for (n, s) in picked.iter().rev().enumerate() {
        numbered.push(format!("{}. {}", n + 1, s.get("text").and_then(|v| v.as_str()).unwrap_or("")));
    }
    let lines = numbered.join("\n");
    let body = json!({
        "model": conn.model,
        "messages": [
            { "role": "system", "content": sys },
            { "role": "user", "content": format!("以下是我本人的 {} 条微信发言，请总结我的回复风格：\n{}", picked.len(), lines) }
        ],
        "temperature": 0.4,
        "max_tokens": 800,
    });
    let resp = compat_fetch(&conn, "chat/completions", Some(body), 60).await?;
    let style = strip_style_wrapper(&answer_text(&resp));
    if style.is_empty() {
        return Err("模型没有返回可用的风格总结，请重试或更换模型".into());
    }
    let at = now_ms();
    let profile = json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "at": at,
        "scope": if contact.trim().is_empty() { "all" } else { "contact" },
        "contact": contact,
        "samples": picked.len(),
        "style": style,
    });
    self.with(|store| {
        let b = bucket_samples(store, id);
        b.profiles.push(profile.clone());
        if b.profiles.len() > STYLE_PROFILE_LIMIT {
            b.profiles.drain(0..b.profiles.len() - STYLE_PROFILE_LIMIT);
        }
    });
    self.persist_snapshot();
    // byContact：按会话抽样计数，倒序（Node rankCounts(per, 0) 不截断）
    let by_contact = self.with(|store| {
        let mut per: HashMap<String, usize> = HashMap::new();
        if let Some(b) = store.get(id) {
            for s in b.samples.iter().rev().take(120) {
                let k = s.get("contact").and_then(|v| v.as_str()).unwrap_or("未命名").to_string();
                *per.entry(k).or_insert(0) += 1;
            }
        }
        let mut rows: Vec<(String, usize)> = per.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1));
        rows.into_iter().map(|(c, n)| json!({ "contact": c, "count": n })).collect::<Vec<Value>>()
    });
    Ok(json!({ "style": style, "samples": picked.len(), "at": at, "byContact": by_contact }))
}

// 内部：persist 收口。状态锁内只 clone 快照；落盘在 IO 锁段，generation 防旧快照覆盖新快照。
fn persist_snapshot(&self) {
    let (gen, snap) = {
        let g = self.mutex().lock().unwrap_or_else(|e| e.into_inner());
        let gen = self.gen.fetch_add(1, Ordering::Relaxed) + 1;
        (gen, g.clone())
    };
    let _io = self.io.lock().unwrap_or_else(|e| e.into_inner());
    if gen <= self.applied.load(Ordering::Relaxed) {
        return;
    }
    self.persist(&snap);
    self.applied.store(gen, Ordering::Relaxed);
}
}

fn sample_key(s: &Value) -> String {
    format!(
        "{}|{}",
        s.get("contact").and_then(|v| v.as_str()).unwrap_or(""),
        s.get("text").and_then(|v| v.as_str()).unwrap_or("")
    )
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 剥学习结果外包装：``` 块、「好的/以下是/总结如下」前缀。
fn strip_style_wrapper(s: &str) -> String {
    let mut t = s.trim().to_string();
    if let Some(rest) = t.strip_prefix("```markdown").or_else(|| t.strip_prefix("```text")).or_else(|| t.strip_prefix("```")) {
        t = rest.to_string();
    }
    if let Some(rest) = t.strip_suffix("```") {
        t = rest.to_string();
    }
    for p in ["好的", "以下是", "总结如下"] {
        if let Some(rest) = t.strip_prefix(p) {
            let rest2 = rest.trim_start_matches(['：', ':']).trim_start().to_string();
            t = rest2;
        }
    }
    t.trim().chars().take(1200).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (AiStyle, PathBuf) {
        let dir = std::env::temp_dir().join(format!("zw-style-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (AiStyle::new(dir.join("style-samples.json")), dir)
    }

    #[test]
    fn usable_sample_rules() {
        assert!(usable_sample("好的，明天再说"));
        assert!(usable_sample("ok fine"));
        assert!(!usable_sample("好")); // 太短
        assert!(!usable_sample(&"长".repeat(201))); // 太长
        assert!(!usable_sample("🎉🎉!!!")); // 纯表情标点
        assert!(usable_sample("[图片]")); // Node：前缀 "[" 不匹配占位正则（原样保留）
        assert!(!usable_sample("图片:张三")); // 系统占位前缀
        assert!(!usable_sample("该消息已撤回"));
    }

    #[test]
    fn add_dedupe_and_limit() {
        let (style, dir) = setup();
        let added = style.add_style_samples("a1", &["今天天气不错".into(), "今天天气不错".into(), "好".into(), "🎉".into()], "张三");
        assert_eq!(added, 1);
        let info = style_with_empty_history(&style, "a1");
        assert_eq!(info["count"], 1);
        assert_eq!(info["byContact"][0]["contact"], "张三");
        // 清空
        style.clear_style_samples("a1");
        assert_eq!(style_with_empty_history(&style, "a1")["count"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn style_with_empty_history(style: &AiStyle, id: &str) -> Value {
        let dir = std::env::temp_dir().join(format!("zw-style-h-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let h = AiHistory::new(dir.join("h.json"), std::sync::Arc::new(|_: &str, _: &str| crate::ai_history::HistoryPolicy::default()));
        style.get_style_sample_info(id, &h)
    }

    #[test]
    fn strip_style_wrapper_rules() {
        assert_eq!(strip_style_wrapper("```markdown\n直接说话\n```"), "直接说话");
        assert_eq!(strip_style_wrapper("好的：他说话直接"), "他说话直接");
        assert_eq!(strip_style_wrapper("  干脆利落  "), "干脆利落");
    }
}
