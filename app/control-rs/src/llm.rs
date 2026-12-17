//! OpenAI 兼容模型调用（对齐 Node `ai/autoReply.ts` 的 compatFetch/verify 与
//! `ai/scheduled.ts` 的 chatCompletion）：
//! 端点归一化（补 /v1）、常见错误中文翻译、文本/视觉探测、模型列表。
use crate::ai_app_config::AppAiConfig;
use crate::ai_settings::AiSettings;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ModelConn {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub source: &'static str, // instance | global | registry
}

/// 注册表条目解析（对齐 findRegisteredModel / resolveRegisteredModel）。
fn find_registered_model(settings: &AiSettings, id: &str) -> Option<Value> {
    let (models, _, _) = settings.catalog();
    models.into_iter().find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id))
}

fn resolve_registered_model(settings: &AiSettings, purpose: &str) -> Option<Value> {
    let (models, selection, _) = settings.catalog();
    // 有显式用途选择则按 id 取
    if let Some(id) = selection.get(purpose).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        if let Some(m) = models.iter().find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id)) {
            return Some(m.clone());
        }
    }
    // 无显式选择按 tags 自动挑：verify 优先 vision，text/vision 各取含名者；兜底第一个
    let has_tag = |m: &Value, want: &str| {
        m.get("tags").and_then(|v| v.as_array()).map(|a| a.iter().any(|t| t.as_str() == Some(want))).unwrap_or(false)
    };
    match purpose {
        "verify" => models.iter().find(|m| has_tag(m, "vision")).cloned().or_else(|| models.first().cloned()),
        "text" => models.iter().find(|m| has_tag(m, "text")).cloned().or_else(|| models.first().cloned()),
        _ => models.iter().find(|m| has_tag(m, "vision")).cloned().or_else(|| models.first().cloned()),
    }
}

/// 模型连接解析链（对齐 resolveModelConn）：
/// app 显式 modelId（注册表）→ app 自带 key+URL+model → 注册表用途选择 → 全局 legacy → app 仅 key。
pub fn resolve_model_conn(settings: &AiSettings, ai_app: &AppAiConfig, inst_id: &str, purpose: &str) -> Option<ModelConn> {
    let cfg = ai_app.config_get(inst_id);
    let s = |k: &str| cfg.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    // 注册表优先：app 显式选择了注册表模型 id
    let model_id = s("modelId");
    if !model_id.is_empty() {
        if let Some(m) = find_registered_model(settings, &model_id) {
            return entry_conn(m, "registry");
        }
    }
    // legacy：app 自带完整三元组
    let (base, key, model) = (s("baseURL"), s("apiKey"), s("model"));
    if !key.is_empty() && !base.is_empty() && !model.is_empty() {
        return Some(ModelConn { base_url: base, api_key: key, model, source: "instance" });
    }
    // 注册表用途选择
    if let Some(m) = resolve_registered_model(settings, purpose) {
        if let Some(c) = entry_conn(m, "registry") {
            return Some(c);
        }
    }
    // legacy 全局配置
    let g = settings.public_global();
    let configured = g.get("configured").and_then(|v| v.as_bool()).unwrap_or(false);
    if configured {
        let gbase = g.get("baseURL").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let gkey = g.get("apiKeySet").map(|_| String::new()).unwrap_or_default();
        // public_global 不含明文 key，需从 settings 原文取
        let raw_key = raw_global_api_key(settings);
        let purpose_model = g.get("models").and_then(|m| m.get(purpose)).and_then(|v| v.as_str()).unwrap_or("");
        let text_model = g.get("models").and_then(|m| m.get("text")).and_then(|v| v.as_str()).unwrap_or("");
        let model = if !purpose_model.is_empty() { purpose_model } else if !text_model.is_empty() { text_model } else { model.as_str() };
        if !model.is_empty() {
            return Some(ModelConn { base_url: gbase, api_key: raw_key, model: model.to_string(), source: "global" });
        }
        let _ = gkey;
    }
    // app 只配了 key（URL/model 可能不完整也返回，对齐 Node 最后一档）
    if !key.is_empty() {
        return Some(ModelConn { base_url: base, api_key: key, model, source: "instance" });
    }
    None
}

fn entry_conn(m: Value, source: &'static str) -> Option<ModelConn> {
    let g = |k: &str| m.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let (base, key, model) = (g("baseURL"), g("apiKey"), g("model"));
    if key.is_empty() || base.is_empty() || model.is_empty() {
        return None;
    }
    Some(ModelConn { base_url: base, api_key: key, model, source })
}

