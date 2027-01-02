//! 面板自升级（外部 helper 容器模式）。
//!
//! 背景：容器不能停掉自己再重建自己——进程一旦被 stop，后续代码就没有机会执行。
//! 因此沿用 Node 版经过验证的方案：
//!   ① 面板侧（trigger）：inspect 自身 → 拉新镜像（带 stall 超时）→ 派生一次性 updater 容器 → 立即返回成功给前端；
//!   ② updater 侧（run_updater）：等面板把响应发回 → 停旧面板前预构建「新/旧」两套容器规格（可失败准备全部前置）→
//!      停旧面板 → 用预构建的新规格重建（remove/create/start 快操作）→ 稳定窗口检查（健康 + HTTP 探活）→
//!      不稳定就回滚旧镜像（优先用预构建规格，秒级恢复）。
//!
//! 万无一失设计：
//!   - 停面板之后只做纯 Docker 快操作，准备阶段任何失败都发生在面板停机之前，面板不受影响；
//!   - updater 各阶段写 journal（数据卷上的 panel.zw.log），容器销毁后证据仍在；
//!   - helper 容器 AutoRemove：进程退出（无论成败）即由 daemon 删除，零残留；
//!     极端未删场景由下次升级前 launch_updater 的遗留清理兜底。
//!
//! 配置复刻的三个关键点（血泪教训，勿删）：
//!   - env  = 新镜像 baked 值 + 旧容器相对旧镜像多出来的运行时变量；版本号 APP_VERSION/ZW_VERSION 绝不继承旧容器
//!     （否则出现「更新了但版本号不变」并自我延续）。
//!   - labels / HostConfig = 原样沿用，保持 compose 可识别、挂载与端口不变。
//!   - 网络 = 主网络随 create 指定（沿用旧容器创建时的那张，不能按字母序取第一张——应用专用网络
//!     不能当主网络，否则面板丢网络/反代 502）；其余网络在 create 后逐个 connect。
//!   - 不复制旧 Hostname（等于旧短 ID，重建后会指向已删除容器，os.hostname() 网络探测失败）。
//!
//! 该模块两种运行身份由环境变量 ZW_UPDATER 区分：
//!   - 未设置（面板进程）：只跑 trigger；
//!   - ZW_UPDATER=1（updater 容器进程）：main.rs 在最早期分派到 run_updater，跑完后退出，不启动 HTTP 服务。

use crate::docker_shared::docker_opt;
use bollard::models::{
    ContainerCreateBody, ContainerInspectResponse, HostConfig, ImageConfig, NetworkingConfig,
};
use bollard::query_parameters::{
    CreateContainerOptions, CreateImageOptions, RemoveContainerOptions, StopContainerOptions,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 面板容器名（默认 zhiwei-panel，可由 ZW_PANEL_CONTAINER 覆盖）。
fn panel_container() -> String {
    std::env::var("ZW_PANEL_CONTAINER")
        .unwrap_or_else(|_| "zhiwei-panel".into())
        .trim()
        .to_string()
}
/// updater 容器名（一次性，下次升级前删除遗留）。
fn updater_container() -> String {
    format!("{}-updater", panel_container())
}
/// 应用专用网络名（不能当主网络/默认网关）。
fn instance_network() -> String {
    std::env::var("ZW_INSTANCE_NETWORK")
        .unwrap_or_else(|_| "zhiwei-instances".into())
        .trim()
        .to_string()
}

/// 版本号相关 env：镜像身份，绝不继承旧容器值。
fn is_version_key(k: &str) -> bool {
    matches!(k, "APP_VERSION" | "ZW_VERSION")
}

/// 版本保护：目标版本不得 <= 当前版本（拒绝降级 / 重复升级）；开发版的 target 检查交给上游。
/// 版本比较走 release::compare_full（semver 全序）：正式版 > 同 base prerelease，
/// 因此 1.2.0-snapshot → 1.2.0 是升级、1.2.0 → 1.2.0-snapshot 是降级（拒绝）、
/// 1.2.0-snapshot.1 → 1.2.0-snapshot.2 是升级。
/// 返回 Err 描述原因；通过返回 Ok(())。
fn guard_not_downgrade(current: &str, target: &str) -> Result<(), String> {
    let (Some(c), Some(t)) = (crate::release::parse_version(current), crate::release::parse_version(target)) else {
        return Ok(()); // 任一方无法解析（dev / :latest）无法比较，放行
    };
    // snapshot 等预发布 tag 按设计「同名覆盖、可反复重发」：同一 base 的预发布流内（如
    // 1.3.0-snapshot ↔ 1.3.0-snapshot.2）视为同一版本的覆盖迭代，等版本 / 低序号一律放行；
    // 跨 base 的降级（1.3.0-snapshot → 1.2.1-snapshot）与正式版的重复升级仍拒绝。
    let snapshot_stream = t.1.is_some() && c.1.is_some() && t.0 == c.0;
    if !snapshot_stream && crate::release::compare_full(&t, &c) <= 0 {
        return Err(format!(
            "目标版本 {target} 不高于当前版本 {current}，已阻止升级（避免降级或重复升级）"
        ));
    }
    Ok(())
}

/// 拉镜像无进度超时（分钟，最小 2）。
fn pull_stall_min() -> u64 {
    std::env::var("ZW_PULL_STALL_MIN")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(5)
        .max(2)
}

/// updater 容器等待面板把响应发回前端的时间。
const HANDOFF_DELAY_MS: u64 = 2_500;
/// 新面板稳定判定窗口：连续运行这么久才算成功。
const STABLE_WINDOW_MS: u64 = 8_000;
/// 稳定检查总超时。放宽到 5 分钟：面板首启要做 JSON→SQLite 导入/迁移（NAS 上冷启动可超 60s），
/// 且 healthcheck（StartPeriod 15s + Interval 30s × Retries 3）转 healthy 最坏要 ~105s，
/// 60s 总超时会误判回滚（2027-01-01 01:25 NAS 自动升级事件根因）。真崩溃由坏状态连击提前中止兜底。
const STABLE_TIMEOUT_MS: u64 = 5 * 60 * 1000;
/// 升级进行中锁自动解锁时间（helper 可能静默失败，避免用户永远无法重试）。
const UPDATE_LOCK_MS: u64 = 10 * 60 * 1000;

static UPDATE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
/// 升级取消请求标志：置位后拉取循环即时中断、重建前再查一次，面板保持当前版本。
static UPDATE_CANCEL: AtomicBool = AtomicBool::new(false);

/// 镜像拉取进度快照（前端升级进度条轮询 /api/admin/panel/upgrade-progress 用）。
#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PullProgress {
    /// 当前有镜像拉取在进行。
    pub active: bool,
    /// 正在拉取的镜像引用。
    pub image: String,
    /// 拉取层总数 / 已完成层数。
    pub layers_total: u64,
    pub layers_done: u64,
    /// 已下载 / 总字节数（跨层累计；total 未知时为 0）。
    pub bytes_current: u64,
    pub bytes_total: u64,
    /// 0-100 的整数百分比；无法计算时为 null（前端回退到文案）。
    pub pct: Option<u8>,
    /// 最近一条状态文本（如 `Downloading` / 错误信息）。
    pub status: String,
}

/// 全局拉取进度：Mutex<Option<_>>，None = 没有进行过拉取。临界区极短（仅事件更新时写入）。
static PULL_PROGRESS: std::sync::Mutex<Option<PullProgress>> = std::sync::Mutex::new(None);

/// 供路由层读取当前进度快照。
pub fn pull_progress_snapshot() -> Option<PullProgress> {
    PULL_PROGRESS.lock().ok()?.clone()
}

/// Docker 拉取流事件的逐层计数（id -> (current, total, done)）。
pub type LayerMap = HashMap<String, (u64, u64, bool)>;

/// 把一次 create_image 事件聚合进给定的逐层计数表，返回进度快照。
/// 供面板升级（写入全局 PULL_PROGRESS）与编辑器安装（写入安装任务）复用。
/// status 语义（Docker 规范）：`Pulling fs layer`=新层；`Download complete`/`Pull complete`=该层完成；
/// progress_detail{current,total}=字节进度。
pub fn aggregate_pull_event(layers: &mut LayerMap, info: &bollard::models::CreateImageInfo) -> PullProgress {
    let status = info.status.clone().unwrap_or_default();
    let id = info.id.clone().unwrap_or_default();
    if !id.is_empty() {
        let entry = layers.entry(id).or_insert((0, 0, false));
        if let Some(pd) = &info.progress_detail {
            if let Some(c) = pd.current {
                entry.0 = c.max(0) as u64;
            }
            if let Some(t) = pd.total {
                entry.1 = t.max(0) as u64;
            }
        }
        let s = status.to_lowercase();
        if s.contains("pull complete") || s.contains("download complete") || s.contains("already exists") {
            entry.2 = true;
            if entry.1 == 0 {
                entry.1 = entry.0; // 无 total 的事件按已完成计
            }
        }
    }
    let layers_total = layers.len() as u64;
    let (layers_done, bytes_current, bytes_total) = layers.values().fold(
        (0u64, 0u64, 0u64),
        |(d, c, t), (cur, tot, done)| (d + *done as u64, c + cur, t + tot),
    );
    let pct = if bytes_total > 0 {
        Some(((bytes_current.min(bytes_total) * 100) / bytes_total).min(100) as u8)
    } else if layers_total > 0 {
        Some(((layers_done * 100) / layers_total).min(100) as u8)
    } else {
        None
    };
    PullProgress {
        active: true,
        image: String::new(),
        layers_total,
        layers_done,
        bytes_current,
        bytes_total,
        pct,
        status: status_or_progress(&status, info),
    }
}

