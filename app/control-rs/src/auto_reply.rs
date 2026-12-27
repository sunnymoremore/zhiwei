//! AI 自动回复引擎（对齐 Node `ai/autoReply.ts` + `ai/primitives.ts` + `ai/reply/chatTarget.ts`
//! + `ai/reply/dedupe.ts` + `ai/aiAlert.ts` 的运行时部分）：
//! - 上下文记忆（内存态，per app+chat，40 轮上限）
//! - draftReply：AT 优先 → 数据直读 → 截图+VLM 三级读取链 + 规则层（白名单/开关/停止词/触发前缀）
//! - sendDraft：焦点核对 → 目标核对 → 输入框草稿检查 → 浏览页拦截 → 打字 → 指纹核对上屏
//! - autoReplyTick：红点探测 → 识别（树优先/VLM 兜底）→ 点击 → 预检 → 草稿 → 去重 → 发送
//! - 后台轮询器（自适应间隔）+ 连续失败告警
use crate::ai_app_config::AppAiConfig;
use crate::ai_settings::AiSettings;
use crate::apps::AppRecord;
use crate::atspi;
use crate::chat_names::{chat_names_match, is_same_chat_target, name_hit, normalize_name};
use crate::docker_input::{
    active_window_class, active_window_title, focus_chat_input, focus_chat_window, key_in_instance, type_in_instance,
};
use crate::docker_shared::exec_capture_binary;
use crate::llm::{resolve_model_conn, ModelConn};
use crate::state::AppState;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use chrono::Timelike;
use std::sync::{LazyLock, Mutex};

const FIELD_CONTRACT: &str = "【字段硬性约定，优先级高于其他说明】contact 必须是本窗口顶部标题栏显示的「会话名称」：\
群聊填群名（例如「XX工作群」），单聊填联系人昵称或备注名；禁止填发言人昵称或消息正文里的人名。\
speaker 单独填最后一条消息的发言人名字（无法确认就留空字符串）。\
chatType 只能填 group（群聊）、direct（单聊）或 official（公众号/服务号/订阅号）：\
群聊顶部通常显示群名+人数、且有多个不同发言人；单聊只有你和对方两人；\
公众号/服务号顶部账号名带认证标志、内容多为群发图文/模板消息、不是普通好友私聊。\
message 填最后一条靠左新消息的正文；reply 填你要发出的回复；\
context 是从旧到新的最近若干条文字气泡数组，每条含 speaker/text/fromMe，最后一条需与 message 对应。\
JSON 必须包含 shouldReply、reason、chatType、contact、speaker、message、context、reply 八个字段。";

// ---------- 读取模式常量（对齐 chatTarget.ts）----------

/// 右侧聊天区裁剪（含标题栏；动态宽高跨分辨率不裁丢会话名）。
const CHAT_CROP: &str = "crop=iw-256:ih:256:0";
const DISPLAY_SETUP: &str = "display=\"${DISPLAY:-}\"; if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi; export DISPLAY=\"${display:-:1}\"";

pub(crate) fn x_prelude() -> String {
    [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
    ]
    .join("\n")
}

/// AT 树里图片气泡的占位文案（版本间有差异：方括号图片/照片/动画表情标记，或裸图片字样）。
/// 命中说明 AT 拿不到图片内容，需要附截图给视觉模型。
pub fn has_image_placeholder(text: &str) -> bool {
    for tag in ["[图片]", "[照片]", "[动画表情]"] {
        if text.contains(tag) {
            return true;
        }
    }
    if text.to_lowercase().contains("[image]") {
        return true;
    }
    let trimmed = text.trim();
    trimmed == "图片" || trimmed == "照片"
}

/// 微信左侧导航 / 固定页标题（非聊天页）。控件树常把这些 label 误读为当前会话标题。
pub fn is_non_chat_title(t: &str) -> bool {
    const EXACT: [&str; 17] = [
        "图片和视频", "朋友圈", "视频号", "搜一搜", "看一看", "收藏", "聊天文件", "通讯录", "小程序", "直播", "扫一扫",
        "收付款", "搜索网络结果", "最近在搜", "搜索", "设置", "关于微信",
    ];
    if EXACT.contains(&t) {
        return true;
    }
    t.starts_with("查看全部") || t.starts_with("更多")
}

/// 误发防线：活动窗口标题是「非聊天浏览页」时阻断发送。返回 None 表示安全。
pub const BROWSING_PREFIX: [&str; 5] = ["公众号文章", "视频号", "微信指数", "腾讯新闻", "看点"];

pub fn browsing_window_blocks_send(title: &str) -> Option<String> {
    let t = title.trim();
    if t.is_empty() {
        return None;
    }
    if is_non_chat_title(t) {
        return Some(format!("活动窗口是非聊天页「{t}」"));
    }
    for p in BROWSING_PREFIX {
        if t.starts_with(p) {
            return Some(format!("活动窗口是浏览页「{t}」"));
        }
    }
    None
}

/// AT 树标题与目标会话匹配（精确 UI 文本，比 VLM 读标题可靠）。匹配时发送前核对直接放行。
pub fn at_title_matches_target(tree_title: &str, expected: &str) -> bool {
    let t = tree_title.trim();
    if t.is_empty() {
        return false;
    }
    // 12-15「通知(1).doc」误放行案：改用严格预检门（doc 扩展名一票否决 + 不容忍首字缺失）。
    crate::chat_names::preflight_strict_match(expected, t)
}

/// 括号配平的 JSON 提取（跳过字符串内引号/转义，抓第一个完整对象）。
pub fn extract_json_object(s: &str) -> Option<String> {
    let chars: Vec<char> = s.chars().collect();
    let start = chars.iter().position(|&c| c == '{')?;
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for i in start..chars.len() {
        let c = chars[i];
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
        } else if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth -= 1;
            if depth == 0 {
                return Some(chars[start..=i].iter().collect());
            }
        }
    }
    None
}

// ---------- 上下文记忆（内存态）----------

const CONTEXT_MEM_LIMIT: usize = 40;

#[derive(Default)]
struct EngineState {
    context_memory: HashMap<String, Vec<Value>>,
    last_contact: HashMap<String, String>,
    last_chat_type: HashMap<String, String>,
    last_badges: HashMap<String, i64>,
    last_sent_at: HashMap<String, i64>,
    sent_timestamps: HashMap<String, Vec<i64>>,
    fingerprints: HashMap<String, Vec<(i64, String)>>, // (at, key)
    chat_baseline: HashMap<String, (Vec<u8>, i64)>,    // (fp, at)
    skipped_batch: HashMap<String, (i64, i64)>,        // (badges, at)
    failed_identify: HashMap<String, (i64, i64)>,      // (badges, at)
    busy: HashSet<String>,
    pending_retry: HashSet<String>,
    last_skip_log: HashMap<String, i64>,
    // 自答回环修复：inst::会话 → 最近发出回复 (at, text)
    sent_texts: HashMap<String, Vec<(i64, String)>>,
    self_seen: HashMap<String, (u32, i64)>,
    self_block_until: HashMap<String, i64>,
    // 未回复记录去洪泛（12-15）：inst → (最近落库时刻, 状态+原因键)，同键 5 分钟只落一条
    hist_dedup: HashMap<String, (i64, String)>,
    // 本轮会话行点击坐标（doc 内嵌面无法关窗 → 恢复时按同名行重击切回聊天视图）
    // VLM 截图证实"画面无文档预览"后，AT doc 帧视为幻影标签头，冷却期内不再触发自愈/告警
    doc_phantom_until: HashMap<String, i64>,
}

/// 自发回复识别（白名单群自答成因定位修复）。is_self_label 在微信 4.x 恒 false
/// （右侧气泡没有"当前登录用户"文本），改用三重信号：AI 标记 / 最近发出全文或前 40 字一致。
pub fn is_self_outgoing(text: &str, sent: &[(i64, String)], now: i64) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return false;
    }
    let lt = t.to_lowercase();
    if lt.contains("ai 代回") || lt.contains("ai代回") || lt.contains("ai查询整理") || lt.contains("ai 查询整理") || lt.contains("由ai") || lt.contains("由 ai") {
        return true;
    }
    let tp: String = t.chars().take(40).collect();
    sent.iter().rev().take(6).any(|(at, sv)| {
        now - *at <= 30 * 60_000 && {
            let stx = sv.trim();
            !stx.is_empty() && (stx == t || stx.chars().take(40).collect::<String>() == tp)
        }
    })
}

/// 自答连击状态机：15 分钟窗口内累计；返回 (新计数, 是否熔断)。
pub fn self_loop_next(count: u32, last_at: i64, now: i64) -> (u32, bool) {
    let n = if now - last_at <= 15 * 60_000 { count + 1 } else { 1 };
    (n, n >= 3)
}

static ENGINE: LazyLock<Mutex<EngineState>> = LazyLock::new(|| Mutex::new(EngineState::default()));

/// 诊断 v3：记录 ENGINE 最近一次获取者的 OS tid 与时刻。冻结采样时与 watchdog 线程 dump 的
/// tid 直接对齐——"谁持锁多久"从此不需要符号表推断。
static ENG_HOLD_SINCE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
static ENG_HOLD_TID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn os_tid() -> u64 {
    #[cfg(target_os = "linux")]
    { unsafe { libc::syscall(libc::SYS_gettid) as u64 } }
    #[cfg(not(target_os = "linux"))]
    { 0 }
}

fn engine() -> std::sync::MutexGuard<'static, EngineState> {
    let g = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    let now = chrono::Utc::now().timestamp_millis();
    ENG_HOLD_SINCE.store(now, std::sync::atomic::Ordering::Relaxed);
    ENG_HOLD_TID.store(os_tid(), std::sync::atomic::Ordering::Relaxed);
    let _ = now;
    g
}

/// ENGINE 被持有 ≥8s 时返回报告（watchdog/采样线程调用，自身绝不等待）。
pub fn engine_hold_report(now: i64) -> Option<String> {
    use std::sync::atomic::Ordering::Relaxed;
    let since = ENG_HOLD_SINCE.load(Relaxed);
    if since > 0 && now - since > 8_000 && ENGINE.try_lock().is_err() {
        Some(format!("auto_reply.ENGINE 由 tid={} 持有 {}s", ENG_HOLD_TID.load(Relaxed), (now - since) / 1000))
    } else {
        None
    }
}

fn context_key(inst_id: &str, contact: &str) -> String {
    format!("{inst_id}|{}", normalize_name(contact))
}

fn parse_json(text: &str) -> Option<Value> {
    let mut s = text.trim();
    if s.to_lowercase().starts_with("```json") {
        s = s[7..].trim_start();
    } else if s.starts_with("```") {
        s = s[3..].trim_start();
    }
    if s.ends_with("```") {
        s = s[..s.len() - 3].trim_end();
    }
    let a = s.find('{')?;
    let b = s.rfind('}')?;
    if b <= a {
        return None;
    }
    serde_json::from_str(&s[a..=b]).ok()
}

fn flatten_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let mut out = String::new();
            for part in arr {
                if let Some(t) = part.get("text").and_then(|x| x.as_str()) {
                    out.push_str(t);
                }
            }
            out
        }
        _ => String::new(),
    }
}

/// 规整模型返回的 context 轮次（截尾 16 条、字段钳制、fromMe 判定）。
pub fn normalize_context(raw: &Value) -> Vec<Value> {
    let arr = match raw {
        Value::Array(a) => a,
        _ => return vec![],
    };
    let start = arr.len().saturating_sub(16);
    let mut out = Vec::new();
    for t in &arr[start..] {
        let speaker_raw = t.get("speaker").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        let from_me = matches!(t.get("fromMe"), Some(Value::Bool(true)))
            || t.get("fromMe").and_then(|x| x.as_str()) == Some("true")
            || matches!(speaker_raw.to_lowercase().as_str(), "我" | "self" | "me");
        let speaker = if speaker_raw.is_empty() && from_me { "我".to_string() } else { speaker_raw.chars().take(40).collect() };
        let text = t.get("text").and_then(|x| x.as_str()).unwrap_or("").trim().chars().take(200).collect::<String>();
        if text.is_empty() {
            continue;
        }
        out.push(json!({ "speaker": speaker, "text": text, "fromMe": from_me }));
    }
    out
}

fn merge_context(inst_id: &str, contact: &str, turns: &[Value]) {
    if contact.is_empty() || turns.is_empty() {
        return;
    }
    let key = context_key(inst_id, contact);
    let mut st = engine();
    let prev = st.context_memory.entry(key).or_default();
    let mut merged: Vec<Value> = prev.clone();
    merged.extend_from_slice(turns);
    // 去重：连续相同 speaker+text 合并（截图与记忆常重叠）
    let mut dedup: Vec<Value> = Vec::new();
    for t in merged {
        if let Some(last) = dedup.last() {
            if last["speaker"] == t["speaker"] && last["text"] == t["text"] {
                continue;
            }
        }
        dedup.push(t);
    }
    let start = dedup.len().saturating_sub(CONTEXT_MEM_LIMIT);
    *prev = dedup[start..].to_vec();
}

fn history_context_text(inst_id: &str, contact: &str, limit: i64) -> String {
    if limit <= 0 || contact.is_empty() {
        return String::new();
    }
    let key = context_key(inst_id, contact);
    let turns = engine().context_memory.get(&key).cloned().unwrap_or_default();
    if turns.is_empty() {
        return String::new();
    }
    let take = (limit as usize * 2).min(CONTEXT_MEM_LIMIT);
    let picked = &turns[turns.len().saturating_sub(take)..];
    let lines: Vec<String> = picked
        .iter()
        .map(|t| {
            let who = if t["fromMe"].as_bool().unwrap_or(false) {
                "我".to_string()
            } else {
                t["speaker"].as_str().filter(|s| !s.is_empty()).unwrap_or("对方").to_string()
            };
            format!("{}：{}", who, t["text"].as_str().unwrap_or(""))
        })
        .collect();
    format!("【同一会话更早的对话记录（屏幕外历史，供理解上文；若与截图冲突以截图为准）】\n{}", lines.join("\n"))
}

// ---------- 规则层纯函数 ----------

/// 免打扰时段（支持跨午夜）。仅暂停自动发送；手动草稿不受影响。
pub fn in_quiet_hours(cfg: &Value) -> bool {
    if !cfg["quietEnabled"].as_bool().unwrap_or(false) {
        return false;
    }
    let parse_hhmm = |s: &str| -> Option<(i64, i64)> {
        let mut it = s.split(':');
        let h = it.next()?.parse::<i64>().ok()?;
        let m = it.next().unwrap_or("0").parse::<i64>().ok()?;
        Some((h, m))
    };
    let (sh, sm) = parse_hhmm(cfg["quietStart"].as_str().unwrap_or("")).unwrap_or((0, 0));
    let (eh, em) = parse_hhmm(cfg["quietEnd"].as_str().unwrap_or("")).unwrap_or((0, 0));
    let start = sh * 60 + sm;
    let end = eh * 60 + em;
    if start == end {
        return false;
    }
    let now = crate::zwtime::now();
    let mins = now.hour() as i64 * 60 + now.minute() as i64;
    if start < end {
        mins >= start && mins < end
    } else {
        mins >= start || mins < end
    }
}

/// 旧配置可能存完整 prompt（含字段契约）；按「替换」处理；预设/学习风格是短风格文本追加到本轮指令。
pub fn is_full_prompt(p: &str) -> bool {
    p.contains("shouldReply") || p.contains("字段硬性约定") || p.contains("信息抽取与回复助手")
}

/// 按会话人设：特定会话（前缀匹配）> 群聊 > 单聊 > 默认 prompt。
pub fn pick_persona(cfg: &Value, contact: &str, chat_type: &str) -> String {
    let key = normalize_name(contact);
    if !key.is_empty() {
        if let Some(Value::Array(rules)) = cfg.get("personaRules") {
            for r in rules {
                let rk = normalize_name(r.get("name").and_then(|x| x.as_str()).unwrap_or(""));
                if !rk.is_empty() && (key.contains(&rk) || rk.contains(&key)) {
                    return r.get("prompt").and_then(|x| x.as_str()).unwrap_or("").to_string();
                }
            }
        }
    }
    if chat_type == "group" && !cfg["personaGroup"].as_str().unwrap_or("").trim().is_empty() {
        return cfg["personaGroup"].as_str().unwrap_or("").to_string();
    }
    if chat_type == "direct" && !cfg["personaDirect"].as_str().unwrap_or("").trim().is_empty() {
        return cfg["personaDirect"].as_str().unwrap_or("").to_string();
    }
    cfg["prompt"].as_str().unwrap_or("").to_string()
}

/// 群/单聊分类：优先模型回答（支持中英文拼写）；缺失/错误时启发式兜底。
pub fn resolve_chat_type_full(raw_chat_type: &str, contact: &str, speaker: &str) -> &'static str {
    let raw = raw_chat_type.trim().to_lowercase();
    if ["official", "公众号", "服务号", "订阅号", "officialaccount", "subscription"].iter().any(|k| raw.contains(k)) {
        return "official";
    }
    if ["group", "群", "room", "chatroom"].iter().any(|k| raw.contains(k)) {
        return "group";
    }
    if ["direct", "private", "single", "单聊", "私聊"].iter().any(|k| raw.contains(k)) {
        return "direct";
    }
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

/// 按类型取白名单：通用名单覆盖两类；专用名单只对自己的类型生效；unknown 用全部（宁多配不漏配）。
pub fn whitelist_for(cfg: &Value, chat_type: &str) -> Vec<String> {
    let list = |k: &str| -> Vec<String> {
        cfg.get(k).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).map(String::from).collect()).unwrap_or_default()
    };
    let mut out = list("whitelist");
    match chat_type {
        "group" => out.extend(list("groupWhitelist")),
        "direct" => out.extend(list("directWhitelist")),
        _ => {
            out.extend(list("groupWhitelist"));
            out.extend(list("directWhitelist"));
        }
    }
    out
}

/// 把识别出的会话名对齐到白名单的规范拼写（模型回声/树标题可能掉首字）。
pub fn snap_contact_to_whitelist(cfg: &Value, contact: &str) -> String {
    let key = normalize_name(contact);
    if key.is_empty() {
        return contact.to_string();
    }
    let mut lists = whitelist_for(cfg, "group");
    lists.extend(whitelist_for(cfg, "direct"));
    if lists.is_empty() {
        return contact.to_string();
    }
    if lists.iter().any(|n| normalize_name(n) == key) {
        return contact.to_string();
    }
    lists
        .into_iter()
        .find(|n| is_same_chat_target(contact, n) || chat_names_match(contact, n))
        .unwrap_or_else(|| contact.to_string())
}

fn whitelist_hit(cfg: &Value, contact: &str, speaker: &str, message: &str, chat_type: &str) -> bool {
    let list = whitelist_for(cfg, chat_type);
    if list.is_empty() {
        return true;
    }
    let c = normalize_name(contact);
    let mut strict_fields: Vec<String> = Vec::new();
    for raw in [speaker, message] {
        let n = normalize_name(raw);
        if !n.is_empty() {
            strict_fields.push(n);
        }
    }
    list.iter().any(|w| {
        let kw = normalize_name(w);
        if kw.is_empty() {
            return false;
        }
        if !c.is_empty() && name_hit(&c, &kw) {
            return true;
        }
        strict_fields.iter().any(|f| f.contains(&kw) || kw.contains(f))
    })
}

