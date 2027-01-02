//! 知微 Zhiwei 面板后端（Rust / axum）。Node 版面板已于 2026-12 移除，本实现是唯一后端。
//! 当前承载首批端点：/api/public/version、/api/session/open|close|whoami。
//! 其余端点暂由 Node 后端承载，前置层按路径切流。
#[allow(dead_code)] // 部分原语由 scheduled_send 消费；引擎接入后移除
mod atspi;
mod tree_dump;
mod rebuild_pending;
mod zwtime;
mod fsutil;
mod adaptive_poll;
mod ai_alert;
mod app_status;
mod auto_reply;
mod scheduled_send;
mod ai_app_config;
mod ai_history;
mod ai_settings;
mod ai_style;
mod apps;
mod auth;
mod chat_names;
mod chatbackup;
mod clipboard_history;
mod config;
mod diag;
mod docker_image;
mod docker_input;
mod docker_lifecycle;
mod docker_provision;
mod docker_shared;
mod docker_transfer;
mod error;
mod feedback;
mod file_open;
mod github_config;
mod image_registry;
mod journal;
mod lan_bridge;
mod link_prompt;
mod llm;
mod market;
mod openapi;
mod pilot;
mod panel_upgrade;
mod read_strategy;
mod registry;
mod store;
mod release;
mod routes;
mod routes_accounts;
mod routes_ai;
mod routes_ai_app;
mod routes_apps;
mod routes_chatbackup;
mod routes_desktop;
mod routes_remote;
mod remote_heal;
mod remote_viewers;
mod night_restart;
mod idle_sleep;
mod app_updates;
mod link_open;
mod lock_probe;
mod hostguard;
mod loops;
mod txt;
mod routes_feedback;
mod routes_github;
mod routes_instances;
mod routes_instances_admin;
mod routes_lan;
mod routes_link;
mod routes_ops;
mod office_editor;
mod routes_readonly;
mod routes_volume;
mod sessions;
mod state;
mod unread_notify;
mod unread_probe;
mod tar;
mod tar_read;
mod zip_fix;
mod users;
mod volume;
mod watchdog;

use axum::{
    extract::Request,
    http::{header, HeaderValue},
    middleware,
    response::Response,
    routing::{any, get, post, delete, put, patch},
    Router,
};
use config::Config;
use state::AppState;
use std::sync::Arc;

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/public/version", get(routes::public_version))
        .route("/api/session/open", post(routes::session_open))
        .route("/api/session/close", post(routes::session_close))
        .route("/api/session/whoami", get(routes::session_whoami))
        .route("/api/admin/feedback/categories", get(routes_readonly::feedback_categories))
        .route("/api/public/community", get(routes_readonly::public_community))
        // GitHub 反馈域（切流补齐：config/issue/preview，token 只在服务端）
        .route(
            "/api/admin/feedback/config",
            get(routes_feedback::config_get)
                .post(routes_feedback::config_save)
                .delete(routes_feedback::config_delete),
        )
        .route("/api/admin/feedback/preview", get(routes_feedback::preview))
        .route("/api/admin/feedback/issue", post(routes_feedback::issue))
        .route("/api/admin/openapi.json", get(routes_ops::openapi))
        .route("/api/admin/panel/upgrade", post(routes_ops::panel_upgrade))
        .route("/api/admin/panel/refresh", post(routes_ops::panel_refresh))
        .route("/api/admin/panel/upgrade-cancel", post(routes_ops::panel_upgrade_cancel))
        .route("/api/admin/panel/snapshot-status", get(routes_ops::panel_snapshot_status))
        .route("/api/admin/panel/rollback-stable", post(routes_ops::panel_rollback_stable))
        .route("/api/admin/panel/upgrade-result", get(routes_ops::panel_upgrade_result))
        .route("/api/admin/panel/upgrade-progress", get(routes_ops::panel_upgrade_progress))
        .route("/api/admin/panel/auto-upgrade", get(routes_ops::panel_auto_upgrade_get).post(routes_ops::panel_auto_upgrade_set))
        .route("/api/admin/inspect", get(routes_ops::inspect))
        .route("/api/admin/store/status", get(routes_ops::store_status))
        .route(
            "/api/admin/shared-config",
            get(routes_ops::shared_config_get).post(routes_ops::shared_config_set),
        )
        .route(
            "/api/admin/file-open-config",
            get(routes_ops::file_open_config_get).post(routes_ops::file_open_config_set),
        )
        // 镜像与网络（系统管理）：镜像源前缀 / 应用镜像 tag / 出网代理 + 可达性检测
        .route(
            "/api/admin/image-config",
            get(routes_ops::image_config_get).post(routes_ops::image_config_set),
        )
        .route("/api/admin/image-config/check", post(routes_ops::image_config_check))
        // 内置 Office 编辑器（插件式安装；状态/安装入口挂在文件库面板的「打开方式」区）
        .route("/api/admin/office-editor", get(office_editor::editor_status))
        .route("/api/admin/office-editor/install", post(office_editor::editor_install))
        .route("/api/admin/office-editor/jobs/{job}", get(office_editor::editor_job))
        .route("/api/public/panel-config", get(routes_ops::panel_config_get))
        .route("/api/admin/panel-config", post(routes_ops::panel_config_set))
        .route("/api/admin/feature-flags", get(routes_ops::feature_flags_get))
        .route("/api/admin/host-tree", get(routes_ops::host_tree))
        .route("/api/admin/service-log", get(routes_readonly::service_log))
        // P4 账户域
        .route("/api/admin/accounts", get(routes_accounts::list_accounts).post(routes_accounts::create_account))
        .route("/api/admin/accounts/{id}/role", post(routes_accounts::set_role))
        .route("/api/admin/accounts/{id}/apps", post(routes_accounts::set_apps))
        .route("/api/admin/accounts/{id}/disable", post(routes_accounts::set_disabled))
        .route("/api/admin/accounts/{id}/reset", post(routes_accounts::reset_password))
        .route("/api/admin/accounts/{id}/rename", post(routes_accounts::rename))
        .route("/api/admin/accounts/{id}", delete(routes_accounts::remove_account))
        .route("/api/account/credentials", post(routes_accounts::change_credentials))
        // P5a 应用域（纯 registry，无 Docker）
        .route("/api/admin/apps", post(routes_apps::create_app))
        // P5b：Docker 编排域
        .route("/api/apps", get(routes_instances::list_apps))
        .route("/api/apps/{id}/logs", get(routes_instances::app_logs))
        .route("/api/apps/{id}/selfcheck", post(routes_instances::selfcheck))
        .route("/api/apps/{id}/wake", post(routes_instances::wake_app))
        .route(
            "/api/admin/apps/update-status",
            get(routes_instances_admin::update_status),
        )
        .route("/api/admin/apps/update-all", post(routes_instances_admin::update_all))
        .route("/api/admin/apps/check-updates", post(routes_instances_admin::check_updates))
        .route("/api/admin/unused-volumes", get(routes_instances_admin::unused_volumes))
        .route(
            "/api/admin/unused-volumes/{name}",
            axum::routing::delete(routes_instances_admin::delete_unused_volume),
        )
        .route("/api/admin/leftover-containers", get(routes_instances_admin::leftover_containers))
        .route(
            "/api/admin/leftover-containers/{idOrName}",
            axum::routing::delete(routes_instances_admin::delete_leftover_container),
        )
        .route("/api/admin/apps/{id}/resources", get(routes_instances_admin::get_resources))
        .route("/api/admin/apps/{id}/reset-device-id", post(routes_instances_admin::reset_device_id))
        .route("/api/admin/apps/{id}", axum::routing::delete(routes_instances_admin::delete_app))
        .route("/api/admin/apps/{id}/start", post(routes_instances_admin::start_app))
        .route("/api/admin/apps/{id}/stop", post(routes_instances_admin::stop_app))
        .route("/api/admin/apps/{id}/restart", post(routes_instances_admin::restart_app))
        .route("/api/admin/apps/{id}/pull-update", post(routes_instances_admin::pull_update))
        .route("/api/admin/apps/rebuild-all", post(routes_instances_admin::rebuild_all_apps))
        .route("/api/admin/apps/{id}/rebuild", post(routes_instances_admin::rebuild_app))
        .route("/api/admin/apps/{id}/rename", post(routes_apps::rename_app))
        .route("/api/admin/apps/{id}/avatar", post(routes_apps::set_avatar))
        .route("/api/admin/apps/{id}/launch", post(routes_apps::set_launch))
        .route("/api/admin/apps/{id}/resources", put(routes_apps::put_resources))
        .route("/api/admin/apps/{id}/night-restart", post(routes_apps::set_night_restart))
        .route("/api/admin/apps/{id}/idle-sleep", post(routes_apps::set_idle_sleep))
        .route("/api/admin/apps/{id}/users", post(routes_apps::set_app_users))
        .route("/api/apps/{id}/guest-log", post(routes_apps::guest_log))
        // P6a AI 全局配置域（adminOnly，纯 registry）
        .route("/api/admin/ai-models", get(routes_ai::admin_ai_models_get).post(routes_ai::admin_ai_models_post))
        .route("/api/admin/ai-models/verify", post(routes_ai::admin_ai_models_verify))
        .route("/api/admin/models", get(routes_ai::admin_models_get).post(routes_ai::admin_models_post))
        .route("/api/admin/models/{mid}", patch(routes_ai::admin_model_patch).delete(routes_ai::admin_model_delete))
        .route("/api/admin/models/selection", post(routes_ai::admin_models_selection))
        .route("/api/admin/models/verify", post(routes_ai::admin_models_verify))
        .route("/api/admin/models/infer-tags", get(routes_ai::admin_models_infer_tags))
        .route("/api/admin/unread-notify", post(routes_ai::admin_unread_notify))
        .route("/api/admin/auto-reply-enabled", post(routes_ai::admin_auto_reply_enabled))
        .route("/api/admin/adaptive-poll", get(routes_ai::admin_adaptive_poll_get).post(routes_ai::admin_adaptive_poll_post))
        // P6a-2 app 级 AI 配置域
        // GitHub 应用设置域（P1 出口 + P2 账号密码，adminOnly）
        .route("/api/apps/{id}/github/proxy", get(routes_github::proxy_get).put(routes_github::proxy_save).post(routes_github::proxy_save))
        .route("/api/apps/{id}/github/accounts", get(routes_github::accounts_list).post(routes_github::account_create))
        .route("/api/apps/{id}/github/accounts/{aid}", patch(routes_github::account_update).delete(routes_github::account_delete))
        .route("/api/apps/{id}/github/accounts/{aid}/login", post(routes_github::account_login))
        .route("/api/apps/{id}/github/accounts/{aid}/bind", post(routes_github::account_bind_current))
        .route("/api/apps/{id}/github/login-status", get(routes_github::login_status))
        .route("/api/apps/{id}/github/open-login", post(routes_github::open_login))
        .route("/api/apps/{id}/github/logout", post(routes_github::logout))
        .route("/api/admin/lan-bridge", get(routes_lan::bridge_get).put(routes_lan::bridge_save))
        .route("/api/admin/apps/{id}/network", get(routes_lan::app_network_get).patch(routes_lan::app_network_save))
        .route("/api/apps/{id}/auto-reply/config", get(routes_ai_app::auto_reply_config_get).post(routes_ai_app::auto_reply_config_post))
        .route("/api/apps/{id}/auto-reply/personas", get(routes_ai_app::auto_reply_personas))
        .route("/api/apps/{id}/scheduled", get(routes_ai_app::scheduled_list).post(routes_ai_app::scheduled_create))
        .route("/api/apps/{id}/scheduled/{tid}", patch(routes_ai_app::scheduled_update).delete(routes_ai_app::scheduled_delete))
        // P6b 桌面域：文件中转/共享目录（流式）、pilot 控制锁、xdotool 输入、剪贴板历史
        .route("/api/apps/{id}/import-file", post(routes_desktop::import_file))
        .route("/api/apps/{id}/shared-import", post(routes_desktop::shared_import))
        .route("/api/apps/{id}/collect", post(routes_desktop::collect))
        .route("/api/apps/{id}/storage", get(routes_desktop::storage).delete(routes_desktop::storage_delete))
        .route("/api/apps/{id}/host-dir", get(routes_desktop::host_dir))
        .route("/api/apps/{id}/shared", get(routes_desktop::shared_list))
        .route("/api/apps/{id}/export-file", get(routes_desktop::export_file))
        .route("/api/apps/{id}/shared-file", get(routes_desktop::shared_file).delete(routes_desktop::shared_file_delete))
        .route("/api/apps/{id}/save-file", post(routes_desktop::save_file))
        .route("/api/apps/{id}/save-shared-file", post(routes_desktop::save_shared_file))
        .route("/api/apps/{id}/edit-backups", get(routes_desktop::edit_backups_list))
        .route("/api/apps/{id}/edit-backup-file", get(routes_desktop::edit_backup_file).delete(routes_desktop::edit_backup_file_delete))
        .route("/api/apps/{id}/edit-backups/restore", post(routes_desktop::edit_backups_restore))
        .route("/api/apps/{id}/export-all", get(routes_desktop::export_all))
        .route("/api/apps/{id}/pilot/beat", post(routes_desktop::pilot_beat))
        .route("/api/apps/{id}/pilot", get(routes_desktop::pilot_get))
        .route("/api/apps/{id}//pilot", get(routes_desktop::pilot_get))
        .route("/api/apps/{id}/pilot/viewers", get(routes_desktop::pilot_viewers))
        .route("/api/apps/{id}/pilot/viewers/leave", post(routes_desktop::pilot_viewer_leave))
        .route("/api/apps/{id}/pilot/viewers/heartbeat", post(routes_desktop::pilot_viewer_heartbeat))
        .route("/api/apps/{id}/pilot/grab", post(routes_desktop::pilot_grab))
        // 前端 controlTake 调 /pilot/take（强制接管，语义同 grab）；Node 也只有 grab，故 take→grab 别名。
        .route("/api/apps/{id}/pilot/take", post(routes_desktop::pilot_grab))
        .route("/api/apps/{id}/send-keys", post(routes_desktop::send_keys))
        .route("/api/apps/{id}/ticket", post(routes_desktop::ticket))
        .route("/api/apps/{id}/push-text", post(routes_desktop::push_text))
        .route("/api/apps/{id}/push-image", post(routes_desktop::push_image))
        .route("/api/apps/{id}/share-image", get(routes_desktop::share_image))
        .route("/api/apps/{id}/push-path", post(routes_desktop::push_path))
        .route("/api/apps/{id}/wb-insert", post(routes_desktop::wb_insert))
        .route("/api/apps/{id}/open-url", post(routes_desktop::open_url))
        .route("/api/apps/{id}/shares/history", get(routes_desktop::shares_history_list).post(routes_desktop::shares_history_add).delete(routes_desktop::shares_history_clear))
        .route("/api/apps/{id}/shares/history/{key}", get(routes_desktop::shares_history_get).delete(routes_desktop::shares_history_delete))
        // P6b-2：模型列表/验证（OpenAI 兼容）+ 定时撰写
        .route("/api/apps/{id}/auto-reply/models", post(routes_ai_app::auto_reply_models))
        .route("/api/apps/{id}/auto-reply/verify", post(routes_ai_app::auto_reply_verify))
        .route("/api/apps/{id}/scheduled/compose", post(routes_ai_app::scheduled_compose))
        // P6b-3a：会话名查询 / 审计历史 / 风格样本 / 学习风格
        .route("/api/apps/{id}/contacts", get(routes_ai_app::contacts))
        .route("/api/apps/{id}/auto-reply/history", get(routes_ai_app::history_get).delete(routes_ai_app::history_clear))
        .route("/api/apps/{id}/auto-reply/history/{rid}", delete(routes_ai_app::history_delete_one))
        .route("/api/apps/{id}/auto-reply/style-samples", get(routes_ai_app::style_samples_get).post(routes_ai_app::style_samples_post).delete(routes_ai_app::style_samples_clear))
        .route("/api/apps/{id}/auto-reply/learn-style", post(routes_ai_app::learn_style))
        // P6b-3b：未读通知（配置/手动检查/SSE）
        .route("/api/apps/{id}/unread/config", get(routes_ai_app::unread_config_get))
        .route("/api/apps/{id}/unread/check", post(routes_ai_app::unread_check))
        .route("/api/apps/{id}/unread/events", get(routes_ai_app::unread_events))
        .route("/api/ai-alerts/events", get(routes_ai_app::ai_alerts_events))
        .route("/api/ai-alerts/test", post(routes_ai_app::ai_alerts_test))
        .route("/api/apps/{id}/scheduled/{tid}/run", post(routes_ai_app::scheduled_run))
        .route("/api/apps/{id}/unread/locate", post(routes_ai_app::unread_locate))
        // P6b-3c 占位（draft/send/check 依赖容器截图 + VLM 引擎）
        .route("/api/apps/{id}/auto-reply/draft", post(routes_ai_app::auto_reply_draft))
        .route("/api/apps/{id}/auto-reply/send", post(routes_ai_app::auto_reply_send))
        .route("/api/apps/{id}/auto-reply/check", post(routes_ai_app::auto_reply_check))
        // P7 切流补齐：版本/更新检查 + 应用安装状态 + 微信安装/更新触发
        .route("/api/build", get(routes_ops::build))
        .route("/api/admin/updates/latest", post(routes_ops::updates_latest))
        .route("/api/apps/{id}/im/status", get(routes_ops::im_status))
        .route("/api/admin/apps/{id}/wechat/install", post(routes_ops::wechat_install))
        .route("/api/admin/apps/{id}/wechat/update", post(routes_ops::wechat_update))
        .route("/api/admin/apps/{id}/logs", get(routes_ops::admin_app_logs))
        // P7 数据卷管理（adminOnly；浏览/改名/移动/删除依赖 exec，上传/解压/下载/备份依赖 getArchive/putArchive）
        .route("/api/admin/apps/{id}/volume", get(routes_volume::volume_list).delete(routes_volume::volume_delete))
        .route("/api/admin/apps/{id}/volume/mkdir", post(routes_volume::volume_mkdir))
        .route("/api/admin/apps/{id}/volume/move", post(routes_volume::volume_move))
        .route("/api/admin/apps/{id}/volume/download", get(routes_volume::volume_download))
        .route("/api/admin/apps/{id}/volume/upload", post(routes_volume::volume_upload))
        .route("/api/admin/apps/{id}/volume/backup", get(routes_volume::volume_backup))
        .route("/api/admin/apps/{id}/volume/extract", post(routes_volume::volume_extract))
        .route("/api/admin/apps/{id}/volume/restore", post(routes_volume::volume_restore))
        .route("/api/admin/apps/{id}/volume/jobs/{job}", get(routes_volume::volume_job))
        // P7 聊天备份（adminOnly；备份含完整聊天数据≈凭据；产物落面板数据盘）
        .route("/api/admin/apps/{id}/chat-backup", get(routes_chatbackup::backup_list).post(routes_chatbackup::backup_trigger))
        .route("/api/admin/apps/{id}/chat-backup/jobs/{job}", get(routes_chatbackup::backup_job))
        .route("/api/admin/apps/{id}/chat-backup/{entryId}/download", get(routes_chatbackup::backup_download))
        .route("/api/admin/apps/{id}/chat-backup/{entryId}", axum::routing::delete(routes_chatbackup::backup_delete))
        .route("/api/admin/apps/{id}/chat-backup/{entryId}/restore", post(routes_chatbackup::backup_restore))
        // P7 链接提醒（SSE + 一次性 token）
        .route("/api/apps/{id}/link-prompt/events", get(routes_link::link_events))
        .route("/api/apps/{id}/link-prompt/status", get(routes_link::link_status))
        .route("/api/apps/{id}/link-prompt/dismiss", post(routes_link::link_dismiss))
        .route("/api/apps/{id}/link-prompt/confirm", post(routes_link::link_confirm))
        // 桌面反向代理（对齐 Node index.ts 的 httpxy /remote）：HTTP + WebSocket 透传到
        // http://{containerName}:3000。注册为显式路由，故不再被 ServeDir SPA 回退吞掉（修"打开应用变嵌套"）。
        .route("/remote/{id}", any(routes_remote::remote_proxy))
        .route("/remote/{id}/{*rest}", any(routes_remote::remote_proxy))
        // 内置 Office 编辑器（ranuts/document 静态站点，AGPL-3.0；部署到 web-dist/editor/）：
        // /editor → 308 到 /editor/（编辑器资源是相对路径 ./assets/*，必须挂在目录 URL 下才能命中
        // /editor/assets/*，否则解析到根路径被 SPA 回退劫持成 text/html）；/editor/* 静态文件由 SPA ServeDir 直接命中。
        .route(
            "/editor",
            get(|uri: axum::http::Uri| async move {
                let q = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
                axum::response::Redirect::to(&format!("/editor/{q}"))
            }),
        )
        .route(
            "/editor/",
            get({
                let entry = crate::office_editor::editor_root().join("editor.html");
                move || editor_entry(entry.clone())
            }),
        )
        // 1.2.1 起编辑器静态资源在数据卷（editor_root），不再随面板打包进 web-dist/editor：
        // 其余 /editor/*（assets/web-apps/convert/字体…）必须显式从 editor_root 服务，
        // 否则落到 SPA 回退 ServeDir(ZW_UI_DIR)——web-dist/editor 不存在时全部被
        // 回退成 index.html（200 text/html），编辑器 module 脚本 MIME 不符直接崩、
        // 桥接握手永远不就绪（表现为「编辑器初始化超时」）。
        // axum 的 nest_service 不允许通配前缀（/editor 又已被入口 route 占用），
        // 故用显式 handler 自己实现 nest 语义（剥前缀 + 防穿越）。
        .route(
            "/editor/{*rest}",
            get({
                let root = crate::office_editor::editor_root();
                move |axum::extract::Path(rest): axum::extract::Path<String>| async move { editor_static_file(root.clone(), rest).await }
            }),
        )
        // OnlyOffice X2T 转换 worker 用根绝对路径 `/sdkjs/common/wasm/x2t/x2t.worker.js` 创建
        // （编辑器 bundle 硬编码），不挂 /editor 前缀；不路由会落到 SPA 回退返回 text/html，
        // worker 实例化报 "X2T module failed to instantiate: worker error"。直出 editor/sdkjs。
        .nest_service(
            "/sdkjs",
            tower_http::services::ServeDir::new(crate::office_editor::editor_root().join("sdkjs")),
        )
        // /api 未匹配 → JSON 404（避免把 SPA index.html 当 JSON 返回，误导前端调试）。
        .route("/api/{*path}", axum::routing::any(api_not_found))
        .with_state(state)
        .fallback_service({
            let ui_dir = std::env::var("ZW_UI_DIR").unwrap_or_else(|_| "/app/web-dist".to_string());
            let index = std::path::PathBuf::from(&ui_dir).join("index.html");
            tower_http::services::ServeDir::new(&ui_dir)
                .fallback(tower_http::services::ServeFile::new(&index))
        })
        // 静态缓存策略（修"WebView 刷新仍加载旧版 UI/页面嵌套"）：此前无任何 Cache-Control 头，
        // 飞牛 App/微信内置 WebView 按启发式（Last-Modified 年龄×10%）缓存 index.html 与 sw.js，
        // 旧 SW 又锁死旧 index.html → 用户刷新也拿不到新前端。入口一律 no-cache（协商校验），
        // 带 hash 的 /assets/* immutable 长缓存；/api 与 /remote 反代透传不在此处置缓存头。
        .layer(middleware::from_fn(cache_headers))
        // 静态/接口响应 gzip 压缩（编辑器 app.js 2.1MB→480KB、code.js 1.2MB→226KB、中文字体
        // 10MB→6MB：远程隧道下裸传是加载慢的主因）。注意层级：本层在 cache_headers 外侧，
        // 响应路径上 cache_headers 先跑——① /remote 大文件下载由其插入 NoCompress 标记，
        // 压缩层看到标记即跳过（否则 gzip 整个下载白白烧 CPU）；② .br 的 Content-Encoding
        // 先设置，tower-http 见已有编码头也自动跳过不二次压缩。字体等 octet-stream 参与压缩。
        .layer({
            use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate as _};
            tower_http::compression::CompressionLayer::new().compress_when(
                SkipNoCompress
                    .and(DefaultPredicate::new())
                    .and(NotForContentType::const_new("video/"))
                    .and(NotForContentType::const_new("audio/")),
            )
        })
        // 全局安全闸（对齐 Node onRequest 钩子，最外层）：①应用隔离子网来源 403；
        // ②Host 白名单/DNS-rebind 全局生效（此前只护 /remote，/api 裸奔可被 rebind 读数据）。
        // 同时计算"真实客户端 IP"（可信代理解析 XFF）插入扩展，供登录限速使用。
        .layer(middleware::from_fn(security_gate))
}

