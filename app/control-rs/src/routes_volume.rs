//! 数据卷管理路由（切流补齐，对齐 Node `http/routes/admin-ops.ts` 数据卷段）：
//!   GET    /api/admin/apps/{id}/volume?path=             —— 列目录
//!   POST   /api/admin/apps/{id}/volume/mkdir             —— 新建目录
//!   POST   /api/admin/apps/{id}/volume/move              —— 改名/移动
//!   DELETE /api/admin/apps/{id}/volume?path=             —— 删除
//!   GET    /api/admin/apps/{id}/volume/download?path=    —— 下载单文件
//!   POST   /api/admin/apps/{id}/volume/upload?path=&name=—— 上传单文件（流式）
//!   GET    /api/admin/apps/{id}/volume/backup            —— 整卷备份 tar.gz
//!   POST   /api/admin/apps/{id}/volume/extract?path=     —— 上传并解压（后台 job）
//!   POST   /api/admin/apps/{id}/volume/restore           —— 整卷恢复（后台 job）
//!   GET    /api/admin/apps/{id}/volume/jobs/{job}        —— job 状态轮询
use crate::auth::AdminUser;
use crate::docker_transfer::FileDownload;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::volume;
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::Response,
    Json,
};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const UPLOAD_LIMIT_VOL_FILE: u64 = 20 * 1024 * 1024 * 1024; // 20 GiB
const UPLOAD_LIMIT_ARCHIVE: u64 = 100 * 1024 * 1024 * 1024; // 100 GiB

type Q = Query<HashMap<String, String>>;

#[derive(Debug, Deserialize)]
pub struct IdParam {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct MkdirBody {
    #[serde(default)]
    path: String,
}

#[derive(Debug, Deserialize)]
pub struct MoveBody {
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
}

fn find_app(s: &AppState, id: &str) -> ApiResult<crate::apps::AppRecord> {
    s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))
}

fn err_400(msg: String) -> ApiError {
    ApiError::Raw(StatusCode::BAD_REQUEST, json!({ "error": msg }))
}

/// 容器运行状态：None = 不存在，Some(true/false) = 运行/停止。
async fn instance_runtime(container: &str) -> Option<bool> {
    crate::docker_shared::inspect_container(container)
        .await
        .map(|s| s.state.as_ref().and_then(|st| st.running) == Some(true))
}

