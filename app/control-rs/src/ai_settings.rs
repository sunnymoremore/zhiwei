//! AI 全局配置域：对齐 Node `core/store/config.ts`。
//! 所有数据存于 registry.json 的 `settings` 顶层键下，与 users/apps 共享同一份文档（避免写回互相覆盖）。
//! adminOnly 端点；apiKey 永不出现在响应中，只返回 apiKeySet。
use crate::{
    error::{ApiError, ApiResult},
    registry::SharedRegistry,
};
use serde_json::{json, Value};
use std::sync::RwLock;

/// 从 baseURL/model 名推断能力标签（对齐 Node inferModelTags 的正则）。
fn infer_tags(base_url: &str, model: &str) -> Vec<&'static str> {
    let s = format!("{base_url} {model}").to_lowercase();
    // 视觉模型关键词：qwen-vl / gpt-4o / claude-3 / gemini / glm-4v / doubao-vision 等
    let vision_kw = [
        "vl", "vision", "vlm", "4o", "4.1", "o1", "o3", "o4", "gemini", "claude", "gpt-4",
        "llava", "internvl", "pixtral", "qwen-vl", "glm-4v", "step-1v", "seedream", "image",
    ];
    // doubao.*vision 是唯一需要正则的复合模式
    let doubao_vision = s.contains("doubao") && s.contains("vision");
    if vision_kw.iter().any(|k| s.contains(k)) || doubao_vision {
        vec!["vision", "text"]
    } else {
        vec!["text"]
    }
}

pub struct AiSettings {
    registry: SharedRegistry,
    /// 迁移期的运行时状态快照缓存（adaptive-poll GET 需要，Node 侧为 adaptiveUnread/adaptiveAuto.snapshot）。
    /// 本机无运行时探针，返回空 states —— 与 Node 冷启动（无实例探测）行为一致。
    _lock: RwLock<()>,
}

impl AiSettings {
    pub fn new(registry: SharedRegistry) -> Self {
        Self { registry, _lock: RwLock::new(()) }
    }

    /// 读 settings 子对象的某个键（缺省返回空对象）。
    fn settings(&self) -> Value {
        self.registry.get("settings").unwrap_or_else(|| json!({}))
    }