/// 全局安全闸 + 真实客户端 IP 解析（对齐 Node setup.ts onRequest + context.ts 客户端来源论证）。
async fn security_gate(mut req: Request, next: middleware::Next) -> Response {
    use axum::response::IntoResponse as _;
    // ① 应用隔离子网来源：应用容器不允许访问面板（对齐 Node isFromInstanceNetwork，
    //    upgrade 与普通 HTTP 双闸）。ISOLATED_NET 未就绪（docker 未确认/测试环境）时直通。
    let remote = req.extensions().get::<std::net::SocketAddr>().copied();
    if let Some(addr) = &remote {
        if crate::docker_shared::is_from_instance_network(&addr.ip().to_string()) {
            return (
                axum::http::StatusCode::FORBIDDEN,
                [(header::CONNECTION, "close")],
                axum::Json(serde_json::json!({ "error": "应用容器不允许访问面板" })),
            )
                .into_response();
        }
    }
    // ② Host 白名单（对齐 Node isRequestHostAllowed）：/api 与 /remote 全局过门，
    // 防 DNS-rebind 带着会话 cookie 读面板数据。缺 Host 头的裸请求（内部探测/单测）放行——
    // HTTP/1.1 浏览器必带 Host，rebind 攻击请求总是携带恶意域名，不受影响。
    let host_val = req.headers().get(header::HOST).and_then(|v| v.to_str().ok());
    let xfh = req.headers().get("x-forwarded-host").and_then(|v| v.to_str().ok());
    if let Some(h) = host_val {
        if !h.trim().is_empty()
            && !crate::hostguard::is_request_host_allowed(host_val, xfh, crate::hostguard::allowed_hosts())
        {
            return (
                axum::http::StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({
                    "error": "Host 不在白名单。反代/公网域名部署请把该域名加入 ZW_ALLOWED_HOSTS 后重建面板"
                })),
            )
                .into_response();
        }
    }
    // ③ 真实客户端 IP（可信代理论证）：仅当直连对端是可信代理（docker 网段/环回/ZW_TRUSTED_PROXIES）
    //    才采信 X-Forwarded-For，取最右一个非可信跳；否则用直连地址，杜绝伪造 XFF 绕过限速。
    let peer = remote.map(|a| a.ip().to_string()).unwrap_or_default();
    let trusted = crate::docker_shared::is_trusted_proxy(&peer);
    let ip = if trusted {
        req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|xff| {
            xff.split(',').rev().find(|h| {
                let h = h.trim();
                !h.is_empty() && !crate::docker_shared::is_trusted_proxy(h)
            }).map(|h| h.trim().to_string())
        }).unwrap_or_else(|| if peer.is_empty() { "unknown".into() } else { peer })
    } else if peer.is_empty() {
        "unknown".to_string()
    } else {
        peer
    };
    req.extensions_mut().insert(crate::routes::ClientIp(ip));
    next.run(req).await
}

