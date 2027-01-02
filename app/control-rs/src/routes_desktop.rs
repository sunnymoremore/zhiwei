//! 桌面域路由（对齐 Node `http/routes/desktop.ts` 27 端点）：
//! 文件中转/共享目录（流式上传下载）、pilot 控制锁、xdotool 输入、
//! 图片粘贴/读取、剪贴板历史。
use crate::apps::AppRecord;
use crate::auth::CurrentUser;
use crate::clipboard_history as clip;
use crate::docker_input as dinput;
use crate::docker_transfer as dtrans;
use crate::error::{ApiError, ApiResult};
use crate::pilot;
use crate::state::AppState;
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

const UPLOAD_LIMIT_TRANSFER: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB（对齐 context.UPLOAD_LIMIT_TRANSFER）

type Q = Query<HashMap<String, String>>;

fn app_type_of(inst: &AppRecord) -> String {
    inst.kind().to_string()
}

/// authed + canAccess + 应用存在（对齐 desktop.ts 每个端点的钩子组合）。
fn find_accessible(s: &AppState, current: &CurrentUser, id: &str) -> Result<AppRecord, ApiError> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))
}

fn busy_err(v: Value) -> ApiError {
    ApiError::Raw(StatusCode::CONFLICT, v)
}

// ---------- 文件上传（流式，边收边打 tar） ----------
async fn do_upload(
    s: &AppState,
    current: &CurrentUser,
    id: &str,
    headers: &HeaderMap,
    name_q: &str,
    dir: &str,
    body: Body,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(s, current, id)?;
    let name = name_q.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::BadRequest("文件名为空".into()));
    }
    dtrans::assert_safe_name(&name).map_err(ApiError::BadRequest)?;
    let total = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| ApiError::BadRequest("缺少 Content-Length，无法流式接收".into()))?;
    if total > UPLOAD_LIMIT_TRANSFER {
        return Err(ApiError::Raw(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "error": format!("文件超过 {} 上限", dtrans::fmt_bytes(UPLOAD_LIMIT_TRANSFER)) }),
        ));
    }
    // 边收边校验长度（TarError 语义由 wrap_file_stream 保留）
    let stream = body.into_data_stream().map(|r| r.map_err(|e| format!("上传中断: {e}")));
    dtrans::put_file_stream(&inst.container_name, dir, &name, total, stream)
        .await
        .map_err(|(code, msg)| ApiError::Raw(StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST), json!({ "error": msg })))?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/import-file?name=
pub async fn import_file(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<Value>> {
    do_upload(&s, &current, &id, &headers, q.get("name").map(|s| s.as_str()).unwrap_or(""), dtrans::TRANSFER_DIR, body).await
}

/// POST /api/apps/{id}/shared-import?name=
pub async fn shared_import(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<Value>> {
    if !dtrans::shared_dir_configured() {
        return Err(ApiError::BadRequest(dtrans::SHARED_NOT_MOUNTED_MSG.into()));
    }
    do_upload(&s, &current, &id, &headers, q.get("name").map(|s| s.as_str()).unwrap_or(""), dtrans::SHARED_PATH, body).await
}

/// POST /api/apps/{id}/collect?name=（一键入库；共享未启用时拒绝）
pub async fn collect(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    if !dtrans::shared_dir_configured() {
        return Err(ApiError::BadRequest("共享库未启用（面板未配置 ZW_SHARED_DIR）".into()));
    }
    let inst = find_accessible(&s, &current, &id)?;
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    dtrans::collect_file_to_shared(&inst.container_name, &name)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true })))
}

fn parse_files(files: Vec<dtrans::TransferFile>) -> Value {
    json!({ "files": files })
}

/// GET /api/apps/{id}/storage（失败优雅返回空列表）
pub async fn storage(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    match dtrans::list_instance_files(&inst.container_name).await {
        Ok(files) => Ok(Json(parse_files(files))),
        Err(_) => Ok(Json(json!({ "files": [] }))),
    }
}

/// 容器内绝对路径 → 相对数据卷根的子路径。数据卷整体挂容器 /config（volume.rs VOL_ROOT），
/// 故 /config/Desktop/x → Desktop/x；非 /config 前缀的路径退化为去前导 / 的原路径。
fn vol_sub(container_path: &str) -> String {
    let s = container_path
        .strip_prefix(crate::volume::VOL_ROOT)
        .unwrap_or_else(|| container_path.trim_start_matches('/'));
    s.trim_matches('/').to_string()
}

/// /shared 的宿主 bind 源（ZW_SHARED_DIR[/created_by] → /shared，见 expected_shared_bind）。
/// 与数据卷无关——此前误拼成「卷挂载点 + /shared」导致共享文件深链指向不存在的路径。
fn shared_host_dir(inst: &AppRecord) -> Option<String> {
    crate::docker_lifecycle::expected_shared_bind(&inst.created_by)
        .and_then(|bind| bind.split_once(':').map(|(h, _)| h.to_string()))
        .filter(|h| h.starts_with('/') && !h.is_empty())
}

