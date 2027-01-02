//! 运维/状态端点（切流补齐，对齐 Node）：
//!   GET  /api/build                 —— 当前构建版本 + 缓存的最新检查（登录可读）
//!   POST /api/admin/updates/latest  —— 立即重新检查更新（系统管理员）
//!   GET  /api/apps/{id}/im/status   —— 应用客户端安装状态（登录 + 可访问）
//!   POST /api/admin/apps/{id}/wechat/install|update —— 触发下载/更新（系统管理员）
use crate::{
    app_status,
    auth::{AdminUser, CurrentUser},
    error::{ApiError, ApiResult},
    release,
    state::AppState,
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// GET /api/admin/store/status —— 持久层只读诊断（后端 / schema 版本 / 迁移 / 文档行数 / FTS / WAL）。
pub async fn store_status(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<Value>> {
    let mut out = json!({ "backend": s.store.backend() });
    if let Some(st) = crate::store::global_sqlite() {
        out = st.status()?;
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct IdParam {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct RangeQuery {
    #[serde(default)]
    pub range: Option<String>,
}

/// 登录 + 可访问 + 应用存在（对齐 routes_desktop::find_accessible）。
fn find_accessible(s: &AppState, current: &CurrentUser, id: &str) -> ApiResult<crate::apps::AppRecord> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))
}

/// GET /api/build —— 当前构建版本 + 缓存的最新检查结果（对齐 Node release.ts versionInfo）。
pub async fn build(
    State(_s): State<Arc<AppState>>,
    _user: CurrentUser,
) -> Json<release::ReleaseInfo> {
    release::ensure_checked();
    Json(release::version_info())
}

/// POST /api/admin/updates/latest —— 立即重新检查更新（对齐 Node checkForUpdate）。
pub async fn updates_latest(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<release::ReleaseInfo> {
    Json(release::check_for_update().await)
}

/// POST /api/admin/panel/upgrade —— 一键升级面板（系统管理员）。
/// 可选 body `{ "target": "x.y.z[-snapshot[.N]] }"：显式指定目标版本（快照 / 预发布预览）；
/// 缺省走更新检查的 latest（正式版运行时只看得到正式版）。
/// 拉新镜像 + 派生一次性 updater 容器，由后者停旧面板并用新镜像重建（数据 / 登录保留、失败自动回滚）。
/// 立即返回；面板在数秒后自动重启，前端轮询 /api/public/version 等待新版本就绪。
pub async fn panel_upgrade(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    body: Option<Json<Value>>,
) -> ApiResult<Json<crate::panel_upgrade::UpgradeStart>> {
    let target = body.and_then(|Json(v)| {
        v.get("target").and_then(|t| t.as_str()).map(String::from)
    });
    crate::panel_upgrade::trigger(target)
        .await
        .map(Json)
        .map_err(ApiError::BadRequest)
}

/// GET /api/admin/panel/snapshot-status —— 当前是否运行 snapshot + 远端同 tag 是否有覆盖新构建。
pub async fn panel_snapshot_status(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<crate::panel_upgrade::SnapshotStatus> {
    Json(crate::panel_upgrade::snapshot_status().await)
}

/// POST /api/admin/panel/upgrade-cancel —— 取消进行中的面板升级：中断镜像拉取、放弃重建，面板保持当前版本。
pub async fn panel_upgrade_cancel() -> ApiResult<Json<serde_json::Value>> {
    let cancelled = crate::panel_upgrade::request_cancel();
    Ok(Json(json!({ "cancelled": cancelled })))
}

/// POST /api/admin/panel/refresh —— 刷新当前 snapshot 同版本：重拉当前 tag，有覆盖新构建则重建面板；
/// 无变化直接返回 changed=false（不重启），彻底免去看版本号与手敲 docker compose 命令。
pub async fn panel_refresh(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> ApiResult<Json<crate::panel_upgrade::UpgradeStart>> {
    crate::panel_upgrade::trigger_refresh()
        .await
        .map(Json)
        .map_err(ApiError::BadRequest)
}

/// POST /api/admin/panel/rollback-stable —— 回滚到升级前最近一次稳定版（snapshot 出问题时用，允许降级）。
pub async fn panel_rollback_stable(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> ApiResult<Json<crate::panel_upgrade::UpgradeStart>> {
    crate::panel_upgrade::trigger_rollback_stable()
        .await
        .map(Json)
        .map_err(ApiError::BadRequest)
}

/// GET /api/admin/panel/upgrade-result —— 最近一次升级结果（面板重启后前端据此提示）。
pub async fn panel_upgrade_result(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<Value> {
    Json(match crate::panel_upgrade::last_result() {
        Some(st) => serde_json::to_value(st).unwrap_or_else(|_| json!(null)),
        None => json!(null),
    })
}

/// GET /api/admin/panel/upgrade-progress —— 当前面板升级的镜像拉取进度（前端进度条轮询）。
pub async fn panel_upgrade_progress(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<Value> {
    match crate::panel_upgrade::pull_progress_snapshot() {
        Some(p) => Json(serde_json::to_value(p).unwrap_or_else(|_| json!(null))),
        None => Json(json!({ "active": false, "pct": null, "status": "" })),
    }
}

/// GET /api/admin/panel/auto-upgrade —— 自动升级开关（系统管理员）。
pub async fn panel_auto_upgrade_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<Value> {
    Json(json!({ "enabled": crate::panel_upgrade::auto_enabled(&s) }))
}

/// POST /api/admin/panel/auto-upgrade —— 设置自动升级开关（系统管理员）。
pub async fn panel_auto_upgrade_set(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let enabled = body.get("enabled").and_then(|v| v.as_bool())
        .ok_or_else(|| ApiError::BadRequest("enabled 必须是布尔值".into()))?;
    crate::panel_upgrade::set_auto(&s, enabled)?;
    crate::journal::append_panel("INFO", &format!("面板自动升级开关：{}", if enabled { "开启" } else { "关闭" }));
    Ok(Json(json!({ "enabled": enabled })))
}

/// GET /api/apps/{id}/im/status —— 应用安装状态（对齐 Node appStatus）。
pub async fn im_status(
    State(s): State<Arc<AppState>>,
    user: CurrentUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &user, &id)?;
    Ok(Json(app_status::app_status(&inst).await))
}

async fn do_wechat_trigger(s: &AppState, id: &str, action: &str) -> ApiResult<Json<Value>> {
    let inst = s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    // guest 能力不足（如全局镜像 1.0.1 跑 GitHub / 邮箱 / WorkBuddy 等 1.3.0 新类型）：
    // 自动为该应用指定配套镜像 tag 并重建容器——旧 guest 里 app-ops install 装不出新类型，
    // 只会陷入「待安装 → 安装 → 仍待安装」死循环。
    if crate::docker_image::ensure_guest_capability(&s.apps, &inst).await {
        if let Some(updated) = s.apps.find(id) {
            crate::docker_lifecycle::run_instance(&updated, false).await.map_err(ApiError::BadRequest)?;
            crate::journal::append_panel("INFO", &format!(
                "应用「{}」(id={}) 已切换配套 guest 镜像并重建容器", updated.name, updated.id
            ));
            return Ok(Json(json!({ "ok": true, "recreated": true })));
        }
    }
    app_status::trigger_wechat(&inst, action).await.map_err(ApiError::BadRequest)?;
    crate::journal::append_panel(
        "INFO",
        &format!("应用「{}」(id={}) 触发{}应用", inst.name, inst.id, if action == "update" { "更新" } else { "下载安装" }),
    );
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/admin/apps/{id}/wechat/install
pub async fn wechat_install(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<Json<Value>> {
    do_wechat_trigger(&s, &id, "install").await
}

/// POST /api/admin/apps/{id}/wechat/update
pub async fn wechat_update(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<Json<Value>> {
    do_wechat_trigger(&s, &id, "update").await
}

/// GET /api/admin/openapi.json —— OpenAPI 3 文档（系统管理员，对齐 Node app.swagger()）。
pub async fn openapi(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<Value> {
    Json(crate::openapi::document())
}

/// GET /api/admin/inspect —— 诊断包 tar.gz（系统管理员，对齐 Node buildDiagnostics）。
/// 返回 gzip 归档：系统信息 + 面板日志 + 逐应用状态/日志 + 容器清单。
pub async fn inspect(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Query(q): Query<RangeQuery>,
) -> ApiResult<axum::response::Response> {
    let range = q.range.unwrap_or_else(|| "24h".to_string());
    if !["24h", "7d", "30d", "1y"].contains(&range.as_str()) {
        return Err(ApiError::BadRequest("时间范围非法（24h/7d/30d/1y）".into()));
    }
    let apps = s.apps.list();
    let buf = crate::diag::build_diagnostics(&apps, &range).await
        .map_err(|e| ApiError::Internal(format!("生成诊断包失败：{e}")))?;
    let stamp = chrono::Utc::now().format("%Y-%m-%d-%H-%M-%S").to_string();
    crate::journal::append_panel("INFO", &format!("导出诊断包（范围 {range}，{} 字节）", buf.len()));
    use axum::http::HeaderValue;
    use axum::response::IntoResponse;
    let cd = HeaderValue::from_str(&format!("attachment; filename=\"zhiwei-diag-{range}-{stamp}.tar.gz\""))
        .map_err(|_| ApiError::Internal("响应头不合法".into()))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, HeaderValue::from_static("application/gzip")),
            (axum::http::header::CONTENT_DISPOSITION, cd),
        ],
        buf,
    ).into_response())
}

/// GET /api/admin/apps/{id}/logs —— 系统管理员查看应用日志（历史 + 实时，text/plain）。
/// 对齐 Node admin-ops.ts /api/admin/apps/:id/logs（adminOnly，非 canAccess）。
pub async fn admin_app_logs(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<axum::response::Response> {
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let history = crate::journal::read_instance(&inst.id).trim_end().to_string();
    let live = match crate::docker_shared::instance_logs(&inst.container_name, 600).await {
        Ok(v) => v.trim_end().to_string(),
        Err(_) => "获取本次容器日志失败".to_string(),
    };
    let body = if !history.is_empty() && !live.is_empty() {
        format!("═══ 历史日志（持久化 · 跨重启保留）═══\n{history}\n\n═══ 本次容器日志（实时）═══\n{live}")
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

// ---------- 面板功能开关（登录可读 / 管理员可写） ----------

/// 读取当前面板功能开关（默认值：音频桥关闭——KasmVNC socket.io 音频链路是
/// 桌面 web 层死锁的最大嫌疑触发源，见 Workspace.tsx 注释；置 true 恢复）。
fn panel_flags(s: &AppState) -> Value {
    let st = s.ai_settings.settings_public();
    let pc = st.get("panelConfig");
    let idle = crate::idle_sleep::config_from_settings(&st);
    json!({
        "audioBridgeEnabled": pc.and_then(|v| v.get("audioBridgeEnabled")).and_then(|v| v.as_bool()).unwrap_or(false),
        "idleSleepEnabled": idle.enabled,
        "idleSleepMinutes": idle.idle_minutes,
        "idleSleepExcludeIds": idle.exclude_ids,
        "idleSleepAt": idle.sleep_at,
        "idleWakeAt": idle.wake_at,
    })
}

/// GET /api/public/panel-config —— 功能开关（登录可读，Workspace 决定是否连音频桥）。
pub async fn panel_config_get(State(s): State<Arc<AppState>>, _user: CurrentUser) -> Json<Value> {
    Json(panel_flags(&s))
}

/// POST /api/admin/panel-config —— 管理员保存功能开关（持久化 registry.settings.panelConfig）。
pub async fn panel_config_set(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let audio = body.get("audioBridgeEnabled").and_then(|v| v.as_bool());
    let idle_enabled = body.get("idleSleepEnabled").and_then(|v| v.as_bool());
    let idle_minutes = body.get("idleSleepMinutes").and_then(|v| v.as_u64());
    let idle_exclude = body.get("idleSleepExcludeIds").and_then(|v| v.as_array());
    let idle_sleep_at = body.get("idleSleepAt").map(|v| v.as_str().and_then(crate::idle_sleep::parse_hhmm));
    let idle_wake_at = body.get("idleWakeAt").map(|v| v.as_str().and_then(crate::idle_sleep::parse_hhmm));
    if audio.is_some() || idle_enabled.is_some() || idle_minutes.is_some() || idle_exclude.is_some()
        || idle_sleep_at.is_some() || idle_wake_at.is_some()
    {
        s.ai_settings.mutate_settings(|settings| {
            let cur = settings.as_object_mut().unwrap().entry("panelConfig").or_insert_with(|| json!({}));
            if let Some(o) = cur.as_object_mut() {
                if let Some(v) = audio {
                    o.insert("audioBridgeEnabled".into(), json!(v));
                }
                if let Some(v) = idle_enabled {
                    o.insert("idleSleepEnabled".into(), json!(v));
                }
                if let Some(v) = idle_minutes {
                    let clamped = (v as u32).clamp(crate::idle_sleep::MIN_IDLE_MINUTES, crate::idle_sleep::MAX_IDLE_MINUTES);
                    o.insert("idleSleepMinutes".into(), json!(clamped));
                }
                if let Some(v) = idle_exclude {
                    let ids: Vec<String> = v.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).filter(|s| !s.is_empty()).collect();
                    o.insert("idleSleepExcludeIds".into(), json!(ids));
                }
                if let Some(v) = idle_sleep_at.as_ref() {
                    o.insert("idleSleepAt".into(), json!(v));
                }
                if let Some(v) = idle_wake_at.as_ref() {
                    o.insert("idleWakeAt".into(), json!(v));
                }
            }
        })?;
        if let Some(v) = idle_enabled {
            crate::journal::append_panel("INFO", &format!("面板功能开关更新：idleSleepEnabled={v}"));
        }
        if idle_sleep_at.is_some() || idle_wake_at.is_some() {
            crate::journal::append_panel(
                "INFO",
                &format!("休眠定时计划更新：休眠={:?} 唤醒={:?}", idle_sleep_at.clone().flatten(), idle_wake_at.clone().flatten()),
            );
        }
    }
    Ok(Json(panel_flags(&s)))
}

/// GET /api/admin/feature-flags —— 全局功能开关聚合（系统管理 →「权限」菜单）。
/// 音频桥 / 自动回复总开关 / 通知轮询 / 自适应轮询，一处读取，切换走各自既有端点。
pub async fn feature_flags_get(State(s): State<Arc<AppState>>, _admin: AdminUser) -> Json<Value> {
    let flags = panel_flags(&s);
    Json(json!({
        "audioBridgeEnabled": flags.get("audioBridgeEnabled").cloned().unwrap_or_else(|| json!(false)),
        "idleSleepEnabled": flags.get("idleSleepEnabled").cloned().unwrap_or_else(|| json!(false)),
        "idleSleepMinutes": flags.get("idleSleepMinutes").cloned().unwrap_or_else(|| json!(30)),
        "idleSleepExcludeIds": flags.get("idleSleepExcludeIds").cloned().unwrap_or_else(|| json!([])),
        "idleSleepAt": flags.get("idleSleepAt").cloned().unwrap_or(Value::Null),
        "idleWakeAt": flags.get("idleWakeAt").cloned().unwrap_or(Value::Null),
        "autoReply": s.ai_settings.auto_reply_enabled_get(),
        "unreadNotify": s.ai_settings.unread_notify_get(),
        "adaptivePoll": s.ai_settings.adaptive_poll_get(),
    }))
}

// ---------- 主机目录树浏览（共享文件库位置选择器） ----------

/// 面板容器把主机 /vol1..3 只读挂在 /host-fn/vol1..3（rs-prod compose）。
/// 本端点把"主机视角路径"翻译到容器视角列目录，仅允许 vol 根之下的目录遍历，
/// 只返回目录（共享库位置不需要文件级粒度），不跟随符号链接。
fn host_view_to_mount(p: &str) -> Option<String> {
    for n in 1..=9u32 {
        let root = format!("/vol{n}");
        if p == root || p.starts_with(&format!("{root}/")) {
            if p.contains("..") || p.contains('"') || p.contains('\'') {
                return None;
            }
            return Some(format!("/host-fn{p}"));
        }
    }
    None
}

fn mount_to_host_view(p: &str) -> String {
    p.trim_start_matches("/host-fn").to_string()
}

#[derive(Debug, Deserialize)]
pub struct TreeQuery {
    #[serde(default)]
    pub path: Option<String>,
}

/// GET /api/admin/host-tree?path=/mnt/data/app —— 列目录；path 空返回卷根列表。
pub async fn host_tree(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Query(q): Query<TreeQuery>,
) -> ApiResult<Json<Value>> {
    use serde_json::json;
    let req = q.path.unwrap_or_default().trim().to_string();
    if req.is_empty() || req == "/" {
        let roots: Vec<Value> = (1..=9u32)
            .filter_map(|n| {
                let host = format!("/vol{n}");
                let mnt = host_view_to_mount(&host)?;
                std::path::Path::new(&mnt).is_dir().then(|| json!({ "name": host.clone(), "path": host }))
            })
            .collect();
        return Ok(Json(json!({ "path": "", "parent": null, "entries": roots })));
    }
    let mnt = host_view_to_mount(&req).ok_or_else(|| ApiError::BadRequest("仅支持浏览 /volN 下的目录".into()))?;
    let rd = std::fs::read_dir(&mnt).map_err(|e| ApiError::BadRequest(format!("读取目录失败：{e}")))?;
    let mut entries: Vec<Value> = Vec::new();
    for de in rd.flatten() {
        let Ok(ft) = de.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let name = de.file_name().to_string_lossy().to_string();
        let full = mount_to_host_view(&de.path().to_string_lossy());
        entries.push(json!({ "name": name, "path": full }));
    }
    entries.sort_by(|a, b| a["name"].as_str().unwrap_or("").cmp(b["name"].as_str().unwrap_or("")));
    let parent = match req.rfind('/') {
        Some(i) if i > 0 => Some(mount_to_host_view(&mnt[..i])),
        _ => None,
    };
    Ok(Json(json!({ "path": req, "parent": parent, "entries": entries })))
}

// ---------- 共享文件库配置（面板「文件」菜单） ----------

/// 组装当前生效配置 + 每应用 /shared 挂载实况。
async fn shared_config_payload(s: &AppState) -> Value {
    let dir = crate::docker_shared::shared_dir();
    let iso = crate::docker_shared::shared_isolation();
    let ro = crate::docker_shared::shared_ro();
    let by_settings = crate::docker_shared::shared_cfg_override().is_some();
    let mut apps = Vec::new();
    for inst in s.apps.list() {
        let m = crate::docker_shared::inspect_container(&inst.container_name)
            .await
            .and_then(|i| i.mounts.clone())
            .unwrap_or_default()
            .into_iter()
            .find(|m| m.destination.as_deref() == Some("/shared"));
        apps.push(json!({
            "id": inst.id,
            "name": inst.name,
            "sharedMounted": m.is_some(),
            "source": m.as_ref().and_then(|x| x.source.clone()).unwrap_or_default(),
            "mode": m.as_ref().and_then(|x| x.mode.clone()).unwrap_or_default(),
        }));
    }
    json!({
        "dir": dir,
        "isolation": iso,
        "ro": ro,
        "bySettings": by_settings,
        "configured": !dir.is_empty(),
        "apps": apps,
    })
}

/// GET /api/admin/image-config —— 镜像源与网络配置（系统管理「镜像与网络」）。
pub async fn image_config_get(State(_s): State<Arc<AppState>>, _admin: AdminUser) -> Json<Value> {
    let cfg = crate::image_registry::load();
    let env_image = std::env::var("ZW_WECHAT_IMAGE").ok().is_some_and(|v| !v.trim().is_empty());
    Json(json!({
        "imagePrefix": cfg.image_prefix,
        "wechatTag": cfg.wechat_tag,
        "httpProxy": cfg.http_proxy,
        "effectiveWechatImage": crate::docker_shared::wechat_image(),
        "envWechatImage": env_image,
        "defaultPrefix": "ghcr.io/sunnymoremore",
    }))
}

/// POST /api/admin/image-config —— 保存镜像源/应用镜像 tag/出网代理，保存即生效并持久化。
pub async fn image_config_set(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let get = |k: &str| body.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let cfg = crate::image_registry::ImageConfig {
        image_prefix: get("imagePrefix"),
        wechat_tag: get("wechatTag"),
        http_proxy: get("httpProxy"),
    };
    crate::image_registry::save(&cfg).map_err(ApiError::BadRequest)?;
    crate::image_registry::apply_to_runtime();
    crate::journal::append_panel(
        "INFO",
        &format!(
            "镜像与网络配置已更新：prefix={} wechatTag={} proxy={}（生效引用 {}）",
            if cfg.image_prefix.is_empty() { "（默认官方源）" } else { &cfg.image_prefix },
            if cfg.wechat_tag.is_empty() { "latest" } else { &cfg.wechat_tag },
            if cfg.http_proxy.is_empty() { "无" } else { &cfg.http_proxy },
            crate::docker_shared::wechat_image(),
        ),
    );
    Ok(Json(json!({ "ok": true, "effectiveWechatImage": crate::docker_shared::wechat_image() })))
}

/// POST /api/admin/image-config/check —— 用当前生效引用探测 registry 可达性（HEAD manifest）。
pub async fn image_config_check(State(_s): State<Arc<AppState>>, _admin: AdminUser) -> Json<Value> {
    let img = crate::docker_shared::wechat_image();
    let start = std::time::Instant::now();
    let probe = crate::docker_image::probe_ref_str(&img).await;
    let ms = start.elapsed().as_millis() as u64;
    let (status, digest) = match probe {
        crate::docker_image::ManifestProbe::Ok(d) => ("ok", Some(d)),
        crate::docker_image::ManifestProbe::Missing => ("missing", None),
        crate::docker_image::ManifestProbe::Unreachable => ("unreachable", None),
    };
    Json(json!({
        "image": img,
        "status": status,
        "ms": ms,
        "digest": digest,
        "message": match status {
            "ok" => format!("可达，可拉取（{ms} ms）"),
            "missing" => "源上找不到该镜像（tag 不存在或仓库私有）".to_string(),
            _ => "连不上镜像源（网络受限/超时），试试换一个镜像源前缀".to_string(),
        },
    }))
}

/// GET /api/admin/shared-config —— 共享文件库当前生效配置 + 各应用挂载实况。
/// GET /api/admin/file-open-config —— 外部文件打开配置（系统管理员）。
pub async fn file_open_config_get(State(_s): State<Arc<AppState>>, _admin: AdminUser) -> Json<Value> {
    let cfg = crate::file_open::load();
    let env_set = std::env::var("ZW_HOST_FILEAPP_URL").ok().is_some_and(|v| !v.trim().is_empty());
    Json(json!({
        "webTemplate": cfg.web_template,
        "smbTemplate": cfg.smb_template,
        "fileTemplate": cfg.file_template,
        "envFallback": env_set,
    }))
}

/// POST /api/admin/file-open-config —— 保存外部文件打开配置（系统管理员）。
pub async fn file_open_config_set(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let get = |k: &str| {
        body.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let cfg = crate::file_open::FileOpenConfig {
        web_template: get("webTemplate"),
        smb_template: get("smbTemplate"),
        file_template: get("fileTemplate"),
    };
    crate::file_open::save(&cfg).map_err(ApiError::BadRequest)?;
    crate::journal::append_panel("INFO", "外部文件打开配置已更新（网页深链 / Mac SMB / Windows 模板）");
    Ok(Json(json!({ "ok": true })))
}

pub async fn shared_config_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<Value> {
    Json(shared_config_payload(&s).await)
}

/// POST /api/admin/shared-config —— 保存共享文件库配置：内存覆盖立即生效（影响后续
/// 应用容器创建的挂载），并持久化到 registry.settings.sharedConfig（重启保留）。
/// 说明：已运行容器仍挂旧路径，需「重启应用」让其切换到新位置。
pub async fn shared_config_set(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let dir = body.get("dir").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if dir.is_empty() {
        return Err(ApiError::BadRequest("共享目录路径不能为空".into()));
    }
    if !dir.starts_with('/') || dir.contains("..") || dir.contains('"') || dir.contains('\'') {
        return Err(ApiError::BadRequest("路径必须是主机绝对路径，且不能包含 .. 或引号".into()));
    }
    let isolation = match body.get("isolation").and_then(|v| v.as_str()).unwrap_or("global") {
        "user" => "user",
        _ => "global",
    }
    .to_string();
    let ro = body.get("ro").and_then(|v| v.as_bool()).unwrap_or(false);
    crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg {
        dir: Some(dir.clone()),
        isolation: Some(isolation.clone()),
        ro: Some(ro),
    });
    s.ai_settings.mutate_settings(|settings| {
        let cur = settings.as_object_mut().unwrap().entry("sharedConfig").or_insert_with(|| json!({}));
        if let Some(o) = cur.as_object_mut() {
            o.insert("dir".into(), json!(dir));
            o.insert("isolation".into(), json!(isolation));
            o.insert("ro".into(), json!(ro));
        }
    })?;
    crate::journal::append_panel("INFO", &format!("共享文件库配置已更新：dir={dir} isolation={isolation} ro={ro}（新挂载对之后重建的应用容器生效）"));
    // 交互化：容器级参数变更 → 全部应用登记 pending-rebuild（重建后清除；前端角标+一键入口）
    let reason = format!("共享设置变更（dir={dir} ro={ro}）");
    for a in s.apps.list() {
        crate::rebuild_pending::mark(&a.id, &reason);
    }
    crate::journal::append_panel("INFO", &format!("已为 {} 个应用登记「配置待生效」，可在应用卡片一键重建", s.apps.list().len()));
    Ok(Json(shared_config_payload(&s).await))
}