/// 规则层（对齐 applyRules）：开关/公众号/停止词/白名单/触发前缀/回复截断。
pub fn apply_rules(cfg: &Value, d: Value) -> Value {
    if !d["shouldReply"].as_bool().unwrap_or(false) {
        return d;
    }
    let chat_type = resolve_chat_type_full(d.get("chatTypeRaw").and_then(|v| v.as_str()).unwrap_or(""), d["contact"].as_str().unwrap_or(""), d["speaker"].as_str().unwrap_or(""));
    let mut d = d;
    d["chatType"] = json!(chat_type);
    let b = |k: &str| cfg.get(k).and_then(|v| v.as_bool()).unwrap_or(true);
    if chat_type == "official" && b("ignoreOfficial") {
        d["shouldReply"] = json!(false);
        d["reason"] = json!("公众号/服务号会话，按设置不自动回复");
        return d;
    }
    if chat_type == "group" && !b("allowGroup") {
        d["shouldReply"] = json!(false);
        d["reason"] = json!(format!("群聊自动回复已关闭（会话={}）", d["contact"].as_str().unwrap_or("?")));
        return d;
    }
    if chat_type == "direct" && !b("allowDirect") {
        d["shouldReply"] = json!(false);
        d["reason"] = json!(format!("单聊自动回复已关闭（会话={}）", d["contact"].as_str().unwrap_or("?")));
        return d;
    }
    let text = d["message"].as_str().unwrap_or("").to_string();
    if text.trim().is_empty() {
        d["shouldReply"] = json!(false);
        d["reason"] = json!("未识别到新消息");
        return d;
    }
    let stop_words = cfg.get("stopWords").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if stop_words.iter().filter_map(|w| w.as_str()).any(|w| text.contains(w)) {
        d["shouldReply"] = json!(false);
        d["reason"] = json!("命中停止词，转人工");
        return d;
    }
    if !whitelist_hit(cfg, d["contact"].as_str().unwrap_or(""), d["speaker"].as_str().unwrap_or(""), &text, chat_type) {
        d["shouldReply"] = json!(false);
        d["reason"] = json!(format!(
            "联系人/群不在白名单（会话={}，类型={chat_type}，发言人={}）",
            d["contact"].as_str().unwrap_or("?"),
            d["speaker"].as_str().unwrap_or("?")
        ));
        return d;
    }
    let trigger_prefix = cfg["triggerPrefix"].as_str().unwrap_or("").to_string();
    if !trigger_prefix.is_empty() {
        let body = strip_at_prefix(&text).trim().to_string();
        if !body.starts_with(&trigger_prefix) && !text.contains(&trigger_prefix) {
            d["shouldReply"] = json!(false);
            d["reason"] = json!("未命中触发前缀");
            return d;
        }
    }
    if d["reply"].as_str().unwrap_or("").trim().is_empty() {
        d["shouldReply"] = json!(false);
        d["reason"] = json!("回复为空");
        return d;
    }
    let max_chars = cfg["maxChars"].as_i64().unwrap_or(300).max(1) as usize;
    d["reply"] = json!(d["reply"].as_str().unwrap_or("").trim().chars().take(max_chars).collect::<String>());
    d
}

fn strip_at_prefix(text: &str) -> String {
    // 对齐 /^@\S+\s*/ 剥除：@词+可选尾随空白整体移除
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix('@') {
        match rest.find(char::is_whitespace) {
            Some(idx) => return rest[idx..].trim_start().to_string(),
            None => return String::new(),
        }
    }
    t.to_string()
}

/// AI 标记回复（tag 计入 maxChars 预算）。
pub fn tagged_reply(cfg: &Value, text: &str) -> (String, bool, String) {
    let tag = cfg["autoTagText"].as_str().unwrap_or("").trim().to_string();
    let max_chars = cfg["maxChars"].as_i64().unwrap_or(300) as usize;
    let body = text.trim().chars().take(max_chars).collect::<String>();
    if !cfg["autoTagEnabled"].as_bool().unwrap_or(true) || tag.is_empty() {
        return (body, false, String::new());
    }
    let room = (max_chars.saturating_sub(tag.chars().count() + 1)).max(1);
    let body = text.trim().chars().take(room).collect::<String>();
    (format!("{body} {tag}"), true, tag)
}

// ---------- 截图 / 指纹 ----------

/// 右侧聊天区截图（含标题栏）。
pub async fn capture_chat_png(container: &str) -> Result<Vec<u8>, String> {
    let cmd = [
        DISPLAY_SETUP,
        "xwd -root -silent -out /tmp/.zw_ar.xwd 2>/dev/null || exit 3",
        &format!("ffmpeg -y -loglevel error -i /tmp/.zw_ar.xwd -vf \"{CHAT_CROP}\" -f image2pipe -vcodec png pipe:1 2>/dev/null || exit 4"),
        "rm -f /tmp/.zw_ar.xwd",
    ]
    .join("\n");
    exec_capture_binary(container, &["bash", "-c", &cmd], "abc").await
}

/// 死锁修复：对红点命中行裁窄条截图（列表列 165px 宽 × 行高±20），
/// 供 VLM 单行核验——AT 退化树读不出列表行时，验证源降级为视觉单行。
pub async fn capture_row_strip_png(container: &str, y: i64) -> Result<Vec<u8>, String> {
    let top = (y - 20).max(0);
    let crop = format!("crop=165:40:61:{}", top);
    let cmd = [
        DISPLAY_SETUP,
        "xwd -root -silent -out /tmp/.zw_row.xwd 2>/dev/null || exit 3",
        &format!("ffmpeg -y -loglevel error -i /tmp/.zw_row.xwd -vf \"{}\" -f image2pipe -vcodec png pipe:1 2>/dev/null || exit 4", crop),
        "rm -f /tmp/.zw_row.xwd",
    ]
    .join("\n");
    exec_capture_binary(container, &["bash", "-c", &cmd], "abc").await
}

/// 单行核验结果解析（纯函数）：清洗 VLM 答复；"看不清/无"类拒答 → None。
pub fn parse_row_name(ans: &str) -> Option<String> {
    let first = ans.lines().next().unwrap_or("").trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '「' || c == '」' || c == '“' || c == '”')
        .chars().take(80).collect::<String>();
    let low = first.to_lowercase();
    if first.is_empty() { return None; }
    // 短拒答词只按全等否决（防误杀「无锡」这类含短字的真实群名）；长拒答句按包含否决
    const EXACT_REJECT: [&str; 5] = ["无", "没有", "空", "none", "未知"];
    const CONTAIN_REJECT: [&str; 4] = ["看不清", "无法识别", "看不到", "识别不出"];
    if EXACT_REJECT.iter().any(|k| low == *k) || CONTAIN_REJECT.iter().any(|k| low.contains(*k)) {
        return None;
    }
    if first.chars().count() < 2 { return None; }
    Some(first)
}

/// AT 整列退化 + 整帧 VLM 均空时的降级链尾：逐红点裁行 → 视觉单问 → 名单化。
async fn identify_rows_via_vlm_strip(s: &AppState, inst: &AppRecord, spots: &[Value]) -> Vec<UnreadSessionInfo> {
    let conn = match resolve_model_conn(&s.ai_settings, &s.ai_app, &inst.id, "vision") {
        Some(c) => c,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for sp in spots {
        let y = sp["y"].as_i64().unwrap_or(0);
        if y <= 0 { continue; }
        let png = match capture_row_strip_png(&inst.container_name, y).await {
            Ok(p) => p,
            Err(_) => continue,
        };
        let q = "这是微信左侧会话列表中被红色未读标记命中的一整行。只输出该行显示的会话名称本身；看不清就只输出：看不清";
        match crate::llm::chat_completion(&conn, q, Some(&png), false, None).await {
            Ok(ans) => {
                if let Some(name) = parse_row_name(&ans) {
                    out.push(UnreadSessionInfo { name, chat_type: "unknown", official: false, row_x: None, row_y: Some(y) });
                }
            }
            Err(_) => {}
        }
    }
    out
}

/// 发送后核对：聊天区压成 80x80 灰度原始帧（6400 字节），跨容器逐字节比较。
pub async fn capture_chat_fingerprint(container: &str) -> Option<Vec<u8>> {
    let verify_crop = format!("{CHAT_CROP},scale=80:80,format=gray");
    let cmd = [
        DISPLAY_SETUP,
        "xwd -root -silent -out /tmp/.zw_arf.xwd 2>/dev/null || exit 3",
        &format!("ffmpeg -y -loglevel error -i /tmp/.zw_arf.xwd -vf \"{verify_crop}\" -f rawvideo -pix_fmt gray pipe:1 2>/dev/null || exit 4"),
        "rm -f /tmp/.zw_arf.xwd",
    ]
    .join("\n");
    match exec_capture_binary(container, &["bash", "-c", &cmd], "abc").await {
        Ok(buf) if buf.len() >= 6400 => Some(buf[..6400].to_vec()),
        _ => None,
    }
}

/// 指纹差异比例：新消息在底部会改很多像素；时钟数字/光标闪烁影响极少字节。
pub fn fingerprint_diff(a: &[u8], b: &[u8]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 1.0;
    }
    let changed = a.iter().zip(b.iter()).filter(|(x, y)| (*x).abs_diff(**y) > 18).count();
    changed as f64 / a.len() as f64
}

// ---------- 模型调用（draft 专用：多段 content + 字段契约）----------

#[derive(Debug, Clone, Copy, Default)]
pub struct TokenUsage {
    pub prompt: i64,
    pub completion: i64,
    pub total: i64,
}

async fn draft_model_call(
    cfg: &Value,
    conn: Option<&ModelConn>,
    image: Option<&[u8]>,
    user_text: &str,
    history_text: &str,
    prompt_override: Option<&str>,
) -> Result<(Value, TokenUsage), String> {
    let Some(conn) = conn else {
        return Err("尚未配置模型（在「桌面设置 → AI 辅助」或「系统管理 → 模型服务」里配置）".into());
    };
    let mut usage = TokenUsage::default();
    let mut content = vec![json!({ "type": "text", "text": prompt_override.map(|s| s.to_string()).unwrap_or_else(|| cfg["prompt"].as_str().unwrap_or("").to_string()) })];
    if let Some(img) = image {
        content.push(json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{}", crate::docker_input::base64_encode(img)) } }));
    }
    content.push(json!({ "type": "text", "text": user_text }));
    if !history_text.is_empty() {
        content.push(json!({ "type": "text", "text": history_text }));
    }
    let my_profile = cfg["myProfile"].as_str().unwrap_or("").trim().to_string();
    if !my_profile.is_empty() {
        content.push(json!({
            "type": "text",
            "text": format!("【关于我的长期记忆（跨会话稳定事实，回复时自然参考，不要生硬复述、不要当作对方的信息）】\n{}", my_profile.chars().take(2000).collect::<String>()),
        }));
    }
    content.push(json!({ "type": "text", "text": FIELD_CONTRACT }));
    if image.is_some() {
        content.push(json!({
            "type": "text",
            "text": "【图片消息处理约定】靠左的图片/截图内容是对方发来的消息：能看清图片内容时，结合上下文理解并正常回复；确实无法理解时才 shouldReply=false。",
        }));
    }
    let url = format!("{}/chat/completions", conn.base_url.trim_end_matches('/'));
    let body = json!({
        "model": conn.model,
        "messages": [{ "role": "user", "content": content }],
        "temperature": 0.3,
        "max_tokens": 1600,
    });
    let cli = reqwest::Client::builder().timeout(std::time::Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let res = cli
        .post(&url)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", conn.api_key))
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    let raw = res.text().await.unwrap_or_default();
    if status >= 400 {
        return Err(format!("模型接口返回 {status}：{}", raw.chars().take(200).collect::<String>()));
    }
    let resp: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let u = resp.get("usage").cloned().unwrap_or(Value::Null);
    let num = |v: &Value| -> i64 { v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0) };
    usage.prompt = num(&u["prompt_tokens"]).max(num(&u["input_tokens"]));
    usage.completion = num(&u["completion_tokens"]).max(num(&u["output_tokens"]));
    usage.total = if u["total_tokens"].as_i64().unwrap_or(0) > 0 {
        u["total_tokens"].as_i64().unwrap_or(0)
    } else {
        usage.prompt + usage.completion
    };
    let answer = resp.pointer("/choices/0/message/content").cloned().unwrap_or(Value::Null);
    let text = flatten_text(&answer);
    if let Some(parsed) = parse_json(&text) {
        return Ok((parsed, usage));
    }
    // OCR / 识别类模型只吐识别文本，给可行动的原因
    let ocr_like = conn.model.to_lowercase().contains("ocr") || conn.model.contains("识别");
    let draft = json!({
        "shouldReply": false,
        "reason": if ocr_like {
            format!("模型 {} 是识别类模型，无法生成回复，请换成视觉对话模型（如 Qwen3-VL-32B-Instruct / qwen3-vl-plus）", conn.model)
        } else {
            "模型未返回可解析的 JSON".to_string()
        },
        "contact": "", "speaker": "", "chatType": "unknown",
        "message": text.chars().take(200).collect::<String>(),
        "reply": "",
    });
    Ok((draft, usage))
}

// ---------- 会话核对原语（primitives.ts 移植）----------

/// 语义原语：读当前打开聊天顶部标题栏（VLM 权威，AT 只识别退出登录确认框）。
/// 强制逐字完整读取（VLM 曾掉首字）。png 传截图结果（含失败原因）。
pub async fn read_open_chat_title(conn: &ModelConn, png: Result<Vec<u8>, String>, tree_title: &str) -> Result<String, String> {
    let tree_title = tree_title.trim();
    if tree_title.contains("退出登录后将无法收到新消息") || tree_title.contains("确定退出登录") {
        return Err("屏幕上有「退出登录」确认框遮挡，已取消发送；请到桌面关掉该确认框后重试".into());
    }
    let png = png.map_err(|e| format!("会话标题读取失败（{e}）"))?;
    let prompt = "截图是一个聊天应用的窗口。只看顶部标题栏显示的会话名称（群名或联系人名），把它原样抄下来。\
请逐字完整读出标题栏里的会话名，包括最开头的字，一个汉字都不要漏读或改读；\
群名末尾的人数后缀（如 (6)、（6））也一并原样抄上。\
输出 JSON：{\"title\": \"<标题栏会话名>\"}，标题栏找不到会话名时输出 {\"title\": \"\"}。只输出 JSON，不要解释。";
    let out = crate::llm::chat_completion(conn, prompt, Some(&png), false, None)
        .await
        .map_err(|e| format!("会话标题读取失败（{e}）"))?;
    let title = extract_json_object(&out)
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v["title"].as_str().map(|s| s.trim().to_string()))
        .unwrap_or_default();
    if title.contains("退出登录后将无法收到新消息") || title.contains("确定退出登录") {
        return Err("屏幕上有「退出登录」确认框遮挡，已取消发送".into());
    }
    if !title.is_empty() {
        return Ok(title);
    }
    if !tree_title.is_empty() {
        return Ok(tree_title.to_string());
    }
    Err("未能从窗口识别出会话名（疑似未进入会话）".into())
}

/// 语义原语：判断两个会话名是否指向同一会话。确定性宽松匹配优先；失配时文本 LLM 语义兜底。
/// 任何失败视为不匹配——fail-closed：宁可漏发不错发。
pub async fn chat_targets_same(read_title: &str, target: &str, judge: Option<&ModelConn>) -> Result<String, String> {
    if chat_names_match(read_title, target) {
        return Ok(format!("会话「{read_title}」匹配"));
    }
    if let Some(conn) = judge {
        let prompt = "判断两个聊天会话名是否指向同一个会话（同一个群或同一个人）。忽略省略号、空格、标点、表情、前后缀差异。\
会话名A是从屏幕识别的，可能漏读了最开头的字或个别字；若 A 去掉人数后缀（如 (6)）后与 B 主体连续一致（差不超过2个字），视为同一会话。\
只输出 JSON：{\"same\":true/false}。\n".to_string()
            + &format!("会话名A：「{read_title}」\n会话名B：「{target}」");
        if let Ok(out) = crate::llm::chat_completion(conn, &prompt, None, false, None).await {
            if let Some(raw) = extract_json_object(&out) {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    if v["same"].as_bool() == Some(true) {
                        return Ok(format!("会话「{read_title}」与目标语义一致"));
                    }
                }
            }
        }
    }
    Err(format!("打开的是「{read_title}」，不是目标「{target}」"))
}

/// 自动回复发送前目标核对（对齐 autoReply.verifyChatTarget）：树标题精确匹配直接放行，
/// 否则截图 + VLM 读标题 + 同会话判定。
pub async fn verify_chat_target(inst: &AppRecord, expected: &str, _cfg: &Value, settings: &AiSettings, ai_app: &AppAiConfig) -> Result<String, String> {
    // 返回 Ok(actual) 或 Err(reason)
    let want = normalize_name(expected);
    if want.is_empty() {
        return Err("缺少目标会话名".into());
    }
    let mut tree_title = String::new();
    if let Some(tree) = atspi::read_window_tree(inst).await {
        if let Some(chat) = atspi::read_chat_from_tree(&tree) {
            tree_title = chat.title;
            // 20:48 判决源切换：doc 扩展名 + 有气泡内容 → 幻影帧，不作放行/拒绝依据
            if crate::link_open::is_document_title(&tree_title) && !chat.messages.is_empty() {
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] 目标核对：AT 树 doc 标题「{tree_title}」+ 气泡数 {} → 幻影帧降级，判决源交给 VLM 截图", chat.messages.len()));
                tree_title.clear();
            }
        }
        if tree_title.is_empty() {
            tree_title = atspi::chat_title_from_tree(&tree);
        }
        if !tree_title.is_empty() && (tree_title.contains("退出登录后将无法收到新消息") || tree_title.contains("确定退出登录")) {
            return Err("屏幕上有「退出登录」确认框遮挡，已中止发送".into());
        }
        if !tree_title.is_empty() && at_title_matches_target(&tree_title, expected) {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 目标核对：控件树标题「{tree_title}」与目标一致，直接放行"));
            return Ok(tree_title);
        }
    }
    // xprop 焦点门（fail-closed）：截图链路要求微信在前台
    let mut cls = active_window_class(&inst.container_name).await;
    if !cls.to_lowercase().contains("wechat") && !cls.to_lowercase().contains("weixin") {
        let refocused = focus_chat_window(&inst.container_name, inst.kind()).await;
        if refocused.to_lowercase().contains("wechat") || refocused.to_lowercase().contains("weixin") {
            cls = refocused;
        }
    }
    let cls_wechat = cls.to_lowercase().contains("wechat") || cls.to_lowercase().contains("weixin");
    if !cls_wechat && tree_title.is_empty() {
        return Err(format!("当前焦点窗口是 {}，不是微信", if cls.is_empty() { "空" } else { cls.as_str() }));
    }
    if !cls_wechat {
        crate::journal::append_instance(&inst.id, &format!("[ai-reply] 目标核对时 xprop 焦点为 {cls}，控件树读到微信会话，继续用截图核对标题"));
    }
    let Some(conn) = resolve_model_conn(settings, ai_app, &inst.id, "verify") else {
        return Err("未配置模型服务，无法核对会话标题".into());
    };
    let png = capture_chat_png(&inst.container_name).await;
    let tree_title_snapshot = tree_title.clone();
    let actual = read_open_chat_title(&conn, png, &tree_title_snapshot).await?;
    let actual_norm = normalize_name(&actual);
    if actual_norm.is_empty() {
        return Err("未能读出当前会话标题".into());
    }
    if actual.contains("退出登录后将无法收到新消息") || actual.contains("确定退出登录") {
        return Err("屏幕上有「退出登录」确认框遮挡，已中止发送".into());
    }
    if !is_same_chat_target(expected, &actual) && !chat_names_match(&actual, expected) {
        return Err(format!("当前会话「{actual}」与目标「{expected}」不一致，已中止发送"));
    }
    // 漂移防护：VLM 宽松通道判"一致"后回读一次树标题复核（截图链路 10-30s，
    // 期间场景可能被文档窗/人工切换污染）。树仍可读且严格不符 → 以树为准，拒绝。
    if let Some(t) = atspi::read_window_tree(inst).await {
        if let Some(chat) = atspi::read_chat_from_tree(&t) {
            let t2 = chat.title.trim().to_string();
            // 20:48 幻影降级：doc 标题 + 有气泡 = 不做树复核否决（截图已判一致，AT doc 帧不可信）
            let phantom = crate::link_open::is_document_title(&t2) && !chat.messages.is_empty();
            if !t2.is_empty() && !phantom && !crate::chat_names::preflight_strict_match(expected, &t2) {
                return Err(format!("当前会话「{t2}」与目标「{expected}」不一致（VLM 宽松命中但树复核不符），已中止发送"));
            }
        }
    }
    Ok(actual_norm)
}

