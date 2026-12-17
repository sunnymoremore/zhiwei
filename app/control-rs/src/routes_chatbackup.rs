//! 聊天备份路由（切流补齐，对齐 Node `http/routes/admin-ops.ts` 聊天备份段）：
//!   GET    /api/admin/apps/{id}/chat-backup                 —— 备份链
//!   POST   /api/admin/apps/{id}/chat-backup                 —— 触发备份 {mode: full|inc}（后台 job）
//!   GET    /api/admin/apps/{id}/chat-backup/{entryId}/download —— 下载备份 tar.gz
//!   DELETE /api/admin/apps/{id}/chat-backup/{entryId}       —— 删除备份
//!   POST   /api/admin/apps/{id}/chat-backup/{entryId}/restore —— 恢复到备份（后台 job，停/启应用）
//!   GET    /api/admin/apps/{id}/chat-backup/jobs/{job}      —— job 状态轮询
use crate::auth::AdminUser;
use crate::chatbackup;
use crate::docker_transfer::FileDownload;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::{
    body::Body,
    extract::{Path, State},
    http::StatusCode,
    response::Response,
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Deserialize)]
pub struct BackupBody {
    #[serde(default)]
    mode: String,
}

fn find_app(s: &AppState, id: &str) -> ApiResult<crate::apps::AppRecord> {
    s.apps.find(id).ok_or_else(|| ApiError::NotFound("应用不存在".into()))
}

// ---------- 后台 job（对齐 chatJobs / chatBusy / startChatJob） ----------
#[derive(Debug, Clone, serde::Serialize)]
struct ChatJob {
    id: String,
    #[serde(skip)]
    inst_id: String,
    kind: String,
    state: String,
    stage: String,
    error: Option<String>,
    #[serde(skip)]
    result: Option<Value>,
    #[serde(skip)]
    ended_at: Option<i64>,
}

static CHAT_JOBS: std::sync::OnceLock<Mutex<HashMap<String, ChatJob>>> = std::sync::OnceLock::new();
static CHAT_BUSY: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();

fn chat_jobs() -> &'static Mutex<HashMap<String, ChatJob>> {
    CHAT_JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}
fn chat_busy() -> &'static Mutex<std::collections::HashSet<String>> {
    CHAT_BUSY.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn start_chat_job(inst_id: &str, kind: &str, work: impl std::future::Future<Output = Result<Value, String>> + Send + 'static) -> String {
    let job_id = uuid::Uuid::new_v4().to_string();
    let job = ChatJob {
        id: job_id.clone(),
        inst_id: inst_id.to_string(),
        kind: kind.to_string(),
        state: "running".into(),
        stage: "准备中".into(),
        error: None,
        result: None,
        ended_at: None,
    };
    {
        let mut jobs = chat_jobs().lock().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        jobs.retain(|_, j| j.ended_at.map(|e| now - e <= 60 * 60 * 1000).unwrap_or(true));
        jobs.insert(job_id.clone(), job);
    }
    let job_id2 = job_id.clone();
    let inst_id = inst_id.to_string();
    tokio::spawn(async move {
        let result = work.await;
        {
            let mut jobs = chat_jobs().lock().unwrap();
            if let Some(j) = jobs.get_mut(&job_id2) {
                match result {
                    Ok(v) => {
                        j.state = "done".into();
                        j.result = Some(v);
                    }
                    Err(e) => {
                        j.state = "error".into();
                        j.error = Some(e);
                    }
                }
                j.ended_at = Some(chrono::Utc::now().timestamp_millis());
            }
        }
        chat_busy().lock().unwrap().remove(&inst_id);
    });
    job_id
}

/// GET /api/admin/apps/{id}/chat-backup
pub async fn backup_list(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    find_app(&s, &id)?;
    let chain = chatbackup::list_backups(&id);
    Ok(Json(serde_json::to_value(&chain).unwrap_or_else(|_| json!({ "version": 1, "appType": "", "entries": [] }))))
}