/// GET /api/apps/{id}/host-dir（宿主数据目录 + NAS 文件管理深链）
/// 可选 ?name=&scope=desktop|shared：解析到具体文件而非目录，供 Office 等重型文件借 NAS 文件管理/文档应用直接打开编辑。
///
/// 宿主路径口径（此前两处拼错，万能编辑器深链报 not found）：
/// - desktop：数据卷容器内挂 /config，宿主目录 = 卷挂载点（ZW_DATA_ROOT bind 源 / 普通命名卷 Mountpoint），
///   文件子路径 = vol_sub(TRANSFER_DIR)=Desktop——此前误拼 config/Desktop 多一层，宿主上并不存在；
/// - shared：宿主目录 = /shared 的 bind 源。
pub async fn host_dir(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    let scope = q.get("scope").map(|v| v.as_str()).unwrap_or("desktop");
    if scope != "desktop" && scope != "shared" {
        return Err(ApiError::BadRequest("scope 不合法".into()));
    }
    let name = q.get("name").map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    if let Some(n) = &name {
        // 文件名白名单，避免把深链拼成路径穿越
        if n.len() > 255 || n.contains('/') || n.contains('\0') || n == "." || n == ".." {
            return Err(ApiError::BadRequest("文件名不合法".into()));
        }
    }
    // 宿主目录（scope 各自的口径）+ 具体文件子路径
    let dir = match scope {
        // desktop：数据卷挂容器 /config，宿主目录加 vol_sub(TRANSFER_DIR)=Desktop 层（文件实际在卷内 Desktop/ 下）
        "desktop" => {
            let sub = vol_sub(dtrans::TRANSFER_DIR);
            dtrans::app_host_data_dir(&inst.volume_name)
                .await
                .map(|root| if sub.is_empty() { root } else { format!("{root}/{sub}") })
        }
        _ => shared_host_dir(&inst),
    };
    let target = match (&dir, &name) {
        (Some(d), Some(n)) => Some(format!("{d}/{n}")),
        (Some(d), None) => Some(d.clone()),
        _ => None,
    };
    // 外部打开多候选：管理端配置优先，ZW_HOST_FILEAPP_URL 环境变量作为网页深链兜底
    let (target_name, url, smb, win) = match target.as_ref() {
        Some(p) => {
            let cfg = crate::file_open::load();
            let name = p.rsplit('/').next().unwrap_or("");
            let url = crate::file_open::resolve(&cfg.web_template, p, name)
                .or_else(|| dtrans::host_file_app_url(p, &inst.id));
            let smb = crate::file_open::resolve(&cfg.smb_template, p, name);
            let win = crate::file_open::resolve(&cfg.file_template, p, name);
            (Some(name.to_string()), url, smb, win)
        }
        None => (None, None, None, None),
    };
    Ok(Json(json!({
        "path": target,
        "url": url,
        "smb": smb,
        "win": win,
        "name": target_name,
        "dir": dir,
    })))
}

/// GET /api/apps/{id}/shared（全局共享目录列表；未配置/失败优雅返回空）
pub async fn shared_list(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    if !dtrans::shared_dir_configured() {
        return Ok(Json(json!({ "files": [], "enabled": false })));
    }
    match dtrans::list_shared_files(&inst.container_name).await {
        Ok(files) => Ok(Json(json!({ "files": files, "enabled": true }))),
        Err(_) => Ok(Json(json!({ "files": [], "enabled": false }))),
    }
}

/// DELETE /api/apps/{id}/storage?name=
pub async fn storage_delete(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    dtrans::delete_instance_file(&inst.container_name, &name).await.map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true })))
}

/// 下载响应头（octet-stream + RFC 5987 文件名）。
fn download_headers(name: &str, size: Option<u64>) -> Vec<(String, String)> {
    vec![
        ("content-type".into(), "application/octet-stream".into()),
        ("content-disposition".into(), format!("attachment; filename*=UTF-8''{}", dinput::uri_encode(name))),
        (
            "content-length".into(),
            size.map(|s| s.to_string()).unwrap_or_default(),
        ),
    ]
}

/// 内联预览响应头：按扩展名给准确 MIME + Content-Disposition: inline。
/// 背景：下载端点固定 octet-stream + attachment，浏览器内置 PDF 查看器不会渲染 octet-stream
/// 的 blob/iframe（表现为空白或直接下载）；PDF 等内联预览必须走同源 inline 端点。
fn preview_mime(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "txt" | "md" | "csv" | "log" | "json" | "conf" | "ini" | "yaml" | "yml" | "xml" | "srt" | "vtt" => "text/plain; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    }
}

fn inline_headers(name: &str, size: Option<u64>) -> Vec<(String, String)> {
    let mut v = vec![
        ("content-type".into(), preview_mime(name).into()),
        ("content-disposition".into(), format!("inline; filename*=UTF-8''{}", dinput::uri_encode(name))),
        // content-length 由调用方显式提供（流式路径）；整包字节路径交给 hyper 自动写入，
        // 切勿塞空值——空 content-length 头会让 hyper 写响应时断连。
        ("x-content-type-options".into(), "nosniff".into()),
        ("cache-control".into(), "private, max-age=60".into()),
    ];
    if let Some(s) = size {
        v.insert(2, ("content-length".into(), s.to_string()));
    }
    v
}

