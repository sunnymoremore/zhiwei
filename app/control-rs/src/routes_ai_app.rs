//! P6a-2：app 级 AI 配置路由（对齐 Node ai.ts 对应端点）。
//! config/personas = adminOnly；scheduled CRUD = authed + canAccess。
//! draft/send/check/unread/locate/run/ai-alerts 已在 P6b-3 全部落地（依赖容器/LLM 引擎）。
use crate::{
    auth::{AdminUser, CurrentUser},
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    response::sse::{Event, KeepAlive, Sse},
    Json,
};
use serde_json::{json, Value};
use std::sync::Arc;

fn check_app(s: &AppState, id: &str) -> ApiResult<()> {
    if s.apps.find(id).is_none() { return Err(ApiError::NotFound("应用不存在".into())); }
    Ok(())
}

// ---------- auto-reply config（adminOnly）----------
pub async fn auto_reply_config_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    Ok(Json(s.ai_app.config_public(&id)))
}

pub async fn auto_reply_config_post(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    Ok(Json(s.ai_app.config_save(&id, &body)?))
}

pub async fn auto_reply_personas(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    Ok(Json(crate::ai_app_config::AppAiConfig::personas()))
}

// ---------- scheduled（authed + canAccess）----------
fn require_access(s: &AppState, user_id: &str, id: &str) -> ApiResult<()> {
    let user = s.users.find_by_id(user_id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, id) { return Err(ApiError::Forbidden("无权访问该应用".into())); }
    Ok(())
}

pub async fn scheduled_list(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    Ok(Json(s.ai_app.scheduled_list(&id)))
}

pub async fn scheduled_create(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    let by = if current.0.username.is_empty() { current.0.id.clone() } else { current.0.username.clone() };
    Ok(Json(s.ai_app.scheduled_create(&id, &body, &by)?))
}

pub async fn scheduled_update(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path((id, tid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    match s.ai_app.scheduled_update(&id, &tid, &body)? {
        Some(t) => Ok(Json(json!({ "task": t }))),
        None => Err(ApiError::NotFound("任务不存在".into())),
    }
}

pub async fn scheduled_delete(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path((id, tid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    if !s.ai_app.scheduled_delete(&id, &tid)? { return Err(ApiError::NotFound("任务不存在".into())); }
    Ok(Json(json!({ "ok": true })))
}

// ---------- P6b-2：模型列表 / 验证（OpenAI 兼容，adminOnly）----------
/// POST /api/apps/{id}/auto-reply/models {baseURL?, apiKey?, model?}
pub async fn auto_reply_models(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    let conn = crate::llm::resolve_model_conn(&s.ai_settings, &s.ai_app, &id, "text")
        .ok_or_else(|| ApiError::BadRequest("尚未配置模型".into()))?;
    // 未保存的 baseURL/apiKey/model 可经 patch 直传（测试先行，key 不回传）
    let pick = |field: &str, cur: &str| -> String {
        body.get(field).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| cur.to_string())
    };
    let conn = crate::llm::ModelConn {
        base_url: pick("baseURL", &conn.base_url),
        api_key: pick("apiKey", &conn.api_key),
        model: pick("model", &conn.model),
        source: conn.source,
    };
    let (models, base) = crate::llm::list_models(&conn).await.map_err(ApiError::Internal)?;
    Ok(Json(json!({ "models": models, "baseURL": base })))
}

/// POST /api/apps/{id}/auto-reply/verify {baseURL?, apiKey?, model?}
pub async fn auto_reply_verify(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    let conn = crate::llm::resolve_model_conn(&s.ai_settings, &s.ai_app, &id, "verify")
        .ok_or_else(|| ApiError::BadRequest("尚未配置模型".into()))?;
    let pick = |field: &str, cur: &str| -> String {
        body.get(field).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| cur.to_string())
    };
    let conn = crate::llm::ModelConn {
        base_url: pick("baseURL", &conn.base_url),
        api_key: pick("apiKey", &conn.api_key),
        model: pick("model", &conn.model),
        source: conn.source,
    };
    Ok(Json(crate::llm::verify_model(&conn).await))
}

/// POST /api/apps/{id}/scheduled/compose {note, chatType?, target?, modelId?}
pub async fn scheduled_compose(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    let note = body
        .get("note")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().chars().take(4000).collect::<String>())
        .unwrap_or_default();
    if note.is_empty() {
        return Err(ApiError::BadRequest("请先描述要发送的内容".into()));
    }
    let chat_type = if body.get("chatType").and_then(|v| v.as_str()) == Some("group") { "group" } else { "direct" };
    let target = body.get("target").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let model_id = body.get("modelId").and_then(|v| v.as_str());
    let content = crate::llm::compose_scheduled_content(&s.ai_settings, &s.ai_app, &id, &note, chat_type, &target, model_id)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "content": content })))
}