/// 把一次 create_image 事件聚合进全局进度。
fn record_pull_event(image: &str, layers: &mut LayerMap, info: &bollard::models::CreateImageInfo) {
    let Ok(mut g) = PULL_PROGRESS.lock() else { return };
    let mut p = aggregate_pull_event(layers, info);
    p.image = image.to_string();
    *g = Some(p);
}

/// 状态文本：优先 status；缺失时用 progress_detail 拼一条可读进度。
fn status_or_progress(status: &str, info: &bollard::models::CreateImageInfo) -> String {
    if !status.is_empty() {
        return status.to_string();
    }
    match (&info.progress_detail, &info.id) {
        (Some(pd), Some(id)) => {
            let cur = pd.current.unwrap_or(0).max(0);
            let tot = pd.total.unwrap_or(0).max(0);
            if tot > 0 {
                format!("{id} {cur}/{tot} 字节")
            } else {
                format!("{id} 下载中…")
            }
        }
        _ => "下载中…".into(),
    }
}

/// 开始一次新拉取：清空旧进度与逐层计数。
fn pull_progress_begin(image: &str) {
    if let Ok(mut g) = PULL_PROGRESS.lock() {
        *g = Some(PullProgress {
            active: true,
            image: image.to_string(),
            status: "正在连接镜像源…".into(),
            ..Default::default()
        });
    }
}

/// 拉取结束（无论成败）：保留最终快照但标记 active=false，前端据此收尾。
fn pull_progress_end(ok: bool, err: Option<&str>) {
    if let Ok(mut g) = PULL_PROGRESS.lock() {
        if let Some(p) = g.as_mut() {
            p.active = false;
            p.status = if ok {
                "镜像拉取完成".into()
            } else {
                format!("拉取失败：{}", err.unwrap_or("未知错误"))
            };
        }
    }
}

/// 升级启动结果（API 响应）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeStart {
    pub ok: bool,
    /// 实际拉到的目标镜像引用。
    pub target: String,
    /// 提示文案。
    pub message: String,
    /// 是否真的拉到了新镜像并启动重建（false = 同版本刷新时远端无变化，直接提示已是最新，不重启面板）。
    #[serde(default = "default_true")]
    pub changed: bool,
}

#[allow(dead_code)] // serde default 函数指针，Rust 编译器不识别序列化期引用
fn default_true() -> bool {
    true
}

/// 快照刷新状态（关于页当前版本旁「版本刷新」入口用）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotStatus {
    /// 当前运行的是否为预发布 / snapshot 版本。
    pub is_snapshot: bool,
    /// 当前镜像 tag（如 1.3.0-snapshot）。
    pub tag: String,
    /// 当前容器具名镜像引用（含用户配置的镜像源前缀）。
    pub image: String,
    /// 远端同 tag 是否有新构建；None = 网络受限 / 自建镜像，无法判定（按钮仍可用）。
    pub has_refresh: Option<bool>,
    /// 远端 manifest 顶层 digest（best-effort，便于排障）。
    pub remote_digest: Option<String>,
}

/// 升级模式：常规升级受版本保护；同版本快照刷新按设计允许同名覆盖。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpgradeMode {
    Normal { allow_downgrade: bool },
    SnapshotRefresh,
}

/// helper 容器携带的重建规格（通过 ZW_UPDATER_SPEC 环境变量注入 JSON）。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct UpdaterSpec {
    /// 面板容器名。
    panel_name: String,
    /// 目标新镜像引用。
    new_image: String,
    /// 旧镜像 ID（回滚用）。
    old_image_id: String,
    /// 升级前最近一次正式版的镜像引用（snapshot 失败/回滚优先目标）。
    stable_image: String,
    /// 对应的正式版版本号。
    stable_version: String,
}

/// 升级历史（随数据卷持久化）：记录升级前稳定版与数据快照，供 snapshot 回滚用。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct UpgradeHistory {
    /// 最近一次已知正式版版本号（如 1.1.0）。
    stable_version: String,
    /// 对应镜像引用（tag 或 ID，优先 tag 以便本地缺失时可重新拉取）。
    stable_image: String,
    /// 本次升级前的版本号。
    previous_version: String,
    /// 本次升级前的镜像引用。
    previous_image: String,
    /// 升级前数据快照相对数据目录的路径（如 .zw-pre-upgrade/20261222-010000）。
    data_snapshot: Option<String>,
    updated_at_ms: u64,
}

fn upgrade_history_file() -> std::path::PathBuf {
    upgrade_state_file().with_file_name("panel-upgrade-history.json")
}

