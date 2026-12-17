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
    let abs: Vec<String> = targets_for(kind).iter().map(|t| format!("/config/{t}")).collect();
    let mut cmd: Vec<&str> = vec!["find"];
    let mut abs_refs: Vec<&str> = abs.iter().map(|s| s.as_str()).collect();
    cmd.append(&mut abs_refs);
    cmd.extend_from_slice(&["-type", "f", "-printf", "%p\\t%T@\\t%s\\n"]);
    let out = exec_capture(container, &cmd, "root").await?;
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

// ---------- 备份主流程（对齐 runBackup） ----------
pub async fn run_backup(inst: &AppRecord, kind: BackupKind, on_stage: &Arc<dyn Fn(&str) + Send + Sync>) -> Result<BackupResult, String> {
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
        // 绝不删最后一个全量基线及其增量——删基线会让后续增量无法恢复。
        let keep = parse_keep();
        let last_full = chain.entries.iter().rposition(|e| e.kind == "full");
        let can_drop = last_full.map(|lf| lf.saturating_sub(keep as usize)).unwrap_or(0);
        if can_drop > 0 {
            let drop: Vec<BackupEntry> = chain.entries.drain(..can_drop).collect();
            for e in &drop {
                let _ = std::fs::remove_file(dir.join(&e.file));
            }
            write_chain(&inst.id, &chain);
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

// ---------- 恢复（对齐 restoreBackup）：从全量基线起按链序解包到 /config ----------
pub async fn restore_backup(inst: &AppRecord, entry_id: &str, on_stage: &Arc<dyn Fn(&str) + Send + Sync>) -> Result<(), String> {
    let chain = read_chain(&inst.id);
    let idx = chain.entries.iter().position(|e| e.id == entry_id).ok_or_else(|| "备份记录不存在（面板可能清理过）".to_string())?;
    let was_running = inspect_container(&inst.container_name).await.map(|s| s.state.as_ref().and_then(|st| st.running) == Some(true)).unwrap_or(false);
    if was_running {
        on_stage("停止应用");
        crate::docker_lifecycle::stop_instance(inst).await.map_err(|e| format!("停止应用失败：{e}"))?;
    }
    let result = (|| async {
        let mut base_idx = idx;
        while base_idx > 0 && chain.entries[base_idx].kind != "full" {
            base_idx -= 1;
        }
        let seq = &chain.entries[base_idx..=idx];
        for e in seq {
            let p = backup_file_path(&inst.id, &e.id).ok_or_else(|| format!("备份文件缺失：{}", e.id))?;
            on_stage(&format!("恢复 {}（{}）", e.id, e.kind));
            let data = std::fs::read(&p).map_err(|err| format!("读取备份文件失败：{err}"))?;
            // 本地 gzip 解压后流式写入容器根
            use std::io::Read;
            let mut decoder = flate2::read::GzDecoder::new(&data[..]);
            let mut plain = Vec::new();
            decoder.read_to_end(&mut plain).map_err(|err| format!("解压备份失败：{err}"))?;
            let stream = futures_util::stream::iter(vec![Ok(bytes::Bytes::from(plain))]);
            upload_tar_to(&inst.container_name, "/", stream).await.map_err(|e| format!("写入备份失败：{e}"))?;
            if e.kind == "inc" {
                if let Some(removed) = &e.removed {
                    if !removed.is_empty() {
                        on_stage("清理已删除的文件");
                        for rel in removed {
                            let _ = exec_capture(&inst.container_name, &["rm", "-f", &format!("/config/{rel}")], "root").await;
                        }
                    }
                }
            }
        }
        journal::append_instance(&inst.id, &format!("聊天备份恢复完成：恢复到 {entry_id}"));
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
