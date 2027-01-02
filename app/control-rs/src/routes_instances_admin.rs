//! P5b 管理端实例路由：对齐 Node `http/routes/admin-instances.ts` 的 Docker 依赖端点。
//! unused-volumes / leftover-containers / resources GET / reset-device-id / DELETE app /
//! start / stop / restart / pull-update / update-status / update-all。

use crate::{
    auth::AdminUser,
    docker_image,
    docker_lifecycle::{self, OrphanContainer},
    docker_provision,
    docker_shared,
    error::{ApiError, ApiResult},
    journal,
    state::{AppState, UpgradeAllState},
};
use axum::{extract::{Path, Query, State}, Json};
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;

fn internal(e: String) -> ApiError {
    ApiError::Internal(e)
}

fn find_app(s: &AppState, id: &str) -> Result<crate::apps::AppRecord, ApiError> {
    s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))
}

// ---------- GET /api/admin/unused-volumes ----------
/// POST /api/admin/apps/{id}/rebuild：安全重建（交互化入口）。
/// 复用 provision 创建链：binds 全量重算 + keep_image 按具名 tag 引用（不固化 digest）。
/// 登录态/数据卷保留；微信闪断 1-2 分钟。成败均入 journal；成功清 pending。
/// POST /api/admin/apps/rebuild-all：共享库挂载管理「一键挂载全部」。
/// 仅处理存在 drift/pending 的应用；串行复用 rebuild_app 同一 run_instance 通道；
/// 单个失败继续其余，返回汇总。
pub async fn rebuild_all_apps(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<serde_json::Value>> {
    let mut targets = Vec::new();
    for a in s.apps.list() {
        let drifted = docker_shared::mount_drift_from_destinations(
            &docker_shared::inspect_container_mount_destinations(&a.container_name).await,
        );
        if drifted || crate::rebuild_pending::get(&a.id).is_some() {
            targets.push(a);
        }
    }
    if targets.is_empty() {
        return Ok(Json(json!({ "total": 0, "ok": [], "failed": [] })));
    }
    let total = targets.len();
    let mut oks: Vec<String> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    for inst in &targets {
        journal::append_instance(&inst.id, "[rebuild] 共享库批量挂载：重算挂载并重建（登录态保留，闪断 1-2 分钟）");
        let r = docker_lifecycle::run_instance(inst, true).await.map(|_| {
            crate::rebuild_pending::clear(&inst.id);
        });
        match r {
            Ok(_) => { journal::append_instance(&inst.id, "[rebuild] 批量挂载完成：pending 清除"); oks.push(inst.id.clone()); }
            Err(e) => { journal::append_instance(&inst.id, &format!("[rebuild] 批量挂载失败：{e}")); failed.push((inst.id.clone(), e)); }
        }
    }
    Ok(Json(json!({
        "total": total,
        "ok": oks,
        "failed": failed.iter().map(|(id, e)| json!({ "id": id, "error": e })).collect::<Vec<_>>(),
    })))
}

pub async fn rebuild_app(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let inst = s.apps.find(&id).ok_or(ApiError::NotFound("应用不存在".into()))?;
    journal::append_instance(&inst.id, "[rebuild] 用户触发重建：重算挂载（含 /shared）并按当前镜像 tag 重建，登录态保留，微信闪断 1-2 分钟");
    match docker_lifecycle::run_instance(&inst, true).await {
        Ok(_) => {
            crate::rebuild_pending::clear(&inst.id);
            journal::append_instance(&inst.id, "[rebuild] 重建完成：挂载已按当前配置生效，pending 清除");
            Ok(Json(json!({ "ok": true })))
        }
        Err(e) => {
            journal::append_instance(&inst.id, &format!("[rebuild] 重建失败：{e}（容器将按自愈策略恢复，可稍后重试）"));
            Err(internal(format!("重建失败：{e}")))
        }
    }
}

pub async fn unused_volumes(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<serde_json::Value>> {
    let referenced: HashSet<String> = s.apps.list().into_iter().map(|a| a.volume_name).collect();
    match docker_lifecycle::list_orphan_volumes(&referenced).await {
        Ok(vols) => Ok(Json(json!({ "volumes": vols.iter().map(|v| json!({
            "name": v.name,
            "createdAt": v.created_at,
            "sizeBytes": v.size_bytes,
        })).collect::<Vec<_>>() }))),
        Err(e) => Err(internal(format!("读取数据卷失败：{e}"))),
    }
}

// ---------- DELETE /api/admin/unused-volumes/{name} ----------
pub async fn delete_unused_volume(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(name): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if !docker_provision::is_volume_name(&name) {
        return Err(ApiError::BadRequest("卷名不合法".into()));
    }
    if s.apps.list().iter().any(|a| a.volume_name == name) {
        return Err(ApiError::ApiError409("该数据卷正被某个应用使用，不能删除".into()));
    }
    docker_lifecycle::remove_volume(&name).await.map_err(internal)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------- GET /api/admin/leftover-containers ----------
pub async fn leftover_containers(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<serde_json::Value>> {
    let known: HashSet<String> = s.apps.list().into_iter().map(|a| a.container_name).collect();
    match docker_lifecycle::list_orphan_containers(&known).await {
        Ok(list) => Ok(Json(json!({ "containers": list.iter().map(|c: &OrphanContainer| json!({
            "id": c.id, "name": c.name, "status": c.status, "volumeName": c.volume_name,
        })).collect::<Vec<_>>() }))),
        Err(e) => Err(internal(format!("读取容器失败：{e}"))),
    }
}

// ---------- DELETE /api/admin/leftover-containers/{idOrName} ----------
pub async fn delete_leftover_container(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id_or_name): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    if id_or_name.is_empty() {
        return Err(ApiError::BadRequest("参数不合法".into()));
    }
    if s.apps.list().iter().any(|a| a.container_name == id_or_name) {
        return Err(ApiError::ApiError409("该容器属于现存应用，不能在此删除".into()));
    }
    docker_lifecycle::remove_container_by_id(&id_or_name).await.map_err(internal)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------- GET /api/admin/apps/{id}/resources ----------
pub async fn get_resources(State(s): State<Arc<AppState>>, _admin: AdminUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    let mut current_mb = 0i64;
    if docker_shared::instance_runtime(&inst.container_name).await == "running" {
        current_mb = docker_shared::instance_memory_for_view(&inst.id, &inst.container_name).await;
    }
    Ok(Json(json!({
        "soft": inst.mem_soft_limit_mb,
        "hard": inst.mem_hard_limit_mb,
        "defaultSoft": crate::state::default_soft_mb(),
        "defaultHard": crate::state::default_hard_mb(),
        "currentMB": current_mb,
        "watchdogEnabled": crate::state::watchdog_enabled(),
        "intervalSec": crate::state::watchdog_interval_sec(),
    })))
}

// ---------- POST /api/admin/apps/{id}/reset-device-id ----------
pub async fn reset_device_id(State(s): State<Arc<AppState>>, _admin: AdminUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    match docker_lifecycle::regen_instance_machine_id(&inst).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(e) => Err(ApiError::BadRequest(format!("重置设备 ID 失败：{e}"))),
    }
}

// ---------- POST /api/admin/apps/{id}/migrate-data-root （后台数据目录迁移，1.3.2 新增） ----------
pub async fn migrate_data_root(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    {
        let mut map = s.provisioning.lock().await;
        if map.contains_key(&inst.id) {
            return Err(ApiError::ApiError409("应用正在安装/更新，等它结束后再迁移".into()));
        }
        map.insert(inst.id.clone(), chrono::Utc::now().timestamp_millis());
    }
    journal::append_instance(&inst.id, "开始数据目录迁移（停容器 → 复制 → 校验 → 换卷 → 启动，详见应用日志）…");
    journal::append_panel("INFO", &format!("应用「{}」(id={id}) 发起数据目录迁移", inst.name));
    let s2 = s.clone();
    let inst2 = inst.clone();
    tokio::spawn(async move {
        match docker_provision::migrate_instance_volume(&inst2, &docker_shared::wechat_image()).await {
            Ok(()) => {
                journal::append_instance(&inst2.id, "数据目录迁移完成 ✅");
            }
            Err(e) => {
                journal::append_instance(&inst2.id, &format!("数据目录迁移失败：{e}"));
                journal::append_panel("ERROR", &format!("应用「{}」数据目录迁移失败：{e}", inst2.name));
            }
        }
        s2.provisioning.lock().await.remove(&inst2.id);
    });
    Ok(Json(json!({ "ok": true, "migrating": true })))
}

// ---------- DELETE /api/admin/apps/{id}?purge=1 ----------
#[derive(Debug, serde::Deserialize)]
pub struct PurgeQuery {
    pub purge: Option<String>,
}
pub async fn delete_app(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Query(q): Query<PurgeQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let purge = matches!(q.purge.as_deref(), Some("1") | Some("true"));
    let inst = find_app(&s, &id)?;
    if s.provisioning.lock().await.contains_key(&id) {
        return Err(ApiError::ApiError409("应用正在创建，请等它结束后再删除（拉取卡住时几分钟内会自动判定失败）".into()));
    }
    journal::append_panel(
        "INFO",
        &format!("删除应用「{}」(id={id}){}「 · 同时清除数据卷」", inst.name, if purge { " · 同时清除数据卷" } else { " · 保留数据卷" }),
    );
    docker_lifecycle::delete_app(&inst, purge).await.map_err(internal)?;
    s.apps.remove(&id, &s.users)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------- POST /api/admin/apps/{id}/start ----------
pub async fn start_app(State(s): State<Arc<AppState>>, admin: AdminUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    if s.provisioning.lock().await.contains_key(&id) {
        return Ok(Json(json!({ "ok": true, "started": true }))); // 已在创建中：忽略重复
    }
    if docker_shared::instance_runtime(&inst.container_name).await == "missing" {
        journal::append_panel("INFO", &format!("重新创建应用「{}」(id={}) 的容器", inst.name, inst.id));
        begin_provisioning(&s, &inst, "重试创建").await;
        return Ok(Json(json!({ "ok": true, "started": true })));
    }
    match docker_lifecycle::ensure_running(&inst).await {
        Ok(()) => {
            journal::append_panel("INFO", &format!("启动应用「{}」(id={}) by {}", inst.name, inst.id, admin.0.username));
            Ok(Json(json!({ "ok": true })))
        }
        Err(e) => {
            journal::append_panel("ERROR", &format!("启动应用「{}」(id={}) 失败：{e}", inst.name, inst.id));
            Err(ApiError::Internal(format!("启动失败：{e}")))
        }
    }
}

// ---------- POST /api/admin/apps/{id}/stop ----------
pub async fn stop_app(State(s): State<Arc<AppState>>, _admin: AdminUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    match docker_lifecycle::stop_instance(&inst).await {
        Ok(()) => {
            journal::append_panel("INFO", &format!("停止应用「{}」(id={})", inst.name, inst.id));
            Ok(Json(json!({ "ok": true })))
        }
        Err(e) => {
            journal::append_panel("ERROR", &format!("停止应用「{}」(id={}) 失败：{e}", inst.name, inst.id));
            Err(ApiError::Internal(format!("停止失败：{e}")))
        }
    }
}

// ---------- POST /api/admin/apps/{id}/restart （keepImage 重建） ----------
pub async fn restart_app(State(s): State<Arc<AppState>>, _admin: AdminUser, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    journal::append_panel("INFO", &format!("重启应用「{}」(id={})", inst.name, inst.id));
    match docker_lifecycle::run_instance(&inst, true).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(e) => {
            journal::append_panel("ERROR", &format!("重启应用「{}」(id={}) 失败：{e}", inst.name, inst.id));
            Err(ApiError::Internal(format!("重启失败：{e}")))
        }
    }
}

// ---------- 后台创建（对齐 context.beginProvisioning） ----------
pub async fn begin_provisioning(s: &Arc<AppState>, inst: &crate::apps::AppRecord, what: &str) {
    {
        let mut map = s.provisioning.lock().await;
        if map.contains_key(&inst.id) {
            return; // 已在创建中
        }
        map.insert(inst.id.clone(), chrono::Utc::now().timestamp_millis());
    }
    // 先写"未完成"占位：创建途中面板重启，卡片事后能解释
    let _ = s.apps.set_create_error(&inst.id, Some(("上次创建没有完成（创建途中面板重启了）", "点卡片上的「重试创建」即可，数据不受影响。")));
    journal::append_instance(&inst.id, &format!("开始{what}容器（本地没有应用镜像时会先拉取，首次可能要几分钟）"));
    let inst = inst.clone();
    let s = s.clone();
    let what = what.to_string();
    tokio::spawn(async move {
        match docker_lifecycle::run_instance(&inst, false).await {
            Ok(()) => {
                let _ = s.apps.set_create_error(&inst.id, None);
                journal::append_panel("INFO", &format!("{what}应用「{}」(id={}) 成功", inst.name, inst.id));
            }
            Err(e) => {
                let _ = s.apps.set_create_error(&inst.id, Some((&e, "")));
                journal::append_instance(&inst.id, &format!("{what}失败：{e}"));
                journal::append_panel("ERROR", &format!("{what}应用「{}」(id={}) 失败：{e}", inst.name, inst.id));
            }
        }
        s.provisioning.lock().await.remove(&inst.id);
    });
}

// ---------- POST /api/admin/apps/{id}/pull-update （后台升级） ----------
pub async fn pull_update(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    body: Option<Json<serde_json::Value>>,
) -> ApiResult<Json<serde_json::Value>> {
    let inst = find_app(&s, &id)?;
    // 可选 body.tag：非空 = 给该应用设置独立镜像 tag（validate_tag 校验）；
    // 空串 = 清除独立 tag 回归全局；缺省/无 tag 键 = 不动，仅按当前生效镜像升级。
    if let Some(tag) = body.and_then(|Json(v)| v.get("tag").and_then(|t| t.as_str()).map(String::from)) {
        let tag = tag.trim().to_string();
        if tag != inst.image_tag.as_deref().unwrap_or("") {
            s.apps.set_image_tag(&id, Some(&tag))?;
            let prev = inst.image_tag.clone().unwrap_or_else(|| "跟随全局".into());
            if tag.is_empty() {
                journal::append_instance(&id, &format!("清除独立镜像 tag（原 {prev}），回归全局应用镜像 tag"));
                journal::append_panel("INFO", &format!("应用「{}」(id={id}) 清除独立镜像 tag（原 {prev}）", inst.name));
            } else {
                journal::append_instance(&id, &format!("设置独立镜像 tag：{tag}（原 {prev}）"));
                journal::append_panel("INFO", &format!("应用「{}」(id={id}) 设置独立镜像 tag：{tag}（原 {prev}）", inst.name));
            }
        }
    }
    let inst = find_app(&s, &id)?;
    if s.upgrade_all_state.read().unwrap().running {
        return Err(ApiError::ApiError409("「一键升级全部应用」进行中，请等它完成".into()));
    }
    if s.upgrading_ids.lock().await.contains(&id) {
        return Err(ApiError::ApiError409("该应用已在升级中".into()));
    }
    s.upgrading_ids.lock().await.insert(id.clone());
    journal::append_panel("INFO", &format!("升级应用「{}」(id={})：拉取最新镜像后重建", inst.name, inst.id));
    let mut inst2 = inst.clone();
    let s2 = s.clone();
    tokio::spawn(async move {
        // 全局应用镜像已满足新类型要求时，先解除 bundled 临时绑定再升级（回归全局镜像）
        if docker_image::release_bundled_tag_if_global_ok(&s2.apps, &inst2).await {
            if let Some(x) = s2.apps.find(&inst2.id) {
                inst2 = x;
            }
        }
        let r = docker_lifecycle::upgrade_instance(&inst2, false).await;
        match &r {
            Ok(()) => journal::append_panel("INFO", &format!("升级应用「{}」(id={}) 完成", inst2.name, inst2.id)),
            Err(e) => journal::append_panel("ERROR", &format!("升级应用「{}」(id={}) 失败：{e}", inst2.name, inst2.id)),
        }
        s2.upgrading_ids.lock().await.remove(&inst2.id);
        // 无其它升级在跑时顺手清理旧镜像
        if s2.upgrading_ids.lock().await.is_empty() && !s2.upgrade_all_state.read().unwrap().running {
            docker_image::prune_old_images().await;
        }
    });
    Ok(Json(json!({ "ok": true, "started": true })))
}

// ---------- GET /api/admin/apps/update-status ----------
pub async fn update_status(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<serde_json::Value>> {
    let latest = docker_image::latest_instance_image_id().await;
    let list = s.apps.list();
    let mut apps = Vec::new();
    let mut outdated_ids: Vec<String> = Vec::new();
    for inst in &list {
        // 独立 tag 应用按其自身镜像引用比较，其余按全局锁定 tag 比较
        let img = docker_image::instance_image(inst);
        let outdated = docker_image::app_image_behind_ref(&inst.container_name, &img).await;
        if outdated {
            outdated_ids.push(inst.id.clone());
        }
        apps.push(json!({ "id": inst.id, "name": inst.name, "outdated": outdated, "imageTag": inst.image_tag }));
    }
    let upgrade_all = s.upgrade_all_state.read().unwrap().clone();
    let upgrading_ids: Vec<String> = s.upgrading_ids.lock().await.iter().cloned().collect();
    Ok(Json(json!({
        "known": latest.is_some(),
        "outdatedCount": outdated_ids.len(),
        "outdatedIds": outdated_ids,
        "apps": apps,
        "remoteNewer": docker_image::remote_instance_image_newer(),
        "upgradeAll": {
            "running": upgrade_all.running, "total": upgrade_all.total,
            "done": upgrade_all.done, "failed": upgrade_all.failed, "phase": upgrade_all.phase,
        },
        "upgradingIds": upgrading_ids,
        // 应用镜像升级/创建时的拉取进度（当前层口径，与创建应用一致）；无进行中的拉取时为 null。
        "pull": docker_image::current_pull().map(|p| {
            json!({
                "image": p.image, "downloadedMB": p.downloaded_mb, "totalMB": p.total_mb,
                "layerIndex": p.layer_index, "layerTotal": p.layer_total, "layersDone": p.layers_done,
            })
        }),
    })))
}

// ---------- POST /api/admin/apps/update-all （后台批量升级） ----------
pub async fn update_all(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<serde_json::Value>> {
    {
        let st = s.upgrade_all_state.read().unwrap();
        if st.running {
            return Err(ApiError::ApiError409("一键升级正在进行中，请等待完成".into()));
        }
    }
    if !s.upgrading_ids.lock().await.is_empty() {
        return Err(ApiError::ApiError409("有应用正在单独升级，请等它完成".into()));
    }
    *s.upgrade_all_state.write().unwrap() = UpgradeAllState {
        running: true,
        total: 0,
        done: 0,
        failed: 0,
        phase: "拉取最新应用镜像…".into(),
    };
    let s2 = s.clone();
    tokio::spawn(async move {
        let _ = run_upgrade_all(&s2).await;
    });
    Ok(Json(json!({ "ok": true, "started": true })))
}

async fn run_upgrade_all(s: &Arc<AppState>) -> Result<(), ()> {
    // ① 共享拉取全局镜像（失败不致命；独立 tag 应用随后按各自 tag 再拉）
    if docker_image::pull_image().await.is_err() {
        journal::append_panel("WARN", "一键升级：拉取镜像失败，改用本地镜像重建");
    }
    // ①b bundled 临时绑定解除：全局镜像已满足新类型要求的应用回归全局（不再钉在 snapshot）
    for inst in s.apps.list() {
        docker_image::release_bundled_tag_if_global_ok(&s.apps, &inst).await;
    }
    // ② 按各应用生效镜像判定过期（独立 tag 应用按其自身 tag 比较）
    let mut outdated: Vec<(crate::apps::AppRecord, String)> = Vec::new();
    for inst in s.apps.list() {
        let img = docker_image::instance_image(&inst);
        if docker_image::app_image_behind_ref(&inst.container_name, &img).await {
            outdated.push((inst, img));
        }
    }
    let total = outdated.len();
    s.upgrade_all_state.write().unwrap().total = total;
    if total == 0 {
        journal::append_panel("INFO", "一键升级：所有应用已是最新镜像");
        *s.upgrade_all_state.write().unwrap() = UpgradeAllState::default();
        return Ok(());
    }
    // ③ 逐个重建（共享拉取已做，跳过单独 pull）
    let mut done = 0usize;
    let mut failed = 0usize;
    for (inst, img) in outdated {
        s.upgrade_all_state.write().unwrap().phase = format!("升级「{}」…", inst.name);
        s.upgrading_ids.lock().await.insert(inst.id.clone());
        journal::append_panel("INFO", &format!("一键升级应用「{}」(id={})…", inst.name, inst.id));
        // 独立 tag 应用先补拉自身镜像（全局共享拉取不覆盖它）
        if inst.image_tag.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false)
            && docker_image::pull_image_for(&img).await.is_err()
        {
            journal::append_panel("WARN", &format!("一键升级：拉取 {img} 失败，改用本地镜像重建"));
        }
        if docker_lifecycle::upgrade_instance(&inst, true).await.is_err() {
            failed += 1;
            journal::append_panel("ERROR", &format!("一键升级应用「{}」(id={}) 失败", inst.name, inst.id));
        }
        s.upgrading_ids.lock().await.remove(&inst.id);
        done += 1;
        let mut st = s.upgrade_all_state.write().unwrap();
        st.done = done;
        st.failed = failed;
    }
    journal::append_panel(
        "INFO",
        &format!("一键升级全部应用完成：成功 {}、失败 {}", done - failed, failed),
    );
    docker_image::prune_old_images().await;
    s.upgrade_all_state.write().unwrap().running = false;
    s.upgrade_all_state.write().unwrap().phase = String::new();
    Ok(())
}

/// 批量挂载编排（纯逻辑，供单测）：串行逐个执行 action，单个失败记录后继续；返回成功/失败清单。
pub fn batch_rebuild_plan(
    ids: &[String],
    mut action: impl FnMut(&str) -> Result<(), String>,
) -> (Vec<String>, Vec<(String, String)>) {
    let mut ok: Vec<String> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    for id in ids {
        match action(id) {
            Ok(_) => ok.push(id.clone()),
            Err(e) => failed.push((id.clone(), e)),
        }
    }
    (ok, failed)
}

#[cfg(test)]
mod batch_tests {
    use super::batch_rebuild_plan;

    #[test]
    fn batch_continues_after_failure() {
        let ids: Vec<String> = vec!["a".into(), "b".into(), "c".into()];
        let (ok, failed) = batch_rebuild_plan(&ids, |id| {
            if id == "b" { Err("重建失败：模拟".to_string()) } else { Ok(()) }
        });
        assert_eq!(ok, vec!["a", "c"]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, "b");
    }
}