fn is_inline_preview(q: &HashMap<String, String>) -> bool {
    q.get("inline").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// inline 读取 Office zip 容器文件（docx/xlsx/pptx…）时，把条目名里的 `\`
/// 规范化为 `/`（某些 Windows 打包软件产物；内置编辑器的 zip 读取器会把含
/// `\` 的条目名判为 unsafe path 拒开）。原文件不动，只改传输字节。
/// 调用方须先确认 is_office_zip_name(name) 且大小在缓冲上限内。
async fn office_inline_response(name: &str, dl: dtrans::FileDownload) -> Result<Response, ApiError> {
    let mut stream = dl.stream;
    let mut bytes = Vec::with_capacity(dl.size as usize);
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(c) => bytes.extend_from_slice(&c),
            Err(e) => return Err(ApiError::BadRequest(format!("读取文件失败：{e}"))),
        }
    }
    if let Some(fixed) = crate::zip_fix::normalize_zip_entry_names(&bytes) {
        tracing::info!(name, bytes = bytes.len(), "inline 读取时规范了 Office zip 条目名（\\ → /）");
        bytes = fixed;
    }
    let mut resp = (StatusCode::OK, bytes).into_response();
    for (k, v) in inline_headers(name, None) {
        if let (Ok(hn), Ok(hv)) = (
            axum::http::HeaderName::try_from(k.as_str()),
            axum::http::HeaderValue::try_from(v.as_str()),
        ) {
            resp.headers_mut().insert(hn, hv);
        }
    }
    Ok(resp)
}

fn stream_response(stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, String>> + Send>>) -> Response {
    let mapped = stream.map(|r| r.map_err(|e| {
        tracing::info!(error = %e, "下载流中断");
        std::io::Error::new(std::io::ErrorKind::Other, e)
    }));
    Body::from_stream(mapped).into_response()
}

/// 组装流式响应头（inline 预览或附件下载）。
fn stream_headers_response(name: &str, dl: dtrans::FileDownload, inline: bool) -> Response {
    let mut resp = stream_response(dl.stream);
    let headers = if inline { inline_headers(name, Some(dl.size)) } else { download_headers(name, Some(dl.size)) };
    for (k, v) in headers {
        if let (Ok(hn), Ok(hv)) = (
            axum::http::HeaderName::try_from(k.as_str()),
            axum::http::HeaderValue::try_from(v.as_str()),
        ) {
            resp.headers_mut().insert(hn, hv);
        }
    }
    resp
}

/// GET /api/apps/{id}/export-file?name=[&inline=1]
pub async fn export_file(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> Result<Response, ApiError> {
    let inst = find_accessible(&s, &current, &id)?;
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    let inline = is_inline_preview(&q);
    if inline && crate::zip_fix::is_office_zip_name(&name) {
        let dl = dtrans::download_from_instance(&inst.container_name, &name).await.map_err(ApiError::BadRequest)?;
        if dl.size <= dtrans::EDIT_SAVE_LIMIT {
            return Ok(office_inline_response(&name, dl).await?);
        }
        // 超缓冲上限（罕见）：退回原流式路径
        return Ok(stream_headers_response(&name, dl, true));
    }
    let dl = dtrans::download_from_instance(&inst.container_name, &name).await.map_err(ApiError::BadRequest)?;
    Ok(stream_headers_response(&name, dl, inline))
}

/// GET /api/apps/{id}/shared-file?name=[&inline=1]
pub async fn shared_file(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> Result<Response, ApiError> {
    let inst = find_accessible(&s, &current, &id)?;
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    let inline = is_inline_preview(&q);
    if inline && crate::zip_fix::is_office_zip_name(&name) {
        let dl = dtrans::download_shared_file(&inst.container_name, &name).await.map_err(ApiError::BadRequest)?;
        if dl.size <= dtrans::EDIT_SAVE_LIMIT {
            return Ok(office_inline_response(&name, dl).await?);
        }
        return Ok(stream_headers_response(&name, dl, true));
    }
    let dl = dtrans::download_shared_file(&inst.container_name, &name).await.map_err(ApiError::BadRequest)?;
    Ok(stream_headers_response(&name, dl, inline))
}

/// DELETE /api/apps/{id}/shared-file?name=
pub async fn shared_file_delete(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    dtrans::delete_shared_file(&inst.container_name, &name).await.map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------- 在线编辑：安全保存 + 冲突指纹 + 历史版本 ----------
async fn do_save_file(
    s: &AppState,
    current: &CurrentUser,
    id: &str,
    q: &HashMap<String, String>,
    scope: &str,
    headers: &HeaderMap,
    body: Body,
) -> Result<Json<Value>, ApiError> {
    let inst = find_accessible(s, current, id)?;
    if scope == "shared" {
        dtrans::ensure_shared_mounted(&inst.container_name).await.map_err(ApiError::BadRequest)?;
    }
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    if name.is_empty() {
        return Err(ApiError::BadRequest("文件名为空".into()));
    }
    let total = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| ApiError::BadRequest("缺少 Content-Length，无法流式接收".into()))?;
    if total > dtrans::EDIT_SAVE_LIMIT {
        return Err(ApiError::Raw(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "error": format!("在线编辑保存超过 {} 上限，请下载后编辑", dtrans::fmt_bytes(dtrans::EDIT_SAVE_LIMIT)) }),
        ));
    }
    let expect = match (q.get("expect_mtime"), q.get("expect_size")) {
        (Some(mtime), Some(size)) => Some(dtrans::FileFingerprint {
            mtime: mtime.parse().map_err(|_| ApiError::BadRequest("expect_mtime 不合法".into()))?,
            size: size.parse().map_err(|_| ApiError::BadRequest("expect_size 不合法".into()))?,
        }),
        _ => None,
    };
    let stream = body.into_data_stream().map(|r| r.map_err(|e| format!("上传中断: {e}")));
    match dtrans::save_file_stream(&inst.container_name, scope, &name, expect, total, stream).await {
        Ok(()) => Ok(Json(json!({
            "ok": true,
            "fingerprint": dtrans::file_fingerprint(&inst.container_name, scope, &name).await,
        }))),
        Err(dtrans::SaveError::Conflict(cur)) => Err(ApiError::Raw(
            StatusCode::CONFLICT,
            json!({ "error": "文件已被其他端修改，请重新加载或选择强制覆盖", "current": cur }),
        )),
        Err(dtrans::SaveError::BadRequest(msg)) => Err(ApiError::BadRequest(msg)),
        Err(dtrans::SaveError::Http(code, msg)) => Err(ApiError::Raw(
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
            json!({ "error": msg }),
        )),
    }
}