fn raw_global_api_key(settings: &AiSettings) -> String {
    settings.raw_global_api_key()
}

// ---------- 端点归一化（对齐 endpoints()）：用户可能只填域名，缺 /v1 自动补 ----------
fn endpoints(base: &str, path: &str) -> Vec<String> {
    let b = base.trim_end_matches('/').trim_end_matches("/chat/completions").to_string();
    let mut list = vec![format!("{b}/{path}")];
    let has_version = b.rsplit('/').next().map(|seg| seg.starts_with('v') && seg[1..].chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
    if !has_version {
        list.push(format!("{b}/v1/{path}"));
    }
    list.sort();
    list.dedup();
    list
}

fn friendly_status(status: u16) -> &'static str {
    match status {
        401 | 403 => "API Key 无效或无权限",
        402 => "API 账户余额不足或额度用尽",
        429 => "调用频率/额度超限",
        404 => "接口路径不存在（检查接口地址是否含 /v1）",
        _ => "",
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .unwrap_or_default()
}

/// OpenAI 兼容请求（对齐 compatFetch）：两个候选端点逐试；错误翻译为中文。
pub async fn compat_fetch(conn: &ModelConn, path: &str, body: Option<Value>, timeout_secs: u64) -> Result<Value, String> {
    if conn.api_key.is_empty() {
        return Err("请先保存 API Key（设置 → AI 辅助）".into());
    }
    let cli = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("{e}"))?;
    let mut last = "接口不可达".to_string();
    for url in endpoints(&conn.base_url, path) {
        let req = match &body {
            None => cli.get(&url),
            Some(b) => cli.post(&url).json(b),
        };
        let req = req
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", conn.api_key));
        match req.send().await {
            Ok(res) => {
                let status = res.status().as_u16();
                let raw = res.text().await.unwrap_or_default();
                if status >= 400 {
                    let friendly = friendly_status(status);
                    last = if friendly.is_empty() { format!("{status}：{}", crate::txt::trunc_chars(&raw, 120)) } else { format!("{status}：{friendly}：{}", crate::txt::trunc_chars(&raw, 120)) };
                    continue;
                }
                return Ok(serde_json::from_str(&raw).unwrap_or_else(|_| json!({})));
            }
            Err(e) => last = crate::txt::trunc_chars(&format!("{e}"), 160),
        }
    }
    Err(last)
}

/// 提取回答文本（对齐 answerText）：content 字符串/分段数组 + reasoning_content 兜底。
pub fn answer_text(json: &Value) -> String {
    let m = json.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("message"));
    let mut s = flatten_text(m.and_then(|m| m.get("content")));
    if s.is_empty() {
        for field in ["reasoning_content", "reasoning"] {
            if let Some(rc) = m.and_then(|m| m.get(field)).and_then(|v| v.as_str()) {
                if let Some(line) = rc.lines().find(|l| !l.trim().is_empty()) {
                    s = line.trim().to_string();
                    break;
                }
            }
        }
    }
    s
}

fn flatten_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

