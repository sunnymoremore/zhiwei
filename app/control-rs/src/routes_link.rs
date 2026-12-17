//! 链接提醒端点（切流补齐，对齐 Node `http/routes/ai.ts` link-prompt 段）：
//!   GET  /api/apps/{id}/link-prompt/events   —— SSE 事件流（link-found）
//!   GET  /api/apps/{id}/link-prompt/status   —— 在线订阅者数
//!   POST /api/apps/{id}/link-prompt/dismiss  —— 用户点「忽略」（一次性 token 作废）
//!   POST /api/apps/{id}/link-prompt/confirm  —— 用户点「用 Chromium 打开」
//! 权限：authed + canAccess；events/status/dismiss/confirm 均需应用具备 link 特性。
use crate::{
    auth::CurrentUser,
    error::{ApiError, ApiResult},
    link_prompt,
    pilot,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    response::sse::{Event, KeepAlive, Sse},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct IdParam {
    pub id: String,
}

fn find_link_app(s: &AppState, current: &CurrentUser, id: &str) -> ApiResult<crate::apps::AppRecord> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    if !crate::apps::app_has_feature(inst.kind(), "link") {
        return Err(ApiError::BadRequest("该应用不支持链接检测".into()));
    }
    Ok(inst)
}

fn viewer_of(headers: &axum::http::HeaderMap, q: &HashMap<String, String>) -> Option<String> {
    q.get("viewer").cloned()
        .or_else(|| headers.get("x-zhiwei-viewer").and_then(|v| v.to_str().ok().map(String::from)))
}

/// GET /api/apps/{id}/link-prompt/events —— SSE 事件流（对齐 Node addLinkPromptClient）。
pub async fn link_events(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<Sse<impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>>>> {
    let _inst = find_link_app(&s, &current, &id)?;
    let rx = link_prompt::add_client(&id);
    const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(25);
    let stream = futures_util::stream::unfold(rx, move |mut rx| async move {
        loop {
            match tokio::time::timeout(HEARTBEAT, rx.recv()).await {
                Err(_) => return Some((Ok(Event::default().comment("beat")), rx)),
                Ok(Ok(msg)) => {
                    return Some((Ok(Event::default().event("link-found").data(msg.to_string())), rx));
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return None,
            }
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// GET /api/apps/{id}/link-prompt/status —— 在线订阅者数。
pub async fn link_status(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<Json<Value>> {
    let _inst = find_link_app(&s, &current, &id)?;
    Ok(Json(json!({ "subscribers": link_prompt::client_count(&id) })))
}

#[derive(Debug, Deserialize)]
pub struct TokenBody {
    pub token: String,
}

/// POST /api/apps/{id}/link-prompt/dismiss —— 用户点「忽略」。
pub async fn link_dismiss(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(IdParam { id }): Path<IdParam>,
    Json(body): Json<TokenBody>,
) -> ApiResult<Json<Value>> {
    let _inst = find_link_app(&s, &current, &id)?;
    Ok(Json(json!({ "ok": link_prompt::dismiss_link_prompt(&body.token, &id) })))
}

/// POST /api/apps/{id}/link-prompt/confirm —— 用户点「用 Chromium 打开」。
pub async fn link_confirm(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(IdParam { id }): Path<IdParam>,
    headers: axum::http::HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    Json(body): Json<TokenBody>,
) -> ApiResult<Json<Value>> {
    let _inst = find_link_app(&s, &current, &id)?;
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&current.0.id, &current.0.username, &id, viewer.as_deref()) {
        return Err(ApiError::Raw(axum::http::StatusCode::CONFLICT, busy));
    }
    let result = link_prompt::confirm_link_prompt(&body.token, &id, &s).await
        .map_err(|e| ApiError::Raw(axum::http::StatusCode::BAD_REQUEST, json!({ "ok": false, "error": e })))?;
    Ok(Json(result))
}