/// POST /api/apps/{id}/save-file?name=&expect_mtime=&expect_size=
pub async fn save_file(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>, ApiError> {
    do_save_file(&s, &current, &id, &q, "desktop", &headers, body).await
}

/// POST /api/apps/{id}/save-shared-file?name=&expect_mtime=&expect_size=
pub async fn save_shared_file(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<Value>, ApiError> {
    do_save_file(&s, &current, &id, &q, "shared", &headers, body).await
}

fn backup_query(q: &HashMap<String, String>) -> Result<(String, String, i64), ApiError> {
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    let scope = q.get("scope").map(|s| s.as_str()).unwrap_or("desktop").to_string();
    let ts = q
        .get("ts")
        .and_then(|v| v.parse::<i64>().ok())
        .ok_or_else(|| ApiError::BadRequest("ts 不合法".into()))?;
    dtrans::scope_dir(&scope).map_err(ApiError::BadRequest)?;
    Ok((name, scope, ts))
}

/// GET /api/apps/{id}/edit-backups?name=&scope=desktop|shared
pub async fn edit_backups_list(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    let scope = q.get("scope").map(|s| s.as_str()).unwrap_or("desktop");
    let backups = dtrans::list_edit_backups(&inst.container_name, scope, &name)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "backups": backups })))
}

/// GET /api/apps/{id}/edit-backup-file?name=&scope=&ts=
pub async fn edit_backup_file(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> Result<Response, ApiError> {
    let inst = find_accessible(&s, &current, &id)?;
    let (name, scope, ts) = backup_query(&q)?;
    let dl = dtrans::download_edit_backup(&inst.container_name, &scope, &name, ts)
        .await
        .map_err(ApiError::BadRequest)?;
    let mut resp = stream_response(dl.stream);
    let dl_name = format!("{name}.bak-{ts}");
    for (k, v) in download_headers(&dl_name, Some(dl.size)) {
        resp.headers_mut().insert(
            axum::http::HeaderName::try_from(k.as_str()).unwrap(),
            axum::http::HeaderValue::try_from(v).unwrap(),
        );
    }
    Ok(resp)
}

/// POST /api/apps/{id}/edit-backups/restore?name=&scope=&ts=
pub async fn edit_backups_restore(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    let (name, scope, ts) = backup_query(&q)?;
    match dtrans::restore_edit_backup(&inst.container_name, &scope, &name, ts).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(dtrans::SaveError::BadRequest(msg)) => Err(ApiError::BadRequest(msg)),
        Err(dtrans::SaveError::Http(code, msg)) => Err(ApiError::Raw(
            StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
            json!({ "error": msg }),
        )),
        Err(dtrans::SaveError::Conflict(_)) => Err(ApiError::BadRequest("恢复时发生版本冲突".into())),
    }
}

/// DELETE /api/apps/{id}/edit-backup-file?name=&scope=&ts=
pub async fn edit_backup_file_delete(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_accessible(&s, &current, &id)?;
    let (name, scope, ts) = backup_query(&q)?;
    dtrans::delete_edit_backup(&inst.container_name, &scope, &name, ts)
        .await
        .map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true })))
}

