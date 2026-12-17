//! P6a：AI 全局配置域路由（adminOnly），对齐 Node `http/routes/ai.ts` 中的 admin 配置端点。
//! 不含依赖容器/LLM/SSE 的运行时端点（those 属 P6b，需 NAS 环境）。
use crate::{
    auth::AdminUser,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde_json::Value;
use std::sync::Arc;

/// 全局模型配置（legacy aiModels），脱敏。
pub async fn admin_ai_models_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.public_global()))
}

pub async fn admin_ai_models_post(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.set_global(&body)?))
}

/// ai-models 连通性测试（P6b-2）：复用「先测后存」能力，用前端提供的未保存参数直探（不落盘）。
/// 未重录 key 时用已存的全局 key（前端拿不到明文回传）。body.id 仅作读取默认配置的载体。
pub async fn admin_ai_models_verify(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let id = body.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let conn = crate::llm::resolve_model_conn(&s.ai_settings, &s.ai_app, id, "verify")
        .ok_or_else(|| ApiError::BadRequest("尚未配置模型".into()))?;
    let pick = |field: &str, cur: &str| -> String {
        body.get(field).and_then(|v| v.as_str()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| cur.to_string())
    };
    let conn = crate::llm::ModelConn {
        base_url: pick("baseURL", &conn.base_url),
        api_key: pick("apiKey", &conn.api_key),
        model: pick("model", &conn.model),
        source: conn.source,
    };
    Ok(Json(crate::llm::verify_model(&conn).await))
}

/// 模型注册表，脱敏。
pub async fn admin_models_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.public_registry()))
}

pub async fn admin_models_post(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.add_model(&body)?))
}

pub async fn admin_model_patch(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(mid): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    match s.ai_settings.update_model(&mid, &body)? {
        Some(v) => Ok(Json(v)),
        None => Err(ApiError::NotFound("模型不存在".into())),
    }
}

pub async fn admin_model_delete(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(mid): Path<String>,
) -> ApiResult<Json<Value>> {
    if !s.ai_settings.delete_model(&mid)? {
        return Err(ApiError::NotFound("模型不存在".into()));
    }
    Ok(Json(s.ai_settings.public_registry()))
}

pub async fn admin_models_selection(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.set_selection(&body)?))
}

pub async fn admin_models_verify(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let app_id = body.get("appId").and_then(|v| v.as_str()).unwrap_or("");
    let conn = crate::llm::resolve_model_conn(&s.ai_settings, &s.ai_app, app_id, "verify")
        .ok_or_else(|| ApiError::BadRequest("尚未配置模型".into()))?;
    let pick = |field: &str, cur: &str| -> String {
        body.get(field).and_then(|v| v.as_str()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| cur.to_string())
    };
    let mut conn = crate::llm::ModelConn {
        base_url: pick("baseURL", &conn.base_url),
        api_key: pick("apiKey", &conn.api_key),
        model: pick("model", &conn.model),
        source: conn.source,
    };
    // 未重输密钥时，回退到已注册模型的保存密钥（前端从不回传明文）。
    if body.get("apiKey").and_then(|v| v.as_str()).map(|v| v.trim().is_empty()).unwrap_or(true) {
        if let Some(mid) = body.get("id").and_then(|v| v.as_str()) {
            if let Some(m) = s.ai_settings.catalog().0.into_iter().find(|m| m.get("id").and_then(|v| v.as_str()) == Some(mid)) {
                if let Some(k) = m.get("apiKey").and_then(|v| v.as_str()) {
                    if !k.is_empty() { conn.api_key = k.to_string(); }
                }
            }
        }
    }
    Ok(Json(crate::llm::verify_model(&conn).await))
}

pub async fn admin_models_infer_tags(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Query(q): Query<Value>,
) -> ApiResult<Json<Value>> {
    let base = q.get("baseURL").and_then(|v| v.as_str()).unwrap_or("");
    let model = q.get("model").and_then(|v| v.as_str()).unwrap_or("");
    Ok(Json(s.ai_settings.infer_tags_public(base, model)))
}

pub async fn admin_unread_notify(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.unread_notify_set(&body)?))
}

pub async fn admin_auto_reply_enabled(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.auto_reply_enabled_set(&body)?))
}

pub async fn admin_adaptive_poll_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.adaptive_poll_get()))
}

pub async fn admin_adaptive_poll_post(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    Ok(Json(s.ai_settings.adaptive_poll_set(&body)?))
}
