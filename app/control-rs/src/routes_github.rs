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

pub(crate) fn no_store() -> [(header::HeaderName, &'static str); 1] {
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

/// 调 guest 的 CDP 辅助脚本探测 GitHub 页面登录态（action=probe）。
/// 返回 {ok, loggedIn, user, hasGithubTab, loginPage}；脚本或容器异常时返回 loggedIn=false 的兜底结果，
/// 探测失败不阻断后续动作（一键登录脚本自身仍会在页面上兜底判断）。
async fn guest_probe(_s: &AppState, inst: &crate::apps::AppRecord) -> Value {
    let payload = json!({ "action": "probe", "port": 9222 }).to_string();
    let out = crate::docker_shared::exec_capture_stdin(
        &inst.container_name,
        &["python3", "/zw/zw-github-login.py"],
        "abc",
        payload.into_bytes(),
    )
    .await;
    match out {
        Ok(out) => serde_json::from_str::<Value>(out.trim()).unwrap_or_else(|_| json!({ "ok": false, "loggedIn": false })),
        Err(_) => json!({ "ok": false, "loggedIn": false }),
    }
}

/// GET 登录态探测：面板显示「已登录 <user> / 未登录」，并提供打开登录页入口。
pub async fn login_status(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let state = guest_probe(&s, &inst).await;
    Ok((no_store(), Json(state)))
}

/// POST 打开登录页：已有 github.com 标签则原地导航到 /login，没有则新开标签。
pub async fn open_login(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let payload = json!({ "action": "open-login", "port": 9222 }).to_string();
    let out = crate::docker_shared::exec_capture_stdin(
        &inst.container_name,
        &["python3", "/zw/zw-github-login.py"],
        "abc",
        payload.into_bytes(),
    )
    .await
    .map_err(|e| ApiError::BadRequest(format!("打开登录页失败：{e}")))?;
    let result: Value = serde_json::from_str(out.trim()).unwrap_or_else(|_| json!({ "ok": false, "detail": "打开登录页返回格式异常" }));
    if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let detail = result.get("detail").and_then(|v| v.as_str()).unwrap_or("打开登录页失败");
        return Err(ApiError::BadRequest(detail.to_string()));
    }
    Ok((no_store(), Json(result)))
}

/// POST 登出当前 GitHub 账号：调 guest CDP 脚本（action=logout），打开 /logout 确认页并点 Sign out。
/// 与 GitHub 原生登出一致：只结束当前活动会话，其他已存会话保留在浏览器账号切换器中。
pub async fn logout(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let payload = json!({ "action": "logout", "port": 9222 }).to_string();
    let out = crate::docker_shared::exec_capture_stdin(
        &inst.container_name,
        &["python3", "/zw/zw-github-login.py"],
        "abc",
        payload.into_bytes(),
    )
    .await
    .map_err(|e| ApiError::BadRequest(format!("登出执行失败：{e}")))?;
    let result: Value = serde_json::from_str(out.trim())
        .unwrap_or_else(|_| json!({ "ok": false, "detail": "登出返回格式异常" }));
    if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let detail = result
            .get("detail")
            .and_then(|v| v.as_str())
            .unwrap_or("登出失败")
            .to_string();
        return Err(ApiError::BadRequest(detail));
    }
    crate::journal::append_panel("INFO", &format!("[github] 应用 {} 已登出当前 GitHub 账号", id));
    Ok((no_store(), Json(result)))
}

