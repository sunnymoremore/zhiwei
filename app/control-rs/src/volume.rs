//! 数据卷管理（对齐 Node `instances/docker/volume.ts`）。
//!
//! 数据卷 = 容器内 /config（整卷微信会话 + 加密聊天库）。仅系统管理员可访问
//!（admin 已有 docker.sock = 宿主机 root，无新增攻击面）。浏览/改名/移动/删除依赖
//! docker exec（容器需运行中）；上传/解压/下载/备份依赖 getArchive/putArchive。
//! 整卷恢复会停止应用再写入（微信占着库文件时直接覆盖易损坏），完成后恢复原运行态。
use crate::apps::AppRecord;
use crate::docker_shared::{docker, exec_capture, exec_create_stream, inspect_container, with_lifecycle};
use crate::docker_transfer::{
    assert_free_space, download_abs_file, fmt_bytes, friendly_write_error, put_file_stream, upload_tar_to, FileDownload,
};
use crate::journal;
use crate::tar_read::{scan_archive, sniff_archive, ArchiveKind, TarEntry};
use bytes::Bytes;
use futures_util::Stream;
use serde::Serialize;

pub const VOL_ROOT: &str = "/config";
const RESTORE_OLD_PREFIX: &str = ".zw-restore-old-";

/// 相对路径 → 容器内绝对路径；拒绝空字节与 `..` 越界（对齐 safeVolPath）。
pub fn safe_vol_path(rel: &str) -> Result<String, String> {
    let raw = rel.replace('\\', "/");
    if raw.contains('\0') {
        return Err("路径不合法".into());
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err("路径不合法（禁止 ..）".into());
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        Ok(VOL_ROOT.to_string())
    } else {
        Ok(format!("{VOL_ROOT}/{}", parts.join("/")))
    }
}

