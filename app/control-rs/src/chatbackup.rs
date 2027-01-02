//! 聊天备份（全量 + 增量；对齐 Node `instances/chatbackup.ts`）。
//!
//! 聊天库是 SQLCipher 加密的，文件只能原样备份（无法读内容）；恢复依赖 .zw-machine-id。
//! 一致性靠「冻结应用进程」：备份前 SIGSTOP 主进程（停 DB 写 → 一致 db+wal 快照，不触发自启），
//! 打包后 SIGCONT 恢复。容器全程运行（docker exec 仍可用），应用只停几秒。
//! 增量粒度是文件 mtime+size（加密库上无法做页级 diff）。产物落在面板数据盘
//! `<data_dir>/chat-backups/<appId>/`（对齐 Node ZW_CHAT_BACKUP_DIR）。
use crate::apps::AppRecord;
use crate::docker_shared::{docker, exec_capture, inspect_container};
use crate::docker_transfer::upload_tar_to;
use crate::journal;
use chrono::{Datelike, Timelike};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

const TARGETS_WECHAT: [&str; 4] = ["xwechat_files", ".xwechat", ".zw-machine-id", "Desktop"];
const TARGETS_QQ: [&str; 1] = [".config/QQ"];
const PROCS_WECHAT: [&str; 1] = ["wechat"];
const PROCS_QQ: [&str; 1] = ["qq"];

