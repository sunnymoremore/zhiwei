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

/// 在 GitHub 登录页一键填入账号密码 / 一键提交登录 / 双因子验证码。
/// 密码与 TOTP 密钥只经 docker exec stdin 送进 guest 的 CDP 辅助脚本，不进命令行、环境变量、日志或前端响应。
/// 若页面进入 2FA 且未配置自动 TOTP 密钥，返回 `needsOtp: true` 让前端弹框要求手动输入 6 位码。
pub async fn account_login(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let acc = s.github.account_secret(&id, &aid).ok_or_else(|| ApiError::NotFound("账号不存在".into()))?;
    let username = acc.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let password = acc.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if password.is_empty() {
        return Err(ApiError::BadRequest("该账号未保存密码，请先在 GitHub 设置里填写账号密码".into()));
    }
    let submit = body.get("submit").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut otp = body
        .get("otp")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(16)
        .collect::<String>();
    if otp.is_empty() && submit {
        // 若账号保存了 TOTP 密钥（Google Authenticator 设置密钥），后端本地算当前 6 位码，密钥不进 guest。
        if let Some(secret) = acc.get("totpSecret").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            otp = crate::github_config::totp_code(secret, chrono::Utc::now().timestamp()).unwrap_or_default();
        }
    }
    let payload = json!({ "username": username, "password": password, "submit": submit, "otp": otp }).to_string();
    let out = crate::docker_shared::exec_capture_stdin(
        &inst.container_name,
        &["python3", "/zw/zw-github-login.py"],
        "abc",
        payload.into_bytes(),
    )
    .await
    .map_err(|e| ApiError::BadRequest(format!("一键登录执行失败：{e}")))?;
    let result: Value = serde_json::from_str(out.trim())
        .unwrap_or_else(|_| json!({ "ok": false, "detail": "一键登录返回格式异常" }));
    // 2FA 需要用户输入 6 位验证码：不是错误，按 200 返回让前端弹框。
    if result.get("needsOtp").and_then(|v| v.as_bool()) == Some(true) {
        return Ok((no_store(), Json(result)));
    }
    if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let detail = result.get("detail").and_then(|v| v.as_str()).unwrap_or("一键登录失败");
        return Err(ApiError::BadRequest(detail.to_string()));
    }
    Ok((no_store(), Json(result)))
}