fn read_history() -> UpgradeHistory {
    std::fs::read_to_string(upgrade_history_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn write_history(h: &UpgradeHistory) {
    let path = upgrade_history_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(json) = serde_json::to_string_pretty(h) {
        if std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
            tracing::warn!("[updater] 写入升级历史失败（回滚信息可能缺失）");
        }
    }
}

/// 升级前给面板数据目录的 6 个 JSON 文档做轻量快照（保持最近 3 份）。
/// 目的：跨版本迁移若引入破坏性变更，可人工从快照还原；正常回滚不自动还原快照，
/// 因为 1.1.0 起 SQLite 主存 + JSON 镜像双写，当前数据本身就能被旧版读取。
fn snapshot_data_before_upgrade() -> Option<String> {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    let data_dir = std::path::Path::new(&panel_data).parent()?;
    let root = data_dir.join(".zw-pre-upgrade");
    let _ = std::fs::create_dir_all(&root);
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let dest = root.join(&stamp);
    let mut copied = 0usize;
    for doc in crate::store::ALL_DOCS {
        let Ok(src) = crate::store::json::JsonDocStore::file_for(data_dir, doc) else { continue };
        if src.is_file() {
            if std::fs::copy(&src, dest.join(src.file_name().unwrap_or_default())).is_ok() {
                copied += 1;
            }
        }
    }
    if copied == 0 {
        return None;
    }
    // 轮转：只保留最近 3 份
    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .ok()
        .map(|it| it.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    dirs.sort();
    while dirs.len() > 3 {
        let old = dirs.remove(0);
        let _ = std::fs::remove_dir_all(&old);
    }
    crate::journal::append_panel("INFO", &format!("[升级] 已备份升级前 {copied} 个 JSON 文档到 .zw-pre-upgrade/{stamp}"));
    Some(format!(".zw-pre-upgrade/{stamp}"))
}

/// 当前运行版是否为正式版（dev / snapshot / 无法解析均视为非稳定版）。
fn is_stable_version(v: &str) -> bool {
    crate::release::parse_version(v).map(|(_, pre)| pre.is_none()).unwrap_or(false)
}

/// 从本地镜像清单找同仓库最高正式版 tag（离线可用；升级失败时网络可能不通）。
async fn discover_local_stable(d: &bollard::Docker, repository: &str) -> Option<(String, String)> {
    let prefix = format!("{repository}:");
    let images = d
        .list_images(None::<bollard::query_parameters::ListImagesOptions>)
        .await
        .ok()?;
    let mut best: Option<(crate::release::SemverTuple, String, String)> = None;
    for img in images {
        for tag in img.repo_tags {
            let Some(ver) = tag.strip_prefix(&prefix) else { continue };
            let Some((base, None)) = crate::release::parse_version(ver) else { continue };
            if best.as_ref().map_or(true, |(b, _, _)| base > *b) {
                best = Some((base, ver.trim_start_matches('v').to_string(), tag.clone()));
            }
        }
    }
    best.map(|(_, ver, tag)| (ver, tag))
}

/// 补录稳定版：本地镜像优先，其次远端正式版 tag（供存量 snapshot 实例首次启用回滚能力）。
async fn discover_stable_version(d: &bollard::Docker, repository: &str) -> Option<(String, String)> {
    if let Some(hit) = discover_local_stable(d, repository).await {
        return Some(hit);
    }
    let ver = crate::release::check_for_update().await.latest?;
    if !is_stable_version(&ver) {
        return None;
    }
    Some((ver.clone(), format!("{repository}:{ver}")))
}

/// env 数组 → map（保留最后一个同名值）。
fn env_map(entries: Option<&Vec<String>>) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some(entries) = entries {
        for e in entries {
            if let Some((k, v)) = e.split_once('=') {
                m.insert(k.to_string(), v.to_string());
            }
        }
    }
    m
}

/// 从镜像引用推导 repository（去掉 tag / digest）。
fn repository_of(image_ref: &str) -> String {
    let no_digest = image_ref.split('@').next().unwrap_or(image_ref);
    // 只在最后一个 / 之后找 :，避免误伤带端口的 registry（如 localhost:5000/repo）。
    match no_digest.rfind('/') {
        Some(slash) => {
            let after = &no_digest[slash + 1..];
            if let Some(colon) = after.rfind(':') {
                format!("{}{}", &no_digest[..slash + 1], &after[..colon])
            } else {
                no_digest.to_string()
            }
        }
        None => {
            if let Some(colon) = no_digest.rfind(':') {
                no_digest[..colon].to_string()
            } else {
                no_digest.to_string()
            }
        }
    }
}

/// 主网络选择：沿用旧容器创建时的那张（NetworkMode），否则取第一张非应用网络。
/// 绝不能取应用专用网络当主网络——否则面板默认网关指向应用网，反代 502。
fn choose_primary_network(inspect: &ContainerInspectResponse) -> Option<String> {
    let nets = inspect.network_settings.as_ref().and_then(|n| n.networks.as_ref());
    let names: Vec<String> = nets.map(|n| n.keys().cloned().collect()).unwrap_or_default();
    let mode = inspect
        .host_config
        .as_ref()
        .and_then(|h| h.network_mode.clone())
        .unwrap_or_default();
    if !mode.is_empty() && names.contains(&mode) {
        return Some(mode);
    }
    let inst_net = instance_network();
    names
        .iter()
        .find(|n| *n != &inst_net)
        .cloned()
        .or_else(|| names.first().cloned())
}

/// 拉取镜像（带无进度超时守卫）；返回 Err 表示拉取失败。
/// 与 docker_image::pull_image 的区别：这里拉的是「面板镜像」（任意 ref），不是应用镜像，
/// 且不写 PULL_STATE（前端应用镜像进度条不相关）。
async fn pull_image_ref(image_ref: &str) -> Result<(), String> {
    let Some(d) = docker_opt() else {
        return Err("docker.sock 不可用，无法拉取面板镜像".into());
    };
    pull_progress_begin(image_ref);
    let stall = Duration::from_millis(pull_stall_min() * 60_000);
    let opts = CreateImageOptions {
        from_image: Some(image_ref.to_string()),
        ..Default::default()
    };
    let mut stream = d.create_image(Some(opts), None, None);
    let mut last_progress = Instant::now();
    let mut last_key: HashMap<String, String> = HashMap::new();
    let mut layers: LayerMap = HashMap::new();
    let mut result = Ok(());
    while let Some(ev) = stream.next().await {
        if UPDATE_CANCEL.load(Ordering::SeqCst) {
            result = Err("面板升级已被手动取消".into());
            break;
        }
        match &ev {
            Ok(info) => {
                record_pull_event(image_ref, &mut layers, info);
                let id = info.id.clone().unwrap_or_default();
                let key = format!(
                    "{}|{}",
                    info.status.clone().unwrap_or_default(),
                    info.progress_detail.as_ref().and_then(|p| p.current).unwrap_or(0)
                );
                if last_key.get(&id).map(|k| k != &key).unwrap_or(true) {
                    last_key.insert(id, key);
                    last_progress = Instant::now();
                }
                if let Some(ed) = &info.error_detail {
                    let msg = ed.message.clone().unwrap_or_default();
                    if !msg.is_empty() {
                        result = Err(msg);
                        break;
                    }
                }
                if let Some(status) = &info.status {
                    let s = status.to_lowercase();
                    if s.contains("error") || s.contains("failed") {
                        result = Err(status.clone());
                        break;
                    }
                }
            }
            Err(e) => {
                result = Err(format!("{e}"));
                break;
            }
        }
        if last_progress.elapsed() >= stall {
            result = Err(format!(
                "拉取面板镜像 {} 分钟无进度，判定网络卡死并中止（建议配置镜像源或预拉取）",
                pull_stall_min()
            ));
            break;
        }
    }
    pull_progress_end(result.is_ok(), result.as_ref().err().map(|s| s.as_str()));
    result
}

/// 从镜像引用推导 tag（只在最后一个 / 之后找 :，兼容带端口 registry）。
fn tag_of(image_ref: &str) -> String {
    let no_digest = image_ref.split('@').next().unwrap_or(image_ref);
    let after = match no_digest.rfind('/') {
        Some(slash) => &no_digest[slash + 1..],
        None => no_digest,
    };
    match after.rfind(':') {
        Some(colon) => after[colon + 1..].to_string(),
        None => String::new(),
    }
}

/// 查询当前快照是否有同版本覆盖新构建（best-effort，不阻塞页面）。
pub async fn snapshot_status() -> SnapshotStatus {
    let empty = SnapshotStatus {
        is_snapshot: false,
        tag: String::new(),
        image: String::new(),
        has_refresh: None,
        remote_digest: None,
    };
    let Some(d) = docker_opt() else { return empty };
    let Ok(inspect) = d.inspect_container(&panel_container(), None).await else { return empty };
    let image = inspect.config.as_ref().and_then(|c| c.image.clone()).unwrap_or_default();
    let tag = tag_of(&image);
    let is_snapshot = crate::release::parse_version(&tag)
        .map(|(_, pre)| pre.is_some())
        .unwrap_or(false);
    let mut status = SnapshotStatus {
        is_snapshot,
        tag,
        image: image.clone(),
        has_refresh: None,
        remote_digest: None,
    };
    if !status.is_snapshot || image.is_empty() {
        return status;
    }
    let local_id = inspect.image.clone().unwrap_or_default();
    let local_digests = match d.inspect_image(&image, None::<bollard::query_parameters::InspectImageOptions>).await {
        Ok(info) => info.repo_digests.unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    status.has_refresh = crate::docker_image::remote_tag_has_new_build(&image, &local_id, &local_digests).await;
    status
}

/// 面板侧入口：拉新镜像 + 派生 updater 容器，立即返回。
/// 仅系统管理员可调用（由路由层保证）。
/// `target`：可选的显式目标 tag（如 `1.2.0-snapshot`）——用于发布预览 / 快照迭代：
/// 绕过「更新检查的 latest」（正式版运行时看不到 prerelease tag），版本保护仍生效。
/// 请求取消进行中的面板升级：中断镜像拉取、放弃重建，面板保持当前版本。
/// 升级锁由进行中的升级自然退出时释放（拉取循环秒级响应取消标志），不在这里强清，
/// 避免旧任务退出路径误清新一轮升级的锁。
/// 返回 true = 已受理取消请求（确有升级在进行）。
pub fn request_cancel() -> bool {
    if UPDATE_IN_FLIGHT.load(Ordering::SeqCst) {
        UPDATE_CANCEL.store(true, Ordering::SeqCst);
        crate::journal::append_panel("WARN", "面板升级：收到取消请求，将中断拉取并放弃重建");
        true
    } else {
        false
    }
}

pub async fn trigger(target: Option<String>) -> Result<UpgradeStart, String> {
    trigger_inner(target, UpgradeMode::Normal { allow_downgrade: false }).await
}

/// 「版本刷新」：按当前镜像 tag 重新拉取，远端同名覆盖后直接重建面板；
/// 无变化则秒回 changed=false，不重启面板。snapshot 按设计允许等版本覆盖，故跳过版本保护。
pub async fn trigger_refresh() -> Result<UpgradeStart, String> {
    trigger_inner(None, UpgradeMode::SnapshotRefresh).await
}

/// 手动回滚到升级前最近一次稳定版（snapshot 出问题时用）：允许降级，跳过版本保护。
/// 仅系统管理员可调用（由路由层保证）。
pub async fn trigger_rollback_stable() -> Result<UpgradeStart, String> {
    let mut h = read_history();
    if !is_stable_version(&h.stable_version) {
        // 存量 snapshot 实例（升级前尚无历史记录）：从本地镜像 / 远端 tag 补录最高正式版
        let d = docker_opt().ok_or("docker.sock 不可用，无法回滚".to_string())?;
        let inspect = d.inspect_container(&panel_container(), None).await.ok();
        let current_ref = inspect
            .as_ref()
            .and_then(|i| i.config.as_ref())
            .and_then(|c| c.image.clone())
            .unwrap_or_default();
        let repository = repository_of(&current_ref);
        let (ver, tag) = discover_stable_version(&d, &repository).await
            .ok_or_else(|| "未发现可用的稳定版镜像，请使用「指定版本升级」手动选择正式版 tag".to_string())?;
        h.stable_version = ver;
        h.stable_image = tag;
        write_history(&h);
    }
    let ver = h.stable_version.trim_start_matches('v').to_string();
    trigger_inner(Some(ver), UpgradeMode::Normal { allow_downgrade: true }).await
}

async fn trigger_inner(target: Option<String>, mode: UpgradeMode) -> Result<UpgradeStart, String> {
    if UPDATE_IN_FLIGHT.load(Ordering::SeqCst) {
        return Err("面板升级已在进行中，请稍候（可先在「关于」页取消当前升级）".into());
    }
    // 新升级开始：清掉上一次的取消请求。
    UPDATE_CANCEL.store(false, Ordering::SeqCst);
    // 先占位；失败路径复位，成功路径面板进程会被替换（复位无意义）。
    UPDATE_IN_FLIGHT.store(true, Ordering::SeqCst);
    // helper 静默失败兜底解锁：十分钟后允许重试。
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(UPDATE_LOCK_MS)).await;
        UPDATE_IN_FLIGHT.store(false, Ordering::SeqCst);
    });

    match launch_updater(target, mode).await {
        Ok(start) => {
            // 同版本刷新未拉到新构建时不会重启面板，立即释放升级锁
            if !start.changed {
                UPDATE_IN_FLIGHT.store(false, Ordering::SeqCst);
            }
            Ok(start)
        }
        Err(e) => {
            UPDATE_IN_FLIGHT.store(false, Ordering::SeqCst);
            Err(e)
        }
    }
}

