//! P6a-2：app 级 AI 配置域（对齐 Node `ai/autoReply.ts` + `ai/scheduled.ts`）。
//! - auto-reply config：存 registry.json 的 settings.autoReply[id]，完整 sanitize（50+ 字段），脱敏 apiKey。
//! - personas：静态预设列表。
//! - scheduled：存独立文件 scheduled-sends.json（对齐 Node SCHED_FILE），CRUD + 校验。
//! 不含依赖容器/LLM 的 draft/send/check/verify/compose/run（属 P6b）。
use crate::store::DocStore;
use crate::{
    error::{ApiError, ApiResult},
    registry::SharedRegistry,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::RwLock;

const DEFAULT_PROMPT: &str = "你是微信聊天助手。根据对话上下文，用与用户一致的语气生成简短、自然的回复。";

/// auto-reply config 默认值（对齐 Node DEFAULTS）。
fn defaults() -> Value {
    json!({
        "mode": "off",
        "baseURL": "https://dashscope.aliyuncs.com/compatible-mode/v1",
        "apiKey": "",
        "model": "qwen3-vl-plus",
        "prompt": DEFAULT_PROMPT,
        "whitelist": [], "groupWhitelist": [], "directWhitelist": [],
        "ignoreOfficial": true, "allowGroup": true, "allowDirect": true,
        "triggerPrefix": "", "stopWords": ["人工","别回","停止","不用回"],
        "cooldownSec": 60, "jitterMaxSec": 8, "maxPerHour": 20, "maxChars": 300,
        "pollSec": 30, "autoTagEnabled": true, "autoTagText": "（此消息由 AI 辅助回复）",
        "autoAllowAny": false, "contextTurns": 6, "autoOpenLink": false,
        "linkBrowserId": "", "closeBuiltinBrowser": true, "linkAskBeforeOpen": false,
        "failureAlertEnabled": true, "failureAlertThreshold": 3,
        "linkDomainAllowlist": ["mp.weixin.qq.com","weixin.qq.com"],
        "dedupeMinutes": 30, "quietEnabled": false, "quietStart": "22:00", "quietEnd": "08:00",
        "personaGroup": "", "personaDirect": "", "personaRules": [], "myProfile": "",
        "chatReadMode": "at-first", "modelId": "",
    })
}

fn as_bool(v: Option<&Value>, default: bool) -> bool {
    match v { Some(Value::Bool(b)) => *b, _ => default }
}
fn as_str(v: Option<&Value>) -> Option<&str> { v.and_then(|x| x.as_str()) }
fn num(v: Option<&Value>, default: i64, min: i64, max: i64) -> i64 {
    let n = match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.parse::<i64>().ok(),
        _ => None,
    };
    n.map(|x| x.clamp(min, max)).unwrap_or(default)
}
fn str_list(v: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(arr)) = v else { return vec![]; };
    let mut out = vec![];
    for x in arr {
        if let Some(s) = x.as_str() {
            let t = s.trim();
            if !t.is_empty() { out.push(t.to_string()); }
            if out.len() >= 100 { break; }
        }
    }
    out
}
fn hhmm(v: Option<&Value>, default: &str) -> String {
    let s = as_str(v).unwrap_or("");
    let b = s.as_bytes();
    if b.len() == 5 && b[2] == b':' && s[..2].parse::<u32>().map(|n| n <= 23).unwrap_or(false)
        && s[3..].parse::<u32>().map(|n| n <= 59).unwrap_or(false) {
        s.to_string()
    } else { default.to_string() }
}