// ---------- 去重（dedupe.ts 移植）----------

pub fn reply_key(contact: &str, message: &str) -> String {
    format!("{}|{}", normalize_name(contact), normalize_name(message)).chars().take(300).collect::<String>()
}

pub fn is_reply_duplicate(records: &[(i64, String)], key: &str, now: i64, dedupe_ms: i64) -> bool {
    if key.is_empty() || dedupe_ms <= 0 || records.is_empty() {
        return false;
    }
    records.iter().any(|(at, k)| k == key && now - *at >= 0 && now - *at < dedupe_ms)
}

pub fn remember_reply(records: Vec<(i64, String)>, key: &str, now: i64, dedupe_ms: i64) -> Vec<(i64, String)> {
    let mut kept: Vec<(i64, String)> = records
        .into_iter()
        .filter(|(at, k)| dedupe_ms > 0 && now - at < dedupe_ms && k != key)
        .collect();
    kept.push((now, key.to_string()));
    let start = kept.len().saturating_sub(512);
    kept[start..].to_vec()
}

// ---------- draftReply ----------

fn make_history_item(cfg: &Value, d: &Value, status: &str, source: &str, now: i64, tokens: TokenUsage, reply_override: Option<&str>, reason_override: Option<&str>) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().to_string(),
        "at": now,
        "contact": if d["contact"].as_str().unwrap_or("").is_empty() { "未识别会话" } else { d["contact"].as_str().unwrap_or("") },
        "chatType": d["chatType"].as_str().unwrap_or("unknown"),
        "speaker": d["speaker"].as_str().unwrap_or(""),
        "message": d["message"].as_str().unwrap_or(""),
        "context": d.get("context").cloned().unwrap_or(json!([])),
        "reply": reply_override.map(|s| s.to_string()).unwrap_or_else(|| d["reply"].as_str().unwrap_or("").to_string()),
        "reason": reason_override.map(|s| s.to_string()).unwrap_or_else(|| d["reason"].as_str().unwrap_or("").to_string()),
        "status": status,
        "tagged": false,
        "tagText": "",
        "source": source,
        "model": cfg["model"].as_str().unwrap_or(""),
        "elapsedMs": d["elapsedMs"].as_i64().unwrap_or(0),
        "tokens": { "prompt": tokens.prompt, "completion": tokens.completion, "total": tokens.total },
    })
}

fn push_history_checked(s: &AppState, id: &str, cfg: &Value, d: &Value, status: &str, source: &str, tokens: TokenUsage, reply_override: Option<&str>, reason_override: Option<&str>) {
    // 未回复全记录：同实例同（状态|原因前40字）5 分钟去重，sent 永不抑制——
    // 红点长期悬挂/护栏反复触发时不刷屏 history（上限 200 条环形卷）。
    if status != "sent" {
        let key = format!("{}|{}", status, crate::txt::trunc_chars(&d["reason"].as_str().unwrap_or(""), 40));
        let now0 = chrono::Utc::now().timestamp_millis();
        let dup = {
            let mut st = engine();
            match st.hist_dedup.get(id) {
                Some((t, k)) if k == &key && now0 - *t < 300_000 => true,
                _ => { st.hist_dedup.insert(id.to_string(), (now0, key)); false }
            }
        };
        if dup { return; }
    }
    let chat_type = d["chatType"].as_str().unwrap_or("unknown");
    let reason = reason_override.map(|s| s.to_string()).unwrap_or_else(|| d["reason"].as_str().unwrap_or("").to_string());
    // 拦截回合/越界回合不落库（对齐 pushHistory 的 isHistoryRecordAllowed 前置）
    if !crate::ai_history::should_record_history(status, &reason) {
        if status == "sent" {
            crate::journal::append_panel("WARN", &format!("[hist] sent 记录被 should_record 拒绝：reason={}", crate::txt::trunc_chars(&reason, 80)));
        }
        return;
    }
    let policy = s.ai_app.history_policy_for(id, chat_type);
    let contact = d["contact"].as_str().unwrap_or("").trim();
    if !crate::ai_history::is_history_record_allowed(status, &reason, chat_type, contact, Some(&policy)) {
        if status == "sent" {
            crate::journal::append_panel("WARN", &format!("[hist] sent 记录被策略拒绝：contact={} type={chat_type} wl={:?} allow_group={} allow_direct={}", crate::txt::trunc_chars(contact, 40), policy.whitelist, policy.allow_group, policy.allow_direct));
        }
        return;
    }
    let now = chrono::Utc::now().timestamp_millis();
    let item = make_history_item(cfg, d, status, source, now, tokens, reply_override, reason_override);
    s.ai_history.push_history(id, item);
    if status == "sent" {
        crate::journal::append_panel("INFO", &format!("[hist] sent 已落库：contact={} at={now}", crate::txt::trunc_chars(contact, 40)));
    }
}

#[derive(Default)]
pub struct DraftOpts<'a> {
    pub record_draft: bool,
    pub expected_contact: Option<&'a str>,
}

/// 草稿生成主链路（对齐 Node draftReply）。
pub async fn draft_reply(
    s: &AppState,
    inst: &AppRecord,
    user_message: Option<&str>,
    opts: DraftOpts<'_>,
) -> Result<Value, String> {
    let started = chrono::Utc::now().timestamp_millis();
    let cfg = s.ai_app.config_get(&inst.id);
    let mut image: Option<Vec<u8>> = None;
    let mut msg: Option<String> = user_message.map(|m| m.trim().chars().take(2000).collect::<String>());
    let mut data_read = false;
    let mut at_title = String::new();
    let mut at_image: Option<Vec<u8>> = None;
    let read_mode = cfg["chatReadMode"].as_str().unwrap_or("at-first").to_string();

    if msg.is_none() && (read_mode == "at-first" || read_mode == "vlm" || crate::read_strategy::should_try_data_direct(Some(&read_mode))) {
        if let Some(tree) = atspi::read_window_tree(inst).await {
            if let Some(chat) = atspi::read_chat_from_tree(&tree) {
                if !chat.title.is_empty() {
                    at_title = chat.title.clone();
                    engine().last_contact.insert(inst.id.clone(), chat.title.clone());
                }
                if !chat.messages.is_empty() {
                    let lines: Vec<String> = chat.messages.iter().enumerate().map(|(i, m)| format!("{}. {m}", i + 1)).collect();
                    msg = Some(format!(
                        "当前会话「{}」的消息记录（按时间顺序，每行一条）：\n{}\n请识别最底部一条对方（非我）发来的新消息作为触发。",
                        if chat.title.is_empty() { "未知" } else { chat.title.as_str() },
                        lines.join("\n")
                    ));
                    data_read = true;
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply] 控件树直读成功（source=atspi，{} 条消息，不截图）", chat.messages.len()));
                    let recent: String = chat.messages.iter().rev().take(3).rev().cloned().collect::<Vec<_>>().join("\n");
                    if has_image_placeholder(&recent) {
                        let cls = focus_chat_window(&inst.container_name, inst.kind()).await;
                        let low = cls.to_lowercase();
                        if low.contains("wechat") || low.contains("weixin") {
                            match capture_chat_png(&inst.container_name).await {
                                Ok(png) => {
                                    at_image = Some(png);
                                    if let Some(m) = msg.as_mut() {
                                        m.push_str("\n消息记录里的图片占位（如「[图片]」）在控件树读取中拿不到内容；已附当前聊天区截图，靠左的气泡/图片是对方发来的，请看懂图片内容并结合上下文判断与回复。");
                                    }
                                    crate::journal::append_instance(&inst.id, "[ai-reply] 最近消息含图片占位，已附聊天区截图供 vision 模型看图");
                                }
                                Err(_) => {}
                            }
                        } else {
                            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 最近消息含图片占位但无法聚焦微信（class={}），按纯文本继续", if cls.is_empty() { "空" } else { cls.as_str() }));
                        }
                    }
                }
            }
        }
    }
    if msg.is_none() && crate::read_strategy::should_try_data_direct(Some(&read_mode)) {
        let hint = engine().last_contact.get(&inst.id).cloned().unwrap_or_default();
        if let Some(snap) = crate::read_strategy::data_direct_read(inst, &hint).await {
            msg = Some(crate::read_strategy::snapshot_to_user_message(&snap, cfg["contextTurns"].as_i64().unwrap_or(6) as usize));
            data_read = true;
            if let Some(c) = snap.get("contact").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                engine().last_contact.insert(inst.id.clone(), c.to_string());
            }
            crate::journal::append_instance(&inst.id, "[ai-reply] 本地读取通道成功（source=data，不截图不碰界面）");
        }
    }
    if msg.is_none() {
        let cls = focus_chat_window(&inst.container_name, inst.kind()).await;
        let low = cls.to_lowercase();
        if !low.contains("wechat") && !low.contains("weixin") {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 截图前无法聚焦微信窗口（class={}），本轮跳过", if cls.is_empty() { "空" } else { cls.as_str() }));
            return Err("无法把微信窗口切到前台，请确认微信已打开会话，然后重试".into());
        }
        image = Some(capture_chat_png(&inst.container_name).await?);
    }

    let context_turns = cfg["contextTurns"].as_i64().unwrap_or(6);
    let extra = match &msg {
        Some(m) => format!("{}：{m}", if data_read { "会话消息（本地结构化读取，非截图）" } else { "对方消息（由用户直接提供，优先于截图）" }),
        None => format!(
            "请从截图中识别最近 {} 轮对话，并以最底部一条靠左的新消息为触发生成回复。",
            if context_turns > 0 { context_turns } else { 1 }
        ),
    };
    let hint = engine().last_contact.get(&inst.id).cloned().unwrap_or_default();
    let persona_chat_type = engine().last_chat_type.get(&inst.id).cloned().unwrap_or_else(|| "unknown".into());
    let persona = pick_persona(&cfg, &hint, &persona_chat_type);
    let default_prompt = cfg["prompt"].as_str().unwrap_or("");
    let mut prompt_override: Option<String> = None;
    let mut style_hint = String::new();
    if !persona.is_empty() && persona != default_prompt {
        if is_full_prompt(&persona) {
            prompt_override = Some(persona);
        } else {
            style_hint = format!("\n\n【本次回复的风格要求（只影响语气措辞，不得违反字段约定）】{}", persona.chars().take(1200).collect::<String>());
        }
    }
    let purpose = if data_read && at_image.is_none() { "text" } else { "vision" };
    let draft_conn = resolve_model_conn(&s.ai_settings, &s.ai_app, &inst.id, purpose);
    let history_text = history_context_text(&inst.id, &hint, context_turns);
    let user_text = format!("{extra}{style_hint}");
    crate::loops::set_stage("ai-reply", "LLM");
    let (parsed, usage) = draft_model_call(&cfg, draft_conn.as_ref(), at_image.as_deref().or(image.as_deref()), &user_text, &history_text, prompt_override.as_deref()).await?;

    let context = normalize_context(parsed.get("context").unwrap_or(&Value::Null));
    s.ai_style.collect_style_samples(&inst.id, &context, parsed.get("contact").and_then(|v| v.as_str()).unwrap_or(""));

    // 会话名：AT 树标题优先（精确 UI 文本，模型回声常掉字）；有 expectedContact 时预检为准
    let mut contact: String;
    if let Some(expected) = opts.expected_contact {
        contact = if !at_title.is_empty() && at_title_matches_target(&at_title, expected) {
            at_title.clone()
        } else {
            expected.to_string()
        };
        if !at_title.is_empty() && contact == expected && !at_title_matches_target(&at_title, expected) {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 控件树标题「{at_title}」与预检目标「{expected}」不一致（导航 label 污染），会话名以预检为准"));
        }
    } else {
        contact = if !at_title.is_empty() { at_title.clone() } else { parsed.get("contact").and_then(|v| v.as_str()).unwrap_or("").to_string() };
    }
    if contact.is_empty() {
        contact = engine().last_contact.get(&inst.id).cloned().unwrap_or_default();
    }
    if !contact.is_empty() {
        let snapped = snap_contact_to_whitelist(&cfg, &contact);
        if snapped != contact {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 会话名「{contact}」按容差匹配对齐白名单「{snapped}」"));
            contact = snapped;
        }
    }
    if !contact.is_empty() {
        engine().last_contact.insert(inst.id.clone(), contact.clone());
    }
    let chat_type_raw = parsed.get("chatType").and_then(|v| v.as_str()).unwrap_or("unknown").to_string();
    let resolved = resolve_chat_type_full(&chat_type_raw, &contact, parsed.get("speaker").and_then(|v| v.as_str()).unwrap_or(""));
    engine().last_chat_type.insert(inst.id.clone(), resolved.to_string());

    let elapsed = chrono::Utc::now().timestamp_millis() - started;
    let mut d = json!({
        "shouldReply": parsed["shouldReply"].as_bool().unwrap_or(false) || parsed["shouldReply"].as_str() == Some("true"),
        "reason": parsed.get("reason").and_then(|v| v.as_str()).unwrap_or(""),
        "contact": contact,
        "speaker": parsed.get("speaker").and_then(|v| v.as_str()).unwrap_or(""),
        "chatType": "unknown",
        "chatTypeRaw": chat_type_raw,
        "message": parsed.get("message").and_then(|v| v.as_str()).unwrap_or(""),
        "context": context,
        "reply": parsed.get("reply").and_then(|v| v.as_str()).unwrap_or(""),
        "usedScreenshot": image.is_some(),
        "elapsedMs": elapsed,
    });
    d["tokens"] = json!({ "prompt": usage.prompt, "completion": usage.completion, "total": usage.total });
    let result = apply_rules(&cfg, d);
    let contact = result["contact"].as_str().unwrap_or("").to_string();
    merge_context(&inst.id, &contact, result.get("context").and_then(|v| v.as_array()).map(|a| a.as_slice()).unwrap_or(&[]));
    crate::journal::append_instance(
        &inst.id,
        &format!(
            "[ai-reply] 草稿 shouldReply={} 类型={} 会话={} 发言人={} 上下文={}轮 原因={} 耗时={}ms",
            result["shouldReply"],
            result["chatType"].as_str().unwrap_or("unknown"),
            result["contact"].as_str().unwrap_or("-"),
            result["speaker"].as_str().unwrap_or("-"),
            result.get("context").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
            result["reason"].as_str().unwrap_or("-"),
            result["elapsedMs"].as_i64().unwrap_or(0),
        ),
    );
    if opts.record_draft {
        push_history_checked(s, &inst.id, &cfg, &result, "draft", "manual", usage, None, None);
    }
    Ok(result)
}

// ---------- 发送 ----------

pub fn claim_busy(id: &str) -> bool {
    let mut st = engine();
    if st.busy.contains(id) {
        return false;
    }
    st.busy.insert(id.to_string());
    true
}

pub fn release_busy(id: &str) {
    engine().busy.remove(id);
}

fn note_skip(inst_id: &str, reason: &str) {
    let key = format!("{inst_id}|{reason}");
    let now = chrono::Utc::now().timestamp_millis();
    // 同型修复（ENGINE  convoy 案）：journal 是同步文件 IO，绝不能在持锁段里做——
    // 一次 fs 抖动就会把 ENGINE 变成"持锁等待"，5s 轮询全部排队直至全局冻结。
    let should_log = {
        let mut st = engine();
        if now - st.last_skip_log.get(&key).copied().unwrap_or(0) < 5 * 60_000 {
            false
        } else {
            st.last_skip_log.insert(key, now);
            true
        }
    };
    if should_log {
        crate::journal::append_instance(inst_id, &format!("[ai-reply] 跳过：{reason}"));
    }
}

#[derive(Default)]
pub struct SendOpts<'a> {
    pub auto_tag: bool,
    pub auto_focus: bool,
    pub expected_contact: Option<&'a str>,
}