/// POST /api/admin/apps/{id}/chat-backup —— 触发备份
pub async fn backup_trigger(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path(id): Path<String>,
    Json(body): Json<BackupBody>,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    {
        let mut busy = chat_busy().lock().unwrap();
        if busy.contains(&inst.id) {
            return Err(ApiError::Raw(StatusCode::CONFLICT, json!({ "error": "该应用还有一个备份/恢复在进行，请等它完成" })));
        }
        busy.insert(inst.id.clone());
    }
    let mode: &str = if body.mode == "full" { "full" } else { "inc" };
    let app = inst.clone();
    let job_id = start_chat_job(&inst.id, "backup", async move {
        let on_stage = Arc::new(|_st: &str| {}) as Arc<dyn Fn(&str) + Send + Sync>;
        let r = chatbackup::run_backup(&app, mode, &on_stage).await?;
        Ok(json!({ "id": r.entry.id, "skipped": r.skipped }))
    });
    crate::journal::append_panel("INFO", &format!("应用「{}」(id={}) 触发{}聊天备份", inst.name, inst.id, if mode == "full" { "全量" } else { "增量" }));
    Ok(Json(json!({ "ok": true, "job": job_id })))
}

/// GET /api/admin/apps/{id}/chat-backup/{entryId}/download
pub async fn backup_download(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((_id, entry_id)): Path<(String, String)>,
) -> ApiResult<Response> {
    let path = chatbackup::backup_file_path(&_id, &entry_id).ok_or_else(|| ApiError::NotFound("备份文件不存在".into()))?;
    let name = format!("{entry_id}.tar.gz");
    let dl = local_file_download(&path)?;
    stream_response(dl, Some(&name), "application/gzip")
}

/// DELETE /api/admin/apps/{id}/chat-backup/{entryId}
pub async fn backup_delete(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, entry_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let ok = chatbackup::delete_backup(&id, &entry_id);
    if !ok {
        return Err(ApiError::NotFound("备份记录不存在".into()));
    }
    Ok(Json(json!({ "ok": true })))
}

/// POST /api/admin/apps/{id}/chat-backup/{entryId}/restore —— 恢复到备份（后台 job）
pub async fn backup_restore(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, entry_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let inst = find_app(&s, &id)?;
    {
        let mut busy = chat_busy().lock().unwrap();
        if busy.contains(&inst.id) {
            return Err(ApiError::Raw(StatusCode::CONFLICT, json!({ "error": "该应用还有一个备份/恢复在进行，请等它完成" })));
        }
        busy.insert(inst.id.clone());
    }
    let app = inst.clone();
    let entry_id2 = entry_id.clone();
    let job_id = start_chat_job(&inst.id, "restore", async move {
        let on_stage = Arc::new(|_st: &str| {}) as Arc<dyn Fn(&str) + Send + Sync>;
        chatbackup::restore_backup(&app, &entry_id2, &on_stage).await?;
        Ok(json!({ "restoredTo": entry_id2 }))
    });
    crate::journal::append_panel("WARN", &format!("应用「{}」(id={}) 触发聊天备份恢复 → {}", inst.name, inst.id, entry_id));
    Ok(Json(json!({ "ok": true, "job": job_id })))
}

/// GET /api/admin/apps/{id}/chat-backup/jobs/{job}
pub async fn backup_job(
    State(_s): State<Arc<AppState>>,
    _admin: AdminUser,
    Path((id, job)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let jobs = chat_jobs().lock().unwrap();
    let j = jobs.get(&job).cloned();
    drop(jobs);
    match j {
        Some(j) if j.inst_id == id => Ok(Json(json!({ "state": j.state, "stage": j.stage, "error": j.error, "result": j.result }))),
        _ => Err(ApiError::NotFound("任务不存在（面板可能重启过）".into())),
    }
}

// ---------- 本地文件流式下载 ----------
fn local_file_download(path: &std::path::Path) -> ApiResult<FileDownload> {
    let size = std::fs::metadata(path).map_err(|e| ApiError::NotFound(format!("备份文件不存在：{e}")))?.len();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, String>>(8);
    let path = path.to_string_lossy().to_string();
    std::thread::spawn(move || {
        use std::io::Read;
        if let Ok(mut f) = std::fs::File::open(&path) {
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                match f.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.blocking_send(Ok(bytes::Bytes::copy_from_slice(&buf[..n]))).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    });
    Ok(FileDownload { size, stream: Box::pin(tokio_stream::wrappers::ReceiverStream::new(rx)) })
}

fn stream_response(dl: FileDownload, fname: Option<&str>, content_type: &str) -> ApiResult<Response> {
    use axum::http::header;
    use futures_util::StreamExt;
    let mut resp = Response::builder().header(header::CONTENT_TYPE, content_type).status(StatusCode::OK);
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

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("chatbackup.jobs+busy", || { (CHAT_JOBS.get().map(|m| m.try_lock().is_err()).unwrap_or(false)) || (CHAT_BUSY.get().map(|m| m.try_lock().is_err()).unwrap_or(false)) }); }
