//! P5b 实例域路由：对齐 Node `http/routes/instances.ts` 的 Docker 依赖端点。
//! GET /api/apps（三探测）、GET /api/apps/{id}/logs、POST /api/apps/{id}/selfcheck。

use crate::{
    docker_lifecycle,
    auth::CurrentUser,
    docker_image::{image_pull_progress, instance_image_version},
    docker_shared,
    error::{ApiError, ApiResult},
    journal,
    state::AppState,
};
use axum::{extract::{Path, State}, Json};
use serde_json::json;
use std::sync::Arc;

const STATUS_TTL_CACHE: &str = ""; // 状态缓存在 docker_shared 层面按需实现

// 应用状态读取统一走 crate::app_status::app_status（800ms TTL 合并 + 60s 失败宽限，对齐 Node appStatus）。

/// provision 视图（对齐 instances.ts provisionView）。
async fn provision_view(s: &AppState, inst: &crate::apps::AppRecord, guest: &str, admin: bool) -> Option<serde_json::Value> {
    let map = s.provisioning.lock().await;
    if let Some(since) = map.get(&inst.id).copied() {
        drop(map);
        return Some(match image_pull_progress() {
            Some(pull) => json!({
                "state": "creating", "since": since, "step": "pulling",
                "downloadedMB": pull.downloaded_mb, "totalMB": pull.total_mb,
                "layerIndex": pull.layer_index, "layerTotal": pull.layer_total, "layersDone": pull.layers_done
            }),
            None => json!({ "state": "creating", "since": since, "step": "container" }),
        });
    }
    drop(map);
    if inst.create_error.is_none() || guest != "missing" {
        return None;
    }
    let mut v = json!({ "state": "failed", "at": inst.create_error_at });
    if admin {
        v["error"] = json!(inst.create_error);
        v["hint"] = json!(inst.create_error_hint);
    }
    Some(v)
}

// ---------- GET /api/apps （authed；三探测：运行态 + 安装状态 + 镜像版本） ----------
pub async fn list_apps(State(s): State<Arc<AppState>>, current: CurrentUser) -> ApiResult<Json<serde_json::Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    let visible = s.apps.apps_of_member(&user);
    let is_admin = user.role == "admin";
    // 性能：每个 app 的 3 个 docker 探测（runtime/status/imageVersion）彼此独立，
    // 跨 app 也彼此独立。原实现串行 → 延迟≈各探测之和；改为「app 内 tokio::join! 并发
    // + 跨 app join_all 并发」→ 延迟≈单次最慢探测。/api/apps 首页与 3s 轮询由此显著提速。
    let s2 = s.clone();
    let tasks = visible.into_iter().map(move |inst| {
        let s = s2.clone();
        async move {
            let (guest, status, image_version, rebuild) = tokio::join!(
                docker_shared::instance_runtime(&inst.container_name),
                crate::app_status::app_status(&inst),
                instance_image_version(&inst.container_name),
                async {
                    // 挂载漂移检测：/shared 配置后存量容器缺失 → 前端角标+重建入口
                    let binds = docker_shared::inspect_container_binds(&inst.container_name)
                        .await
                        .unwrap_or_default();
                    let mount_drift = docker_shared::mount_drift_from_destinations(
                        &docker_shared::inspect_container_mount_destinations(&inst.container_name).await,
                    );
                    let drift = docker_lifecycle::shared_bind_drift(&inst.created_by, &binds);
                    let pending = crate::rebuild_pending::get(&inst.id);
                    if drift.is_none() && pending.is_none() {
                        serde_json::Value::Null
                    } else {
                        json!({ "mount_drift": mount_drift, "mountDrift": drift.is_some(), "sharedDrift": drift.is_some(), "detail": drift, "pending": pending })
                    }
                },
            );
            let mut view = inst.public_view();
            view["guest"] = json!(guest);
            // 空闲休眠期间容器已停止（exec 读不到 appStatus 会误报「未安装」），
            // 用休眠前持久化的状态快照回填 installed/version，并标记 sleeping 供前端显示「唤醒」。
            if let Some(snapshot) = crate::idle_sleep::is_sleeping(&inst.id) {
                view["sleeping"] = json!(true);
                view["appStatus"] = snapshot;
            } else {
                view["sleeping"] = json!(false);
                view["appStatus"] = status;
            }
            view["imageVersion"] = image_version.map(serde_json::Value::String).unwrap_or(serde_json::Value::Null);
            // 应用本体官方版本更新提醒（仅管理员可见；独立于镜像升级，休眠/停用应用不检查）
            if is_admin {
                view["appUpdate"] = crate::app_updates::get(&inst.id)
                    .map(|u| serde_json::to_value(u).unwrap_or(serde_json::Value::Null))
                    .unwrap_or(serde_json::Value::Null);
            }
            // 校验口径：列表接口平铺 mountDrift 布尔（inspect Mounts vs 应有 binds，/shared 必挂）
            // 校验口径（snake_case）：inspect Mounts.Destination 不含 /shared 即 true
            view["mount_drift"] = json!(rebuild.get("mount_drift").and_then(|v| v.as_bool()).unwrap_or(false));
            view["mountDrift"] = json!(rebuild.get("mount_drift").and_then(|v| v.as_bool()).unwrap_or(false)
                || rebuild.get("mountDrift").and_then(|v| v.as_bool()).unwrap_or(false));
            view["rebuildHint"] = rebuild;
            if let Some(p) = provision_view(&s, &inst, guest, is_admin).await {
                view["provision"] = p;
            }
            view
        }
    });
    let out = futures_util::future::join_all(tasks).await;
    Ok(Json(json!({ "apps": out })))
}

