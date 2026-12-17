//! 账户域路由：对齐 Node `http/routes/users.ts` + `auth.ts` 的凭据修改端点。
//! 迁移范围：admin/accounts 列表/新建/角色/应用/禁用/重置/改名/删除 + account/credentials 自助改密。
use crate::{
    auth::{AdminUser, CurrentUser},
    error::{ApiError, ApiResult},
    routes::COOKIE,
    state::AppState,
    users::UserStore,
};
use axum::{
    extract::{Path, State},
    http::HeaderMap,
    Json,
};
use chrono::{Datelike, Timelike};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

const MEMBER_ROLES: [&str; 2] = ["sub", "viewer"];

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get("cookie")?.to_str().ok()?.split(';')
        .find_map(|part| {
            let mut kv = part.trim().splitn(2, '=');
            if kv.next()? == name { kv.next().map(|v| v.to_string()) } else { None }
        })
}

/// 面板日志追加（对齐 Node journal.appendPanel 的 `[本地时间 LEVEL] message` 格式）。
pub fn append_panel_log(state: &AppState, level: &str, message: &str) {
    let now = crate::zwtime::now();
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.year(), now.month(), now.day(),
        now.hour(), now.minute(), now.second(),
        now.timestamp_subsec_millis()
    );
    let line = format!("[{stamp} {level}] {message}\n");
    let path = state.log_file();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