async fn launch_updater(explicit_target: Option<String>, mode: UpgradeMode) -> Result<UpgradeStart, String> {
    let allow_downgrade = matches!(mode, UpgradeMode::Normal { allow_downgrade: true });
    let refresh = mode == UpgradeMode::SnapshotRefresh;
    let Some(d) = docker_opt() else {
        return Err("docker.sock 不可用，无法升级面板".into());
    };
    let inspect = d
        .inspect_container(&panel_container(), None)
        .await
        .map_err(|e| format!("读取面板容器信息失败：{e}"))?;
    let panel_name = inspect
        .name
        .as_deref()
        .unwrap_or("")
        .trim_start_matches('/')
        .to_string();
    let panel_name = if panel_name.is_empty() { panel_container() } else { panel_name };
    let current_ref = inspect
        .config
        .as_ref()
        .and_then(|c| c.image.clone())
        .unwrap_or_default();
    if current_ref.is_empty() {
        return Err("无法确定面板当前镜像引用，升级中止".into());
    }
    let old_image_id = inspect.image.clone().unwrap_or_default();
    let repository = repository_of(&current_ref);

    // 显式指定目标（快照 / 预发布预览）：只拉该 tag，不回退 latest（拉不到就如实报错，
    // 绝不悄悄换成别的版本）。tag 白名单字符校验 + 去 v 前缀。
    let explicit = explicit_target.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|t| {
        let t = t.trim_start_matches('v');
        if t.is_empty()
            || !t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        {
            return Err(format!("非法的目标版本 tag：{t}"));
        }
        Ok(t.to_string())
    }).transpose()?;
    // 未显式指定目标时，只拉「检查更新」宣告的正式版；绝不回退 :latest
    // （:latest 可能指向未正式发布的镜像，且拉取瞬间会漂移）；快照迭代请用指定版本升级。
    let announced = crate::release::version_info().latest;
    let mut candidates: Vec<String> = Vec::new();
    if refresh {
        // 「版本刷新」只重拉当前具名镜像（含镜像源前缀），不换 tag、不回退 latest。
        // 仅预发布版本允许同名覆盖；正式版请走检查更新或指定版本升级。
        let cur_tag = tag_of(&current_ref);
        if crate::release::parse_version(&cur_tag).map(|(_, pre)| pre.is_none()).unwrap_or(true) {
            return Err("当前不是 snapshot / 预发布版本，无需刷新；正式版请使用「检查更新」升级".into());
        }
        candidates.push(current_ref.clone());
    } else if let Some(t) = &explicit {
        candidates.push(format!("{repository}:{t}"));
    } else if let Some(ver) = announced.filter(|v| !v.is_empty()) {
        let ver = ver.trim_start_matches('v');
        // 二次防线：无 target 的自动发现链路只接受正式版，拒绝任何 prerelease
        if crate::release::parse_version(ver).map(|(_, pre)| pre.is_none()).unwrap_or(false) {
            candidates.push(format!("{repository}:{ver}"));
        }
    }
    if candidates.is_empty() {
        return Err("未发现可用的正式版更新；如需升级到快照 / 预发布，请使用「指定版本升级」".into());
    }

    let mut target = String::new();
    let mut last_err = String::new();
    for candidate in &candidates {
        tracing::warn!(image = %candidate, "面板自升级：开始拉取镜像");
        crate::journal::append_panel("WARN", &format!("面板自升级：开始拉取 {candidate}"));
        match pull_image_ref(candidate).await {
            Ok(()) => {
                target = candidate.clone();
                break;
            }
            Err(e) => {
                last_err = e.clone();
                let hint = if candidate == candidates.last().unwrap() { "" } else { "，尝试回退 tag" };
                tracing::warn!(image = %candidate, error = %e, "面板自升级：拉取失败{}", hint);
                crate::journal::append_panel("WARN", &format!("拉取 {candidate} 失败：{e}{hint}"));
            }
        }
    }
    if target.is_empty() {
        return Err(format!("拉取面板镜像失败：{last_err}"));
    }
    // 拉取期间被取消：镜像已到本地可留作缓存，但不再重建面板。
    if UPDATE_CANCEL.load(Ordering::SeqCst) {
        return Err("面板升级已被手动取消，保持当前版本".into());
    }
    // 同版本快照刷新：拉取完成后比对本地 image ID；远端未覆盖则直接返回，不重启面板、不写升级历史。
    if refresh {
        let pulled_id = d
            .inspect_image(&target, None::<bollard::query_parameters::InspectImageOptions>)
            .await
            .ok()
            .and_then(|i| i.id)
            .unwrap_or_default();
        if !pulled_id.is_empty() && !old_image_id.is_empty() && pulled_id == old_image_id {
            let msg = format!("{target} 已是最新构建，无需重建面板");
            crate::journal::append_panel("INFO", &format!("[刷新] {msg}"));
            return Ok(UpgradeStart {
                ok: true,
                target: target.clone(),
                message: msg,
                changed: false,
            });
        }
        crate::journal::append_panel("INFO", &format!("[刷新] {target} 已覆盖为新构建，开始重建面板"));
    }
    // 版本保护：从 target 引用取 tag，拒绝降级 / 重复升级（:latest 无法比较则放行）。
    let target_tag = tag_of(&target);
    if refresh {
        // snapshot 按设计同名覆盖等版本放行；此处仅作日志标记
        crate::journal::append_panel("INFO", &format!("面板快照刷新：{target}（同版本覆盖，跳过版本保护）"));
    } else if !allow_downgrade {
        guard_not_downgrade(&crate::release::panel_version(), &target_tag)?;
    } else {
        crate::journal::append_panel("INFO", &format!("面板手动回滚：{target}（允许降级，跳过版本保护）"));
    }
    // 记录升级前稳定版与数据快照：snapshot 失败自动回滚 / 手动回滚都据此回到稳定版本。
    let current_version = crate::release::panel_version();
    let mut history = read_history();
    if is_stable_version(&current_version) {
        history.stable_version = current_version.clone();
        history.stable_image = current_ref.clone();
    } else if !is_stable_version(&history.stable_version) {
        // 存量 snapshot 实例首次升级：补录稳定版，供本次失败自动回滚与后续手动回滚使用
        if let Some((ver, tag)) = discover_stable_version(&d, &repository).await {
            history.stable_version = ver;
            history.stable_image = tag;
        }
    }
    // 稳定版镜像本地缺失时预先拉取：确保升级失败能直接自动回滚到稳定版（而不是退回旧 snapshot）。
    // best-effort：拉取失败不阻塞升级，回滚时仍会回退 old_image_id 保底。
    if !history.stable_image.is_empty()
        && !history.stable_image.starts_with("sha256:")
        && d.inspect_image(
            &history.stable_image,
            None::<bollard::query_parameters::InspectImageOptions>,
        ).await.is_err()
    {
        tracing::info!(image = %history.stable_image, "升级前预拉稳定版镜像（供失败回滚）");
        crate::journal::append_panel("INFO", &format!("[升级] 预拉稳定版镜像 {}（供失败回滚）", history.stable_image));
        if let Err(e) = pull_image_ref(&history.stable_image).await {
            tracing::warn!(image = %history.stable_image, error = %e, "[updater] 预拉稳定版失败，失败时将回退升级前镜像");
        }
    }
    history.previous_version = current_version.clone();
    history.previous_image = current_ref.clone();
    history.data_snapshot = snapshot_data_before_upgrade().or(history.data_snapshot);
    history.updated_at_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
    write_history(&history);
    tracing::info!(image = %target, stable = %history.stable_version, "面板自升级：镜像已拉取，派生 updater 容器重建面板");
    crate::journal::append_panel("INFO", &format!("面板自升级：{target} 已拉取，派生 updater 容器重建面板（回滚稳定版：{}，数据 / 登录保留）", history.stable_version));

    // 抓 docker.sock 的 bind（宿主路径因平台而异），原样透传给 helper。
    let all_binds = inspect.host_config.as_ref().and_then(|h| h.binds.clone()).unwrap_or_default();
    let socket_bind = all_binds
        .iter()
        .find(|b| b.contains("docker.sock"))
        .cloned()
        .unwrap_or_else(|| "/var/run/docker.sock:/var/run/docker.sock".into());
    // 数据卷 bind（容器侧挂到 /data）：透传给 helper，使其能写升级结果文件 / journal，
    // 让「升级失败已回滚」也能被前端读到（成功则由新面板启动时自行检测版本变化落盘）。
    let data_bind = all_binds
        .iter()
        .find(|b| {
            let parts: Vec<&str> = b.split(':').collect();
            parts.len() >= 2 && parts[1].trim_end_matches("/").ends_with("/data")
        })
        .cloned();
    let mut helper_binds = vec![socket_bind];
    if let Some(db) = data_bind {
        helper_binds.push(db);
    }
    let network_mode = inspect
        .host_config
        .as_ref()
        .and_then(|h| h.network_mode.clone())
        .unwrap_or_default();

    let spec = UpdaterSpec {
        panel_name: panel_name.clone(),
        new_image: target.clone(),
        old_image_id: old_image_id.clone(),
        stable_image: history.stable_image.clone(),
        stable_version: history.stable_version.clone(),
    };
    let spec_json = serde_json::to_string(&spec).map_err(|e| format!("序列化升级规格失败：{e}"))?;

    // 删除遗留 updater（上次可能静默失败）。
    let _ = d
        .remove_container(
            &updater_container(),
            Some(RemoveContainerOptions { force: true, ..Default::default() }),
        )
        .await;

    // helper 用「当前正在运行的镜像」（inspect.Image = 镜像 ID）启动，而不是目标新镜像——
    // 因为 updater 逻辑（ZW_UPDATER 分派）是随版本演进的，当前镜像必然包含「触发升级的这个二进制」
    // 的逻辑；若用目标镜像，遇到目标版本尚不含 updater 逻辑时会静默失败。用当前镜像彻底消除自举风险。
    // 职责由 ZW_UPDATER=1 环境变量切换到 run_updater（不启动 HTTP 服务）。
    let helper_image = if old_image_id.is_empty() {
        current_ref.clone()
    } else {
        old_image_id.clone()
    };
    let body = ContainerCreateBody {
        image: Some(helper_image),
        env: Some(vec!["ZW_UPDATER=1".into(), format!("ZW_UPDATER_SPEC={spec_json}")]),
        // 覆盖镜像 CMD（默认 /app/zhiwei-control），保持入口不变——分派靠 env。
        entrypoint: Some(vec!["/app/zhiwei-control".into()]),
        labels: Some(HashMap::from([("zhiwei.updater".into(), "1".into())])),
        host_config: Some(HostConfig {
            binds: Some(helper_binds),
            network_mode: if network_mode.is_empty() { None } else { Some(network_mode) },
            restart_policy: Some(bollard::models::RestartPolicy {
                name: Some(bollard::models::RestartPolicyNameEnum::NO),
                maximum_retry_count: None,
            }),
            // daemon 监控进程退出即删容器（等同 docker --rm）：正常退出、甚至被 kill 都零残留；
            // 关键事件已写 journal，不依赖 docker logs 回看。极端情况（daemon 未及删除）由
            // launch_updater 的遗留清理兜底。
            auto_remove: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };
    d.create_container(
        Some(CreateContainerOptions {
            name: Some(updater_container()),
            platform: String::new(),
        }),
        body,
    )
    .await
    .map_err(|e| format!("创建 updater 容器失败：{e}"))?;
    d.start_container(&updater_container(), None)
        .await
        .map_err(|e| format!("启动 updater 容器失败：{e}"))?;

    Ok(UpgradeStart {
        ok: true,
        target: target.clone(),
        message: format!("已拉取 {target}，面板将在数秒后自动重启完成升级（数据 / 登录保留）"),
        changed: true,
    })
}

/// 用旧容器配置 + 目标镜像构造重建参数。
/// old_baked：旧镜像 baked env（用于区分「运行时新增」与「镜像自带」变量）；None 表示无旧镜像信息。
/// 剥离遮罩镜像内前端的遗留 bind（宿主 web-dist 热更目录）。Destination = bind 第二段。
fn strip_shadow_binds(hc: &mut Option<HostConfig>) {
    let Some(hc) = hc else { return };
    if let Some(binds) = hc.binds.as_mut() {
        binds.retain(|b| {
            let dst = b.split(':').nth(1).unwrap_or("");
            !dst.starts_with("/app/web-dist")
        });
    }
}

async fn recreate_body(
    d: &bollard::Docker,
    inspect: &ContainerInspectResponse,
    image_ref: &str,
    old_baked: &ImageConfig,
) -> Result<ContainerCreateBody, String> {
    let cfg = inspect.config.as_ref();
    let running_env = env_map(cfg.and_then(|c| c.env.as_ref()));
    let old_env = env_map(old_baked.env.as_ref());
    let new_baked = d
        .inspect_image(image_ref, None::<bollard::query_parameters::InspectImageOptions>)
        .await
        .map_err(|e| format!("inspect 新镜像失败：{e}"))?
        .config
        .unwrap_or_default();
    let new_env = env_map(new_baked.env.as_ref());

    // 以新镜像 baked 为底，叠加旧容器的运行时变量（排除版本号、排除仍是镜像自带且值未变的）。
    let mut final_env = new_env.clone();
    for (key, value) in &running_env {
        if is_version_key(key) {
            continue;
        }
        if old_env.get(key) != Some(value) || !new_env.contains_key(key) {
            final_env.insert(key.clone(), value.clone());
        }
    }
    let final_env: Vec<String> = final_env
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();

    // 遗留挂载治理：web-dist 曾用宿主目录热更 UI（Node 时代「免重建镜像」做法），镜像化升级后
    // 该 bind 会遮住镜像内新前端（实测 1.3.0-snapshot 面板后端已是新版、前端永远旧版）——
    // 自升级重建一律剥离指向 /app/web-dist 的 bind，让前端始终跟随镜像。
    let mut host_config = inspect.host_config.clone();
    strip_shadow_binds(&mut host_config);

    let mut body = ContainerCreateBody {
        // 不复制旧 hostname（= 旧短 ID，重建后指向已删容器，网络探测失败）。
        // 容器名由 create_container options 指定，不写进 body。
        user: cfg.and_then(|c| c.user.clone()),
        domainname: cfg.and_then(|c| c.domainname.clone()),
        env: Some(final_env),
        cmd: cfg.and_then(|c| c.cmd.clone()),
        entrypoint: cfg.and_then(|c| c.entrypoint.clone()),
        labels: cfg.and_then(|c| c.labels.clone()),
        working_dir: cfg.and_then(|c| c.working_dir.clone()),
        exposed_ports: cfg.and_then(|c| c.exposed_ports.clone()),
        stop_signal: cfg.and_then(|c| c.stop_signal.clone()),
        stop_timeout: cfg.and_then(|c| c.stop_timeout),
        image: Some(image_ref.to_string()),
        host_config,
        ..Default::default()
    };

    // 主网络随 create 指定：沿用旧容器创建时的那张，别名剔除旧容器短 ID 前缀。
    let inst_net = instance_network();
    if let Some(primary) = choose_primary_network(inspect) {
        let aliases: Vec<String> = inspect
            .network_settings
            .as_ref()
            .and_then(|n| n.networks.as_ref())
            .and_then(|nets| nets.get(&primary))
            .and_then(|e| e.aliases.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|a| !inspect.id.as_deref().unwrap_or("").starts_with(a.as_str()))
            .collect();
        let mut ep = bollard::models::EndpointSettings {
            aliases: if aliases.is_empty() { None } else { Some(aliases) },
            ..Default::default()
        };
        // 应用专用网络不能当默认网关。
        if primary == inst_net {
            ep.gw_priority = Some(-1);
        }
        body.networking_config = Some(NetworkingConfig {
            endpoints_config: Some(HashMap::from([(primary, ep)])),
        });
    }
    Ok(body)
}

/// 用预构建的规格完成重建：删旧容器 → create → 接次要网络 → 启动。返回新容器 ID。
/// 只做 Docker 快操作，不做任何可失败的准备工作（规格必须先经 `recreate_body` 预构建），
/// 把面板停机窗口压到最小，且任何失败都能立即用另一套预构建规格恢复。
async fn apply_body(
    d: &bollard::Docker,
    inspect: &ContainerInspectResponse,
    body: ContainerCreateBody,
    panel_name: &str,
) -> Result<String, String> {
    let _ = d
        .remove_container(
            panel_name,
            Some(RemoveContainerOptions { force: true, ..Default::default() }),
        )
        .await;
    let new_id = d
        .create_container(
            Some(CreateContainerOptions {
                name: Some(panel_name.to_string()),
                platform: String::new(),
            }),
            body,
        )
        .await
        .map_err(|e| format!("重建面板容器失败：{e}"))?
        .id;

    // 次要网络在 create 后逐个 connect（主网络已随 create 指定）。
    let primary = choose_primary_network(inspect);
    let nets: Vec<String> = inspect
        .network_settings
        .as_ref()
        .and_then(|n| n.networks.as_ref())
        .map(|n| n.keys().cloned().collect())
        .unwrap_or_default();
    let inst_net = instance_network();
    for net in nets {
        if Some(&net) == primary.as_ref() {
            continue;
        }
        let req = bollard::models::NetworkConnectRequest {
            container: new_id.clone(),
            endpoint_config: Some(bollard::models::EndpointSettings {
                gw_priority: if net == inst_net { Some(-1) } else { None },
                ..Default::default()
            }),
        };
        if let Err(e) = d.connect_network(&net, req).await {
            // 次要网络失败不致命，面板启动时会自行补接。
            tracing::warn!(network = %net, error = %e, "updater：连接次要网络失败（忽略）");
        }
    }

    d.start_container(&new_id, None)
        .await
        .map_err(|e| format!("启动新面板容器失败：{e}"))?;
    Ok(new_id)
}

/// 面板容器内监听端口（用于升级后的 HTTP 健康探活，默认 8080）。
fn panel_internal_port() -> u16 {
    std::env::var("ZW_RS_BIND")
        .ok()
        .and_then(|s| s.rsplit(':').next().and_then(|p| p.parse().ok()))
        .unwrap_or(8080)
}

/// 同网络内 HTTP 探活：请求新面板的 /api/public/version，200 才算真正起来。
/// 仅靠容器 running 会把「进程活着但事件循环卡死」误判为成功（血泪教训），故加这一层。
///
/// 候选地址依次尝试（生产教训 1.1.0 首次真机升级回滚）：
///  - ZW_PANEL_PROBE_HOST（显式覆盖，最高优先）
///  - 容器私网 IP（首选：Host 白名单 is_allowed_host 对私网 IP 恒放行）
///  - 容器名（同网络 DNS 可解析，但单标签 Host 会被 ZW_ALLOWED_HOSTS 门禁
///    拒 400——is_internal_upstream_host 要求配 X-Forwarded-Host 才放行）
///  - 127.0.0.1（helper 容器内指向 helper 自身，仅最后兜底）
async fn http_probe(candidates: &[String], port: u16) -> bool {
    let client = match reqwest::Client::builder().timeout(Duration::from_secs(3)).build() {
        Ok(c) => c,
        Err(_) => return false,
    };
    for host in candidates {
        if host.is_empty() {
            continue;
        }
        let u = format!("http://{host}:{port}/api/public/version");
        if let Ok(resp) = client.get(&u).send().await {
            if resp.status().is_success() {
                return true;
            }
        }
    }
    false
}

/// 从容器 inspect 提取探活 IP。**必须优先取主网络（HostConfig.NetworkMode 那张）的 IP**：
/// 面板常挂多张网（主网 + 应用专用网 zhiwei-instances），helper 只随主网络启动，
/// 跨网 IP 不可达（生产实锤 1.1.0 二次回滚：HashMap 随机序抽中 zhiwei-instances 的 IP，
/// helper 路由不通→探活超时→误判回滚）。主网 IP 不在列表时才退回任一 IP。
fn probe_ip_from(info: &ContainerInspectResponse) -> Option<String> {
    let nets = info.network_settings.as_ref()?.networks.as_ref()?;
    let pick = |name: &str| {
        nets.get(name)
            .and_then(|e| e.ip_address.as_deref())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
    };
    if let Some(primary) = info
        .host_config
        .as_ref()
        .and_then(|h| h.network_mode.as_deref())
        .filter(|s| !s.is_empty())
        .and_then(pick)
    {
        return Some(primary);
    }
    nets.values()
        .find_map(|e| e.ip_address.as_deref())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// 等待面板容器稳定运行：连续 STABLE_WINDOW_MS 处于 running / 非 restarting /
///（有 healthcheck 时）healthy / HTTP 探活 200。任一不满足则重置稳定计时。
/// 容器连续多轮退出/重启（真崩溃循环）时提前中止，不等满总超时；期间每 15s 写一条进度日志。
async fn wait_stable(d: &bollard::Docker, name: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let started = Instant::now();
    let mut stable_since: Option<Instant> = None;
    let port = panel_internal_port();
    let mut probe_ip = String::new();
    let mut bad_state_streak = 0u32;
    let mut last_progress_log = Instant::now();
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(2_000)).await;
        // 探活候选：显式覆盖 > 容器 IP > 容器名 > 127.0.0.1（理由见 http_probe 注释）。
        let mut candidates: Vec<String> = Vec::new();
        match std::env::var("ZW_PANEL_PROBE_HOST") {
            Ok(h) if !h.trim().is_empty() => candidates.push(h.trim().to_string()),
            _ => {}
        }
        let mut state_desc = "未知".to_string();
        let container_ok = match d.inspect_container(name, None).await {
            Ok(info) => {
                if let Some(ip) = probe_ip_from(&info) {
                    probe_ip = ip;
                }
                let st = match info.state.as_ref() {
                    Some(s) => s,
                    None => { stable_since = None; state_desc = "无状态".into(); continue; }
                };
                let running = st.running.unwrap_or(false);
                let restarting = st.restarting.unwrap_or(false);
                if restarting || !running {
                    // 真崩溃循环：连续 3 轮（~6s）都没在运行，提前中止回滚，不干等总超时。
                    bad_state_streak += 1;
                    state_desc = if restarting { "重启中" } else { "未运行" }.into();
                    if bad_state_streak >= 3 {
                        tracing::error!(streak = bad_state_streak, "[updater] 新面板容器连续退出/重启，提前中止等待");
                        crate::journal::append_panel("WARN", "[升级] 新面板容器连续退出/重启，提前中止等待并回滚");
                        return false;
                    }
                } else {
                    bad_state_streak = 0;
                    state_desc = "运行中".into();
                }
                // 有 healthcheck 时要求 healthy；无 healthcheck 的部署不因此卡住。
                let health_ok = st.health.as_ref().map(|h| {
                    matches!(h.status, Some(bollard::models::HealthStatusEnum::HEALTHY))
                }).unwrap_or(true);
                running && !restarting && health_ok
            }
            Err(_) => false, // 重建间隙容器短暂不存在，不计入坏状态连击
        };
        if !probe_ip.is_empty() {
            candidates.push(probe_ip.clone());
        }
        candidates.push(panel_container());
        candidates.push("127.0.0.1".to_string());
        let probe_ok = http_probe(&candidates, port).await;
        if container_ok && probe_ok {
            if stable_since.is_none() {
                stable_since = Some(Instant::now());
            }
            if stable_since.map(|t| t.elapsed() >= Duration::from_millis(STABLE_WINDOW_MS)).unwrap_or(false) {
                return true;
            }
        } else {
            stable_since = None;
        }
        // 进度日志：长等待期间让面板日志能看到等待进展（容器状态 / 探活结果）。
        if last_progress_log.elapsed() >= Duration::from_millis(15_000) {
            last_progress_log = Instant::now();
            let waited = started.elapsed().as_secs();
            tracing::info!(waited_s = waited, container_ok, probe_ok, "[updater] 等待新面板稳定中");
            crate::journal::append_panel("INFO", &format!(
                "[升级] 等待新面板稳定中…已等 {waited}s（容器 {state_desc}，探活 {}）",
                if probe_ok { "通过" } else { "未通过" }
            ));
        }
    }
    false
}