// ---------- 视觉探测图（对齐 makeProbePng）：64x64 红蓝棋盘，自产 PNG ----------
pub fn make_probe_png() -> String {
    const W: u32 = 64;
    const H: u32 = 64;
    // PNG chunk 组装
    let crc_table: [u32; 256] = {
        let mut t = [0u32; 256];
        let mut n = 0usize;
        while n < 256 {
            let mut c = n as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 { 0xedb88320 ^ (c >> 1) } else { c >> 1 };
                k += 1;
            }
            t[n] = c;
            n += 1;
        }
        t
    };
    let crc32 = |data: &[u8]| -> u32 {
        let mut c = 0xffffffffu32;
        for b in data {
            c = crc_table[((c ^ *b as u32) & 0xff) as usize] ^ (c >> 8);
        }
        c ^ 0xffffffff
    };
    let chunk = |ty: &str, data: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = ty.as_bytes().to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
        out
    };
    // 原始行数据：每行前 filter byte 0 + RGB
    let mut raw = vec![0u8; (H as usize) * (1 + W as usize * 3)];
    for y in 0..H {
        let off = (y as usize) * (1 + W as usize * 3);
        for x in 0..W {
            let red = ((x >> 3) + (y >> 3)) % 2 == 0;
            let p = off + 1 + (x as usize) * 3;
            raw[p] = 255;
            raw[p + 1] = if red { 0 } else { 255 };
            raw[p + 2] = 0;
        }
    }
    let mut ihdr = vec![0u8; 13];
    ihdr[0..4].copy_from_slice(&W.to_be_bytes());
    ihdr[4..8].copy_from_slice(&H.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // truecolor RGB
    // deflate（flate2 已在依赖里）
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    let _ = std::io::Write::write_all(&mut enc, &raw);
    let idat = enc.finish().unwrap_or_default();
    let mut png = vec![0x89u8, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    png.extend_from_slice(&chunk("IHDR", &ihdr));
    png.extend_from_slice(&chunk("IDAT", &idat));
    png.extend_from_slice(&chunk("IEND", &[]));
    format!("data:image/png;base64,{}", crate::docker_input::base64_encode(&png))
}

// ---------- 模型列表（对齐 listAutoReplyModels） ----------
pub async fn list_models(conn: &ModelConn) -> Result<(Vec<String>, String), String> {
    let json = compat_fetch(conn, "models", None, 20).await?;
    let mut models: Vec<String> = json
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    if let Some(s) = m.as_str() {
                        Some(s.to_string())
                    } else {
                        m.get("id").and_then(|v| v.as_str()).map(|s| s.to_string())
                    }
                })
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if models.is_empty() {
        return Err("接口未返回模型列表；需兼容 OpenAI GET /v1/models".into());
    }
    models.sort();
    models.dedup();
    Ok((models, conn.base_url.clone()))
}

// ---------- 模型验证（对齐 verifyAutoReplyModel）：文本 + 1x1 测试图视觉探测 ----------
pub async fn verify_model(conn: &ModelConn) -> Value {
    let started = std::time::Instant::now();
    let mut text_ok = false;
    let mut text_err: Option<String> = None;
    let mut vision_ok = false;
    let mut vision_err: Option<String> = None;
    match compat_fetch(
        conn,
        "chat/completions",
        // 修复：思考型模型（sensenova-6.8-flash-lite 等）先烧 reasoning，128 预算必被
        // length 截断致 content 空=误判不可用。预算 512 + enable_thinking=false（商汤/Qwen 系
        // 兼容字段，其他家通常忽略）+ answer_text 兜底取 reasoning 首行。
        Some(json!({ "model": conn.model, "messages": [{ "role": "user", "content": "只回复 OK" }], "temperature": 0, "max_tokens": 512, "enable_thinking": false })),
        30,
    )
    .await
    {
        Ok(j) => {
            if answer_text(&j).trim().is_empty() {
                text_err = Some("接口返回内容为空".into());
            } else {
                text_ok = true;
            }
        }
        Err(e) => text_err = Some(e.chars().take(200).collect()),
    }
    let probe = make_probe_png();
    match compat_fetch(
        conn,
        "chat/completions",
        Some(json!({
            "model": conn.model,
            "messages": [{ "role": "user", "content": [
                { "type": "text", "text": "这是一张测试图片。看图后只回复 OK。" },
                { "type": "image_url", "image_url": { "url": probe } },
            ]}],
            "temperature": 0,
            "max_tokens": 512,
            "enable_thinking": false,
        })),
        30,
    )
    .await
    {
        Ok(j) => {
            if answer_text(&j).trim().is_empty() {
                vision_err = Some("接口返回内容为空".into());
            } else {
                vision_ok = true;
            }
        }
        Err(e) => vision_err = Some(e.chars().take(200).collect()),
    }
    let vision_error = vision_err.clone().unwrap_or_default();
    let probe_issue = !vision_ok
        && ["must be larger", "failed to process", "image size", "dimension", "base64"]
            .iter()
            .any(|k| vision_error.to_lowercase().contains(&k.to_lowercase()));
    let hint = if !text_ok {
        "文本调用失败：请检查接口地址、API Key 与模型名"
    } else if vision_ok {
        "文本与视觉均可用，可直接用截图识别（支持全自动）"
    } else if probe_issue {
        "文本可用，但测试图未被该接口接受（不一定是模型不支持视觉）；可手动填消息验证"
    } else {
        "文本可用但视觉不可用：此模型不能读截图，请换视觉模型（VLM，如 qwen3-vl-plus），或手动填写对方消息"
    };
    json!({
        "model": conn.model,
        "baseURL": conn.base_url,
        "textOk": text_ok,
        "visionOk": vision_ok,
        "textError": text_err,
        "visionError": vision_err,
        "latencyMs": started.elapsed().as_millis() as u64,
        "hint": hint,
    })
}