/// GET /api/apps/{id}/export-all（全部桌面文件 tar.gz 流式打包）
pub async fn export_all(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let inst = find_accessible(&s, &current, &id)?;
    let dl = dtrans::download_all_from_instance(&inst.container_name).await.map_err(ApiError::BadRequest)?;
    let stamp = chrono::Utc::now().format("%Y-%m-%d");
    let mut resp = stream_response(dl.stream);
    let headers = [
        ("content-type".to_string(), "application/gzip".to_string()),
        ("content-disposition".to_string(), format!("attachment; filename*=UTF-8''{}", dinput::uri_encode(&format!("zhiwei-files-{stamp}.tar.gz")))),
    ];
    for (k, v) in headers {
        resp.headers_mut().insert(
            axum::http::HeaderName::try_from(k.as_str()).unwrap(),
            axum::http::HeaderValue::try_from(v).unwrap(),
        );
    }
    Ok(resp)
}

// ---------- pilot 控制锁 ----------
fn viewer_of(headers: &HeaderMap, q: &HashMap<String, String>) -> Option<String> {
    pilot::viewer_from(headers, q)
}

/// POST /api/apps/{id}/pilot/beat {kind}
pub async fn pilot_beat(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let kind = body.get("kind").and_then(|v| v.as_str()).unwrap_or("mouse");
    let kind = if kind == "key" { "key" } else { "mouse" };
    match pilot::beat(&user.id, &user.username, &id, viewer_of(&headers, &q).as_deref(), kind) {
        Ok(v) => Ok(Json(v)),
        Err((code, v)) => Err(ApiError::Raw(StatusCode::from_u16(code).unwrap_or(StatusCode::CONFLICT), v)),
    }
}

/// GET /api/apps/{id}/pilot（前端对齐调用兼容双斜杠路径 /api/apps/{id}//pilot）
pub async fn pilot_get(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    Ok(Json(pilot::pilot_view(&user.id, &id, viewer_of(&headers, &q).as_deref())))
}

/// GET /api/apps/{id}/pilot/viewers —— 桌面 viewer 列表（多端抢占交互优化）。
/// 返回 current（正在显示桌面者，无则 null）与 frozen（被顶替后页面仍开着的列表）。
/// 新页面打开桌面之前先调这里：有 current 且不是自己 → 弹窗列出由用户决定是否接管，而不是静默踢人。
pub async fn pilot_viewers(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let cur = crate::remote_viewers::describe(&id).map(|v| {
        serde_json::json!({ "id": v.id, "label": v.label, "username": v.username, "sinceMs": v.since_ms })
    });
    let frozen: Vec<Value> = crate::remote_viewers::frozen(&id)
        .into_iter()
        .map(|v| serde_json::json!({ "id": v.id, "label": v.label, "sinceMs": v.since_ms }))
        .collect();
    Ok(Json(serde_json::json!({ "current": cur, "frozen": frozen })))
}