/// sanitize：对齐 Node sanitize（逐字段类型校验 + clamp + 截断）。
fn sanitize(raw: &Value) -> Value {
    let d = defaults();
    let g = |k: &str| raw.get(k);
    let dn = |k: &str| d.get(k).unwrap();
    let mode = match as_str(g("mode")) { Some("assist") => "assist", Some("auto") => "auto", _ => "off" };
    let s_val = |k: &str, max: usize| -> String {
        match as_str(g(k)) { Some(s) if !s.trim().is_empty() => s.chars().take(max).collect(), _ => as_str(Some(dn(k))).unwrap_or("").to_string() }
    };
    let rules: Vec<Value> = match g("personaRules") {
        Some(Value::Array(arr)) => arr.iter().filter_map(|r| {
            let name = as_str(r.get("name"))?.trim();
            let prompt = as_str(r.get("prompt"))?.trim();
            if name.is_empty() || prompt.is_empty() { return None; }
            Some(json!({"name": name.chars().take(80).collect::<String>(), "prompt": prompt.chars().take(2000).collect::<String>()}))
        }).take(20).collect(),
        _ => vec![],
    };
    // 未设置 → 默认白名单；显式空数组 → 用户刻意放开，保留空。
    let allowlist = match g("linkDomainAllowlist") {
        Some(v @ Value::Array(_)) => str_list(Some(v)),
        Some(Value::Null) => str_list(Some(&Value::Array(vec![]))),
        _ => dn("linkDomainAllowlist").as_array().unwrap().iter()
            .filter_map(|v| v.as_str().map(str::to_string)).collect(),
    };
    json!({
        "mode": mode,
        "baseURL": s_val("baseURL", 500),
        "apiKey": as_str(g("apiKey")).unwrap_or(""),
        "model": s_val("model", 200),
        "prompt": match as_str(g("prompt")) { Some(s) if !s.trim().is_empty() => s.chars().take(4000).collect::<String>(), _ => DEFAULT_PROMPT.to_string() },
        "whitelist": str_list(g("whitelist")),
        "groupWhitelist": str_list(g("groupWhitelist")),
        "directWhitelist": str_list(g("directWhitelist")),
        "ignoreOfficial": as_bool(g("ignoreOfficial"), true),
        "allowGroup": as_bool(g("allowGroup"), true),
        "allowDirect": as_bool(g("allowDirect"), true),
        "triggerPrefix": as_str(g("triggerPrefix")).map(|s| s.chars().take(60).collect::<String>()).unwrap_or_default(),
        "stopWords": str_list(g("stopWords")),
        "cooldownSec": num(g("cooldownSec"), 60, 0, 3600),
        "jitterMaxSec": num(g("jitterMaxSec"), 8, 0, 120),
        "maxPerHour": num(g("maxPerHour"), 20, 1, 200),
        "maxChars": num(g("maxChars"), 300, 20, 1000),
        "pollSec": num(g("pollSec"), 30, 15, 300),
        "autoTagEnabled": as_bool(g("autoTagEnabled"), true),
        "autoTagText": as_str(g("autoTagText")).map(|s| s.chars().take(60).collect::<String>()).unwrap_or_else(|| "（此消息由 AI 辅助回复）".into()),
        "autoAllowAny": as_bool(g("autoAllowAny"), false),
        "contextTurns": num(g("contextTurns"), 6, 0, 16),
        "autoOpenLink": as_bool(g("autoOpenLink"), false),
        "linkBrowserId": as_str(g("linkBrowserId")).map(|s| s.chars().take(64).collect::<String>()).unwrap_or_default(),
        "closeBuiltinBrowser": as_bool(g("closeBuiltinBrowser"), true),
        "linkAskBeforeOpen": as_bool(g("linkAskBeforeOpen"), false),
        "linkTitleChangeReuse": as_bool(g("linkTitleChangeReuse"), false),
        "failureAlertEnabled": as_bool(g("failureAlertEnabled"), true),
        "failureAlertThreshold": num(g("failureAlertThreshold"), 3, 2, 20),
        "linkDomainAllowlist": allowlist,
        "dedupeMinutes": num(g("dedupeMinutes"), 30, 0, 1440),
        "quietEnabled": as_bool(g("quietEnabled"), false),
        "quietStart": hhmm(g("quietStart"), "22:00"),
        "quietEnd": hhmm(g("quietEnd"), "08:00"),
        "personaGroup": as_str(g("personaGroup")).map(|s| s.trim().chars().take(2000).collect::<String>()).unwrap_or_default(),
        "personaDirect": as_str(g("personaDirect")).map(|s| s.trim().chars().take(2000).collect::<String>()).unwrap_or_default(),
        "personaRules": rules,
        "myProfile": as_str(g("myProfile")).map(|s| s.trim().chars().take(2000).collect::<String>()).unwrap_or_default(),
        "chatReadMode": "at-first",
        "modelId": as_str(g("modelId")).map(|s| s.chars().take(80).collect::<String>()).unwrap_or_default(),
    })
}

