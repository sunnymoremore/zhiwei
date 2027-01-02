//! OpenAPI 3 文档（对齐 Node `@fastify/swagger` 生成的 /api/admin/openapi.json）。
//! 端点仅系统管理员可见（前端不运行时调用，仅用于 API 类型再生成）；这里用与 main.rs 同步的
//! 路由表 + Node 的 TAG_RULES 分组生成结构完整的静态文档，保证 drop-in 形状一致。
use serde_json::{json, Value};
use utoipa::{OpenApi, ToSchema};

// ---------- utoipa：核心实体 schema + 关键路由注解 ----------
// 目标：让 Rust 自身（不依赖 Node @fastify/swagger）产出带 request/response schema 的 openapi.json，
// 供 UI `openapi-typescript` 生成 api-schema.gen.ts。下面 schema 覆盖 UI 类型最依赖的核心实体；
// 其余路由仍由下方静态路由表（ROUTES）保证全路径覆盖，document() 把两者合并。

/// 登录请求体。
#[derive(ToSchema)]
#[allow(unused)]
struct LoginBody {
    username: String,
    password: String,
}
/// 公开用户视图（对齐 PublicUser）。
#[derive(ToSchema)]
#[allow(unused)]
struct PublicUser {
    id: String,
    username: String,
    role: String,
    disabled: bool,
}
/// whoami / 登录成功响应。
#[derive(ToSchema)]
#[allow(unused)]
struct WhoamiResponse {
    user: PublicUser,
}
/// 统一错误响应。
#[derive(ToSchema)]
#[allow(unused)]
struct ErrorBody {
    error: String,
}
/// 应用公开视图（对齐 AppRecord::public_view）。
#[derive(ToSchema)]
#[allow(unused)]
struct AppView {
    id: String,
    name: String,
    kind: String,
    icon: Option<String>,
    created_at: String,
    created_by: String,
    mem_soft_limit_mb: Option<f64>,
    mem_hard_limit_mb: Option<f64>,
    custom_launch: Option<String>,
    image_tag: Option<String>,
}
/// 应用列表响应。
#[derive(ToSchema)]
#[allow(unused)]
struct AppsResponse {
    apps: Vec<AppView>,
}
/// 账号视图。
#[derive(ToSchema)]
#[allow(unused)]
struct AccountView {
    id: String,
    username: String,
    role: String,
    disabled: bool,
    created_at: String,
}
/// 账号列表响应。
#[derive(ToSchema)]
#[allow(unused)]
struct AccountsResponse {
    accounts: Vec<AccountView>,
}

/// 关键路由的 utoipa 注解桩（仅用于抽取 schema，非真实 handler）。
#[allow(dead_code)]
mod annotated {
    use super::*;
    #[utoipa::path(
        post, path = "/api/session/open",
        request_body = LoginBody,
        responses((status = 200, description = "登录成功", body = WhoamiResponse), (status = 401, description = "凭据错误", body = ErrorBody))
    )]
    async fn login() {}
    #[utoipa::path(
        get, path = "/api/session/whoami",
        responses((status = 200, description = "当前会话", body = WhoamiResponse), (status = 401, description = "未登录", body = ErrorBody))
    )]
    async fn whoami() {}
    #[utoipa::path(
        get, path = "/api/apps",
        responses((status = 200, description = "应用列表", body = AppsResponse), (status = 401, description = "未登录", body = ErrorBody))
    )]
    async fn apps() {}
    #[utoipa::path(
        get, path = "/api/admin/accounts",
        responses((status = 200, description = "账号列表", body = AccountsResponse), (status = 403, description = "无权限", body = ErrorBody))
    )]
    async fn accounts() {}
}

#[derive(OpenApi)]
#[openapi(
    paths(annotated::login, annotated::whoami, annotated::apps, annotated::accounts),
    components(schemas(LoginBody, PublicUser, WhoamiResponse, ErrorBody, AppView, AppsResponse, AccountView, AccountsResponse))
)]
struct ApiDoc;