/// updater 侧入口（由 main.rs 在 ZW_UPDATER=1 时分派）：重建面板，失败回滚。
/// 跑完即返回，main 据此退出进程。
pub async fn run_updater() {
    let spec: UpdaterSpec = match std::env::var("ZW_UPDATER_SPEC")
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
    {
        Some(s) => s,
        None => {
            tracing::error!("[updater] 缺少或非法 ZW_UPDATER_SPEC，退出");
            return;
        }
    };
    tracing::info!(panel = %spec.panel_name, image = %spec.new_image, "[updater] 开始重建面板");
    crate::journal::append_panel("INFO", &format!("[升级] updater 已接管，开始重建面板（目标镜像 {}）", spec.new_image));
    // 让面板先把成功响应发回前端，再动手停它。
    tokio::time::sleep(Duration::from_millis(HANDOFF_DELAY_MS)).await;

    let Some(d) = docker_opt() else {
        tracing::error!("[updater] docker.sock 不可用，退出");
        return;
    };

    // 停之前先抓旧配置（含网络、挂载、labels、env），停后就抓不到了。
    let inspect = match d.inspect_container(&spec.panel_name, None).await {
        Ok(i) => i,
        Err(e) => {
            tracing::error!(error = %e, "[updater] 抓取旧面板配置失败，退出");
            return;
        }
    };

    // 旧镜像 baked env（用于区分运行时变量）；inspect 失败按「无 baked」处理，多带几个变量无害。
    let old_baked: ImageConfig = if !spec.old_image_id.is_empty() {
        d.inspect_image(
            &spec.old_image_id,
            None::<bollard::query_parameters::InspectImageOptions>,
        )
        .await
        .ok()
        .and_then(|i| i.config)
        .unwrap_or_default()
    } else {
        ImageConfig::default()
    };

    // 万无一失设计：所有可失败的准备（inspect 镜像、构建容器规格）都在停面板之前完成，
    // 「面板停机」窗口压缩到 remove/create/start 三个快操作；新、旧两套规格都预构建，
    // 升级或回滚任一侧失败都能立即用另一侧恢复，面板绝不因准备失败而悬空。
    // 新规格构建失败 → 面板未被动过，直接退出（记 journal）。
    let new_body = match recreate_body(d, &inspect, &spec.new_image, &old_baked).await {
        Ok(b) => b,
        Err(e) => {
            let msg = format!("[升级] 构建新面板规格失败（面板未受影响，可重试）：{e}");
            tracing::error!("[updater] {msg}");
            crate::journal::append_panel("ERROR", &msg);
            write_result_state(&UpgradeResultState {
                version: String::new(),
                status: "failed".into(),
                at_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                message: "升级未开始：准备阶段失败，面板保持原样".into(),
            });
            return;
        }
    };
    // 旧规格（回滚用）预构建失败不阻塞升级，届时降级为运行时构建。
    let old_body = match recreate_body(d, &inspect, &spec.old_image_id, &old_baked).await {
        Ok(b) => Some(b),
        Err(e) => {
            let msg = format!("[升级] 预构建回滚规格失败（届时运行时构建）：{e}");
            tracing::warn!("[updater] {msg}");
            crate::journal::append_panel("WARN", &msg);
            None
        }
    };

    crate::journal::append_panel("INFO", "[升级] 停止旧面板，开始重建");
    let _ = d
        .stop_container(
            &spec.panel_name,
            Some(StopContainerOptions { t: Some(8), signal: None }),
        )
        .await;

    // 先尝试新镜像。
    let mut ok = false;
    match apply_body(d, &inspect, new_body, &spec.panel_name).await
    {
        Ok(_) => {
            crate::journal::append_panel("INFO", "[升级] 新面板容器已启动，等待稳定（健康 + HTTP 探活）");
            if wait_stable(d, &spec.panel_name, Duration::from_millis(STABLE_TIMEOUT_MS)).await {
                tracing::info!("[updater] 面板升级成功，新版本已稳定运行");
                ok = true;
            } else {
                tracing::error!("[updater] 新面板未在限时内稳定运行 → 回滚旧镜像");
                crate::journal::append_panel("WARN", "[升级] 新面板未在限时内稳定，回滚旧镜像");
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "[updater] 重建新面板失败 → 回滚旧镜像");
            crate::journal::append_panel("WARN", &format!("[升级] 重建新面板失败，回滚旧镜像：{e}"));
        }
    }

    // 从目标镜像引用提取版本 tag（供结果落盘）。
    let version_tag = spec
        .new_image
        .rfind(':')
        .and_then(|i| {
            let tag = &spec.new_image[i + 1..];
            if tag.contains('/') { None } else { Some(tag.to_string()) }
        })
        .unwrap_or_default();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    if ok {
        write_result_state(&UpgradeResultState {
            version: version_tag.clone(),
            status: "success".into(),
            at_ms: now_ms,
            message: format!("面板已升级到 {version_tag}"),
        });
    } else {
        // 升级失败：优先回滚到升级前最近一次稳定版（snapshot 场景），失败再回退升级前镜像。
        // 预构建的旧规格走秒级恢复；稳定版镜像本地缺失时 recreate_body 会 inspect 失败并自动退到下一候选。
        let mut candidates: Vec<(String, Option<ContainerCreateBody>)> = Vec::new();
        if !is_stable_version(&version_tag)
            && !spec.stable_image.is_empty()
            && spec.stable_image != spec.old_image_id
        {
            candidates.push((spec.stable_image.clone(), None));
        }
        if !spec.old_image_id.is_empty() {
            candidates.push((spec.old_image_id.clone(), old_body));
        }
        let mut recovered = None;
        let mut last_err = String::new();
        for (img_ref, prebuilt) in candidates {
            let res = match prebuilt {
                Some(b) => apply_body(d, &inspect, b, &spec.panel_name).await,
                None => match recreate_body(d, &inspect, &img_ref, &old_baked).await {
                    Ok(b) => apply_body(d, &inspect, b, &spec.panel_name).await,
                    Err(e) => Err(e),
                },
            };
            match res {
                Ok(_) => { recovered = Some(img_ref); break; }
                Err(e) => {
                    tracing::warn!(image = %img_ref, error = %e, "[updater] 回滚候选失败，尝试下一个");
                    last_err = e;
                }
            }
        }
        match recovered {
            Some(img_ref) => {
                tracing::error!(image = %img_ref, "[updater] 已回滚到原版本面板（升级失败）");
                crate::journal::append_panel("INFO", &format!("[升级] 失败已自动回滚到 {img_ref}"));
                write_result_state(&UpgradeResultState {
                    version: version_tag.clone(),
                    status: "rolled_back".into(),
                    at_ms: now_ms,
                    message: format!("升级到 {version_tag} 失败，已自动回滚到原版本"),
                });
            }
            None => {
                tracing::error!(error = %last_err, "[updater] 回滚失败，请手动 docker compose up -d 恢复");
                write_result_state(&UpgradeResultState {
                    version: version_tag.clone(),
                    status: "failed".into(),
                    at_ms: now_ms,
                    message: format!("升级到 {version_tag} 且回滚失败，请手动 docker compose up -d 恢复"),
                });
            }
        }
    }

    // 容器由 daemon AutoRemove 在进程退出时自动删除，无需自删；
    // 若极端情况未及删除（如 daemon 重启丢失标记），下次升级前 launch_updater 也会清掉遗留。
}