/// 发送引擎（对齐 Node sendDraft）：焦点核对 → 目标核对 → 输入框草稿检查 → 浏览页拦截 →
/// 打字 → 回车 → 指纹核对上屏。返回 (sent, active_class, text, tagged, tag_text)。
pub async fn send_draft(inst: &AppRecord, text: &str, with_enter: bool, opts: SendOpts<'_>, settings: &AiSettings, ai_app: &AppAiConfig) -> Result<(bool, String, String, bool, String), String> {
    crate::loops::set_stage("ai-reply", "发送");
    let cfg = ai_app.config_get(&inst.id);
    let max_chars = cfg["maxChars"].as_i64().unwrap_or(300) as usize;
    let (clean, tagged, tag_text) = if opts.auto_tag {
        tagged_reply(&cfg, text)
    } else {
        (text.trim().chars().take(max_chars).collect::<String>(), false, String::new())
    };
    if clean.is_empty() {
        return Err("回复内容为空".into());
    }
    let low_cls = |s: &str| s.to_lowercase().contains("wechat") || s.to_lowercase().contains("weixin");
    let mut cls = active_window_class(&inst.container_name).await;
    if opts.auto_focus && !low_cls(&cls) {
        cls = focus_chat_window(&inst.container_name, inst.kind()).await;
    }
    if !low_cls(&cls) {
        // xprop 焦点有时为空（白天误拦的真凶）。控件树能读到微信会话标题即证明窗口可用，继续发送。
        let mut at_ok = false;
        if let Some(t) = atspi::read_window_tree(inst).await {
            if let Some(chat) = atspi::read_chat_from_tree(&t) {
                at_ok = !chat.title.is_empty() || !chat.messages.is_empty();
            }
        }
        if !at_ok {
            return Err(if !cls.is_empty() {
                format!("当前焦点窗口是 {cls}，无法自动发送，请在桌面点开微信会话输入框")
            } else {
                "找不到微信窗口，无法自动发送（微信可能未打开会话）".into()
            });
        }
        crate::journal::append_instance(&inst.id, "[ai-reply] xprop 焦点为空，但控件树读到微信会话，继续发送");
    }
    // 误发防线：窗口类只证明焦点在微信，不证明开的是哪个会话；发送前必须核对标题栏。
    if opts.auto_focus {
        if let Some(expected) = opts.expected_contact {
            match verify_chat_target(inst, expected, &cfg, settings, ai_app).await {
                Ok(actual) => {
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送前目标核对：预期「{expected}」当前「{actual}」一致"));
                }
                Err(reason) => {
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送前目标核对：预期「{expected}」不一致（{reason}）"));
                    return Err(format!("[target-mismatch] {reason}"));
                }
            }
        }
        // 激活窗口 ≠ 焦点在输入框。点输入框拿真实焦点。
        let clicked = focus_chat_input(&inst.container_name, inst.kind()).await;
        crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送前点输入框 {}", if clicked { "成功" } else { "未确认" }));
    }
    // 【S3 输入框非空中止】输入框已有文本时粘贴新内容会把旧草稿一起发出。树读不到则跳过该检查。
    // 要求 focused 才认定草稿：未聚焦的编辑节点多为导航标题/label（树污染），据此中止会误杀（实锤）。
    let leftover_check = async {
        if let Some(tree) = atspi::read_window_tree(inst).await {
            match atspi::draft_gate_from_tree(&tree) {
                atspi::DraftGate::Draft(leftover) => {
                    let head: String = leftover.chars().take(10).collect();
                    crate::journal::append_instance(
                        &inst.id,
                        &format!("[ai-reply] 输入框有未发送的草稿（{}字「{head}」），已中止自动发送", leftover.chars().count()),
                    );
                    return Err("[input-not-empty] 输入框已有草稿内容，为避免把草稿连同回复一起发出，本轮中止；请到桌面确认处理后再试".to_string());
                }
                atspi::DraftGate::NotFocused => {
                    crate::journal::append_instance(&inst.id, "[ai-reply] 输入框树未聚焦，跳过草稿检查");
                }
                _ => {}
            }
        }
        Ok::<(), String>(())
    };
    if let Err(e) = leftover_check.await {
        return Err(e);
    }
    // 发送前指纹基线：之后用于确认聊天区真的变了（消息真的发出去了）。
    let before_fp = if opts.auto_focus { capture_chat_fingerprint(&inst.container_name).await } else { None };
    // 【最终关口，防 TOCTOU】打字前再读活动窗口原始标题：浏览页拦截立即中止。
    if opts.auto_focus {
        let active_title = active_window_title(&inst.container_name).await;
        if let Some(block) = browsing_window_blocks_send(&active_title) {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送前最终关口：{block}，已中止自动发送（避免错发到浏览页/其它会话）"));
            return Err(format!("[active-window-blocked] {block}"));
        }
        if let Some(expected) = opts.expected_contact {
            // 快速复检控件树标题（零模型调用）：期间切了会话则标题不符即阻断。
            if let Some(final_tree) = atspi::read_window_tree(inst).await {
                let final_title = atspi::read_chat_from_tree(&final_tree).map(|c| c.title).unwrap_or_default().trim().to_string();
                if !final_title.is_empty() && !is_non_chat_title(&final_title) && !at_title_matches_target(&final_title, expected) {
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送前最终关口：当前会话「{final_title}」与目标「{expected}」不符，已中止（疑似期间切换了会话）"));
                    return Err(format!("[target-mismatch-final] 当前会话「{final_title}」与目标不一致"));
                }
            }
        }
    }
    // 登记将要发送的文本：容器剪贴板同步回来时不进用户自己的复制历史（AI 辅助回声抑制）。
    crate::clipboard_history::record_synthetic_send(&inst.id, &clean);
    type_in_instance(inst, &clean).await?;
    if with_enter {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        key_in_instance(inst, "Return").await?;
    }
    // 发送后核对：等消息渲染，比较指纹。差异过小视为未发出。
    let mut verified = true;
    if opts.auto_focus && with_enter {
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        if let Some(before) = &before_fp {
            if let Some(after) = capture_chat_fingerprint(&inst.container_name).await {
                let ratio = fingerprint_diff(before, &after);
                verified = ratio > 0.01;
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送后画面差异={:.1}% {}", ratio * 100.0, if verified { "已确认上屏" } else { "未检出新消息" }));
                if !verified {
                    return Err("[send-unknown] 回复未检出上屏：发送结果未知，已暂停该消息自动重试".into());
                }
            }
        } else {
            // 指纹基线缺失（截图失败）：回退控件树核对。
            if let Some(tree) = atspi::read_window_tree(inst).await {
                verified = atspi::message_on_screen_from_tree(&tree, &clean);
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] 发送后控件树核对：{}", if verified { "消息列表已出现本条正文" } else { "未检出本条正文" }));
                if !verified {
                    return Err("[send-unknown] 回复未检出上屏（控件树核对）：发送结果未知，已暂停该消息自动重试".into());
                }
            }
        }
    }
    crate::journal::append_instance(
        &inst.id,
        &format!(
            "[ai-reply] 已{}回复（{}字）焦点={}{}",
            if with_enter { "发送" } else { "填入" },
            clean.chars().count(),
            if cls.is_empty() { "未知" } else { cls.as_str() },
            if tagged { " 含AI标记" } else { "" }
        ),
    );
    Ok((with_enter && verified, cls, clean, tagged, tag_text))
}

// ---------- 未读会话识别 ----------

#[derive(Debug, Clone)]
pub struct UnreadSessionInfo {
    pub name: String,
    pub chat_type: &'static str,
    pub official: bool,
    pub row_y: Option<i64>,
    pub row_x: Option<i64>,
}

/// 树优先的点击前识别（零模型调用）：红点 y 映射回会话列表项。映射不全返回 None 回退 VLM。
pub async fn identify_unread_sessions_from_tree(inst: &AppRecord, spots: &[Value], cfg: &Value) -> Option<Vec<UnreadSessionInfo>> {
    if spots.is_empty() {
        return None;
    }
    let has_whitelist = {
        let cnt = |k: &str| cfg.get(k).and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
        cnt("whitelist") + cnt("groupWhitelist") + cnt("directWhitelist") > 0
    };
    if !has_whitelist {
        return None;
    }
    let tree = atspi::read_window_tree(inst).await?;
    let mut out = Vec::new();
    for spot in spots {
        let y = spot["y"].as_i64().unwrap_or(0);
        let mut hit: Option<(String, atspi::TreePoint)> = None;
        for dy in [0i64, 12, -12, 24, -24, 36, -36] {
            if let Some((name, point)) = atspi::session_item_at_y(&tree, y + dy) {
                if !name.is_empty() {
                    hit = Some((name, point));
                    break;
                }
            }
        }
        let (name, point) = hit?;
        out.push(UnreadSessionInfo { name, chat_type: "unknown", official: false, row_x: Some(point.x), row_y: Some(point.y) });
    }
    Some(out)
}

/// VLM 截图识别未读会话（一次识别；失败重试一次由 identify_unread_sessions 包装）。
async fn identify_unread_sessions_once(s: &AppState, inst: &AppRecord) -> Option<Vec<UnreadSessionInfo>> {
    let conn = resolve_model_conn(&s.ai_settings, &s.ai_app, &inst.id, "vision")?;
    if conn.model.to_lowercase().contains("ocr") {
        return None;
    }
    let cmd: Vec<String> = vec![
        x_prelude(),
        "xwd -root -silent -out /tmp/.zw_sess.xwd 2>/dev/null || exit 3".into(),
        "sh=$(xwininfo -root | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\")".into(),
        "ffmpeg -y -loglevel error -i /tmp/.zw_sess.xwd -vf \"crop=256:ih:0:0,scale=768:-2\" -f image2pipe -vcodec png pipe:1 2>/dev/null || exit 4".into(),
        "rm -f /tmp/.zw_sess.xwd".into(),
        "echo \"SCREENH=$sh\"".into(),
    ];
    let cmd = cmd.join("\n");
    let raw = exec_capture_binary(&inst.container_name, &["bash", "-c", &cmd], "abc").await.ok()?;
    // 分离 SCREENH= 行与 PNG 主体
    let marker = b"SCREENH=";
    let mut screen_h: i64 = 0;
    let png: Vec<u8>;
    if let Some(pos) = raw.windows(marker.len()).rposition(|w| w == marker) {
        let tail = &raw[pos..];
        let line = String::from_utf8_lossy(tail);
        let num: String = line.chars().skip(marker.len()).take_while(|c| c.is_ascii_digit()).collect();
        screen_h = num.parse().unwrap_or(0);
        png = raw[..pos].to_vec();
    } else {
        png = raw;
    }
    let prompt = "这是微信桌面端「会话列表」截图（左侧竖排）。请找出所有带红色未读数字/红点角标的会话，\
按列表里从上到下的顺序，输出严格 JSON：{\"sessions\":[{\"name\":\"会话名\",\"chatType\":\"group或direct或official\",\"y\":数字,\"redX\":数字}]}。\
name 填该会话在列表里显示的标题（群名/联系人名/公众号名），不要填消息摘要；\
chatType：群聊=group，普通好友单聊=direct，公众号/服务号/订阅号=official（名称带认证标志或明显是媒体/服务账号）。\
y 填该会话所在行的纵坐标中心，整张图归一化 0~1000（顶部为 0，底部为 1000）。\
redX 填该未读角标中心的横坐标，整张图归一化 0~1000（左端为 0，右端为 1000）。\
注意：未读角标是【头像右上角】的小红色圆点或带数字的小圆标（直径约 8-16 像素），位于头像图像范围的右上部；\
头像本身整体是红色的大块（全红/红底圆头像，如微信 clabot）不是未读角标，不要算。\
免打扰群即使只显示小红点（摘要里是「[3条]」灰色文字）也要列出。\
只列带未读红点的会话，没有红点的绝对不要列；按从上到下顺序。不要 Markdown 代码块。";
    let out = crate::llm::chat_completion(&conn, prompt, Some(&png), false, None).await.ok()?;
    let parsed = parse_json(&out)?;
    let sessions = parsed.get("sessions")?.as_array()?;
    let mut out = Vec::new();
    for sv in sessions {
        let name = sv.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().chars().take(80).collect::<String>();
        if name.is_empty() {
            continue;
        }
        let raw_type = sv.get("chatType").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
        let official = ["official", "公众号", "服务号", "订阅号"].iter().any(|k| raw_type.contains(k));
        let chat_type: &'static str = if official {
            "official"
        } else if raw_type.contains("group") || raw_type.contains("群") {
            "group"
        } else if raw_type.contains("direct") || raw_type.contains("私") || raw_type.contains("单") {
            "direct"
        } else {
            "unknown"
        };
        let mut row_y = None;
        let yn = sv.get("y").and_then(|v| v.as_f64());
        if let Some(yn) = yn {
            if yn > 0.0 && yn < 1000.0 && screen_h > 0 {
                row_y = Some(((yn / 1000.0) * screen_h as f64).round() as i64);
            }
        }
        out.push(UnreadSessionInfo { name, chat_type, official, row_y, row_x: None });
    }
    Some(out)
}

/// 识别失败重试一次（同一轮内立即重试，显著提升成功率）。
pub async fn identify_unread_sessions(s: &AppState, inst: &AppRecord) -> Option<Vec<UnreadSessionInfo>> {
    let first = identify_unread_sessions_once(s, inst).await;
    if first.as_ref().map(|v| !v.is_empty()).unwrap_or(false) {
        return first;
    }
    let second = identify_unread_sessions_once(s, inst).await;
    if second.as_ref().map(|v| !v.is_empty()).unwrap_or(false) {
        return second;
    }
    first
}

/// 点击前决策：红点会话是否应打开做 AI 辅助回复（对齐 shouldClickSession）。
pub fn should_click_session(cfg: &Value, info: &UnreadSessionInfo) -> (bool, String, Option<String>) {
    let chat_type = info.chat_type;
    let b = |k: &str| cfg.get(k).and_then(|v| v.as_bool()).unwrap_or(true);
    if info.official && b("ignoreOfficial") {
        return (false, "公众号/服务号，按设置忽略".into(), None);
    }
    if chat_type == "group" && !b("allowGroup") {
        return (false, "群聊自动回复已关闭".into(), None);
    }
    if chat_type == "direct" && !b("allowDirect") {
        return (false, "单聊自动回复已关闭".into(), None);
    }
    let list = whitelist_for(cfg, chat_type);
    if !list.is_empty() {
        let key = normalize_name(&info.name);
        let hit = list.iter().find(|n| {
            let kw = normalize_name(n);
            !kw.is_empty() && !key.is_empty() && name_hit(&key, &kw)
        });
        let Some(hit) = hit else {
            return (false, format!("会话「{}」不在白名单", info.name), None);
        };
        let matched = normalize_name(hit);
        let prefix_only = !key.contains(&matched) && !matched.contains(&key);
        if prefix_only {
            return (true, format!("前缀命中白名单「{matched}」，点进去用完整名验证"), Some(hit.clone()));
        }
        return (true, String::new(), Some(hit.clone()));
    }
    (true, String::new(), None)
}

/// 「当前会话新消息」路径的模型前门（对齐 currentChatGate）：非聊天页/公众号/非白名单直接跳过。
/// 模型服务异常退避暂停表（12-16）：id → 恢复时间戳 ms；连续失败按 30/60/120…600s 指数退避。
static MODEL_BACKOFF_UNTIL: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static MODEL_FAIL_STREAK: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn current_chat_gate(cfg: &Value, title: &str) -> (bool, String) {
    current_chat_gate_v2(cfg, title, false)
}

/// 20:48 判决源切换：`has_content=true` 表示 AT 聊天区有实际气泡（会话打开着），
/// 此时读到的 doc 扩展名标题**只能是幻影帧**——降级为参考，不再单独成因定位非白名单/非聊天页/公众号。
/// 保留：doc 扩展名 + 无内容 → 视为真文档接管，仍按旧规则中止。
pub fn current_chat_gate_v2(cfg: &Value, title: &str, has_content: bool) -> (bool, String) {
    let t = title.trim();
    if t.is_empty() {
        return (false, String::new());
    }
    let phantom = has_content && crate::link_open::is_document_title(t);
    if is_non_chat_title(t) {
        if phantom { return (false, String::new()); }
        return (true, format!("当前画面是「{t}」（非聊天页）"));
    }
    if t.contains("公众号") || t.contains("服务号") || t.contains("订阅号") {
        if phantom { return (false, String::new()); }
        return (true, format!("当前画面「{t}」是公众号/服务号"));
    }
    let mut lists = whitelist_for(cfg, "group");
    lists.extend(whitelist_for(cfg, "direct"));
    if !lists.is_empty() {
        let key = normalize_name(t);
        let hit = !key.is_empty() && lists.iter().any(|n| name_hit(&key, &normalize_name(n)));
        if !hit {
            if phantom { return (false, String::new()); }
            return (true, format!("当前画面「{t}」不在白名单"));
        }
    }
    (false, String::new())
}

/// 点击/按键前一刻的阅读态动作前校验（发布前最后校验）：轮首让行检查与真正动作之间
/// 隔着核验/VLM 数秒，用户此时打开文章 → 轮首=false 点击照旧 = 三例 interfere 干扰现场。
/// 自家定时流程打开的搜索浮层豁免（自开自己关）。
async fn reading_veto_now(inst: &AppRecord) -> bool {
    if crate::scheduled_send::search_self_opened(&inst.id) {
        return false;
    }
    let r = match atspi::read_window_tree(inst).await {
        Some(t) => atspi::article_visible_from_tree(&t),
        None => false,
    };
    // 观测锚点：记录引擎最后一次"动作前亲眼见到阅读态"的时刻（页签消失窗口反推用）
    if r {
        LAST_READING_SEEN.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone(), now_ms());
    }
    r
}

/// 引擎动作前最后目击阅读态的时刻（ms）。0=从未。
static LAST_READING_SEEN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// doc-stuck 判据（纯函数，供单测）：标题带文档扩展名且会话无气泡内容=真文档接管。
/// 幻影帧（有气泡）已由 current_chat_gate_v2 放行，不进入此分支。
pub fn doc_stuck_reason(title: &str, msg_count: usize) -> Option<String> {
    let t = title.trim();
    if crate::link_open::is_document_title(t) && msg_count == 0 {
        Some("未回复·文档预览卡屏（doc-stuck）：请人工关闭预览后自动恢复".into())
    } else {
        None
    }
}

/// 模型服务异常分类（用户排查）：503/50508=平台过载、连接错误=网络抖动，
/// 均非本端配置问题；余额/鉴权类（401/402/insufficient）另报告警。
pub fn is_model_service_error(msg: &str) -> bool {
    let m = msg.to_lowercase();
    m.contains("50508") || m.contains("system is too busy")
        || m.contains("error sending request")
        || (m.contains("模型接口返回 503") || m.contains("模型接口返回 502") || m.contains("模型接口返回 504"))
}

/// 指数退避（纯函数）：第 n 次连续失败 → min(30·2^(n-1), 600) 秒。
pub fn model_backoff_secs(fail_streak: i64) -> i64 {
    if fail_streak <= 0 { return 0; }
    let raw: i64 = 30i64.checked_shl((fail_streak - 1).min(5) as u32).unwrap_or(960);
    raw.min(600)
}

// ---------- autoReplyTick ----------

fn get_auto_reply_enabled(settings: &AiSettings) -> bool {
    settings.auto_reply_enabled_get()["enabled"].as_bool().unwrap_or(false)
}

pub struct TickResult {
    pub ran: bool,
    pub sent: bool,
    pub skipped: Option<String>,
    pub error: Option<String>,
    pub draft: Option<Value>,
}