fn valid_username(name: &str) -> bool {
    let b = name.as_bytes();
    (3..=20).contains(&b.len()) && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

// ---------- 请求体（对齐 Node schemas.ts 的 OptStr/OptBool 宽松口径） ----------
#[derive(Debug, Deserialize)]
pub struct CreateUserBody {
    pub profile: Option<CreateProfile>,
}
#[derive(Debug, Deserialize)]
pub struct CreateProfile {
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(rename = "permittedApps", default)]
    pub permitted_apps: Option<Vec<String>>,
    pub role: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct RoleBody {
    pub role: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct AppsBody {
    #[serde(rename = "appIds", default)]
    pub app_ids: Option<Vec<String>>,
}
#[derive(Debug, Deserialize)]
pub struct DisableBody {
    pub disabled: Option<bool>,
}
#[derive(Debug, Deserialize)]
pub struct ResetBody {
    pub password: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct RenameBody {
    pub username: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct CredentialsBody {
    #[serde(rename = "oldPassword")]
    pub old_password: Option<String>,
    #[serde(rename = "newPassword")]
    pub new_password: Option<String>,
}

// ---------- GET /api/admin/accounts ----------
pub async fn list_accounts(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<serde_json::Value> {
    Json(json!({ "users": s.users.list() }))
}

// ---------- POST /api/admin/accounts ----------
pub async fn create_account(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Json(body): Json<CreateUserBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = body.profile.unwrap_or(CreateProfile {
        username: None, password: None, permitted_apps: None, role: None,
    });
    let username = profile.username.unwrap_or_default();
    if !valid_username(&username) {
        return Err(ApiError::BadRequest("用户名为 3-20 位字母、数字或下划线".into()));
    }
    let password = profile.password.unwrap_or_default();
    if password.len() < 6 {
        return Err(ApiError::BadRequest("密码至少 6 位".into()));
    }
    let role = profile.role.unwrap_or_else(|| "sub".into());
    if !MEMBER_ROLES.contains(&role.as_str()) {
        return Err(ApiError::BadRequest("成员角色只能是协作成员或只读成员".into()));
    }
    let permitted = profile.permitted_apps.unwrap_or_default();
    let user = s.users.create_member(&username, &password, &permitted, &role)?;
    let label = if role == "viewer" { "只读成员" } else { "协作成员" };
    append_panel_log(&s, "INFO", &format!(
        "{} 新建成员「{}」（{}）", admin.0.username, username, label
    ));
    Ok(Json(json!({ "user": user })))
}

// ---------- POST /api/admin/accounts/:id/role ----------
pub async fn set_role(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<RoleBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let role = body.role.unwrap_or_default();
    if !MEMBER_ROLES.contains(&role.as_str()) {
        return Err(ApiError::BadRequest("成员角色不合法".into()));
    }
    let user = s.users.set_role(&id, &role)?;
    // 角色写入会话快照，踢掉该用户其它会话；保留操作者自己的 cookie（若改的是自己）。
    s.sessions.destroy_for_user(&id, cookie_value(&headers, COOKIE).as_deref());
    let label = if role == "viewer" { "只读成员" } else { "协作成员" };
    append_panel_log(&s, "INFO", &format!(
        "{} 将成员「{}」改为{}", admin.0.username, user.username, label
    ));
    Ok(Json(json!({ "user": user })))
}

// ---------- POST /api/admin/accounts/:id/apps ----------
pub async fn set_apps(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<AppsBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let app_ids = body.app_ids.unwrap_or_default();
    let user = s.users.set_instances(&id, &app_ids)?;
    Ok(Json(json!({ "user": user })))
}

// ---------- POST /api/admin/accounts/:id/disable ----------
pub async fn set_disabled(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<DisableBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let disabled = body.disabled.unwrap_or(false);
    let user = s.users.set_enabled(&id, disabled)?;
    if disabled {
        s.sessions.destroy_for_user(&id, None);
    }
    let label = if disabled { "禁用" } else { "启用" };
    append_panel_log(&s, "INFO", &format!(
        "{} {}成员「{}」", admin.0.username, label, user.username
    ));
    Ok(Json(json!({ "user": user })))
}

// ---------- POST /api/admin/accounts/:id/reset ----------
pub async fn reset_password(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<ResetBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let password = body.password.unwrap_or_default();
    if password.len() < 6 {
        return Err(ApiError::BadRequest("密码至少 6 位".into()));
    }
    let user = s.users.reset_password(&id, &password)?;
    s.sessions.destroy_for_user(&id, None);
    append_panel_log(&s, "WARN", &format!(
        "{} 重置了成员「{}」的密码", admin.0.username, user.username
    ));
    Ok(Json(json!({ "user": user })))
}

// ---------- POST /api/admin/accounts/:id/rename ----------
pub async fn rename(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<RenameBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let username = body.username.unwrap_or_default();
    if !valid_username(&username) {
        return Err(ApiError::BadRequest("用户名为 3-20 位字母、数字或下划线".into()));
    }
    let user = s.users.rename(&id, &username)?;
    append_panel_log(&s, "INFO", &format!(
        "{} 将成员 {} 改名为「{}」", admin.0.username, crate::txt::trunc_chars(&id, 8), user.username
    ));
    Ok(Json(json!({ "user": user })))
}

// ---------- DELETE /api/admin/accounts/:id ----------
pub async fn remove_account(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    s.users.remove(&id)?;
    s.sessions.destroy_for_user(&id, None);
    append_panel_log(&s, "WARN", &format!(
        "{} 删除了成员 {}", admin.0.username, crate::txt::trunc_chars(&id, 8)
    ));
    Ok(Json(json!({ "ok": true })))
}

// ---------- POST /api/account/credentials ----------
pub async fn change_credentials(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    headers: HeaderMap,
    Json(body): Json<CredentialsBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let account = s.users.find_by_id(&current.0.id)
        .ok_or(ApiError::Unauthorized)?;
    if !UserStore::check_password(&account, &body.old_password.unwrap_or_default()) {
        return Err(ApiError::BadRequest("原密码错误".into()));
    }
    let new_password = body.new_password.unwrap_or_default();
    if new_password.len() < 6 {
        return Err(ApiError::BadRequest("新密码至少 6 位".into()));
    }
    s.users.reset_password(&current.0.id, &new_password)?;
    // 改密视为疑似凭据泄露：踢掉其它设备会话，只保留当前 cookie。
    s.sessions.destroy_for_user(&current.0.id, cookie_value(&headers, COOKIE).as_deref());
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_rule_matches_node() {
        assert!(valid_username("abc"));
        assert!(valid_username("a_1"));
        assert!(!valid_username("ab"));      // <3
        assert!(!valid_username("a-b"));     // hyphen
        assert!(!valid_username("中文名"));   // non-ascii
        assert!(!valid_username(&"a".repeat(21))); // >20
    }
}