/// 绝对路径 → 相对根目录的展示路径（根目录返回 ""）。
fn rel_of(abs: &str) -> String {
    if abs == VOL_ROOT {
        String::new()
    } else {
        abs[VOL_ROOT.len() + 1..].to_string()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VolumeItem {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub size: u64,
    pub mtime: i64, // epoch ms
}

/// 列一个目录（一层）；目录/文件混合返回，前端自行排序（对齐 listVolume）。
pub async fn list_volume(container: &str, rel: &str) -> Result<(String, Vec<VolumeItem>), String> {
    let abs = safe_vol_path(rel)?;
    // GNU find -printf: %y type \t %s size \t %T@ mtime \t %f name。走 argv，不经 shell，名字含空格/引号安全。
    let out = exec_capture(container, &["find", &abs, "-maxdepth", "1", "-mindepth", "1", "-printf", "%y\\t%s\\t%T@\\t%f\\n"], "abc").await?;
    let mut entries: Vec<VolumeItem> = Vec::new();
    for line in out.split('\n') {
        if line.is_empty() {
            continue;
        }
        let mut it = line.splitn(4, '\t');
        let y = match it.next() {
            Some(v) => v,
            None => continue,
        };
        let size = it.next().unwrap_or("0").parse::<u64>().unwrap_or(0);
        let mtime = it.next().unwrap_or("0").parse::<f64>().unwrap_or(0.0);
        let name = it.next().unwrap_or("");
        let kind = match y {
            "d" => "dir",
            "f" => "file",
            "l" => "link",
            _ => "other",
        };
        entries.push(VolumeItem { name: name.to_string(), kind: kind.to_string(), size, mtime: (mtime * 1000.0).round() as i64 });
    }
    Ok((rel_of(&abs), entries))
}

/// 新建目录（对齐 volMkdir）。
pub async fn vol_mkdir(container: &str, rel: &str) -> Result<(), String> {
    let abs = safe_vol_path(rel)?;
    if abs == VOL_ROOT {
        return Err("路径不合法".into());
    }
    exec_capture(container, &["mkdir", "-p", &abs], "abc").await.map(|_| ())
}

/// 改名/移动（对齐 volMove）。
pub async fn vol_move(container: &str, from_rel: &str, to_rel: &str) -> Result<(), String> {
    let from = safe_vol_path(from_rel)?;
    let to = safe_vol_path(to_rel)?;
    if from == VOL_ROOT || to == VOL_ROOT {
        return Err("不能移动数据卷根目录".into());
    }
    if from == to {
        return Ok(());
    }
    exec_capture(container, &["mv", "-f", &from, &to], "abc").await.map(|_| ())
}

/// 删除文件/目录（对齐 volDelete）。
pub async fn vol_delete(container: &str, rel: &str) -> Result<(), String> {
    let abs = safe_vol_path(rel)?;
    if abs == VOL_ROOT {
        return Err("不能删除数据卷根目录".into());
    }
    exec_capture(container, &["rm", "-rf", &abs], "abc").await.map(|_| ())
}

/// 上传单个文件到目录（tar 头写 uid/gid 1000，文件属 abc，微信可读）。流式（对齐 volUploadFile）。
pub async fn vol_upload_file(
    container: &str,
    rel: &str,
    name: &str,
    total: u64,
    body: impl Stream<Item = Result<Bytes, String>> + Send + Unpin + 'static,
) -> Result<(), (u16, String)> {
    let dir = safe_vol_path(rel).map_err(|e| (400, e))?;
    put_file_stream(container, &dir, name, total, body).await
}

/// 下载单个文件（对齐 volDownloadFile）。
pub async fn vol_download_file(container: &str, rel: &str) -> Result<FileDownload, String> {
    let abs = safe_vol_path(rel)?;
    if abs == VOL_ROOT {
        return Err("不能下载整个根目录，请用整卷备份".into());
    }
    download_abs_file(container, &abs).await
}

#[derive(Debug, Clone)]
pub struct ArchiveInfo {
    pub gzip: bool,
    pub bytes: u64,
    /// 提取后的顶层条目名（用于修复属主）；条目过多时为 None。
    pub tops: Option<Vec<String>>,
}

/// 完整校验已落盘的上传压缩包（对齐 volCheckArchive）：格式正确、未截断、gzip 完好、
/// 路径不出目标目录、无设备文件；整卷恢复额外要求所有条目在 config/ 下。
/// 返回解压后普通文件总字节数，用于预检目标磁盘余量。
pub fn vol_check_archive(path: &str, mode: &str) -> Result<ArchiveInfo, String> {
    let kind = sniff_archive(path).map_err(|e| format!("不是 .tar / .tar.gz 压缩包（或文件已损坏）：{e}"))?;
    if kind == ArchiveKind::Zip {
        return Err("暂不支持 zip，请打包成 .tar 或 .tar.gz 后再上传".into());
    }
    if kind == ArchiveKind::Other {
        return Err("不是 .tar / .tar.gz 压缩包（或文件已损坏）".into());
    }
    let gzip = kind == ArchiveKind::Gzip;
    let mut entries = 0u64;
    let mut bytes = 0u64;
    let mut tops: Vec<String> = Vec::new();
    let mut many_tops = false;
    scan_archive(path, gzip, &mut |e: &TarEntry| {
        entries += 1;
        let segs: Vec<&str> = e.name.split('/').filter(|x| !x.is_empty() && *x != ".").collect();
        if !segs.is_empty() && !many_tops {
            if tops.len() < 200 {
                tops.push(segs[0].to_string());
            } else {
                many_tops = true;
                tops.clear();
            }
        }
        if segs.contains(&"..") || (e.typeflag == b'1' && e.linkname.split('/').any(|x| x == "..")) {
            return Err(format!("压缩包里有越出目标目录的路径（{}），已拒绝", e.name));
        }
        if e.typeflag == b'3' || e.typeflag == b'4' || e.typeflag == b'6' {
            return Err(format!("压缩包里有设备文件或管道（{}），已拒绝", e.name));
        }
        if mode == "restore" && segs.first().map(|s| *s) != Some("config") {
            return Err(format!(
                "这不是本系统导出的整卷备份：「{}」不在 config/ 目录下。要导入别处的数据请用「上传并解压」",
                e.name
            ));
        }
        bytes += e.size;
        Ok(())
    })
    .map_err(|e| format!("扫描压缩包失败：{e}"))?;
    if entries == 0 {
        return Err("压缩包是空的".into());
    }
    Ok(ArchiveInfo { gzip, bytes, tops: if many_tops { None } else { Some(tops) } })
}

/// 打开本地 tar/tar.gz 为字节流（供 putArchive 流式写入；对齐 openTarStream）。
/// 后台线程顺序读文件（gzip 解压），经 mpsc 供给，不整读内存。
pub fn open_tar_stream(path: &str, gzip: bool) -> impl Stream<Item = Result<Bytes, String>> + Send + 'static {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, String>>(8);
    let path = path.to_string();
    std::thread::spawn(move || {
        use std::io::Read;
        let result = (|| -> Result<(), String> {
            let file = std::fs::File::open(&path).map_err(|e| format!("打开压缩包失败：{e}"))?;
            let mut reader: Box<dyn Read> = if gzip {
                Box::new(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))
            } else {
                Box::new(std::io::BufReader::new(file))
            };
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = reader.read(&mut buf).map_err(|e| format!("读取压缩包失败：{e}"))?;
                if n == 0 {
                    break;
                }
                if tx.blocking_send(Ok(Bytes::copy_from_slice(&buf[..n]))).is_err() {
                    break;
                }
            }
            Ok(())
        })();
        if let Err(e) = result {
            let _ = tx.blocking_send(Err(e));
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(rx)
}

/// 上传压缩包并解压进目录（PC 微信数据迁移；对齐 volExtractArchive）。
/// 先建目录 + 预检余量，再流式写入；写完后 chown 已解压内容给 abc（-h 只改符号链接本身）。
pub async fn vol_extract_archive(container: &str, rel: &str, archive_path: &str, info: &ArchiveInfo) -> Result<(), String> {
    let dir = safe_vol_path(rel)?;
    exec_capture(container, &["mkdir", "-p", &dir], "abc").await.map_err(|e| friendly_write_error(&e).1)?;
    assert_free_space(container, &dir, info.bytes).await.map_err(|(_, m)| m)?;
    // 同型修正：archive 直接解包进 bind 目录不可靠——先把压缩包**文件本身**放进可写层
    // /tmp（open_tar_stream(gzip=false) 取原始字节，wrap 成单条目 tar，docker 解包装出该文件），
    // 再 `tar -xf`（自动识别 gzip）解到目标目录。写/解两步均校验，错误一律上抛。
    let stage_name = "zw-extract-stage.tar";
    let stage = format!("/tmp/{stage_name}");
    let raw = std::fs::metadata(archive_path).map(|m| m.len()).unwrap_or(info.bytes);
    let archive_bytes = open_tar_stream(archive_path, false);
    let wrapper = crate::tar::wrap_file_stream(stage_name, raw, futures_util::StreamExt::map(archive_bytes, |r| r.map_err(|e| e.to_string())));
    upload_tar_to(container, "/tmp", wrapper).await.map_err(|e| friendly_write_error(&e).1)?;
    exec_capture(container, &["sh", "-c", &format!("test -s {stage}")], "abc")
        .await.map_err(|e| format!("压缩包未写入容器（docker 解包异常）：{e}"))?;
    exec_capture(container, &["tar", "-xf", &stage, "-C", &dir], "abc")
        .await.map_err(|e| friendly_write_error(&e).1)?;
    // 属主修复：归档里记录的 uid/gid 可能是 NAS root / Mac 501，应用以 abc 运行写不进。
    let own: Vec<&str> = vec!["chown", "-R", "-h", "abc:abc", "--"];
    let run: Option<Vec<String>> = match &info.tops {
        Some(tops) => {
            let paths: Vec<String> = tops
                .iter()
                .filter(|t| !(dir == VOL_ROOT && t.as_str() == ".zw-machine-id"))
                .map(|t| format!("{dir}/{t}"))
                .collect();
            if paths.is_empty() {
                None
            } else {
                Some(paths)
            }
        }
        None => {
            if dir == VOL_ROOT {
                // 顶层条目过多：chown 整个卷根除机器标识外的一切
                Some(vec![
                    "find".into(),
                    VOL_ROOT.into(),
                    "-mindepth".into(),
                    "1".into(),
                    "-maxdepth".into(),
                    "1".into(),
                    "!".into(),
                    "-name".into(),
                    ".zw-machine-id".into(),
                    "-exec".into(),
                    "chown".into(),
                    "-R".into(),
                    "-h".into(),
                    "abc:abc".into(),
                    "{}".into(),
                    "+".into(),
                ])
            } else {
                Some(vec![dir.clone()])
            }
        }
    };
    if let Some(run) = run {
        let cmd: Vec<&str> = if run[0] == "find" {
            // 顶层条目过多且为卷根：find ... -exec chown -R -h abc:abc {} +
            run.iter().map(|s| s.as_str()).collect()
        } else {
            // 顶层路径列表（或单个目录）：chown -R -h abc:abc -- <paths...>
            let mut v: Vec<&str> = own;
            for p in &run {
                v.push(p.as_str());
            }
            v
        };
        exec_capture(container, &cmd, "root").await.map_err(|e| {
            format!("文件已解压，但没能把属主改成应用用户（{e}），应用可能改不了这些文件，请重试")
        })?;
    }
    Ok(())
}

/// 整卷备份：流式 /config 为 tar.gz（条目前缀 config/，恢复到容器根即落回 /config）。
/// 对齐 volBackupStream；用容器内 `tar -C / -czf - config` 生成（与 getArchive 同语义）。
pub async fn vol_backup_stream(container: &str) -> Result<FileDownload, String> {
    let stream = exec_create_stream(container, &["tar", "-C", "/", "-czf", "-", "config"], "root").await?;
    Ok(FileDownload { size: 0, stream })
}

// ---------- 整卷恢复（helper 容器 + 恢复日志，对齐 volRestoreArchive） ----------

type RestorePhase = &'static str; // "moving" | "writing" | "cleanup"

fn restore_journal_path() -> std::path::PathBuf {
    crate::config::Config::from_env().data_dir.join("restore-journal.json")
}

fn read_restore_journal() -> std::collections::HashMap<String, (String, RestorePhase)> {
    let path = restore_journal_path();
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return std::collections::HashMap::new(),
    };
    let parsed: serde_json::Value = serde_json::from_str(&content).unwrap_or(serde_json::Value::Null);
    let mut out = std::collections::HashMap::new();
    if let Some(map) = parsed.as_object() {
        for (id, v) in map {
            if let (Some(old), Some(phase)) = (v.get("old").and_then(|x| x.as_str()), v.get("phase").and_then(|x| x.as_str())) {
                let phase_static: RestorePhase = match phase {
                    "moving" => "moving",
                    "cleanup" => "cleanup",
                    _ => "writing",
                };
                out.insert(id.clone(), (old.to_string(), phase_static));
            }
        }
    }
    out
}

fn set_restore_phase(inst_id: &str, entry: Option<(&str, RestorePhase)>) {
    let path = restore_journal_path();
    let mut j = read_restore_journal();
    match entry {
        Some((old, phase)) => {
            j.insert(inst_id.to_string(), (old.to_string(), phase));
        }
        None => {
            j.remove(inst_id);
        }
    }
    let result = (|| -> std::io::Result<()> {
        if j.is_empty() {
            let _ = std::fs::remove_file(&path);
            return Ok(());
        }
        let obj: serde_json::Value = serde_json::Value::Object(
            j.iter()
                .map(|(k, (old, phase))| (k.clone(), serde_json::json!({ "old": old, "phase": phase })))
                .collect(),
        );
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string(&obj).unwrap_or_default())?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    })();
    let _ = result; // 记日志失败不影响恢复本身，但中断后无法自动收尾
}

