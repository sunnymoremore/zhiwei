//! GitHub 应用配置路由（ghforward P1 出口 + P2 账号保险库，adminOnly）。
//! 所有写操作只改 registry.json 的 settings 域，不落明文到日志，不影响其它 kind 的应用。
use crate::{
    auth::AdminUser,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{extract::{Path, State}, Json};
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

pub async fn accounts_list(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    Ok(Json(s.github.accounts_public(&id)))
}

pub async fn account_create(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    Ok(Json(s.github.account_create(&id, &body)?))
}

pub async fn account_update(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    Ok(Json(s.github.account_update(&id, &aid, &body)?.ok_or_else(|| ApiError::NotFound("账号不存在".into()))?))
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

pub async fn account_activate(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    Ok(Json(s.github.account_activate(&id, &aid)?.ok_or_else(|| ApiError::NotFound("账号不存在".into()))?))
}

pub async fn account_commands(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    check_github_app(&s, &id)?;
    let port = s.github.proxy_get(&id).get("port").and_then(|v| v.as_u64()).unwrap_or(7890) as u16;
    Ok(Json(s.github.account_commands(&id, &aid, port)?.ok_or_else(|| ApiError::NotFound("账号不存在".into()))?))
}