// ---------- P6b-3a：会话名查询 / 审计历史 / 风格样本 / 学习风格 ----------

fn require_feature(s: &AppState, id: &str, feature: &str) -> ApiResult<()> {
    check_app(s, id)?;
    let inst = s.apps.find(id).unwrap();
    if !crate::apps::app_has_feature(inst.kind(), feature) {
        return Err(ApiError::BadRequest("该应用类型不支持此功能".into()));
    }
    Ok(())
}

/// GET /api/apps/{id}/contacts?q=&kind=（authed + canAccess）。非微信应用优雅降级为空数组。
pub async fn contacts(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    if inst.kind() != "wechat" {
        return Ok(Json(json!({ "items": [] })));
    }
    let kind = match q.get("kind").map(|s| s.as_str()) {
        Some("group") => "group",
        Some("direct") => "direct",
        _ => "",
    };
    let items = crate::read_strategy::query_contacts(&inst, q.get("q").map(|s| s.as_str()).unwrap_or(""), kind).await;
    Ok(Json(json!({ "items": items })))
}

/// GET /api/apps/{id}/auto-reply/history?contact=&q=&status=&limit=（adminOnly）。
pub async fn history_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    let limit = q.get("limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(200);
    let items = s.ai_history.query(&id, q.get("contact").map(|s| s.as_str()).unwrap_or(""), q.get("q").map(|s| s.as_str()).unwrap_or(""), q.get("status").map(|s| s.as_str()).unwrap_or(""), limit);
    Ok(Json(json!({
        "items": items,
        "summary": s.ai_history.summary(&id),
        "usage": s.ai_history.usage(&id),
    })))
}