pub type BackupKind = &'static str; // "full" | "inc"

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRec {
    pub p: String, // /config 相对路径
    pub m: i64,    // mtime 秒
    pub s: u64,    // 字节
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub id: String,
    pub kind: String,
    pub file: String,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
    pub bytes: u64,
    #[serde(rename = "fileCount")]
    pub file_count: u64,
    /// 备份完成时的全量文件快照 { path: [mtime秒, size字节] }
    pub map: HashMap<String, (i64, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chain {
    pub version: u8,
    #[serde(rename = "appType", default)]
    pub app_type: String,
    pub entries: Vec<BackupEntry>,
}

impl Chain {
    fn empty() -> Self {
        Self { version: 1, app_type: String::new(), entries: Vec::new() }
    }
}

pub struct BackupResult {
    pub entry: BackupEntry,
    pub skipped: bool,
}

fn backup_root() -> PathBuf {
    std::env::var("ZW_CHAT_BACKUP_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/data/chat-backups"))
}

fn backup_dir(inst_id: &str) -> PathBuf {
    backup_root().join(inst_id)
}

fn chain_path(inst_id: &str) -> PathBuf {
    backup_dir(inst_id).join("chain.json")
}

fn read_chain(inst_id: &str) -> Chain {
    let p = chain_path(inst_id);
    let content = match std::fs::read_to_string(&p) {
        Ok(c) => c,
        Err(_) => return Chain::empty(),
    };
    serde_json::from_str::<Chain>(&content)
        .ok()
        .filter(|c| c.version == 1)
        .unwrap_or_else(|| Chain::empty())
}

fn write_chain(inst_id: &str, chain: &Chain) {
    let dir = backup_dir(inst_id);
    let _ = std::fs::create_dir_all(&dir);
    let p = chain_path(inst_id);
    let tmp = p.with_extension(format!("tmp-{}", crate::apps::random_hex(4)));
    if std::fs::write(&tmp, serde_json::to_string(chain).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

fn targets_for(kind: &str) -> &'static [&'static str] {
    match kind {
        "qq" => &TARGETS_QQ,
        _ => &TARGETS_WECHAT,
    }
}

fn procs_for(kind: &str) -> &'static [&'static str] {
    match kind {
        "qq" => &PROCS_QQ,
        _ => &PROCS_WECHAT,
    }
}

// ---------- 冻结应用（SIGSTOP/SIGCONT，对齐 freezeApp） ----------
/// 冻结主进程；返回冻结标志与恢复闭包（无论成败调用方必须执行）。
async fn freeze_app(container: &str, kind: &str) -> Result<(bool, Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>), String> {
    let procs = procs_for(kind);
    let mut frozen = false;
    for name in procs {
        let cmd = format!("pgrep -x {name} >/dev/null 2>&1 && pkill -STOP -x {name} && echo yes || echo no");
        if let Ok(r) = exec_capture(container, &["sh", "-c", &cmd], "root").await {
            if r.trim() == "yes" {
                frozen = true;
            }
        }
    }
    let container_owned = container.to_string();
    let resume: Arc<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync> = Arc::new(move || {
        let procs = procs.to_vec();
        let c = container_owned.clone();
        Box::pin(async move {
            for name in procs {
                let cmd = format!("pkill -CONT -x {name} 2>/dev/null || true");
                let _ = exec_capture(&c, &["sh", "-c", &cmd], "root").await;
            }
        })
    });
    Ok((frozen, resume))
}

// ---------- 枚举 / 快照 / 差异（对齐 enumerateFiles / snapshot / diffFiles） ----------
async fn enumerate_files(container: &str, kind: &str) -> Result<Vec<FileRec>, String> {
    let mut sh = String::from("find");
    for t in targets_for(kind) {
        sh.push_str(&format!(" /config/{t}"));
    }
    // 目标目录缺失（例如恢复到早期备份后某个目录还不存在）不应让整个枚举失败
    sh.push_str(" -type f -printf '%p\\t%T@\\t%s\\n' 2>/dev/null; true");
    let out = exec_capture(container, &["sh", "-c", &sh], "root").await?;
    let mut recs: Vec<FileRec> = Vec::new();
    for line in out.split('\n') {
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.splitn(3, '\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let path = parts[0].strip_prefix("/config/").unwrap_or(parts[0]).to_string();
        let mtime = parts[1].parse::<f64>().unwrap_or(0.0).floor() as i64;
        let size = parts[2].parse::<u64>().unwrap_or(0);
        if !path.is_empty() && mtime > 0 {
            recs.push(FileRec { p: path, m: mtime, s: size });
        }
    }
    Ok(recs)
}

fn snapshot(recs: &[FileRec]) -> HashMap<String, (i64, u64)> {
    let mut snap = HashMap::new();
    for r in recs {
        snap.insert(r.p.clone(), (r.m, r.s));
    }
    snap
}

fn diff_files(recs: &[FileRec], prev: Option<&HashMap<String, (i64, u64)>>) -> (Vec<FileRec>, Vec<String>) {
    let prev = match prev {
        Some(p) => p,
        None => return (recs.to_vec(), Vec::new()),
    };
    let mut include: Vec<FileRec> = Vec::new();
    for r in recs {
        let changed = match prev.get(&r.p) {
            Some((om, os)) => *om != r.m || *os != r.s,
            None => true,
        };
        if changed {
            include.push(r.clone());
        }
    }
    let now: std::collections::HashSet<&str> = recs.iter().map(|r| r.p.as_str()).collect();
    let removed = prev.keys().filter(|p| !now.contains(p.as_str())).cloned().collect();
    (include, removed)
}

// ---------- 打包（对齐 packStream）：写清单到容器，exec tar，流出到本地文件 ----------
async fn put_text_in_container(container: &str, abs_path: &str, text: &str) -> Result<(), String> {
    let name = abs_path.trim_start_matches('/').to_string();
    let tar = crate::tar::tar_archive(&[(name.as_str(), text.as_bytes())]);
    let stream = futures_util::stream::iter(vec![Ok(bytes::Bytes::from(tar))]);
    upload_tar_to(container, "/", stream).await
}

/// 打包给定文件到本地 dest；返回 tar.gz 字节数。判断成败用 tar 退出码（--ignore-failed-read
/// 使瞬时消失的 WAL 只产生告警仍退出 0；仅非零退出算失败）。
async fn pack_to_file(container: &str, kind: &str, files: &[FileRec], dest: &str) -> Result<u64, String> {
    if files.is_empty() {
        return Err("没有需要备份的文件".into());
    }
    let list_file = format!("/config/.zw-chatbk-{kind}-{}", crate::apps::random_hex(4));
    let mut manifest = String::new();
    for f in files {
        manifest.push_str(&f.p);
        manifest.push('\n');
    }
    put_text_in_container(container, &list_file, &manifest).await?;
    let d = docker();
    let exec_opts = bollard::exec::CreateExecOptions::<String> {
        cmd: Some(vec![
            "tar".into(),
            "-czf".into(),
            "-".into(),
            "-C".into(),
            "/config".into(),
            "--no-recursion".into(),
            "--ignore-failed-read".into(),
            "-T".into(),
            list_file.clone(),
        ]),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(false),
        user: Some("root".into()),
        ..Default::default()
    };
    let exec = d.create_exec(container, exec_opts).await.map_err(|e| format!("创建打包 exec 失败：{e}"))?;
    let started = d
        .start_exec(&exec.id, Some(bollard::exec::StartExecOptions { detach: false, tty: false, output_capacity: None }))
        .await
        .map_err(|e| format!("启动打包 exec 失败：{e}"))?;
    let (mut output, _input) = match started {
        bollard::exec::StartExecResults::Attached { output, input } => (output, input),
        bollard::exec::StartExecResults::Detached => return Err("打包 exec 未附加输出".into()),
    };
    use futures_util::StreamExt;
    let mut file = std::fs::File::create(dest).map_err(|e| format!("创建备份文件失败：{e}"))?;
    let mut stderr = String::new();
    let mut written: u64 = 0;
    while let Some(chunk) = output.next().await {
        match chunk {
            Ok(bollard::container::LogOutput::StdOut { message }) => {
                if let Err(e) = file.write_all(&message) {
                    return Err(format!("写入备份文件失败：{e}"));
                }
                written += message.len() as u64;
            }
            Ok(bollard::container::LogOutput::StdErr { message }) => {
                stderr.push_str(&String::from_utf8_lossy(&message));
            }
            Ok(_) => {}
            Err(e) => return Err(format!("打包流中断：{e}")),
        }
    }
    drop(file);
    let _ = exec_capture(container, &["rm", "-f", &list_file], "root").await;
    let info = d.inspect_exec(&exec.id).await.map_err(|e| format!("读取打包退出码失败：{e}"))?;
    let exit_code = info.exit_code.unwrap_or(0);
    if exit_code != 0 {
        let detail = if stderr.trim().is_empty() { "无错误输出".to_string() } else { stderr.trim().chars().take(300).collect() };
        return Err(format!("打包失败（tar 退出码 {exit_code}）：{detail}"));
    }
    if stderr.trim().is_empty() {
        let _ = stderr; // 无告警
    }
    Ok(written)
}

fn now_id(kind: &str) -> String {
    let d = crate::zwtime::now();
    format!(
        "{kind}-{:04}{:02}{:02}-{:02}{:02}{:02}",
        d.year(),
        d.month(),
        d.day(),
        d.hour(),
        d.minute(),
        d.second()
    )
}

fn parse_keep() -> u64 {
    std::env::var("ZW_CHAT_BACKUP_KEEP")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(0)
}

/// 保留策略要丢弃的旧条目数：以最后一个「全量或保护备份（guard）」为当前轮基线，
/// 其之前再多留 keep 条历史。纯函数便于单测。
fn retention_drop_count(entries: &[BackupEntry], keep: u64) -> usize {
    let last_full = entries.iter().rposition(|e| e.kind == "full" || e.kind == "guard");
    last_full.map(|lf| lf.saturating_sub(keep as usize)).unwrap_or(0)
}

/// 恢复到第 idx 条时，向前找到的基线下标：full 与 guard（恢复前保护备份，同样含全部文件）都可作基线。
fn restore_base_index(entries: &[BackupEntry], idx: usize) -> usize {
    let mut b = idx;
    while b > 0 && entries[b].kind != "full" && entries[b].kind != "guard" {
        b -= 1;
    }
    b
}

// ---------- 备份主流程（对齐 runBackup） ----------
pub async fn run_backup(inst: &AppRecord, kind: BackupKind, on_stage: &Arc<dyn Fn(&str) + Send + Sync>) -> Result<BackupResult, String> {
    run_backup_kind(inst, kind, true, on_stage).await
}

/// 恢复前的自动保护备份：打包当前全部聊天文件，作为独立基线入链（kind = "guard"），
/// 但**不触发保留策略**——保护备份绝不能顺手把用户正要恢复的那份旧基线删掉。
pub async fn run_guard_backup(inst: &AppRecord, on_stage: &Arc<dyn Fn(&str) + Send + Sync>) -> Result<BackupResult, String> {
    run_backup_kind(inst, "guard", false, on_stage).await
}

async fn run_backup_kind(inst: &AppRecord, kind: BackupKind, prune: bool, on_stage: &Arc<dyn Fn(&str) + Send + Sync>) -> Result<BackupResult, String> {
    let mut chain = read_chain(&inst.id);
    let last = chain.entries.last().cloned();
    if kind == "inc" && last.is_none() {
        return Err("尚无可用的全量备份，请先执行一次全量备份".into());
    }
    let dir = backup_dir(&inst.id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建备份目录失败：{e}"))?;

    let running = inspect_container(&inst.container_name).await.map(|s| s.state.as_ref().and_then(|st| st.running) == Some(true)).unwrap_or(false);
    if !running {
        return Err("应用未运行（备份需要 docker exec，请先启动应用）".into());
    }
    on_stage("冻结应用（一致快照）");
    let (frozen, resume) = freeze_app(&inst.container_name, inst.kind()).await?;
    let _ = frozen;
    let mut pending_file: Option<String> = None; // 已写盘但未入链的归档；失败清理避免 GB 级残留
    let result = (|| async {
        on_stage("枚举聊天文件");
        let recs = enumerate_files(&inst.container_name, inst.kind()).await?;
        if recs.is_empty() {
            return Err("应用内未找到可备份的聊天数据".into());
        }
        let (include, removed) = diff_files(&recs, if kind == "inc" { last.as_ref().map(|l| &l.map) } else { None });
        if kind == "inc" && include.is_empty() && removed.is_empty() {
            on_stage("无变化，跳过");
            return Ok(BackupResult { entry: last.unwrap(), skipped: true });
        }
        let id = now_id(kind);
        let file = format!("{id}.tar.gz");
        let dest = dir.join(&file).to_string_lossy().to_string();
        on_stage(&format!("打包 {} 个文件", include.len()));
        pending_file = Some(dest.clone());
        let bytes = pack_to_file(&inst.container_name, inst.kind(), &include, &dest).await?;
        let snap = snapshot(&recs);
        let entry = BackupEntry {
            id: id.clone(),
            kind: kind.to_string(),
            file,
            created_at: chrono::Utc::now().timestamp_millis(),
            bytes,
            file_count: include.len() as u64,
            map: snap,
            base: if kind == "inc" { last.as_ref().map(|l| l.id.clone()) } else { None },
            removed: if kind == "inc" && !removed.is_empty() { Some(removed) } else { None },
        };
        chain.app_type = inst.kind().to_string();
        chain.entries.push(entry.clone());
        write_chain(&inst.id, &chain);
        pending_file = None;
        journal::append_instance(&inst.id, &format!("聊天备份完成：{id}（{kind}，{} 文件，{:.1} MB）", entry.file_count, bytes as f64 / 1048576.0));

        // 保留策略：KEEP = 额外保留的旧轮次（默认 0 = 只留当前轮）。
        // 绝不删最后一个全量基线（含恢复前保护备份 guard）及其增量——删基线会让后续增量无法恢复。
        if prune {
            let can_drop = retention_drop_count(&chain.entries, parse_keep());
            if can_drop > 0 {
                let drop: Vec<BackupEntry> = chain.entries.drain(..can_drop).collect();
                for e in &drop {
                    let _ = std::fs::remove_file(dir.join(&e.file));
                }
                write_chain(&inst.id, &chain);
            }
        }
        Ok(BackupResult { entry, skipped: false })
    })()
    .await;
    if let Some(p) = pending_file {
        let _ = std::fs::remove_file(&p);
    }
    on_stage("恢复应用运行");
    resume().await;
    result
}

// ---------- 列表 / 文件路径 / 删除（对齐 listBackups / backupFilePath / deleteBackup） ----------
pub fn list_backups(inst_id: &str) -> Chain {
    read_chain(inst_id)
}

pub fn backup_file_path(inst_id: &str, entry_id: &str) -> Option<PathBuf> {
    let chain = read_chain(inst_id);
    let e = chain.entries.iter().find(|x| x.id == entry_id)?;
    let p = backup_dir(inst_id).join(&e.file);
    p.exists().then_some(p)
}

pub fn delete_backup(inst_id: &str, entry_id: &str) -> bool {
    let mut chain = read_chain(inst_id);
    let idx = chain.entries.iter().position(|x| x.id == entry_id);
    let idx = match idx {
        Some(i) => i,
        None => return false,
    };
    let e = chain.entries.remove(idx);
    let _ = std::fs::remove_file(backup_dir(inst_id).join(&e.file));
    write_chain(inst_id, &chain);
    true
}

// ---------- 恢复：用一次性 helper 容器把备份解包进 /config（tar 流式 PUT，不整读内存）+ 恢复前自动备份 ----------

/// 应用容器 /config 的挂载源：命名卷用卷名（local 驱动的 bind 型命名卷也适用），bind 挂载用宿主路径。
fn config_mount_source(mounts: &[bollard::models::MountPoint]) -> Option<String> {
    mounts
        .iter()
        .find(|m| m.destination.as_deref() == Some("/config"))
        .and_then(|m| m.name.clone().filter(|n| !n.is_empty()).or_else(|| m.source.clone()))
}

/// 恢复 helper 的 sh 脚本：按序解包 /zw-restore-NN.tar.gz（-C /config，保留属主）→ 删增量 removed →
/// 按 keep 清单删掉备份点之后新增的文件。任何一步失败以非零退出。
fn restore_helper_script(kind: &str) -> String {
    let mut targets = String::new();
    for t in targets_for(kind) {
        targets.push_str(&format!(" /config/{t}"));
    }
    format!(
        "set -e\n\
for f in /zw-restore-*.tar.gz; do tar -xzf \"$f\" -C /config --numeric-owner; done\n\
if [ -f /zw-restore-rm.txt ]; then while IFS= read -r p; do if [ -n \"$p\" ]; then rm -f -- \"/config/$p\"; fi; done < /zw-restore-rm.txt; fi\n\
export LC_ALL=C\n\
find{targets} -type f 2>/dev/null | sed 's|^/config/||' | sort > /tmp/zw-have.txt\n\
sort -u /zw-restore-keep.txt > /tmp/zw-keep.txt\n\
comm -23 /tmp/zw-have.txt /tmp/zw-keep.txt | while IFS= read -r p; do rm -f -- \"/config/$p\"; done\n\
rm -f /zw-restore-*.tar.gz /zw-restore-rm.txt /zw-restore-keep.txt\n"
    )
}

/// 把本机文件读成字节流（256KB 分块，内存占用与文件体积无关）。
fn file_chunk_stream(path: std::path::PathBuf) -> impl futures_util::Stream<Item = Result<bytes::Bytes, String>> + Send + 'static {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<bytes::Bytes, String>>(8);
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut f = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                let _ = tx.blocking_send(Err(format!("打开备份文件失败：{e}")));
                return;
            }
        };
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.blocking_send(Ok(bytes::Bytes::copy_from_slice(&buf[..n]))).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(format!("读取备份文件失败：{e}")));
                    break;
                }
            }
        }
    });
    tokio_stream::wrappers::ReceiverStream::new(rx)
}