/// POST /api/apps/{id}/pilot/viewers/leave —— 页面离开/关闭时主动释放 viewer（pagehide 用 keepalive 发送）。
/// 清掉 current 与本页的 superseded 记录，避免外部链接反复进出后提示「有多个窗口打开」。
pub async fn pilot_viewer_leave(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    if let Some(v) = viewer_of(&headers, &q) {
        crate::remote_viewers::leave(&id, &v);
        crate::pilot::forget_superseded(&id, &v);
    }
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/pilot/viewers/heartbeat —— 活跃页面每 15s 心跳一次，刷新 current 的 last_seen。
/// 部分内嵌 webview（飞牛 App 等）关闭页面不触发 pagehide，靠心跳停止 + 45s 超时在 describe/has_viewer
/// 读取时自动清理 stale current，根治「多次打开关闭面板后提示该桌面正在其他窗口显示」。
pub async fn pilot_viewer_heartbeat(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    if let Some(v) = viewer_of(&headers, &q) {
        crate::remote_viewers::heartbeat(&id, &v);
    }
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/pilot/grab（强夺）
pub async fn pilot_grab(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    match pilot::grab(&user.id, &user.username, &id, viewer_of(&headers, &q).as_deref()) {
        Ok(v) => Ok(Json(v)),
        Err((code, v)) => Err(ApiError::Raw(StatusCode::from_u16(code).unwrap_or(StatusCode::CONFLICT), v)),
    }
}

// ---------- 输入域（全部要求控制锁） ----------

/// POST /api/apps/{id}/send-keys {text}
pub async fn send_keys(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let text = body.get("text").and_then(|v| v.as_str()).unwrap_or("");
    if text.is_empty() || text.len() > 500 {
        return Err(ApiError::BadRequest("文字为空或过长".into()));
    }
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&user.id, &user.username, &id, viewer.as_deref()) {
        return Err(busy_err(busy));
    }
    pilot::touch_key_at(&id);
    dinput::type_in_instance(&inst, text).await.map_err(|e| ApiError::Internal(e))?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/ticket {key}
pub async fn ticket(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let key = body.get("key").and_then(|v| v.as_str()).unwrap_or("");
    if key.is_empty() {
        return Err(ApiError::BadRequest("按键名为空".into()));
    }
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&user.id, &user.username, &id, viewer.as_deref()) {
        return Err(busy_err(busy));
    }
    crate::journal::append_instance(&inst.id, &format!("[key-act] 注入 {key}（远程键盘·用户操作）"));
    dinput::key_in_instance(&inst, key).await.map_err(ApiError::Internal)?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/push-text {text}（粘贴通道，上限 20 万字符 / 2MiB 体）
pub async fn push_text(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let text = body.get("text").and_then(|v| v.as_str()).unwrap_or("");
    if text.is_empty() || text.len() > 200_000 {
        return Err(ApiError::BadRequest("文字为空或过长".into()));
    }
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&user.id, &user.username, &id, viewer.as_deref()) {
        return Err(busy_err(busy));
    }
    dinput::paste_text_in_instance(&inst, text).await.map_err(ApiError::Internal)?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/apps/{id}/push-image?type=image/png（本地图粘贴；旧镜像大 PNG → 413 png_too_big）
pub async fn push_image(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    body: Body,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&user.id, &user.username, &id, viewer.as_deref()) {
        return Err(busy_err(busy));
    }
    let mime = q.get("type").map(|s| s.to_lowercase()).unwrap_or_default();
    let is_png = mime == "image/png";
    let large_ok = is_png && dinput::instance_accepts_large_png(&inst.container_name).await;
    // PNG 上限 1MB（旧镜像会卡死）；其他类型 64MiB
    let limit: usize = if is_png && !large_ok { dinput::PASTE_IMAGE_PNG_MAX } else { 64 * 1024 * 1024 };
    // 整体入内存（有硬上限，对齐 readBody）
    let mut content: Vec<u8> = Vec::new();
    let mut stream = std::pin::pin!(body.into_data_stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| ApiError::BadRequest(format!("读取图片失败: {e}")))?;
        if content.len() + chunk.len() > limit {
            if is_png && !large_ok {
                return Err(ApiError::Raw(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({ "error": dinput::PASTE_IMAGE_PNG_TOO_BIG, "code": "png_too_big" }),
                ));
            }
            return Err(ApiError::Raw(StatusCode::PAYLOAD_TOO_LARGE, json!({ "error": "图片过大" })));
        }
        content.extend_from_slice(&chunk);
    }
    if content.is_empty() {
        return Err(ApiError::BadRequest("空图片".into()));
    }
    match dinput::paste_image_in_instance(&inst, &mime, &content, large_ok).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(e) if e.starts_with("PNG_TOO_BIG:") => Err(ApiError::Raw(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({ "error": dinput::PASTE_IMAGE_PNG_TOO_BIG, "code": "png_too_big" }),
        )),
        Err(e) if e.contains("容器剪贴板没有响应") => Err(ApiError::Raw(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "error": e, "code": "clipboard_stuck" }),
        )),
        Err(e) => Err(ApiError::BadRequest(e)),
    }
}

/// GET /api/apps/{id}/share-image（反向读剪贴板图片；只读不锁）
pub async fn share_image(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let inst = find_accessible(&s, &current, &id)?;
    match dinput::read_clipboard_image(&inst).await {
        Ok(png) => Ok((
            [
                ("content-type", "image/png"),
                ("cache-control", "no-store"),
            ],
            png,
        )
            .into_response()),
        Err(e) if e.contains("没有图片") => Err(ApiError::Raw(StatusCode::UNPROCESSABLE_ENTITY, json!({ "error": e }))),
        Err(e) => Err(ApiError::Internal(e)),
    }
}

/// POST /api/apps/{id}/push-path {names | name, autoPaste, dir}
pub async fn push_path(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    let mut names: Vec<String> = body
        .get("names")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if names.is_empty() {
        if let Some(n) = body.get("name").and_then(|v| v.as_str()) {
            names.push(n.to_string());
        }
    }
    if names.is_empty() {
        return Err(ApiError::BadRequest("文件名无效".into()));
    }
    let auto_paste = body.get("autoPaste").and_then(|v| v.as_bool()).unwrap_or(false);
    let shared_dir = body.get("dir").and_then(|v| v.as_str()) == Some("shared");
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&user.id, &user.username, &id, viewer.as_deref()) {
        return Err(busy_err(busy));
    }
    let files = if shared_dir {
        dtrans::list_shared_files(&inst.container_name).await
    } else {
        dtrans::list_instance_files(&inst.container_name).await
    }
    .map_err(ApiError::BadRequest)?;
    let present: std::collections::HashSet<&str> = files.iter().map(|f| f.name.as_str()).collect();
    let valid: Vec<String> = names.into_iter().filter(|n| present.contains(n.as_str())).collect();
    if valid.is_empty() {
        return Err(ApiError::NotFound(if shared_dir { "文件不在共享目录" } else { "文件不在桌面中转目录" }.into()));
    }
    let dir = if shared_dir { dtrans::SHARED_PATH } else { dtrans::TRANSFER_DIR };
    if auto_paste {
        let r = dinput::send_files_to_instance(&inst, &valid, app_type_of(&inst).as_str(), dir)
            .await
            .map_err(ApiError::Internal)?;
        return Ok(Json(json!({ "ok": true, "autoPasted": r.0, "activeClass": r.1, "names": valid })));
    }
    dinput::paste_file_path_in_instance(&inst, &valid, dir).await.map_err(ApiError::Internal)?;
    Ok(Json(json!({ "ok": true, "autoPasted": false, "names": valid })))
}