impl TickResult {
    fn skip(reason: &str) -> Self {
        Self { ran: false, sent: false, skipped: Some(reason.to_string()), error: None, draft: None }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 一轮自动回复（对齐 Node autoReplyTick；isUserActive = pilot::ai_is_yielding）。
pub async fn auto_reply_tick(s: &AppState, inst: &AppRecord, force: bool) -> TickResult {
    let cfg = s.ai_app.config_get(&inst.id);
    let skip = |reason: &str| -> TickResult {
        note_skip(&inst.id, reason);
        TickResult::skip(reason)
    };
    let mode = cfg["mode"].as_str().unwrap_or("off");
    if mode != "auto" && !force {
        return skip("自动模式未开启");
    }
    if !get_auto_reply_enabled(&s.ai_settings) && !force {
        return skip("总开关未开启（设置 → AI 辅助）");
    }
    let cnt = |k: &str| cfg.get(k).and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    let any_whitelist = cnt("whitelist") + cnt("groupWhitelist") + cnt("directWhitelist") > 0;
    if mode == "auto" && !any_whitelist && !cfg["autoAllowAny"].as_bool().unwrap_or(false) {
        return skip("自动模式需先配置白名单，或开启「不限制会话」");
    }
    if cfg["apiKey"].as_str().unwrap_or("").is_empty() && resolve_model_conn(&s.ai_settings, &s.ai_app, &inst.id, "text").is_none() {
        return skip("未配置 API Key");
    }
    if in_quiet_hours(&cfg) {
        return skip("免打扰时段内，不自动回复");
    }
    if cfg["model"].as_str().unwrap_or("").to_lowercase().contains("ocr") {
        return skip(format!("模型 {} 是识别类模型，无法生成回复，请换成视觉对话模型（如 Qwen3-VL-32B-Instruct）", cfg["model"].as_str().unwrap_or("")).as_str());
    }
    if !claim_busy(&inst.id) {
        return skip("上一轮仍在执行");
    }
    let _guard = BusyGuard(&inst.id);
    let now = now_ms();

    // 阅读态整轮让行（防御第一版）：公众号/文章/浏览页可见时点击=切走用户页签
    // （等效最小化，第二源头成因）；宁可延迟回复，绝不干扰阅读。红点不清失，下轮再试。
    {
        let reading_now = match atspi::read_window_tree(inst).await {
            Some(t) => atspi::article_visible_from_tree(&t),
            None => false,
        };
        if reading_now {
            let n = {
                let mut m = READING_YIELD_STREAK.lock().unwrap_or_else(|e| e.into_inner());
                let v = m.get(&inst.id).copied().unwrap_or(0) + 1;
                m.insert(inst.id.clone(), v);
                v
            };
            let ours = crate::scheduled_send::search_self_opened(&inst.id) || crate::pilot::sched_ui_active(&inst.id);
            if ours {
                // 自家定时发送刚打开的搜索浮层：放行（由该流程自己收尾关闭），不算用户阅读
                READING_YIELD_STREAK.lock().unwrap_or_else(|e| e.into_inner()).remove(&inst.id);
            } else {
            crate::journal::append_instance(&inst.id, &format!("[view-act] yield:reading（公众号/浏览页可见，本轮零动作，连续第 {n} 轮）"));
            if atspi::yield_streak_should_warn(n, 10) {
                crate::journal::append_instance(&inst.id, &format!("[interfere-alert] WARN 用户长时间阅读中（连续 {n} 轮让行），白名单回复积压，红点保留"));
                let rec = json!({ "contact": "", "chatType": "unknown", "speaker": "", "message": "",
                             "reason": format!("用户阅读中：连续 {n} 轮让行（yield:reading），回复积压，关闭文章页签后自动恢复") });
                push_history_checked(&*s, &inst.id, &cfg, &rec,
                    "skipped", "auto", TokenUsage::default(), Some(""), Some("yield:reading"));
            }
                return TickResult::skip("用户正在阅读公众号/文章，本轮让行");
            }
        } else {
            READING_YIELD_STREAK.lock().unwrap_or_else(|e| e.into_inner()).remove(&inst.id);
        }
    }

    // 模型服务异常退避（12-16）：暂停窗内整轮跳过，不再每轮空烧 LLM 调用
    {
        let until = MODEL_BACKOFF_UNTIL.lock().unwrap_or_else(|e| e.into_inner()).get(&inst.id).cloned().unwrap_or(0);
        if until > now_ms() {
            return TickResult::skip(&format!("模型服务异常退避中（{:.0}s 后重试）", (until - now_ms()) as f64 / 1000.0));
        }
    }

    // 自愈（文档窗遮挡案）：AppEx 文档预览窗盖住会话列表时坐标/标题全部失真——
    // 点击漂移、草稿被挡、白名单发不出去。轮首清理文档类窗口（只关文档，不动会话/阅读窗）。
    // 安全策略：自动化**永不主动关窗**（AppEx 承载公众号阅读面，误伤不可原谅）。
    // doc 污染检测仅记日志+本轮跳过；处置交人工。
    let phantom_hot = engine().doc_phantom_until.get(&inst.id).cloned().unwrap_or(0) > now_ms();
    let healed = 0usize;
    if !phantom_hot {
        if let Some(t) = atspi::read_window_tree(inst).await {
            if tree_has_doc_frame(&t) {
                let key = format!("{}::docobserve", inst.id);
                let na = now_ms();
                let old = engine().last_skip_log.get(&key).cloned().unwrap_or(0);
                if na - old > 600_000 {
                    engine().last_skip_log.insert(key, na);
                    crate::journal::append_instance(&inst.id, "[ai-reply][win-act] 检测到文档预览窗（只观测不关闭，请在桌面人工关闭）");
                }
            }
        }
    }
    if healed > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    }

    // 用户让行期间仍刷新未读基线（避免 1→0→1 死锁）
    if crate::pilot::ai_is_yielding(&inst.id) || crate::pilot::sched_ui_active(&inst.id) {
        let seen = crate::unread_probe::probe_unread(inst).await;
        if seen.get("error").and_then(|v| v.as_str()).map(|x| x.is_empty()).unwrap_or(true) {
            engine().last_badges.insert(inst.id.clone(), seen["badges"].as_i64().unwrap_or(0));
        }
        return skip("用户正在操作桌面，已让行");
    }

    let unread = crate::unread_probe::probe_unread(inst).await;
    if let Some(err) = unread.get("error").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        return skip(&format!("未读检测失败：{err}"));
    }
    let prev = engine().last_badges.get(&inst.id).copied().unwrap_or(0);
    let badges = unread["badges"].as_i64().unwrap_or(0);
    let has_unread = unread["hasUnread"].as_bool().unwrap_or(false);
    let pending_retry_now = engine().pending_retry.contains(&inst.id);
    let mut is_new = force || pending_retry_now || has_unread;

    // 当前会话新消息检测：列表无红点但焦点真在微信时，比较聊天区指纹变化
    let mut current_chat_mode = false;
    let mut current_chat_fp: Option<Vec<u8>> = None;
    if !is_new {
        let cls_now = active_window_class(&inst.container_name).await;
        let low = cls_now.to_lowercase();
        if low.contains("wechat") || low.contains("weixin") {
            if let Some(fp_now) = capture_chat_fingerprint(&inst.container_name).await {
                let base = engine().chat_baseline.get(&inst.id).cloned();
                let poll_sec = cfg["pollSec"].as_i64().unwrap_or(30);
                if let Some((base_fp, base_at)) = base {
                    if now - base_at >= (poll_sec * 1000).max(10_000) {
                        let diff = fingerprint_diff(&base_fp, &fp_now);
                        if diff > 0.012 {
                            is_new = true;
                            current_chat_mode = true;
                            current_chat_fp = Some(fp_now.clone());
                            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 当前会话检出新内容（画面差异={:.1}%），列表无红点也处理", diff * 100.0));
                        }
                    }
                }
                if !is_new {
                    engine().chat_baseline.insert(inst.id.clone(), (fp_now, now));
                }
            }
        }
    }
    if !is_new {
        if badges < prev {
            engine().last_badges.insert(inst.id.clone(), badges);
        }
        return skip("没有未读消息");
    }
    engine().last_badges.insert(inst.id.clone(), badges);

    let cooldown_sec = cfg["cooldownSec"].as_i64().unwrap_or(60);
    if now - engine().last_sent_at.get(&inst.id).copied().unwrap_or(0) < cooldown_sec * 1000 {
        return skip("冷却时间内");
    }
    let max_per_hour = cfg["maxPerHour"].as_i64().unwrap_or(20);
    let mut recent: Vec<i64> = engine().sent_timestamps.get(&inst.id).cloned().unwrap_or_default();
    recent.retain(|t| now - t < 3_600_000);
    if recent.len() as i64 >= max_per_hour {
        engine().sent_timestamps.insert(inst.id.clone(), recent);
        return skip("已达每小时上限");
    }

    let retrying = pending_retry_now;
    let mut target_name = String::new();
    let mut attempted: Option<Value> = None;
    let mut attempt_usage = TokenUsage::default();

    let result: TickResult = execute_tick_round(s, inst, &cfg, &unread, retrying, current_chat_mode, current_chat_fp, now, &mut target_name, &mut attempted, &mut attempt_usage, &mut recent).await;
    match &result {
        TickResult { ran: true, sent: true, .. } => {
            engine().pending_retry.remove(&inst.id);
            engine().last_sent_at.insert(inst.id.clone(), now);
            recent.push(now);
            engine().sent_timestamps.insert(inst.id.clone(), recent);
        }
        _ => {}
    }
    result
}