/// 把 accept 到的远端地址作为扩展插入请求（axum::serve 的 MakeService 目标就是远端 SocketAddr），
/// 供 security_gate 的实例网络拦截与登录限速的真实 IP 解析使用。
#[derive(Clone)]
struct InfoMake<S> {
    inner: S,
}

impl<S> tower::Service<axum::serve::IncomingStream<'_, NoDelayListener>> for InfoMake<S>
where
    S: Clone
        + tower::Service<Request, Response = Response, Error = std::convert::Infallible>
        + Send
        + 'static,
    S::Future: Send,
{
    type Response = InfoSvc<S>;
    type Error = std::convert::Infallible;
    type Future = std::future::Ready<Result<InfoSvc<S>, std::convert::Infallible>>;

    fn poll_ready(&mut self, _cx: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, stream: axum::serve::IncomingStream<'_, NoDelayListener>) -> Self::Future {
        let remote_addr = *stream.remote_addr();
        std::future::ready(Ok(InfoSvc { svc: self.inner.clone(), remote_addr }))
    }
}

#[derive(Clone)]
struct InfoSvc<S> {
    svc: S,
    remote_addr: std::net::SocketAddr,
}

impl<S> tower::Service<Request> for InfoSvc<S>
where
    S: tower::Service<Request, Response = Response, Error = std::convert::Infallible>,
{
    type Response = Response;
    type Error = std::convert::Infallible;
    type Future = S::Future;

    fn poll_ready(&mut self, _cx: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), Self::Error>> {
        // 始终就绪：与原 tower::make::Shared 语义一致（其 MakeService::call 也直接返回服务，
        // 内层 Router 的就绪性由 oneshot 调用自然保证）。
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut req: Request) -> Self::Future {
        req.extensions_mut().insert(self.remote_addr);
        self.svc.call(req)
    }
}

/// 把请求路径里连续的多个斜杠折叠为单个（仅 path，保留 query）。消除前端历史 `//` 调用造成的 404。
/// 注意：必须作为**整个 router service 的外层**（ServiceBuilder.layer）应用，才能在建路由表(matchit)
/// 之前改写 path；若用 Router::layer 则是在匹配之后跑、无效。
async fn normalize_slashes(mut req: axum::extract::Request, next: middleware::Next) -> axum::response::Response {
    let uri = req.uri().clone();
    let path = uri.path();
    if path.contains("//") {
        let mut collapsed = String::with_capacity(path.len());
        let mut prev_slash = false;
        for ch in path.chars() {
            if ch == '/' {
                if prev_slash {
                    continue;
                }
                prev_slash = true;
                collapsed.push('/');
            } else {
                prev_slash = false;
                collapsed.push(ch);
            }
        }
        let pq = match uri.query() {
            Some(q) => format!("{collapsed}?{q}"),
            None => collapsed,
        };
        if let Ok(new_uri) = pq.parse::<axum::http::Uri>() {
            *req.uri_mut() = new_uri;
        }
    }
    next.run(req).await
}

/// ZW_UI_DIR 环境变量在多个 router 构建测试中临时覆盖，必须串行化（进程级全局态）。
pub static UI_DIR_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// GET /editor —— 内置 Office 编辑器入口（ranuts/document，静态站点部署于 {ZW_UI_DIR}/editor/）。
/// 以面板同源 iframe 承载：文件经 /file-view 用 document:open-buffer 注入，保存经 document:saved
/// 写回面板接口，全程不依赖 NAS 应用深链与 FN Connect 边缘代理（远程可用）。
async fn editor_entry(entry: std::path::PathBuf) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    match tokio::fs::read(&entry).await {
        Ok(bytes) => (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            bytes,
        )
            .into_response(),
        Err(_) => (
            axum::http::StatusCode::NOT_FOUND,
            "内置 Office 编辑器未安装：请到 系统管理 → 文件 → 内置 Office 编辑器 点击下载安装",
        )
            .into_response(),
    }
}

/// /editor/{*rest}：编辑器静态资源（editor_root 数据卷）。
/// 防穿越：拒绝 ".." 与反斜杠；落盘路径 canonicalize 后必须仍在 editor_root 内。
/// 缓存 / COEP/CORP / 压缩头由外层 cache_headers 与压缩层按 path 前缀统一处理。
async fn editor_static_file(root: std::path::PathBuf, rest: String) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    let rel = rest.replace('\\', "/");
    if rel.split('/').any(|s| s == "..") {
        return (axum::http::StatusCode::BAD_REQUEST, "bad path").into_response();
    }
    let path = root.join(&rel);
    // 双保险：真实路径与根都 canonicalize 后比较（根本身可能在 symlink 下，如 macOS /var）。
    let ok = match (std::fs::canonicalize(&path), std::fs::canonicalize(&root)) {
        (Ok(p), Ok(r)) => p.starts_with(&r),
        _ => false,
    };
    if !ok {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    }
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.to_string())], bytes).into_response()
        }
        Err(_) => axum::http::StatusCode::NOT_FOUND.into_response(),
    }
}

/// 静态缓存头：`/assets/*`（文件名含内容 hash）→ immutable；其余静态路径（含 SPA 回退的
/// /login、/i/:id 等 HTML）→ no-cache；/api、/remote 原样放行。
/// 压缩豁免标记：cache_headers 给 /remote（容器大文件下载反代）响应插入，
/// 压缩层（外层）据此跳过，避免对整个下载做无谓的 gzip 烧 CPU。
#[derive(Clone, Copy)]
struct NoCompress;

/// 压缩谓词：响应带 NoCompress 标记（/remote 下载）则跳过。
#[derive(Clone)]
struct SkipNoCompress;

impl tower_http::compression::Predicate for SkipNoCompress {
    fn should_compress<B>(&self, res: &axum::http::Response<B>) -> bool
    where
        B: axum::body::HttpBody,
    {
        res.extensions().get::<NoCompress>().is_none()
    }
}

async fn cache_headers(req: Request, next: middleware::Next) -> Response {
    let path = req.uri().path().to_string();
    let passthrough = path.starts_with("/api/") || path.starts_with("/remote/");
    let is_editor = path == "/editor" || path.starts_with("/editor/");
    // 编辑器静态资源（web-apps/sdkjs/fonts/dictionaries 等大体积 JS/wasm/字体）走长缓存：
    // 远程隧道下单文件可达 2MB，每次打开数百个请求逐个 revalidate 是加载慢的主因。
    // 文件名不带 hash，但只在插件重装时才会变更（重装后浏览器强刷一次即可）；
    // 入口 HTML（editor.html、web-apps */index.html）保持 no-cache 协商校验。
    let is_editor_static = (path.starts_with("/editor/") || path.starts_with("/sdkjs/"))
        && !path.ends_with(".html")
        && path != "/editor/"
        && !path.ends_with('/');
    let is_asset = path.starts_with("/assets/") || path.starts_with("/editor/assets/");
    let mut resp = next.run(req).await;
    if passthrough {
        if path.starts_with("/remote/") {
            resp.extensions_mut().insert(NoCompress);
        }
        return resp;
    }
    let value = if is_asset {
        "public, max-age=31536000, immutable"
    } else if is_editor_static {
        "public, max-age=2592000"
    } else {
        "no-cache"
    };
    if let Ok(v) = HeaderValue::from_str(value) {
        resp.headers_mut().insert(header::CACHE_CONTROL, v);
    }
    // 内置编辑器跨源隔离（wasm 线程需要 SharedArrayBuffer）：
    // - 顶层导航文档（/editor、/editor/、/file-view）：COOP=same-origin + COEP=require-corp。
    // - /editor 前缀的所有响应：COEP 父文档嵌套 iframe（navigable）即使同源也必须自带 COEP 头，
    //   否则内层 OnlyOffice iframe（web-apps/**）被 ERR_BLOCKED_BY_RESPONSE 拦截（实测仅补
    //   CORP 无效）；给全部 /editor/* 响应统一加 COEP=require-corp + CORP=same-origin，
    //   资源与文档一并通过检查且不影响 SAB 继承。
    let is_editor_scope = path == "/editor" || path.starts_with("/editor/") || path.starts_with("/sdkjs/");
    let needs_coi = path == "/editor" || path == "/editor/" || path == "/file-view";
    if is_editor_scope {
        resp.headers_mut().insert(
            axum::http::HeaderName::from_static("cross-origin-embedder-policy"),
            HeaderValue::from_static("require-corp"),
        );
        resp.headers_mut().insert(
            axum::http::HeaderName::from_static("cross-origin-resource-policy"),
            HeaderValue::from_static("same-origin"),
        );
    }
    if needs_coi {
        resp.headers_mut().insert(
            axum::http::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        );
        resp.headers_mut().insert(
            axum::http::HeaderName::from_static("cross-origin-embedder-policy"),
            HeaderValue::from_static("require-corp"),
        );
    }
    // 编辑器分发的 x2t.wasm.br 实为 gzip（魔数 1f 8b，分发包命名误导），且客户端 fetch 后
    // 直接把响应体喂给 WebAssembly.instantiateStreaming、不做任何解压；官方站点靠 CDN 声明
    // Content-Encoding 让浏览器透明解码。这里对同款文件声明 gzip，浏览器自动解出 wasm 原始字节。
    if is_editor_scope && path.ends_with(".br") {
        resp.headers_mut().insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static("gzip"),
        );
    }
    // 面板 SPA 的 CSP（对齐 Node helmet securityHeaders；/api、/remote 反代透传不套）：
    // 限定脚本/样式/图片/连接来源，frame-ancestors 'self' 防跨站嵌套面板。
    // 注意容器内页面（/remote iframe）由 KasmVNC 自带头控制，此处不动。
    // /editor* 自带 meta CSP（含 wasm-unsafe-eval），跳过面板 CSP 以免取交集后拦掉 wasm。
    if !is_editor
        && resp
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|ct| ct.starts_with("text/html"))
            .unwrap_or(false)
    {
        resp.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                 img-src 'self' data: blob:; media-src blob:; worker-src blob:; frame-src 'self' blob:; \
                 connect-src 'self' ws: wss:; frame-ancestors 'self'; base-uri 'self'; object-src 'none'",
            ),
        );
    }
    resp
}

/// /api 通配 404：任何未迁移的 /api 路由返回结构化 JSON，而非 SPA 的 index.html。
async fn api_not_found() -> impl axum::response::IntoResponse {
    (axum::http::StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "error": "not found" })))
}

/// tracing（docker logs / stdout）的时间戳统一用 ZW_SCHED_TZ 本地时间，与 journal 文件口径一致。
/// 背景：tracing-subscriber 默认 timer 是 UTC，新镜像上线后出现过
/// 「docker logs 是 UTC、journal 是本地时间」两套口径并存的排查陷阱，这里收口。
struct LocalTimer;

impl tracing_subscriber::fmt::time::FormatTime for LocalTimer {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", crate::zwtime::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z"))
    }
}