/// POST /api/apps/{id}/wb-insert {names, dir}（仅 workbuddy 应用）
/// 通过容器内 CDP（9223）把文件挂到 WorkBuddy 聊天输入区的 <input type=file> 并派发 change，
/// 等价于用户点附件按钮选文件——WorkBuddy 容器内无 xclip/xsel，剪贴板方案不可用。
/// 文件名先与目录清单比对防路径穿越，路径只经 docker exec stdin 送入 guest 脚本。
pub async fn wb_insert(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<([(axum::http::header::HeaderName, &'static str); 1], Json<Value>)> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    if inst.kind() != "workbuddy" {
        return Err(ApiError::BadRequest("一键插入仅适用于 WorkBuddy 应用".into()));
    }
    let names: Vec<String> = body
        .get("names")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    if names.is_empty() {
        return Err(ApiError::BadRequest("文件名无效".into()));
    }
    if names.len() > 10 {
        return Err(ApiError::BadRequest("一次最多插入 10 个文件".into()));
    }
    let shared_dir = body.get("dir").and_then(|v| v.as_str()) == Some("shared");
    let files = if shared_dir {
        dtrans::list_shared_files(&inst.container_name).await
    } else {
        dtrans::list_instance_files(&inst.container_name).await
    }
    .map_err(ApiError::BadRequest)?;
    let present: std::collections::HashSet<&str> = files.iter().map(|f| f.name.as_str()).collect();
    let valid: Vec<String> = names.into_iter().filter(|n| present.contains(n.as_str())).collect();
    if valid.is_empty() {
        return Err(ApiError::NotFound(if shared_dir { "文件不在共享目录" } else { "文件不在桌面中转目录" }.into()));
    }
    let dir = if shared_dir { dtrans::SHARED_PATH } else { dtrans::TRANSFER_DIR };
    let paths: Vec<String> = valid.iter().map(|n| format!("{dir}/{n}")).collect();
    let payload = json!({ "paths": paths, "port": 9223 }).to_string();
    let out = crate::docker_shared::exec_capture_stdin(
        &inst.container_name,
        &["python3", "/zw/zw-wb-insert.py"],
        "abc",
        payload.into_bytes(),
    )
    .await
    .map_err(|e| ApiError::BadRequest(format!("插入文件失败：{e}")))?;
    let result: Value = serde_json::from_str(out.trim())
        .unwrap_or_else(|_| json!({ "ok": false, "detail": "插入脚本返回格式异常" }));
    if result.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let detail = result.get("detail").and_then(|v| v.as_str()).unwrap_or("插入文件失败").to_string();
        return Err(ApiError::BadRequest(detail));
    }
    Ok((crate::routes_github::no_store(), Json(result)))
}

/// POST /api/apps/{id}/open-url {url}（仅 chromium 应用）
pub async fn open_url(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(q): Q,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, &id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))?;
    if inst.kind() != "chromium" {
        return Err(ApiError::BadRequest("请选择浏览器（Chromium）应用".into()));
    }
    let url = body.get("url").and_then(|v| v.as_str()).unwrap_or("");
    if url.trim().is_empty() {
        return Err(ApiError::BadRequest("链接为空".into()));
    }
    let viewer = viewer_of(&headers, &q);
    if let Some(busy) = pilot::take_desktop_control(&user.id, &user.username, &id, viewer.as_deref()) {
        return Err(busy_err(busy));
    }
    let cls = dinput::open_url_in_instance(&inst, url.trim()).await.map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true, "class": cls })))
}

// ---------- 剪贴板历史（shares/history） ----------
fn find_app_exists(s: &AppState, current: &CurrentUser, id: &str) -> Result<(), ApiError> {
    let user = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&user, id) {
        return Err(ApiError::Forbidden("无权访问该应用".into()));
    }
    if s.apps.find(id).is_none() {
        return Err(ApiError::NotFound("应用不存在".into()));
    }
    Ok(())
}

/// GET /api/apps/{id}/shares/history
pub async fn shares_history_list(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    find_app_exists(&s, &current, &id)?;
    Ok(Json(json!({
        "items": clip::list_entries(),
        "maxItems": clip::MAX_HISTORY_ITEMS,
        "inlineLimit": clip::MEMORY_INLINE_LIMIT,
    })))
}

/// POST /api/apps/{id}/shares/history {text}
pub async fn shares_history_add(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    find_app_exists(&s, &current, &id)?;
    let text = body.get("text").and_then(|v| v.as_str()).unwrap_or("");
    // AI 辅助的文本经剪贴板同步回来会被上报；发送时已登记，命中即跳过
    if clip::is_synthetic_send(&id, text) {
        return Ok(Json(json!({ "ok": true, "skipped": true })));
    }
    let item = clip::add_entry(text).map_err(ApiError::BadRequest)?;
    Ok(Json(json!({ "ok": true, "item": item })))
}