// ---------- 定时撰写（对齐 chatCompletion + composeScheduledContent） ----------
pub async fn chat_completion(
    conn: &ModelConn,
    prompt: &str,
    image: Option<&[u8]>,
    web_search: bool,
    system_prompt: Option<&str>,
) -> Result<String, String> {
    let mut content = vec![json!({ "type": "text", "text": prompt })];
    if let Some(img) = image {
        content.push(json!({ "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{}", crate::docker_input::base64_encode(img)) } }));
    }
    let url = format!("{}/chat/completions", conn.base_url.trim_end_matches('/'));
    let mut messages = Vec::new();
    if let Some(sp) = system_prompt {
        messages.push(json!({ "role": "system", "content": sp }));
    }
    messages.push(json!({ "role": "user", "content": content }));
    let mut body = json!({ "model": conn.model, "messages": messages, "temperature": 0.4, "max_tokens": 1200 });
    // 百炼/DashScope 兼容模式 body 顶层 enable_search（非标准参数，兼容模式外会 400 → 降级重试）
    let is_dash = conn.base_url.to_lowercase().contains("dashscope") || conn.base_url.to_lowercase().contains("aliyuncs.com");
    if web_search && is_dash && image.is_none() {
        body.as_object_mut().unwrap().insert("enable_search".into(), json!(true));
    }
    let cli = reqwest::Client::builder()
        .timeout(Duration::from_secs(120)) // 联网搜索比纯生成慢
        .build()
        .map_err(|e| format!("{e}"))?;
    let do_fetch = |b: Value| {
        cli.post(&url)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", conn.api_key))
            .json(&b)
            .send()
    };
    let mut res = do_fetch(body.clone()).await.map_err(|e| format!("{e}"))?;
    if res.status().as_u16() == 400 && body.get("enable_search").is_some() {
        body.as_object_mut().unwrap().remove("enable_search");
        res = do_fetch(body).await.map_err(|e| format!("{e}"))?;
    }
    let status = res.status().as_u16();
    let raw = res.text().await.unwrap_or_default();
    if status >= 400 {
        return Err(format!("模型接口返回 {status}：{}", crate::txt::trunc_chars(&raw, 200)));
    }
    let json: Value = serde_json::from_str(&raw).map_err(|_| "模型返回不是 JSON".to_string())?;
    Ok(answer_text(&json))
}

/// 定时消息撰写（对齐 composeScheduledContent）：服务端抓实时数据进 prompt，
/// 硬性规则禁止模型编数字；剥首尾引号、截 4000。
pub async fn compose_scheduled_content(
    settings: &AiSettings,
    ai_app: &AppAiConfig,
    inst_id: &str,
    note: &str,
    chat_type: &str,
    target: &str,
    model_id: Option<&str>,
) -> Result<String, String> {
    // 任务级 modelId（注册表 id）优先，其次 app/全局配置链
    let conn = model_conn_with_task_id(settings, ai_app, inst_id, model_id)
        .ok_or("尚未配置模型（系统管理员在「桌面设置 → AI 辅助」或「系统管理 → 模型管理」里配置后即可使用）")?;
    let now = crate::zwtime::now();
    let stamp = now.format("%Y-%m-%d %H:%M").to_string();
    // 服务端抓真实数据（行情+天气）；模型只组织语言，绝不自己填数字
    let quotes = crate::market::fetch_realtime_data(note).await;
    let data_ctx = crate::market::format_realtime_context(&quotes);

    let system_prompt = format!(
        "你是消息撰写助手，帮用户把一句话需求写成一条可直接发到聊天里的消息正文。\n{}\n硬性规则：\n- 只能使用 user 消息里【实时数据】块提供的数字，禁止编造、推算、凭记忆填写任何数值；\n- 数据块里没有的类别，按上面的规则写\"暂未获取到…\"，不要用看似合理的假数字填充；\n- 只输出消息正文本身，不解释、不加引号、不用 markdown 代码块、不加\"此内容由AI整理\"之类落款；\n- 保持用户要求的语气（正式/口语/简洁），长度适中。",
        crate::market::DATA_SOURCE_CATALOG
    );
    let user_prompt = format!(
        "现在是 {stamp}。这是发{}的消息{}。\n{}用户的要求：{note}",
        if chat_type == "group" { "到群里" } else { "给个人的" },
        if target.is_empty() { String::new() } else { format!("（对象：{target}）") },
        if data_ctx.is_empty() {
            "【实时数据】本次未抓取到描述里涉及的数据；凡涉及时效数值，一律写\"暂未获取到实时数据\"，绝不编造。\n\n".to_string()
        } else {
            format!("{data_ctx}\n\n")
        }
    );
    let out = chat_completion(&conn, &user_prompt, None, true, Some(&system_prompt)).await?;
    let out = out.trim();
    if out.is_empty() {
        return Err("模型返回为空".into());
    }
    // 剥首尾成对引号
    let bytes = out.as_bytes();
    let stripped = if bytes.len() >= 2
        && (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"'
            || out.starts_with('\u{201c}') && out.ends_with('\u{201d}'))
    {
        &out[1..out.len() - 1]
    } else {
        out
    };
    Ok(stripped.chars().take(4000).collect())
}