/// helper 容器：应用镜像（本机必有）、不跑业务、无网络、只挂应用数据卷。
async fn start_restore_helper(container_name: &str, image: &str) -> Result<String, String> {
    let d = docker();
    let name = format!("zw-restore-{container_name}");
    let _ = d
        .remove_container(&name, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() }))
        .await;
    let config = bollard::models::ContainerCreateBody {
        image: Some(image.to_string()),
        entrypoint: Some(vec!["sleep".into()]),
        cmd: Some(vec!["infinity".into()]),
        user: Some("0".into()),
        labels: Some(std::collections::HashMap::from([("zhiwei.helper".into(), "restore".into())])),
        host_config: Some(bollard::models::HostConfig {
            volumes_from: Some(vec![container_name.to_string()]),
            network_mode: Some("none".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let id = d
        .create_container(
            Some(bollard::query_parameters::CreateContainerOptions { name: Some(name.clone()), platform: String::new() }),
            config,
        )
        .await
        .map_err(|e| format!("创建恢复辅助容器失败：{e}"))?
        .id;
    if let Err(e) = d.start_container(&id, None).await {
        let _ = d.remove_container(&id, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() })).await;
        return Err(format!("启动恢复辅助容器失败：{e}"));
    }
    Ok(id)
}

const SH_MOVE_ASIDE: &str = "set -e; cd /config; mkdir -p -- \"$1\"; find . -mindepth 1 -maxdepth 1 ! -name '.zw-restore-old-*' -exec mv -t \"$1\" -- {} +";
const SH_MOVE_BACK: &str = "set -e; cd /config; [ -d \"$1\" ] || exit 0
  if [ \"$2\" = 1 ]; then find . -mindepth 1 -maxdepth 1 ! -name '.zw-restore-old-*' -exec rm -rf -- {} +; fi
  find \"$1\" -mindepth 1 -maxdepth 1 -exec mv -t . -- {} +
  rmdir -- \"$1\"";
const SH_FINISH: &str = "cd /config
  if [ ! -e .zw-machine-id ] && [ -e \"$1/.zw-machine-id\" ]; then mv -- \"$1/.zw-machine-id\" . && echo kept; fi
  rm -rf -- \"$1\"";

async fn sh_in_helper(helper: &str, script: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd: Vec<&str> = vec!["sh", "-c", script, "sh"];
    cmd.extend_from_slice(args);
    exec_capture(helper, &cmd, "0").await
}

/// 整卷恢复：先挪开现有 /config 内容到 .zw-restore-old-<ts>（同卷 rename，不加空间），
/// 备份写完后删除；写失败则清掉半写数据并挪回。停应用再写，写完后恢复运行态。
/// 与重启/升级/自愈共用同一生命周期锁（with_lifecycle）。
pub async fn vol_restore_archive(
    inst: &AppRecord,
    archive_path: &str,
    info: &ArchiveInfo,
    on_stage: &std::sync::Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<(), String> {
    with_lifecycle(&inst.id, async move {
        let d = docker();
        let state = inspect_container(&inst.container_name).await.ok_or_else(|| "应用容器不存在：请先在卡片上启动一次应用，再恢复".to_string())?;
        let image = state.image.clone().ok_or_else(|| "无法获取应用镜像".to_string())?;
        let helper = start_restore_helper(&inst.container_name, &image).await?;
        let (result, was_running) = do_restore_core(inst, &helper, archive_path, info, on_stage).await;
        let _ = d.remove_container(&helper, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() })).await;
        if was_running {
            on_stage("启动应用");
            if let Err(e) = d.start_container(&inst.container_name, None).await {
                if !e.to_string().contains("304") {
                    journal::append_instance(&inst.id, &format!("整卷恢复后启动应用失败：{e}"));
                }
            }
        }
        result
    })
    .await
}

/// 恢复核心（停止应用 → restoreInHelper），返回 (结果, 是否需重启应用)。
async fn do_restore_core(
    inst: &AppRecord,
    helper: &str,
    archive_path: &str,
    info: &ArchiveInfo,
    on_stage: &std::sync::Arc<dyn Fn(&str) + Send + Sync>,
) -> (Result<(), String>, bool) {
    let d = docker();
    let state = inspect_container(&inst.container_name).await;
    let mut was_running = false;
    let result = match state {
        Some(st) if st.state.as_ref().and_then(|s| s.running) == Some(true) => {
            on_stage("检查空间");
            let df = sh_in_helper(helper, "df -Pk /config", &["0"]).await.unwrap_or_default();
            let free_kb = df.trim().lines().next_back().and_then(|l| l.split_whitespace().nth(3)).and_then(|v| v.parse::<u64>().ok());
            let need = info.bytes + 64 * 1024 * 1024;
            if let Some(free_kb) = free_kb {
                if need > free_kb * 1024 {
                    return (Err(format!(
                        "应用数据盘空间不足：恢复时现有数据要等备份写完才删，需要约 {} 空闲，只剩 {}",
                        fmt_bytes(need),
                        fmt_bytes(free_kb * 1024)
                    )), false);
                }
            }
            on_stage("停止应用");
            match d.stop_container(&inst.container_name, Some(bollard::query_parameters::StopContainerOptions { signal: None, t: Some(10) })).await {
                Ok(_) => {}
                Err(e) if e.to_string().contains("304") => {}
                Err(e) => return (Err(format!("停止应用失败：{e}")), false),
            }
            was_running = true;
            journal::append_instance(&inst.id, "整卷恢复：已停止应用");
            restore_in_helper(inst, helper, archive_path, info, on_stage).await
        }
        _ => restore_in_helper(inst, helper, archive_path, info, on_stage).await,
    };
    (result, was_running)
}

async fn restore_in_helper(
    inst: &AppRecord,
    helper: &str,
    archive_path: &str,
    info: &ArchiveInfo,
    on_stage: &std::sync::Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<(), String> {
    let old = format!(
        "{RESTORE_OLD_PREFIX}{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%S").to_string().replace("-", "").replace(":", "")
    );

    on_stage("挪开现有数据");
    set_restore_phase(&inst.id, Some((&old, "moving")));
    if let Err(e) = sh_in_helper(helper, SH_MOVE_ASIDE, &[&old]).await {
        return restore_rollback(inst, helper, &old, false, &e, on_stage).await; // 只挪了一部分：挪回已挪的（无新数据需清理）
    }
    journal::append_instance(&inst.id, &format!("整卷恢复：原来的数据已挪到 /config/{old}，开始写入备份"));
    on_stage("写入数据");
    set_restore_phase(&inst.id, Some((&old, "writing")));
    let tar = open_tar_stream(archive_path, info.gzip);
    if let Err(e) = upload_tar_to(helper, "/", tar).await {
        return restore_rollback(inst, helper, &old, true, &e, on_stage).await;
    }
    on_stage("清理旧数据");
    set_restore_phase(&inst.id, Some((&old, "cleanup")));
    let kept = match sh_in_helper(helper, SH_FINISH, &[&old]).await {
        Ok(v) => Some(v),
        Err(e) => {
            journal::append_instance(&inst.id, &format!("整卷恢复：备份已写入，但删除旧数据 /config/{old} 失败，可以在「数据卷」里手动删除：{e}"));
            None
        }
    };
    set_restore_phase(&inst.id, None);
    if let Some(kept) = kept {
        let suffix = if kept.contains("kept") { "（备份里没有设备标识，沿用原来的）" } else { "" };
        journal::append_instance(&inst.id, &format!("整卷恢复：备份已写入，原来的数据已删除{suffix}"));
    }
    Ok(())
}

/// 恢复失败回滚：挪回挪开的数据（写失败时先清半写数据）；挪不回则交给人工。
async fn restore_rollback(
    inst: &AppRecord,
    helper: &str,
    old: &str,
    clean: bool,
    cause: &str,
    on_stage: &std::sync::Arc<dyn Fn(&str) + Send + Sync>,
) -> Result<(), String> {
    let (_, why) = friendly_write_error(cause);
    on_stage("恢复失败，正在挪回原来的数据");
    match sh_in_helper(helper, SH_MOVE_BACK, &[old, if clean { "1" } else { "0" }]).await {
        Ok(_) => {
            set_restore_phase(&inst.id, None);
            journal::append_instance(&inst.id, &format!("整卷恢复失败（{why}），已挪回原来的数据"));
            Err(format!("恢复失败：{why}。已还原成恢复前的数据"))
        }
        Err(e) => {
            set_restore_phase(&inst.id, None);
            journal::append_instance(&inst.id, &format!("整卷恢复失败（{why}），原来的数据没能自动挪回，还在 /config/{old}：{e}"));
            Err(format!("恢复失败：{why}。原来的数据没能自动挪回，还在数据卷的 {old} 目录里，可以在「数据卷」里把里面的内容移回根目录"))
        }
    }
}

/// 面板启动时清空上传暂存目录 `.upload-tmp`（对齐 Node `cleanSpoolDir`：`rmSync(SPOOL_DIR, recursive,force)`）。
/// 启动瞬间无在途上传，整删安全；失败非致命（目录可能不存在）。
pub fn clean_spool_dir() {
    let spool = crate::config::Config::from_env().data_dir.join(".upload-tmp");
    let _ = std::fs::remove_dir_all(&spool);
}

/// 面板启动时收尾上次被打断的整卷恢复（对齐 recoverInterruptedRestores）。
/// 清掉遗留 helper 容器（否则一直占着数据卷），再按恢复日志挪回/清理半写数据。
pub async fn recover_interrupted_restores(apps: &crate::apps::AppStore) {
    let d = docker();
    let list = match d
        .list_containers(Some(bollard::query_parameters::ListContainersOptions {
            all: true,
            filters: Some(std::collections::HashMap::from([("label".to_string(), vec!["zhiwei.helper=restore".to_string()])])),
            ..Default::default()
        }))
        .await
    {
        Ok(l) => l,
        Err(_) => return, // Docker 不可达：无可收尾，下次启动再试
    };
    for c in list {
        if let Some(id) = c.id.as_deref() {
            let _ = d
                .remove_container(id, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() }))
                .await;
        }
    }
    let instances = apps.list();
    for (id, (old, phase)) in read_restore_journal() {
        let inst = instances.iter().find(|i| i.id == id).cloned();
        let valid = inst.is_some() && old.starts_with(RESTORE_OLD_PREFIX) && !old.contains('/');
        if !valid {
            set_restore_phase(&id, None);
            continue;
        }
        let inst = inst.unwrap();
        let what = if phase == "cleanup" { "删掉了旧数据，恢复已完成" } else { "挪回了恢复前的数据" };
        let (inst_name, inst_id) = (inst.name.clone(), inst.id.clone());
        match finish_interrupted(inst, &old, phase).await {
            Ok(()) => {
                journal::append_panel("WARN", &format!("应用「{inst_name}」(id={inst_id}) 上次整卷恢复被面板重启打断，已{what}"));
                journal::append_instance(&inst_id, &format!("整卷恢复被面板重启打断，已{what}"));
            }
            Err(e) => {
                journal::append_panel(
                    "ERROR",
                    &format!(
                        "应用「{inst_name}」(id={inst_id}) 上次整卷恢复被面板重启打断，自动收尾失败：{e}。恢复前的数据在它数据卷里的 {old} 目录"
                    ),
                );
            }
        }
        set_restore_phase(&inst_id, None);
    }
}