/// GET /api/apps/{id}/shares/history/{key}（大内容按需读盘）
pub async fn shares_history_get(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    find_app_exists(&s, &current, &id)?;
    match clip::get_entry(&key) {
        Some(text) => Ok(Json(json!({ "text": text }))),
        None => Err(ApiError::NotFound("记录不存在或已被清理".into())),
    }
}

/// DELETE /api/apps/{id}/shares/history/{key}
pub async fn shares_history_delete(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    find_app_exists(&s, &current, &id)?;
    if !clip::delete_entry(&key) {
        return Err(ApiError::NotFound("记录不存在".into()));
    }
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /api/apps/{id}/shares/history（清空）
pub async fn shares_history_clear(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    find_app_exists(&s, &current, &id)?;
    clip::clear_entries();
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_headers_give_pdf_real_mime_and_inline_disposition() {
        assert_eq!(preview_mime("报告.PDF"), "application/pdf");
        assert_eq!(preview_mime("a.docx"), "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
        assert_eq!(preview_mime("a.xlsx"), "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet");
        assert_eq!(preview_mime("a.pptx"), "application/vnd.openxmlformats-officedocument.presentationml.presentation");
        assert_eq!(preview_mime("unknown.bin"), "application/octet-stream");
        let h = inline_headers("季度报告.pdf", Some(1024));
        assert_eq!(h[0], ("content-type".into(), "application/pdf".into()));
        assert!(h[1].1.starts_with("inline; filename*=UTF-8''"));
        assert_eq!(h[2], ("content-length".into(), "1024".into()));
        let d = download_headers("季度报告.pdf", Some(1024));
        assert_eq!(d[0].1, "application/octet-stream");
        assert!(d[1].1.starts_with("attachment;"));
    }

    #[test]
    fn inline_flag_parsing() {
        let q1 = HashMap::from([("inline".into(), "1".into())]);
        assert!(is_inline_preview(&q1));
        let q2 = HashMap::from([("inline".into(), "true".into())]);
        assert!(is_inline_preview(&q2));
        let q3 = HashMap::from([("name".into(), "a.pdf".into())]);
        assert!(!is_inline_preview(&q3));
        let q4: Q = Query(HashMap::from([("inline".into(), "1".into())]));
        assert!(is_inline_preview(&q4));
    }

    #[test]
    fn vol_sub_strips_config_prefix_not_keeps_extra_level() {
        // 数据卷挂容器 /config：TRANSFER_DIR=/config/Desktop → 宿主子路径 Desktop（此前误拼 config/Desktop）
        assert_eq!(vol_sub(dtrans::TRANSFER_DIR), "Desktop");
        assert_eq!(vol_sub("/config/Desktop/a b/金保信.docx"), "Desktop/a b/金保信.docx");
        assert_eq!(vol_sub("/config"), "");
        // 非 /config 前缀：退化为去前导 /
        assert_eq!(vol_sub("/other/x.txt"), "other/x.txt");
    }

    #[test]
    fn shared_host_dir_uses_bind_source_not_volume_mountpoint() {
        let _g = crate::docker_shared::SHARED_CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let inst = AppRecord {
            id: "seed-app".into(),
            name: "微信".into(),
            app_type: None,
            icon: None,
            container_name: "zhiwei-app-seed-app".into(),
            volume_name: "zhiwei-data-seed-app".into(),
            kasm_user: "u1234".into(),
            kasm_password: "deadbeef".into(),
            created_at: "2026-01-01T00:00:00.000Z".into(),
            created_by: "user1".into(),
            custom_launch: None,
            mem_soft_limit_mb: None,
            mem_hard_limit_mb: None,
            night_restart: None,
            create_error: None,
            create_error_hint: None,
            create_error_at: None,
            image_tag: None,
            idle_sleep: None,
        };
        // 保存现场，测完恢复（共享配置是全局态，不动 env，只动内存覆盖）
        let saved = crate::docker_shared::shared_cfg_override();
        // 共享未配置（覆盖清空 + env 清空）→ 无 /shared bind → None（前端优雅降级，不出现死链）
        std::env::remove_var("ZW_SHARED_DIR");
        crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg { dir: None, isolation: None, ro: None });
        assert_eq!(shared_host_dir(&inst), None);
        // 配置共享目录 + 按用户隔离 → bind 源 {dir}/{created_by}（=容器 /shared 的宿主路径）
        let dir = std::env::temp_dir().join(format!("zw-test-shared-host-{}", std::process::id()));
        crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg {
            dir: Some(dir.to_str().unwrap().into()),
            isolation: Some("user".into()),
            ro: None,
        });
        let got = shared_host_dir(&inst);
        match saved {
            Some(c) => crate::docker_shared::set_shared_override(c),
            None => crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg { dir: None, isolation: None, ro: None }),
        }
        assert_eq!(got, Some(format!("{}/user1", dir.to_str().unwrap())));
    }
}