pub struct AppAiConfig {
    registry: SharedRegistry,
    scheduled_file: PathBuf,
    /// scheduled store：Record<appId, Vec<Task>>，对齐 Node 模块级 store。
    store: RwLock<Value>,
}

impl AppAiConfig {
    pub fn new(registry: SharedRegistry, scheduled_file: PathBuf) -> ApiResult<Self> {
        // sqlite 主存优先；无则回退文件（原行为：文件读取失败显式报错）。
        let from_file = |f: &PathBuf| -> ApiResult<Value> {
            if f.exists() {
                let raw = std::fs::read_to_string(f)
                    .map_err(|e| ApiError::Internal(format!("读取 scheduled-sends.json 失败: {e}")))?;
                Ok(serde_json::from_str(&raw).unwrap_or_else(|_| json!({})))
            } else {
                Ok(json!({}))
            }
        };
        let store = match crate::store::global_sqlite() {
            Some(st) => match st.load_doc(crate::store::DOC_SCHEDULED) {
                Ok(Some(v)) if v.is_object() => v,
                _ => from_file(&scheduled_file)?,
            },
            None => from_file(&scheduled_file)?,
        };
        Ok(Self { registry, scheduled_file, store: RwLock::new(store) })
    }

    // ---------- auto-reply config ----------
    pub fn config_get(&self, id: &str) -> Value {
        let settings = self.registry.get("settings").unwrap_or_else(|| json!({}));
        let raw = settings.get("autoReply").and_then(|m| m.get(id)).cloned().unwrap_or_else(|| json!({}));
        sanitize(&raw)
    }

    /// 脱敏：去 apiKey，加 apiKeySet + enabledByEnv。
    pub fn config_public(&self, id: &str) -> Value {
        let c = self.config_get(id);
        let key = c.get("apiKey").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut obj = c.as_object().unwrap().clone();
        obj.remove("apiKey");
        obj.insert("apiKeySet".into(), json!(!key.is_empty()));
        // enabledByEnv 对齐 Node（autoReply.ts:509）：返回主开关当前生效状态
        // （面板手动设置优先，ZW_AUTO_REPLY env 兜底），而非仅 env 开关——
        // 否则总开关 UI 永远显示"已关闭"（面板切换持久化成功但状态不回显）。
        let manual = self
            .registry
            .get("settings")
            .as_ref()
            .and_then(|s| s.get("autoReplyEnabled"))
            .and_then(|v| v.as_bool());
        let env_on = std::env::var("ZW_AUTO_REPLY").map(|v| v == "1").unwrap_or(false);
        obj.insert("enabledByEnv".into(), json!(manual.unwrap_or(env_on)));
        Value::Object(obj)
    }