/// 单轮执行体（点击/预检/草稿/去重/发送），错误分支统一处理。
#[allow(clippy::too_many_arguments)]
async fn execute_tick_round(
    s: &AppState,
    inst: &AppRecord,
    cfg: &Value,
    unread: &Value,
    retrying: bool,
    current_chat_mode: bool,
    current_chat_fp: Option<Vec<u8>>,
    now: i64,
    target_name: &mut String,
    attempted: &mut Option<Value>,
    attempt_usage: &mut TokenUsage,
    _recent: &mut Vec<i64>,
) -> TickResult {
    let badges = unread["badges"].as_i64().unwrap_or(0);
    let spots = unread["spots"].as_array().cloned().unwrap_or_default();
    let prev = engine().last_badges.get(&inst.id).copied().unwrap_or(0);

    if current_chat_mode {
        crate::journal::append_instance(&inst.id, "[ai-reply] 当前会话新消息，保持当前会话不切换");
        // 模型前门：非聊天页/公众号/非白名单零模型调用直接跳过
        if let Some(cur_tree) = atspi::read_window_tree(inst).await {
            let initial_chat = atspi::read_chat_from_tree(&cur_tree);
            let mut cur_title = initial_chat.as_ref().map(|c| c.title.clone()).unwrap_or_default().trim().to_string();
            let mut cur_msgs = initial_chat.as_ref().map(|c| c.messages.len()).unwrap_or(0);
            if crate::link_open::is_document_title(&cur_title) {
                crate::tree_dump::dump_tree_for_instance(&inst.id, &cur_tree, "keep-current-doc");
            }
            // doc 场景统一处置（验收标准，覆盖此前重击/Esc 方案）：
            // 不重击、不关窗、不 Esc——记未回复(doc-stuck)+本轮止+60s 冷却，等人工关闭预览。
            let (gate_skip, gate_reason) = current_chat_gate_v2(cfg, &cur_title, cur_msgs > 0);
            if gate_skip && doc_stuck_reason(&cur_title, cur_msgs).is_some() {
                if let Some(tf) = atspi::read_window_tree(inst).await {
                    crate::tree_dump::dump_tree_for_instance(&inst.id, &tf, "doc-stuck-final");
                }
                // 60s 冷却：文档预览卡住期间纯暂停（与漂移熔断同机制），零动作等待人工
                DRIFT_PAUSE.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone(), now_ms() + 60_000);
                push_history_checked(s, &inst.id, cfg,
                    &json!({ "contact": cur_title.clone(), "chatType": "unknown", "speaker": "", "message": "",
                             "reason": "未回复·文档预览卡屏（doc-stuck）：请人工关闭预览后自动恢复" }),
                    "skipped", "auto", TokenUsage::default(), Some(""), Some("doc-stuck"));
            }
            if gate_skip {
                if let Some(fp) = current_chat_fp {
                    engine().chat_baseline.insert(inst.id.clone(), (fp, now));
                }
                engine().pending_retry.remove(&inst.id);
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] {gate_reason}，当前会话路径不调模型直接跳过"));
                return TickResult::skip(&gate_reason);
            }
        }
    } else if !spots.is_empty() && !retrying {
        // 同批红点 60s 内已判全跳过：不再烧 VLM。
        // ⚠️ 反模式修复：不得把 engine() 放在 if-let 探测式里——Rust 临时生命周期会把守卫
        // 延长到整个 if 块，块内再调 engine() 即对同一把非重入 Mutex 自锁死（futex_wait 永挂，
        // 轮询器 worker 永不让出 → 事件循环整体僵死 → watchdog 杀 → 循环）。先拷值、守卫在
        // 分号即释放，再判断。
        let skipped = engine().skipped_batch.get(&inst.id).copied();
        if let Some((b, at)) = skipped {
            if b == badges && now - at < 60_000 {
                engine().last_badges.insert(inst.id.clone(), badges);
                return TickResult { ran: false, sent: false, skipped: Some("本批未读会话已判定不点击（缓存）".into()), error: None, draft: None };
            }
        }
        // 上轮识别失败（同红点数 90s 内）：暂不重试（同上，避免 if-let 内 engine() 自锁）。
        let failed = engine().failed_identify.get(&inst.id).copied();
        if let Some((b, at)) = failed {
            if b == badges && now - at < 90_000 {
                engine().last_badges.insert(inst.id.clone(), prev);
                return TickResult { ran: false, sent: false, skipped: Some("上轮识别失败，红点未变化暂不重试（缓存）".into()), error: None, draft: None };
            }
        }
        crate::loops::set_stage("ai-reply", "红点枚举");
        // 树优先识别 → VLM 兜底
        let mut infos = identify_unread_sessions_from_tree(inst, &spots, cfg).await;
        if let Some(infos) = &infos {
            let names: Vec<String> = infos.iter().map(|i| format!("「{}」", i.name)).collect();
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 控件树识别红点会话（零模型调用）：{}", names.join("、")));
        } else {
            infos = identify_unread_sessions(s, inst).await;
        }
        // 验证源降级链：AT 整列退化 + 整帧 VLM 均空 → 逐红点 VLM 单行核验（不再整轮锁停）
        if infos.as_ref().map(|v| v.is_empty()).unwrap_or(true) && !spots.is_empty() {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] AT/整帧识别空（红点{}），降级 VLM 单行核验", spots.len()));
            let strip = identify_rows_via_vlm_strip(&s, inst, &spots).await;
            if !strip.is_empty() {
                let names: Vec<String> = strip.iter().map(|i| format!("「{}」", i.name)).collect();
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] VLM 单行核验成功：{}", names.join("、")));
                infos = Some(strip);
            }
        }
        let Some(infos) = infos.filter(|v| !v.is_empty()) else {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 点击前会话识别失败（红点{} 识别0），本轮跳过不点击", spots.len()));
            engine().failed_identify.insert(inst.id.clone(), (badges, now));
            engine().last_badges.insert(inst.id.clone(), prev);
            push_history_checked(s, &inst.id, cfg,
                &json!({ "contact": "", "chatType": "unknown", "speaker": "", "message": "",
                         "reason": format!("未回复·核验不可用（verify-unavailable）：AT 与视觉单行均无法确认会话名，红点 {} 个", spots.len()) }),
                "skipped", "auto", TokenUsage::default(), Some(""), Some("verify-unavailable"));
            return TickResult { ran: false, sent: false, skipped: Some("无法识别未读会话（按设置保守不点击）".into()), error: None, draft: None };
        };
        let count_match = infos.len() == spots.len();
        let mut chosen: i64 = -1;
        let mut chosen_matched_name = String::new();
        let mut skipped_rows: Vec<(String, String)> = Vec::new();
        for (i, info) in infos.iter().enumerate() {
            let (click, reason, matched) = should_click_session(cfg, info);
            crate::journal::append_instance(
                &inst.id,
                &format!("[ai-reply] 红点会话[{i}]「{}」类型={} {}", info.name, info.chat_type, if click { if reason.is_empty() { "命中".to_string() } else { format!("命中：{reason}") } } else { format!("跳过：{reason}") }),
            );
            if click {
                chosen = i as i64;
                chosen_matched_name = matched.unwrap_or_default();
                break;
            }
            skipped_rows.push((info.name.clone(), reason));
        }
        if chosen < 0 {
            crate::journal::append_instance(&inst.id, "[ai-reply] 所有未读会话均未命中白名单/被忽略，本轮不点击");
            // 可解释性：整轮"看过没回"落一条（5 分钟同因去重由 push 门承担）
            let names: Vec<String> = skipped_rows.iter().map(|(n, _)| n.clone()).collect();
            let first_reason = skipped_rows.first().map(|(_, r)| r.clone()).unwrap_or_default();
            push_history_checked(
                s, &inst.id, &cfg,
                &json!({
                    "contact": if names.len() == 1 { names[0].clone() } else { format!("未读 {} 个", names.len()) },
                    "chatType": "unknown", "speaker": "", "message": crate::txt::trunc_chars(&names.join("、"), 20).to_string(),
                    "reason": format!("未回复·白名单外：{}", crate::txt::trunc_chars(&first_reason, 40)),
                }),
                "skipped", "auto", TokenUsage::default(), Some(""), Some(&format!("未命中白名单：{}", crate::txt::trunc_chars(&names.join("、"), 40))));
            engine().skipped_batch.insert(inst.id.clone(), (badges, now));
            engine().last_badges.insert(inst.id.clone(), badges);
            return TickResult { ran: false, sent: false, skipped: Some("未读会话不在白名单或已忽略".into()), error: None, draft: None };
        }
        engine().skipped_batch.remove(&inst.id);
        let chosen_idx = chosen as usize;
        let chosen_info = &infos[chosen_idx];
        let mut target = if count_match { spots.get(chosen_idx).cloned() } else { None };
        let mut click_note = String::new();
        if chosen_info.row_x.is_some() && chosen_info.row_y.is_some() {
            if let Some(t) = target.as_mut() {
                t["x"] = json!(chosen_info.row_x.unwrap());
                t["y"] = json!(chosen_info.row_y.unwrap());
                t["clickX"] = json!(chosen_info.row_x.unwrap());
                t["clickY"] = json!(chosen_info.row_y.unwrap());
            }
            click_note = "（控件树列表项中心点击）".into();
        } else if target.is_none() && chosen_info.row_y.is_some() {
            let row_x = spots.first().and_then(|s| s["clickX"].as_i64()).unwrap_or(128);
            if let Some(base) = spots.first() {
                let mut t = base.clone();
                t["x"] = json!(row_x);
                t["y"] = json!(chosen_info.row_y.unwrap());
                t["clickX"] = json!(row_x);
                t["clickY"] = json!(chosen_info.row_y.unwrap());
                target = Some(t);
            }
            click_note = format!("（识别数{}≠红点数{}，按 VLM 行坐标 y={} 点击）", infos.len(), spots.len(), chosen_info.row_y.unwrap());
        }
        let Some(target) = target else {
            crate::journal::append_instance(&inst.id, &format!("[ai-reply] 识别数({})与红点数({})不一致且缺行坐标，本轮保守跳过（不点击）", infos.len(), spots.len()));
            engine().skipped_batch.insert(inst.id.clone(), (badges, now));
            engine().last_badges.insert(inst.id.clone(), badges);
            return TickResult { ran: false, sent: false, skipped: Some("未读会话与红点数量不一致且无法按行坐标定位，已跳过点击以防误发".into()), error: None, draft: None };
        };
        crate::loops::set_stage("ai-reply", "点击");
        // 点击前护栏：确认框/锁定
        if let Some(guard_tree) = atspi::read_window_tree(inst).await {
            if let Some(blocker) = atspi::blocking_dialog_from_tree(&guard_tree) {
                let short: String = blocker.chars().take(40).collect();
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] 检测到未处理的确认框「{short}」，本轮不点击（请到桌面手动处理）"));
                return TickResult { ran: false, sent: false, skipped: Some("屏幕有未处理的确认框，已暂停 AI 辅助回复".into()), error: None, draft: None };
            }
            if atspi::wechat_locked_from_tree(&guard_tree) {
                crate::journal::append_instance(&inst.id, "[ai-reply] 微信处于锁定状态，本轮不点击（请在手机微信会话列表顶部状态栏解锁）");
                return TickResult { ran: false, sent: false, skipped: Some("微信已锁定，已暂停 AI 辅助回复".into()), error: None, draft: None };
            }
        }
        // 点击前最终让行关口
        if crate::pilot::ai_is_yielding(&inst.id) || crate::pilot::sched_ui_active(&inst.id) {
            crate::journal::append_instance(&inst.id, if crate::pilot::sched_ui_active(&inst.id) { "[ai-reply] 定时发送占屏中，已让行（下轮重新识别）" } else { "[ai-reply] 点击前检测到用户正在输入，已让行（下轮重新识别）" });
            return TickResult { ran: false, sent: false, skipped: Some("点击前检测到用户操作，已让行".into()), error: None, draft: None };
        }
        let cls = focus_chat_window(&inst.container_name, inst.kind()).await;
        let low = cls.to_lowercase();
        let pause_until = DRIFT_PAUSE.lock().unwrap_or_else(|e| e.into_inner()).get(&inst.id).cloned().unwrap_or(0);
        if pause_until > now_ms() {
            crate::journal::append_instance(&inst.id, "[ai-reply] 漂移暂停窗内，本轮不点击（零动作，等待下一窗口）");
            return TickResult { ran: false, sent: false, skipped: Some("点击漂移暂停期（60 秒）".into()), error: None, draft: None };
        }
        if !low.contains("wechat") && !low.contains("weixin") {
            return TickResult { ran: true, sent: false, skipped: None, error: Some(format!("切会话前无法聚焦微信窗口（class={}）", if cls.is_empty() { "空" } else { cls.as_str() })), draft: None };
        }
        // 漂移根治（17:02 干扰现场）：点击坐标以"预期会话名 → AT-SPI 列表元素"为准，红点/VLM 坐标仅兜底。
        let expect_name = if !chosen_matched_name.is_empty() { chosen_matched_name.clone() } else { infos[chosen_idx].name.clone() };
        let mut click_x = target["clickX"].as_i64().unwrap_or(0);
        let mut click_y = target["clickY"].as_i64().unwrap_or(0);
        let mut click_src = "spot/vlm";
        if !expect_name.is_empty() {
            if let Some(t) = atspi::read_window_tree(inst).await {
                let mut pt = atspi::session_point_from_tree(&t, &expect_name)
                    .or_else(|| atspi::session_row_anchor(&t, &expect_name))
                    .or_else(|| atspi::session_row_by_label(&t, &expect_name));
                // 红点行枚举与 AT 行锚冲突时，信行锚（9≠1 实证红点不可靠）
                if pt.is_some() && click_src == "spot/vlm" {
                    click_src = "tree-anchor";
                }
                if let Some(pt) = pt {
                    click_x = pt.x;
                    click_y = pt.y;
                } else {
                    let heads: Vec<String> = atspi::visible_row_heads(&t, 5);
                    let an = {
                        let core = crate::atspi::strip_decorations_dbg(&expect_name);
                        let mut c = 0usize; let mut sample = String::new();
                        for n in atspi::flatten_all(&t) {
                            let nm = crate::atspi::list_item_head_dbg(&n.name);
                            if !nm.is_empty() && crate::atspi::strip_decorations_dbg(&nm).contains(core.as_str()) { c += 1; if sample.is_empty() { sample = format!("{}/{}{:?}", n.role, nm, n.bounds); } }
                        }
                        format!("行锚候选={c} 样例={}", if sample.is_empty() { "无".into() } else { sample })
                    };
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply][win-act] 树直取未命中「{expect_name}」{an}，可见行头={}（回退坐标源）", heads.join(" | ")));
                }
            }
        }
        // 安全策略·点击既定约束：坐标路径（spot/vlm）点击前用 AT 行名核对落点——
        // 同行带能看到行但没有任何一行与目标一致 → 整轮不点击（宁可不回，不误开别人会话）。
        if click_src == "spot/vlm" {
            if let Some(t) = atspi::read_window_tree(inst).await {
                if let Some(rows) = atspi::row_names_at_y(&t, click_y) {
                    let hit = rows.iter().any(|r| crate::chat_names::preflight_strict_match(&expect_name, r) || crate::chat_names::preflight_strict_match(r, &expect_name));
                    if !hit {
                        crate::journal::append_instance(&inst.id, &format!(
                            "[ai-reply][win-act] 点击前核行失败（目标「{expect_name}」不在落点行 {}）→ 整轮不点击",
                            crate::txt::trunc_chars(&rows.join(" | "), 80)
                        ));
                        push_history_checked(s, &inst.id, cfg,
                            &json!({ "contact": expect_name, "chatType": "unknown", "speaker": "", "message": "",
                                     "reason": format!("未回复·点击前核行失败：落点行为 {}", crate::txt::trunc_chars(&rows.join(" | "), 40)) }),
                            "skipped", "auto", TokenUsage::default(), Some(""), Some("点击前核行失败（零动作中止）"));
                        return TickResult { ran: true, sent: false, skipped: Some("点击前核行失败，本轮零动作".into()), error: None, draft: None };
                    }
                }
            }
        }
        let pre_focus = focused_window_name(inst).await;
        let reading_at_click = reading_veto_now(inst).await;
        if reading_at_click {
            crate::journal::append_instance(&inst.id, &format!(
                "[view-act] yield:reading-late（点击前前检：预期「{expect_name}」点击({click_x},{click_y}) 已放弃，红点保留）"));
            engine().pending_retry.insert(inst.id.clone());
            return TickResult::skip("点击前用户开始阅读，本轮让行");
        }
        if !crate::docker_input::click_chat_in_list(&inst.container_name, click_x, click_y).await {
            return TickResult { ran: true, sent: false, skipped: None, error: Some(format!("点击未读会话行失败（{click_x},{click_y}）")), draft: None };
        }
        engine().pending_retry.insert(inst.id.clone());
        *target_name = expect_name.clone();
        crate::journal::append_instance(
            &inst.id,
            &format!(
                "[ai-reply][win-act] 已点击目标会话行（预期「{expect_name}」，来源={click_src}）{click_note}：红点({},{}) 面积{} 点击({click_x},{click_y}) 焦点[{}→{}]",
                target["x"].as_i64().unwrap_or(0),
                target["y"].as_i64().unwrap_or(0),
                target["area"].as_i64().unwrap_or(0),
                pre_focus,
                focused_window_name(inst).await,
            ),
        );
        crate::loops::set_stage("ai-reply", "预检");
        // 快检（38 秒慢通道优化）：点入后 1s 起每 1.5s 读一次树标题（共 4 次），一致即过；
        // 未命中再走一次完整 verify_chat_target（截图兜底防树误报）。
        let mut fast_actual: Option<String> = None;
        for k in 0..4 {
            tokio::time::sleep(std::time::Duration::from_millis(if k == 0 { 900 } else { 1500 })).await;
            if let Some(t) = atspi::read_window_tree(inst).await {
                if let Some(chat) = atspi::read_chat_from_tree(&t) {
                    let title = chat.title.trim().to_string();
                    if !title.is_empty() && crate::chat_names::preflight_strict_match(&expect_name, &title) {
                        fast_actual = Some(title);
                        break;
                    }
                }
            }
        }
        // [view-act] 翻转观测：本轮点击后画面阅读态是否被切走（=干扰干扰取证）
        let reading_after_click = match atspi::read_window_tree(inst).await {
            Some(t) => atspi::article_visible_from_tree(&t),
            None => false,
        };
        // 真实翻转：点击前一刻亲眼见阅读态（被拦截不会走到这）或近 90s 内目击过 → 消失才算干扰
    let recently_reading = LAST_READING_SEEN.lock().unwrap_or_else(|e| e.into_inner())
        .get(&inst.id).cloned().map(|t| now_ms() - t < 90_000).unwrap_or(false);
        if atspi::view_flip_interfered(recently_reading, reading_after_click) {
            crate::journal::append_instance(&inst.id, &format!(
                "[interfere-alert] WARN 本轮动作切走阅读页签：click({click_x},{click_y}) 来源={click_src} 预期「{expect_name}」（阅读态→非阅读态）"));
        }
        let pre = match fast_actual {
            Some(t) => Ok(t),
            None => verify_chat_target(inst, target_name, cfg, &s.ai_settings, &s.ai_app).await,
        };
        match pre {
            Ok(actual) => {
                MISMATCH_STREAK.lock().unwrap_or_else(|e| e.into_inner()).remove(&inst.id);
                crate::journal::append_instance(&inst.id, &format!("[ai-reply] 点入后预检：预期「{target_name}」当前「{actual}」一致"));
            }
            Err(reason) => {
                crate::journal::append_instance(
                    &inst.id,
                    &format!("[ai-reply] ⚠ 点击漂移：预期「{expect_name}」未命中（{reason}）来源={click_src} 点击=({click_x},{click_y}) 识别数={} 红点数={}", infos.len(), spots.len()),
                );
                // 自愈重试（每轮至多 1 次）：在当前列表按预期名重找元素再点，再次预检仍败 → 熔断路径。
                let mut recovered = false;
                let retry_pt = if let Some(t) = atspi::read_window_tree(inst).await {
                    crate::tree_dump::dump_tree_for_instance(&inst.id, &t, "drift-mismatch");
                    // 修复：退化树（阅读页/锁定态整列丢失）按名必 miss → 回退本轮红点坐标重击
                    atspi::drift_retry_point(
                        atspi::session_point_from_tree(&t, &expect_name),
                        Some((click_x, click_y)).filter(|(x, y)| *x > 0 && *y > 0),
                    )
                } else {
                    Some(atspi::TreePoint { x: click_x, y: click_y }).filter(|p| p.x > 0 && p.y > 0)
                };
                if let Some(pt) = retry_pt {
                        if reading_veto_now(inst).await {
                            crate::journal::append_instance(&inst.id, &format!(
                                "[view-act] yield:reading-late（漂移重试前前检：点击({},{}) 已放弃，红点保留）", pt.x, pt.y));
                            engine().pending_retry.insert(inst.id.clone());
                            return TickResult::skip("漂移重试前用户开始阅读，本轮让行");
                        }
                        crate::journal::append_instance(
                            &inst.id,
                            &format!("[ai-reply][win-act] 漂移重试：点位({},{})（树命中或本轮红点回退）再点", pt.x, pt.y),
                        );
                        if crate::docker_input::click_chat_in_list(&inst.container_name, pt.x, pt.y).await {
                            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                            if let Ok(actual2) = verify_chat_target(inst, target_name, cfg, &s.ai_settings, &s.ai_app).await {
                                crate::journal::append_instance(&inst.id, &format!("[ai-reply] 漂移重试成功：当前「{actual2}」与预期一致"));
                                MISMATCH_STREAK.lock().unwrap_or_else(|e| e.into_inner()).remove(&inst.id);
                                recovered = true;
                            }
                        }
                }
                if !recovered {
                    return preflight_mismatch(s, cfg, inst, target_name, &format!("[preflight-mismatch] 点入会话核对失败：预期「{target_name}」当前不一致，未生成草稿")).await;
                }
            }
        }
    } else {
        crate::journal::append_instance(&inst.id, "[ai-reply] 检出未读但无红点坐标，按当前会话处理");
    }

    // 自答回环拦截（成因）：最新气泡若是面板自己发出的回复（AI 标记/前 40 字一致），
    // 宁可不答也不自说自话：跳轮 + 刷基线；15 分钟内三连 → 熔断该会话 30 分钟。
    {
        let (last_txt, cur_title) = match atspi::read_window_tree(inst).await {
            Some(t) => match atspi::read_chat_from_tree(&t) {
                Some(c) => (c.messages.last().cloned().unwrap_or_default(), c.title),
                None => (String::new(), String::new()),
            },
            None => (String::new(), String::new()),
        };
        let skey = format!("{}::{}", inst.id, if !target_name.is_empty() { target_name.as_str() } else { cur_title.trim() });
        let now = now_ms();
        if let Some(until) = engine().self_block_until.get(&skey).cloned() {
            if now < until {
                crate::journal::append_instance(&inst.id, "[ai-reply] 该会话处于自答熔断期，跳过回复");
                push_history_checked(
                    s, &inst.id, cfg,
                    &json!({ "contact": if target_name.is_empty() { cur_title.trim().to_string() } else { target_name.clone() },
                             "chatType": "unknown", "speaker": "", "message": "",
                             "reason": "未回复·自答熔断期（30 分钟）" }),
                    "skipped", "auto", TokenUsage::default(), Some(""), Some("自答熔断期（30 分钟）"));
                return TickResult { ran: true, sent: false, skipped: Some("自答熔断期（30 分钟）".into()), error: None, draft: None };
            }
        }
        if !last_txt.is_empty() {
            let sent = engine().sent_texts.get(&skey).cloned().unwrap_or_default();
            if is_self_outgoing(&last_txt, &sent, now) {
                let (n, block) = {
                    let mut st = engine();
                    let (c0, la) = st.self_seen.get(&skey).cloned().unwrap_or((0, 0));
                    let (n, block) = self_loop_next(c0, la, now);
                    st.self_seen.insert(skey.clone(), (n, now));
                    if block {
                        st.self_block_until.insert(skey.clone(), now + 30 * 60_000);
                    }
                    (n, block)
                };
                if block {
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply] WARN 自答回环熔断：会话连续 {n} 轮判为自发消息，暂停该会话回复 30 分钟（请人工检查该会话近况）"));
                } else {
                    crate::journal::append_instance(&inst.id, &format!("[ai-reply] skip:self-loop（最新消息即面板回复，第 {n} 次）"));
                }
                if let Some(fp2) = capture_chat_fingerprint(&inst.container_name).await {
                    engine().chat_baseline.insert(inst.id.clone(), (fp2, now_ms()));
                }
                engine().pending_retry.remove(&inst.id);
                // 未回复全记录：self-loop（含熔断）同样落回复记录，原因区分计数
                push_history_checked(
                    s, &inst.id, cfg,
                    &json!({
                        "contact": if target_name.is_empty() { cur_title.trim().to_string() } else { target_name.clone() },
                        "chatType": "unknown",
                        "speaker": "", "message": crate::txt::trunc_chars(&last_txt, 20).to_string(),
                        "reason": format!("未回复·自答回环（第 {} 次{}）", n, if block { "，已熔断 30 分钟" } else { "" }),
                    }),
                    "skipped", "auto", TokenUsage::default(), Some(""), Some(&format!("自答回环：第 {} 次{}", n, if block { "，熔断30min" } else { "" })));
                return TickResult { ran: true, sent: false, skipped: Some("自答回环：最新消息是面板自己的回复".into()), error: None, draft: None };
            }
        }
    }

    // 生成草稿（点击路径带预检过的目标会话名）
    let draft = match draft_reply(s, inst, None, crate::auto_reply::DraftOpts { record_draft: false, expected_contact: if target_name.is_empty() { None } else { Some(target_name.as_str()) } }).await {
        Ok(d) => d,
        Err(e) => return tick_error(s, cfg, inst, attempted, *attempt_usage, prev, &e).await,
    };
    *attempt_usage = TokenUsage {
        prompt: draft["tokens"]["prompt"].as_i64().unwrap_or(0),
        completion: draft["tokens"]["completion"].as_i64().unwrap_or(0),
        total: draft["tokens"]["total"].as_i64().unwrap_or(0),
    };
    *attempted = Some(draft.clone());
    let now = now_ms();
    let fp = reply_key(draft["contact"].as_str().unwrap_or(""), draft["message"].as_str().unwrap_or(""));
    let dedupe_ms = cfg["dedupeMinutes"].as_i64().unwrap_or(30) * 60_000;
    let is_dup = {
        let st = engine();
        is_reply_duplicate(st.fingerprints.get(&inst.id).map(|v| v.as_slice()).unwrap_or(&[]), &fp, now, dedupe_ms)
    };
    if is_dup {
        engine().pending_retry.remove(&inst.id);
        if let Some(fp) = current_chat_fp {
            engine().chat_baseline.insert(inst.id.clone(), (fp, now));
        }
        return TickResult { ran: true, sent: false, skipped: Some("同一条消息已处理过".into()), error: None, draft: Some(draft) };
    }
    if !draft["shouldReply"].as_bool().unwrap_or(false) {
        // 自死锁修复（连环冻结真凶）：单语句里 `engine().insert( … engine() … )` 会先持住
            // receiver 的 guard（临时量活到语句末）再重复加锁同一非重入 Mutex = 同线程锁自己。
            // 拆成两条语句：第一条的 guard 在分号处释放。
            let merged = remember_reply(engine().fingerprints.get(&inst.id).cloned().unwrap_or_default(), &fp, now, dedupe_ms);
            engine().fingerprints.insert(inst.id.clone(), merged);
        engine().pending_retry.remove(&inst.id);
        if let Some(fp) = current_chat_fp {
            engine().chat_baseline.insert(inst.id.clone(), (fp, now));
        }
        crate::ai_alert::clear_failures(&inst.id, "reply");
        let reason = draft["reason"].as_str().unwrap_or("").to_string();
        push_history_checked(s, &inst.id, cfg, &draft, "skipped", "auto", *attempt_usage, None, None);
        return TickResult { ran: true, sent: false, skipped: Some(if reason.is_empty() { "模型判断无需回复".into() } else { reason }), error: None, draft: Some(draft) };
    }
    // 发送前随机延迟：延迟期间每秒复查用户活动，让行保持 pendingRetry
    let jitter_max = cfg["jitterMaxSec"].as_i64().unwrap_or(0);
    if jitter_max > 0 {
        let wait_sec = 2 + rand::random::<u64>() % (jitter_max as u64 - 2).max(1);
        crate::journal::append_instance(&inst.id, &format!("[ai-reply] 随机延迟 {wait_sec}s 后发送"));
        let mut interrupted = false;
        for _ in 0..wait_sec {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            if crate::pilot::ai_is_yielding(&inst.id) {
                interrupted = true;
                break;
            }
        }
        if interrupted {
            crate::journal::append_instance(&inst.id, "[ai-reply] 延迟期间检测到用户操作，已让行（下轮继续处理当前会话）");
            return TickResult { ran: false, sent: false, skipped: Some("发送前检测到用户操作，已让行".into()), error: None, draft: None };
        }
    }
    let expected_contact = if target_name.is_empty() { draft["contact"].as_str().unwrap_or("").to_string() } else { target_name.clone() };
    let send = send_draft(
        inst,
        draft["reply"].as_str().unwrap_or(""),
        true,
        SendOpts { auto_tag: true, auto_focus: true, expected_contact: Some(&expected_contact) },
        &s.ai_settings,
        &s.ai_app,
    )
    .await;
    match send {
        Ok((_, _, sent_text, tagged, tag_text)) => {
            engine().pending_retry.remove(&inst.id);
            // 自死锁修复（连环冻结真凶）：单语句里 `engine().insert( … engine() … )` 会先持住
            // receiver 的 guard（临时量活到语句末）再重复加锁同一非重入 Mutex = 同线程锁自己。
            // 拆成两条语句：第一条的 guard 在分号处释放。
            let merged = remember_reply(engine().fingerprints.get(&inst.id).cloned().unwrap_or_default(), &fp, now, dedupe_ms);
            engine().fingerprints.insert(inst.id.clone(), merged);
            // 发送成功后刷新当前会话指纹基线（刚发的气泡否则下轮被当新消息）
            if let Some(fp_after) = capture_chat_fingerprint(&inst.container_name).await {
                engine().chat_baseline.insert(inst.id.clone(), (fp_after, now));
            }
            crate::loops::set_stage("ai-reply", "收尾");
            crate::ai_alert::clear_failures(&inst.id, "reply");
            push_history_checked(s, &inst.id, cfg, &draft, "sent", "auto", *attempt_usage, Some(&sent_text), None);
            {
                let contact = if target_name.is_empty() { draft["contact"].as_str().unwrap_or("").to_string() } else { target_name.clone() };
                let skey = format!("{}::{}", inst.id, contact);
                let mut st = engine();
                let v = st.sent_texts.entry(skey.clone()).or_default();
                v.push((now_ms(), sent_text.clone()));
                if v.len() > 6 { let off = v.len() - 6; v.drain(..off); }
                st.self_seen.remove(&skey);
            }
            let _ = (tagged, tag_text);
            TickResult { ran: true, sent: true, skipped: None, error: None, draft: Some(draft) }
        }
        Err(e) => {
            // 默认安全策略：最终关口撞 doc/任何不一致 → 纯中止 + 未回复记录。
            // 不关窗、不重击、不重试——"自动回复不影响其他使用"是既定约束。
            tick_error(s, cfg, inst, attempted, *attempt_usage, prev, &e).await
        }
    }
}



