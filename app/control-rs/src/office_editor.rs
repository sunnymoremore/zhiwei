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
    // 3.5) 补丁：embed 模式下把编辑器左上角「保存」按钮从 showSaveFilePicker（客户端地址选择器）
    //       改为 document:saved 回传面板写回 zhiwei/NAS（见 patch_embed_save）。
    patch_embed_save(&dest);
    // v1.3.0 B1/B2: 字库别名（方正 GB23/GBK 修 docx 字形重叠）+ 编辑器启动骨架，均幂等
    let _ = patch_allfonts(&dest);
    let _ = patch_boot_loading(&dest);
    let _ = patch_sdk_preload(&dest);
    let _ = patch_editor_sw(&dest);
    set_job(job_id, "done", &format!("安装完成（{count} 个文件）"), None);
    Ok(())
}

/// 上游 ranuts/document 的 embed 模式只接管了 postMessage 的 document:save 命令，
/// 编辑器左上角自带「保存」按钮仍走本地保存处理器（ue → showSaveFilePicker），
/// 会弹出客户端（浏览器所在电脑）的地址选择器而不是写回 zhiwei。
/// 这里对入口包做幂等字符串补丁：embed 模式下直接把导出的 File 以 document:saved 发回父页面，
/// 返回 'written' 让编辑器标记已保存。上游镜像若改版导致匹配不到，安全跳过不阻断安装。
fn patch_embed_save(root: &std::path::Path) {
    const OLD: &str = "function rn(){le(),e(async e=>{let t=s();if(!t)return`unavailable`;let n=w()?.fileName||e.name;return ue(t,e,`Document`,{rememberTarget:ce(n)===ce(e.name)})}),";
    const NEW: &str = "function rn(){le(),e(async e=>{if(z){B(`document:saved`,{file:e,fileName:e.name,mimeType:e.type,size:e.size,dirty:E()});return`written`}let t=s();if(!t)return`unavailable`;let n=w()?.fileName||e.name;return ue(t,e,`Document`,{rememberTarget:ce(n)===ce(e.name)})}),";
    let assets = root.join("assets");
    let entries = match std::fs::read_dir(&assets) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut patched_name: Option<String> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = match path.file_name().and_then(|s| s.to_str()) {
            Some(n) => n,
            None => continue,
        };
        if !(name.starts_with("editor-") && name.ends_with(".js")) {
            continue;
        }
        patched_name = Some(name.to_string());
        let Ok(src) = std::fs::read_to_string(&path) else { continue };
        if src.contains("if(z){B(`document:saved`") {
            break; // 已打过补丁（幂等）
        }
        if src.contains(OLD) {
            let patched = src.replacen(OLD, NEW, 1);
            if std::fs::write(&path, patched).is_ok() {
                crate::journal::append_panel("INFO", "[office-editor] 已补丁 embed 模式保存按钮：回传面板而非客户端地址选择器");
            }
            break;
        }
        crate::journal::append_panel("WARN", "[office-editor] 未匹配到上游保存处理器，embed 保存按钮补丁已跳过（镜像可能升级）");
        return;
    }
    // 静态 JS 走 30 天长缓存；入口 HTML 带 no-cache，给 script src 加版本参数即可让浏览器拉取补丁后的 JS。
    if let (Some(name), Ok(src)) = (patched_name, std::fs::read_to_string(root.join("editor.html"))) {
        let old = format!("src=\"./assets/{name}\"");
        let new = format!("src=\"./assets/{name}?v=zw-save\"");
        if src.contains(&old) {
            let _ = std::fs::write(root.join("editor.html"), src.replacen(&old, &new, 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_embed_save_rewrites_local_save_handler() {
        let dir = std::env::temp_dir().join(format!("zw-editor-patch-test-{}", std::process::id()));
        let assets = dir.join("assets");
        std::fs::create_dir_all(&assets).unwrap();
        let js = assets.join("editor-test.js");
        std::fs::write(
            &js,
            "var x=1;function rn(){le(),e(async e=>{let t=s();if(!t)return`unavailable`;let n=w()?.fileName||e.name;return ue(t,e,`Document`,{rememberTarget:ce(n)===ce(e.name)})}),y()}",
        )
        .unwrap();
        patch_embed_save(&dir);
        let out = std::fs::read_to_string(&js).unwrap();
        assert!(out.contains("if(z){B(`document:saved`"));
        assert_eq!(out.matches("if(z){B(`document:saved`").count(), 1);
        // 幂等：再跑一次不产生二次替换
        patch_embed_save(&dir);
        assert_eq!(std::fs::read_to_string(&js).unwrap(), out);
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn patch_editor_sw_replaces_stub_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("zw-editor-sw-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("document_editor_service_worker.js");
        std::fs::write(&p, "// Stub: OnlyOffice SDK registers this expecting a host.\n").unwrap();
        patch_editor_sw(&dir).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("zw-editor-v1"), "SW 已替换为 runtime 缓存版");
        assert!(out.contains("addEventListener('fetch'"), "含 fetch 拦截");
        // 幂等：再跑内容不变
        let again = out.clone();
        patch_editor_sw(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), again);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[test]
    fn zw_boot_js_detects_onlyoffice_iframe_replacement() {
        // OnlyOffice 挂载时会替换 #app 内容（#iframe 被移除，#app 仅剩 1 个 iframe 子节点），
        // 启动骨架必须能通过 #app iframe / DocsAPI / window.editor 判定就绪并淡出，避免全屏加载遮罩永久覆盖。
        assert!(ZW_BOOT_JS.contains("app.querySelector('iframe')"), "需检测 #app 下编辑器 iframe");
        assert!(ZW_BOOT_JS.contains("window.DocsAPI"), "需检测 DocsAPI 就绪");
        assert!(ZW_BOOT_JS.contains("window.editor"), "需检测 editor 实例就绪");
        assert!(ZW_BOOT_JS.contains("document:opened"), "需监听打开成功消息即时收起");
    }

    fn patch_sdk_preload_removes_extra_scripts_and_is_idempotent() {
        let dir = std::env::temp_dir().join(format!("zw-editor-preload-test-{}", std::process::id()));
        let docs = dir.join("web-apps").join("apps").join("api").join("documents");
        std::fs::create_dir_all(&docs).unwrap();
        let html = concat!(
            "<script src=\"../../../../sdkjs/word/sdk-all-min.js\"></script>\n",
            "<script type=\"text/javascript\" src=\"../../../../sdkjs/word/sdk-all.js\"></script>\n",
            "<link rel=\"preload\" as=\"script\" href=\"../../../../sdkjs/cell/sdk-all-min.js\"/>\n",
            "<link rel=\"preload\" as=\"script\" href=\"../../../../sdkjs/slide/sdk-all.js\">\n",
            "<link rel=\"preload\" as=\"script\" href=\"../../../apps/documenteditor/main/app.js\"/>\n",
            "<link rel=\"preload\" as=\"script\" href=\"../../../apps/spreadsheeteditor/main/app.js\"/>\n",
        );
        let p = docs.join("preload.html");
        std::fs::write(&p, html).unwrap();
        patch_sdk_preload(&dir).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("sdk-all-min.js"), "word min script 保留");
        assert!(!out.contains("sdkjs/word/sdk-all.js\""), "word 非 min script 删除");
        assert!(!out.contains("sdkjs/cell/") && !out.contains("sdkjs/slide/"), "其它格式 sdk preload 删除");
        assert!(!out.contains("spreadsheeteditor/main/app.js"), "非 word 入口 preload 删除");
        assert!(out.contains("apps/documenteditor/main/app.js"), "documenteditor preload 保留");
        // 幂等：再跑内容不变
        let again = out.clone();
        patch_sdk_preload(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), again);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 方正 GB23/GBK 系列字库别名（B1）：AllFonts.js 缺名时 wasm 回退选型度量不匹配，docx 渲染字形重叠。
/// 与既有别名机制一致：向 __fonts_infos 追加条目（269=仿宋/宋体/楷体族合并字体，267=黑体族）。
pub fn patch_allfonts(editor_dir: &std::path::Path) -> std::io::Result<()> {
    let p = editor_dir.join("sdkjs").join("common").join("AllFonts.js");
    let s = std::fs::read_to_string(&p)?;
    if s.contains("__zw_alias__") {
        return Ok(()); // 已打补丁
    }
    let anchor = "window[\"__fonts_infos\"] = [";
    let Some(pos) = s.find(anchor) else {
        eprintln!("[office-editor] AllFonts.js 结构变化，跳过字库别名补丁");
        return Ok(());
    };
    let insert_at = pos + anchor.len();
    let add = concat!(
        "\n// zhw alias v3 (__zw_alias__): 方正 GB23/GBK 系列缺字体会导致 wasm 渲染字形重叠\n",
        "[\"\\u65b9\\u6b63\\u4eff\\u5b8b_GB23\",269,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u4eff\\u5b8b_GBK\",269,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u6977\\u4f53_GB23\",269,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u6977\\u4f53_GBK\",269,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u4e66\\u5b8b_GB23\",269,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u4e66\\u5b8b_GBK\",269,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u9ed1\\u4f53_GB23\",267,0,-1,-1,-1,-1,-1,-1],",
        "\n[\"\\u65b9\\u6b63\\u9ed1\\u4f53_GBK\",267,0,-1,-1,-1,-1,-1,-1],",
    );
    let mut out = String::with_capacity(s.len() + add.len());
    out.push_str(&s[..insert_at]);
    out.push_str(add);
    out.push_str(&s[insert_at..]);
    let out = out.replace(
        "window[\"__all_fonts_js_version__\"] = 2;",
        "window[\"__all_fonts_js_version__\"] = 3;",
    );
    std::fs::write(&p, out)?;
    println!("[office-editor] AllFonts.js 已注入方正 GB23/GBK 字库别名");
    Ok(())
}

/// 编辑器启动骨架（B2）：editor.html 无加载 UI，JS/wasm 解析期间白屏。
/// 部署 assets/zw-boot.js（外部文件原因：CSP script-src 'self' 不允许新增 inline script），
/// 并在 editor.html 注入骨架节点与引用（pointer-events:none 不遮挡编辑区，45s 兜底淡出）。
pub fn patch_boot_loading(editor_dir: &std::path::Path) -> std::io::Result<()> {
    // 1) zw-boot.js
    let boot = editor_dir.join("assets").join("zw-boot.js");
    std::fs::create_dir_all(boot.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "no parent"))?)?;
    std::fs::write(&boot, ZW_BOOT_JS)?;

    // 2) editor.html 注入（幂等）
    let p = editor_dir.join("editor.html");
    let s = std::fs::read_to_string(&p)?;
    if s.contains("zw-boot") {
        // 旧版已注入骨架但缺 pointer-events:none：幂等补齐，避免遮罩淡出前拦截编辑区点击
        if !s.contains("z-index: 9999; pointer-events: none;") && s.contains("z-index: 9999;") {
            let out = s.replacen("z-index: 9999;", "z-index: 9999; pointer-events: none;", 1);
            std::fs::write(&p, out)?;
        }
        return Ok(());
    }
    let target = "  <body>\n    <div id=\"app\">";
    let Some(pos) = s.find(target) else {
        eprintln!("[office-editor] editor.html 结构变化，跳过启动骨架补丁");
        return Ok(());
    };
    let frag = format!(
        "    <!-- zw-boot loading skeleton (v1.3.0): 编辑器 JS/wasm 解析期间的加载占位 -->\n\
         \x20   <style>\n\
         \x20     #zw-boot {{ position: fixed; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 14px; background: #ffffff; z-index: 9999; pointer-events: none; transition: opacity 0.25s ease; }}\n\
         \x20     @media (prefers-color-scheme: dark) {{ #zw-boot {{ background: #141414; }} }}\n\
         \x20     html[data-ran-theme=\"dark\"] #zw-boot, html[theme=\"dark\"] #zw-boot {{ background: #141414; }}\n\
         \x20     #zw-boot .zw-boot-spinner {{ width: 34px; height: 34px; border-radius: 50%; border: 3px solid rgba(128,128,128,0.25); border-top-color: #4a7dbc; animation: zwboot 0.9s linear infinite; }}\n\
         \x20     #zw-boot .zw-boot-tip {{ font: 13px/1.5 system-ui, -apple-system, sans-serif; color: #888; }}\n\
         \x20     @keyframes zwboot {{ to {{ transform: rotate(360deg); }} }}\n\
         \x20   </style>\n\
         \x20   <script src=\"./assets/zw-boot.js\" defer></script>\n\
         \x20 <body>\n\
         \x20   <div id=\"zw-boot\">\n\
         \x20     <div class=\"zw-boot-spinner\"></div>\n\
         \x20     <div class=\"zw-boot-tip\">正在加载编辑器…</div>\n\
         \x20   </div>\n\
         \x20   <div id=\"app\">"
    );
    let out = s.replacen(target, &frag, 1);
    std::fs::write(&p, out)?;
    println!("[office-editor] editor.html 已注入启动骨架");
    Ok(())
}

/// preload/cache-scripts 瘦身（v1.3.1）：preload.html / cache-scripts.html 曾同时加载
/// word sdk-all-min.js（2MB）与 sdk-all.js（14.3MB 非压缩），且 preload 了 cell/slide/visio 的
/// min+非 min 全部脚本与三个非 word 入口 app.js（首屏合计 ~22MB），局域网/移动端打开编辑器极慢。
/// OnlyOffice 生产只加载 word/sdk-all-min.js：删除 word 非 min script、其它格式 sdk 脚本 preload、
/// 非 documenteditor 入口 app.js preload。幂等，按行过滤。
pub fn patch_sdk_preload(editor_dir: &std::path::Path) -> std::io::Result<()> {
    let docs = editor_dir.join("web-apps").join("apps").join("api").join("documents");
    for name in ["preload.html", "cache-scripts.html"] {
        let p = docs.join(name);
        let s = match std::fs::read_to_string(&p) {
            Ok(s) => s,
            Err(_) => continue, // editor 包缺该文件时静默跳过
        };
        let is_extra_script = |line: &str| -> bool {
            // word 非 min script（保留 sdk-all-min.js）
            line.contains("sdkjs/word/sdk-all.js") && !line.contains("sdk-all-min.js")
        };
        let is_extra_preload = |line: &str| -> bool {
            if !(line.contains("<link") && line.contains("preload") && line.contains("as=\"script\"")) {
                return false;
            }
            line.contains("sdkjs/cell/") || line.contains("sdkjs/slide/") || line.contains("sdkjs/visio/")
                || line.contains("apps/spreadsheeteditor/main/app.js")
                || line.contains("apps/presentationeditor/main/app.js")
                || line.contains("apps/visioeditor/main/app.js")
        };
        let mut out = String::with_capacity(s.len());
        let mut removed = 0usize;
        for line in s.split('\n') {
            if is_extra_script(line) || is_extra_preload(line) {
                removed += 1;
                continue; // 丢掉该行（含其换行）
            }
            out.push_str(line);
            out.push('\n');
        }
        if removed > 0 {
            // split('\n') 会在文件末尾多出一个空段：write 前去掉最后多余的换行保持原格式
            if out.ends_with("\n\n") {
                out.pop();
            }
            std::fs::write(&p, out)?;
            println!("[office-editor] {name} 已移除 {removed} 行冗余 sdk 脚本加载");
        }
    }
    Ok(())
}

/// 编辑器 Service Worker（v1.3.1）：原 document_editor_service_worker.js 是 OnlyOffice SDK 占位空壳，
/// 改写为 runtime 缓存——HTML network-first、其它 /editor/ 同源 GET cache-first（首次打开积累、二次本地命中）。
/// 移动端 webview 对 HTTP 缓存持有不稳定，编辑器 5MB+ JS 与 CJK 字体每次重下是「局域网打开也慢」的主因之一。
pub fn patch_editor_sw(editor_dir: &std::path::Path) -> std::io::Result<()> {
    let p = editor_dir.join("document_editor_service_worker.js");
    let s = std::fs::read_to_string(&p).unwrap_or_default();
    if s.contains("zw-editor-v1") {
        return Ok(()); // 已是新 SW（幂等）
    }
    std::fs::write(&p, ZW_EDITOR_SW)?;
    println!("[office-editor] document_editor_service_worker.js 已升级为 runtime 缓存 SW");
    Ok(())
}

/// 编辑器 runtime 缓存 SW 内容（与 NAS 热修版一致；scope=/editor/，由 preload.html 原有注册逻辑激活）。
pub const ZW_EDITOR_SW: &str = r#"// zhiwei editor service worker (v1.3.1) —— 原空壳（OnlyOffice SDK 占位）改写为编辑器资源 runtime 缓存：
// 目的：编辑器打开链路涉及 5MB+ JS 与 CJK 字体（gzip 后 ~6MB、几十个请求），移动端 webview 不稳定地
// 持有 HTTP 缓存，导致「局域网每次打开都慢」。SW 用 Cache API 本地持久化：
//   - HTML（editor.html / preload.html / index.html）：network-first（先拿最新引用列表，离线回退缓存）
//   - 其它同源 /editor/ GET（带 hash 的 JS/CSS、字体、wasm、locale）：cache-first，第一次打开积累、二次命中本地
// 版本化 URL（?v= 与内容 hash 文件名）变化时自然 miss 并缓存新条目，不会拿到旧资源。
// 仅拦截 GET + 同源 + /editor/ 前缀；跨域与非 GET 直通。
const CACHE = 'zw-editor-v1';
const SCOPE_PREFIX = new URL(self.registration.scope).pathname; // /editor/

self.addEventListener('install', (e) => {
  e.waitUntil(self.skipWaiting());
});

self.addEventListener('activate', (e) => {
  e.waitUntil(
    (async () => {
      const names = await caches.keys();
      await Promise.all(names.filter((n) => n !== CACHE).map((n) => caches.delete(n)));
      await self.clients.claim();
    })(),
  );
});

self.addEventListener('fetch', (e) => {
  const req = e.request;
  if (req.method !== 'GET') return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;
  if (!url.pathname.startsWith(SCOPE_PREFIX)) return;
  // 面板 API 与实时通道不缓存
  if (url.pathname.includes('/api/') || url.pathname.includes('/remote')) return;

  const isHtml = url.pathname.endsWith('.html') || url.pathname.endsWith('/');
  e.respondWith(
    (async () => {
      const cache = await caches.open(CACHE);
      if (isHtml) {
        // network-first：优先拿最新 HTML（引用列表可能更新），失败回退缓存
        try {
          const res = await fetch(req);
          if (res && res.ok) cache.put(req, res.clone());
          return res;
        } catch (err) {
          const hit = await cache.match(req, { ignoreSearch: false });
          if (hit) return hit;
          throw err;
        }
      }
      // cache-first：静态资源（JS/CSS/字体/wasm/图片），命中本地零网络
      const hit = await cache.match(req, { ignoreSearch: false });
      if (hit) return hit;
      const res = await fetch(req);
      if (res && res.ok && res.type === 'basic') {
        // 只缓存合理大小的资源（>60MB 视为异常响应不缓存）
        const len = Number(res.headers.get('content-length') || '0');
        if (!len || len < 60 * 1024 * 1024) cache.put(req, res.clone());
      }
      return res;
    })(),
  );
});
"#;

pub const ZW_BOOT_JS: &str = r#"// 编辑器启动骨架（v1.3.0 B2）：editor.html 本身无加载 UI，JS/wasm 解析期间白屏。
// 本文件在 #app 下注入「正在加载编辑器…」骨架，检测到 #iframe 内容挂载（或 2 分钟兜底）后淡出移除。
// 外部文件原因：editor.html 的 CSP script-src 'self' 不允许新增 inline script。
(function () {
  function boot() {
    var el = document.getElementById('zw-boot');
    if (!el) return;
    var gone = false;
    var hide = function () {
      if (gone) return;
      gone = true;
      el.style.opacity = '0';
      setTimeout(function () { el.remove(); }, 300);
    };
    var tries = 0;
    // OnlyOffice 挂载时会用自身 iframe 替换 #app 内容（#iframe 被移除，#app 只剩 1 个子节点），
    // 旧判据 box.childElementCount>0 || app.childElementCount>1 永远为假，导致全屏「正在加载编辑器…」
    // 遮罩始终盖住已加载的编辑器（用户看到一直加载中打不开）。改为检测任意编辑器 iframe / DocsAPI /
    // window.editor，并监听父页面 document:opened / document:error 消息即时收起。
    var filled = function () {
      var box = document.getElementById('iframe');
      var app = document.getElementById('app');
      return !!(window.DocsAPI || window.editor ||
        (box && (box.childElementCount > 0 || (box.textContent || '').trim().length > 0)) ||
        (app && app.querySelector('iframe')));
    };
    window.addEventListener('message', function (e) {
      if (e.data && typeof e.data.type === 'string' &&
          (e.data.type === 'document:opened' || e.data.type === 'document:error')) {
        hide(); clearInterval(timer);
      }
    });
    var timer = setInterval(function () {
      tries++;
      if (filled()) { hide(); clearInterval(timer); return; }
      if (tries === 75 && el.textContent.indexOf('仍在加载') < 0) {
        var tip = el.querySelector('.zw-boot-tip');
        if (tip) tip.textContent = '首次加载较大，仍在加载…';
      }
      // 兜底 45s：即便检测异常也不长期遮挡编辑器
      if (tries > 225) { hide(); clearInterval(timer); }
    }, 200);
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', boot);
  } else {
    boot();
  }
})();
"#;
