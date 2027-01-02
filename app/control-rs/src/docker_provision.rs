//! 应用创建的准备工作（对齐 Node `instances/docker/provision.ts`）：
//! env 列表、数据卷（ZW_DATA_ROOT bind 型命名卷）、辅助容器、磁盘预检。

use super::docker_shared::*;
use crate::apps::AppRecord;
use crate::journal;
use futures_util::StreamExt;
use bollard::models::VolumeCreateRequest;
use bollard::query_parameters::RemoveVolumeOptions;
use std::collections::HashMap;
use std::path::Path;
use std::sync::RwLock;

pub const VOLUME_NAME_RE_PREFIX: &str = "-data-";

pub fn is_volume_name(name: &str) -> bool {
    // ^[a-z0-9][a-z0-9-]*-data-[0-9a-z]+$ 的近似实现（Rust 无内联正则依赖，手工校验）
    let Some(idx) = name.find(VOLUME_NAME_RE_PREFIX) else { return false };
    let (head, tail) = (&name[..idx], &name[idx + VOLUME_NAME_RE_PREFIX.len()..]);
    let head_ok = !head.is_empty()
        && head.chars().next().map(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).unwrap_or(false)
        && head.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    let tail_ok = !tail.is_empty() && tail.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    head_ok && tail_ok
}

// ---------- 容器环境变量（对齐 envList，逐项一致） ----------
pub fn env_list(inst: &AppRecord) -> Vec<String> {
    let mut env = vec![
        format!("PUID={}", puid()),
        format!("PGID={}", pgid()),
        format!("TZ={}", tz()),
        format!("CUSTOM_USER={}", inst.kasm_user),
        format!("PASSWORD={}", inst.kasm_password),
    ];
    if !enable_gpu() {
        env.push("DISABLE_DRI=1".into());
    }
    env.push(format!("ZW_SPOOF_OS={}", if spoof_os() { "1" } else { "0" }));
    env.push(format!("QT_LINUX_ACCESSIBILITY_ALWAYS_ON={}", if a11y_tree() { "1" } else { "0" }));
    env.push(format!("ZW_APP_TYPE={}", inst.kind()));
    // GitHub 应用 per-instance 出口（P1）：从全局 registry 读该实例的 githubProxy，
    // 覆盖创建/重建/自愈/升级全部容器创建路径，无需改 env_list 签名。
    env.extend(crate::github_config::GithubConfig::proxy_env(inst.kind(), &inst.id));
    if inst.kind() == "custom" && inst.custom_launch.as_deref().map(|s| !s.is_empty()).unwrap_or(false) {
        env.push(format!("ZW_CUSTOM_LAUNCH={}", inst.custom_launch.clone().unwrap_or_default()));
    }
    if no_ipv6() {
        env.push("DISABLE_IPV6=1".into());
    }
    env
}

// ---------- 摄像头 / GPU 设备探测（对齐 videoDevices / driDevices / driDeviceGids） ----------
pub fn video_devices() -> Vec<String> {
    let explicit: Vec<String> = std::env::var("ZW_VIDEO_DEVICES")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !explicit.is_empty() {
        return explicit;
    }
    for dir in ["/hostdev", "/dev"] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let vids: Vec<String> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| {
                    n.starts_with("video") && n[5..].chars().all(|c| c.is_ascii_digit()) && n.len() > 5
                })
                .map(|n| format!("/dev/{n}"))
                .collect();
            if !vids.is_empty() {
                return vids;
            }
        }
    }
    Vec::new()
}

pub fn dri_devices() -> Vec<String> {
    let explicit: Vec<String> = std::env::var("ZW_DRI_DEVICES")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !explicit.is_empty() {
        return explicit;
    }
    for dir in ["/hostdev/dri", "/dev/dri"] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let dris: Vec<String> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| {
                    (n.starts_with("renderD") && n[7..].chars().all(|c| c.is_ascii_digit()))
                        || (n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit()))
                })
                .map(|n| format!("/dev/dri/{n}"))
                .collect();
            if !dris.is_empty() {
                return dris;
            }
        }
    }
    Vec::new()
}

pub fn dri_device_gids(devices: &[String]) -> Vec<String> {
    let mut gids = std::collections::HashSet::new();
    for dev in devices {
        // libc.stat 读设备文件 GID（面板没有 /hostdev 时静默跳过）
        let cpath = match std::ffi::CString::new(dev.as_str()) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::stat(cpath.as_ptr(), &mut stat) } == 0 {
            gids.insert(stat.st_gid.to_string());
        }
    }
    gids.into_iter().collect()
}