async fn finish_interrupted(inst: AppRecord, old: &str, phase: &str) -> Result<(), String> {
    let d = docker();
    let state = inspect_container(&inst.container_name).await.ok_or_else(|| "容器不存在".to_string())?;
    if state.state.as_ref().and_then(|s| s.running) == Some(true) {
        let _ = d.stop_container(&inst.container_name, Some(bollard::query_parameters::StopContainerOptions { signal: None, t: Some(10) })).await;
    }
    let image = state.image.clone().ok_or_else(|| "无法获取应用镜像".to_string())?;
    let helper = start_restore_helper(&inst.container_name, &image).await?;
    let result = if phase == "cleanup" {
        sh_in_helper(&helper, SH_FINISH, &[old]).await.map(|_| ())
    } else {
        sh_in_helper(&helper, SH_MOVE_BACK, &[old, if phase == "writing" { "1" } else { "0" }]).await.map(|_| ())
    };
    let _ = d.remove_container(&helper, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() })).await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_vol_path_rejects_escape() {
        assert_eq!(safe_vol_path("").unwrap(), "/config");
        assert_eq!(safe_vol_path("a/b").unwrap(), "/config/a/b");
        assert_eq!(safe_vol_path("./a//b/").unwrap(), "/config/a/b");
        assert!(safe_vol_path("..").is_err());
        assert!(safe_vol_path("a/../../etc").is_err());
        assert!(safe_vol_path("a\0b").is_err());
        assert!(safe_vol_path("a\\..\\b").is_err()); // 反斜杠归一分隔
    }

    #[test]
    fn rel_of_roundtrip() {
        assert_eq!(rel_of("/config"), "");
        assert_eq!(rel_of("/config/a"), "a");
        assert_eq!(rel_of("/config/sub/b"), "sub/b");
    }

    #[test]
    fn vol_check_archive_rejects_zip_and_bad() {
        let dir = std::env::temp_dir().join(format!("zw-volchk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 非 tar：写入随机字节
        let junk = dir.join("junk.bin");
        std::fs::write(&junk, b"not a tarball at all").unwrap();
        assert!(vol_check_archive(junk.to_str().unwrap(), "extract").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