/// FileDownload → HTTP 响应（content-type / content-length / content-disposition）。
fn stream_response(dl: FileDownload, fname: Option<&str>, content_type: &str) -> ApiResult<Response> {
    use axum::http::header;
    let mut resp = Response::builder()
        .header(header::CONTENT_TYPE, content_type)
        .status(StatusCode::OK);
    if dl.size > 0 {
        resp = resp.header(header::CONTENT_LENGTH, dl.size.to_string());
    }
    if let Some(name) = fname {
        let encoded: String = url_enc(name);
        resp = resp.header(header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{encoded}"));
    }
    let body = Body::from_stream(dl.stream.map(|r| r.map_err(|e| std::io::Error::other(e))));
    resp.body(body).map_err(|e| ApiError::Internal(format!("响应构建失败：{e}")))
}

fn url_enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// ---------- 后台 job（对齐 volJobs / volBusy / startVolJob） ----------
#[derive(Debug, Clone, serde::Serialize)]
struct VolJob {
    id: String,
    #[serde(skip)]
    inst_id: String,
    kind: String,
    state: String, // running | done | error
    stage: String,
    error: Option<String>,
    #[serde(skip)]
    ended_at: Option<i64>,
}

static VOL_JOBS: std::sync::OnceLock<Mutex<HashMap<String, VolJob>>> = std::sync::OnceLock::new();
static VOL_BUSY: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();

fn vol_jobs() -> &'static Mutex<HashMap<String, VolJob>> {
    VOL_JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn vol_busy() -> &'static Mutex<std::collections::HashSet<String>> {
    VOL_BUSY.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn start_vol_job(inst_id: &str, kind: &str, work: impl std::future::Future<Output = Result<(), String>> + Send + 'static) -> String {
    let job_id = uuid::Uuid::new_v4().to_string();
    let job = VolJob {
        id: job_id.clone(),
        inst_id: inst_id.to_string(),
        kind: kind.to_string(),
        state: "running".into(),
        stage: "校验压缩包".into(),
        error: None,
        ended_at: None,
    };
    {
        let mut jobs = vol_jobs().lock().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        jobs.retain(|_, j| j.ended_at.map(|e| now - e <= 60 * 60 * 1000).unwrap_or(true));
        jobs.insert(job_id.clone(), job);
    }
    let job_id2 = job_id.clone();
    let inst_id = inst_id.to_string();
    tokio::spawn(async move {
        let result = work.await;
        {
            let mut jobs = vol_jobs().lock().unwrap();
            if let Some(j) = jobs.get_mut(&job_id2) {
                match result {
                    Ok(()) => j.state = "done".into(),
                    Err(e) => {
                        j.state = "error".into();
                        j.error = Some(e);
                    }
                }
                j.ended_at = Some(chrono::Utc::now().timestamp_millis());
            }
        }
        vol_busy().lock().unwrap().remove(&inst_id);
    });
    job_id
}

/// 占位 app（对齐 receiveVolArchive 的 volBusy 语义）：busy → 409。
fn claim_archive_busy(inst_id: &str) -> ApiResult<()> {
    let mut busy = vol_busy().lock().unwrap();
    if busy.contains(inst_id) {
        return Err(ApiError::Raw(StatusCode::CONFLICT, json!({ "error": "该应用还有一个解压 / 恢复在进行，请等它完成再试" })));
    }
    busy.insert(inst_id.to_string());
    Ok(())
}

/// 把原始请求体 spool 到面板数据目录 .upload-tmp（对齐 upload-stage.stageUpload）。
/// 返回 (path, size)；失败时归还 busy 占位。
async fn spool_upload(inst_id: &str, headers: &HeaderMap, body: Body) -> ApiResult<(std::path::PathBuf, u64)> {
    let expected = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(exp) = expected {
        if exp > UPLOAD_LIMIT_ARCHIVE {
            vol_busy().lock().unwrap().remove(inst_id);
            return Err(ApiError::Raw(StatusCode::PAYLOAD_TOO_LARGE, json!({ "error": "压缩包超过 100 GB 上限" })));
        }
    }
    let data_dir = crate::config::Config::from_env().data_dir;
    let spool_dir = data_dir.join(".upload-tmp");
    if let Err(e) = std::fs::create_dir_all(&spool_dir) {
        vol_busy().lock().unwrap().remove(inst_id);
        return Err(ApiError::Internal(format!("创建暂存目录失败：{e}")));
    }
    let path = spool_dir.join(format!("{}-{}", chrono::Utc::now().timestamp_millis(), crate::apps::random_hex(6)));
    let mut out = match std::fs::File::create(&path) {
        Ok(f) => f,
        Err(e) => {
            vol_busy().lock().unwrap().remove(inst_id);
            return Err(ApiError::Internal(format!("创建暂存文件失败：{e}")));
        }
    };
    use futures_util::StreamExt;
    use std::io::Write;
    let mut stream = body.into_data_stream();
    let mut size: u64 = 0;
    let mut first_err: Option<String> = None;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(b) => {
                if let Err(e) = out.write_all(&b) {
                    first_err = Some(format!("写入暂存失败：{e}"));
                    break;
                }
                size += b.len() as u64;
            }
            Err(e) => {
                first_err = Some(format!("上传中断：{e}"));
                break;
            }
        }
    }
    drop(out);
    if let Some(e) = first_err {
        let _ = std::fs::remove_file(&path);
        vol_busy().lock().unwrap().remove(inst_id);
        return Err(ApiError::Raw(StatusCode::BAD_REQUEST, json!({ "error": e })));
    }
    Ok((path, size))
}

/// GET /api/admin/apps/{id}/volume
pub async fn volume_list(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    let path = q.get("path").map(|s| s.as_str()).unwrap_or("");
    let (rel, entries) = volume::list_volume(&inst.container_name, path).await.map_err(err_400)?;
    Ok(Json(json!({ "path": rel, "entries": entries })))
}

/// POST /api/admin/apps/{id}/volume/mkdir
pub async fn volume_mkdir(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Json(body): Json<MkdirBody>,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    volume::vol_mkdir(&inst.container_name, &body.path).await.map_err(err_400)?;
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/admin/apps/{id}/volume/move
pub async fn volume_move(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Json(body): Json<MoveBody>,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    volume::vol_move(&inst.container_name, &body.from, &body.to).await.map_err(err_400)?;
    Ok(Json(json!({ "ok": true })))
}

/// DELETE /api/admin/apps/{id}/volume
pub async fn volume_delete(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Query(q): Q,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    let path = q.get("path").map(|s| s.as_str()).unwrap_or("");
    volume::vol_delete(&inst.container_name, path).await.map_err(err_400)?;
    Ok(Json(json!({ "ok": true })))
}

/// GET /api/admin/apps/{id}/volume/download
pub async fn volume_download(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Query(q): Q,
) -> ApiResult<Response> {
    let inst = find_app(&s, &id)?;
    let path = q.get("path").map(|s| s.as_str()).unwrap_or("");
    let name = path.split('/').filter(|x| !x.is_empty()).next_back().unwrap_or("file").to_string();
    let dl = volume::vol_download_file(&inst.container_name, path).await.map_err(err_400)?;
    stream_response(dl, Some(&name), "application/octet-stream")
}

/// POST /api/admin/apps/{id}/volume/upload
pub async fn volume_upload(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Query(q): Q,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    let path = q.get("path").map(|s| s.as_str()).unwrap_or("");
    let name = q.get("name").map(|s| s.trim().to_string()).unwrap_or_default();
    if name.is_empty() {
        return Err(ApiError::BadRequest("文件名为空".into()));
    }
    let total = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| ApiError::BadRequest("缺少 Content-Length，无法流式接收".into()))?;
    if total > UPLOAD_LIMIT_VOL_FILE {
        return Err(ApiError::Raw(StatusCode::PAYLOAD_TOO_LARGE, json!({ "error": "文件超过 20 GB 上限" })));
    }
    let stream = body.into_data_stream().map(|r| r.map_err(|e| format!("上传中断: {e}")));
    volume::vol_upload_file(&inst.container_name, path, &name, total, stream)
        .await
        .map_err(|(code, msg)| ApiError::Raw(StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST), json!({ "error": msg })))?;
    Ok(Json(json!({ "ok": true })))
}

