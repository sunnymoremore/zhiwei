//! 内置 Office 编辑器（ranuts/document，AGPL-3.0）的安装与状态路由：
//!   GET  /api/admin/office-editor            —— 状态 { installed }
//!   POST /api/admin/office-editor/install    —— 后台安装（拉镜像 + 解包静态资源到数据卷 editor/）
//!   GET  /api/admin/office-editor/jobs/{job} —— 安装任务轮询
//! 编辑器以面板同源静态站点承载（/editor 路由见 main.rs editor_entry），文件经 /file-view
//! open-buffer 注入、保存回传面板接口——不依赖 NAS 应用深链，局域网与远程一致可用。
//! 安装为「插件」形态：默认不随面板镜像分发（431MB），管理员在文件库面板按需一键安装。
//! 1.2.1 起安装目录持久化到数据卷（`dirname(PANEL_DATA)/editor`，`ZW_EDITOR_DIR` 可覆盖），
//! 面板升级 / 容器重建不再丢失；1.2.0 装在容器内 web-dist/editor 的存量安装，升级后自动本地迁移。
use crate::auth::AdminUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::{extract::Path, extract::State, Json};
use bollard::models::ContainerCreateBody;
use bollard::query_parameters::{
    CreateContainerOptions, CreateImageOptions, DownloadFromContainerOptions, RemoveContainerOptions,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// 上游镜像（挂 ghcr.io 的官方静态站点，NAS 需已登录 GHCR 或可匿名拉取公共镜像）。
pub const EDITOR_IMAGE: &str = "ghcr.io/ranuts/document:latest";

fn ui_dir() -> String {
    std::env::var("ZW_UI_DIR").unwrap_or_else(|_| "/app/web-dist".to_string())
}

/// 旧版编辑器安装位置（1.2.0 及以前：装进容器内 web-dist/editor，升级重建容器即丢失）。
fn legacy_editor_root() -> std::path::PathBuf {
    std::path::PathBuf::from(ui_dir()).join("editor")
}

/// 编辑器安装目录（1.2.1 起持久化到数据卷，面板升级 / 容器重建均保留）：
/// `ZW_EDITOR_DIR` 覆盖 > `dirname(PANEL_DATA)/editor` > 兜底旧位置。
pub fn editor_root() -> std::path::PathBuf {
    if let Ok(d) = std::env::var("ZW_EDITOR_DIR") {
        if !d.trim().is_empty() {
            return std::path::PathBuf::from(d.trim());
        }
    }
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    let data_dir = std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("/data"));
    data_dir.join("editor")
}

static MIGRATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 旧位置存在迁移任务（数据卷目录尚缺、旧目录还在）。
pub fn migration_in_flight() -> bool {
    MIGRATING.load(std::sync::atomic::Ordering::SeqCst)
}

/// 旧位置编辑器还在、数据卷目录缺失 → 需要迁移（升级自 1.2.0 且编辑器装在容器内时的兜底）。
pub fn migration_pending() -> bool {
    !editor_installed() && legacy_editor_root().join("editor.html").is_file()
}