/// 恢复执行（应用容器已停止）：建一次性 helper（同镜像、root、只挂 /config、无网络），
/// 把要回放的备份按序以 tar 流式 PUT 进 helper 文件系统，再启动 helper 一次性解包/清理。
/// 不依赖应用容器运行（docker exec 无法在停止态用），也不把整包读进面板内存。
async fn restore_into_volume(inst: &AppRecord, archives: &[(&str, &std::path::Path)], rm_list: &[String], keep: &[String]) -> Result<(), String> {
    let d = docker();
    let info = d
        .inspect_container(&inst.container_name, None)
        .await
        .map_err(|e| format!("读取应用容器信息失败：{e}"))?;
    let image = info.image.clone().ok_or_else(|| "读取应用镜像失败".to_string())?;
    let mounts = info.mounts.clone().unwrap_or_default();
    let src = config_mount_source(&mounts).ok_or_else(|| "未找到应用 /config 挂载（无法恢复）".to_string())?;
    let helper_name = format!("zw-helper-chatrestore-{}", crate::apps::random_hex(6));
    let create = bollard::models::ContainerCreateBody {
        image: Some(image),
        entrypoint: Some(vec!["sh".into(), "-c".into()]),
        cmd: Some(vec![restore_helper_script(inst.kind())]),
        user: Some("0".into()),
        labels: Some(HashMap::from([("zhiwei.helper".into(), "chat-restore".into())])),
        host_config: Some(bollard::models::HostConfig {
            binds: Some(vec![format!("{src}:/config")]),
            network_mode: Some("none".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let cid = d
        .create_container(
            Some(bollard::query_parameters::CreateContainerOptions { name: Some(helper_name), platform: String::new() }),
            create,
        )
        .await
        .map_err(|e| format!("创建恢复辅助容器失败：{e}"))?
        .id;
    let result = async {
        for (idx, (_, path)) in archives.iter().enumerate() {
            let size = std::fs::metadata(path).map_err(|e| format!("读取备份文件失败：{e}"))?.len();
            let stream = crate::tar::wrap_file_stream(&format!("zw-restore-{idx:02}.tar.gz"), size, file_chunk_stream(path.to_path_buf()));
            crate::docker_transfer::upload_tar_to(&cid, "/", stream).await?;
        }
        if !rm_list.is_empty() {
            let text = rm_list.join("\n");
            let tar = crate::tar::tar_archive(&[("zw-restore-rm.txt", text.as_bytes())]);
            let stream = futures_util::stream::iter(vec![Ok(bytes::Bytes::from(tar))]);
            crate::docker_transfer::upload_tar_to(&cid, "/", stream).await?;
        }
        let keep_text = keep.join("\n");
        let tar = crate::tar::tar_archive(&[("zw-restore-keep.txt", keep_text.as_bytes())]);
        let stream = futures_util::stream::iter(vec![Ok(bytes::Bytes::from(tar))]);
        crate::docker_transfer::upload_tar_to(&cid, "/", stream).await?;
        d.start_container(&cid, None).await.map_err(|e| format!("启动恢复辅助容器失败：{e}"))?;
        let wait = d.wait_container(&cid, None);
        let mut wait = std::pin::pin!(wait);
        let status = match futures_util::StreamExt::next(&mut wait).await {
            Some(Ok(s)) => s.status_code,
            Some(Err(e)) => return Err(format!("等待恢复辅助容器结束失败：{e}")),
            None => return Err("恢复辅助容器无退出码".into()),
        };
        if status != 0 {
            let detail = crate::docker_shared::instance_logs(&cid, 12).await.unwrap_or_default();
            let detail = detail.trim().chars().take(300).collect::<String>();
            let detail = if detail.is_empty() { "无错误输出".to_string() } else { detail };
            return Err(format!("解包失败（辅助容器退出码 {status}）：{detail}"));
        }
        Ok(())
    }
    .await;
    let _ = d
        .remove_container(&cid, Some(bollard::query_parameters::RemoveContainerOptions { force: true, ..Default::default() }))
        .await;
    result
}

// ---------- 恢复（对齐 restoreBackup）：从全量/保护基线起按链序回放，文件集合对齐备份点 ----------
pub async fn restore_backup(inst: &AppRecord, entry_id: &str, on_stage: &Arc<dyn Fn(&str) + Send + Sync>) -> Result<(), String> {
    {
        let chain0 = read_chain(&inst.id);
        if !chain0.entries.iter().any(|e| e.id == entry_id) {
            return Err("备份记录不存在（面板可能清理过）".into());
        }
    }
    let was_running = inspect_container(&inst.container_name).await.map(|s| s.state.as_ref().and_then(|st| st.running) == Some(true)).unwrap_or(false);
    if !was_running {
        // 恢复前自动备份要 exec 进容器读数据：先临时拉起，恢复完成后仍停回原状态
        on_stage("临时启动应用（恢复前自动备份需要）");
        if let Err(e) = crate::docker_lifecycle::ensure_running(inst).await {
            return Err(format!("临时启动应用失败（恢复前自动备份需要可 exec 的容器）：{e}"));
        }
    }
    // 恢复前自动备份当前数据：保护失败即中止（此时数据一字未动）
    on_stage("恢复前备份当前数据（自动）");
    let guard = match run_guard_backup(inst, on_stage).await {
        Ok(r) => r,
        Err(e) => {
            if !was_running {
                let _ = crate::docker_lifecycle::stop_instance(inst).await;
            }
            journal::append_instance(&inst.id, &format!("聊天备份恢复中止：恢复前自动备份失败：{e}"));
            return Err(format!("恢复前自动备份当前数据失败：{e}；已中止恢复，当前数据未改动"));
        }
    };
    journal::append_instance(&inst.id, &format!("聊天备份恢复前已自动保护备份当前数据：{}", guard.entry.id));
    // 走到这里应用一定是运行中的（原本运行，或为恢复前备份临时拉起）：回放前必须停掉，避免边写边被应用改动
    on_stage("停止应用");
    crate::docker_lifecycle::stop_instance(inst).await.map_err(|e| format!("停止应用失败：{e}"))?;
    let result = (|| async {
        let chain = read_chain(&inst.id);
        let idx = chain.entries.iter().position(|e| e.id == entry_id).ok_or_else(|| "备份记录不存在（面板可能清理过）".to_string())?;
        let base_idx = restore_base_index(&chain.entries, idx);
        let seq = &chain.entries[base_idx..=idx];
        let mut paths: Vec<std::path::PathBuf> = Vec::with_capacity(seq.len());
        let mut rm_list: Vec<String> = Vec::new();
        for e in seq {
            let p = backup_file_path(&inst.id, &e.id).ok_or_else(|| format!("备份文件缺失：{}", e.id))?;
            paths.push(p);
            if e.kind == "inc" {
                if let Some(removed) = &e.removed {
                    rm_list.extend(removed.iter().cloned());
                }
            }
        }
        let keep: Vec<String> = chain.entries[idx].map.keys().cloned().collect();
        let archives: Vec<(&str, &std::path::Path)> = seq.iter().zip(paths.iter()).map(|(e, p)| (e.id.as_str(), p.as_path())).collect();
        on_stage(&format!("回放 {} 条备份到应用数据卷（共 {} 个保留文件）", archives.len(), keep.len()));
        restore_into_volume(inst, &archives, &rm_list, &keep).await?;
        journal::append_instance(&inst.id, &format!("聊天备份恢复完成：恢复到 {entry_id}（回放 {} 条备份，文件集合对齐备份点）", archives.len()));
        Ok(())
    })()
    .await;
    if was_running {
        on_stage("启动应用");
        if let Err(e) = crate::docker_lifecycle::ensure_running(inst).await {
            journal::append_instance(&inst.id, &format!("聊天备份恢复后启动失败：{e}"));
        }
    }
    result
}

// ---------- 退让判定（对齐 backupDeferReason，纯函数便于测试） ----------
// 保留供 run_backup 接入延迟判定逻辑（当前仅被单测引用）。
#[allow(dead_code)]
pub fn backup_defer_reason(now_hour: u32, one_min_load: f64, cpu_count: u64, env_hours: &str, env_max_load: &str) -> Option<String> {
    let hours = env_hours.trim();
    if !hours.is_empty() {
        let mut allowed: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for token in hours.split(',') {
            let h = token.trim();
            if let Ok(num) = h.parse::<u32>() {
                if num <= 23 {
                    allowed.insert(num);
                }
            }
        }
        if !allowed.is_empty() && !allowed.contains(&now_hour) {
            return Some(format!("时段不在 {hours} 内"));
        }
    }
    let max_load = env_max_load.trim().parse::<f64>().unwrap_or(0.0);
    if max_load > 0.0 && cpu_count > 0 && one_min_load / cpu_count as f64 > max_load {
        return Some(format!("负载 {:.2} / {} 核 超过阈值 {max_load}", one_min_load, cpu_count));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(p: &str, m: i64, s: u64) -> FileRec {
        FileRec { p: p.into(), m, s }
    }

    #[test]
    fn diff_files_full_when_no_prev() {
        let recs = vec![rec("a", 1, 1), rec("b", 2, 2)];
        let (include, removed) = diff_files(&recs, None);
        assert_eq!(include.len(), 2);
        assert!(removed.is_empty());
    }

    #[test]
    fn diff_files_inc_only_changed_and_removed() {
        let prev: HashMap<String, (i64, u64)> = [("a".into(), (1, 1)), ("b".into(), (2, 2)), ("gone".into(), (9, 9))].into();
        let recs = vec![rec("a", 1, 1), rec("b", 3, 2)]; // a 未变，b 变了，gone 没了
        let (include, removed) = diff_files(&recs, Some(&prev));
        assert_eq!(include.len(), 1);
        assert_eq!(include[0].p, "b");
        assert_eq!(removed, vec!["gone".to_string()]);
    }

    #[test]
    fn defer_reason_off_when_hours_match() {
        assert!(backup_defer_reason(3, 0.0, 8, "1,2,3,4,5", "0").is_none());
        assert!(backup_defer_reason(12, 0.0, 8, "1,2,3", "0").is_some());
        assert!(backup_defer_reason(12, 0.0, 8, "", "0").is_none());
        // 负载超阈值
        assert!(backup_defer_reason(12, 20.0, 8, "", "2").is_some());
        assert!(backup_defer_reason(12, 4.0, 8, "", "2").is_none());
        // 非法 token 忽略
        assert!(backup_defer_reason(3, 0.0, 8, "x,3", "0").is_none());
    }

    fn entry(id: &str, kind: &str) -> BackupEntry {
        BackupEntry {
            id: id.into(),
            kind: kind.into(),
            file: format!("{id}.tar.gz"),
            created_at: 0,
            bytes: 0,
            file_count: 0,
            map: HashMap::new(),
            base: None,
            removed: None,
        }
    }

    #[test]
    fn restore_helper_script_extracts_to_config_and_prunes_against_keep() {
        let s = restore_helper_script("wechat");
        assert!(s.contains("for f in /zw-restore-*.tar.gz; do tar -xzf \"$f\" -C /config --numeric-owner; done"));
        assert!(s.contains("/config/xwechat_files /config/.xwechat /config/.zw-machine-id /config/Desktop"));
        assert!(s.contains("comm -23 /tmp/zw-have.txt /tmp/zw-keep.txt"));
        assert!(s.contains("/zw-restore-rm.txt"));
        assert!(s.contains("/zw-restore-keep.txt"));
        // 不同应用类型的目标集不同（qq 只备份 .config/QQ）
        assert!(restore_helper_script("qq").contains("/config/.config/QQ"));
        assert!(!restore_helper_script("qq").contains("xwechat_files"));
    }

    #[test]
    fn config_mount_source_prefers_volume_name_then_host_path() {
        let mut named = bollard::models::MountPoint::default();
        named.destination = Some("/config".into());
        named.name = Some("zhiwei-data-abc".into());
        named.source = Some("/vol1/docker/volumes/zhiwei-data-abc/_data".into());
        let mut other = bollard::models::MountPoint::default();
        other.destination = Some("/shared".into());
        other.source = Some("/vol3/1000/data/shared".into());
        assert_eq!(config_mount_source(&[other, named]).as_deref(), Some("zhiwei-data-abc"));

        // 迁移到自定义数据目录后是 bind 型挂载：Mounts.Name 为空，用宿主路径
        let mut bind_only = bollard::models::MountPoint::default();
        bind_only.destination = Some("/config".into());
        bind_only.source = Some("/vol3/1000/data/volumes/zhiwei-data-abc".into());
        assert_eq!(
            config_mount_source(&[bind_only]).as_deref(),
            Some("/vol3/1000/data/volumes/zhiwei-data-abc")
        );
        assert!(config_mount_source(&[]).is_none());
    }

    #[test]
    fn restore_base_index_treats_guard_as_base_and_walks_back_to_full() {
        let es = vec![entry("full-1", "full"), entry("inc-2", "inc"), entry("guard-3", "guard"), entry("inc-4", "inc")];
        assert_eq!(restore_base_index(&es, 0), 0);
        assert_eq!(restore_base_index(&es, 1), 0); // inc 回到 full 基线
        assert_eq!(restore_base_index(&es, 2), 2); // 保护备份本身就是完整基线，无需再叠旧链
        assert_eq!(restore_base_index(&es, 3), 2); // guard 之后的 inc 以 guard 为基线
        // 旧链上没有任何 full（异常链）：一步步退到 0，不越界
        let es2 = vec![entry("inc-1", "inc"), entry("inc-2", "inc")];
        assert_eq!(restore_base_index(&es2, 1), 0);
    }

    #[test]
    fn retention_never_drops_last_guard_or_full_baseline() {
        // KEEP=0：只保留最后一个基线（full 或 guard）起的一轮
        let es = vec![entry("full-1", "full"), entry("inc-2", "inc"), entry("guard-3", "guard"), entry("inc-4", "inc")];
        assert_eq!(retention_drop_count(&es, 0), 2);
        // KEEP=2：基线下标 2 之前再留 2 条 → 0
        assert_eq!(retention_drop_count(&es, 2), 0);
        // 仅 guard（恢复前保护备份刚建、尚无新 full）：它自己就是基线，之前的旧链在上一轮正常备份时已被清
        let es2 = vec![entry("guard-1", "guard"), entry("inc-2", "inc")];
        assert_eq!(retention_drop_count(&es2, 0), 0);
        // 空链不越界
        assert_eq!(retention_drop_count(&[], 0), 0);
    }

    #[test]
    fn chain_roundtrip_and_delete() {
        let dir = std::env::temp_dir().join(format!("zw-chatbk-{}", std::process::id()));
        std::env::set_var("ZW_CHAT_BACKUP_DIR", dir.to_string_lossy().to_string());
        let mut chain = Chain::empty();
        chain.entries.push(BackupEntry {
            id: "full-20260101-000000".into(),
            kind: "full".into(),
            file: "full-20260101-000000.tar.gz".into(),
            created_at: 0,
            bytes: 100,
            file_count: 3,
            map: HashMap::new(),
            base: None,
            removed: None,
        });
        write_chain("app1", &chain);
        let got = read_chain("app1");
        assert_eq!(got.entries.len(), 1);
        assert_eq!(got.entries[0].id, "full-20260101-000000");
        assert!(delete_backup("app1", "full-20260101-000000"));
        assert!(read_chain("app1").entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---------- 自动增量备份调度器（对齐 Node startChatBackupScheduler / backupDeferReason） ----------

/// 读取 1 分钟平均负载（/proc/loadavg 首字段）；不可用时 0.0。
fn read_loadavg() -> f64 {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()))
        .unwrap_or(0.0)
}

/// 启动自动备份调度：默认关（仅 ZW_CHAT_BACKUP_AUTO=1 启用）。间隔 ZW_CHAT_BACKUP_CRON_MIN 分钟（默认 360）。
/// 每轮：负载/时段退让判定 → 对每个应用按链上是否已有备份选 inc/full，调 run_backup。
pub fn start_chat_backup_scheduler(state: Arc<crate::state::AppState>) {
    if std::env::var("ZW_CHAT_BACKUP_AUTO").ok().as_deref() != Some("1") {
        return;
    }
    let minutes: u64 = std::env::var("ZW_CHAT_BACKUP_CRON_MIN")
        .unwrap_or_default()
        .parse()
        .unwrap_or(360);
    let minutes = if minutes == 0 { 360 } else { minutes };
    let ms = minutes * 60;
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(ms));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Node 用 setTimeout(ms)+setInterval(ms)：首次也在一个间隔后触发。tokio interval 首个 tick 立即，
        // 这里先跳过一次以对齐"启动后等一个间隔再跑"。
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let cpu = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1);
            let env_hours = std::env::var("ZW_CHAT_BACKUP_HOURS").unwrap_or_default();
            let env_max_load = std::env::var("ZW_CHAT_BACKUP_MAX_LOAD").unwrap_or_default();
            if let Some(reason) = backup_defer_reason(crate::zwtime::now().hour(), read_loadavg(), cpu, &env_hours, &env_max_load) {
                journal::append_panel("INFO", &format!("[chat-backup] 本轮退让：{}，下轮再试", reason));
                continue;
            }
            let noop: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(|_| {});
            for inst in state.apps.list() {
                let kind: BackupKind = if list_backups(&inst.id).entries.is_empty() { "full" } else { "inc" };
                match run_backup(&inst, kind, &noop).await {
                    Ok(r) => journal::append_panel("INFO", &format!("[chat-backup] {} {} {}", inst.name, kind, if r.skipped { "无变化" } else { "完成" })),
                    Err(e) => journal::append_panel("WARN", &format!("[chat-backup] {} {} 失败：{}", inst.name, kind, e)),
                }
            }
        }
    });
    journal::append_panel("INFO", &format!("[chat-backup] 自动备份已启用 · 间隔 {} 分钟", minutes));
}