/// POST /api/apps/{id}/wake —— 唤醒空闲休眠的应用（普通成员可调用，只需 can_open）。
/// 幂等：未休眠直接返回 ok；休眠中原地 start_container 并等待进入 running，免扫码。
pub async fn wake_app(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let woke = crate::idle_sleep::wake(&inst).await.map_err(ApiError::Internal)?;
    Ok(Json(json!({ "ok": true, "woke": woke, "sleeping": false })))
}

// ---------- GET /api/apps/{id}/logs （canAccess；历史日志 + 实时容器日志） ----------
pub async fn app_logs(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> Result<axum::response::Response, ApiError> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    let history = journal::read_instance(&inst.id).trim_end().to_string();
    let live = match docker_shared::instance_logs(&inst.container_name, 600).await {
        Ok(v) => v.trim_end().to_string(),
        Err(_) => "（实时日志暂不可用）".to_string(),
    };
    let body = if !history.is_empty() && !live.is_empty() {
        format!("═══ 历史日志 ═══\n{history}\n\n═══ 本次容器日志 ═══\n{live}")
    } else if !history.is_empty() {
        history
    } else {
        live
    };
    let body = if body.is_empty() { "（暂无日志）".to_string() } else { body };
    use axum::response::IntoResponse;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        body,
    )
        .into_response())
}

// ---------- POST /api/apps/{id}/selfcheck （canAccess；3 分钟限速；keepImage 重建） ----------
pub async fn selfcheck(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    let now = chrono::Utc::now().timestamp_millis();
    {
        let mut map = s.last_heal_at.lock().await;
        if now - map.get(&id).copied().unwrap_or(0) < 180_000 {
            return Ok(Json(json!({ "ok": true, "restarted": false, "message": "近期已尝试恢复，请稍候重连" })));
        }
        map.insert(id.clone(), now);
    }
    journal::append_panel(
        "WARN",
        &format!("应用「{}」(id={}) 由 {} 触发卡死自愈（VNC 连不上 → 重启容器，数据保留）", inst.name, id, user.username),
    );
    match crate::docker_lifecycle::run_instance(&inst, true).await {
        Ok(()) => Ok(Json(json!({ "ok": true, "restarted": true }))),
        Err(e) => {
            journal::append_panel("ERROR", &format!("应用「{}」(id={}) 卡死自愈重启失败：{e}", inst.name, id));
            Err(ApiError::Internal(format!("恢复失败：{e}")))
        }
    }
}

#[allow(unused)]
const _: &str = STATUS_TTL_CACHE;