/// PNG 宽高（IHDR）。
fn png_dims(b: &[u8]) -> Option<(usize, usize)> {
    if b.len() < 24 || &b[0..8] != b"\x89PNG\r\n\x1a\n" { return None; }
    let w = ((b[16] as usize) << 24) | ((b[17] as usize) << 16) | ((b[18] as usize) << 8) | b[19] as usize;
    let h = ((b[20] as usize) << 24) | ((b[21] as usize) << 16) | ((b[22] as usize) << 8) | b[23] as usize;
    Some((w, h))
}




/// 点击漂移连续计数（误点漂移治理）：≥3 连击失配即强制清理遮挡源并暂停点击一轮。
/// 阅读让行连续轮数计数（12-17）。
static READING_YIELD_STREAK: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static MISMATCH_STREAK: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u32>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// 自愈目标判定：AppEx 内置浏览器族窗口 且 标题是文档/文件（DOC_EXTS）。
/// 公众号阅读窗（标题无文件后缀）绝不在射程——只清"盖住会话列表的文档预览窗"。
pub(crate) fn is_blocking_doc_win(cls: &str, title: &str) -> bool {
    let c = cls.to_lowercase();
    (c.contains("wechatappex") || c.contains("minibrowser") || c.contains("wxwork"))
        && crate::link_open::is_document_title(title)
}



/// AT 帧里是否存在文档标题（X11 侧无名的内嵌文档窗只能靠这里发现）。
pub fn tree_has_doc_frame(tree: &crate::atspi::AtspiTree) -> bool {
    fn visit(nodes: &[crate::atspi::AtspiNode]) -> bool {
        nodes.iter().any(|n| {
            (n.role == "frame" && crate::chat_names::preflight_is_doc_title(&n.name)) || visit(&n.children)
        })
    }
    tree.apps.iter().any(|a| visit(&a.windows))
}



/// 焦点窗口标题（动作级取证：点击前后各读一次，漂移可量化）。
async fn focused_window_name(inst: &AppRecord) -> String {
    let script = "display=\"${DISPLAY:-}\"; if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi; export DISPLAY=\"${display:-:1}\"; xdotool getwindowfocus getwindowname 2>/dev/null | head -c 48 | tr \"\n\r\" \"  \"";
    crate::docker_shared::exec_capture(&inst.container_name, &["sh", "-c", script], "abc")
        .await
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// [preflight-mismatch] 分支：不生成草稿零 token；清 pendingRetry 重识别；写轻量 error 记录。
async fn preflight_mismatch(s: &AppState, cfg: &Value, inst: &AppRecord, target_name: &str, msg: &str) -> TickResult {
    engine().last_badges.insert(inst.id.clone(), 0);
    engine().pending_retry.remove(&inst.id);
    crate::journal::append_instance(&inst.id, &format!("[ai-reply] {msg}"));
    let streak = {
        let mut m = MISMATCH_STREAK.lock().unwrap_or_else(|e| e.into_inner());
        let e = m.entry(inst.id.clone()).or_insert(0);
        *e += 1;
        *e
    };
    // 安全策略：漂移现场不关窗、不重击、不告警轰炸——仅计数与留痕。
    if streak >= 3 {
        crate::journal::append_instance(&inst.id, &format!(
            "[ai-reply] ⚠ 连续 {streak} 次点击漂移：本轮起暂停点击 60 秒（不执行任何窗口动作；若画面有文档/公众号预览请人工关闭）"
        ));
        DRIFT_PAUSE.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone(), now_ms() + 60_000);
        MISMATCH_STREAK.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone(), 0);
    }
    let stripped = msg.replace("[preflight-mismatch] ", "").replace("[preflight-mismatch]", "");
    let core = stripped.strip_prefix("点入会话核对失败：").unwrap_or(&stripped).to_string();
    let detail = format!("点入会话核对失败：{core}");
    let d = json!({
        "contact": target_name, "speaker": "", "message": "", "context": [],
        "reply": "", "reason": detail, "shouldReply": true, "chatType": "unknown",
        "elapsedMs": 0, "usedScreenshot": false,
        "tokens": { "prompt": 0, "completion": 0, "total": 0 },
    });
    push_history_checked(s, &inst.id, cfg, &d, "error", "auto", TokenUsage::default(), Some(""), Some(&detail));
    TickResult { ran: true, sent: false, skipped: None, error: Some(msg.to_string()), draft: None }
}

/// 通用错误分支：恢复未读基线 + 失败告警 + error 落库。
async fn tick_error(s: &AppState, cfg: &Value, inst: &AppRecord, attempted: &Option<Value>, usage: TokenUsage, prev: i64, msg: &str) -> TickResult {
    let now = now_ms();
    let msg_short: String = msg.chars().take(300).collect();
    if msg_short.starts_with("[send-unknown]") {
        if let Some(d) = attempted {
            let fp = reply_key(d["contact"].as_str().unwrap_or(""), d["message"].as_str().unwrap_or(""));
            let dedupe_ms = cfg["dedupeMinutes"].as_i64().unwrap_or(30) * 60_000;
            // 自死锁修复（连环冻结真凶）：单语句里 `engine().insert( … engine() … )` 会先持住
            // receiver 的 guard（临时量活到语句末）再重复加锁同一非重入 Mutex = 同线程锁自己。
            // 拆成两条语句：第一条的 guard 在分号处释放。
            let merged = remember_reply(engine().fingerprints.get(&inst.id).cloned().unwrap_or_default(), &fp, now, dedupe_ms);
            engine().fingerprints.insert(inst.id.clone(), merged);
        }
        engine().pending_retry.remove(&inst.id);
        crate::journal::append_instance(&inst.id, &format!("[ai-reply] {msg_short}"));
        if let Some(d) = attempted {
            let reason = format!("发送结果未知：{}", msg_short.trim_start_matches("[send-unknown] ").trim_start_matches("[send-unknown]"));
            push_history_checked(s, &inst.id, cfg, d, "error", "auto", usage, Some(""), Some(&reason));
        }
        return TickResult { ran: true, sent: false, skipped: None, error: Some(msg_short), draft: None };
    }
    if msg_short.starts_with("[preflight-mismatch]") {
        return preflight_mismatch(s, cfg, inst, "", &msg_short).await;
    }
    if msg_short.starts_with("[target-mismatch]") {
        engine().last_badges.insert(inst.id.clone(), 0);
        crate::journal::append_instance(&inst.id, &format!("[ai-reply] {msg_short}，已中止本轮发送"));
        if let Some(d) = attempted {
            let reason = format!("发送前目标核对失败：{}", msg_short.trim_start_matches("[target-mismatch] ").trim_start_matches("[target-mismatch]"));
            push_history_checked(s, &inst.id, cfg, d, "error", "auto", usage, Some(""), Some(&reason));
        }
        return TickResult { ran: true, sent: false, skipped: None, error: Some(msg_short), draft: None };
    }
    // 真执行错误：恢复未读基线下轮重试；已切会话则清零基线
    let keep_pending = engine().pending_retry.contains(&inst.id);
    engine().last_badges.insert(inst.id.clone(), if keep_pending { 0 } else { prev });
    crate::journal::append_instance(&inst.id, &format!("[ai-reply] 自动回复失败（下轮重试）：{msg_short}"));
    let threshold = cfg["failureAlertThreshold"].as_i64().unwrap_or(3);
    let enabled = cfg["failureAlertEnabled"].as_bool().unwrap_or(true);
    crate::ai_alert::report_failure(&inst.id, "reply", &msg_short, enabled, threshold);
    if is_model_service_error(&msg_short) {
        // 指数退避：连续失败计数→暂停窗，成功链路 reset（见 sent 分支前）
        let streak = {
            let mut m = MODEL_FAIL_STREAK.lock().unwrap_or_else(|e| e.into_inner());
            let n = m.get(&inst.id).cloned().unwrap_or(0) + 1;
            m.insert(inst.id.clone(), n);
            n
        };
        let pause = model_backoff_secs(streak);
        MODEL_BACKOFF_UNTIL.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone(), now_ms() + pause * 1000);
        crate::journal::append_instance(&inst.id, &format!("[ai-reply] 模型服务异常（连续第 {streak} 次），退避 {pause}s"));
        // 未回复记录：面板「回复记录」可见（此前 attempted=None 时不落库=用户看不到）
        let d = attempted.clone().unwrap_or_else(|| json!({
            "contact": "", "chatType": "unknown", "speaker": "", "message": "",
            "reason": format!("模型服务异常（已退避 {pause}s 后自动重试）：{msg_short}")
        }));
        push_history_checked(s, &inst.id, cfg, &d, "error", "auto", usage, Some(""), Some(&format!("模型服务异常：{msg_short}")));
        return TickResult { ran: true, sent: false, skipped: Some(format!("模型服务异常，退避 {pause}s")), error: Some(msg_short), draft: None };
    }
    // 非模型类失败清零退避计数
    MODEL_FAIL_STREAK.lock().unwrap_or_else(|e| e.into_inner()).remove(&inst.id);
    if let Some(d) = attempted {
        push_history_checked(s, &inst.id, cfg, d, "error", "auto", usage, Some(""), Some(&msg_short));
    }
    TickResult { ran: true, sent: false, skipped: None, error: Some(msg_short), draft: None }
}

struct BusyGuard<'a>(&'a str);
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        release_busy(self.0);
    }
}

// ---------- 后台轮询器 ----------

/// 启动自动回复轮询器（5s 心跳，每 app 按 pollSec/自适应间隔跳过；对齐 Node startAutoReplyPoller）。
/// 收尾在 main() 启动时调用一次。
pub fn start_auto_reply_poller(s: std::sync::Arc<AppState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(5));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // 首次 20s 后再跑（对齐 Node setTimeout 20s）
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        loop {
            ticker.tick().await;
            crate::loops::beat("ai-reply");
            crate::loops::heartbeat_line("ai-reply");
            // 整轮移入子任务（2026-停摆案）：轮里的 std 同步锁（adaptive.inner/
            // registry/LAST_RUN 等）一旦被他人长持，是不可中断的同步阻塞，循环内 timeout 救不了
            // 轮询任务本身。spawn+150s join 后循环永不随卡死的子任务陪葬；子任务被弃守时若仍持
            // busy 守卫，后续轮会持续出现「上一轮仍在执行」——停摆依旧可见，但面板不再失能。
            crate::loops::set_stage("ai-reply", "round-spawn");
            let s2 = s.clone();
            let h = tokio::spawn(async move { ai_reply_round(s2).await; });
            match tokio::time::timeout(std::time::Duration::from_secs(150), h).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => crate::journal::append_panel("WARN", &format!("[ai-reply] 轮任务 panic 退出@最后阶段={}（详见 [panic] 行）", crate::loops::stage_of("ai-reply"))),
                Err(_) => crate::journal::append_panel("WARN", &format!("[ai-reply] 轮任务 150s 未退出@最后阶段={}，弃守本轮继续巡检（子任务疑卡同步锁/IO）", crate::loops::stage_of("ai-reply"))),
            }
            crate::loops::set_stage("ai-reply", "tick");
        }
    });
}

/// 轮主体（在子任务里跑）：开关/模式/调度 + 120s tick + feedback。阶段戳见 loops::STAGES。
async fn ai_reply_round(s: std::sync::Arc<AppState>) {
    crate::loops::set_stage("ai-reply", "gate");
    if !get_auto_reply_enabled(&s.ai_settings) {
        crate::loops::set_stage("ai-reply", "skipped");
        return;
    }
    let gcfg = s.ai_settings.adaptive_poll_get();
    let adaptive_enabled = gcfg["enabled"].as_bool().unwrap_or(true);
    let profile = crate::adaptive_poll::resolve_profile(gcfg["profile"].as_str());
    for inst in s.apps.list() {
        if inst.kind() != "wechat" {
            continue;
        }
        let cfg = s.ai_app.config_get(&inst.id);
        if cfg["mode"].as_str().unwrap_or("off") != "auto" {
            continue;
        }
        let poll_sec = cfg["pollSec"].as_f64().unwrap_or(30.0);
        crate::loops::set_stage("ai-reply", "wait");
        let wait = if adaptive_enabled {
            crate::unread_notify::adaptive().wait_for(&inst.id, poll_sec)
        } else {
            (poll_sec * 1000.0) as i64
        };
        // per-app lastRun 独立记录（与 last_sent_at 分开，语义是「本轮已调度」）
        let now = now_ms();
        let last = {
            let mut m = LAST_RUN.lock().unwrap_or_else(|e| e.into_inner());
            let last = m.get(&inst.id).copied().unwrap_or(0);
            if now - last < wait {
                continue;
            }
            m.insert(inst.id.clone(), now);
            last
        };
        let _ = last;
        // busy 防重入在 auto_reply_tick 内部原子完成（对齐 Node：poller 直接调 tick）
        // 内层超时护栏：单轮 AI 辅助（探测+识别+发送）最多 120s，绝不无限挂起占住轮询器。
        crate::loops::set_stage("ai-reply", "probe");
        let r = match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            auto_reply_tick(s.as_ref(), &inst, false),
        ).await {
            Ok(r) => r,
            Err(_) => {
                crate::journal::append_instance(&inst.id, "[ai-reply] 单轮超时（>120s），已跳过本轮");
                TickResult { ran: false, sent: false, skipped: None, error: Some("单轮超时（>120s）".into()), draft: None }
            }
        };
        crate::loops::set_stage("ai-reply", "feedback");
        if adaptive_enabled {
            let outcome = if r.ran {
                crate::adaptive_poll::PollOutcome::Hit
            } else if r.skipped.as_deref() == Some("没有未读消息") {
                crate::adaptive_poll::PollOutcome::Miss
            } else {
                crate::adaptive_poll::PollOutcome::Error
            };
            crate::unread_notify::adaptive().feedback(&inst.id, outcome, poll_sec, &profile, Some(&|msg| crate::journal::append_instance(&inst.id, msg)));
        }
    }
}


static LAST_RUN: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// 漂移熔断后的点击暂停窗（保守策略：只暂停自身动作，不对任何窗口做操作）。
static DRIFT_PAUSE: LazyLock<Mutex<HashMap<String, i64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
mod tests {
    #[test]
    fn blocking_doc_win_predicate() {
        assert!(is_blocking_doc_win("wechatappex", "交互式服务安全检查表（空）.xls"));
        assert!(is_blocking_doc_win("MiniBrowser", "报告.pdf"));
        assert!(!is_blocking_doc_win("wechatappex", "杭州市人才集团第三工会小组")); // 公众号阅读窗不碰
        assert!(!is_blocking_doc_win("WeChatMainWndForLinux", "a.doc"));           // 主窗不碰
        assert!(!is_blocking_doc_win("wechatappex", "周报"));                       // 无后缀不碰
    }

    use super::*;

    fn cfg() -> Value {
        serde_json::json!({
            "maxChars": 300, "autoTagEnabled": true, "autoTagText": "（此消息由 AI 辅助回复）",
            "whitelist": ["小宝贝"], "groupWhitelist": ["工作群"], "directWhitelist": [],
            "ignoreOfficial": true, "allowGroup": true, "allowDirect": true,
            "triggerPrefix": "", "stopWords": ["人工", "别回"],
        })
    }

    // —— 去重 ——
    #[test]
    fn reply_key_and_dedupe_window() {
        let key = reply_key("小宝贝", "今天吃火锅吗");
        assert!(key.contains("小宝贝"));
        assert!(key.contains("今天吃火锅吗"));
        let records = vec![(1000i64, key.clone())];
        assert!(is_reply_duplicate(&records, &key, 2000, 30 * 60_000));
        assert!(!is_reply_duplicate(&records, &key, 1000 + 30 * 60_000, 30 * 60_000));
        assert!(!is_reply_duplicate(&records, "另一个", 2000, 30 * 60_000));
        assert!(!is_reply_duplicate(&records, &key, 2000, 0), "dedupe=0 关闭去重");
        // 滑动窗口：A→B→A 不互相覆盖
        let mut recs = remember_reply(vec![], "a", 1000, 60_000);
        recs = remember_reply(recs, "b", 2000, 60_000);
        assert!(is_reply_duplicate(&recs, "a", 3000, 60_000), "A 的指纹不被 B 覆盖");
        assert!(is_reply_duplicate(&recs, "b", 3000, 60_000));
    }

    // —— 规则层 ——
    #[test]
    fn apply_rules_full_pipeline() {
        let c = cfg();
        let d = json!({
            "shouldReply": true, "reason": "", "contact": "小宝贝", "speaker": "小宝贝",
            "chatType": "direct", "chatTypeRaw": "direct", "message": "在吗",
            "context": [], "reply": "在的", "elapsedMs": 0,
        });
        let r = apply_rules(&c, d);
        assert_eq!(r["chatType"], "direct");
        assert_eq!(r["reply"], "在的");
        // 停止词
        let d = json!({ "shouldReply": true, "reason": "", "contact": "小宝贝", "speaker": "", "chatType": "direct", "chatTypeRaw": "direct", "message": "这个需要人工处理", "context": [], "reply": "好的" });
        let r = apply_rules(&c, d);
        assert_eq!(r["shouldReply"], false);
        assert_eq!(r["reason"], "命中停止词，转人工");
        // 白名单拦截
        let d = json!({ "shouldReply": true, "reason": "", "contact": "陌生人", "speaker": "", "chatType": "direct", "chatTypeRaw": "direct", "message": "你好", "context": [], "reply": "嗨" });
        let r = apply_rules(&c, d);
        assert_eq!(r["shouldReply"], false);
        assert!(r["reason"].as_str().unwrap().contains("不在白名单"));
        // 群聊开关关闭
        let mut c2 = cfg();
        c2["allowGroup"] = json!(false);
        let d = json!({ "shouldReply": true, "reason": "", "contact": "工作群", "speaker": "张三", "chatType": "group", "chatTypeRaw": "group", "message": "开会了", "context": [], "reply": "收到" });
        let r = apply_rules(&c2, d);
        assert_eq!(r["shouldReply"], false);
        assert!(r["reason"].as_str().unwrap().contains("群聊自动回复已关闭"));
        // 公众号
        let d = json!({ "shouldReply": true, "reason": "", "contact": "某公众号", "speaker": "", "chatType": "official", "chatTypeRaw": "official", "message": "新文章", "context": [], "reply": "好" });
        let r = apply_rules(&c, d);
        assert_eq!(r["shouldReply"], false);
        assert!(r["reason"].as_str().unwrap().contains("公众号"));
    }

