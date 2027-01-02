//! 应用域路由（P5a，无 Docker 依赖）：对齐 Node `admin-instances.ts` / `instances.ts` 的纯 registry 端点。
//! 迁移：创建/rename/avatar/launch/resources/night-restart/users/guest-log + canAccess 门禁。
//! 依赖 Docker 的端点（start/stop/restart/delete/upgrade/apps 列表/孤儿资源）在 P5b。
use crate::{
    apps::APP_KINDS,
    auth::{AdminUser, CurrentUser},
    error::{ApiError, ApiResult},
    routes_accounts::append_panel_log,
    state::AppState,
};
use axum::{
    extract::{Path, State},
    Json,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct CreateAppBody {
    pub app: Option<CreateAppProfile>,
    pub access: Option<AccessBody>,
}
#[derive(Debug, Deserialize)]
pub struct CreateAppProfile {
    pub name: Option<String>,
    #[serde(rename = "reuseVolume")]
    pub reuse_volume: Option<String>,
    pub kind: Option<String>,
    pub launch: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct AccessBody {
    #[serde(rename = "userIds", default)]
    pub user_ids: Option<Vec<String>>,
}
#[derive(Debug, Deserialize)]
pub struct RenameAppBody {
    pub name: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct IconBody {
    pub icon: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct LaunchBody {
    pub launch: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct ResourcesBody {
    pub soft: Option<serde_json::Value>,
    pub hard: Option<serde_json::Value>,
}
#[derive(Debug, Deserialize)]
pub struct NightRestartBody {
    pub enabled: Option<bool>,
    #[serde(rename = "stopAt")]
    pub stop_at: Option<String>,
    #[serde(rename = "startAt")]
    pub start_at: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct AppIdleSleepBody {
    pub mode: String,
    #[serde(rename = "idleMinutes")]
    pub idle_minutes: Option<u32>,
    #[serde(rename = "sleepAt")]
    pub sleep_at: Option<String>,
    #[serde(rename = "wakeAt")]
    pub wake_at: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct AppUsersBody {
    #[serde(rename = "memberIds", default)]
    pub member_ids: Option<Vec<String>>,
}
#[derive(Debug, Deserialize)]
pub struct GuestLogBody {
    pub msg: Option<String>,
}

fn num_or_null(v: &Option<serde_json::Value>) -> Option<Option<f64>> {
    match v {
        None => None,
        Some(serde_json::Value::Null) => Some(None),
        Some(serde_json::Value::Number(n)) => Some(n.as_f64().map(|x| x.round())),
        _ => None,
    }
}

// ---------- POST /api/admin/apps ----------
pub async fn create_app(
    State(s): State<Arc<AppState>>,
    admin: AdminUser,
    Json(body): Json<CreateAppBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = body.app.unwrap_or(CreateAppProfile {
        name: None, reuse_volume: None, kind: None, launch: None,
    });
    let name = profile.name.unwrap_or_default();
    let name = name.trim();
    if name.len() > 30 {
        return Err(ApiError::BadRequest("应用名称最多 30 个字符".into()));
    }
    let kind = profile.kind.unwrap_or_else(|| "wechat".into());
    let kind = if APP_KINDS.contains(&kind.as_str()) { kind } else { "wechat".into() };
    let launch = profile.launch.unwrap_or_default();
    let launch = launch.trim().to_string();
    if kind == "custom" && launch.is_empty() {
        return Err(ApiError::BadRequest("自定义应用必须填写容器内启动命令".into()));
    }
    if !launch.is_empty() && (launch.len() > 500 || launch.contains('\n') || launch.contains('\r')) {
        return Err(ApiError::BadRequest("启动命令不合法（禁止换行，最长 500 字符）".into()));
    }
    // 复用卷校验（对齐 Node 正则 + 占用检查）。
    let reuse = profile.reuse_volume.filter(|v| !v.is_empty());
    if let Some(r) = &reuse {
        if !valid_volume_name(r) {
            return Err(ApiError::BadRequest("复用卷名不合法".into()));
        }
        if s.apps.list().iter().any(|a| a.volume_name == *r) {
            return Err(ApiError::ApiError409("该数据卷已被另一个应用占用".into()));
        }
    }
    let user_ids = body.access.and_then(|a| a.user_ids).unwrap_or_default();
    let app = s.apps.create(
        name, &admin.0.id, &user_ids, reuse.as_deref(), &kind,
        if launch.is_empty() { None } else { Some(&launch) }, &s.users,
    )?;
    append_panel_log(&s, "INFO", &format!(
        "创建应用「{}」({}, id={}) by {}", app.name, kind, app.id, admin.0.username
    ));
    // 新类型应用依赖新 guest 能力：全局应用镜像过旧时，为该应用自动指定配套镜像 tag，
    // 否则会陷入「待安装 → 安装 → 仍待安装」死循环。
    let app = if crate::docker_image::ensure_guest_capability(&s.apps, &app).await {
        s.apps.find(&app.id).unwrap_or(app)
    } else {
        app
    };
    // P5b：容器后台创建（镜像缺失自动拉取），失败原因写卡片与日志。
    crate::routes_instances_admin::begin_provisioning(&s, &app, "创建").await;
    Ok(Json(json!({ "app": app.public_view(), "started": true })))
}

// ---------- POST /api/admin/apps/{id}/rename ----------
pub async fn rename_app(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<RenameAppBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let name = body.name.unwrap_or_default();
    let view = s.apps.rename(&id, &name)?;
    Ok(Json(json!({ "app": view })))
}

// ---------- POST /api/admin/apps/{id}/avatar ----------
pub async fn set_avatar(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<IconBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let view = s.apps.set_avatar(&id, body.icon.as_deref())?;
    Ok(Json(json!({ "app": view })))
}

// ---------- POST /api/admin/apps/{id}/launch ----------
pub async fn set_launch(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<LaunchBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let launch = body.launch.unwrap_or_default();
    let view = s.apps.set_launch(&id, &launch)?;
    Ok(Json(json!({ "app": view })))
}

// ---------- PUT /api/admin/apps/{id}/resources ----------
pub async fn put_resources(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<ResourcesBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if s.apps.find(&id).is_none() {
        return Err(ApiError::NotFound("应用不存在".into()));
    }
    // Node 路由层：非 number/null 视为未提供（保留现值）。
    let soft = num_or_null(&body.soft);
    let hard = num_or_null(&body.hard);
    let view = s.apps.set_resources(&id, soft.flatten(), hard.flatten())?;
    Ok(Json(json!({ "app": view })))
}

// ---------- POST /api/admin/apps/{id}/night-restart ----------
pub async fn set_night_restart(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<NightRestartBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if s.apps.find(&id).is_none() {
        return Err(ApiError::NotFound("应用不存在".into()));
    }
    let view = s.apps.set_night_restart(
        &id, body.enabled, body.stop_at.as_deref(), body.start_at.as_deref(),
    )?;
    Ok(Json(json!({ "ok": true, "instance": view })))
}

// ---------- POST /api/admin/apps/{id}/idle-sleep ----------
pub async fn set_idle_sleep(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<AppIdleSleepBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if s.apps.find(&id).is_none() {
        return Err(ApiError::NotFound("应用不存在".into()));
    }
    let view = s.apps.set_idle_sleep(
        &id, &body.mode, body.idle_minutes, body.sleep_at.as_deref(), body.wake_at.as_deref(),
    )?;
    crate::journal::append_panel("INFO", &format!("应用休眠策略更新：id={id} mode={}", body.mode));
    Ok(Json(json!({ "ok": true, "instance": view })))
}

// ---------- POST /api/admin/apps/{id}/users ----------
pub async fn set_app_users(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<AppUsersBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let member_ids = body.member_ids.unwrap_or_default();
    s.apps.set_members(&id, &member_ids, &s.users)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------- POST /api/apps/{id}/guest-log （需 canAccess） ----------
pub async fn guest_log(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<GuestLogBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if !s.apps.can_open(&s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let msg = body.msg.unwrap_or_default()
        .replace(['\r', '\n'], " ")
        .chars().take(200).collect::<String>();
    if !msg.is_empty() {
        append_panel_log(&s, "INFO", &format!("[client] {msg}（{}）", current.0.username));
    }
    Ok(Json(json!({ "ok": true })))
}

fn valid_volume_name(name: &str) -> bool {
    // <prefix>-data-<id>，prefix 首字符字母数字、总长 1-41，id 1-64 位。
    let Some(pos) = name.find("-data-") else { return false; };
    let prefix = &name[..pos];
    let id = &name[pos + 6..];
    if prefix.is_empty() || prefix.len() > 41 || id.is_empty() || id.len() > 64 {
        return false;
    }
    let pb = prefix.as_bytes();
    pb[0].is_ascii_lowercase() || pb[0].is_ascii_digit()
        && pb.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_name_validation() {
        assert!(valid_volume_name("zhiwei-data-abc123def0"));
        assert!(valid_volume_name("oldapp-data-abc"));
        assert!(!valid_volume_name("-data-abc"));
        assert!(!valid_volume_name("zhiwei-data-"));
        assert!(!valid_volume_name("ZHIWEI-data-abc"));
    }
}