fn model_conn_with_task_id(settings: &AiSettings, ai_app: &AppAiConfig, inst_id: &str, model_id: Option<&str>) -> Option<ModelConn> {
    // 任务级 modelId：注册表里有完整三元组则直接用（对齐 scheduled.modelConn）
    if let Some(mid) = model_id.filter(|s| !s.trim().is_empty()) {
        if let Some(m) = find_registered_model(settings, mid.trim()) {
            if let Some(c) = entry_conn(m, "registry") {
                return Some(c);
            }
        }
    }
    resolve_model_conn(settings, ai_app, inst_id, "text")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docker_input::base64_decode;

    #[test]
    fn endpoints_normalization() {
        // 标准带 /v1：只有一个候选
        assert_eq!(endpoints("https://api.example.com/v1", "models"), vec!["https://api.example.com/v1/models"]);
        // 裸域名：补 /v1
        let e = endpoints("https://api.example.com", "models");
        assert_eq!(e, vec!["https://api.example.com/models", "https://api.example.com/v1/models"]);
        // 用户把完整端点粘进 baseURL
        assert_eq!(endpoints("https://api.example.com/v1/chat/completions", "models"), vec!["https://api.example.com/v1/models"]);
    }

    #[test]
    fn answer_text_shapes() {
        let j = json!({ "choices": [{ "message": { "content": "OK" } }] });
        assert_eq!(answer_text(&j), "OK");
        let j2 = json!({ "choices": [{ "message": { "content": [
            { "type": "text", "text": "a" }, { "type": "text", "text": "b" }
        ] } }] });
        assert_eq!(answer_text(&j2), "ab");
        // reasoning 模型空 content
        let j3 = json!({ "choices": [{ "message": { "content": "", "reasoning_content": "思考 OK" } }] });
        assert_eq!(answer_text(&j3), "思考 OK");
    }

    #[test]
    fn probe_png_is_valid() {
        let data_url = make_probe_png();
        assert!(data_url.starts_with("data:image/png;base64,"));
        let bytes = base64_decode(&data_url["data:image/png;base64,".len()..]).unwrap();
        assert_eq!(&bytes[..8], &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
        // 能被系统 png 工具/解码验证尺寸（IHDR 宽高 64x64）
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        assert_eq!((w, h), (64, 64));
    }
}

#[cfg(test)]
mod thinking_probe_tests {
    use super::*;

    #[test]
    fn answer_text_falls_back_to_reasoning_when_content_empty() {
        // 思考型模型典型响应：content 空（预算被 reasoning 吃光）→ 兜底取 reasoning 首个非空行
        let j = serde_json::json!({"choices":[{"message":{"content":"","reasoning":"用户要求只回复 OK。\nOK","finish_reason":"length"}}]});
        // 兜底语义=非空即判可用（取首个非空行，长度截断不影响探测目的）
        assert!(!answer_text(&j).trim().is_empty());
        // reasoning_content 变体同样兜底
        let j2 = serde_json::json!({"choices":[{"message":{"content":null,"reasoning_content":"嗯。\n可以"}}]});
        assert!(!answer_text(&j2).is_empty());
        // content 正常时优先 content
        let j3 = serde_json::json!({"choices":[{"message":{"content":"好","reasoning":"啰哩啰嗦"}}]});
        assert_eq!(answer_text(&j3), "好");
    }
}