/// 路由表（路径 + 方法），与 main.rs `build_router` 保持同步。
/// 参数归一化为 {id}；不含 `/api/{*path}` 兜底与 `//` 伪路由。
const ROUTES: &[(&str, &[&str])] = &[
    ("/api/public/version", &["get"]),
    ("/api/session/open", &["post"]),
    ("/api/session/close", &["post"]),
    ("/api/session/whoami", &["get"]),
    ("/api/admin/feedback/categories", &["get"]),
    ("/api/public/community", &["get"]),
    ("/api/admin/feedback/config", &["get", "post", "delete"]),
    ("/api/admin/feedback/preview", &["get"]),
    ("/api/admin/feedback/issue", &["post"]),
    ("/api/admin/service-log", &["get"]),
    ("/api/admin/accounts", &["get", "post"]),
    ("/api/admin/accounts/{id}/role", &["post"]),
    ("/api/admin/accounts/{id}/apps", &["post"]),
    ("/api/admin/accounts/{id}/disable", &["post"]),
    ("/api/admin/accounts/{id}/reset", &["post"]),
    ("/api/admin/accounts/{id}/rename", &["post"]),
    ("/api/admin/accounts/{id}", &["delete"]),
    ("/api/account/credentials", &["post"]),
    ("/api/admin/apps", &["post"]),
    ("/api/apps", &["get"]),
    ("/api/apps/{id}/logs", &["get"]),
    ("/api/apps/{id}/selfcheck", &["post"]),
    ("/api/apps/{id}/wake", &["post"]),
    ("/api/admin/apps/update-status", &["get"]),
    ("/api/admin/apps/update-all", &["post"]),
    ("/api/admin/apps/check-updates", &["post"]),
    ("/api/admin/unused-volumes", &["get"]),
    ("/api/admin/unused-volumes/{name}", &["delete"]),
    ("/api/admin/leftover-containers", &["get"]),
    ("/api/admin/leftover-containers/{idOrName}", &["delete"]),
    ("/api/admin/apps/{id}/resources", &["get"]),
    ("/api/admin/apps/{id}/reset-device-id", &["post"]),
    ("/api/admin/apps/{id}", &["delete"]),
    ("/api/admin/apps/{id}/start", &["post"]),
    ("/api/admin/apps/{id}/stop", &["post"]),
    ("/api/admin/apps/{id}/restart", &["post"]),
    ("/api/admin/apps/{id}/pull-update", &["post"]),
    ("/api/admin/inspect", &["get"]),
    ("/api/admin/apps/{id}/volume", &["get", "delete"]),
    ("/api/admin/apps/{id}/volume/mkdir", &["post"]),
    ("/api/admin/apps/{id}/volume/move", &["post"]),
    ("/api/admin/apps/{id}/volume/download", &["get"]),
    ("/api/admin/apps/{id}/volume/upload", &["post"]),
    ("/api/admin/apps/{id}/volume/backup", &["get"]),
    ("/api/admin/apps/{id}/volume/extract", &["post"]),
    ("/api/admin/apps/{id}/volume/restore", &["post"]),
    ("/api/admin/apps/{id}/volume/jobs/{job}", &["get"]),
    ("/api/admin/apps/{id}/chat-backup", &["get", "post"]),
    ("/api/admin/apps/{id}/chat-backup/jobs/{job}", &["get"]),
    ("/api/admin/apps/{id}/chat-backup/{entryId}/download", &["get"]),
    ("/api/admin/apps/{id}/chat-backup/{entryId}", &["delete"]),
    ("/api/admin/apps/{id}/chat-backup/{entryId}/restore", &["post"]),
    ("/api/admin/apps/{id}/rename", &["post"]),
    ("/api/admin/apps/{id}/avatar", &["post"]),
    ("/api/admin/apps/{id}/launch", &["post"]),
    ("/api/admin/apps/{id}/resources", &["put"]),
    ("/api/admin/apps/{id}/night-restart", &["post"]),
    ("/api/admin/apps/{id}/idle-sleep", &["post"]),
    ("/api/admin/apps/{id}/users", &["post"]),
    ("/api/apps/{id}/guest-log", &["post"]),
    ("/api/admin/shared-config", &["get", "post"]),
    ("/api/admin/file-open-config", &["get", "post"]),
    ("/api/admin/image-config", &["get", "post"]),
    ("/api/admin/image-config/check", &["post"]),
    ("/api/public/panel-config", &["get"]),
    ("/api/admin/panel-config", &["post"]),
    ("/api/admin/feature-flags", &["get"]),
    ("/api/admin/host-tree", &["get"]),
    ("/api/admin/ai-models", &["get", "post"]),
    ("/api/admin/ai-models/verify", &["post"]),
    ("/api/admin/models", &["get", "post"]),
    ("/api/admin/models/{mid}", &["delete", "patch"]),
    ("/api/admin/models/selection", &["post"]),
    ("/api/admin/models/verify", &["post"]),
    ("/api/admin/models/infer-tags", &["get"]),
    ("/api/admin/unread-notify", &["post"]),
    ("/api/admin/auto-reply-enabled", &["post"]),
    ("/api/admin/adaptive-poll", &["get", "post"]),
    ("/api/apps/{id}/auto-reply/config", &["get", "post"]),
    ("/api/apps/{id}/auto-reply/personas", &["get"]),
    ("/api/apps/{id}/scheduled", &["get", "post"]),
    ("/api/apps/{id}/scheduled/{tid}", &["delete", "patch"]),
    ("/api/apps/{id}/import-file", &["post"]),
    ("/api/apps/{id}/shared-import", &["post"]),
    ("/api/apps/{id}/collect", &["post"]),
    ("/api/apps/{id}/storage", &["delete", "get"]),
    ("/api/apps/{id}/host-dir", &["get"]),
    ("/api/apps/{id}/shared", &["get"]),
    ("/api/apps/{id}/export-file", &["get"]),
    ("/api/apps/{id}/shared-file", &["delete", "get"]),
    ("/api/apps/{id}/save-file", &["post"]),
    ("/api/apps/{id}/save-shared-file", &["post"]),
    ("/api/apps/{id}/edit-backups", &["get"]),
    ("/api/apps/{id}/edit-backup-file", &["delete", "get"]),
    ("/api/apps/{id}/edit-backups/restore", &["post"]),
    ("/api/apps/{id}/export-all", &["get"]),
    ("/api/apps/{id}/pilot/beat", &["post"]),
    ("/api/apps/{id}/pilot", &["get"]),
    ("/api/apps/{id}/pilot/grab", &["post"]),
    ("/api/apps/{id}/send-keys", &["post"]),
    ("/api/apps/{id}/ticket", &["post"]),
    ("/api/apps/{id}/push-text", &["post"]),
    ("/api/apps/{id}/push-image", &["post"]),
    ("/api/apps/{id}/share-image", &["get"]),
    ("/api/apps/{id}/push-path", &["post"]),
    ("/api/apps/{id}/wb-insert", &["post"]),
    ("/api/apps/{id}/open-url", &["post"]),
    ("/api/apps/{id}/shares/history", &["delete", "get", "post"]),
    ("/api/apps/{id}/shares/history/{key}", &["delete", "get"]),
    ("/api/apps/{id}/auto-reply/models", &["post"]),
    ("/api/apps/{id}/auto-reply/verify", &["post"]),
    ("/api/apps/{id}/scheduled/compose", &["post"]),
    ("/api/apps/{id}/contacts", &["get"]),
    ("/api/apps/{id}/auto-reply/history", &["delete", "get"]),
    ("/api/apps/{id}/auto-reply/history/{rid}", &["delete"]),
    ("/api/apps/{id}/auto-reply/style-samples", &["delete", "get", "post"]),
    ("/api/apps/{id}/auto-reply/learn-style", &["post"]),
    ("/api/apps/{id}/unread/config", &["get"]),
    ("/api/apps/{id}/unread/check", &["post"]),
    ("/api/apps/{id}/unread/events", &["get"]),
    ("/api/ai-alerts/events", &["get"]),
    ("/api/ai-alerts/test", &["post"]),
    ("/api/apps/{id}/scheduled/{tid}/run", &["post"]),
    ("/api/apps/{id}/unread/locate", &["post"]),
    ("/api/apps/{id}/auto-reply/draft", &["post"]),
    ("/api/apps/{id}/auto-reply/send", &["post"]),
    ("/api/apps/{id}/auto-reply/check", &["post"]),
    ("/api/build", &["get"]),
    ("/api/admin/updates/latest", &["post"]),
    ("/api/admin/panel/upgrade", &["post"]),
    ("/api/admin/panel/refresh", &["post"]),
    ("/api/admin/panel/snapshot-status", &["get"]),
    ("/api/admin/panel/rollback-stable", &["post"]),
    ("/api/admin/panel/upgrade-result", &["get"]),
    ("/api/admin/panel/upgrade-progress", &["get"]),
    ("/api/admin/panel/auto-upgrade", &["get", "post"]),
    ("/api/apps/{id}/im/status", &["get"]),
    ("/api/admin/apps/{id}/wechat/install", &["post"]),
    ("/api/admin/apps/{id}/wechat/update", &["post"]),
    ("/api/admin/apps/{id}/logs", &["get"]),
    ("/api/apps/{id}/link-prompt/events", &["get"]),
    ("/api/apps/{id}/link-prompt/status", &["get"]),
    ("/api/apps/{id}/link-prompt/dismiss", &["post"]),
    ("/api/apps/{id}/link-prompt/confirm", &["post"]),
];

