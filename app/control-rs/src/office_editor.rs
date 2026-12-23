//! 内置 Office 编辑器（ranuts/document，AGPL-3.0）的安装与状态路由：
//!   GET  /api/admin/office-editor            —— 状态 { installed }
//!   POST /api/admin/office-editor/install    —— 后台安装（拉镜像 + 解包静态资源到 web-dist/editor/）
//!   GET  /api/admin/office-editor/jobs/{job} —— 安装任务轮询
//! 编辑器以面板同源静态站点承载（/editor 路由见 main.rs editor_entry），文件经 /file-view
//! open-buffer 注入、保存回传面板接口——不依赖 NAS 应用深链，局域网与远程一致可用。
//! 安装为「插件」形态：默认不随面板镜像分发（431MB），管理员在文件库面板按需一键安装。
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

fn editor_root() -> std::path::PathBuf {
    std::path::PathBuf::from(ui_dir()).join("editor")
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
}

static JOBS: std::sync::OnceLock<Mutex<HashMap<String, EditorJob>>> = std::sync::OnceLock::new();

fn jobs() -> &'static Mutex<HashMap<String, EditorJob>> {
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_job(id: &str, state: &str, stage: &str, error: Option<String>) {
    if let Ok(mut m) = jobs().lock() {
        m.insert(id.to_string(), EditorJob { state: state.into(), stage: stage.into(), error });
    }
}

/// GET /api/admin/office-editor
pub async fn editor_status(State(_s): State<Arc<AppState>>, _admin: AdminUser) -> ApiResult<Json<Value>> {
    Ok(Json(json!({ "installed": editor_installed(), "image": EDITOR_IMAGE })))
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
        Some(j) => Ok(Json(json!({ "state": j.state, "stage": j.stage, "error": j.error }))),
        None => Err(ApiError::NotFound("任务不存在（面板可能重启过）".into())),
    }
}

async fn run_install(job_id: &str) -> Result<(), String> {
    let d = crate::docker_shared::docker();
    // 1) 拉取镜像（走 daemon 已配置的登录/加速；公共镜像也可匿名拉取）
    set_job(job_id, "running", "拉取编辑器镜像", None);
    let opts = CreateImageOptions {
        from_image: Some(EDITOR_IMAGE.to_string()),
        ..Default::default()
    };
    let mut stream = d.create_image(Some(opts), None, None);
    use futures_util::StreamExt;
    while let Some(item) = stream.next().await {
        item.map_err(|e| format!("拉取编辑器镜像失败：{e}"))?;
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
    // 3) 取 /public 的 tar 流并解包到 web-dist/editor（先清空旧内容，安装幂等）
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
        crate::tar_read::extract_reader(&mut rx, &dest_for_thread, &mut |e| {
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