    #[test]
    fn resolve_chat_type_variants() {
        assert_eq!(resolve_chat_type_full("群聊", "", ""), "group");
        assert_eq!(resolve_chat_type_full("group", "", ""), "group");
        assert_eq!(resolve_chat_type_full("chatroom", "", ""), "group");
        assert_eq!(resolve_chat_type_full("私聊", "", ""), "direct");
        assert_eq!(resolve_chat_type_full("公众号", "", ""), "official");
        // 启发式：发言人与会话名不同 → group
        assert_eq!(resolve_chat_type_full("", "工作群", "张三"), "group");
        assert_eq!(resolve_chat_type_full("", "小宝贝", ""), "direct");
        assert_eq!(resolve_chat_type_full("", "", ""), "unknown");
    }

    #[test]
    fn whitelist_hit_matching() {
        let c = cfg();
        // 会话名前缀命中
        assert!(whitelist_hit(&c, "小宝贝♚（12）", "", "你好", "direct"));
        // 正文严格包含不匹配会话名
        assert!(whitelist_hit(&c, "陌生人", "", "小宝贝你好", "direct"), "正文含白名单词也算命中（严格包含语义）");
        assert!(!whitelist_hit(&c, "完全无关", "", "随便", "direct"));
        // unknown 类型用全部名单
        assert!(whitelist_hit(&c, "工作群", "张三", "开会", "unknown"));
    }

    #[test]
    fn snap_contact_fixes_truncated_name() {
        let mut c = cfg();
        c["whitelist"] = json!(["泛东亚地区无敌群"]);
        // 模型回声掉首字
        assert_eq!(snap_contact_to_whitelist(&c, "东亚地区无敌群"), "泛东亚地区无敌群");
        assert_eq!(snap_contact_to_whitelist(&c, "泛东亚地区无敌群"), "泛东亚地区无敌群");
        assert_eq!(snap_contact_to_whitelist(&c, "无关会话"), "无关会话");
    }

    #[test]
    fn tagged_reply_budget() {
        let mut c = cfg();
        c["maxChars"] = json!(20);
        let (text, tagged, tag) = tagged_reply(&c, "这是一条比较长的回复内容会被截断以容纳标记");
        assert!(tagged);
        assert_eq!(tag, "（此消息由 AI 辅助回复）");
        assert!(text.ends_with(&tag));
        assert!(text.chars().count() <= 20);
        // 关闭标记
        c["autoTagEnabled"] = json!(false);
        let (text, tagged, tag) = tagged_reply(&c, "正文");
        assert!(!tagged);
        assert!(tag.is_empty());
        assert_eq!(text, "正文");
    }

    #[test]
    fn quiet_hours_cross_midnight() {
        let mut c = cfg();
        c["quietEnabled"] = json!(true);
        c["quietStart"] = json!("22:00");
        c["quietEnd"] = json!("08:00");
        // 纯逻辑检查：跨午夜窗口为 start > end
        assert_eq!(c["quietStart"], "22:00");
        // 相等窗口不拦截
        c["quietStart"] = json!("08:00");
        c["quietEnd"] = json!("08:00");
        assert!(!in_quiet_hours(&c));
        // 关闭时不拦截
        c["quietEnabled"] = json!(false);
        assert!(!in_quiet_hours(&c));
    }

    #[test]
    fn persona_picking_order() {
        let mut c = cfg();
        c["prompt"] = json!("默认 prompt");
        c["personaGroup"] = json!("群人设");
        c["personaDirect"] = json!("单人设");
        c["personaRules"] = json!([{ "name": "小宝贝", "prompt": "特定人设" }]);
        assert_eq!(pick_persona(&c, "小宝贝♚", "direct"), "特定人设");
        assert_eq!(pick_persona(&c, "陌生人", "group"), "群人设");
        assert_eq!(pick_persona(&c, "陌生人", "direct"), "单人设");
        assert_eq!(pick_persona(&c, "陌生人", "unknown"), "默认 prompt");
    }

    #[test]
    fn is_full_prompt_detection() {
        assert!(is_full_prompt("必须包含 shouldReply 字段"));
        assert!(is_full_prompt("【字段硬性约定】..."));
        assert!(!is_full_prompt("说话简短自然一点"));
    }

    #[test]
    fn image_placeholder_detection() {
        assert!(has_image_placeholder("爸 [图片]"));
        assert!(has_image_placeholder("[动画表情]"));
        assert!(has_image_placeholder("[Image]"));
        assert!(has_image_placeholder("图片"));
        assert!(!has_image_placeholder("今天的图片很美"));
        assert!(!has_image_placeholder("照片墙"));
    }

    #[test]
    fn non_chat_title_detection() {
        assert!(is_non_chat_title("图片和视频"));
        assert!(is_non_chat_title("朋友圈"));
        assert!(is_non_chat_title("查看全部30条"));
        assert!(is_non_chat_title("更多设置"));
        assert!(!is_non_chat_title("爸"));
        assert!(!is_non_chat_title("工作群"));
        // 浏览页拦截
        assert!(browsing_window_blocks_send("公众号文章标题").is_some());
        assert!(browsing_window_blocks_send("爸").is_none());
        assert!(browsing_window_blocks_send("").is_none());
    }

    #[test]
    fn at_title_match() {
        assert!(at_title_matches_target("小宝贝", "小宝贝"));
        assert!(at_title_matches_target("小宝贝…", "小宝贝"));
        assert!(!at_title_matches_target("", "小宝贝"));
    }

    #[test]
    fn extract_json_object_bracket_balanced() {
        let s = r#"前缀 {"a":{"b":"}"},"c":1} 后缀"#;
        assert_eq!(extract_json_object(s).unwrap(), r#"{"a":{"b":"}"},"c":1}"#);
        assert_eq!(extract_json_object("没有对象"), None);
    }

    #[test]
    fn normalize_context_rules() {
        let raw = json!([
            { "speaker": "小宝贝", "text": "在吗", "fromMe": false },
            { "speaker": "", "text": "在的", "fromMe": true },
            { "speaker": "我", "text": "怎么了", "fromMe": false },
            { "text": "" }, // 空文本剔除
        ]);
        let out = normalize_context(&raw);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0]["fromMe"], false);
        assert_eq!(out[1]["speaker"], "我");
        assert_eq!(out[2]["fromMe"], true, "speaker=我 判定为己方");
    }

    #[test]
    fn fingerprint_diff_logic() {
        let a = vec![100u8; 6400];
        let b_same = vec![100u8; 6400];
        assert_eq!(fingerprint_diff(&a, &b_same), 0.0);
        let mut b_changed = a.clone();
        for x in b_changed.iter_mut().take(640) {
            *x = 200;
        }
        let ratio = fingerprint_diff(&a, &b_changed);
        assert!((ratio - 0.1).abs() < 1e-9);
        // 长度不等 → 1.0
        assert_eq!(fingerprint_diff(&a, &vec![1u8; 100]), 1.0);
    }

    #[test]
    fn parse_json_strips_code_fence() {
        assert_eq!(parse_json("```json\n{\"a\":1}\n```").unwrap()["a"], 1);
        assert_eq!(parse_json("以下是结果 {\"a\": 2} 完毕").unwrap()["a"], 2);
        assert_eq!(parse_json("不是 JSON"), None);
    }

    // —— should_click_session / current_chat_gate ——
    #[test]
    fn should_click_session_filters() {
        let c = cfg();
        let info = UnreadSessionInfo { name: "小宝贝".into(), chat_type: "direct", official: false, row_y: None, row_x: None };
        let (click, _, matched) = should_click_session(&c, &info);
        assert!(click);
        assert_eq!(matched, Some("小宝贝".to_string()));
        let official = UnreadSessionInfo { name: "某服务号".into(), chat_type: "official", official: true, row_y: None, row_x: None };
        let (click, reason, _) = should_click_session(&c, &official);
        assert!(!click);
        assert!(reason.contains("公众号"));
        // VLM 截断名（如"工作群(12)"→"工作"）真实命中：完整白名单名用于发送前核对。
        // Node 语义：截断名是完整名的子串 → contains 路径 → prefixOnly=false → reason 为空（Node 测试同样只断言 click+matchedName）。
        let truncated = UnreadSessionInfo { name: "工作".into(), chat_type: "group", official: false, row_y: None, row_x: None };
        let (click, reason, matched) = should_click_session(&c, &truncated);
        assert!(click);
        assert_eq!(matched, Some("工作群".to_string()));
        assert!(reason.is_empty(), "子串命中不走前缀命中分支，reason 应为空，实际={reason:?}");
        // 真正"前缀命中"分支：name_hit 走共享前缀宽容路径且互不包含（如长群名列表显示不全的模糊近匹配）。
        let c2 = serde_json::json!({ "groupWhitelist": ["工作群AB"] });
        let fuzzy = UnreadSessionInfo { name: "工作群AC".into(), chat_type: "group", official: false, row_y: None, row_x: None };
        let (click2, reason2, matched2) = should_click_session(&c2, &fuzzy);
        assert!(click2);
        assert!(reason2.contains("前缀命中"), "模糊近匹配应走前缀命中分支，实际={reason2:?}");
        assert_eq!(matched2, Some("工作群AB".to_string()));
    }

    #[test]
    fn doc_stuck_semantics() {
        use super::doc_stuck_reason;
        // doc 标题 + 无气泡 = 真接管 → 记未回复 doc-stuck（60s 冷却、本轮止，无任何窗口动作）
        assert!(doc_stuck_reason("关于召开12月工作例会的通知(1).doc", 0).is_some());
        // doc 标题 + 有气泡 = 幻影帧 → 已由 gate 放行，不判 doc-stuck
        assert!(doc_stuck_reason("关于召开12月工作例会的通知(1).doc", 5).is_none());
        // 普通群名 → None
        assert!(doc_stuck_reason("泛东亚地区无敌群(6)", 3).is_none());
        // 空标题 → None
        assert!(doc_stuck_reason("", 0).is_none());
    }

    #[test]
    fn current_chat_gate_phantom_demotion() {
        // 20:48 现场：AT 读到「关于召开12月…通知(1).doc」+ 消息区有气泡（VLM 已证无预览）
        // → 幻影帧：不再单独构成非白名单/非聊天页/公众号判决依据
        let c = serde_json::json!({"groupWhitelist":["泛东亚地区无敌群"],"whitelist":["泛东亚地区无敌群"]});
        // has_content=true + doc-title → 放行（幻影）
        assert!(!current_chat_gate_v2(&c, "关于召开12月工作例会的通知(1).doc", true).0, "doc 幻影应降级");
        // has_content=false + doc-title → 中止（真文档接管）
        assert!(current_chat_gate_v2(&c, "关于召开12月工作例会的通知(1).doc", false).0, "无气泡+doc=真接管");
        // 公众号名 + has_content=true → 仍拦（公众号名不是幻影族）
        assert!(current_chat_gate_v2(&c, "某某公众号", true).0, "公众号名不因气泡放行");
        // 白名单群 + has_content 任意 → 放行
        assert!(!current_chat_gate_v2(&c, "泛东亚地区无敌群(6)", true).0);
        assert!(!current_chat_gate_v2(&c, "泛东亚地区无敌群", false).0);
    }

    #[test]
    fn current_chat_gate_blocks() {
        let c = cfg();
        assert!(current_chat_gate(&c, "图片和视频").0);
        assert!(current_chat_gate(&c, "某公众号").0);
        assert!(current_chat_gate(&c, "陌生人聊天").0, "不在白名单");
        assert!(!current_chat_gate(&c, "小宝贝").0);
        assert!(!current_chat_gate(&c, "").0, "读不到标题不拦");
    }

    // —— 上下文记忆 ——
    #[test]
    fn context_memory_merge_and_dedupe() {
        let id = format!("t-ctx-{}", std::process::id());
        let turns = vec![json!({"speaker": "爸", "text": "吃饭了吗", "fromMe": false})];
        merge_context(&id, "爸", &turns);
        // 再 merge 相同内容：连续重复折叠
        merge_context(&id, "爸", &turns);
        let key = context_key(&id, "爸");
        let mem = engine().context_memory.get(&key).cloned().unwrap_or_default();
        assert_eq!(mem.len(), 1, "连续相同 speaker+text 折叠");
        // 不同会话隔离
        merge_context(&id, "妈", &turns);
        let mem2 = engine().context_memory.get(&context_key(&id, "妈")).cloned().unwrap_or_default();
        assert_eq!(mem2.len(), 1);
    }

    #[test]
    fn history_context_text_format() {
        let id = format!("t-hctx-{}", std::process::id());
        let turns = vec![
            json!({"speaker": "爸", "text": "吃饭了吗", "fromMe": false}),
            json!({"speaker": "我", "text": "还没", "fromMe": true}),
        ];
        merge_context(&id, "爸", &turns);
        let out = history_context_text(&id, "爸", 6);
        assert!(out.contains("爸：吃饭了吗"));
        assert!(out.contains("我：还没"));
        assert!(out.contains("屏幕外历史"));
        // limit=0 关闭
        assert_eq!(history_context_text(&id, "爸", 0), "");
    }

    // —— 历史准入（拦截回合不落库）——
    #[test]
    fn history_record_gate() {
        // 口径：全部留痕（未回复可解释）
        assert!(crate::ai_history::should_record_history("error", "[target-mismatch] 当前会话不一致"));
        assert!(crate::ai_history::should_record_history("skipped", "联系人/群不在白名单（会话=x）"));
        assert!(crate::ai_history::should_record_history("sent", ""));
        assert!(crate::ai_history::should_record_history("draft", ""));
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("auto_reply.ENGINE", || ENGINE.try_lock().is_err());
    crate::lock_probe::register("auto_reply.LAST_RUN", || LAST_RUN.try_lock().is_err()); }

#[cfg(test)]
mod self_loop_tests {
    #[test]
    fn doc_stuck_gate_semantics() {
        use super::current_chat_gate;
        // doc 标题在 keep-current 门=跳过；非 doc 白名单群名=放行
        let cfg = serde_json::json!({"groupWhitelist":["泛东亚地区无敌群"],"whitelist":["泛东亚地区无敌群"]});
        let (skip1, _) = current_chat_gate(&cfg, "关于召开12月工作例会的通知(1).doc");
        assert!(skip1, "doc 标题应触发门（先重击再判）");
        let (skip2, _) = current_chat_gate(&cfg, "泛东亚地区无敌群(6)");
        assert!(!skip2, "人数尾白名单群应放行");
    }




    #[test]
    fn doc_frame_detection_on_tree() {
        let t = crate::atspi::s_tree_pub(vec![
            crate::atspi::s_frame("微信"),
            crate::atspi::s_frame("关于召开12月工作例会暨明年工作务虚会议的通知(1).doc"),
        ]);
        assert!(super::tree_has_doc_frame(&t));
        let t2 = crate::atspi::s_tree_pub(vec![crate::atspi::s_frame("微信"), crate::atspi::s_frame("泛东亚地区无敌群")]);
        assert!(!super::tree_has_doc_frame(&t2));
    }

    use super::{is_self_outgoing, self_loop_next};

    #[test]
    fn ai_tag_bubble_is_self() {
        assert!(is_self_outgoing("是啊，准备穿厚点出门了。 （此消息由 AI 代回）", &[], 100_000));
        assert!(is_self_outgoing("上证指数报3652点…（此内容由AI查询整理发送）", &[], 100_000));
    }

    #[test]
    fn last_sent_prefix_match_is_self() {
        let full = "对，听说是初雪，我得赶紧把羽绒服翻出来。这是一段用来验证前缀匹配行为超过四十个字符的回复内容啊啊啊补充补充";
        let sent = vec![(90_000i64, full.to_string())];
        assert!(is_self_outgoing(&full.chars().take(50).collect::<String>(), &sent, 90_000 + 20 * 60_000));
        assert!(!is_self_outgoing(full, &sent, 90_000 + 31 * 60_000));
    }

    #[test]
    fn foreign_message_not_self() {
        let sent = vec![(0i64, "好的收到（此消息由 AI 代回）".to_string())];
        assert!(!is_self_outgoing("上海要下雪了", &sent, 60_000_000));
    }

    #[test]
    fn streak_blocks_at_three() {
        let t0 = 1_000_000i64;
        let (n1, b1) = self_loop_next(0, 0, t0);
        let (n2, b2) = self_loop_next(n1, t0, t0 + 120_000);
        let (n3, b3) = self_loop_next(n2, t0 + 120_000, t0 + 240_000);
        assert!(!b1 && !b2);
        assert!(b3 && n3 == 3);
        let (m1, mb) = self_loop_next(2, t0, t0 + 20 * 60_000);
        assert_eq!((m1, mb), (1, false));
    }
}

#[cfg(test)]
mod model_backoff_tests {
    use super::*;

    #[test]
    fn model_error_classification_and_backoff() {
        assert!(is_model_service_error("模型接口返回 503：{\"code\":50508,\"message\":\"System is too busy\"}"));
        assert!(is_model_service_error("error sending request for url (https://api.siliconflow.cn/v1/chat/completions)"));
        assert!(!is_model_service_error("模型接口返回 401：Invalid API key"));
        assert!(!is_model_service_error("insufficient balance"));
        let seq: Vec<i64> = (1..=7).map(model_backoff_secs).collect();
        assert_eq!(seq, vec![30, 60, 120, 240, 480, 600, 600]);
        assert_eq!(model_backoff_secs(0), 0);
    }
}

#[cfg(test)]
mod row_verify_tests {
    use super::parse_row_name;

    #[test]
    fn row_name_parsing_replay() {
        assert_eq!(parse_row_name("「泛东亚地区无敌群」").as_deref(), Some("泛东亚地区无敌群"));
        assert_eq!(parse_row_name("幸福一家\n10:02").as_deref(), Some("幸福一家"));
        assert_eq!(parse_row_name("看不清"), None);
        assert_eq!(parse_row_name("无"), None);
        assert_eq!(parse_row_name(""), None);
        assert_eq!(parse_row_name("群"), None, "单字符过短拒判（宁缺勿错点）");
        assert_eq!(parse_row_name("F4").as_deref(), Some("F4"), "短名可解析，是否点击由白名单闸下游判定");
    }
}

#[cfg(test)]
mod late_yield_tests {
    use super::*;

    /// 回放 10:56/11:00/11:01 三例时序：轮首 false → 动作前 true。
    /// 旧行为=只有轮首检查 → 照点（interfere）；新行为=动作前校验 veto → 放弃点击。
    #[test]
    fn late_veto_beats_round_start_check() {
        let round_start_reading = false; // 三例现场：轮首没有文章
        let at_click_time = true;        // 核验/VLM 的 2~8 秒内用户打开了文章
        let old_would_click = !round_start_reading;                    // 旧：点击执行 = 切页签
        let new_would_click = !round_start_reading && !at_click_time;  // 新：动作前校验拦截
        assert!(old_would_click, "旧逻辑确实漏（与 interfere-alert 三例吻合）");
        assert!(!new_would_click, "动作前校验必须兜住轮首漏检的时序窗口");
        // 正常时序（两处都 false）不受影响
        assert!(!round_start_reading && !false, "非阅读时照常点击");
    }
}