/// 在 GitHub 登录页一键填入账号密码 / 一键提交登录 / 双因子验证码 / 原生头像免密切号。
/// 密码与 TOTP 密钥只经 docker exec stdin 送进 guest 的 CDP 辅助脚本，不进命令行、环境变量、日志或前端响应。
/// force=true（切号）：走 GitHub 头像菜单账号切换器免密切换，按登录后绑定的 githubUser（回退 username）
/// 匹配，绝不填表输密码；若目标不在浏览器已存会话中返回 noSavedSession 与可切换账号列表。
/// 一键登录成功后 guest 回传真实 GitHub 用户名，后端绑定到该账号记录（githubUser），供后续切号匹配。
/// 若页面进入 2FA 且未配置自动 TOTP 密钥，返回 `needsOtp: true` 让前端弹框要求手动输入 6 位码。
pub async fn account_login(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    // 先探测登录态：页面已登录就不重复填账号密码（2FA 验证码提交除外，避免打断验证流程）。
    // force=true（多账号切换）例外：已登录也继续，guest 脚本走 GitHub 原生头像账号切换器免密切换
    // （按绑定的 githubUser 匹配，不填表、不输密码、绝不强制登出当前会话）。
    let otp_only = body.get("otp").and_then(|v| v.as_str()).map(|v| !v.trim().is_empty()).unwrap_or(false);
    let force = body.get("force").and_then(|v| v.as_bool()).unwrap_or(false);
    // addAccount=true：已登录态下走 GitHub「添加账号」页（add_account=1）自动填入账号密码新增会话，
    // 保留当前会话；因此跳过「已登录就不再操作」的短路，且不走头像切换器免密分支。
    let add_account = body.get("addAccount").and_then(|v| v.as_bool()).unwrap_or(false);
    if !otp_only && !add_account {
        let probe = guest_probe(&s, &inst).await;
        if probe.get("loggedIn").and_then(|v| v.as_bool()) == Some(true) {
            let user = probe.get("user").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !force {
                crate::journal::append_panel("INFO", &format!("[github] 应用 {} 已登录 {}，跳过一键登录", id, user));
                return Ok((no_store(), Json(json!({
                    "ok": true,
                    "alreadyLoggedIn": true,
                    "user": user,
                    "detail": format!("该页面已登录 {}，无需重复登录", user),
                }))));
            }
            crate::journal::append_panel("INFO", &format!("[github] 应用 {} 已登录 {}，按切号请求走 GitHub 头像切换器免密切换", id, user));
        }
    }
    let acc = s.github.account_secret(&id, &aid).ok_or_else(|| ApiError::NotFound("账号不存在".into()))?;
    let username = acc.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let github_user = acc.get("githubUser").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let password = acc.get("password").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let switch_mode = force && !otp_only && !add_account;
    // 切号走头像切换器免密，不依赖保存的密码；一键填入才需要密码。
    if !switch_mode && password.is_empty() {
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
    let payload = json!({
        "username": username,
        "password": password,
        "submit": submit,
        "otp": otp,
        "switchAccount": switch_mode,
        "targetUser": github_user,
    }).to_string();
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
    // 切号目标不在浏览器已存会话：按 200 返回让前端明确提示「先手动登录一次」，不当作执行错误。
    if result.get("noSavedSession").and_then(|v| v.as_bool()) == Some(true) {
        return Ok((no_store(), Json(result)));
    }
    // 2FA 需要用户输入 6 位验证码：不是错误，按 200 返回让前端弹框。
    if result.get("needsOtp").and_then(|v| v.as_bool()) == Some(true) {
        return Ok((no_store(), Json(result)));
    }
    if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let detail = result.get("detail").and_then(|v| v.as_str()).unwrap_or("一键登录失败");
        return Err(ApiError::BadRequest(detail.to_string()));
    }
    // 登录 / 切号成功后绑定真实 GitHub 用户名到账号记录（供后续切号按真实用户名匹配头像切换器）。
    let mut response = result;
    if let Some(real_user) = response.get("user").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
        if let Ok(Some(bound)) = s.github.account_bind_github_user(&id, &aid, real_user) {
            response["boundUser"] = json!(bound.get("githubUser").and_then(|v| v.as_str()).unwrap_or(""));
        }
    }
    Ok((no_store(), Json(response)))
}

/// POST 把当前 GitHub 浏览器已登录的真实用户名绑定到选中的面板账号。
/// 场景：用户自己在登录页输入账号密码登录后，面板里自定义的账号名与 GitHub 真实用户名对不上，
/// 通过本接口读取页面 meta[user-login] 并写入账号记录 githubUser，后续切号按真实用户名匹配头像切换器。
pub async fn account_bind_current(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, aid)): Path<(String, String)>,
) -> ApiResult<([(header::HeaderName, &'static str); 1], Json<Value>)> {
    check_github_app(&s, &id)?;
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let state = guest_probe(&s, &inst).await;
    if state.get("loggedIn").and_then(|v| v.as_bool()) != Some(true) {
        return Err(ApiError::BadRequest("GitHub 尚未登录，请先在浏览器登录页输入账号密码登录一次".into()));
    }
    let user = state.get("user").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let bound = s.github.account_bind_github_user(&id, &aid, &user)?
        .ok_or_else(|| ApiError::BadRequest("未获取到有效的 GitHub 用户名，或账号不存在".into()))?;
    let bound_user = bound.get("githubUser").and_then(|v| v.as_str()).unwrap_or("").to_string();
    crate::journal::append_panel("INFO", &format!("[github] 应用 {} 账号 {} 绑定真实 GitHub 用户名 {}", id, aid, bound_user));
    Ok((no_store(), Json(json!({
        "ok": true,
        "user": user,
        "boundUser": bound_user,
        "account": bound,
        "detail": format!("已绑定 GitHub 真实用户名 {}，后续切号将按此名称匹配", bound_user),
    }))))
}