    /// 事故修复：前端存在 `saveAiCfg({单字段})` 的部分补丁调用（如人设保存），
    /// 原整档替换语义会把 mode/白名单/apiKey 等未提交字段重置为默认——商汤"无回复"真凶。
    /// 新语义：补丁与既有落盘配置**合并**后再 sanitize；apiKey 规则=
    /// 传了非空→覆盖；clearApiKey=true→清空；未传/空→保留原值。
    pub fn merge_partial_config(existing: &Value, patch: &Value) -> Value {
        let mut base = existing.as_object().cloned().unwrap_or_default();
        let pi = patch.as_object();
        for (k, v) in pi.cloned().unwrap_or_default() {
            if k == "apiKey" || k == "clearApiKey" {
                continue;
            }
            base.insert(k, v);
        }
        let patch_key = pi.and_then(|o| o.get("apiKey")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let clear = pi.and_then(|o| o.get("clearApiKey")).and_then(|v| v.as_bool()).unwrap_or(false);
        let old_key = base.get("apiKey").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let final_key = if clear { String::new() } else if !patch_key.is_empty() { patch_key } else { old_key };
        base.insert("apiKey".into(), json!(final_key));
        Value::Object(base)
    }

    /// 读取落盘原始配置（含 apiKey 明文，仅服务端合并用，不出接口）。
    fn config_get_raw(&self, id: &str) -> Value {
        let settings = self.registry.get("settings").unwrap_or_else(|| json!({}));
        settings.get("autoReply").and_then(|m| m.get(id)).cloned().unwrap_or_else(|| json!({}))
    }

    pub fn config_save(&self, id: &str, body: &Value) -> ApiResult<Value> {
        let existing = self.config_get_raw(id);
        let sanitized = sanitize(&Self::merge_partial_config(&existing, body));
        {
            let mut settings = self.registry.get("settings").unwrap_or_else(|| json!({}));
            if !settings.get("autoReply").map(|v| v.is_object()).unwrap_or(false) {
                settings.as_object_mut().unwrap().insert("autoReply".into(), json!({}));
            }
            settings.as_object_mut().unwrap().get_mut("autoReply").unwrap()
                .as_object_mut().unwrap().insert(id.into(), sanitized);
            self.registry.set_and_persist("settings", settings)?;
        }
        Ok(self.config_get(id))
    }

    /// 历史准入策略（对齐 Node historyPolicyFor）：按 chatType 选白名单
    /// （general 覆盖两类；专用列表只对自己的类型生效；unknown 用全部——宁多配不漏配）。
    pub fn history_policy_for(&self, id: &str, chat_type: &str) -> crate::ai_history::HistoryPolicy {
        let cfg = self.config_get(id);
        let b = |k: &str| cfg.get(k).and_then(|v| v.as_bool()).unwrap_or(true);
        let list = |k: &str| -> Vec<String> {
            cfg.get(k)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).map(String::from).collect())
                .unwrap_or_default()
        };
        let mut whitelist = list("whitelist");
        match chat_type {
            "group" => whitelist.extend(list("groupWhitelist")),
            "direct" => whitelist.extend(list("directWhitelist")),
            _ => {
                whitelist.extend(list("groupWhitelist"));
                whitelist.extend(list("directWhitelist"));
            }
        }
        crate::ai_history::HistoryPolicy {
            allow_group: b("allowGroup"),
            allow_direct: b("allowDirect"),
            ignore_official: b("ignoreOfficial"),
            whitelist,
        }
    }

    // ---------- personas（静态预设）----------
    pub fn personas() -> Value {
        json!({ "presets": [
            {"id":"default","name":"默认自然","desc":"像平时聊天一样简短自然（清空人设）","prompt":""},
            {"id":"confirm","name":"确认型","desc":"先肯定对方，再补充自己的看法，配合度高","prompt":"先简短肯定或承接对方的说法（如「对」「确实」「这样挺好」），再补一两句自己的看法或后续安排；语气积极、配合度高，不抬杠。"},
            {"id":"contrarian","name":"反驳型","desc":"先指出问题或不同意见，再给替代方案，不对人","prompt":"先直接指出对方说法里的问题或你不同意的地方，语气坚定但不攻击人；随后给出你的判断或替代方案，不要只否定不建设。"},
            {"id":"concise","name":"极简型","desc":"一到两句只回结论，不寒暄不解释","prompt":"极简风格：通常 1-2 句、十几字以内，只给结论或「好/行/收到/明天说」，不解释、不寒暄、不用表情。"},
            {"id":"formal","name":"正式型","desc":"用词规范，先结论后理由","prompt":"正式克制：用词规范，先结论后理由，必要时用「第一/第二」列点；不用网络梗和夸张表情。"},
            {"id":"warm","name":"亲切型","desc":"柔和关心，适当语气词和少量表情","prompt":"亲切随和：语气柔和，适当称呼对方，先回应情绪再说事；可用少量语气词和表情，不冷冰冰。"},
            {"id":"humor","name":"幽默型","desc":"轻松调侃自嘲，但不冒犯","prompt":"轻松幽默：可以适度调侃或自嘲，让对话有温度；避免冒犯、讽刺过度或影响信息表达。"},
            {"id":"mentor","name":"指导型","desc":"先结论，再给可执行步骤和风险提醒","prompt":"指导风格：先给明确结论，再给可执行的步骤或建议，必要时提醒风险；语气耐心，像有经验的人在带人。"},
            {"id":"probe","name":"追问型","desc":"信息不足先问清楚，一次不超过两个问题","prompt":"追问风格：信息不足时先问清关键细节（时间、对象、要求），不要凭猜测下结论；一次提问不超过两个。"},
            {"id":"learned","name":"学习我的风格","desc":"从你自己的历史发言里学出来的说话方式","prompt":""}
        ]})
    }

    // ---------- scheduled 任务 ----------
    fn persist_scheduled(&self) -> ApiResult<()> {
        let snap = self.store.read().unwrap().clone();
        // sqlite 主存：写库失败=真错误；JSON 文件同步镜像写（回滚通道，失败仅告警）。
        if let Some(st) = crate::store::global_sqlite() {
            st.save_doc(crate::store::DOC_SCHEDULED, snap.clone())?;
        }
        match crate::fsutil::write_json_atomic(&self.scheduled_file, &snap) {
            Ok(_) => Ok(()),
            Err(e) if crate::store::global_sqlite().is_some() => {
                tracing::warn!("[scheduled] JSON 镜像写失败（SQLite 主存已写入，数据安全）：{e}");
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    fn list_for(&self, id: &str) -> Vec<Value> {
        self.store.read().unwrap().get(id).and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }

    pub fn scheduled_list(&self, id: &str) -> Value {
        let mut tasks = self.list_for(id);
        tasks.sort_by(|a, b| {
            let ka = a.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0);
            let kb = b.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0);
            ka.cmp(&kb)
        });
        json!({ "tasks": tasks })
    }

    pub fn scheduled_create(&self, id: &str, body: &Value, created_by: &str) -> ApiResult<Value> {
        let target = as_str(body.get("target")).unwrap_or("").trim().chars().take(80).collect::<String>();
        let mode = if as_str(body.get("mode")) == Some("live") { "live" } else { "fixed" };
        let content = as_str(body.get("content")).unwrap_or("").trim().chars().take(4000).collect::<String>();
        let note_src = body.get("note").and_then(|v| v.as_str()).unwrap_or(&content);
        let note = note_src.trim().chars().take(4000).collect::<String>();
        let chat_type = if as_str(body.get("chatType")) == Some("group") { "group" } else { "direct" };
        let repeat = match as_str(body.get("repeat")) { Some("daily") => "daily", Some("weekly") => "weekly", _ => "once" };
        let time = as_str(body.get("time")).unwrap_or("");
        let valid_time = {
            let b = time.as_bytes();
            b.len() == 5 && b[2] == b':' && time[..2].parse::<u32>().map(|n| n <= 23).unwrap_or(false)
                && time[3..].parse::<u32>().map(|n| n <= 59).unwrap_or(false)
        };
        if target.is_empty() { return Err(ApiError::BadRequest("请填写发送对象（联系人或群名称）".into())); }
        if mode == "fixed" && content.is_empty() { return Err(ApiError::BadRequest("请填写要发送的内容".into())); }
        if mode == "live" && note.is_empty() { return Err(ApiError::BadRequest("请描述要实时发送的内容（如：播报今天的天气和金价）".into())); }
        if !valid_time { return Err(ApiError::BadRequest("请填写发送时间（HH:MM）".into())); }
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        let task_id = format!("s{}{}", now_ms.to_string(), uuid::Uuid::new_v4().simple().to_string()[..6].to_string());
        let mut task = json!({
            "id": task_id, "chatType": chat_type, "target": target, "mode": mode,
            "note": note, "content": if mode == "live" { "" } else { &content }, "repeat": repeat,
            "time": time, "enabled": true, "createdBy": created_by, "createdAt": now_ms,
        });
        if repeat == "once" {
            let date = as_str(body.get("date")).unwrap_or("");
            let db = date.as_bytes();
            let valid_date = db.len() == 10 && db[4] == b'-' && db[7] == b'-';
            if !valid_date { return Err(ApiError::BadRequest("一次性任务请选择日期".into())); }
            task.as_object_mut().unwrap().insert("date".into(), json!(date));
        }
        if repeat == "weekly" {
            let wd = body.get("weekday").and_then(|v| v.as_i64()).unwrap_or(1).clamp(1, 7);
            task.as_object_mut().unwrap().insert("weekday".into(), json!(wd));
        }
        if let Some(mid) = as_str(body.get("modelId")) {
            if !mid.trim().is_empty() { task.as_object_mut().unwrap().insert("modelId".into(), json!(mid.trim())); }
        }
        {
            let mut store = self.store.write().unwrap();
            if !store.get(id).map(|v| v.is_array()).unwrap_or(false) { store.as_object_mut().unwrap().insert(id.into(), json!([])); }
            store.as_object_mut().unwrap().get_mut(id).unwrap().as_array_mut().unwrap().push(task.clone());
        }
        self.persist_scheduled()?;
        Ok(json!({ "task": task }))
    }

    pub fn scheduled_update(&self, id: &str, tid: &str, patch: &Value) -> ApiResult<Option<Value>> {
        let found: bool;
        {
            let mut store = self.store.write().unwrap();
            let Some(list) = store.get_mut(id).and_then(|v| v.as_array_mut()) else { return Ok(None); };
            let Some(task) = list.iter_mut().find(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid)) else { return Ok(None); };
            found = true;
            let to = match task.as_object_mut() { Some(o) => o, None => return Ok(None) };
            if let Some(Value::Bool(b)) = patch.get("enabled") {
                to.insert("enabled".into(), json!(b));
                to.remove("lastFiredKey");
            }
            if let Some(m) = as_str(patch.get("mode")) {
                if m == "live" || m == "fixed" {
                    to.insert("mode".into(), json!(m));
                    if m == "live" { to.insert("content".into(), json!("")); }
                }
            }
            if let Some(v) = as_str(patch.get("chatType")) { to.insert("chatType".into(), json!(if v == "group" {"group"} else {"direct"})); }
            if let Some(v) = as_str(patch.get("target")) { if !v.trim().is_empty() { to.insert("target".into(), json!(v.trim().chars().take(80).collect::<String>())); } }
            if let Some(v) = as_str(patch.get("note")) { to.insert("note".into(), json!(v.trim().chars().take(4000).collect::<String>())); }
            if let Some(v) = as_str(patch.get("content")) {
                let mode = to.get("mode").and_then(|v| v.as_str()).unwrap_or("fixed").to_string();
                let content = if mode == "live" { String::new() } else { v.trim().chars().take(4000).collect::<String>() };
                to.insert("content".into(), json!(content));
            }
            if let Some(r) = as_str(patch.get("repeat")) {
                if r == "once" || r == "daily" || r == "weekly" {
                    to.insert("repeat".into(), json!(r));
                    to.insert("date".into(), if r == "once" { json!(as_str(patch.get("date")).unwrap_or("")) } else { Value::Null });
                    if r == "weekly" { to.insert("weekday".into(), json!(patch.get("weekday").and_then(|v| v.as_i64()).unwrap_or(1).clamp(1, 7))); }
                }
            }
            let t = as_str(patch.get("time")).unwrap_or("");
            let b = t.as_bytes();
            if b.len() == 5 && b[2] == b':' { to.insert("time".into(), json!(t)); }
            if let Some(mid) = as_str(patch.get("modelId")) { to.insert("modelId".into(), json!(mid.trim())); }
        }
        if found { self.persist_scheduled()?; }
        Ok(if found { Some(self.get_task(id, tid).unwrap_or_default()) } else { None })
    }

    fn get_task(&self, id: &str, tid: &str) -> Option<Value> {
        self.list_for(id).into_iter().find(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid))
    }

    pub fn scheduled_delete(&self, id: &str, tid: &str) -> ApiResult<bool> {
        let mut removed = false;
        {
            let mut store = self.store.write().unwrap();
            if let Some(list) = store.get_mut(id).and_then(|v| v.as_array_mut()) {
                if let Some(idx) = list.iter().position(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid)) {
                    list.remove(idx);
                    removed = true;
                }
            }
        }
        if removed { self.persist_scheduled()?; }
        Ok(removed)
    }

    /// 调度器领取触发槽（P6b-3c-iii 用）：写 lastFiredKey 防重复触发。
    pub fn scheduled_mark_fired(&self, id: &str, tid: &str, key: &str) {
        {
            let mut store = self.store.write().unwrap();
            if let Some(task) = store.get_mut(id).and_then(|v| v.as_array_mut())
                .and_then(|list| list.iter_mut().find(|t| t.get("id").and_then(|x| x.as_str()) == Some(tid)))
            {
                task.as_object_mut().unwrap().insert("lastFiredKey".into(), json!(key));
            }
        }
        let _ = self.persist_scheduled();
    }

    /// 调度器回写执行结果：lastRun = { at, ok, detail, sent?, retryable, attempt }。
    /// retryable 仅用于「尚未粘贴/回车」的发送前失败补偿；attempt 从既有 lastRun 累加。
    pub fn scheduled_record_run(&self, id: &str, tid: &str, ok: bool, detail: &str, sent: Option<&str>, retryable: bool) {
        {
            let mut store = self.store.write().unwrap();
            if let Some(task) = store.get_mut(id).and_then(|v| v.as_array_mut())
                .and_then(|list| list.iter_mut().find(|t| t.get("id").and_then(|x| x.as_str()) == Some(tid)))
            {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
                let prev_attempt = task.get("lastRun").and_then(|r| r.get("attempt")).and_then(|v| v.as_i64()).unwrap_or(0);
                let mut run = json!({
                    "at": now, "ok": ok, "detail": detail,
                    "retryable": retryable, "attempt": prev_attempt + 1,
                });
                if let Some(sv) = sent {
                    run["sent"] = json!(sv);
                }
                task.as_object_mut().unwrap().insert("lastRun".into(), run);
            }
        }
        let _ = self.persist_scheduled();
    }

    /// 调度器读取任务列表快照（enabled 过滤由调用方做）。
    pub fn scheduled_all(&self, id: &str) -> Vec<Value> {
        self.list_for(id)
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    #[test]
    fn partial_patch_preserves_untouched_fields() {
        let existing = json!({
            "mode": "auto", "groupWhitelist": ["泛东亚地区无敌群", "F4"],
            "apiKey": "sk-old", "model": "sensenova-6.8-flash-lite", "directWhitelist": ["张三"]
        });
        // 事故场景复现：只提交 personaGroup 的人设保存补丁
        let merged = AppAiConfig::merge_partial_config(&existing, &json!({"personaGroup": "新语气"}));
        assert_eq!(merged["mode"], "auto", "mode 不得被部分补丁重置");
        assert_eq!(merged["groupWhitelist"].as_array().unwrap().len(), 2, "白名单不得被清空");
        assert_eq!(merged["apiKey"], "sk-old", "未传 apiKey 时保留");
        assert_eq!(merged["personaGroup"], "新语气");
        // 显式换 key / 清 key
        let m2 = AppAiConfig::merge_partial_config(&existing, &json!({"apiKey": "sk-new"}));
        assert_eq!(m2["apiKey"], "sk-new");
        let m3 = AppAiConfig::merge_partial_config(&existing, &json!({"clearApiKey": true}));
        assert_eq!(m3["apiKey"], "");
    }
}