// ---------- ZW_DATA_ROOT 自定义数据目录 ----------
pub fn data_root_raw() -> String {
    std::env::var("ZW_DATA_ROOT").unwrap_or_default().trim().trim_end_matches('/').to_string()
}

pub fn parse_data_root(raw: &str) -> Option<String> {
    let v = raw.trim().trim_end_matches('/').to_string();
    if v.is_empty() {
        return None;
    }
    // 干净绝对路径：/ 开头，字符白名单（含路径分隔符 / 本身，1.3.1 修复：此前白名单漏了
    // '/' 导致任何合法路径都被判非法、自定义 ZW_DATA_ROOT 全部失败），不允许 .. 段
    if !v.starts_with('/') || !v.chars().all(|c| c.is_ascii_alphanumeric() || "/.-_".contains(c)) || v.split('/').any(|s| s == "..") {
        return None;
    }
    Some(v)
}

static DATA_ROOT: RwLock<Option<String>> = RwLock::new(None);
static DATA_ROOT_RESOLVED: RwLock<bool> = RwLock::new(false);

pub fn data_root() -> Option<String> {
    DATA_ROOT.read().unwrap().clone()
}

pub fn data_root_error() -> Option<String> {
    let raw = data_root_raw();
    if raw.is_empty() || parse_data_root(&raw).is_some() || DATA_ROOT.read().unwrap().is_some() {
        return None;
    }
    if *DATA_ROOT_RESOLVED.read().unwrap() && DATA_ROOT.read().unwrap().is_none() && !raw.is_empty() && parse_data_root(&raw).is_none() {
        // Windows 路径等不可用输入
        if raw.chars().nth(1) == Some(':') {
            return None; // Windows 盘符路径：新建应用时经 Docker Desktop 解析
        }
        return Some(format!("ZW_DATA_ROOT={raw} 不是可用的路径（需为宿主上的绝对路径，只能包含字母、数字和 . _ - /，不能有空格、中文或 ..）"));
    }
    None
}

/// 解析 DATA_ROOT（Linux/NAS 直接取绝对路径；本实现不做 Docker Desktop Windows 翻译）。
async fn resolve_data_root() -> Result<(), String> {
    if DATA_ROOT.read().unwrap().is_some() || data_root_error().is_some() || data_root_raw().is_empty() {
        return Ok(());
    }
    *DATA_ROOT_RESOLVED.write().unwrap() = true;
    let raw = data_root_raw();
    if raw.chars().nth(1) == Some(':') {
        let err = format!("ZW_DATA_ROOT={raw} 是 Windows 路径，本实现要求 Docker 所在系统上的绝对路径（如 /vol1/1000/zhiwei）");
        journal::append_panel("ERROR", &format!("{err}；新建应用会失败，改正或留空后重建面板"));
        return Err(err);
    }
    match parse_data_root(&raw) {
        Some(v) => {
            *DATA_ROOT.write().unwrap() = Some(v);
            Ok(())
        }
        None => {
            let err = format!("ZW_DATA_ROOT={raw} 不是可用的路径");
            journal::append_panel("ERROR", &format!("{err}；新建应用会失败，改正或留空后重建面板"));
            Err(err)
        }
    }
}

/// 收集一次性辅助容器 stdout/stderr 的最后几行（失败诊断用）。
async fn helper_logs_tail(d: &bollard::Docker, c: &str) -> String {
    use bollard::container::LogOutput;
    let opts = bollard::query_parameters::LogsOptions {
        stdout: true,
        stderr: true,
        tail: "8".to_string(),
        ..Default::default()
    };
    let mut out = String::new();
    let mut stream = std::pin::pin!(d.logs(c, Some(opts)));
    while let Some(Ok(chunk)) = stream.next().await {
        match chunk {
            LogOutput::StdOut { message } | LogOutput::StdErr { message } | LogOutput::Console { message } => {
                out.push_str(&String::from_utf8_lossy(&message));
            }
            _ => {}
        }
    }
    let lines: Vec<&str> = out.lines().collect();
    let start = lines.len().saturating_sub(3);
    lines[start..].join(" | ")
}