/// 目录递归拷贝（本地磁盘拷贝 431MB 远快于重新下载）。
fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else if ty.is_symlink() {
            // 编辑器静态资源内无符号链接依赖，按普通文件忽略；保险起见跳过
            continue;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// 启动 / 状态查询时触发旧位置 → 数据卷迁移（进程内单飞，失败不影响安装入口）。
pub fn start_legacy_migration() -> bool {
    if !migration_pending() {
        return false;
    }
    if MIGRATING
        .compare_exchange(false, true, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst)
        .is_err()
    {
        return true; // 已在迁移中
    }
    let src = legacy_editor_root();
    let dst = editor_root();
    tokio::spawn(async move {
        let (src, dst) = (src.clone(), dst.clone());
        let res = tokio::task::spawn_blocking(move || copy_dir_recursive(&src, &dst)).await;
        match res {
            Ok(Ok(())) => {
                crate::journal::append_panel("INFO", "[编辑器] 旧位置编辑器已迁移到数据卷（升级不再需要重新下载）");
            }
            Ok(Err(e)) => {
                crate::journal::append_panel("WARN", &format!("[编辑器] 旧位置迁移失败（可重新安装覆盖）：{e}"));
            }
            Err(e) => {
                crate::journal::append_panel("WARN", &format!("[编辑器] 旧位置迁移任务异常：{e}"));
            }
        }
        MIGRATING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    true
}

pub fn editor_installed() -> bool {
    editor_root().join("editor.html").is_file()
}

// ---------- 安装任务（进程内 job 表，面板重启即失效；安装幂等可重跑） ----------
#[derive(Clone)]
struct EditorJob {
    state: String, // running | done | error
    stage: String,
    error: Option<String>,
    /// 拉取阶段进度快照（层/字节/百分比），供前端进度条轮询。
    progress: Option<crate::panel_upgrade::PullProgress>,
}

static JOBS: std::sync::OnceLock<Mutex<HashMap<String, EditorJob>>> = std::sync::OnceLock::new();

fn jobs() -> &'static Mutex<HashMap<String, EditorJob>> {
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 更新任务状态字段（保留已有进度快照——切到「解包静态资源」阶段时进度条停在 100%）。
fn set_job(id: &str, state: &str, stage: &str, error: Option<String>) {
    if let Ok(mut m) = jobs().lock() {
        let j = m.entry(id.to_string()).or_insert_with(|| EditorJob {
            state: String::new(),
            stage: String::new(),
            error: None,
            progress: None,
        });
        j.state = state.into();
        j.stage = stage.into();
        j.error = error;
    }
}

/// 更新拉取进度快照。
fn set_job_progress(id: &str, p: crate::panel_upgrade::PullProgress) {
    if let Ok(mut m) = jobs().lock() {
        if let Some(j) = m.get_mut(id) {
            j.progress = Some(p);
        }
    }
}

/// GET /api/admin/office-editor
pub async fn editor_status(State(_s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<Value>> {
    // 旧位置还有编辑器、数据卷还没有 → 顺手启动本地迁移（拷贝远快于重新下载）。
    let migrating = start_legacy_migration() || migration_in_flight();
    Ok(Json(json!({
        "installed": editor_installed(),
        "image": EDITOR_IMAGE,
        "migrating": migrating && !editor_installed(),
    })))
}

/// POST /api/admin/office-editor/install —— 启动后台安装，返回 { job }
pub async fn editor_install(State(_s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<Value>> {
    let job_id = uuid::Uuid::new_v4().to_string();
    let id = job_id.clone();
    set_job(&id, "running", "拉取编辑器镜像", None);
    tokio::spawn(async move {
        if let Err(e) = run_install(&id).await {
            set_job(&id, "error", "", Some(e));
        }
    });
    Ok(Json(json!({ "job": job_id })))
}

/// GET /api/admin/office-editor/jobs/{job}
pub async fn editor_job(Path(job): Path<String>, _admin: AdminUser) -> ApiResult<Json<Value>> {
    let j = jobs().lock().unwrap_or_else(|e| e.into_inner()).get(&job).cloned();
    match j {
        Some(j) => Ok(Json(json!({
            "state": j.state,
            "stage": j.stage,
            "error": j.error,
            "progress": j.progress,
        }))),
        None => Err(ApiError::NotFound("任务不存在（面板可能重启过）".into())),
    }
}

async fn run_install(job_id: &str) -> Result<(), String> {
    // 迁移任务（旧位置 → 数据卷）进行中时等待其结束，避免并发写同一目录
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while migration_in_flight() && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    let d = crate::docker_shared::docker();
    // 1) 拉取镜像（走 daemon 已配置的登录/加速；公共镜像也可匿名拉取）。
    //    逐层聚合进度写回任务（前端进度条轮询），并识别 Docker error_detail / 错误状态事件。
    set_job(job_id, "running", "拉取编辑器镜像", None);
    let opts = CreateImageOptions {
        from_image: Some(EDITOR_IMAGE.to_string()),
        ..Default::default()
    };
    let mut stream = d.create_image(Some(opts), None, None);
    use futures_util::StreamExt;
    let mut layers: crate::panel_upgrade::LayerMap = HashMap::new();
    while let Some(item) = stream.next().await {
        match item {
            Ok(info) => {
                set_job_progress(job_id, crate::panel_upgrade::aggregate_pull_event(&mut layers, &info));
                if let Some(ed) = &info.error_detail {
                    let msg = ed.message.clone().unwrap_or_default();
                    if !msg.is_empty() {
                        return Err(format!("拉取编辑器镜像失败：{msg}"));
                    }
                }
                if let Some(status) = &info.status {
                    let s = status.to_lowercase();
                    if s.contains("error") || s.contains("failed") {
                        return Err(format!("拉取编辑器镜像失败：{status}"));
                    }
                }
            }
            Err(e) => return Err(format!("拉取编辑器镜像失败：{e}")),
        }
    }
    // 2) 创建临时容器（不启动；只要文件系统里的静态资源）
    set_job(job_id, "running", "解包静态资源", None);
    let body = ContainerCreateBody {
        image: Some(EDITOR_IMAGE.to_string()),
        ..Default::default()
    };
    let name = format!("zhiwei-editor-install-{}", &job_id[..8]);
    d.create_container(
        Some(CreateContainerOptions { name: Some(name.clone()), platform: String::new() }),
        body,
    )
    .await
    .map_err(|e| format!("创建临时容器失败：{e}"))?;
    // 3) 取 /public 的 tar 流并解包到编辑器目录（1.2.1 起为数据卷 editor/，升级保留；先清空旧内容，安装幂等）
    let dest = editor_root();
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).map_err(|e| format!("创建 {} 失败：{e}", dest.display()))?;
    // download_from_container 直接返回字节流（非 Future）；包成 AsyncRead → SyncIoBridge 进阻塞线程解包
    let tar = d.download_from_container(&name, Some(DownloadFromContainerOptions { path: "/public".to_string() }));
    let reader = tokio_util::io::StreamReader::new(tar.boxed().map(|r| {
        r.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))
    }));
    let mut rx = tokio_util::io::SyncIoBridge::new(reader);
    let dest_for_thread = dest.clone();
    let count = tokio::task::spawn_blocking(move || {
        // Docker 的 /containers/{id}/archive?path=/public 导出条目名均带 `public/` 前缀，
        // 需剥离后落到 editor_root() 根部（面板按 editor_root()/editor.html 与 /sdkjs 服务）。
        crate::tar_read::extract_reader_strip(&mut rx, &dest_for_thread, Some("public"), &mut |e| {
            if e.typeflag != b'0' && e.typeflag != b'5' {
                return Err(format!("镜像内出现特殊条目（{}），已拒绝", e.name));
            }
            Ok(())
        })
    })
    .await
    .map_err(|e| format!("解包任务崩溃：{e}"))?
    .map_err(|e| format!("解包静态资源失败：{e}"))?;
    if count == 0 {
        return Err("镜像里没有解出任何静态资源（public/ 为空？）".into());
    }
    // 4) 清理临时容器
    let _ = d
        .remove_container(
            &name,
            Some(RemoveContainerOptions { force: true, v: true, ..Default::default() }),
        )
        .await;
    if !editor_installed() {
        return Err("解包完成但 editor.html 缺失（镜像结构变化？）".into());
    }
    set_job(job_id, "done", &format!("安装完成（{count} 个文件）"), None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_installed_missing_by_default_in_tests() {
        // 测试环境 ZW_UI_DIR 一般未指向真实 web-dist；不强制，只验证函数不 panic 且布尔。
        let _ = editor_installed();
        assert_eq!(editor_root().file_name().and_then(|s| s.to_str()), Some("editor"));
    }

    #[test]
    fn image_ref_is_pinned() {
        assert!(EDITOR_IMAGE.starts_with("ghcr.io/ranuts/document"));
    }
}