// ---------- 自动升级开关 + 升级结果状态（持久化到数据目录） ----------

/// 升级状态文件路径（与 registry.json 同目录，随数据卷持久化；面板重启后仍可读）。
fn upgrade_state_file() -> std::path::PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("/data"))
        .join("panel-upgrade-state.json")
}

/// 升级结果（供前端重启后提示「已升级到 X」/「升级失败已回滚」）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeResultState {
    /// 上次升级的目标版本（tag）。
    pub version: String,
    /// success / rolled_back / failed。
    pub status: String,
    /// 发生时间（毫秒时间戳）。
    pub at_ms: u64,
    /// 说明。
    pub message: String,
}

fn read_result_state() -> Option<UpgradeResultState> {
    std::fs::read_to_string(upgrade_state_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn write_result_state(st: &UpgradeResultState) {
    let path = upgrade_state_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(json) = serde_json::to_string_pretty(st) {
        let _ = std::fs::write(&tmp, json);
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// 供 API 读取：最近一次升级结果（无记录返回 null）。
pub fn last_result() -> Option<UpgradeResultState> {
    read_result_state()
}

/// 面板启动收尾：对比「上次记录版本」与「当前版本」，检测升级是否发生并落盘结果。
/// 由 main.rs 在面板正常启动序列末尾调用（updater 进程不走这里）。
/// - 首次运行（无记录）：只写入当前版本，不提示。
/// - 版本变化：上次记录非回滚/失败 → 写 status=success 并记 journal，前端据此提示「已升级到 X」；
///   上次记录是回滚/失败 → 本次启动是回滚的必然结果，改写为 rolled_back 记录（不误报成功）。
/// 版本 a 是否严格大于 b。优先走 release::compare_full（semver 全序，含 prerelease：
/// "1.2.0" > "1.2.0-snapshot"、"snapshot.2" > "snapshot"）；任一方不可解析（dev 等）
/// 退化为点分数字比较（段数不齐按 0 补齐，非数字段按 0，不 panic）。
fn version_gt(a: &str, b: &str) -> bool {
    if let (Some(va), Some(vb)) = (crate::release::parse_version(a), crate::release::parse_version(b)) {
        return crate::release::compare_full(&va, &vb) > 0;
    }
    let parse = |s: &str| -> Vec<u64> {
        s.split('.')
            .map(|p| p.trim().parse().unwrap_or(0))
            .collect()
    };
    let (va, vb) = (parse(a), parse(b));
    for i in 0..va.len().max(vb.len()) {
        let x = va.get(i).copied().unwrap_or(0);
        let y = vb.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn record_boot_version() {
    let current = crate::release::panel_version();
    let path = upgrade_state_file();
    let prev = read_result_state();
    let prev_version = prev.as_ref().map(|s| s.version.clone()).unwrap_or_default();
    let had_record = path.exists();
    if !had_record {
        write_result_state(&UpgradeResultState {
            version: current.clone(),
            status: String::new(),
            at_ms: 0,
            message: String::new(),
        });
        return;
    }
    if prev_version != current && !current.is_empty() {
        // 上次记录是回滚/失败且当前版本**不高于**失败目标版本 → 本次启动是回滚的必然结果，
        // 绝不能写成 success（生产教训 1.1.0：回滚后启动把 rolled_back 覆盖成
        // 「已升级到 1.0.1」，前端误报成功），如实改写为回滚记录。
        // 注意方向判断：上次回滚后再发起**更高版本**的升级并成功（1.0.1 → 1.1.0）时
        // prev 也是 rolled_back 且版本也变了，那是一次新升级的成功，必须记 success。
        let prev_broken = matches!(
            prev.as_ref().map(|s| s.status.as_str()),
            Some("rolled_back") | Some("failed")
        );
        if prev_broken && !version_gt(&current, &prev_version) {
            let st = UpgradeResultState {
                version: current.clone(),
                status: "rolled_back".into(),
                at_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                message: format!("升级到 {prev_version} 失败，已自动回滚到 {current}"),
            };
            write_result_state(&st);
            crate::journal::append_panel("WARN", &format!("[panel-upgrade] 检测到升级回滚 {prev_version} → {current}，已恢复原版本运行"));
            return;
        }
        // 版本变更但非升级方向（手动 compose 降级 / 换版本运行）：如实记录「切换」，
        // 绝不写「升级成功」（真机实锤：compose pin 1.0.1 落到 1.1.0 之上时 journal
        // 报「检测到版本变更 1.1.0 → 1.0.1，升级成功」，误导排查）。
        let upgraded = version_gt(&current, &prev_version);
        let st = UpgradeResultState {
            version: current.clone(),
            status: "success".into(),
            at_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            message: if upgraded {
                format!("面板已升级到 {current}")
            } else {
                format!("面板已切换到 {current}")
            },
        };
        write_result_state(&st);
        if upgraded {
            crate::journal::append_panel("INFO", &format!("[panel-upgrade] 检测到面板版本变更 {prev_version} → {current}，升级成功"));
        } else {
            crate::journal::append_panel("INFO", &format!("[panel-upgrade] 检测到面板版本变更 {prev_version} → {current}（非升级方向，如手动切换版本）"));
        }
    }
}

/// 自动升级开关：从 registry.settings.panelUpgrade.auto 读取，默认 false。
pub fn auto_enabled(state: &crate::state::AppState) -> bool {
    state
        .ai_settings
        .settings_public()
        .get("panelUpgrade")
        .and_then(|v| v.get("auto"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// 设置自动升级开关（读-改-写原子落盘）。
pub fn set_auto(state: &crate::state::AppState, enabled: bool) -> Result<(), crate::error::ApiError> {
    state.ai_settings.mutate_settings(|settings| {
        let obj = settings
            .as_object_mut()
            .unwrap()
            .entry("panelUpgrade")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(o) = obj.as_object_mut() {
            o.insert("auto".into(), serde_json::json!(enabled));
        }
    })
}

/// 自动升级资格：当前运行版与目标版都必须是正式版（dev / snapshot / 无法解析一律不允许）。
fn auto_eligible(current: &str, target: &str) -> bool {
    let cur_ok = crate::release::parse_version(current)
        .map(|(_, pre)| pre.is_none())
        .unwrap_or(false);
    let tgt_ok = crate::release::parse_version(target)
        .map(|(_, pre)| pre.is_none())
        .unwrap_or(false);
    cur_ok && tgt_ok
}

/// 自动升级后台调度器：每 30 分钟检查一次，开关开启 + 当前为正式版 + 有新版正式版 + 无升级在进行时自动触发。
/// 开发版（dev）与快照（snapshot / prerelease）绝不自动升级——快照迭代由人工显式指定版本控制。
pub fn start_auto_scheduler(state: std::sync::Arc<crate::state::AppState>) {
    tokio::spawn(async move {
        // 首次延迟 60s，避开启动期资源争用（镜像解析、网络探测等）。
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut ticker = tokio::time::interval(Duration::from_secs(30 * 60));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if !auto_enabled(&state) {
                continue;
            }
            if UPDATE_IN_FLIGHT.load(Ordering::SeqCst) {
                continue;
            }
            let info = crate::release::check_for_update().await;
            if info.is_dev || !info.has_update || info.latest.is_none() {
                continue;
            }
            let target = info.latest.clone().unwrap_or_default();
            // 双重防线：当前运行版与目标版都必须是正式版；dev / snapshot 一律不自动升级
            if !auto_eligible(&crate::release::panel_version(), &target) {
                continue;
            }
            tracing::info!(target = %target, "自动升级：检测到新版本，开始后台升级");
            crate::journal::append_panel("INFO", &format!("[panel-upgrade] 自动升级：检测到新版本 {target}，开始后台升级"));
            match trigger(None).await {
                Ok(_) => crate::journal::append_panel("INFO", "[panel-upgrade] 自动升级已派生 updater，面板即将重启"),
                Err(e) => crate::journal::append_panel("WARN", &format!("[panel-upgrade] 自动升级触发失败：{e}")),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_of_handles_registry_port_and_digest() {
        assert_eq!(tag_of("ghcr.1ms.run/sunnymoremore/zhiwei-panel:1.3.0-snapshot"), "1.3.0-snapshot");
        assert_eq!(
            tag_of("localhost:5000/sunnymoremore/zhiwei-panel:1.3.0-snapshot@sha256:abcdef"),
            "1.3.0-snapshot"
        );
        assert_eq!(tag_of("ghcr.io/sunnymoremore/zhiwei-panel"), "");
    }

    #[test]
    fn strip_shadow_binds_only_removes_web_dist() {
        let mut hc = Some(HostConfig {
            binds: Some(vec![
                "./web-dist:/app/web-dist".to_string(),
                "./data-panel:/data".to_string(),
                "/var/run/docker.sock:/var/run/docker.sock:rw".to_string(),
                "/dev:/host-dev:ro".to_string(),
            ]),
            ..Default::default()
        });
        strip_shadow_binds(&mut hc);
        let binds = hc.as_ref().unwrap().binds.as_ref().unwrap();
        assert_eq!(binds.len(), 3);
        assert!(binds.iter().all(|b| !b.contains("/app/web-dist")));
        assert!(binds.contains(&"./data-panel:/data".to_string()));
        // None / 空 binds 不炸
        let mut hc: Option<HostConfig> = None;
        strip_shadow_binds(&mut hc);
        assert!(hc.is_none());
        let mut hc = Some(HostConfig::default());
        strip_shadow_binds(&mut hc);
        assert!(hc.unwrap().binds.is_none());
    }

    /// 探活 IP 必须优先取主网络（NetworkMode）那张——helper 只随主网络启动，
    /// 跨网 IP（应用专用网络）不可达。生产实锤：随机抽中 zhiwei-instances 的 IP 导致二次回滚。
    #[test]
    fn version_gt_compares_dotted_numeric() {
        assert!(version_gt("1.1.0", "1.0.1"));
        assert!(version_gt("1.1", "1.0.9"));
        assert!(!version_gt("1.0.1", "1.1.0"));
        assert!(!version_gt("1.0.1", "1.0.1"));
        assert!(version_gt("2.0", "1.9.9"));
        assert!(!version_gt("", "0"));
    }

    /// prerelease 语义：正式版 > 同 base 快照；快照按序号比；guard 相应放行 / 拦截。
    #[test]
    fn version_compare_supports_prerelease() {
        assert!(version_gt("1.2.0", "1.2.0-snapshot"));
        assert!(version_gt("1.2.0-snapshot.2", "1.2.0-snapshot"));
        assert!(version_gt("1.2.0-snapshot.3", "1.2.0-snapshot.2"));
        assert!(!version_gt("1.2.0-snapshot", "1.2.0"));
        assert!(!version_gt("1.2.0-snapshot.2", "1.2.0-snapshot.2"));
        // guard：快照 → 正式版 放行；正式版 → 快照 拒绝（降级）；快照序号递增 放行
        assert!(guard_not_downgrade("1.2.0-snapshot", "1.2.0").is_ok());
        assert!(guard_not_downgrade("1.1.0", "1.2.0-snapshot").is_ok());
        assert!(guard_not_downgrade("1.2.0", "1.2.0-snapshot").is_err());
        // 同 base 的 snapshot 流内同名覆盖重升放行（tag 按设计可反复覆盖重发）
        assert!(guard_not_downgrade("1.2.0-snapshot", "1.2.0-snapshot").is_ok());
        assert!(guard_not_downgrade("1.2.0-snapshot.2", "1.2.0-snapshot").is_ok());
        assert!(guard_not_downgrade("1.2.0-snapshot.2", "1.2.0-snapshot.2").is_ok());
        assert!(guard_not_downgrade("1.2.0-snapshot.1", "1.2.0-snapshot.2").is_ok());
        // 跨 base 降级仍拒绝；正式版重复升级仍拒绝
        assert!(guard_not_downgrade("1.3.0-snapshot", "1.2.0-snapshot").is_err());
        assert!(guard_not_downgrade("1.2.0-snapshot.2", "1.1.0-snapshot").is_err());
        assert!(guard_not_downgrade("1.2.0", "1.2.0").is_err());
        // 非法 tag / 无法解析：放行（交给上游）
        assert!(guard_not_downgrade("1.2.0", "latest").is_ok());
    }

    #[test]
    fn stable_version_detection_for_rollback() {
        assert!(is_stable_version("1.1.0"));
        assert!(is_stable_version("1.2.0"));
        assert!(!is_stable_version("1.2.0-snapshot"));
        assert!(!is_stable_version("1.2.0-snapshot.3"));
        assert!(!is_stable_version("dev"));
        assert!(!is_stable_version("latest"));
    }

    #[test]
    fn auto_upgrade_requires_stable_current_and_target() {
        assert!(auto_eligible("1.1.0", "1.2.0"));
        assert!(!auto_eligible("1.2.0-snapshot", "1.2.0"));
        assert!(!auto_eligible("1.2.0-snapshot.3", "1.2.0-snapshot.4"));
        assert!(!auto_eligible("1.1.0", "1.2.0-snapshot"));
        assert!(!auto_eligible("dev", "1.2.0"));
        assert!(!auto_eligible("1.1.0", "latest"));
    }

    #[test]
    fn probe_ip_prefers_primary_network() {
        let info: ContainerInspectResponse = serde_json::from_value(serde_json::json!({
            "Id": "abc123",
            "Name": "/zhiwei-panel",
            "HostConfig": { "NetworkMode": "zhiwei_default" },
            "NetworkSettings": { "Networks": {
                "zhiwei-instances": { "IPAddress": "192.168.160.2" },
                "zhiwei_default": { "IPAddress": "192.168.96.2" }
            }}
        })).unwrap();
        assert_eq!(probe_ip_from(&info).as_deref(), Some("192.168.96.2"), "必须取主网络 IP，不能随机抽");
        // 主网络不在网络列表时退回任一 IP（不因 NetworkMode 异常而探活瘫痪）
        let info2: ContainerInspectResponse = serde_json::from_value(serde_json::json!({
            "Id": "abc123",
            "Name": "/zhiwei-panel",
            "HostConfig": { "NetworkMode": "host" },
            "NetworkSettings": { "Networks": {
                "zhiwei_default": { "IPAddress": "192.168.96.2" }
            }}
        })).unwrap();
        assert_eq!(probe_ip_from(&info2).as_deref(), Some("192.168.96.2"));
    }

    #[test]
    fn repository_parsing() {
        assert_eq!(repository_of("ghcr.io/sunnymoremore/zhiwei-panel:1.0.1"), "ghcr.io/sunnymoremore/zhiwei-panel");
        assert_eq!(repository_of("ghcr.io/sunnymoremore/zhiwei-panel:latest"), "ghcr.io/sunnymoremore/zhiwei-panel");
        assert_eq!(repository_of("ghcr.io/sunnymoremore/zhiwei-panel@sha256:abc"), "ghcr.io/sunnymoremore/zhiwei-panel");
        assert_eq!(repository_of("localhost:5000/zhiwei-panel:1.0.1"), "localhost:5000/zhiwei-panel");
        assert_eq!(repository_of("zhiwei-panel:1.0.1"), "zhiwei-panel");
    }

    #[test]
    fn env_map_last_wins() {
        let entries = vec!["A=1".to_string(), "B=2".to_string(), "A=3".to_string()];
        let m = env_map(Some(&entries));
        assert_eq!(m.get("A").map(String::as_str), Some("3"));
        assert_eq!(m.get("B").map(String::as_str), Some("2"));
        assert!(env_map(None).is_empty());
    }

    #[test]
    fn version_keys_detected() {
        assert!(is_version_key("APP_VERSION"));
        assert!(is_version_key("ZW_VERSION"));
        assert!(!is_version_key("ZW_WECHAT_IMAGE"));
        assert!(!is_version_key("TZ"));
    }

    #[test]
    fn spec_roundtrip() {
        let spec = UpdaterSpec {
            panel_name: "zhiwei-panel".into(),
            new_image: "ghcr.io/sunnymoremore/zhiwei-panel:1.0.1".into(),
            old_image_id: "sha256:abc".into(),
            stable_image: "ghcr.io/sunnymoremore/zhiwei-panel:1.0.0".into(),
            stable_version: "1.0.0".into(),
        };
        let json = serde_json::to_string(&spec).unwrap();
        let back: UpdaterSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(back.panel_name, spec.panel_name);
        assert_eq!(back.new_image, spec.new_image);
        assert_eq!(back.old_image_id, spec.old_image_id);
        assert_eq!(back.stable_version, "1.0.0");
    }
}