/// DELETE /api/apps/{id}/auto-reply/history/{rid}（adminOnly）：删单条。
pub async fn history_delete_one(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, rid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    if !s.ai_history.delete_one(&id, &rid) {
        return Err(ApiError::NotFound("记录不存在或已删除".into()));
    }
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /api/apps/{id}/auto-reply/history?contact=（adminOnly）：按会话清空/全部清空。
pub async fn history_clear(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    let contact = q.get("contact").map(|v| v.trim().chars().take(120).collect::<String>()).unwrap_or_default();
    let removed = s.ai_history.clear(&id, &contact);
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

/// GET /api/apps/{id}/auto-reply/style-samples（adminOnly）。
pub async fn style_samples_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    Ok(Json(s.ai_style.get_style_sample_info(&id, &s.ai_history)))
}

/// POST /api/apps/{id}/auto-reply/style-samples {texts, contact?}（adminOnly）：批量补样本。
pub async fn style_samples_post(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    let mut texts: Vec<String> = Vec::new();
    if let Some(arr) = body.get("texts").and_then(|v| v.as_array()) {
        for x in arr {
            if let Some(t) = x.as_str() {
                texts.push(t.to_string());
                if texts.len() >= 200 {
                    break;
                }
            }
        }
    }
    let contact = body.get("contact").and_then(|v| v.as_str()).map(|v| v.trim().chars().take(80).collect::<String>()).unwrap_or_default();
    let added = s.ai_style.add_style_samples(&id, &texts, &contact);
    let mut out = s.ai_style.get_style_sample_info(&id, &s.ai_history);
    if let Some(obj) = out.as_object_mut() {
        obj.insert("added".into(), json!(added));
    }
    Ok(Json(out))
}

/// DELETE /api/apps/{id}/auto-reply/style-samples（adminOnly）：清空样本（保留档案）。
pub async fn style_samples_clear(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    check_app(&s, &id)?;
    s.ai_style.clear_style_samples(&id);
    Ok(Json(s.ai_style.get_style_sample_info(&id, &s.ai_history)))
}

/// POST /api/apps/{id}/auto-reply/learn-style {contact?}（adminOnly）：LLM 总结说话风格。
pub async fn learn_style(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    let contact = body.get("contact").and_then(|v| v.as_str()).map(|v| v.trim().to_string()).unwrap_or_default();
    match s.ai_style.learn_reply_style(&id, &contact, &s.ai_history, &s.ai_settings, &s.ai_app).await {
        Ok(v) => Ok(Json(v)),
        Err(e) => Err(ApiError::Internal(e.chars().take(300).collect::<String>())),
    }
}

// ---------- P6b-3b：未读通知（配置 / 手动检查 / SSE） ----------

fn require_notify_app(s: &AppState, user_id: &str, id: &str) -> ApiResult<crate::apps::AppRecord> {
    require_access(s, user_id, id)?;
    let inst = s.apps.find(id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    if !crate::apps::app_has_feature(inst.kind(), "notify") {
        return Err(ApiError::BadRequest("该应用类型不支持此功能".into()));
    }
    Ok(inst.clone())
}

/// GET /api/apps/{id}/unread/config（authed + canAccess，feature notify）。
pub async fn unread_config_get(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_notify_app(&s, &current.0.id, &id)?;
    let cfg = s.ai_settings.unread_notify_get();
    Ok(Json(json!({
        "enabled": cfg["enabled"],
        "pollSec": cfg["pollSec"],
        "byEnv": cfg["byEnv"],
        "hasUnread": crate::unread_notify::current_unread(&id),
    })))
}

/// POST /api/apps/{id}/unread/check（authed + canAccess）：手动立即探测一次，
/// 独立于后台轮询器（前端「检查未读」按钮触发）。
pub async fn unread_check(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let inst = require_notify_app(&s, &current.0.id, &id)?;
    Ok(Json(crate::unread_notify::poll_once(&s.ai_settings, &inst).await))
}

/// GET /api/apps/{id}/unread/events：SSE 事件流。httpOnly cookie 经 EventSource
/// 自动携带，复用现有鉴权；初始推当前态快照，之后轮询器驱动 unread 事件；
/// 每 25s 一条注释心跳防反向代理/浏览器掐空闲连接。
pub async fn unread_events(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Sse<impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>>>> {
    require_notify_app(&s, &current.0.id, &id)?;
    let rx = crate::unread_notify::add_sse_client(&id, crate::unread_notify::current_unread(&id));
    const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(25);
    let stream = futures_util::stream::unfold(rx, move |mut rx| async move {
        loop {
            match tokio::time::timeout(HEARTBEAT, rx.recv()).await {
                Err(_) => return Some((Ok(Event::default().comment("beat")), rx)),
                Ok(Ok(msg)) => {
                    return Some((Ok(Event::default().event("unread").data(msg.to_string())), rx));
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue, // 订阅者落后：跳过丢失批，继续推
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
            }
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

// ---------- P6b-3c-i：unread/locate（「● 新消息」角标点击 → 定位并打开最上方未读会话） ----------
// 管线：控件树护栏（确认框/锁定）→ 像素探测取最上方红点 → 控件树把像素 y 映射回会话列表项
// （得到会话名与更稳的行中心点击点）→ 聚焦微信窗口再点击。任一步不安全即返回 ok:false，绝不盲点。
pub async fn unread_locate(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let inst = require_notify_app(&s, &current.0.id, &id)?;
    let tree = crate::atspi::read_window_tree(&inst).await;
    if let Some(t) = &tree {
        if let Some(blocker) = crate::atspi::blocking_dialog_from_tree(t) {
            let short: String = blocker.chars().take(30).collect();
            return Ok(Json(json!({ "ok": false, "reason": format!("屏幕有未处理的确认框「{short}」，请先到桌面处理") })));
        }
        if crate::atspi::wechat_locked_from_tree(t) {
            return Ok(Json(json!({ "ok": false, "reason": "微信处于锁定状态，请先在手机微信解锁" })));
        }
    }

    let st = crate::unread_probe::probe_unread(&inst).await;
    if st.get("error").and_then(|v| v.as_str()).map(|s| !s.is_empty()).unwrap_or(false) {
        let e = st["error"].as_str().unwrap_or("").to_string();
        return Ok(Json(json!({ "ok": false, "reason": format!("未读检测失败：{e}") })));
    }
    let spots = st["spots"].as_array().cloned().unwrap_or_default();
    if spots.is_empty() {
        return Ok(Json(json!({ "ok": false, "reason": "未检测到未读红点（可能都已读了）" })));
    }
    let spot = &spots[0]; // probeUnread 已按 y 升序：最上方 = 最新未读
    let spot_y = spot["y"].as_i64().unwrap_or(0);

    let hit = tree.as_ref().and_then(|t| crate::atspi::session_item_at_y(t, spot_y));
    let point = hit.as_ref().map(|(_, p)| *p).unwrap_or(crate::atspi::TreePoint {
        x: spot["clickX"].as_i64().unwrap_or(0),
        y: spot["clickY"].as_i64().unwrap_or(0),
    });
    if !crate::atspi::is_safe_click_point(point, tree.as_ref()) {
        return Ok(Json(json!({ "ok": false, "reason": "定位点落在安全护栏外（标题栏/窗口外），已取消点击" })));
    }
    let cls = crate::docker_input::focus_chat_window(&inst.container_name, inst.kind()).await;
    if !cls.to_lowercase().contains("wechat") && !cls.to_lowercase().contains("weixin") {
        let cls_show = if cls.is_empty() { "空".to_string() } else { cls };
        return Ok(Json(json!({ "ok": false, "reason": format!("无法聚焦微信窗口（class={cls_show}）") })));
    }
    if !crate::docker_input::click_chat_in_list(&inst.container_name, point.x, point.y).await {
        return Ok(Json(json!({ "ok": false, "reason": "点击会话行失败，请到桌面手动查看" })));
    }
    let name = hit.as_ref().map(|(n, _)| n.clone()).unwrap_or_default();
    crate::journal::append_instance(
        &id,
        &format!(
            "[unread] 已按「● 新消息」定位到最上方未读会话{}（红点 y={spot_y}）",
            if name.is_empty() { String::new() } else { format!("「{name}」") }
        ),
    );
    Ok(Json(json!({
        "ok": true,
        "name": name,
        "count": st["badges"],
        "point": { "x": point.x, "y": point.y },
    })))
}

// ---------- P6b-3c-ii：draft/send/check（AI 辅助运行时引擎） ----------

fn take_control(s: &AppState, user_id: &str, username: &str, id: &str) -> ApiResult<()> {
    // 对齐 Node takeDesktopControl：他人正在控制时 409
    let viewer = None;
    if let Some(busy) = crate::pilot::take_desktop_control(user_id, username, id, viewer) {
        let mut e = ApiError::ApiError409("桌面控制锁被占用".into());
        if let Some(msg) = busy.get("error").and_then(|v| v.as_str()) {
            e = ApiError::ApiError409(msg.to_string());
        }
        return Err(e);
    }
    let _ = s;
    Ok(())
}

/// POST /api/apps/{id}/auto-reply/draft {userMessage?}：生成草稿（AT 优先 → 数据直读 → 截图 VLM）。
pub async fn auto_reply_draft(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    require_access(&s, &current.0.id, &id)?;
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    let user_message = body
        .get("userMessage")
        .and_then(|v| v.as_str())
        .map(|m| m.trim().chars().take(2000).collect::<String>())
        .filter(|m| !m.is_empty());
    match crate::auto_reply::draft_reply(&s, &inst, user_message.as_deref(), crate::auto_reply::DraftOpts { record_draft: true, expected_contact: None }).await {
        Ok(v) => Ok(Json(v)),
        Err(e) => Err(ApiError::Internal(e.chars().take(300).collect::<String>())),
    }
}

/// POST /api/apps/{id}/auto-reply/send {text, withEnter?}：填入草稿/直接发送（占用桌面控制锁）。
pub async fn auto_reply_send(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    require_access(&s, &current.0.id, &id)?;
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    take_control(&s, &current.0.id, &current.0.username, &id)?;
    let text = body.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let with_enter = body.get("withEnter").and_then(|v| v.as_bool()).unwrap_or(false);
    match crate::auto_reply::send_draft(&inst, &text, with_enter, crate::auto_reply::SendOpts { auto_tag: false, auto_focus: true, expected_contact: None }, &s.ai_settings, &s.ai_app).await {
        Ok((sent, active_class, text, tagged, tag_text)) => Ok(Json(json!({
            "sent": sent, "activeClass": active_class, "text": text, "tagged": tagged, "tagText": tag_text,
        }))),
        Err(e) => Err(ApiError::Internal(e.chars().take(300).collect::<String>())),
    }
}

/// POST /api/apps/{id}/auto-reply/check（adminOnly）：手动跑一轮 tick（忽略总开关，force=true）。
pub async fn auto_reply_check(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_feature(&s, &id, "ai")?;
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    let r = crate::auto_reply::auto_reply_tick(&s, &inst, true).await;
    Ok(Json(json!({
        "ran": r.ran, "sent": r.sent,
        "skipped": r.skipped, "error": r.error, "draft": r.draft,
    })))
}

/// GET /api/ai-alerts/events：AI 连续失败告警 SSE（对齐 Node /api/ai-alerts/events）。
pub async fn ai_alerts_events(
    current: CurrentUser,
) -> ApiResult<Sse<impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>>>> {
    let _ = &current;
    let rx = crate::ai_alert::add_alert_client();
    const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(25);
    let stream = futures_util::stream::unfold(rx, move |mut rx| async move {
        loop {
            match tokio::time::timeout(HEARTBEAT, rx.recv()).await {
                Err(_) => return Some((Ok(Event::default().comment("beat")), rx)),
                Ok(Ok(msg)) => return Some((Ok(Event::default().event("ai-alert").data(msg.to_string())), rx)),
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
            }
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// POST /api/ai-alerts/test（adminOnly）：测试告警（验证桌面通知管线）。
pub async fn ai_alerts_test(_admin: AdminUser) -> ApiResult<Json<Value>> {
    crate::ai_alert::broadcast_alert(json!({
        "instanceId": "",
        "instanceName": "测试应用",
        "kind": "reply",
        "reason": "这是一条测试告警，用于验证桌面通知是否生效。",
        "failures": 3,
        "at": chrono::Utc::now().timestamp_millis(),
    }));
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/scheduled/{tid}/run：立即执行一次定时发送（调试/补发）。
pub async fn scheduled_run(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path((id, tid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    require_access(&s, &current.0.id, &id)?;
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    let task = s
        .ai_app
        .scheduled_list(&id)
        .get("tasks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|t| t.get("id").and_then(|v| v.as_str()) == Some(tid.as_str()))
        .ok_or(ApiError::NotFound("任务不存在".into()))?;
    let r = crate::scheduled_send::run_scheduled_send(&s, &inst, &task, true).await;
    Ok(Json(r))
}
