//! GitHub 应用配置路由（ghforward P1 出口 + P2 账号密码，adminOnly）。
//! 所有写操作只改 registry.json 的 settings 域，不落明文到日志，不影响其它 kind 的应用。
//! 账号密码接口统一带 Cache-Control: no-store，禁止浏览器/代理缓存响应。
use crate::{
    auth::AdminUser,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Path, State},
    http::header,
    Json,
};
use serde_json::{json, Value};
use std::sync::Arc;

fn check_github_app(s: &AppState, id: &str) -> ApiResult<()> {
    let inst = s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    if inst.kind() != "github" {
        return Err(ApiError::BadRequest("GitHub 设置仅适用于 GitHub 应用".into()));
    }
    Ok(())
}

pub async fn proxy_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    Ok(Json(s.github.proxy_public(&id)))
}

pub async fn proxy_save(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    let saved = s.github.proxy_save(&id, &body)?;
    crate::journal::append_panel("INFO", &format!("[github] 更新应用 {} 出口配置（enabled={}）", id, saved["enabled"]));
    Ok(Json(saved))
}

fn no_store() -> [(header::HeaderName, &'static str); 1] {
    [(header::CACHE_CONTROL, "no-store")]
}

pub async fn accounts_list(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    Ok((no_store(), Json(s.github.accounts_public(&id))))
}

pub async fn account_create(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    Ok((no_store(), Json(s.github.account_create(&id, &body)?)))
}

pub async fn account_update(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let acc = s.github.account_update(&id, &aid, &body)?.ok_or_else(|| ApiError::NotFound("账号不存在".into()))?;
    Ok((no_store(), Json(acc)))
}

pub async fn account_delete(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    if !s.github.account_delete(&id, &aid)? {
        return Err(ApiError::NotFound("账号不存在".into()));
    }
    Ok(Json(json!({ "ok": true })))
}