// ---------- 辅助容器（root + 宿主根挂载 /zhiwei-root，跑一次性脚本） ----------
async fn run_data_root_helper(root: &str, image: &str, script: &str, read_only: bool) -> Result<(), String> {
    run_helper_with_binds(root, image, script, read_only, &[]).await
}

/// run_data_root_helper 的通用版：可额外挂载（迁移时把原数据卷挂 /src:ro 用）。
async fn run_helper_with_binds(root: &str, image: &str, script: &str, read_only: bool, extra_binds: &[String]) -> Result<(), String> {
    let d = docker();
    let name = format!("zw-helper-{}", chrono::Utc::now().timestamp_millis());
    let ro_suffix = if read_only { ":ro" } else { "" };
    let mut binds = vec![format!("{root}:/zhiwei-root{ro_suffix}")];
    binds.extend(extra_binds.iter().cloned());
    let config = bollard::models::ContainerCreateBody {
        image: Some(image.to_string()),
        entrypoint: Some(vec!["sh".into(), "-c".into()]),
        cmd: Some(vec![script.to_string()]),
        user: Some("0".into()),
        labels: Some(HashMap::from([("zhiwei.helper".into(), "data-root".into())])),
        host_config: Some(bollard::models::HostConfig {
            binds: Some(binds),
            network_mode: Some("none".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let c = d
        .create_container(
            Some(bollard::query_parameters::CreateContainerOptions { name: Some(name.clone()), platform: String::new() }),
            config,
        )
        .await
        .map_err(|e| format!("{e}"))?
        .id;
    let result = async {
        d.start_container(&c, None).await.map_err(|e| format!("{e}"))?;
        let wait = d.wait_container(&c, None);
        let mut wait = std::pin::pin!(wait);
        let status = match wait.next().await {
            Some(Ok(s)) => s.status_code,
            // bollard 对「退出码非 0」也走 Err(DockerContainerWaitError)：兜住并附退出码 + 输出尾部
            Some(Err(e)) => {
                let code = if let bollard::errors::Error::DockerContainerWaitError { code, .. } = &e { Some(*code) } else { None };
                let tail = helper_logs_tail(d, &c).await;
                let base = match code {
                    Some(c) => format!("辅助容器退出码 {c}"),
                    None => format!("{e}"),
                };
                return Err(if tail.is_empty() { base } else { format!("{base}，输出尾部：{tail}") });
            }
            None => return Err("辅助容器无退出码".into()),
        };
        if status != 0 {
            let tail = helper_logs_tail(d, &c).await;
            return Err(format!("辅助容器退出码 {status}，输出尾部：{tail}"));
        }
        Ok(())
    }
    .await;
    let _ = d
        .remove_container(&c, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() }))
        .await;
    result
}

/// 确保共享目录存在且 abc 可读写（P0 全局共享目录）。
pub async fn ensure_shared_dir(path: &str, image: &str) -> Result<(), String> {
    if path.is_empty() || shared_ro() {
        return Ok(());
    }
    let safe_uid = if puid().chars().all(|c| c.is_ascii_digit()) { puid() } else { "1000".into() };
    let safe_gid = if pgid().chars().all(|c| c.is_ascii_digit()) { pgid() } else { "1000".into() };
    run_data_root_helper(path, image, &format!("mkdir -p /zhiwei-root && chown {safe_uid}:{safe_gid} /zhiwei-root"), false).await
}

/// 确保应用数据卷存在；ZW_DATA_ROOT 未设时 Docker 自动创建默认命名卷。
pub async fn ensure_instance_volume(inst: &AppRecord, image: &str) -> Result<(), String> {
    if data_root_raw().is_empty() || !is_volume_name(&inst.volume_name) {
        return Ok(());
    }
    if docker().inspect_volume(&inst.volume_name).await.is_ok() {
        return Ok(()); // 卷已存在（旧应用/重启/自愈）：绝不碰
    }
    resolve_data_root().await?;
    let root = data_root().ok_or_else(|| format!("ZW_DATA_ROOT={} 不可用", data_root_raw()))?;
    let dir = format!("{root}/{}", inst.volume_name);
    let safe_uid = if puid().chars().all(|c| c.is_ascii_digit()) { puid() } else { "1000".into() };
    let safe_gid = if pgid().chars().all(|c| c.is_ascii_digit()) { pgid() } else { "1000".into() };
    run_data_root_helper(
        &root,
        image,
        &format!("mkdir -p /zhiwei-root/{} && chown {safe_uid}:{safe_gid} /zhiwei-root/{}", inst.volume_name, inst.volume_name),
        false,
    )
    .await?;
    create_bind_volume(&inst.volume_name, &root).await?;
    journal::append_instance(&inst.id, &format!("数据目录：宿主 {dir}（ZW_DATA_ROOT）"));
    journal::append_panel("INFO", &format!("应用 {} 的数据目录建在宿主 {dir}", inst.id));
    Ok(())
}

/// 在数据根下创建同名 bind 卷（ensure/migrate 共用）。
async fn create_bind_volume(volume_name: &str, root: &str) -> Result<(), String> {
    let dir = format!("{root}/{volume_name}");
    docker()
        .create_volume(VolumeCreateRequest {
            name: Some(volume_name.to_string()),
            driver: Some("local".into()),
            driver_opts: Some(HashMap::from([
                ("type".into(), "none".into()),
                ("o".into(), "bind".into()),
                ("device".into(), dir),
            ])),
            labels: Some(HashMap::from([("zhiwei.data-root".into(), root.to_string())])),
            cluster_volume_spec: None,
        })
        .await
        .map_err(|e| format!("准备数据目录失败：{e}"))?;
    Ok(())
}

/// 数据目录迁移的复制脚本（在应用镜像内以 root 运行，`src` 为原卷只读挂载，`dst` 为数据根下的目标目录）。
///
/// 为什么不能只 `cp -a`：fnOS 的 /vol3（ext4 + trimacl）上容器内 `cp -a` 复制到宿主目录后
/// 权限位并不保留，会退化成目标目录权限（实测 600 变 755，私有数据库/凭据在宿主上全局可读）。
/// 因此在复制之后按源路径逐项 `chmod --reference` 回填，并在换卷前逐项校验条目数与权限位；
/// 任何不一致都以非零码退出，此时原卷尚未删除，可安全重试。
pub(crate) fn migration_helper_script(src: &str, dst: &str) -> String {
    const TEMPLATE: &str = r#"set -eu
SRC="__SRC__"
DST="__DST__"
mkdir -p "$DST"
chmod --reference="$SRC" "$DST" || { echo "chmod failed: root dir"; exit 8; }
cp -a "$SRC/." "$DST/"
find "$SRC" -mindepth 1 ! -type l | while IFS= read -r s; do
  r=${s#"$SRC"}
  chmod --reference="$s" "$DST$r" || { echo "chmod failed: $r"; exit 8; }
done
a=$(find "$SRC" | wc -l)
b=$(find "$DST" | wc -l)
if [ "$a" -le 0 ] || [ "$a" != "$b" ]; then
  echo "entry count mismatch: src=$a dst=$b"; exit 9
fi
find "$SRC" -mindepth 1 ! -type l | while IFS= read -r s; do
  r=${s#"$SRC"}
  m1=$(stat -c %a "$s")
  m2=$(stat -c %a "$DST$r" 2>/dev/null || echo missing)
  if [ "$m1" != "$m2" ]; then
    echo "mode mismatch: $r src=$m1 dst=$m2"; exit 8
  fi
done
echo "migrated entries: $a"
"#;
    TEMPLATE.replace("__SRC__", src).replace("__DST__", dst)
}

/// 把既有应用数据从「Docker 默认命名卷」迁到 ZW_DATA_ROOT 宿主目录（1.3.2 新增；
/// 供 1.3.1 前创建的应用在填入 ZW_DATA_ROOT 后迁移）。
///
/// 崩溃安全序列：停容器 → 复制（原卷全程不动）→ 条目数校验 → 删原卷 →
/// 同名重建 bind 卷 → 恢复原运行状态。删除原卷之前它始终持有完整数据；
/// 删除之后（如面板重启）ensure_instance_volume 也能在下次启动自愈重建 bind 卷，
/// 使用的正是已复制完成的宿主目录——全程不会出现数据只剩一份在危险位置的窗口。
pub async fn migrate_instance_volume(inst: &AppRecord, image: &str) -> Result<(), String> {
    if data_root_raw().is_empty() {
        return Err("面板未设置 ZW_DATA_ROOT，无需迁移".into());
    }
    if !is_volume_name(&inst.volume_name) {
        return Err(format!("数据卷名 {} 不合法", inst.volume_name));
    }
    resolve_data_root().await?;
    let root = data_root().ok_or_else(|| format!("ZW_DATA_ROOT={} 不可用", data_root_raw()))?;
    let vol = &inst.volume_name;
    let info = docker().inspect_volume(vol).await;
    if let Ok(v) = &info {
        if v.labels.contains_key("zhiwei.data-root") {
            return Err("该应用已在用自定义数据目录，无需迁移".into());
        }
    }

    // 0) 原始运行状态（结束时恢复）
    let was_running = crate::docker_shared::inspect_container(&inst.container_name)
        .await
        .map(|c| c.state.as_ref().and_then(|s| s.running) == Some(true))
        .unwrap_or(false);

    // 卷缺失 = 上次迁移已删原卷但未完成建卷（中断续走）：宿主目录里就是已复制的数据
    if info.is_err() {
        let container_exists = crate::docker_shared::inspect_container(&inst.container_name).await.is_some();
        if !container_exists {
            return Err("应用尚未创建（没有数据卷），无需迁移".into());
        }
        journal::append_instance(&inst.id, "数据目录迁移：检测到上次迁移中断（原卷已移除），续走建卷步骤…");
        create_bind_volume(vol, &root).await?;
        journal::append_instance(&inst.id, &format!("数据目录迁移：建卷完成，数据在宿主 {root}/{vol}"));
        journal::append_panel("INFO", &format!("应用 {}（中断续走）数据目录在宿主 {root}/{vol}", inst.name));
        return Ok(());
    }

    // 1) 停容器（数据停止变化，复制是一致快照）
    if was_running {
        journal::append_instance(&inst.id, "数据目录迁移：先停止容器…");
        if let Err(e) = crate::docker_lifecycle::stop_instance(inst).await {
            journal::append_instance(&inst.id, &format!("数据目录迁移：停止容器失败（{e}），应用保持原状态"));
            return Err(format!("停止容器失败：{e}"));
        }
    }
    // 1b) 停止之后任一步失败：先把应用恢复到迁移前的运行状态再返回
    async fn resume_on_fail(
        inst: &AppRecord,
        was_running: bool,
        stage: &str,
        e: String,
    ) -> Result<(), String> {
        if was_running {
            journal::append_instance(&inst.id, &format!("数据目录迁移：{stage}失败（{e}），恢复启动应用…"));
            if let Err(e2) = crate::docker_lifecycle::ensure_running(inst).await {
                journal::append_instance(&inst.id, &format!("数据目录迁移：恢复启动失败：{e2}（可在面板手动点「启动」）"));
            }
        }
        Err(format!("{stage}失败（原卷未受影响，可重试）：{e}"))
    }

    // 2) 复制原卷内容到数据根目录 + 条目数/权限位校验（原卷全程不动，中断可安全重试）
    let script = migration_helper_script("/src", &format!("/zhiwei-root/{vol}"));
    journal::append_instance(&inst.id, "数据目录迁移：复制数据（原卷不动；条目数与权限位校验通过才继续）…");
    if let Err(e) = run_helper_with_binds(&root, image, &script, false, &[format!("{vol}:/src:ro")]).await {
        return resume_on_fail(inst, was_running, "数据复制", e).await;
    }

    // 3) 换卷：删容器（已停止容器仍引用卷，必须先删才能删卷）→ 删原命名卷 → 建 bind 卷 → 重建容器
    if let Err(e) = crate::docker_lifecycle::remove_container_by_id(&inst.container_name).await {
        return resume_on_fail(inst, was_running, "移除应用容器", e).await;
    }
    if let Err(e) = docker()
        .remove_volume(vol, Some(RemoveVolumeOptions { force: true }))
        .await
    {
        // 卷删失败：立即按原配置重建容器（复用原命名卷），数据无损
        let msg = format!("{e}");
        let _ = if was_running {
            crate::docker_lifecycle::run_instance(inst, true).await
        } else {
            crate::docker_lifecycle::recreate_instance_stopped(inst).await
        };
        return resume_on_fail(inst, was_running, "移除原数据卷", format!("{msg}（宿主目录 {root}/{vol} 已是完整副本）")).await;
    }
    if let Err(e) = create_bind_volume(vol, &root).await {
        // bind 卷建失败：原卷已删但数据完整在宿主目录；绝不重建容器指向空卷，等重试续走建卷
        journal::append_instance(&inst.id, &format!("数据目录迁移：建 bind 卷失败（{e}）。数据已完整保存在宿主 {root}/{vol}，应用容器暂缺，重新点「迁移」将续走建卷并恢复应用。"));
        return Err(format!("创建 bind 卷失败（原卷已删除，数据安全在宿主目录 {root}/{vol}；重新迁移可续走）：{e}"));
    }
    let rebuild_res = if was_running {
        crate::docker_lifecycle::run_instance(inst, true).await
    } else {
        journal::append_instance(&inst.id, "数据目录迁移：重建容器（迁移前未运行：保持停止，不启动）…");
        crate::docker_lifecycle::recreate_instance_stopped(inst).await
    };
    if let Err(e) = rebuild_res {
        // 容器重建失败：bind 卷已在，数据无损
        journal::append_instance(&inst.id, &format!("数据目录迁移：容器重建失败（{e}）。数据卷已指向宿主 {root}/{vol}，重试迁移或面板「重建」可恢复。"));
        return Err(format!("重建应用容器失败（数据已在新目录，无损）：{e}"));
    }
    journal::append_instance(&inst.id, &format!("数据目录迁移：换卷完成，数据现位于宿主 {root}/{vol}"));
    journal::append_panel("INFO", &format!("应用 {} 数据目录已迁移到宿主 {root}/{vol}", inst.name));
    Ok(())
}

/// 删除数据卷；bind 型卷连带删除宿主目录（"清除数据"的完整语义）。
pub async fn remove_volume_with_data(name: &str) -> Result<(), String> {
    let mut root = String::new();
    if let Ok(info) = docker().inspect_volume(name).await {
        if let Some(r) = info.labels.get("zhiwei.data-root") {
            root = parse_data_root(r).unwrap_or_default();
        }
    }
    docker()
        .remove_volume(name, Some(RemoveVolumeOptions { force: true }))
        .await
        .map_err(|e| format!("{e}"))?;
    if root.is_empty() || !is_volume_name(name) {
        return Ok(());
    }
    match run_data_root_helper(&root, &wechat_image(), &format!("rm -rf /zhiwei-root/{name}"), false).await {
        Ok(()) => journal::append_panel("INFO", &format!("已删除宿主数据目录 {root}/{name}")),
        Err(e) => journal::append_panel("WARN", &format!("宿主数据目录 {root}/{name} 未能自动删除（{e}），可手动删除")),
    }
    Ok(())
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 应用数据卷在宿主上的真实可见路径（文件管理深链用）。
pub async fn app_host_data_dir(volume_name: &str) -> Option<String> {
    if !is_volume_name(volume_name) {
        return None;
    }
    let info = docker().inspect_volume(volume_name).await.ok()?;
    if let Some(dev) = info.options.get("device").filter(|d| !d.is_empty()) {
        return Some(dev.clone());
    }
    let mp = info.mountpoint;
    if mp != "/" { Some(mp) } else { None }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
// ---------- 磁盘预检 ----------
/// /data 所在宿主存储池空闲字节（statvfs；读不到返回 None 放行）。
pub fn host_free_bytes() -> Option<u64> {
    let data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    let dir = Path::new(&data).parent().unwrap_or(Path::new("/data"));
    for p in [dir.to_str().unwrap_or("/data"), "/data", "/"] {
        let cpath = std::ffi::CString::new(p).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(cpath.as_ptr(), &mut st) } == 0 {
            return Some(st.f_bsize as u64 * st.f_bavail as u64);
        }
    }
    None
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 建应用前的磁盘余量预检。None=放行；Some(原因)=拒绝。
pub fn disk_precheck_message() -> Option<String> {
    let floor_mb = std::env::var("ZW_DISK_MIN_FREE_MB").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(3000).max(0);
    if floor_mb == 0 {
        return None;
    }
    let floor = (floor_mb * 1024 * 1024) as u64;
    let Some(free) = host_free_bytes() else { return None };
    if free < floor {
        let mb = |n: u64| format!("{}MB", n / 1024 / 1024);
        return Some(format!(
            "宿主存储池余量不足：空闲约 {}，建应用至少需要 {}（镜像 + 数据落盘 + 余量）。清理磁盘，或在 .env 把 ZW_DATA_ROOT 指向更大的盘后重建面板再试。",
            mb(free),
            mb(floor)
        ));
    }
    None
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 描述应用数据卷位置（诊断用）。
pub async fn describe_app_data_volume(name: &str) -> String {
    match docker().inspect_volume(name).await {
        Ok(info) => {
            if info.options.get("o").map(|s| s == "bind").unwrap_or(false) {
                if let Some(dev) = info.options.get("device").filter(|d| !d.is_empty()) {
                    return format!("宿主目录 {dev}");
                }
            }
            format!("Docker 卷 {}", info.mountpoint).trim().to_string()
        }
        Err(_) => "卷尚不存在".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_name_validation() {
        assert!(is_volume_name("zhiwei-app1-data-abc123"));
        assert!(is_volume_name("a-data-x"));
        assert!(!is_volume_name(""));
        assert!(!is_volume_name("-data-abc"));
        assert!(!is_volume_name("zhiwei-data-")); // tail 为空
        assert!(!is_volume_name("zhiwei app-data-x")); // 含空格
        assert!(!is_volume_name("no-suffix"));
    }

    #[test]
    fn data_root_validation() {
        // 1.3.1 修复：白名单此前漏 '/'，合法绝对路径全部被误判
        assert_eq!(parse_data_root("/vol2/1000/zhiwei").as_deref(), Some("/vol2/1000/zhiwei"));
        assert_eq!(parse_data_root("/vol1/zhiwei/").as_deref(), Some("/vol1/zhiwei"));
        assert_eq!(parse_data_root(" /data/zw ").as_deref(), Some("/data/zw"));
        assert_eq!(parse_data_root("/mnt/app.data_1-x").as_deref(), Some("/mnt/app.data_1-x"));
        // 非法输入维持拒绝
        assert_eq!(parse_data_root(""), None);
        assert_eq!(parse_data_root("   "), None);
        assert_eq!(parse_data_root("relative/path"), None);
        assert_eq!(parse_data_root("/has space/x"), None);
        assert_eq!(parse_data_root("/中文/x"), None);
        assert_eq!(parse_data_root("/a/../b"), None);
        assert_eq!(parse_data_root("D:\\zhiwei"), None);
        // 结尾多余斜杠归一；全斜杠清空后为 None
        assert_eq!(parse_data_root("/vol2///").as_deref(), Some("/vol2"));
        assert_eq!(parse_data_root("///"), None);
    }

    #[test]
    fn migration_script_substitutes_paths_and_checks_modes() {
        let s = migration_helper_script("/src", "/zhiwei-root/zhiwei-data-abc123");
        assert!(!s.contains("__SRC__") && !s.contains("__DST__"));
        assert!(s.contains("SRC=\"/src\""));
        assert!(s.contains("DST=\"/zhiwei-root/zhiwei-data-abc123\""));
        // fnOS 丢失权限位的修复：复制后按源路径回填，并在换卷前逐项校验
        assert!(s.contains("chmod --reference=\"$s\" \"$DST$r\""));
        assert!(s.contains("mode mismatch"));
        assert!(s.contains("entry count mismatch"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn migration_script_preserves_modes() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("zw-mig-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(src.join("d700")).unwrap();
        std::fs::create_dir_all(src.join("nested/deep")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        let write_mode = |p: &std::path::Path, mode: u32| {
            std::fs::write(p, b"x").unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        write_mode(&src.join("f600"), 0o600);
        write_mode(&src.join("f640"), 0o640);
        write_mode(&src.join("f644"), 0o644);
        write_mode(&src.join("f755"), 0o755);
        write_mode(&src.join("d700/inner"), 0o600);
        write_mode(&src.join("nested/deep/file"), 0o640);
        std::fs::set_permissions(src.join("d700"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink("f600", src.join("link")).unwrap();

        let script = migration_helper_script(src.to_str().unwrap(), dst.to_str().unwrap());
        let out = std::process::Command::new("sh").arg("-c").arg(&script).output().unwrap();
        assert!(out.status.success(), "script failed: {}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dst.join("f600")), 0o600);
        assert_eq!(mode(&dst.join("f640")), 0o640);
        assert_eq!(mode(&dst.join("f644")), 0o644);
        assert_eq!(mode(&dst.join("f755")), 0o755);
        assert_eq!(mode(&dst.join("d700")), 0o700);
        assert_eq!(mode(&dst.join("d700/inner")), 0o600);
        assert_eq!(mode(&dst.join("nested/deep/file")), 0o640);
        assert_eq!(std::fs::read_link(dst.join("link")).unwrap().to_str(), Some("f600"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