/// GET /api/admin/apps/{id}/volume/backup —— 整卷备份 tar.gz
pub async fn volume_backup(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
) -> ApiResult<Response> {
    let inst = find_app(&s, &id)?;
    let dl = volume::vol_backup_stream(&inst.container_name).await.map_err(|e| ApiError::Internal(e))?;
    let fname = format!("zhiwei-{}-backup.tar.gz", inst.name);
    stream_response(dl, Some(&fname), "application/gzip")
}

/// GET /api/admin/apps/{id}/volume/jobs/{job}
pub async fn volume_job(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, job)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let jobs = vol_jobs().lock().unwrap();
    let j = jobs.get(&job).cloned();
    drop(jobs);
    match j {
        Some(j) if j.inst_id == id => Ok(Json(json!({ "state": j.state, "stage": j.stage, "error": j.error }))),
        _ => Err(ApiError::NotFound("任务不存在（面板可能重启过）".into())),
    }
}

/// POST /api/admin/apps/{id}/volume/extract —— 上传并解压（后台 job）
pub async fn volume_extract(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    Query(q): Q,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    let rel = q.get("path").map(|s| s.as_str()).unwrap_or("").to_string();
    volume::safe_vol_path(&rel).map_err(err_400)?;
    if instance_runtime(&inst.container_name).await != Some(true) {
        return Err(ApiError::Raw(StatusCode::CONFLICT, json!({ "error": "应用未运行，请先启动应用" })));
    }
    claim_archive_busy(&inst.id)?;
    let (spool_path, _size) = spool_upload(&inst.id, &headers, body).await?;
    let spool_path_s = spool_path.to_string_lossy().to_string();
    let container = inst.container_name.clone();
    let job_id = start_vol_job(&inst.id, "extract", async move {
        let result = (|| async {
            let info = volume::vol_check_archive(&spool_path_s, "extract").map_err(|e| e)?;
            volume::vol_extract_archive(&container, &rel, &spool_path_s, &info).await
        })()
        .await;
        let _ = std::fs::remove_file(&spool_path_s);
        result
    });
    Ok(Json(json!({ "ok": true, "job": job_id })))
}

/// POST /api/admin/apps/{id}/volume/restore —— 整卷恢复（后台 job）
pub async fn volume_restore(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(IdParam { id }): Path<IdParam>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    if instance_runtime(&inst.container_name).await.is_none() {
        return Err(ApiError::Raw(StatusCode::CONFLICT, json!({ "error": "应用容器不存在：请先在卡片上启动一次应用，再恢复" })));
    }
    claim_archive_busy(&inst.id)?;
    let (spool_path, _size) = spool_upload(&inst.id, &headers, body).await?;
    let spool_path_s = spool_path.to_string_lossy().to_string();
    let app = inst.clone();
    let job_id = start_vol_job(&inst.id, "restore", async move {
        let result = (|| async {
            let info = volume::vol_check_archive(&spool_path_s, "restore").map_err(|e| e)?;
            crate::journal::append_panel("INFO", &format!("应用「{}」(id={}) 整卷恢复（备份校验通过）", app.name, app.id));
            let on_stage = std::sync::Arc::new(|_st: &str| {}) as std::sync::Arc<dyn Fn(&str) + Send + Sync>;
            match volume::vol_restore_archive(&app, &spool_path_s, &info, &on_stage).await {
                Ok(()) => Ok(()),
                Err(e) => {
                    crate::journal::append_panel("ERROR", &format!("应用「{}」(id={}) 整卷恢复失败：{e}", app.name, app.id));
                    Err(e)
                }
            }
        })()
        .await;
        let _ = std::fs::remove_file(&spool_path_s);
        result
    });
    Ok(Json(json!({ "ok": true, "job": job_id })))
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("volume.jobs+busy", || { (VOL_JOBS.get().map(|m| m.try_lock().is_err()).unwrap_or(false)) || (VOL_BUSY.get().map(|m| m.try_lock().is_err()).unwrap_or(false)) }); }