    /// 注册表目录（models + selection）原始数据（llm.rs 解析链用）。
    pub fn catalog(&self) -> (Vec<Value>, Value, String) {
        let s = self.settings();
        let r = s.get("modelRegistry");
        let models = r.and_then(|v| v.get("models")).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let selection = r.and_then(|v| v.get("selection")).cloned().unwrap_or_else(|| json!({}));
        let updated = r.and_then(|v| v.get("updatedAt")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        (models, selection, updated)
    }

    /// legacy 全局 aiModels 的明文 apiKey（仅服务端解析链使用，绝不出 API）。
    pub fn raw_global_api_key(&self) -> String {
        self.settings()
            .get("aiModels")
            .and_then(|v| v.get("apiKey"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    }

    /// 读-改-写 settings 的某个子键并原子落盘（闭包修改传入的 settings 对象）。
    fn mutate<F>(&self, f: F) -> ApiResult<()>
    where
        F: FnOnce(&mut Value),
    {
        let mut settings = self.settings();
        f(&mut settings);
        self.registry.set_and_persist("settings", settings)
    }

    /// 对外只读 settings（共享文件库配置端点等使用）。
    pub fn settings_public(&self) -> Value {
        self.settings()
    }

    /// 对外写 settings（读-改-写并原子落盘）。
    pub fn mutate_settings<F: FnOnce(&mut Value)>(&self, f: F) -> ApiResult<()> {
        self.mutate(f)
    }

    fn iso_now() -> String {
        // 对齐 Node new Date().toISOString()：UTC RFC3339 毫秒。
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        // 用 chrono 格式化（已在 P4 引入依赖）。
        chrono::DateTime::from_timestamp_millis(now)
            .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .unwrap_or_default()
    }

    fn uuid() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    // ---------- 全局模型配置（legacy aiModels）----------
    /// 脱敏：只返回 apiKeySet，绝不返回明文 key。
    pub fn public_global(&self) -> Value {
        let s = self.settings();
        let c = s.get("aiModels");
        let base = c.and_then(|v| v.get("baseURL")).and_then(|v| v.as_str()).unwrap_or("").trim();
        let api_key = c.and_then(|v| v.get("apiKey")).and_then(|v| v.as_str()).unwrap_or("");
        let models = c.and_then(|v| v.get("models"));
        let pick = |k: &str| models.and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let updated = c.and_then(|v| v.get("updatedAt")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        json!({
            "baseURL": base,
            "apiKeySet": !api_key.is_empty(),
            "models": { "text": pick("text"), "vision": pick("vision"), "verify": pick("verify") },
            "updatedAt": updated,
            "configured": !base.is_empty() && !api_key.trim().is_empty(),
        })
    }

    /// setGlobalModels：merge 语义；空 apiKey 清空（除非 clearApiKey），空用途串清除该用途。
    pub fn set_global(&self, body: &Value) -> ApiResult<Value> {
        let base = body.get("baseURL").and_then(|v| v.as_str());
        let api_key = body.get("apiKey").and_then(|v| v.as_str());
        let clear_key = body.get("clearApiKey").and_then(|v| v.as_bool()).unwrap_or(false);
        let models_patch = body.get("models").filter(|v| v.is_object());
        self.mutate(|settings| {
            let c = settings.as_object_mut().unwrap().entry("aiModels").or_insert_with(|| json!({}));
            if !c.is_object() { *c = json!({}); }
            let obj = c.as_object_mut().unwrap();
            let prev_base = obj.get("baseURL").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mut prev_models = obj.get("models").cloned().unwrap_or_else(|| json!({}));
            obj.insert("baseURL".into(), json!(base.map(|s| s.trim()).unwrap_or(&prev_base)));
            if clear_key {
                obj.insert("apiKey".into(), json!(""));
            } else if let Some(k) = api_key {
                if !k.trim().is_empty() { obj.insert("apiKey".into(), json!(k.trim())); }
            }
            if let Some(mp) = models_patch {
                let mo = prev_models.as_object_mut().unwrap();
                for k in ["text", "vision", "verify"] {
                    if let Some(v) = mp.get(k).and_then(|v| v.as_str()) {
                        let t = v.trim();
                        if t.is_empty() { mo.remove(k); } else { mo.insert(k.into(), json!(t)); }
                    }
                }
            }
            obj.insert("models".into(), prev_models);
            obj.insert("updatedAt".into(), json!(Self::iso_now()));
        })?;
        Ok(self.public_global())
    }

    // ---------- 模型注册表（modelRegistry）----------
    // catalog() 已上移为 pub（llm.rs 解析链复用）

    /// 脱敏注册表：models 里 apiKey → apiKeySet。
    pub fn public_registry(&self) -> Value {
        let (models, selection, updated) = self.catalog();
        let public: Vec<Value> = models.iter().map(|m| {
            json!({
                "id": m.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                "name": m.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                "baseURL": m.get("baseURL").and_then(|v| v.as_str()).unwrap_or(""),
                "apiKeySet": !m.get("apiKey").and_then(|v| v.as_str()).unwrap_or("").is_empty(),
                "model": m.get("model").and_then(|v| v.as_str()).unwrap_or(""),
                "note": m.get("note").and_then(|v| v.as_str()).unwrap_or(""),
                "tags": m.get("tags").cloned().unwrap_or_else(|| json!([])),
                "autoTagged": m.get("autoTagged").and_then(|v| v.as_bool()).unwrap_or(true),
                "createdAt": m.get("createdAt").and_then(|v| v.as_str()).unwrap_or(""),
            })
        }).collect();
        json!({
            "models": public,
            "selection": {
                "text": selection.get("text").and_then(|v| v.as_str()).unwrap_or(""),
                "vision": selection.get("vision").and_then(|v| v.as_str()).unwrap_or(""),
                "verify": selection.get("verify").and_then(|v| v.as_str()).unwrap_or(""),
            },
            "updatedAt": updated,
        })
    }

    pub fn add_model(&self, body: &Value) -> ApiResult<Value> {
        let base = body.get("baseURL").and_then(|v| v.as_str()).unwrap_or("").trim();
        let model = body.get("model").and_then(|v| v.as_str()).unwrap_or("").trim();
        if base.is_empty() || model.is_empty() {
            return Err(ApiError::BadRequest("请填写接口地址与模型名".into()));
        }
        let name_in = body.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
        let note = body.get("note").and_then(|v| v.as_str()).unwrap_or("").trim();
        let api_key = body.get("apiKey").and_then(|v| v.as_str()).unwrap_or("").trim();
        let tags_given = body.get("tags").and_then(|v| v.as_array());
        let auto_tagged_given = body.get("autoTagged").and_then(|v| v.as_bool());
        let tags: Vec<&str> = match &tags_given {
            Some(arr) => arr.iter().filter_map(|v| v.as_str()).filter(|t| ["vision", "text", "both"].contains(t)).collect(),
            None => infer_tags(base, model),
        };
        let tags = if tags.is_empty() { vec!["text"] } else { tags };
        let auto_tagged = auto_tagged_given.unwrap_or(true) && tags_given.is_none();
        let name = if name_in.is_empty() { crate::txt::trunc_chars(&model, 80) } else { crate::txt::trunc_chars(&name_in, 80) };
        let entry = json!({
            "id": Self::uuid(),
            "name": name,
            "baseURL": base.trim_end_matches('/'),
            "apiKey": api_key,
            "model": crate::txt::trunc_chars(&model, 200),
            "note": crate::txt::trunc_chars(&note, 500),
            "tags": tags,
            "autoTagged": auto_tagged,
            "createdAt": Self::iso_now(),
        });
        self.mutate(|settings| {
            let r = settings.as_object_mut().unwrap().entry("modelRegistry").or_insert_with(|| json!({}));
            if !r.is_object() { *r = json!({}); }
            let ro = r.as_object_mut().unwrap();
            let mut models = ro.get("models").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            models.push(entry.clone());
            ro.insert("models".into(), json!(models));
            ro.insert("updatedAt".into(), json!(Self::iso_now()));
        })?;
        Ok(self.public_registry())
    }

    pub fn update_model(&self, id: &str, body: &Value) -> ApiResult<Option<Value>> {
        let mut found = false;
        self.mutate(|settings| {
            let Some(r) = settings.get_mut("modelRegistry") else { return; };
            let Some(models) = r.get_mut("models").and_then(|v| v.as_array_mut()) else { return; };
            let Some(m) = models.iter_mut().find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id)) else { return; };
            found = true;
            let mo = match m.as_object_mut() { Some(o) => o, None => return };
            if let Some(v) = body.get("name").and_then(|v| v.as_str()) {
                mo.insert("name".into(), json!(v.trim().chars().take(80).collect::<String>()));
            }
            if let Some(v) = body.get("baseURL").and_then(|v| v.as_str()) {
                mo.insert("baseURL".into(), json!(v.trim().trim_end_matches('/')));
            }
            if let Some(v) = body.get("model").and_then(|v| v.as_str()) {
                mo.insert("model".into(), json!(v.trim().chars().take(200).collect::<String>()));
            }
            if let Some(v) = body.get("note").and_then(|v| v.as_str()) {
                mo.insert("note".into(), json!(v.trim().chars().take(500).collect::<String>()));
            }
            if body.get("clearApiKey").and_then(|v| v.as_bool()).unwrap_or(false) {
                mo.insert("apiKey".into(), json!(""));
            } else if let Some(v) = body.get("apiKey").and_then(|v| v.as_str()) {
                if !v.trim().is_empty() { mo.insert("apiKey".into(), json!(v.trim())); }
            }
            if let Some(arr) = body.get("tags").and_then(|v| v.as_array()) {
                let tags: Vec<&str> = arr.iter().filter_map(|v| v.as_str()).filter(|t| ["vision", "text", "both"].contains(t)).collect();
                mo.insert("tags".into(), json!(tags));
                mo.insert("autoTagged".into(), json!(false)); // 手动指定标签
            } else if body.get("baseURL").is_some() || body.get("model").is_some() {
                let auto = mo.get("autoTagged").and_then(|v| v.as_bool()).unwrap_or(true);
                if auto {
                    let b = mo.get("baseURL").and_then(|v| v.as_str()).unwrap_or("");
                    let mdl = mo.get("model").and_then(|v| v.as_str()).unwrap_or("");
                    mo.insert("tags".into(), json!(infer_tags(b, mdl)));
                }
            }
            r.as_object_mut().unwrap().insert("updatedAt".into(), json!(Self::iso_now()));
        })?;
        Ok(if found { Some(self.public_registry()) } else { None })
    }

    pub fn delete_model(&self, id: &str) -> ApiResult<bool> {
        let mut removed = false;
        self.mutate(|settings| {
            let Some(r) = settings.get_mut("modelRegistry") else { return; };
            let Some(models) = r.get_mut("models").and_then(|v| v.as_array_mut()) else { return; };
            if let Some(idx) = models.iter().position(|m| m.get("id").and_then(|v| v.as_str()) == Some(id)) {
                models.remove(idx);
                removed = true;
                // 清除指向该模型用途选择，避免悬空引用
                if let Some(sel) = r.get_mut("selection").and_then(|v| v.as_object_mut()) {
                    for k in ["text", "vision", "verify"] {
                        if sel.get(k).and_then(|v| v.as_str()) == Some(id) { sel.remove(k); }
                    }
                }
                r.as_object_mut().unwrap().insert("updatedAt".into(), json!(Self::iso_now()));
            }
        })?;
        Ok(removed)
    }

    pub fn set_selection(&self, body: &Value) -> ApiResult<Value> {
        self.mutate(|settings| {
            let r = settings.as_object_mut().unwrap().entry("modelRegistry").or_insert_with(|| json!({}));
            if !r.is_object() { *r = json!({}); }
            let ro = r.as_object_mut().unwrap();
            let ids: Vec<String> = ro.get("models").and_then(|v| v.as_array()).map(|a| {
                a.iter().filter_map(|m| m.get("id").and_then(|v| v.as_str()).map(str::to_string)).collect()
            }).unwrap_or_default();
            let sel = ro.entry("selection").or_insert_with(|| json!({}));
            let so = match sel.as_object_mut() { Some(o) => o, None => return };
            for k in ["text", "vision", "verify"] {
                if let Some(v) = body.get(k).and_then(|v| v.as_str()) {
                    if !v.is_empty() && ids.iter().any(|id| id == v) { so.insert(k.into(), json!(v)); }
                    else { so.remove(k); }
                }
            }
            ro.insert("updatedAt".into(), json!(Self::iso_now()));
        })?;
        Ok(self.public_registry())
    }

    pub fn infer_tags_public(&self, base_url: &str, model: &str) -> Value {
        json!({ "tags": infer_tags(base_url, model) })
    }

    // ---------- 开关配置 ----------
    pub fn unread_notify_get(&self) -> Value {
        let s = self.settings();
        let c = s.get("unreadNotify");
        let enabled_set = c.and_then(|v| v.get("enabled")).and_then(|v| v.as_bool());
        let poll = c.and_then(|v| v.get("pollSec")).and_then(|v| v.as_i64());
        // env 默认：ZW_UNREAD_NOTIFY=1 / ZW_UNREAD_POLL_SEC；本机无 env 时 false / 30。
        let env_on = std::env::var("ZW_UNREAD_NOTIFY").map(|v| v == "1").unwrap_or(false);
        let env_poll = std::env::var("ZW_UNREAD_POLL_SEC").ok().and_then(|v| v.parse::<i64>().ok()).map(|v| v.max(10)).unwrap_or(30);
        json!({
            "enabled": enabled_set.unwrap_or(env_on),
            "pollSec": poll.map(|v| v.clamp(10, 3600)).unwrap_or(env_poll),
            "byEnv": enabled_set.is_none(),
        })
    }

    pub fn unread_notify_set(&self, body: &Value) -> ApiResult<Value> {
        self.mutate(|settings| {
            let c = settings.as_object_mut().unwrap().entry("unreadNotify").or_insert_with(|| json!({}));
            if !c.is_object() { *c = json!({}); }
            let co = c.as_object_mut().unwrap();
            if let Some(v) = body.get("enabled").and_then(|v| v.as_bool()) { co.insert("enabled".into(), json!(v)); }
            if let Some(v) = body.get("pollSec") {
                let n = v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(30).clamp(10, 3600);
                co.insert("pollSec".into(), json!(n));
            }
        })?;
        Ok(self.unread_notify_get())
    }

    pub fn auto_reply_enabled_get(&self) -> Value {
        let s = self.settings();
        let set = s.get("autoReplyEnabled").and_then(|v| v.as_bool());
        let env_on = std::env::var("ZW_AUTO_REPLY").map(|v| v == "1").unwrap_or(false);
        json!({ "enabled": set.unwrap_or(env_on), "byEnv": set.is_none() })
    }

    pub fn auto_reply_enabled_set(&self, body: &Value) -> ApiResult<Value> {
        if let Some(v) = body.get("enabled").and_then(|v| v.as_bool()) {
            self.mutate(|settings| { settings.as_object_mut().unwrap().insert("autoReplyEnabled".into(), json!(v)); })?;
        }
        Ok(self.auto_reply_enabled_get())
    }

    pub fn adaptive_poll_get(&self) -> Value {
        let s = self.settings();
        let c = s.get("adaptivePoll");
        let enabled = c.and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(true);
        let profile = c.and_then(|v| v.get("profile")).and_then(|v| v.as_str()).unwrap_or("balanced");
        // states：本机无运行时探针，返回空对象（与 Node 冷启动、无实例探测一致）。
        json!({ "enabled": enabled, "profile": profile, "states": {} })
    }

    pub fn adaptive_poll_set(&self, body: &Value) -> ApiResult<Value> {
        // 对齐 Node：配置变更后清空各 app 自适应状态，新参数下立即收敛。
        crate::unread_notify::adaptive().reset_all();
        self.mutate(|settings| {
            let c = settings.as_object_mut().unwrap().entry("adaptivePoll").or_insert_with(|| json!({}));
            if !c.is_object() { *c = json!({}); }
            let co = c.as_object_mut().unwrap();
            let prev_enabled = co.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            let prev_profile = co.get("profile").and_then(|v| v.as_str()).unwrap_or("balanced").to_string();
            co.insert("enabled".into(), json!(body.get("enabled").and_then(|v| v.as_bool()).unwrap_or(prev_enabled)));
            co.insert("profile".into(), json!(body.get("profile").and_then(|v| v.as_str()).unwrap_or(&prev_profile)));
        })?;
        // Node 侧会 resetAll() 清空运行时状态；本机无状态可清。
        let mut r = self.adaptive_poll_get();
        if let Some(o) = r.as_object_mut() { o.remove("states"); }
        Ok(r)
    }
}