/// 按路径前缀分组（对齐 Node openapi.ts TAG_RULES）。
fn tag_of(url: &str) -> &'static str {
    const RULES: &[(&str, &str)] = &[
        ("/api/auth/", "认证与会话"),
        ("/api/admin/version", "面板版本"),
        ("/api/admin/users", "子账号"),
        ("/api/admin/orphan", "系统运维"),
        ("/api/admin/panel-log", "系统运维"),
        ("/api/admin/diagnostics", "系统运维"),
        ("/volume", "数据卷"),
        ("/chat-backup", "聊天备份"),
        ("auto-reply", "AI 辅助"),
        ("ai-alerts", "AI 告警"),
        ("/unread", "未读提醒"),
        ("/scheduled", "定时发送"),
        ("adaptive-poll", "系统运维"),
        ("/api/admin/apps", "应用管理"),
        ("/api/apps", "应用列表"),
        ("/api/version", "面板版本"),
    ];
    for (prefix, tag) in RULES {
        if url.starts_with(prefix) {
            return tag;
        }
    }
    "桌面"
}

/// 生成 OpenAPI 3 文档。
pub fn document() -> Value {
    let mut paths = serde_json::Map::new();
    for (path, methods) in ROUTES {
        let mut ops = serde_json::Map::new();
        for m in *methods {
            let tag = tag_of(path).to_string();
            let op_id = format!(
                "{}_{}",
                m,
                path.split('/').filter(|s| !s.is_empty())
                    .map(|s| if s.starts_with('{') { "byId" } else { s })
                    .collect::<Vec<_>>().join("_")
            );
            ops.insert(
                m.to_string(),
                json!({
                    "operationId": op_id,
                    "tags": [tag],
                    "responses": {
                        "200": { "description": "成功" },
                        "400": { "description": "请求不合法" },
                        "401": { "description": "未登录" },
                        "403": { "description": "无权限" },
                        "500": { "description": "内部错误" }
                    },
                    "security": [ { "cookie": [] } ]
                }),
            );
        }
        // 路径参数保持 {} 形式（OpenAPI 用 {id}，与 axum 一致）
        paths.insert(path.to_string(), Value::Object(ops));
    }
    let mut doc = json!({
        "openapi": "3.0.3",
        "info": {
            "title": "知微面板 API",
            "description": "自托管应用面板（微信 / QQ / Chromium 等）的 HTTP 接口。所有错误响应统一为 { error: string }。",
            "version": crate::release::panel_version(),
        },
        "components": {
            "securitySchemes": {
                "cookie": {
                    "type": "apiKey",
                    "in": "cookie",
                    "name": "zhiwei_sess",
                    "description": "登录会话 cookie"
                }
            }
        },
        "paths": Value::Object(paths),
    });

    // 合并 utoipa 生成物：components.schemas（核心实体）+ 关键路由的富化 op（requestBody / content schema）。
    // 保留静态路由表的全路径覆盖；对已注解路由按方法用 utoipa 的富 op 覆盖骨架 op。
    if let Ok(u) = serde_json::to_value(ApiDoc::openapi()) {
        if let Some(schemas) = u.pointer("/components/schemas").cloned() {
            doc["components"]
                .as_object_mut()
                .map(|c| c.insert("schemas".into(), schemas));
        }
        if let Some(upaths) = u.get("paths").and_then(|p| p.as_object()) {
            if let Some(sp) = doc["paths"].as_object_mut() {
                for (path, ops) in upaths {
                    let entry = sp.entry(path.clone()).or_insert_with(|| json!({}));
                    if let (Some(um), Some(sm)) = (ops.as_object(), entry.as_object_mut()) {
                        for (method, op) in um {
                            sm.insert(method.clone(), op.clone());
                        }
                    }
                }
            }
        }
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_has_expected_shape() {
        let d = document();
        assert_eq!(d["openapi"], "3.0.3");
        assert_eq!(d["info"]["title"], "知微面板 API");
        assert!(d["info"]["version"].as_str().unwrap().len() > 0);
        assert!(d["paths"]["/api/session/open"]["post"]["tags"][0].as_str().is_some());
        assert!(d["paths"]["/api/build"]["get"]["tags"][0].as_str().is_some());
        // 路由表应覆盖全部已实现路由（与 main.rs 同步，避免文档漂移）
        assert!(d["paths"].get("/api/admin/feedback/config").is_some());
        assert!(d["paths"].get("/api/admin/feedback/config").unwrap().get("delete").is_some());
        assert!(d["paths"].get("/api/apps/{id}/send-keys").is_some());
    }

    #[test]
    fn doc_has_utoipa_schemas_and_rich_ops() {
        let d = document();
        // utoipa 注入的核心实体 schema
        assert!(d["components"]["schemas"].get("AppView").is_some());
        assert!(d["components"]["schemas"].get("LoginBody").is_some());
        assert!(d["components"]["schemas"]["AppsResponse"]["properties"]["apps"].is_object());
        // 关键路由被富化：/api/apps get 有 application/json 响应 schema（$ref 到 AppsResponse）
        let resp = &d["paths"]["/api/apps"]["get"]["responses"]["200"]["content"]["application/json"]["schema"];
        assert!(resp["$ref"].as_str().unwrap_or("").contains("AppsResponse"));
        // 登录有 requestBody
        assert!(d["paths"]["/api/session/open"]["post"]["requestBody"].is_object());
        // 全路径覆盖未丢（骨架仍在）
        assert!(d["paths"].get("/api/admin/feedback/config").is_some());
    }
}