#[tokio::main(worker_threads = 4)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // panic 落 journal（可观测性第一优先级，装在所有任务之前）；理由见 loops.rs。
    crate::loops::install_panic_hook();
    // 离线导出 OpenAPI：`zhiwei-control --dump-openapi > openapi.json`，供 UI openapi-typescript
    // 生成 api-schema.gen.ts / CI 漂移检查——不再依赖 Node export-openapi 脚本。
    if std::env::args().any(|a| a == "--dump-openapi") {
        let doc = openapi::document();
        println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into()));
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_timer(LocalTimer)
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "info".into()))
        .init();

    // 面板自升级的临时 helper 容器：同一个二进制用 ZW_UPDATER=1 切换到「重建面板」职责，
    // 跑完即退出，绝不加载应用状态 / 监听端口 / 起后台轮询（见 panel_upgrade.rs）。
    if std::env::var("ZW_UPDATER").as_deref() == Ok("1") {
        crate::panel_upgrade::run_updater().await;
        return Ok(());
    }

    let config = Config::from_env();
    let addr: std::net::SocketAddr = config.bind_addr.parse()?;
    let config_port = addr.port();
    let state = Arc::new(AppState::load(&config)?);
    // 共享文件库配置：registry.settings.sharedConfig 优先（面板「文件」菜单维护），env 兜底。
    crate::docker_shared::hydrate_shared_override(&state.ai_settings.settings_public());
    // 1.2.0 装在容器内 web-dist/editor 的编辑器（升级重建容器会丢）→ 后台迁移到数据卷
    tokio::spawn(async move {
        crate::office_editor::start_legacy_migration();
    });
    // 镜像源与网络配置（系统管理「镜像与网络」）：持久化配置优先于 env，启动即生效
    // （应用镜像引用 = 配置前缀/tag > ZW_WECHAT_IMAGE > 内置默认；见 image_registry.rs）。
    crate::image_registry::apply_to_runtime();
    // 归一化层包在整个 router service 外层（matchit 建表前改写 path），兜住前端历史 `//` 调用。
    let app = tower::ServiceBuilder::new()
        .layer(middleware::from_fn(normalize_slashes))
        .service(build_router(state.clone()));

    tracing::info!(%addr, routes = 43, "zhiwei-control (Rust) 启动，全量路由就绪");
    // 启动即清空上传暂存目录（对齐 Node index.ts cleanSpoolDir）：启动瞬间无在途上传，整删安全。
    crate::volume::clean_spool_dir();
    // 整卷恢复被打断的启动收尾：先清遗留 helper 容器，再挪回/清理半写数据（对齐 recoverInterruptedRestores）。
    crate::volume::recover_interrupted_restores(&state.apps).await;
    // 启动即把面板自身接入应用实例网络（对齐 Node index.ts `await ensureNetwork()`）。此前只在应用生命周期
    // 触发 ensure_network，面板重启后不接入 → /remote 反代按容器名连不到应用 → 桌面 502（打不开/嵌套根因之一）。
    if crate::docker_shared::await_docker_ready(5000).await {
        let net = crate::docker_shared::ensure_network().await;
        tracing::info!(network = ?net, "已确认面板接入应用网络（/remote 反代目标解析）");
        // 对齐 Node 启动序列：先解析应用镜像 tag（首选 tag 拉不到时回退 :latest，须在应用探测/升级前完成），
        // 再回收旧镜像（对齐 index.ts resolveInstanceImage / pruneOldImages）。
        crate::docker_image::resolve_instance_image().await;
        crate::docker_image::prune_old_images().await;
    }
    // 未读通知后台轮询器：常驻、动态读开关，SSE 订阅者由此驱动。
    crate::unread_notify::start_unread_poller(state.clone());
    crate::auto_reply::start_auto_reply_poller(state.clone()); // AI 辅助轮询（内部动态读开关）
    crate::scheduled_send::start_scheduled_scheduler(state.clone()); // 定时发送调度（30s tick）
    crate::night_restart::start(state.clone()); // 夜间定时重启调度（60s tick，每 app 开关，默认关）
    crate::idle_sleep::start(state.clone()); // 空闲自动休眠调度（60s tick，panelConfig 开关，默认关）
    crate::app_updates::start(state.clone()); // 应用本体官方版本检查（20s 首检 + 每 6h，best-effort）
    crate::chatbackup::start_chat_backup_scheduler(state.clone()); // 聊天自动增量备份调度（默认关，ZW_CHAT_BACKUP_AUTO=1 启用）
    crate::link_open::start_link_open_poller(state.clone()); // 链接快开轮询（2s tick，按 app autoOpenLink 开关）
    // 面板版本更新检查：启动后异步补一次（对齐 Node startUpdateChecker 的 4s 一次性 setTimeout）。
    crate::release::ensure_checked();
    // 面板自升级：记录本次启动版本（对比上次检测升级是否成功、供前端提示），并启动自动升级调度器（开关默认关）。
    crate::panel_upgrade::record_boot_version();
    crate::panel_upgrade::start_auto_scheduler(state.clone());
    // 冻结诊断探针登记（watchdog 在 OS 线程上 try_lock 这些全局 std Mutex，冻结时记下被卡住的元凶）。
    remote_heal::register_probes();
    remote_viewers::register_probes();
    night_restart::register_probes();
    idle_sleep::register_probes();
    link_open::register_probes();
    pilot::register_probes();
    docker_shared::register_probes();
    // 停摆案补盲：把其余全局 std 锁全部登记（此前探针清单不完整，冻结/停摆时报"无锁被持有"是假阴性）。
    auto_reply::register_probes();
    scheduled_send::register_probes();
    ai_alert::register_probes();
    loops::register_probes();
    clipboard_history::register_probes();
    docker_image::register_probes();
    docker_input::register_probes();
    release::register_probes();
    app_status::register_probes();
    routes_chatbackup::register_probes();
    routes_volume::register_probes();
    link_prompt::register_probes();
    unread_notify::register_probes();
    // 实例级锁探针（闭包捕获 Arc<AppState>）：registry 文档/apps 表 与 sessions——
    // 冻结诊断已排除全局 std Mutex，这两类是剩余最可疑的"实例级 RwLock"。
    {
        let s = state.clone();
        lock_probe::register("registry.apps+doc", move || s.apps.probe_held());
    }
    {
        let s = state.clone();
        lock_probe::register("sessions.tokens", move || s.sessions.probe_held());
    }
    {
        let s = state.clone();
        lock_probe::register("ai_history.store", move || s.ai_history.probe_held());
    }
    // 运行时看护：心跳 5s、僵死阈值 90s（18 次未推进）。检测到事件循环僵死 → 落盘诊断 → 退出，
    // 容器 restart: unless-stopped 拉起自愈。这是对一切残余僵死的兜底，根因修复在
    // scheduled_send.rs（已移除 block_in_place+block_on 反模式）与各处外层超时护栏。
    crate::watchdog::start(5, 90);
    // 监听兜底：端口被占 → 就地顺延（至多 +20）。应用容器全程走面板反代、不占宿主端口，
    // 唯一的 bind 冲突面就是面板自身；宿主机侧的顺延由部署脚本（kit/port-check.sh）在映射层负责。
    let addr = match pick_free_port(addr, 21) {
        Some(a) => {
            if a.port() != config_port {
                tracing::warn!("端口 {config_port} 被占，面板改监听 {}；宿主机映射仍指向 {config_port}，外部访问请同步调整或在 .env 设 ZW_PORT", a.port());
            }
            a
        }
        None => addr,
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(NoDelayListener(listener), InfoMake { inner: app })        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// 对所有入站 TCP 连接 accept 时立即 `set_nodelay`：桌面隧道的 panel→浏览器方向（RFB 帧、
/// 输入回包）此前只有隧道上游设了 nodelay，浏览器侧没设 → Nagle+延迟 ACK 把小包拖到 200ms 级，
/// 表现为「应用内点击很卡、帧延迟」。Node 的 http server 默认对连接 noDelay，故无此问题。
struct NoDelayListener(tokio::net::TcpListener);

impl axum::serve::Listener for NoDelayListener {
    type Io = tokio::net::TcpStream;
    type Addr = std::net::SocketAddr;

    fn accept(
        &mut self,
    ) -> impl std::future::Future<Output = (Self::Io, Self::Addr)> + Send {
        async move {
            loop {
                match self.0.accept().await {
                    Ok((sock, addr)) => {
                        let _ = sock.set_nodelay(true);
                        return (sock, addr);
                    }
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

/// SIGTERM/SIGINT → 通知 /remote 隧道退出 + 触发 axum 优雅关停（对齐 Node liveSockets 关停）。
/// 从 `addr.port()` 起探测至多 `max_attempts` 个端口：返回首个可 bind 的（同 IP，端口 +off）。
/// 全部被占返回 None（调用方按原端口继续，让真实 bind 报出权威错误）。
pub fn pick_free_port(addr: std::net::SocketAddr, max_attempts: u16) -> Option<std::net::SocketAddr> {
    for off in 0..max_attempts {
        let port = addr.port().checked_add(off)?;
        let mut a = addr;
        a.set_port(port);
        if std::net::TcpListener::bind(a).is_ok() {
            return Some(a);
        }
    }
    None
}

async fn shutdown_signal() {
    let ctrl_c = async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sig = match signal(SignalKind::terminate()) {
                Ok(s) => s,
                Err(_) => return,
            };
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = sig.recv() => {} }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    };
    ctrl_c.await;
    routes_remote::signal_shutdown();
    // sqlite 主存模式：WAL 检查点（-wal 合回主库），保证备份口径（整目录拷贝）拿到完整数据。
    // 失败不阻断关停：WAL + synchronous=NORMAL 本身已持久，checkpoint 只是合并优化。
    if let Some(st) = crate::store::global_sqlite() {
        if let Err(e) = st.checkpoint() {
            tracing::warn!("[store] 关停 WAL 检查点失败（不阻断）：{e}");
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::{config::Config, sessions::SessionStore, users::UserStore};
    use axum::{
        body::Body,
        http::{header::COOKIE, Request, StatusCode},
        Router,
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn test_state(dir: &str) -> Arc<AppState> { test_state_role(dir, "admin") }

    fn test_state_role(dir: &str, role: &str) -> Arc<AppState> {
        test_state_with_path(dir, role).0
    }

    /// 返回 (state, data_dir)，便于测试往真实日志路径写样本。
    fn test_state_with_path(dir: &str, role: &str) -> (Arc<AppState>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("zw-rs-it-{}-{}", dir, std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let config = Config::with_data_dir(path.clone());
        let sessions = SessionStore::new(config.sessions_file(), 30 * 86_400_000);
        let acc = UserStore::make_test_account("admin", "test-secret-pw", role);
        let users = UserStore::from_accounts(vec![acc]);
        let apps = crate::apps::AppStore::from_apps(vec![]);
        let state = AppState::new(sessions, users, apps, 30).with_log_file(config.log_file());
        (Arc::new(state), path)
    }

    /// P4 用：构造带真实 registry.json 的 state（验证账号变更落盘 + 保留 apps/settings）。
    fn test_state_file(dir: &str) -> (Arc<AppState>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("zw-rs-p4-{}-{}", dir, std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let registry = path.join("registry.json");
        let seed = serde_json::json!({
            "schema": "zhiwei-1",
            "accounts": [UserStore::make_test_account("admin", "test-secret-pw", "admin")],
            "apps": [{"id": "app1", "name": "微信"}],
            "settings": {"github": {"repo": "sunnymoremore/zhiwei", "updatedAt": "2026-01-01T00:00:00.000Z"}}
        });
        std::fs::write(&registry, serde_json::to_string(&seed).unwrap()).unwrap();
        let config = Config::with_data_dir(path.clone());
        let sessions = SessionStore::new(config.sessions_file(), 30 * 86_400_000);
        let registry: std::sync::Arc<crate::registry::RegistryDoc> =
            std::sync::Arc::new(crate::registry::RegistryDoc::load(config.registry_file()));
        let users = UserStore::load(registry.clone()).unwrap();
        let apps = crate::apps::AppStore::load(registry).unwrap();
        let state = AppState::new(sessions, users, apps, 30).with_log_file(config.log_file());
        (Arc::new(state), path)
    }

    /// P5a 用：构造带完整 app 记录的 state（验证应用 CRUD + 落盘 + 权限）。
    fn test_state_apps(dir: &str) -> (Arc<AppState>, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("zw-rs-p5-{}-{}", dir, std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let registry = path.join("registry.json");
        let seed = serde_json::json!({
            "schema": "zhiwei-1",
            "accounts": [
                UserStore::make_test_account("admin", "test-secret-pw", "admin"),
                {"id": "sub-1", "username": "bob", "role": "sub", "passwordHash": UserStore::make_test_account("bob", "pw", "sub").password_hash,
                 "disabled": false, "createdAt": "2026-01-01T00:00:00.000Z", "allowedInstances": ["seed-app"], "mustChangePassword": false}
            ],
            "apps": [{
                "id": "seed-app", "name": "微信", "appType": "wechat",
                "containerName": "zhiwei-app-seed-app", "volumeName": "zhiwei-data-seed-app",
                "kasmUser": "u1234", "kasmPassword": "deadbeef",
                "createdAt": "2026-01-01T00:00:00.000Z", "createdBy": "test-admin"
            }],
            "settings": {}
        });
        std::fs::write(&registry, serde_json::to_string(&seed).unwrap()).unwrap();
        let config = Config::with_data_dir(path.clone());
        let sessions = SessionStore::new(config.sessions_file(), 30 * 86_400_000);
        let reg: std::sync::Arc<crate::registry::RegistryDoc> =
            std::sync::Arc::new(crate::registry::RegistryDoc::load(config.registry_file()));
        let users = UserStore::load(reg.clone()).unwrap();
        let apps = crate::apps::AppStore::load(reg).unwrap();
        let state = AppState::new(sessions, users, apps, 30).with_log_file(config.log_file());
        (Arc::new(state), path)
    }

    /// 帮忙：登录拿 cookie 串
    async fn login_cookie(app: &Router, password: &str) -> String {
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/session/open")
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"username":"admin","password":"{password}"}}"#))).unwrap()
        ).await.unwrap();
        resp.headers().get("set-cookie").unwrap().to_str().unwrap()
            .split(';').next().unwrap().to_string()
    }

    async fn body_json(resp: axum::response::Response) -> serde_json::Value {
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    }

    #[tokio::test]
    async fn version_endpoint_matches_node() {
        // 对齐 Node core/release.ts：APP_VERSION > ZW_VERSION > dev。
        let expected = std::env::var("APP_VERSION")
            .or_else(|_| std::env::var("ZW_VERSION"))
            .unwrap_or_else(|_| "dev".to_string());
        let app = build_router(test_state("version"));
        let resp = app.oneshot(Request::builder().uri("/api/public/version").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // 版本之外还返回宿主架构（amd64/arm64），供前端按架构隐藏不支持的应用类型。
        assert_eq!(body_json(resp).await, serde_json::json!({ "current": expected, "arch": "amd64" }));
    }

    #[tokio::test]
    async fn api_unknown_returns_json_404_not_spa() {
        // /api 未匹配路由 → JSON 404（绝不回退 SPA index.html，避免前端拿到 HTML）。
        let app = build_router(test_state("api404"));
        let resp = app.oneshot(
            Request::builder().uri("/api/definitely-not-a-route").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_json(resp).await, serde_json::json!({ "error": "not found" }));
    }

    #[tokio::test]
    async fn normalize_slashes_routes_double_slash_to_handler() {
        // 前端历史双斜杠调用（//send-keys）经归一化层应命中单斜杠路由，而非落 /api JSON 404。
        async fn fake_send_keys() -> StatusCode {
            StatusCode::OK
        }
        let app = tower::ServiceBuilder::new()
            .layer(middleware::from_fn(normalize_slashes))
            .service(
                Router::new()
                    .route("/api/apps/{id}/send-keys", axum::routing::post(fake_send_keys))
                    .route("/api/{*path}", axum::routing::any(api_not_found)),
            );
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/apps/abc123//send-keys")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "双斜杠 //send-keys 应命中 handler");
        // 对照：真正未知路径仍 JSON 404（归一化不影响未知判定）。
        let resp2 = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/apps/abc123/definitely-nope")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn editor_entry_serves_html_with_coi() {
        // /editor → editor.html（未部署时 404 提示），且必须带跨源隔离头（wasm 线程依赖）；
        // 面板 CSP 不得套在编辑器 HTML 上（其自带 meta CSP 含 wasm-unsafe-eval，交集会拦 wasm）。
        let _ui_lock = UI_DIR_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ui = std::env::temp_dir().join(format!("zw-rs-ui-ed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ui);
        std::fs::create_dir_all(ui.join("editor")).unwrap();
        std::fs::write(ui.join("editor/editor.html"), "<html>doc-editor</html>").unwrap();
        std::fs::write(ui.join("index.html"), "<html><body>zhiwei-spa</body></html>").unwrap();
        std::env::set_var("ZW_UI_DIR", &ui);
        // 1.2.1 起编辑器从数据卷（ZW_EDITOR_DIR）服务；测试同样显式指向临时目录
        std::env::set_var("ZW_EDITOR_DIR", ui.join("editor"));
        let app = build_router(test_state("spa"));
        std::env::remove_var("ZW_UI_DIR");
        std::env::remove_var("ZW_EDITOR_DIR");
        let resp = app.clone().oneshot(
            Request::builder().uri("/editor/").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(axum::http::HeaderName::from_static("cross-origin-opener-policy")).and_then(|v| v.to_str().ok()),
            Some("same-origin"),
        );
        assert_eq!(
            resp.headers().get(axum::http::HeaderName::from_static("cross-origin-embedder-policy")).and_then(|v| v.to_str().ok()),
            Some("require-corp"),
        );
        let body = axum::body::to_bytes(resp.into_body(), 4096).await.unwrap();
        assert!(std::str::from_utf8(&body).unwrap().contains("doc-editor"));
        // /editor/editor.html（以及其余 /editor/* 静态资源）必须从 editor_root 服务，
        // 不得落到 SPA 回退返回 index.html——那会让编辑器 module 脚本 MIME 不符而崩溃、
        // 桥接握手永不就绪（回归：编辑器迁移到数据卷后 /editor/* 走了 ZW_UI_DIR）。
        let resp3 = app.clone().oneshot(
            Request::builder().uri("/editor/editor.html").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(resp3.status(), StatusCode::OK);
        let body3 = axum::body::to_bytes(resp3.into_body(), 4096).await.unwrap();
        assert!(
            std::str::from_utf8(&body3).unwrap().contains("doc-editor"),
            "/editor/editor.html 被劫持为 SPA index（编辑器静态路由缺失）"
        );
        // /file-view 顶层页面同样要隔离（iframe 才能拿到 SharedArrayBuffer）。
        let resp2 = app.clone().oneshot(
            Request::builder().uri("/file-view?app=x&name=y").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(
            resp2.headers().get(axum::http::HeaderName::from_static("cross-origin-embedder-policy")).and_then(|v| v.to_str().ok()),
            Some("require-corp"),
        );
    }

    #[tokio::test]
    async fn spa_fallback_serves_index_html() {
        // 非 /api 路径 → ServeDir 服务静态文件；SPA 未命中文件回退 index.html。
        let _ui_lock = UI_DIR_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let ui = std::env::temp_dir().join(format!("zw-rs-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ui);
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("index.html"), "<html><body>zhiwei-spa</body></html>").unwrap();
        // 其余测试只打 /api 路由，临时覆盖 ZW_UI_DIR 不影响它们（构建时读一次）。
        std::env::set_var("ZW_UI_DIR", &ui);
        let app = build_router(test_state("spa"));
        std::env::remove_var("ZW_UI_DIR");
        let resp = app.clone().oneshot(
            Request::builder().uri("/login").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // 入口（含 SPA 回退 HTML）必须 no-cache：WebView 启发式缓存会锁死旧版 UI（"刷新仍是旧页面"）。
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("no-cache"),
            "SPA 回退响应缺少 no-cache 头"
        );
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("zhiwei-spa"));
        // /assets/*（带内容 hash）→ immutable 长缓存。ServeDir 在请求时读文件系统，
        // 复用上方 app 即可（重建 router 需再动 ZW_UI_DIR，会与并行测试竞争）。
        std::fs::create_dir_all(ui.join("assets")).unwrap();
        std::fs::write(ui.join("assets").join("index-TESTHASH.js"), "console.log(1)").unwrap();
        let resp = app.oneshot(
            Request::builder().uri("/assets/index-TESTHASH.js").body(Body::empty()).unwrap(),
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()),
            Some("public, max-age=31536000, immutable"),
            "/assets/* 响应缺少 immutable 头"
        );
        let _ = std::fs::remove_dir_all(&ui);
    }

    #[tokio::test]
    async fn build_endpoint_returns_version_shape() {
        // GET /api/build（登录可读）→ 200 + ReleaseInfo 形状（对齐 Node release.ts versionInfo）。
        let app = build_router(test_state("build"));
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/build")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_json(resp).await;
        // 字段名 camelCase；只断言结构不断言值（checkForUpdate 是 best-effort 网络调用，测试环境可能无网）。
        for key in ["current", "hasUpdate", "isDev", "checkedAt", "source", "error"] {
            assert!(v.get(key).is_some(), "缺少字段 {key}: {v}");
        }
        assert!(v.get("latest").is_some());
    }

    #[tokio::test]
    async fn volume_upload_authed_with_cookie_not_401() {
        // 上传 401 报障回归锁：带会话 cookie 的 POST upload 不得再走未登录分支。
        // 测试态无实例 → 期望 404（应用不存在）；若实现回退到鉴权顺序错误会显形为 401。
        let app = build_router(test_state("upload401"));
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.oneshot(
            Request::builder().method("POST")
                .uri("/api/admin/apps/nonexistent/volume/upload?path=&name=a.txt")
                .header("cookie", &cookie)
                .header("content-type", "application/octet-stream")
                .header("content-length", "3")
                .body(Body::from("abc")).unwrap()
        ).await.unwrap();
        assert_ne!(resp.status(), StatusCode::UNAUTHORIZED, "上传路由鉴权回归：cookie 有效仍 401");
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn edit_endpoints_require_login_and_reject_bad_params() {
        // 在线编辑 6 端点：未登录一律 401；带有效 cookie 但应用不存在 → 404（鉴权顺序正确）。
        let app = build_router(test_state("edit401"));
        let cases: [(&str, &str); 6] = [
            ("POST", "/api/apps/abc123/save-file?name=a.txt"),
            ("POST", "/api/apps/abc123/save-shared-file?name=a.txt"),
            ("GET", "/api/apps/abc123/edit-backups?name=a.txt"),
            ("GET", "/api/apps/abc123/edit-backup-file?name=a.txt&ts=1"),
            ("POST", "/api/apps/abc123/edit-backups/restore?name=a.txt&ts=1"),
            ("DELETE", "/api/apps/abc123/edit-backup-file?name=a.txt&ts=1"),
        ];
        for (method, uri) in cases {
            let resp = app
                .clone()
                .oneshot(Request::builder().method(method).uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{method} {uri} 未登录必须 401");
        }
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/apps/abc123/edit-backups?name=a.txt")
                    .header("cookie", &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "有效 cookie + 不存在应用应过鉴权门（can_open 拒绝）");
        // 非法 ts 应先返回 400（参数校验在找实例之后，故用已种应用测试）
        let (state, _path) = test_state_apps("editquery");
        let app2 = build_router(state);
        let cookie2 = login_cookie(&app2, "test-secret-pw").await;
        let resp = app2
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/apps/seed-app/edit-backup-file?name=a.txt&ts=notanumber")
                    .header("cookie", &cookie2)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn inline_preview_and_host_file_deeplink_guards() {
        // 内联预览端点同样受登录门禁；host-dir 按文件深链拒绝路径穿越参数。
        let (state, _path) = test_state_apps("inlinepreview");
        let app = build_router(state);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        for uri in [
            "/api/apps/seed-app/export-file?name=a.pdf&inline=1",
            "/api/apps/seed-app/shared-file?name=a.pdf&inline=1",
        ] {
            let r = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{uri} 未登录必须 401");
        }
        for uri in [
            "/api/apps/seed-app/host-dir?name=../etc/passwd",
            "/api/apps/seed-app/host-dir?name=a.docx&scope=../",
        ] {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(COOKIE, &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{uri} 非法路径参数必须 400");
        }
    }

    #[tokio::test]
    async fn build_requires_login() {
        // 未登录 → 401（authed 门禁）。
        let app = build_router(test_state("build401"));
        let resp = app.oneshot(
            Request::builder().uri("/api/build").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn im_status_returns_default_without_docker() {
        // GET /api/apps/seed-app/im/status（admin 可访问）→ 200；无 docker 时优雅返回默认状态而非 5xx。
        let (state, _path) = test_state_apps("imstatus");
        let app = build_router(state);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/im/status")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v = body_json(resp).await;
        assert_eq!(v["phase"], "idle");
        assert_eq!(v["installed"], false);
    }

    #[tokio::test]
    async fn im_status_requires_access() {
        // 未登录 → 401；不存在的应用 → 404。
        let (state, _path) = test_state_apps("imstatus404");
        let app = build_router(state);
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/nope/im/status").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn wechat_trigger_admin_only() {
        // POST /api/admin/apps/seed-app/wechat/install：未登录 → 401；无 docker → 结构化 400（非 5xx）。
        let (state, _path) = test_state_apps("wctrigger");
        let app = build_router(state);
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/apps/seed-app/wechat/install")
                .body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 登录后：无 docker.sock → 400 + {error}
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/apps/seed-app/wechat/install")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(body_json(resp).await.get("error").is_some());
    }

    #[tokio::test]
    async fn link_prompt_status_and_dismiss() {
        // GET /api/apps/seed-app/link-prompt/status → {subscribers:0}；dismiss 无效 token → {ok:false}。
        let (state, _path) = test_state_apps("linkprompt");
        let app = build_router(state);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/link-prompt/status")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["subscribers"], 0);

        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/apps/seed-app/link-prompt/dismiss")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"token":"nope"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["ok"], false);
    }

    #[tokio::test]
    async fn link_prompt_confirm_bad_token() {
        // POST confirm 无效 token → 400 {ok:false, error}。
        let (state, _path) = test_state_apps("linkconfirm");
        let app = build_router(state);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/apps/seed-app/link-prompt/confirm")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"token":"expired"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(resp).await["ok"], false);
    }

    #[tokio::test]
    async fn link_prompt_requires_login() {
        // 未登录 → 401（authed + canAccess 门禁）。
        let (state, _path) = test_state_apps("link401");
        let app = build_router(state);
        let resp = app.oneshot(
            Request::builder().uri("/api/apps/seed-app/link-prompt/status").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn login_then_whoami_then_close() {
        let app = build_router(test_state("login"));
        // 错误密码 → 401 + {error}
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/session/open")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"wrong"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body_json(resp).await, serde_json::json!({ "error": "用户名或密码错误" }));

        // 正确密码 → 200 + Set-Cookie + user
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/session/open")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"test-secret-pw"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp.headers().get("set-cookie").unwrap().to_str().unwrap().to_string();
        assert!(cookie.contains("zhiwei_sess=") && cookie.contains("HttpOnly"));
        let user = body_json(resp).await;
        assert_eq!(user["user"]["username"], "admin");
        assert_eq!(user["user"]["role"], "admin");
        assert!(user["user"]["permittedApps"].as_array().unwrap().is_empty());

        let token_cookie = cookie.split(';').next().unwrap().to_string();

        // whoami（带 cookie）→ 200
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami")
                .header(COOKIE, &token_cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["user"]["username"], "admin");

        // whoami（无 cookie）→ 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // close → 200 + 清除 cookie
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/session/close")
                .header(COOKIE, &token_cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(resp.headers().get("set-cookie").unwrap().to_str().unwrap().contains("Max-Age=0"));

        // close 后 whoami → 401
        let resp = app.oneshot(
            Request::builder().uri("/api/session/whoami")
                .header(COOKIE, &token_cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn login_rate_limit_after_failures() {
        let app = build_router(test_state("ratelimit"));
        // user 键 5 次失败后触发 429
        for _ in 0..5 {
            let _ = app.clone().oneshot(
                Request::builder().method("POST").uri("/api/session/open")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"username":"admin","password":"wrong"}"#)).unwrap()
            ).await.unwrap();
        }
        let resp = app.oneshot(
            Request::builder().method("POST").uri("/api/session/open")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"username":"admin","password":"test-secret-pw"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    // ---------- P3 只读端点 ----------

    #[tokio::test]
    async fn feedback_categories_requires_admin() {
        let app = build_router(test_state("fbcat"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/feedback/categories").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 非管理员（sub）→ 403
        let app_sub = build_router(test_state_role("fbcat-sub", "sub"));
        let cookie = login_cookie(&app_sub, "test-secret-pw").await;
        let resp = app_sub.clone().oneshot(
            Request::builder().uri("/api/admin/feedback/categories")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_json(resp).await, serde_json::json!({ "error": "需要系统管理员权限" }));

        // 管理员 → 200，4 个分类
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.oneshot(
            Request::builder().uri("/api/admin/feedback/categories")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["items"].as_array().unwrap().len(), 4);
        assert_eq!(body["items"][0]["key"], "bug");
    }

    // ---------- GitHub 反馈域（config / issue / preview） ----------

    #[tokio::test]
    async fn feedback_config_get_returns_public_no_token() {
        let app = build_router(test_state_file("fbcfg-get").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/feedback/config")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["repo"], "sunnymoremore/zhiwei");
        assert_eq!(body["tokenSet"], false);
        assert!(body.get("token").is_none(), "公开配置不得外发 token 明文");
        assert!(body["htmlUrl"].as_str().unwrap().starts_with("https://github.com/"));
        assert!(body["issuesUrl"].as_str().unwrap().ends_with("/issues/new"));
    }

    #[tokio::test]
    async fn feedback_config_requires_admin() {
        let app = build_router(test_state("fbcfg-auth"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/feedback/config").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 非管理员 → 403
        let app_sub = build_router(test_state_role("fbcfg-auth-sub", "sub"));
        let cookie = login_cookie(&app_sub, "test-secret-pw").await;
        let resp = app_sub.clone().oneshot(
            Request::builder().uri("/api/admin/feedback/config")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn feedback_config_save_bad_repo_400() {
        let app = build_router(test_state_file("fbcfg-save").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/feedback/config")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"repo":"not-a-repo","token":"ghp_INVALID_TOKEN_FOR_TESTS"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("仓库"), "应为仓库格式错误：{}", body["error"]);
    }

    #[tokio::test]
    async fn feedback_config_delete_keeps_repo() {
        let app = build_router(test_state_file("fbcfg-del").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("DELETE").uri("/api/admin/feedback/config")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["repo"], "sunnymoremore/zhiwei");
        assert_eq!(body["tokenSet"], false);
        assert!(body.get("token").is_none());
    }

    #[tokio::test]
    async fn feedback_preview_returns_text() {
        let app = build_router(test_state("fbprev"));
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/feedback/preview?range=24h")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        let text = body["text"].as_str().unwrap();
        assert!(text.contains("面板日志（末 120 行"));
        assert!(text.contains("知微版本"));
    }

    #[tokio::test]
    async fn feedback_issue_requires_config() {
        let app = build_router(test_state_file("fbissue").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/feedback/issue")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"title":"测试反馈标题标题","description":"这是超过十个字的测试现象描述内容","category":"bug","range":"24h"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("Token"), "未配置 token 应报错：{}", body["error"]);
    }

    #[tokio::test]
    async fn openapi_requires_admin_and_returns_doc() {
        let app = build_router(test_state("openapi"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/openapi.json").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 非管理员 → 403
        let app_sub = build_router(test_state_role("openapi-sub", "sub"));
        let cookie = login_cookie(&app_sub, "test-secret-pw").await;
        let resp = app_sub.clone().oneshot(
            Request::builder().uri("/api/admin/openapi.json")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        // 管理员 → 200，OpenAPI 3 文档
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/openapi.json")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["openapi"], "3.0.3");
        assert_eq!(body["info"]["title"], "知微面板 API");
        assert!(body["paths"].get("/api/build").is_some());
    }

    #[tokio::test]
    async fn inspect_gates_and_builds_diag() {
        let app = build_router(test_state("inspect"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/inspect").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 非法 range → 400
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/inspect?range=99h")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // 管理员 → 200，application/gzip 非空
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/inspect?range=24h")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let ctype = resp.headers().get("content-type").unwrap().to_str().unwrap().to_string();
        assert!(ctype.contains("gzip"), "应为 gzip：{ctype}");
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes.len() > 100, "诊断包应非空：{} 字节", bytes.len());
        // gzip 魔数 1f 8b
        assert_eq!(bytes[0], 0x1f);
        assert_eq!(bytes[1], 0x8b);
    }

    // ---------- P7 数据卷管理（对齐 admin-ops.ts 数据卷段） ----------
    #[tokio::test]
    async fn volume_requires_admin() {
        let app = build_router(test_state("vol-auth"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/volume").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 非管理员 → 403
        let app_sub = build_router(test_state_role("vol-auth-sub", "sub"));
        let cookie = login_cookie(&app_sub, "test-secret-pw").await;
        let resp = app_sub.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/volume")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn volume_list_app_not_found_404() {
        let app = build_router(test_state_apps("vol-list-404").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/nonexistent/volume")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert_eq!(body["error"], "应用不存在");
    }

    #[tokio::test]
    async fn volume_mkdir_rejects_escape_400() {
        // 路径含 .. → 400（安全校验在触达 docker 前拦截）
        let app = build_router(test_state_apps("vol-mkdir-escape").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/apps/seed-app/volume/mkdir")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"path":"../etc"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("不合法"), "{}", body["error"]);
    }

    #[tokio::test]
    async fn volume_move_rejects_root_400() {
        let app = build_router(test_state_apps("vol-move-root").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/apps/seed-app/volume/move")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"from":"","to":"a"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("根目录"), "{}", body["error"]);
    }

    #[tokio::test]
    async fn volume_extract_rejects_bad_path_400() {
        // safe_vol_path 拒绝越界 → 400（未触达容器运行态检查）
        let app = build_router(test_state_apps("vol-extract-path").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/apps/seed-app/volume/extract?path=../x")
                .header(COOKIE, &cookie).header("content-length", "0")
                .body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("不合法"), "{}", body["error"]);
    }

    #[tokio::test]
    async fn volume_job_unknown_404() {
        let app = build_router(test_state("vol-job-404"));
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/volume/jobs/00000000-0000-0000-0000-000000000000")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("任务不存在"), "{}", body["error"]);
    }

    // ---------- P7 聊天备份（对齐 admin-ops.ts 聊天备份段） ----------
    #[tokio::test]
    async fn chatbackup_requires_admin() {
        let app = build_router(test_state("chbk-auth"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/chat-backup").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 非管理员 → 403
        let app_sub = build_router(test_state_role("chbk-auth-sub", "sub"));
        let cookie = login_cookie(&app_sub, "test-secret-pw").await;
        let resp = app_sub.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/chat-backup")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn chatbackup_list_app_not_found_404() {
        let app = build_router(test_state_apps("chbk-list-404").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/nonexistent/chat-backup")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert_eq!(body["error"], "应用不存在");
    }

    #[tokio::test]
    async fn chatbackup_trigger_app_not_found_404() {
        let app = build_router(test_state_apps("chbk-trig-404").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/admin/apps/nonexistent/chat-backup")
                .header(COOKIE, &cookie).header("content-type", "application/json")
                .body(Body::from(r#"{"mode":"full"}"#)).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert_eq!(body["error"], "应用不存在");
    }

    #[tokio::test]
    async fn chatbackup_download_not_found_404() {
        // backup_file_path 在链文件中查不到 entry → 404（不触 docker）
        let app = build_router(test_state_apps("chbk-dl-404").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/chat-backup/wechat-20260101-000000/download")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("备份文件不存在"), "{}", body["error"]);
    }

    #[tokio::test]
    async fn chatbackup_delete_not_found_404() {
        // delete_backup 读链文件，无记录 → false → 404（不触 docker）
        let app = build_router(test_state_apps("chbk-del-404").0);
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().method("DELETE").uri("/api/admin/apps/seed-app/chat-backup/wechat-20260101-000000")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("备份记录不存在"), "{}", body["error"]);
    }

    #[tokio::test]
    async fn chatbackup_job_unknown_404() {
        let app = build_router(test_state("chbk-job-404"));
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/apps/seed-app/chat-backup/jobs/00000000-0000-0000-0000-000000000000")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = body_json(resp).await;
        assert!(body["error"].as_str().unwrap().contains("任务不存在"), "{}", body["error"]);
    }

    #[tokio::test]
    async fn community_is_login_readable() {
        let app = build_router(test_state("community"));
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/public/community").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 登录后 → 默认仓库链接，configured=false
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.oneshot(
            Request::builder().uri("/api/public/community")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["repo"], "sunnymoremore/zhiwei");
        assert_eq!(body["issues"], "https://github.com/sunnymoremore/zhiwei/issues");
        assert_eq!(body["configured"], false);
    }

    #[tokio::test]
    async fn service_log_filters_and_requires_admin() {
        let (state, data_dir) = test_state_with_path("svclog", "admin");
        let app = build_router(state.clone());
        // 未登录 → 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/service-log").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        let cookie = login_cookie(&app, "test-secret-pw").await;

        // 非法 range → 400
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/service-log?range=bogus")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

        // 写入日志：一条旧（本地时间）、一条新（当前）；service-log 只显示新条目
        let now = chrono_like_now_stamp();
        let old = "[2020-01-01 00:00:00.000 INFO] ancient entry";
        // 用 state 的真实 log_file 路径
        let log_path = data_dir.join("logs").join("panel.zw.log");
        std::fs::create_dir_all(log_path.parent().unwrap()).unwrap();
        std::fs::write(&log_path, format!("{old}\n[{now} INFO] fresh entry")).unwrap();

        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/service-log?range=24h")
                .header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.contains("fresh entry"), "应含新日志");
        assert!(!text.contains("ancient entry"), "旧日志应被过滤");
    }

    /// 生成 `YYYY-MM-DD HH:MM:SS.mmm` 本地时间字符串（macOS 的 date 不支持 -d @secs）。
    fn chrono_like_now_stamp() -> String {
        let out = std::process::Command::new("date")
            .args(["+%Y-%m-%d %H:%M:%S.000"])
            .output().ok();
        if let Some(out) = out {
            if let Ok(s) = String::from_utf8(out.stdout) {
                let s = s.trim().to_string();
                if !s.is_empty() { return s; }
            }
        }
        "2026-12-07 11:00:00.000".to_string()
    }

    // ================= P4 账户域 =================

    fn post_json(uri: &str, cookie: Option<&str>, body: serde_json::Value) -> Request<Body> {
        let mut b = Request::builder().method("POST").uri(uri)
            .header("content-type", "application/json");
        if let Some(c) = cookie { b = b.header(COOKIE, c); }
        b.body(Body::from(body.to_string())).unwrap()
    }

    #[tokio::test]
    async fn accounts_require_admin() {
        let state = test_state_role("p4-gate", "sub");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/accounts").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn create_and_persist_keeps_apps_settings() {
        let (state, path) = test_state_file("p4-create");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        // 创建协作成员，带一个存在的 app1 与一个不存在的 appX（应被过滤）
        let resp = app.clone().oneshot(post_json(
            "/api/admin/accounts", Some(&cookie),
            serde_json::json!({"profile": {"username": "alice", "password": "secret1", "role": "sub", "permittedApps": ["app1", "appX"]}})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["user"]["username"], "alice");
        assert_eq!(body["user"]["permittedApps"][0], "app1");
        assert!(body["user"]["passwordHash"].is_null(), "公开视图不应含密码 hash");
        // 校验落盘：accounts 增加、apps/settings/schema 保留
        let disk: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(path.join("registry.json")).unwrap()
        ).unwrap();
        assert_eq!(disk["accounts"].as_array().unwrap().len(), 2);
        assert_eq!(disk["schema"], "zhiwei-1");
        assert_eq!(disk["apps"][0]["id"], "app1");
        assert_eq!(disk["settings"]["github"]["repo"], "sunnymoremore/zhiwei");
        // 重复用户名 → 400
        let resp = app.clone().oneshot(post_json(
            "/api/admin/accounts", Some(&cookie),
            serde_json::json!({"profile": {"username": "alice", "password": "secret1", "role": "sub"}})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn create_validates_username_password_role() {
        let (state, _) = test_state_file("p4-valid");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        for (body, code) in [
            (serde_json::json!({"profile": {"username": "ab", "password": "secret1"}}), 400),
            (serde_json::json!({"profile": {"username": "bob", "password": "123"}}), 400),
            (serde_json::json!({"profile": {"username": "bob", "password": "secret1", "role": "admin"}}), 400),
        ] {
            let resp = app.clone().oneshot(post_json("/api/admin/accounts", Some(&cookie), body)).await.unwrap();
            assert_eq!(resp.status().as_u16(), code);
        }
    }

    #[tokio::test]
    async fn role_change_kicks_target_but_keeps_own_session() {
        let (state, _) = test_state_file("p4-role");
        let app = build_router(state.clone());
        let admin_ck = login_cookie(&app, "test-secret-pw").await;
        // 建成员 alice
        let resp = app.clone().oneshot(post_json(
            "/api/admin/accounts", Some(&admin_ck),
            serde_json::json!({"profile": {"username": "alice", "password": "secret1", "role": "sub"}})
        )).await.unwrap();
        let alice_id = body_json(resp).await["user"]["id"].as_str().unwrap().to_string();
        // alice 登录拿会话（用户状态已更新：新建后 immediate 生效）
        let resp = app.clone().oneshot(post_json(
            "/api/session/open", None,
            serde_json::json!({"username": "alice", "password": "secret1"})
        )).await.unwrap();
        let alice_ck = resp.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
        // 改 alice 角色（保留 admin 自己的会话）
        let resp = app.clone().oneshot(post_json(
            &format!("/api/admin/accounts/{alice_id}/role"), Some(&admin_ck),
            serde_json::json!({"role": "viewer"})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // alice 旧会话应被踢（whoami 401）
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami").header(COOKIE, &alice_ck).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // admin 自己会话仍在
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami").header(COOKIE, &admin_ck).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn self_password_change_keeps_current_kicks_others() {
        let (state, _) = test_state_file("p4-cred");
        let app = build_router(state.clone());
        // 同一 admin 两处登录
        let ck1 = login_cookie(&app, "test-secret-pw").await;
        let ck2 = login_cookie(&app, "test-secret-pw").await;
        // 用 ck1 改密
        let resp = app.clone().oneshot(post_json(
            "/api/account/credentials", Some(&ck1),
            serde_json::json!({"oldPassword": "test-secret-pw", "newPassword": "newpass1"})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // ck1 保留
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami").header(COOKIE, &ck1).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // ck2 被踢
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami").header(COOKIE, &ck2).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 新密码可登录，旧密码失败
        let resp = app.clone().oneshot(post_json(
            "/api/session/open", None, serde_json::json!({"username": "admin", "password": "newpass1"})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = app.clone().oneshot(post_json(
            "/api/session/open", None, serde_json::json!({"username": "admin", "password": "test-secret-pw"})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn admin_cannot_be_modified() {
        let (state, _) = test_state_file("p4-admin-guard");
        let app = build_router(state.clone());
        let admin_ck = login_cookie(&app, "test-secret-pw").await;
        let admin_id = "test-admin";
        for (uri, body) in [
            (format!("/api/admin/accounts/{admin_id}/role"), serde_json::json!({"role": "sub"})),
            (format!("/api/admin/accounts/{admin_id}/disable"), serde_json::json!({"disabled": true})),
        ] {
            let resp = app.clone().oneshot(post_json(&uri, Some(&admin_ck), body)).await.unwrap();
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        }
        let resp = app.clone().oneshot(
            Request::builder().method("DELETE").uri(format!("/api/admin/accounts/{admin_id}"))
                .header(COOKIE, &admin_ck).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn reset_and_disable_kick_all_sessions() {
        let (state, _) = test_state_file("p4-kick");
        let app = build_router(state.clone());
        let admin_ck = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(post_json(
            "/api/admin/accounts", Some(&admin_ck),
            serde_json::json!({"profile": {"username": "bob", "password": "secret1", "role": "sub"}})
        )).await.unwrap();
        let bob_id = body_json(resp).await["user"]["id"].as_str().unwrap().to_string();
        let resp = app.clone().oneshot(post_json(
            "/api/session/open", None, serde_json::json!({"username": "bob", "password": "secret1"})
        )).await.unwrap();
        let bob_ck = resp.headers().get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
        // 重置密码 → bob 会话全踢
        let resp = app.clone().oneshot(post_json(
            &format!("/api/admin/accounts/{bob_id}/reset"), Some(&admin_ck),
            serde_json::json!({"password": "secret2"})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/session/whoami").header(COOKIE, &bob_ck).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    // ================= P5a 应用域（纯 registry） =================

    fn put_json(uri: &str, cookie: &str, body: serde_json::Value) -> Request<Body> {
        Request::builder().method("PUT").uri(uri)
            .header("content-type", "application/json").header(COOKIE, cookie)
            .body(Body::from(body.to_string())).unwrap()
    }

    #[tokio::test]
    async fn create_app_persists_and_redacts() {
        let (state, path) = test_state_apps("p5-create");
        let app = build_router(state.clone());
        let admin = login_cookie(&app, "test-secret-pw").await;
        // 创建 chromium 应用，授权给 bob（sub-1）
        let resp = app.clone().oneshot(post_json(
            "/api/admin/apps", Some(&admin),
            serde_json::json!({"app": {"name": "浏览", "kind": "chromium"}, "access": {"userIds": ["sub-1"]}})
        )).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["app"]["name"], "浏览");
        assert_eq!(body["app"]["kind"], "chromium");
        assert_eq!(body["started"], true);
        assert!(body["app"]["kasmPassword"].is_null(), "公开视图不含 kasm 凭据");
        assert!(body["app"]["containerName"].is_null(), "公开视图不含容器名");
        // 落盘：完整 app 记录（含 kasm 凭据），且 bob 被授权
        let disk: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(path.join("registry.json")).unwrap()
        ).unwrap();
        let apps = disk["apps"].as_array().unwrap();
        assert_eq!(apps.len(), 2);
        let created = apps.iter().find(|a| a["name"] == "浏览").unwrap();
        assert!(created["kasmPassword"].as_str().unwrap().len() >= 24);
        assert!(created["containerName"].as_str().unwrap().starts_with("zhiwei-app-"));
        let bob = disk["accounts"].as_array().unwrap().iter().find(|a| a["id"] == "sub-1").unwrap();
        assert!(bob["allowedInstances"].as_array().unwrap().iter().any(|v| v == &created["id"]));
    }

    #[tokio::test]
    async fn app_settings_crud() {
        let (state, path) = test_state_apps("p5-settings");
        let app = build_router(state.clone());
        let admin = login_cookie(&app, "test-secret-pw").await;
        // rename
        let resp = app.clone().oneshot(post_json("/api/admin/apps/seed-app/rename", Some(&admin),
            serde_json::json!({"name": "改名"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["app"]["name"], "改名");
        // resources soft<hard
        let resp = app.clone().oneshot(put_json("/api/admin/apps/seed-app/resources", &admin,
            serde_json::json!({"soft": 1000, "hard": 2000}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["app"]["memSoftLimitMB"].as_f64(), Some(1000.0));
        // resources soft>=hard → 400
        let resp = app.clone().oneshot(put_json("/api/admin/apps/seed-app/resources", &admin,
            serde_json::json!({"soft": 2000, "hard": 1000}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // night-restart
        let resp = app.clone().oneshot(post_json("/api/admin/apps/seed-app/night-restart", Some(&admin),
            serde_json::json!({"enabled": true, "stopAt": "23:30", "startAt": "01:30"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["instance"]["nightRestart"]["enabled"], true);
        // avatar 非法格式 → 400
        let resp = app.clone().oneshot(post_json("/api/admin/apps/seed-app/avatar", Some(&admin),
            serde_json::json!({"icon": "http://evil"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // avatar builtin 合法
        let resp = app.clone().oneshot(post_json("/api/admin/apps/seed-app/avatar", Some(&admin),
            serde_json::json!({"icon": "builtin:wechat"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // launch 非 custom → 400
        let resp = app.clone().oneshot(post_json("/api/admin/apps/seed-app/launch", Some(&admin),
            serde_json::json!({"launch": "echo hi"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // 落盘校验改名生效
        let disk: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(path.join("registry.json")).unwrap()
        ).unwrap();
        assert_eq!(disk["apps"][0]["name"], "改名");
    }

    #[tokio::test]
    async fn app_creation_validation() {
        let (state, _) = test_state_apps("p5-valid");
        let app = build_router(state.clone());
        let admin = login_cookie(&app, "test-secret-pw").await;
        for (body, code) in [
            (serde_json::json!({"app": {"name": "x".repeat(31), "kind": "wechat"}}), 400),
            (serde_json::json!({"app": {"name": "c", "kind": "custom"}}), 400), // custom 缺 launch
            (serde_json::json!({"app": {"name": "ok", "kind": "wechat", "launch": "a\nb"}}), 400), // 换行
            (serde_json::json!({"app": {"name": "ok", "kind": "wechat", "reuseVolume": "BAD-data-x"}}), 400),
        ] {
            let resp = app.clone().oneshot(post_json("/api/admin/apps", Some(&admin), body)).await.unwrap();
            assert_eq!(resp.status().as_u16(), code);
        }
    }

    #[tokio::test]
    async fn guest_log_canaccess_gate() {
        let (state, _) = test_state_apps("p5-access");
        let app = build_router(state.clone());
        // bob(sub) 被授权 seed-app → 可写 guest-log
        let bob = login_cookie_for(&app, "bob", "pw").await;
        let resp = app.clone().oneshot(post_json("/api/apps/seed-app/guest-log", Some(&bob),
            serde_json::json!({"msg": "line1\nline2"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // 创建一个 bob 无权访问的应用（直接改 state）
        let admin = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(post_json("/api/admin/apps", Some(&admin),
            serde_json::json!({"app": {"name": "私密", "kind": "wechat"}}))).await.unwrap();
        let secret_id = body_json(resp).await["app"]["id"].as_str().unwrap().to_string();
        let resp = app.clone().oneshot(post_json(&format!("/api/apps/{secret_id}/guest-log"), Some(&bob),
            serde_json::json!({"msg": "hack"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    /// 指定用户名密码登录拿 cookie（P5 测试辅助）。
    async fn login_cookie_for(app: &Router, username: &str, password: &str) -> String {
        let resp = app.clone().oneshot(
            Request::builder().method("POST").uri("/api/session/open")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::json!({"username": username, "password": password}).to_string())).unwrap()
        ).await.unwrap();
        resp.headers().get("set-cookie").unwrap().to_str().unwrap()
            .split(';').next().unwrap().to_string()
    }

    // ============ P6a：AI 全局配置域 ============
    #[tokio::test]
    async fn ai_config_requires_admin() {
        let state = test_state_role("p6-gate", "sub");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        for uri in ["/api/admin/ai-models", "/api/admin/models", "/api/admin/adaptive-poll"] {
            let resp = app.clone().oneshot(
                Request::builder().uri(uri).header(COOKIE, &cookie).body(Body::empty()).unwrap()
            ).await.unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "sub 访问 {uri} 应 403");
        }
        // 未登录访问 401
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/models").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn ai_global_models_redacts_key_and_merges() {
        let (state, dir) = test_state_file("p6-global");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        // 初次为空：configured=false，无 apiKey 字段
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/ai-models").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["configured"], false);
        assert!(body.get("apiKey").is_none(), "脱敏：不应出现 apiKey");
        assert_eq!(body["apiKeySet"], false);
        // 设置全局模型（含 key）
        let resp = app.clone().oneshot(post_json("/api/admin/ai-models", Some(&cookie),
            serde_json::json!({"baseURL":"https://api.example.com/v1","apiKey":"sk-secret","models":{"text":"gpt-4o","vision":""} }))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["configured"], true);
        assert_eq!(body["apiKeySet"], true);
        assert!(body.get("apiKey").is_none(), "响应绝不返回明文 key");
        assert_eq!(body["models"]["text"], "gpt-4o");
        assert_eq!(body["models"]["vision"], "");
        // 落盘确有明文 key（服务端保存），且脱敏字段不写入响应结构
        let disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("registry.json")).unwrap()).unwrap();
        assert_eq!(disk["settings"]["aiModels"]["apiKey"], "sk-secret");
        // clearApiKey 清空
        let resp = app.clone().oneshot(post_json("/api/admin/ai-models", Some(&cookie),
            serde_json::json!({"clearApiKey":true}))).await.unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["apiKeySet"], false);
        assert_eq!(body["configured"], false);
        assert_eq!(body["baseURL"], "https://api.example.com/v1", "清 key 不影响 baseURL");
    }

    #[tokio::test]
    async fn ai_model_registry_crud_and_tags() {
        let (state, dir) = test_state_file("p6-registry");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        // infer-tags：视觉关键词 → vision+text；普通 → text
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/models/infer-tags?model=gpt-4o").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(body_json(resp).await["tags"], serde_json::json!(["vision","text"]));
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/models/infer-tags?model=deepseek-chat").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(body_json(resp).await["tags"], serde_json::json!(["text"]));
        // 添加视觉模型（缺字段应 400）
        let resp = app.clone().oneshot(post_json("/api/admin/models", Some(&cookie),
            serde_json::json!({"baseURL":"x"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // 正常添加
        let resp = app.clone().oneshot(post_json("/api/admin/models", Some(&cookie),
            serde_json::json!({"name":"主模型","baseURL":"https://api.example.com/v1/","apiKey":"k1","model":"gpt-4o","note":"n"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["models"].as_array().unwrap().len(), 1);
        assert_eq!(body["models"][0]["apiKeySet"], true);
        assert!(body["models"][0].get("apiKey").is_none());
        assert_eq!(body["models"][0]["baseURL"], "https://api.example.com/v1", "尾斜杠应去除");
        assert_eq!(body["models"][0]["tags"], serde_json::json!(["vision","text"]));
        let mid = body["models"][0]["id"].as_str().unwrap().to_string();
        // 用途选择（只接受已存在 id）
        let resp = app.clone().oneshot(post_json("/api/admin/models/selection", Some(&cookie),
            serde_json::json!({"text":mid,"verify":"bogus"}))).await.unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["selection"]["text"], mid);
        assert_eq!(body["selection"]["verify"], "", "悬空 id 应被忽略");
        // PATCH 改名 + 清 key
        let patch = Request::builder().method("PATCH").uri(format!("/api/admin/models/{mid}"))
            .header(COOKIE, &cookie).header("content-type", "application/json")
            .body(Body::from(serde_json::json!({"name":"改名","clearApiKey":true}).to_string())).unwrap();
        let resp = app.clone().oneshot(patch).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["models"][0]["name"], "改名");
        assert_eq!(body["models"][0]["apiKeySet"], false);
        // 删除后用途选择被清空
        let del = Request::builder().method("DELETE").uri(format!("/api/admin/models/{mid}"))
            .header(COOKIE, &cookie).body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(del).await.unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["models"].as_array().unwrap().len(), 0);
        assert_eq!(body["selection"]["text"], "", "删除模型应清除用途选择");
        let disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("registry.json")).unwrap()).unwrap();
        assert_eq!(disk["settings"]["modelRegistry"]["models"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn ai_toggles_adaptive_poll_and_least_privilege() {
        let (state, _dir) = test_state_file("p6-toggles");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        // unread-notify：启用 + pollSec 夹逼
        let resp = app.clone().oneshot(post_json("/api/admin/unread-notify", Some(&cookie),
            serde_json::json!({"enabled":true,"pollSec":5}))).await.unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["enabled"], true);
        assert_eq!(body["pollSec"], 10, "pollSec 下限应为 10");
        assert_eq!(body["byEnv"], false);
        // auto-reply-enabled
        let resp = app.clone().oneshot(post_json("/api/admin/auto-reply-enabled", Some(&cookie),
            serde_json::json!({"enabled":true}))).await.unwrap();
        assert_eq!(body_json(resp).await["enabled"], true);
        // adaptive-poll：默认 enabled=true, profile=balanced, states={}
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/adaptive-poll").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["enabled"], true);
        assert_eq!(body["profile"], "balanced");
        assert_eq!(body["states"], serde_json::json!({}));
        // 改 profile
        let resp = app.clone().oneshot(post_json("/api/admin/adaptive-poll", Some(&cookie),
            serde_json::json!({"enabled":false,"profile":"eco"}))).await.unwrap();
        let body = body_json(resp).await;
        assert_eq!(body["enabled"], false);
        assert_eq!(body["profile"], "eco");
        // P6b-3c 已完成：models/verify 已是真实实现（无模型配置时返回 4xx，不再是占位 501）
        let resp = app.clone().oneshot(post_json("/api/admin/models/verify", Some(&cookie),
            serde_json::json!({}))).await.unwrap();
        assert_ne!(resp.status(), StatusCode::NOT_IMPLEMENTED, "P6b-3c 后 models/verify 应已实现");
    }

    // ============ P6a-2：app 级 AI 配置 ============
    #[tokio::test]
    async fn auto_reply_config_sanitizes_and_redacts() {
        let (state, dir) = test_state_apps("p6-arconfig");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        // 初始：默认值，脱敏
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/auto-reply/config").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["mode"], "off");
        assert_eq!(body["model"], "qwen3-vl-plus");
        assert_eq!(body["apiKeySet"], false);
        assert!(body.get("apiKey").is_none(), "脱敏：不应有 apiKey");
        // 保存配置：越界值应被 clamp，apiKey 脱敏但落盘明文
        let resp = app.clone().oneshot(post_json("/api/apps/seed-app/auto-reply/config", Some(&cookie),
            serde_json::json!({"mode":"assist","apiKey":"sk-auto","maxPerHour":9999,"pollSec":1,"cooldownSec":-5,
                "personaRules":[{"name":"张三","prompt":"简短回复"},{"name":"","prompt":"忽略"}],"whitelist":["A","","B"]}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let saved = body_json(resp).await;
        assert_eq!(saved["mode"], "assist");
        assert_eq!(saved["maxPerHour"], 200, "上限 clamp 200");
        assert_eq!(saved["pollSec"], 15, "下限 clamp 15");
        assert_eq!(saved["cooldownSec"], 0, "下限 clamp 0");
        assert_eq!(saved["personaRules"].as_array().unwrap().len(), 1, "空 name 规则被丢弃");
        assert_eq!(saved["whitelist"], serde_json::json!(["A","B"]), "空白名单被过滤");
        // GET 脱敏
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/auto-reply/config").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        let pubcfg = body_json(resp).await;
        assert_eq!(pubcfg["apiKeySet"], true);
        assert!(pubcfg.get("apiKey").is_none(), "GET 也不应泄露 apiKey");
        let disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("registry.json")).unwrap()).unwrap();
        assert_eq!(disk["settings"]["autoReply"]["seed-app"]["apiKey"], "sk-auto", "服务端落盘明文 key");
    }

    #[tokio::test]
    async fn personas_and_nonexistent_app() {
        let (state, _dir) = test_state_apps("p6-personas");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/auto-reply/personas").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        let presets = body["presets"].as_array().unwrap();
        assert_eq!(presets.len(), 10);
        assert_eq!(presets[0]["id"], "default");
        assert_eq!(presets.last().unwrap()["id"], "learned");
        // 不存在的 app → 404
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/nope/auto-reply/personas").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn scheduled_crud_persists_and_gates() {
        let sched_file = std::env::temp_dir().join("zhiwei-scheduled.zw.json");
        let _ = std::fs::remove_file(&sched_file);
        let (state, _dir) = test_state_apps("p6-sched");
        let app = build_router(state.clone());
        let admin = login_cookie(&app, "test-secret-pw").await;
        let bob = login_cookie_for(&app, "bob", "pw").await;
        // 初始空
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/scheduled").header(COOKIE, &admin).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(body_json(resp).await["tasks"].as_array().unwrap().len(), 0);
        // 缺字段 → 400
        let resp = app.clone().oneshot(post_json("/api/apps/seed-app/scheduled", Some(&admin),
            serde_json::json!({"target":"张三"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // 正常创建（固定内容 + daily）
        let future = "2099-01-01";
        let resp = app.clone().oneshot(post_json("/api/apps/seed-app/scheduled", Some(&admin),
            serde_json::json!({"target":"张三","content":"早安","repeat":"daily","time":"09:00"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let task = body_json(resp).await["task"].clone();
        let tid = task["id"].as_str().unwrap().to_string();
        assert_eq!(task["mode"], "fixed");
        assert_eq!(task["content"], "早安");
        // 落盘
        let disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&sched_file).unwrap()).unwrap();
        assert_eq!(disk["seed-app"].as_array().unwrap().len(), 1);
        // 列表可见
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/scheduled").header(COOKIE, &admin).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(body_json(resp).await["tasks"].as_array().unwrap().len(), 1);
        // PATCH 禁用
        let patch = Request::builder().method("PATCH").uri(format!("/api/apps/seed-app/scheduled/{tid}"))
            .header(COOKIE, &admin).header("content-type", "application/json")
            .body(Body::from(serde_json::json!({"enabled":false}).to_string())).unwrap();
        let resp = app.clone().oneshot(patch).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["task"]["enabled"], false);
        // bob 仅有权 seed-app；新建一个私密 app，bob 访问其 scheduled 应 403
        let resp = app.clone().oneshot(post_json("/api/admin/apps", Some(&admin),
            serde_json::json!({"app": {"name": "私密", "kind": "wechat"}}))).await.unwrap();
        let secret_id = body_json(resp).await["app"]["id"].as_str().unwrap().to_string();
        let resp = app.clone().oneshot(
            Request::builder().uri(format!("/api/apps/{secret_id}/scheduled")).header(COOKIE, &bob).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        // DELETE
        let del = Request::builder().method("DELETE").uri(format!("/api/apps/seed-app/scheduled/{tid}"))
            .header(COOKIE, &admin).body(Body::empty()).unwrap();
        let resp = app.clone().oneshot(del).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&sched_file).unwrap()).unwrap();
        assert_eq!(disk["seed-app"].as_array().unwrap().len(), 0);
        let _ = future;
    }

    // ============ P6b-3a：审计历史 / 风格样本 / 会话名查询 ============
    #[tokio::test]
    async fn history_and_style_samples_endpoints() {
        let (state, _dir) = test_state_apps("p6-hist");
        let app = build_router(state.clone());
        let admin = login_cookie(&app, "test-secret-pw").await;
        let bob = login_cookie_for(&app, "bob", "pw").await;

        // contacts：sub 用户也能查（authed+canAccess），非微信应用优雅降级
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/contacts?q=测试").header(COOKIE, &bob).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "seed-app 为 wechat，允许访问（bridge 不在 → 空降级）");
        assert_eq!(body_json(resp).await["items"], serde_json::json!([]));

        // 缺 q 的 contacts（Node schema 400；Rust 优雅空）
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/contacts").header(COOKIE, &bob).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        // history GET 空列表 + admin 门
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/auto-reply/history").header(COOKIE, &admin).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["items"], serde_json::json!([]));
        assert_eq!(body["summary"], serde_json::json!([]));
        assert_eq!(body["usage"]["calls"], 0);
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/apps/seed-app/auto-reply/history").header(COOKIE, &bob).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "非 admin 403");

        // style-samples：POST 批量补样本 → GET 总览 → DELETE 清空
        let resp = app.clone().oneshot(post_json("/api/apps/seed-app/auto-reply/style-samples", Some(&admin),
            serde_json::json!({"texts": ["今天天气不错", "今天天气不错", "好"], "contact": "张三"}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["added"], 1, "同文去重 + 太短的不要");
        assert_eq!(body["count"], 1);
        assert_eq!(body["byContact"][0]["contact"], "张三");
        let resp = app.clone().oneshot(
            Request::builder().method("DELETE").uri("/api/apps/seed-app/auto-reply/style-samples")
                .header(COOKIE, &admin).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(body_json(resp).await["count"], 0);

        // learn-style：样本不足 → 500 带可读错误
        let resp = app.clone().oneshot(post_json("/api/apps/seed-app/auto-reply/learn-style", Some(&admin),
            serde_json::json!({}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(body_json(resp).await["error"].as_str().unwrap().contains("至少需要 3 条"));

        // history DELETE /{rid}：不存在 → 404
        let resp = app.clone().oneshot(
            Request::builder().method("DELETE").uri("/api/apps/seed-app/auto-reply/history/nope")
                .header(COOKIE, &admin).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    // ================= P0/P1/P2 对齐 Node 修补 =================

    /// 全局 Host 闸：/api 也拦 DNS-rebind 域名（此前只护 /remote），私网 Host 放行。
    #[tokio::test]
    async fn api_host_gate_blocks_rebind_and_allows_private() {
        let state = test_state("p0-gate");
        let app = build_router(state.clone());
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/public/version")
                .header("host", "evil.attacker.com").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "rebind 域名应被全局 Host 闸拦截");
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/public/version")
                .header("host", "192.168.1.20:28888").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "私网 Host 放行");
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/public/version").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "缺 Host 头（内部探测/单测）放行");
    }

    /// 可信代理判定：docker 网段族 172.16/12 与环回可信，局域网/外部 IP 不可信。
    #[test]
    fn trusted_proxy_rules() {
        use crate::docker_shared::is_trusted_proxy;
        assert!(is_trusted_proxy("127.0.0.1"));
        assert!(is_trusted_proxy("172.18.0.1"));
        assert!(is_trusted_proxy("172.31.255.254"));
        assert!(is_trusted_proxy("::1"));
        assert!(is_trusted_proxy("::ffff:172.19.0.5"));
        assert!(!is_trusted_proxy("192.168.1.5"), "局域网直连不可信（XFF 不采信）");
        assert!(!is_trusted_proxy("8.8.8.8"));
        assert!(!is_trusted_proxy(""));
    }

    /// 共享文件库配置端点：非法路径 400；合法保存后 GET 回显 + registry 持久化。
    #[tokio::test]
    async fn shared_config_validate_and_persist() {
        let (state, path) = test_state_file("p8-shared");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        // 非法：相对路径
        let resp = app.clone().oneshot(post_json("/api/admin/shared-config", Some(&cookie),
            serde_json::json!({"dir": "relative/path", "isolation": "global", "ro": false}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // 非法：空
        let resp = app.clone().oneshot(post_json("/api/admin/shared-config", Some(&cookie),
            serde_json::json!({"dir": ""}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        // 合法：保存并回显
        let resp = app.clone().oneshot(post_json("/api/admin/shared-config", Some(&cookie),
            serde_json::json!({"dir": "/srv/zhiwei/shared-test", "isolation": "user", "ro": true}))).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_json(resp).await;
        assert_eq!(body["dir"], "/srv/zhiwei/shared-test");
        assert_eq!(body["isolation"], "user");
        assert_eq!(body["ro"], true);
        assert_eq!(body["bySettings"], true);
        // GET 一致
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/admin/shared-config").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(body_json(resp).await["dir"], "/srv/zhiwei/shared-test");
        // registry 持久化含 sharedConfig
        let disk: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(path.join("registry.json")).unwrap()
        ).unwrap();
        assert_eq!(disk["settings"]["sharedConfig"]["dir"], "/srv/zhiwei/shared-test");
    }

    /// 面板功能开关：默认音频桥关闭；管理员开启后 GET 回显 + 持久化。
    #[tokio::test]
    async fn panel_config_audio_bridge_toggle() {
        let (state, path) = test_state_file("p9-panel");
        let app = build_router(state.clone());
        let cookie = login_cookie(&app, "test-secret-pw").await;
        let resp = app.clone().oneshot(
            Request::builder().uri("/api/public/panel-config").header(COOKIE, &cookie).body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(body_json(resp).await["audioBridgeEnabled"], false, "默认应关闭");
        let resp = app.clone().oneshot(post_json("/api/admin/panel-config", Some(&cookie),
            serde_json::json!({"audioBridgeEnabled": true}))).await.unwrap();
        assert_eq!(body_json(resp).await["audioBridgeEnabled"], true);
        let disk: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(path.join("registry.json")).unwrap()
        ).unwrap();
        assert_eq!(disk["settings"]["panelConfig"]["audioBridgeEnabled"], true);
    }
}

#[cfg(test)]
mod port_tests {
    use super::pick_free_port;
    use std::net::{SocketAddr, TcpListener};

    fn addr(p: u16) -> SocketAddr { format!("127.0.0.1:{p}").parse().unwrap() }

    #[test]
    fn picks_next_when_first_taken() {
        let mut base = 41000u16 + (std::process::id() as u16 % 1000);
        // 防本进程刚释放的 TIME_WAIT：先自己占一个高位拿真实可用起点
        while TcpListener::bind(addr(base)).is_err() { base += 1; }
        let _hold = TcpListener::bind(addr(base)).unwrap();
        let got = pick_free_port(addr(base), 3).unwrap();
        assert_eq!(got.port(), base + 1);
    }

    #[test]
    fn skips_consecutive_taken_ports() {
        let mut base = 42000u16 + (std::process::id() as u16 % 1000);
        while TcpListener::bind(addr(base)).is_err() { base += 1; }
        let h0 = TcpListener::bind(addr(base)).unwrap();
        let h1 = TcpListener::bind(addr(base + 1)).unwrap();
        let got = pick_free_port(addr(base), 5).unwrap();
        assert_eq!(got.port(), base + 2);
        drop((h0, h1));
    }

    #[test]
    fn returns_none_when_all_attempts_blocked() {
        let mut base = 43000u16 + (std::process::id() as u16 % 1000);
        while TcpListener::bind(addr(base)).is_err() { base += 1; }
        let _h = TcpListener::bind(addr(base)).unwrap();
        assert_eq!(pick_free_port(addr(base), 1), None);
    }
}
