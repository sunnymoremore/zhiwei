//! 局域网桥接路由：全局桥接配置（镜像与网络页）+ 单应用网络模式（应用设置）。
use crate::{
    auth::AdminUser,
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{
    extract::{Path, State},
    Json,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// GET 全局桥接配置 + 网络状态 + 各应用网络模式汇总。
pub async fn bridge_get(State(s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<Value>> {
    let reg = crate::registry::global().ok_or_else(|| ApiError::BadRequest("registry 未就绪".into()))?;
    let mut out = crate::lan_bridge::global_public(&reg);
    if let Some(o) = out.as_object_mut() {
        o.insert("usedIps".into(), json!(crate::lan_bridge::used_ips(&reg, "")));
        o.insert("networkStatus".into(), crate::lan_bridge::network_status().await);
        // 汇总各应用的桥接模式，前端一页管理
        let apps = s
            .apps
            .list()
            .into_iter()
            .map(|a| {
                let cfg = crate::lan_bridge::app_network(&reg, &a.id);
                json!({ "id": a.id, "name": a.name, "kind": a.kind(),
                        "mode": cfg.get("mode").cloned().unwrap_or_else(|| json!("isolated")),
                        "ip": cfg.get("ip").cloned().unwrap_or_else(|| json!("auto")) })
            })
            .collect::<Vec<_>>();
        o.insert("apps".into(), json!(apps));
    }
    Ok(Json(out))
}

/// PUT 全局桥接配置：enabled=true 时先确保 macvlan 网络存在（失败则配置不落盘）。
pub async fn bridge_save(_admin: AdminUser, Json(body): Json<Value>) -> ApiResult<Json<Value>> {
    let reg = crate::registry::global().ok_or_else(|| ApiError::BadRequest("registry 未就绪".into()))?;
    let existing = crate::lan_bridge::global_public(&reg);
    let mut merged = existing.as_object().cloned().unwrap_or_default();
    for (k, v) in body.as_object().cloned().unwrap_or_default() {
        if k == "updatedAt" || k == "usedIps" || k == "networkStatus" {
            continue;
        }
        merged.insert(k, v);
    }
    let clean = crate::lan_bridge::sanitize_global(&Value::Object(merged))?;
    // 先落盘再建网络：ensure_lan_network 读取的就是已保存配置（顺序反了会读到旧的 enabled=false）
    let saved = crate::lan_bridge::global_save(&reg, &clean)?;
    if clean.get("enabled").and_then(|v| v.as_bool()) == Some(true) {
        crate::lan_bridge::ensure_lan_network().await.map_err(ApiError::BadRequest)?;
    }
    crate::journal::append_panel("INFO", &format!(
        "[lan-bridge] 桥接配置已更新（enabled={}，interface={}，subnet={}）",
        saved.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
        saved.get("interface").and_then(|v| v.as_str()).unwrap_or(""),
        saved.get("subnet").and_then(|v| v.as_str()).unwrap_or(""),
    ));
    Ok(Json(saved))
}

/// GET 单应用网络配置。
pub async fn app_network_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    if s.apps.find(&id).is_none() {
        return Err(ApiError::NotFound("应用不存在".into()));
    }
    let reg = crate::registry::global().ok_or_else(|| ApiError::BadRequest("registry 未就绪".into()))?;
    Ok(Json(crate::lan_bridge::app_network(&reg, &id)))
}

/// PATCH 单应用网络模式（isolated / lan-bridge + ip）。生效需重建应用容器。
pub async fn app_network_save(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let reg = crate::registry::global().ok_or_else(|| ApiError::BadRequest("registry 未就绪".into()))?;
    let saved = crate::lan_bridge::app_network_save(&reg, &id, &body)?;
    crate::journal::append_panel("INFO", &format!(
        "[lan-bridge] 应用 {}（{}）网络模式 = {}，IP = {}；重建应用后生效",
        inst.name,
        id,
        saved.get("mode").and_then(|v| v.as_str()).unwrap_or("isolated"),
        saved.get("ip").and_then(|v| v.as_str()).unwrap_or("auto"),
    ));
    Ok(Json(saved))
}
