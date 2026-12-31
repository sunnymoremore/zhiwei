//! 镜像解析/拉取/清理（对齐 Node `instances/docker/image.ts` + `provision.ts` 镜像部分）。

use super::docker_shared::*;
use crate::journal;
use bollard::models::{ContainerConfig, ContainerInspectResponse};
use bollard::query_parameters::{CreateImageOptions, InspectImageOptions, ListImagesOptions, PruneImagesOptions, RemoveImageOptions};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

// ---------- 镜像引用解析 ----------
pub struct ImageRef {
    pub registry: String,
    pub repo: String,
    pub tag: String,
}

pub fn parse_image_ref(image: &str) -> Option<ImageRef> {
    let no_digest = image.split('@').next().unwrap_or(image);
    let mut segs: Vec<&str> = no_digest.split('/').collect();
    let mut registry = "docker.io".to_string();
    if segs.len() > 1 && (segs[0].contains('.') || segs[0].contains(':')) {
        registry = segs.remove(0).to_string();
    }
    let last = segs.last().copied().unwrap_or("").to_string();
    let mut tag = "latest".to_string();
    if let Some(ti) = last.rfind(':') {
        if ti > 0 {
            tag = last[ti + 1..].to_string();
            let li = segs.len() - 1;
            segs[li] = &last[..ti];
        }
    }
    let repo = segs.join("/");
    if repo.is_empty() { None } else { Some(ImageRef { registry, repo, tag }) }
}

#[allow(dead_code)] // 保留：resolve 的 Missing 分支仍走 :latest 语义；ensure 现用更宽的 pick_local_wechat_fallback
fn fallback_latest_ref() -> Option<String> {
    let img = wechat_image();
    let no_digest = img.split('@').next().unwrap_or(&img).to_string();
    // 找最后一个不在第一段的 :tag
    let slash = no_digest.find('/').unwrap_or(0);
    let idx = no_digest[slash..].rfind(':').map(|i| slash + i)?;
    if idx + 1 >= no_digest.len() {
        return None;
    }
    let tag = &no_digest[idx + 1..];
    if tag == "latest" {
        None
    } else {
        Some(format!("{}:latest", &no_digest[..idx]))
    }
}

/// 解析三段式 semver tag（`x.y.z`，纯数字）。非三段纯数字返回 None。
fn is_semver3(tag: &str) -> Option<(u32, u32, u32)> {
    let parts: Vec<&str> = tag.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let nums: Vec<u32> = parts.iter().map(|p| p.parse::<u32>().ok()).collect::<Option<Vec<u32>>>()?;
    Some((nums[0], nums[1], nums[2]))
}

/// 回退选取（纯函数，可单测）：从本机 `list_images` 的 RepoTags 中挑一个可替代目标引用的 zhiwei-wechat 镜像。
/// 严格按"仓库路径最后一段 == 目标仓库名（一般为 zhiwei-wechat）"过滤，避免误吃 zhiwei-panel 或用户其它镜像。
/// 优先级：完全等于 target > tag==目标版本 > tag==latest > 最高 semver tag > 任意（稳定取首个）。
/// 返回命中的完整 RepoTag（可直接交给 set_wechat_image）。
pub fn pick_local_wechat_fallback(target: &str, repo_tags: &[String]) -> Option<String> {
    let want_name = parse_image_ref(target)
        .map(|r| r.repo.rsplit('/').next().unwrap_or("").to_string())
        .unwrap_or_default();
    let want_name = if want_name.is_empty() { "zhiwei-wechat".to_string() } else { want_name };
    let target_tag = parse_image_ref(target).map(|r| r.tag).unwrap_or_default();

    let cands: Vec<(String, String)> = repo_tags
        .iter()
        .cloned()
        .filter_map(|t| {
            let r = parse_image_ref(&t)?;
            if r.repo.rsplit('/').next().unwrap_or("") == want_name.as_str() {
                Some((t, r.tag))
            } else {
                None
            }
        })
        .collect();
    if cands.is_empty() {
        return None;
    }
    // 1) 完全等于目标引用
    if let Some((t, _)) = cands.iter().find(|(t, _)| t == target) {
        return Some(t.clone());
    }
    // 2) tag == 目标版本（任意镜像站前缀）
    if !target_tag.is_empty() {
        if let Some((t, _)) = cands.iter().find(|(_, tag)| *tag == target_tag) {
            return Some(t.clone());
        }
    }
    // 3) tag == latest
    if let Some((t, _)) = cands.iter().find(|(_, tag)| tag == "latest") {
        return Some(t.clone());
    }
    // 4) 最高 semver tag
    let mut best: Option<((u32, u32, u32), String)> = None;
    for (t, tag) in &cands {
        if let Some(v) = is_semver3(tag) {
            if best.as_ref().map(|(bv, _)| v > *bv).unwrap_or(true) {
                best = Some((v, t.clone()));
            }
        }
    }
    if let Some((_, t)) = best {
        return Some(t);
    }
    // 5) 任意
    Some(cands.into_iter().next().unwrap().0)
}

// ---------- 远程 manifest 探测（对齐 probeManifest：404=missing，其他=unreachable） ----------
#[derive(Debug, Clone, PartialEq)]
pub enum ManifestProbe {
    Ok(String),       // digest
    Missing,          // 注册表明确 404
    Unreachable,      // 网络/超时/鉴权失败 = 未知
}

const MANIFEST_ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json";

/// 取 registry 访问所需的 (可访问 host, 匿名 pull token)。docker.io / ghcr.io 先换匿名 token；
/// 其它 registry（镜像站等）直连。网络失败返回 Err(Unreachable)。probe 与 fetch 共用，行为一致。
async fn registry_auth(client: &reqwest::Client, ref_: &ImageRef) -> Result<(String, String), ManifestProbe> {
    let mut host = ref_.registry.clone();
    let mut token = String::new();
    match ref_.registry.as_str() {
        "docker.io" => {
            host = "registry-1.docker.io".into();
            let url = format!("https://auth.docker.io/token?service=registry.docker.io&scope=repository:{}:pull", ref_.repo);
            match client.get(&url).timeout(Duration::from_secs(8)).send().await {
                Ok(r) => {
                    if let Ok(j) = r.json::<serde_json::Value>().await {
                        token = j.get("token").and_then(|t| t.as_str()).unwrap_or("").to_string();
                    }
                }
                Err(_) => return Err(ManifestProbe::Unreachable),
            }
        }
        "ghcr.io" => {
            let url = format!("https://ghcr.io/token?service=ghcr.io&scope=repository:{}:pull", ref_.repo);
            match client.get(&url).timeout(Duration::from_secs(8)).send().await {
                Ok(r) => {
                    if let Ok(j) = r.json::<serde_json::Value>().await {
                        token = j.get("token").and_then(|t| t.as_str()).unwrap_or("").to_string();
                    }
                }
                Err(_) => return Err(ManifestProbe::Unreachable),
            }
        }
        _ => {
            // 其他第三方源（ghcr.1ms.run / ghcr.sparkcr.cn / ghcr.dockerproxy.net 等）：
            // 按 Docker registry 规范先打 /v2/ 拿 WWW-Authenticate，从 realm/service 动态取
            // 匿名拉取 token（各加速源的 token 端点并不固定在 <host>/token，写死会全 401）；
            // 免认证源（如 dockerproxy.net 直接 200）则不带 token 匿名请求。
            let resp = match client
                .get(format!("https://{}/v2/", ref_.registry))
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                Ok(r) => r,
                Err(_) => return Err(ManifestProbe::Unreachable),
            };
            let www_auth = resp
                .headers()
                .get(reqwest::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            if www_auth.is_empty() {
                return Ok((host, String::new()));
            }
            if !www_auth.starts_with("Bearer") {
                return Err(ManifestProbe::Unreachable);
            }
            let realm = match bearer_field(&www_auth, "realm") {
                Some(r) => r,
                None => return Err(ManifestProbe::Unreachable),
            };
            let mut url = format!("{}?scope=repository:{}:pull", realm, ref_.repo);
            if let Some(service) = bearer_field(&www_auth, "service") {
                url.push_str(&format!("&service={service}"));
            }
            match client.get(&url).timeout(Duration::from_secs(8)).send().await {
                Ok(r) => {
                    if let Ok(j) = r.json::<serde_json::Value>().await {
                        token = j
                            .get("token")
                            .or_else(|| j.get("access_token"))
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .to_string();
                    }
                }
                Err(_) => return Err(ManifestProbe::Unreachable),
            }
        }
    }
    Ok((host, token))
}

/// 从 `WWW-Authenticate: Bearer realm="…",service="…"` 头里取指定字段值。
fn bearer_field(header: &str, key: &str) -> Option<String> {
    for part in header.split(',') {
        let Some((left, value)) = part.trim().split_once('=') else {
            continue;
        };
        // 左侧可能带 scheme 前缀（`Bearer realm="…"`），取最后一个空白分隔词作为字段名
        let field = left.trim().split_whitespace().last().unwrap_or("");
        if field == key {
            let v = value.trim().trim_matches('"');
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

async fn probe_manifest(ref_: &ImageRef) -> ManifestProbe {
    // 走「镜像与网络」配置的出网代理（系统管理可配；仅面板自身请求）。
    let client = crate::image_registry::apply_proxy(reqwest::Client::builder().timeout(Duration::from_secs(12)));
    let (host, token) = match registry_auth(&client, ref_).await {
        Ok(v) => v,
        Err(p) => return p,
    };
    let url = format!("https://{}/v2/{}/manifests/{}", host, ref_.repo, ref_.tag);
    let mut req = client.head(&url).timeout(Duration::from_secs(8)).header("accept", MANIFEST_ACCEPT);
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    match req.send().await {
        Ok(r) => {
            if r.status() == 404 {
                return ManifestProbe::Missing;
            }
            if !r.status().is_success() {
                return ManifestProbe::Unreachable;
            }
            match r.headers().get("docker-content-digest").and_then(|d| d.to_str().ok()) {
                Some(d) if !d.is_empty() => ManifestProbe::Ok(d.to_string()),
                _ => ManifestProbe::Unreachable,
            }
        }
        Err(_) => ManifestProbe::Unreachable,
    }
}

/// 「镜像与网络」配置页可达性检测入口：解析引用串 → 探测 manifest（Ok=可拉取）。
pub async fn probe_ref_str(ref_str: &str) -> ManifestProbe {
    match parse_image_ref(ref_str) {
        Some(r) => probe_manifest(&r).await,
        None => ManifestProbe::Missing,
    }
}

/// GET 指定 tag 的 manifest，返回顶层 digest +（多架构 index 时）各平台子 manifest 的 digest。
/// 用于「是否有新版本」判定：本地 repo_digests 常记录平台子 manifest digest，而 HEAD 只拿得到
/// 顶层 index digest，二者直接比较会永远不等 → 假阳性。取回子 digest 后按「命中任一」判定即修正。
async fn fetch_manifest_digests(ref_: &ImageRef) -> Result<(String, Vec<String>), ManifestProbe> {
    let client = crate::image_registry::apply_proxy(reqwest::Client::builder().timeout(Duration::from_secs(12)));
    let (host, token) = registry_auth(&client, ref_).await?;
    let url = format!("https://{}/v2/{}/manifests/{}", host, ref_.repo, ref_.tag);
    let mut req = client.get(&url).timeout(Duration::from_secs(8)).header("accept", MANIFEST_ACCEPT);
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let r = match req.send().await {
        Ok(r) => r,
        Err(_) => return Err(ManifestProbe::Unreachable),
    };
    if r.status() == 404 {
        return Err(ManifestProbe::Missing);
    }
    if !r.status().is_success() {
        return Err(ManifestProbe::Unreachable);
    }
    let top = match r.headers().get("docker-content-digest").and_then(|d| d.to_str().ok()) {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => return Err(ManifestProbe::Unreachable),
    };
    let mut children = Vec::new();
    if let Ok(body) = r.json::<serde_json::Value>().await {
        if let Some(arr) = body.get("manifests").and_then(|m| m.as_array()) {
            for m in arr {
                if let Some(d) = m.get("digest").and_then(|x| x.as_str()) {
                    if !d.is_empty() {
                        children.push(d.to_string());
                    }
                }
            }
        }
    }
    Ok((top, children))
}

/// 纯函数（可单测）：本地 repo_digests 是否命中该 tag 当前的 digest 集合
/// （顶层 index digest 或任一平台子 manifest digest）。命中即视为已是最新。
fn tag_digests_match_local(top: &str, children: &[String], local: &[String]) -> bool {
    let mut needles: Vec<String> = children.iter().map(|c| format!("@{c}")).collect();
    needles.push(format!("@{top}"));
    local.iter().any(|ld| needles.iter().any(|n| ld.ends_with(n)))
}

// ---------- 版本回退（对齐 resolveInstanceImage） ----------
static IMAGE_RESOLVED: RwLock<bool> = RwLock::new(false);

pub async fn resolve_instance_image() {
    if *IMAGE_RESOLVED.read().unwrap() {
        return;
    }
    *IMAGE_RESOLVED.write().unwrap() = true;
    let preferred = wechat_image();
    let has_tag = preferred
        .split('@').next().unwrap_or(&preferred)
        .rfind(':')
        .map(|i| !preferred[i + 1..].contains('/') && &preferred[i + 1..] != "latest")
        .unwrap_or(false);
    if !has_tag {
        return;
    }
    if docker().inspect_image(&preferred, None::<InspectImageOptions>).await.is_ok() {
        return;
    }
    let Some(ref_) = parse_image_ref(&preferred) else { return };
    match probe_manifest(&ref_).await {
        ManifestProbe::Ok(_) => {} // 版本在仓库存在 → ensureImage 会拉
        ManifestProbe::Unreachable => {
            journal::append_panel(
                "WARN",
                &format!(
                    "无法连接镜像仓库校验 {preferred}（网络受限？），仍尝试按该版本拉取；若拉取失败，会自动改用本机已有的 zhiwei-wechat 镜像（任意镜像源/tag，可能较旧，网络恢复后可「升级应用」）"
                ),
            );
        }
        ManifestProbe::Missing => {
            let fb = preferred
                .split('@').next().unwrap_or(&preferred).to_string();
            if let Some(idx) = fb.rfind(':') {
                let fallback = format!("{}:latest", &fb[..idx]);
                journal::append_panel(
                    "WARN",
                    &format!("镜像仓库确认不存在 {preferred}（该版本的应用镜像可能未成功发布），回退使用 {fallback}"),
                );
                set_wechat_image(fallback);
            }
        }
    }
}

// ---------- 拉取进度与卡死检测（对齐 pullState/imagePullProgress） ----------
/// 当前应用镜像拉取的进度快照。
/// 注意：Docker 镜像是多层并发拉取，各层字节数交错上报，把所有层的 current/total 相加
/// 会产生「706MB → 2MB」这类假回跳（新层开始下载时 current 从 0 起、total 逐步才知）。
/// 因此这里只暴露「当前正在下载那一层」的字节进度 + 层序号，语义稳定、不误导。
#[derive(Default, Clone)]
pub struct PullProgress {
    #[allow(dead_code)] // P6b-3c 引擎接入后消费
    pub image: String,
    #[allow(dead_code)] // 进度展示预留
    pub started_at: i64,
    /// 当前层已下载字节（兼容旧字段 downloadedMB）。
    pub downloaded_mb: i64,
    /// 当前层总字节（兼容旧字段 totalMB）。
    pub total_mb: i64,
    /// 当前层序号（1-based，按层发现顺序）。
    pub layer_index: u64,
    /// 已发现的总层数（随拉取陆续发现，单调不减）。
    pub layer_total: u64,
    /// 已完成下载/解压的层数。
    pub layers_done: u64,
}

struct PullState {
    image: String,
    started_at: i64,
    /// 按首次出现顺序记录的层 id（保证层序号稳定、单调）。
    order: Vec<String>,
    /// id → (current, total, done)；同一层 current 取 max 防回退。
    layers: HashMap<String, (u64, u64, bool)>,
    /// 最近一次处于 Downloading 的层 id（当前活跃层）。
    active_layer: Option<String>,
}

static PULL_STATE: RwLock<Option<Arc<Mutex<PullState>>>> = RwLock::new(None);

/// 从逐层状态里挑选「当前层」：优先最近活跃的下载层，否则第一个未完成的层，最后取末层。
fn current_layer(st: &PullState) -> Option<(usize, u64, u64)> {
    let idx = st
        .active_layer
        .as_deref()
        .and_then(|id| st.order.iter().position(|x| x == id))
        .or_else(|| st.order.iter().position(|id| !st.layers.get(id).map(|l| l.2).unwrap_or(false)))
        .or_else(|| (st.order.is_empty()).then_some(0))?;
    let id = st.order.get(idx)?;
    let (cur, tot, _) = st.layers.get(id).copied().unwrap_or((0, 0, false));
    Some((idx, cur, tot))
}

fn pull_progress_from_state(st: &PullState) -> PullProgress {
    let (idx, cur, tot) = current_layer(st).unwrap_or((0, 0, 0));
    let mb = |b: u64| (b / 1048576) as i64;
    let layers_done = st.layers.values().filter(|l| l.2).count() as u64;
    PullProgress {
        image: st.image.clone(),
        started_at: st.started_at,
        downloaded_mb: mb(cur),
        total_mb: mb(tot),
        layer_index: (idx + 1) as u64,
        layer_total: st.order.len() as u64,
        layers_done,
    }
}

pub fn image_pull_progress() -> Option<PullProgress> {
    let outer = PULL_STATE.read().unwrap().clone()?;
    let st = outer.lock().unwrap();
    Some(pull_progress_from_state(&st))
}

/// 把一条 create_image 流事件并入逐层状态（供实机与单测复用）。
fn apply_pull_event(st: &mut PullState, status: &str, id: &str, current: Option<i64>, total: Option<i64>) {
    if id.is_empty() {
        return;
    }
    if !st.order.iter().any(|x| x == id) {
        st.order.push(id.to_string());
    }
    let entry = st.layers.entry(id.to_string()).or_insert((0, 0, false));
    if status == "Downloading" {
        if let Some(c) = current {
            entry.0 = (c.max(0) as u64).max(entry.0);
        }
        if let Some(t) = total {
            entry.1 = (t.max(0) as u64).max(entry.1);
        }
        st.active_layer = Some(id.to_string());
    } else if matches!(
        status,
        "Download complete" | "Verifying Checksum" | "Extracting" | "Pull complete"
    ) {
        entry.2 = true;
        entry.0 = entry.0.max(entry.1);
        if st.active_layer.as_deref() == Some(id) {
            st.active_layer = None;
        }
    }
}

// ---------- 拉取（并发合并 + 无进度超时；对齐 pullImage/doPullImage） ----------
static PULL_INFLIGHT: Mutex<Option<Arc<tokio::sync::Mutex<()>>>> = Mutex::new(None);

pub async fn pull_image() -> Result<(), String> {
    pull_image_for(&wechat_image()).await
}

/// 指定镜像引用的拉取（单应用独立 tag 升级用）：与全局拉取共用并发合并与进度超时机制。
/// 当前进行中的镜像拉取进度（无进行中的拉取时返回 None）。
/// 升级应用 / 创建应用 / 面板拉取均经由 do_pull_image 写入全局 PULL_STATE，此处统一读出供 update-status 透出。
pub fn current_pull() -> Option<PullProgress> {
    let arc = PULL_STATE.read().unwrap().clone()?;
    let st = arc.lock().unwrap();
    Some(pull_progress_from_state(&st))
}

pub async fn pull_image_for(image: &str) -> Result<(), String> {
    // 并发合并：只允许一个真实拉取，其余等它结束后返回
    let lock = {
        let mut guard = PULL_INFLIGHT.lock().unwrap();
        let entry = guard.get_or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())));
        entry.clone()
    };
    let _g = lock.lock().await;
    do_pull_image(image).await
}

async fn do_pull_image(image: &str) -> Result<(), String> {
    let image = image.to_string();
    let stall = Duration::from_millis(pull_stall_ms());
    let state = Arc::new(Mutex::new(PullState {
        image: image.clone(),
        started_at: chrono::Utc::now().timestamp_millis(),
        order: Vec::new(),
        layers: HashMap::new(),
        active_layer: None,
    }));
    *PULL_STATE.write().unwrap() = Some(state.clone());
    let opts = CreateImageOptions { from_image: Some(image.clone()), ..Default::default() };
    let mut stream = docker().create_image(Some(opts), None, None);
    let mut last_progress = Instant::now();
    let mut last_key: HashMap<String, String> = HashMap::new();
    // 周期性进度日志：每 30s 且文案有变化才写一条，避免刷屏（512KB 截半保留）。
    let mut last_journal = Instant::now();
    let mut last_journal_txt = String::new();
    let mut result = Ok(());
    while let Some(ev) = stream.next().await {
        // 真实进度重置超时（状态或字节数变化才算）
        match &ev {
            Ok(info) => {
                let id = info.id.clone().unwrap_or_default();
                let key = format!(
                    "{}|{}",
                    info.status.clone().unwrap_or_default(),
                    info.progress_detail.as_ref().and_then(|p| p.current).unwrap_or(0)
                );
                if last_key.get(&id).map(|k| k != &key).unwrap_or(true) {
                    last_key.insert(id.clone(), key);
                    last_progress = Instant::now();
                }
                let mut st = state.lock().unwrap();
                apply_pull_event(
                    &mut st,
                    info.status.as_deref().unwrap_or(""),
                    id.as_str(),
                    info.progress_detail.as_ref().and_then(|p| p.current),
                    info.progress_detail.as_ref().and_then(|p| p.total),
                );
                drop(st);
                if last_journal.elapsed() >= Duration::from_secs(30) {
                    last_journal = Instant::now();
                    let txt = {
                        let st = state.lock().unwrap();
                        let p = pull_progress_from_state(&st);
                        format!(
                            "当前层 {}MB/{}MB · 第 {}/{} 层（已完成 {} 层）",
                            p.downloaded_mb, p.total_mb, p.layer_index, p.layer_total, p.layers_done
                        )
                    };
                    if txt != last_journal_txt {
                        last_journal_txt = txt.clone();
                        journal::append_panel("INFO", &format!("应用镜像拉取中 {image}：{txt}"));
                    }
                }
                if let Some(ed) = &info.error_detail {
                    let msg = ed.message.clone().unwrap_or_default();
                    if !msg.is_empty() {
                        result = Err(msg);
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
                "拉取镜像 {} 分钟无进度，判定网络卡死并中止（建议配置国内镜像源或预拉取，详见 README）",
                pull_stall_ms() / 60000
            ));
            break;
        }
    }
    *PULL_STATE.write().unwrap() = None;
    invalidate_remote_image_cache();
    invalidate_latest_image_id_cache();
    // stream 未自然结束也要耗尽/丢弃（abort 由 drop 完成）
    result
}

// ---------- ensureImage（本地缺失时拉取 + 放宽的本地回退兜底；对齐 provision.ensureImage） ----------
pub async fn ensure_image(inst_id: Option<&str>) -> Result<(), String> {
    resolve_instance_image().await;
    let image = wechat_image();
    if docker().inspect_image(&image, None::<InspectImageOptions>).await.is_ok() {
        return Ok(());
    }
    journal::append_panel("INFO", &format!("本地无应用镜像 {image}，开始拉取（首次较慢；NAS 直连 docker.io 可能超时）…"));
    if let Some(id) = inst_id {
        journal::append_instance(id, &format!("本地没有应用镜像，开始拉取 {image}（约 1~2GB，首次较慢）"));
    }
    let t0 = Instant::now();
    match pull_image().await {
        Ok(()) => {
            journal::append_panel("INFO", &format!("应用镜像拉取完成 {image}（耗时 {}s）", t0.elapsed().as_secs()));
            if let Some(id) = inst_id {
                journal::append_instance(id, &format!("应用镜像拉取完成（耗时 {}s）", t0.elapsed().as_secs()));
            }
            Ok(())
        }
        Err(e) => {
            journal::append_panel("ERROR", &format!("应用镜像拉取失败 {image}（耗时 {}s）：{e}", t0.elapsed().as_secs()));
            // 放宽回退：扫描本机全部镜像的 tag，只要仓库名（最后一段）是 zhiwei-wechat，
            // 无论镜像站前缀 / tag，按优先级择一直接改用，不再强制要求用户手动 tag 成 ghcr 精确名。
            let tags: Vec<String> = docker()
                .list_images(Some(ListImagesOptions::default()))
                .await
                .map(|imgs| imgs.iter().flat_map(|i| i.repo_tags.clone()).collect())
                .unwrap_or_default();
            if let Some(fb) = pick_local_wechat_fallback(&image, &tags) {
                journal::append_panel(
                    "WARN",
                    &format!("拉取 {image} 失败，改用本地已有的 {fb} 继续（可能较旧；网络恢复后可在卡片上「升级应用」拿回 {image}）"),
                );
                if let Some(id) = inst_id {
                    journal::append_instance(id, &format!("拉取 {image} 失败，已改用本地已有的 {fb} 重建（可能较旧，网络恢复后可「升级应用」）"));
                }
                set_wechat_image(fb);
                return Ok(());
            }
            Err(provision_pull_error(&e, &image))
        }
    }
}

/// 拉取失败的人类可读分类（对齐 provisionError 的 pull 分支，返回完整 message）。
pub fn provision_pull_error(raw: &str, image: &str) -> String {
    let m = raw.to_lowercase();
    let retry = "再点卡片上的「重试创建」";
    // 统一附带的操作指引：面板所需的精确引用 + 一条可复制命令 + 报错查看位置。
    let help = format!(
        " 面板需要镜像：{image}；可复制执行：docker tag <本机已下载的镜像ID> {image}（若已手动 pull 成功则无需）。若没看到完整报错，请展开这张应用卡片的日志／面板「系统日志」查看。"
    );
    if m.contains("no space left on device") {
        return format!("拉取应用镜像失败（宿主磁盘空间不足）：{raw}。清理宿主磁盘，{retry}。{help}");
    }
    if pull_stall_ms() > 0 && m.contains("无进度") {
        return format!(
            "拉取应用镜像失败（网络卡住了）：{raw}。面板经 Docker 直连镜像源，NAS 界面里的「加速」一般管不到。任选其一后{retry}：① 手动拉取 {image}；② 把 .env 的 ZW_IMAGE_PREFIX 换成能连上的源；③ 给 Docker 配镜像加速器。{help}"
        );
    }
    if m.contains("toomanyrequests") || m.contains("rate limit") {
        return format!("拉取应用镜像失败（镜像源限流）：{raw}。等一段时间再{retry}，或把 .env 的 ZW_IMAGE_PREFIX 换成别的源。{help}");
    }
    if m.contains("manifest unknown") || m.contains("not found") || m.contains("denied") || m.contains("unauthorized") || m.contains("no matching manifest") {
        return format!("拉取应用镜像失败（镜像源上找不到这个镜像，或需要登录）：{raw}。核对 .env 的 ZW_IMAGE_PREFIX / ZW_VERSION，或换一个源后{retry}。{help}");
    }
    format!("拉取应用镜像失败（连不上镜像源：网络受限或代理有问题）：{raw}。任选其一后{retry}：① 手动拉取 {image}；② 换 ZW_IMAGE_PREFIX 源；③ 配镜像加速器。{help}")
}

// ---------- 清理旧镜像（对齐 pruneOldImages / pruneDanglingImages） ----------
/// 判断 tag 是否为纯三段数字正式版（如 1.0.1 / 1.1.0），排除 -snapshot 等临时 tag
fn is_release_version_tag(tag: &str) -> bool {
    let ver = tag.rsplit(':').next().unwrap_or("");
    let mut parts = ver.split('.');
    let is_num = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(a), Some(b), Some(c), None) if is_num(a) && is_num(b) && is_num(c)
    )
}

pub async fn prune_old_images() {
    if std::env::var("ZW_KEEP_OLD_IMAGES").as_deref() == Ok("1") {
        return;
    }
    let image = wechat_image();
    // 1) 保留集：当前应用镜像 + 面板自身镜像 + 所有容器在用镜像
    let mut keep = std::collections::HashSet::new();
    if let Some(id) = latest_instance_image_id().await {
        keep.insert(id);
    }
    if let Some(self_info) = super::docker_shared::inspect_self().await {
        if let Some(img) = &self_info.image {
            keep.insert(img.clone());
        }
    }
    if let Ok(containers) = docker().list_containers(Some(bollard::query_parameters::ListContainersOptions { all: true, ..Default::default() })).await {
        for c in containers {
            if let Some(img) = c.image_id {
                keep.insert(img);
            }
        }
    }
    // 2) 产品镜像仓库路径
    let ref_ = parse_image_ref(&image);
    let owner = ref_.as_ref().map(|r| r.repo.rsplit_once('/').map(|(o, _)| o).unwrap_or("sunnymoremore")).unwrap_or("sunnymoremore").to_string();
    let panel_repo = std::env::var("ZW_PANEL_REPO").unwrap_or_else(|_| "zhiwei-panel".into());
    let needles = [format!("{owner}/zhiwei-wechat"), format!("{owner}/{panel_repo}")];
    // 保护当前目标镜像：面板目标 tag（如 latest）尚未在本地命中时，
    // 用户预拉的正式版 tag 可能与之同 digest、仅 tag 名不同，避免强删后反复重下
    if let Ok(info) = docker().inspect_image(&image, None::<InspectImageOptions>).await {
        if let Some(id) = info.id {
            keep.insert(id);
        }
    }
    // 3) 遍历本地镜像删除
    let mut removed = 0u32;
    if let Ok(images) = docker().list_images(Some(ListImagesOptions::default())).await {
        for img in images {
            let tags: Vec<String> = img.repo_tags.clone();
            if !tags.iter().any(|t| needles.iter().any(|n| t.contains(n))) {
                continue;
            }
            if keep.contains(&img.id) {
                continue;
            }
            // 保留用户预拉的正式版数字 tag，仅清理 snapshot 等临时镜像
            if tags.iter().any(|t| is_release_version_tag(t)) {
                continue;
            }
            let id = img.id.clone();
            if docker()
                .remove_image(&id, Some(RemoveImageOptions { force: true, ..Default::default() }), None)
                .await
                .is_ok()
            {
                removed += 1;
                journal::append_panel("INFO", &format!("清理旧版本镜像 {}", tags.join(", ")));
            }
        }
    }
    if removed > 0 {
        journal::append_panel("INFO", &format!("已清理 {removed} 个旧版本镜像"));
    }
    prune_dangling_images().await;
}

async fn prune_dangling_images() {
    let filters = HashMap::from([("dangling".to_string(), vec!["true".to_string()])]);
    match docker().prune_images(Some(PruneImagesOptions { filters: Some(filters) })).await {
        Ok(res) => {
            if let Some(freed) = res.space_reclaimed {
                if freed > 0 {
                    journal::append_panel("INFO", &format!("已清理悬空镜像，释放 {:.2} GB", freed as f64 / 1024.0 / 1024.0 / 1024.0));
                }
            }
        }
        Err(e) => tracing::warn!("清理悬空镜像失败（忽略）: {e}"),
    }
}

// ---------- 最新镜像 ID 缓存（10s TTL） ----------
struct CacheEntry<T> {
    at: Option<Instant>,
    value: Option<T>,
}
static LATEST_IMAGE: Mutex<CacheEntry<String>> = Mutex::new(CacheEntry { at: None, value: None });

pub fn invalidate_latest_image_id_cache() {
    let mut g = LATEST_IMAGE.lock().unwrap();
    g.at = None;
    g.value = None;
}

pub async fn latest_instance_image_id() -> Option<String> {
    const TTL: Duration = Duration::from_secs(10);
    {
        let g = LATEST_IMAGE.lock().unwrap();
        if let Some(at) = g.at {
            if at.elapsed() < TTL {
                return g.value.clone();
            }
        }
    }
    let v = docker().inspect_image(&wechat_image(), None::<InspectImageOptions>).await.ok().map(|i| i.id.clone().unwrap_or_default()).filter(|s| !s.is_empty());
    let mut g = LATEST_IMAGE.lock().unwrap();
    g.at = Some(Instant::now());
    g.value = v.clone();
    v
}

/// 应用是否"镜像落后"：容器镜像 ≠ 最新本地镜像。
pub async fn app_image_behind(container_name: &str, latest_id: Option<&str>) -> bool {
    let Some(latest) = latest_id else { return false };
    let Some(info) = inspect_container(container_name).await else { return false };
    let Some(cur) = info.image.clone().filter(|s| !s.is_empty()) else { return false };
    cur != latest
}

/// 应用是否"镜像落后"（按指定镜像引用判定）：容器镜像 ≠ 该引用在本地解析出的镜像 id。
/// 引用本地不存在时返回 false（无从判定；拉取失败会在升级路径上报错）。
pub async fn app_image_behind_ref(container_name: &str, image_ref: &str) -> bool {
    let expected = docker()
        .inspect_image(image_ref, None::<InspectImageOptions>)
        .await
        .ok()
        .and_then(|i| i.id.clone())
        .filter(|s| !s.is_empty());
    app_image_behind(container_name, expected.as_deref()).await
}

// ---------- 单应用独立镜像 tag（app.imageTag） ----------
/// 单应用生效镜像：应用设置了独立 `imageTag` → 全局引用替换 tag；否则跟随全局锁定 tag。
pub fn instance_image(inst: &crate::apps::AppRecord) -> String {
    let tag = inst.image_tag.as_deref().map(str::trim).filter(|t| !t.is_empty());
    match tag {
        Some(t) => image_with_tag(&wechat_image(), t),
        None => wechat_image(),
    }
}

/// 在镜像引用 base 上替换 tag（跳过 registry 端口冒号：`host:port/repo:tag` 的 tag 冒号在最后一个 `/` 之后）。
fn image_with_tag(base: &str, tag: &str) -> String {
    match base.rfind(':') {
        Some(i) if i > base.rfind('/').unwrap_or(0) => format!("{}:{tag}", &base[..i]),
        _ => format!("{base}:{tag}"),
    }
}

// ---------- 新类型应用 guest 能力自动升级 ----------

/// 这些应用类型依赖 guest 1.1.0 起的运行能力（GitHub 登录链路、邮箱 / WorkBuddy 运行时），
/// 全局应用镜像停留在旧版（如 1.0.1）时创建它们会陷入「待安装 → 安装 → 仍待安装」死循环。
const GUEST_110_KINDS: [&str; 4] = ["github", "thunderbird", "betterbird", "workbuddy"];

/// semver 主.次比较：`1.1.0-snapshot` → (1,1) 满足 >=(1,1)；`1.0.1` → (1,0) 不满足。
fn version_at_least(ver: &str, maj: u32, min: u32) -> bool {
    let base = ver.trim_start_matches('v').split('-').next().unwrap_or("");
    let mut it = base.split('.');
    let a = it.next().and_then(|s| s.parse::<u32>().ok());
    let b = it.next().and_then(|s| s.parse::<u32>().ok());
    match (a, b) {
        (Some(x), Some(y)) => (x, y) >= (maj, min),
        _ => false,
    }
}

/// 判断镜像引用的 guest 是否满足新类型（>=1.1.0）要求。
/// 镜像 env 的 `ZW_APP_VERSION` 是唯一可信的「内容真实版本」：tag 数字与内容可能不同步
/// （guest 曾独立发版，tag 1.2.0 的镜像内容实际是 1.0.0，绝不能按 tag 数字判定）。
/// 本地镜像 → 读本地 env；本地没有 → 经 registry API 读远端 config env；
/// 两者都拿不到（网络受限等）才回退 tag 解析；本地有镜像但无版本 env 时保守视为不满足。
async fn guest_image_supports_new_kinds(image_ref: &str) -> bool {
    if let Ok(img) = docker().inspect_image(image_ref, None::<InspectImageOptions>).await {
        if let Some(ver) = img
            .config
            .as_ref()
            .and_then(|c| c.env.as_ref())
            .and_then(|envs| envs.iter().find_map(|e| e.strip_prefix("ZW_APP_VERSION=")))
        {
            return version_at_least(ver, 1, 1);
        }
        return false;
    }
    if let Some(r) = parse_image_ref(image_ref) {
        let client = crate::image_registry::apply_proxy(reqwest::Client::builder().timeout(Duration::from_secs(8)));
        if let Some(v) = remote_image_app_version(&client, &r).await {
            return version_at_least(&v, 1, 1);
        }
    }
    if let Some(v) = version_from_image_ref(image_ref) {
        return version_at_least(&v, 1, 1);
    }
    false
}

/// 经 registry API 读取远端镜像 config blob 中的 `ZW_APP_VERSION`（远端镜像的内容真实版本）。
/// tag 数字与内容可能不同步（如 tag 1.2.0 的内容实为 1.0.0），选择/判定版本时以此为准。
async fn remote_image_app_version(client: &reqwest::Client, r: &ImageRef) -> Option<String> {
    let (host, token) = registry_auth(client, r).await.ok()?;
    let accept = "application/vnd.docker.distribution.manifest.v2+json,application/vnd.oci.image.manifest.v1+json,application/vnd.docker.distribution.manifest.list.v2+json,application/vnd.oci.image.index.v1+json";
    let mut req = client
        .get(format!("https://{host}/v2/{}/manifests/{}", r.repo, r.tag))
        .timeout(Duration::from_secs(8))
        .header("accept", accept);
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let m: serde_json::Value = req.send().await.ok()?.json().await.ok()?;
    let cfg_digest = if let Some(mfs) = m.get("manifests").and_then(|x| x.as_array()) {
        // index：判定结果与架构无关，优先 amd64、取任一可用架构即可
        let pick = mfs
            .iter()
            .find(|x| x.get("platform").and_then(|p| p.get("architecture")).and_then(|a| a.as_str()) == Some("amd64"))
            .or_else(|| mfs.first())?;
        pick.get("digest")?.as_str()?.to_string()
    } else {
        m.get("config")?.get("digest")?.as_str()?.to_string()
    };
    let mut req2 = client
        .get(format!("https://{host}/v2/{}/blobs/{}", r.repo, cfg_digest))
        .timeout(Duration::from_secs(8));
    if !token.is_empty() {
        req2 = req2.header("authorization", format!("Bearer {token}"));
    }
    let cfg: serde_json::Value = req2.send().await.ok()?.json().await.ok()?;
    cfg.get("config")?
        .get("Env")?
        .as_array()?
        .iter()
        .filter_map(|x| x.as_str())
        .find_map(|e| e.strip_prefix("ZW_APP_VERSION="))
        .map(|s| s.to_string())
}

/// 若应用类型需要 guest>=1.1.0 而其生效镜像版本不足，为该应用写入配套独立 imageTag。
/// 返回 true 表示已写入（调用方需重新加载应用记录并按新镜像重建容器）。
pub async fn ensure_guest_capability(store: &crate::apps::AppStore, inst: &crate::apps::AppRecord) -> bool {
    if !GUEST_110_KINDS.contains(&inst.kind()) {
        return false;
    }
    // 已有独立 tag：尊重用户选择，不覆盖。
    if inst.image_tag.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false) {
        return false;
    }
    let image = instance_image(inst);
    if guest_image_supports_new_kinds(&image).await {
        return false;
    }
    let bundled = bundled_guest_tag_resolved().await;
    if store.set_image_tag(&inst.id, Some(&bundled)).is_ok() {
        journal::append_instance(&inst.id, &format!(
            "该应用类型需要 guest 1.1.0 及以上，当前应用镜像（{image}）版本过低，已临时绑定 {bundled} 创建；全局应用镜像升级到 1.1.0 及以上后，升级该应用时会自动解除绑定、回归全局镜像"
        ));
        journal::append_panel("INFO", &format!(
            "应用「{}」(id={}) 需要 guest>=1.1.0：imageTag 临时绑定为 {}（全局镜像满足要求后升级时自动解除）",
            inst.name, inst.id, bundled
        ));
        return true;
    }
    false
}

/// bundled 兜底 tag 的快照值（与当前开发分支配套；正式版发布后仅作远端不可达时的回退）。
pub const BUNDLED_TAG_FALLBACK: &str = "1.1.0-snapshot";

static BUNDLED_TAG: OnceLock<Mutex<CacheEntry<String>>> = OnceLock::new();

/// bundled 兜底 tag（动态解析）：
/// ① env ZW_BUNDLED_GUEST_TAG 显式配置（最高优先，测试/定制用）；
/// ② 远端 registry 已发布的 >=1.1.0 最新**正式版** tag（如 1.1.0）——正式版永远优先于 snapshot；
/// ③ 探测失败（网络受限 / 尚无正式版）回退 1.1.0-snapshot。
/// 解析结果缓存 30 分钟；远端探测失败不阻塞创建/安装流程（立即回退 snapshot）。
pub async fn bundled_guest_tag_resolved() -> String {
    if let Ok(s) = std::env::var("ZW_BUNDLED_GUEST_TAG") {
        let t = s.trim().to_string();
        if !t.is_empty() {
            return t;
        }
    }
    const TTL: Duration = Duration::from_secs(30 * 60);
    {
        let g = BUNDLED_TAG.get_or_init(|| Mutex::new(CacheEntry { at: None, value: None })).lock().unwrap();
        if let (Some(at), Some(v)) = (g.at, &g.value) {
            if at.elapsed() < TTL {
                return v.clone();
            }
        }
    }
    let v = probe_latest_release_tag().await.unwrap_or_else(|| BUNDLED_TAG_FALLBACK.to_string());
    let mut g = BUNDLED_TAG.get_or_init(|| Mutex::new(CacheEntry { at: None, value: None })).lock().unwrap();
    g.at = Some(Instant::now());
    g.value = Some(v.clone());
    v
}

/// 查全局生效镜像所在 registry 的 tags/list，取 >=1.1.0 的最新正式版 tag（纯 x.y.z，无预发布后缀）。
/// tag 数字与内容可能不同步（如 tag 1.2.0 的内容实为 1.0.0），候选需逐个经 registry API
/// 校验镜像 config 的 `ZW_APP_VERSION`，取第一个内容 >=1.1.0 的正式版；全部不符回退 snapshot。
async fn probe_latest_release_tag() -> Option<String> {
    let r = parse_image_ref(&wechat_image())?;
    let client = crate::image_registry::apply_proxy(reqwest::Client::builder().timeout(Duration::from_secs(8)));
    let (host, token) = registry_auth(&client, &r).await.ok()?;
    let url = format!("https://{host}/v2/{}/tags/list?n=100", r.repo);
    let mut req = client.get(&url).timeout(Duration::from_secs(8));
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let body = req.send().await.ok()?.json::<serde_json::Value>().await.ok()?;
    let tags = body.get("tags")?.as_array()?;
    let mut cands: Vec<(u32, u32, u32)> = Vec::new();
    for t in tags.iter().filter_map(|x| x.as_str()) {
        let parts: Vec<&str> = t.split('.').collect();
        if parts.len() != 3 {
            continue;
        }
        if !parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            continue; // 仅认纯正式版（排除 1.1.0-snapshot / latest 等）
        }
        if let (Ok(a), Ok(b), Ok(c)) = (parts[0].parse(), parts[1].parse(), parts[2].parse()) {
            let v = (a, b, c);
            if v >= (1, 1, 0) {
                cands.push(v);
            }
        }
    }
    cands.sort_unstable();
    cands.dedup();
    // 从新到旧最多校验 4 个候选，取第一个「内容真实版本」>=1.1.0 的正式版
    for v in cands.iter().rev().take(4) {
        let tag = format!("{}.{}.{}", v.0, v.1, v.2);
        let r2 = ImageRef { registry: r.registry.clone(), repo: r.repo.clone(), tag };
        if let Some(actual) = remote_image_app_version(&client, &r2).await {
            if version_at_least(&actual, 1, 1) {
                return Some(r2.tag);
            }
        }
    }
    None
}

/// 该应用的独立 tag 是否为面板自动设置的临时配套 tag（bundled）。
/// 同时认 resolved 动态值与 snapshot 兜底值：老版本面板绑定过的 snapshot tag
/// 在 resolved 已变正式版后仍能被升级路径自动解除。
/// 用户手动指定的独立 tag 可能恰好同值（灰度测试）；解除时 journal 会写明缘由，重设一次即可。
pub fn is_bundled_tag(tag: &str, bundled: &str) -> bool {
    let t = tag.trim();
    !t.is_empty() && (t == bundled || t == BUNDLED_TAG_FALLBACK)
}

/// bundled 临时绑定的解除：当全局生效镜像已满足新类型（>=1.1.0）要求、
/// 且该应用仍挂着 bundled tag 时，清除独立 tag 回归全局镜像（跟随后续全局升级）。
/// 供单应用升级 / 一键升级在升级前调用。返回 true 表示已解除（调用方需重新加载应用记录）。
pub async fn release_bundled_tag_if_global_ok(store: &crate::apps::AppStore, inst: &crate::apps::AppRecord) -> bool {
    let Some(tag) = inst.image_tag.as_deref() else { return false };
    if !GUEST_110_KINDS.contains(&inst.kind()) || !is_bundled_tag(tag, &bundled_guest_tag_resolved().await) {
        return false;
    }
    let global = wechat_image();
    // 独立 tag 与全局生效镜像本就相同（全局 tag == bundled tag）：无解除意义
    if instance_image(inst) == global {
        return false;
    }
    if !guest_image_supports_new_kinds(&global).await {
        return false; // 全局仍不满足：保持临时绑定
    }
    if store.set_image_tag(&inst.id, None).is_err() {
        return false;
    }
    journal::append_instance(&inst.id, &format!(
        "全局应用镜像（{global}）已满足 guest 1.1.0 要求，解除临时绑定的 {tag}，回归全局镜像（跟随后续全局升级）"
    ));
    journal::append_panel("INFO", &format!(
        "应用「{}」(id={}) 解除配套镜像临时绑定 {tag}，回归全局镜像",
        inst.name, inst.id
    ));
    true
}

/// ensureImage 的指定引用版（单应用独立 tag 用）：本地缺失时拉取。
/// 不走全局的本地回退兜底（那会改写全局镜像选择，污染其他应用）。
pub async fn ensure_image_ref(image: &str, inst_id: Option<&str>) -> Result<(), String> {
    if docker().inspect_image(image, None::<InspectImageOptions>).await.is_ok() {
        return Ok(());
    }
    journal::append_panel("INFO", &format!("本地无应用镜像 {image}，开始拉取（首次较慢）…"));
    if let Some(id) = inst_id {
        journal::append_instance(id, &format!("本地没有应用镜像，开始拉取 {image}（约 1~2GB，首次较慢）"));
    }
    let t0 = Instant::now();
    pull_image_for(image).await.map_err(|e| {
        let msg = provision_pull_error(&e, image);
        journal::append_panel("ERROR", &format!("应用镜像拉取失败 {image}（耗时 {}s）：{msg}", t0.elapsed().as_secs()));
        msg
    })
}

// ---------- 应用镜像版本（CI label / 短 id；5 分钟缓存） ----------
static IMAGE_VERSIONS: OnceLock<Mutex<HashMap<String, CacheEntry<String>>>> = OnceLock::new();

/// 从容器具名镜像引用解析 semver 版本 tag（正式版 / prerelease 如 1.1.0-snapshot）。
/// 相比镜像 label org.opencontainers.image.version，tag 是部署时实际指定的版本锚点：
/// snapshot 镜像构建参数若沿用 base 版本（如 label=1.1.0 但 tag=1.1.0-snapshot），
/// 以 tag 为准才能如实反映「跑的是快照，不是正式版」。自构建镜像 / :latest / image id 返回 None。
fn version_from_image_ref(image_ref: &str) -> Option<String> {
    let tag = image_ref.rsplit('/').next()?.rsplit_once(':')?.1;
    let ver = tag.strip_prefix('v').unwrap_or(tag);
    let (base, pre) = match ver.split_once('-') {
        Some((b, p)) => (b, Some(p)),
        None => (ver, None),
    };
    let mut it = base.split('.');
    let a: u32 = it.next()?.parse().ok()?;
    let b: u32 = it.next()?.parse().ok()?;
    let c: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() { return None; }
    if let Some(p) = pre {
        if p.is_empty() || !p.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-')) {
            return None;
        }
    }
    let _ = (a, b, c);
    Some(ver.to_string())
}

/// 从容器 inspect 结果解析镜像版本：镜像 env 的 `ZW_APP_VERSION` 是内容真实版本，优先读取；
/// env 缺失时回退到创建时的具名引用 `.Config.Image`（Docker inspect 顶层 `.Image` 是
/// image ID，取不到 tag；只有 `.Config.Image` 才保留部署时的版本锚点）。
/// tag 数字与镜像内容可能不同步（如 tag 1.2.0 的内容实为 1.0.0），故 env 优先。
fn version_from_container(info: &ContainerInspectResponse) -> Option<String> {
    if let Some(v) = info
        .config
        .as_ref()
        .and_then(|c| c.env.as_ref())
        .and_then(|envs| envs.iter().find_map(|e| e.strip_prefix("ZW_APP_VERSION=")))
    {
        return Some(v.to_string());
    }
    let configured = info.config.as_ref().and_then(|c| c.image.as_deref());
    configured.and_then(version_from_image_ref).or_else(|| info.image.as_deref().and_then(version_from_image_ref))
}

pub async fn instance_image_version(container_name: &str) -> Option<String> {
    let info = inspect_container(container_name).await?;
    if let Some(v) = version_from_container(&info) {
        return Some(v);
    }
    let img_id = info.image.clone()?;
    const TTL: Duration = Duration::from_secs(5 * 60);
    let cache = IMAGE_VERSIONS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(e) = cache.lock().unwrap().get(&img_id) {
        if let Some(at) = e.at {
            if at.elapsed() < TTL {
                return e.value.clone();
            }
        }
    }
    let v = read_image_version(&img_id).await;
    cache.lock().unwrap().insert(img_id, CacheEntry { at: Some(Instant::now()), value: v.clone() });
    v
}

async fn read_image_version(img_id: &str) -> Option<String> {
    if let Ok(img) = docker().inspect_image(img_id, None::<InspectImageOptions>).await {
        if let Some(label) = img
            .config
            .as_ref()
            .and_then(|c| c.labels.as_ref())
            .and_then(|l| l.get("org.opencontainers.image.version").cloned())
        {
            if !label.is_empty() {
                return Some(label);
            }
        }
    }
    let short: String = img_id.trim_start_matches("sha256:").chars().take(12).collect();
    if short.is_empty() { None } else { Some(short) }
}

// ---------- 远程新版本探测（30 分钟缓存 + 后台刷新；对齐 remoteInstanceImageNewer） ----------
static REMOTE_CACHE: RwLock<(Option<bool>, Option<Instant>)> = RwLock::new((None, None));
static REMOTE_INFLIGHT: Mutex<bool> = Mutex::new(false);

pub fn invalidate_remote_image_cache() {
    *REMOTE_CACHE.write().unwrap() = (None, None);
}

pub fn remote_instance_image_newer() -> Option<bool> {
    const TTL: Duration = Duration::from_secs(30 * 60);
    let needs_refresh = {
        let cache = REMOTE_CACHE.read().unwrap();
        !cache.1.map(|at| at.elapsed() < TTL).unwrap_or(false)
    };
    if needs_refresh {
        let busy = {
            let mut inflight = REMOTE_INFLIGHT.lock().unwrap();
            if *inflight { true } else { *inflight = true; false }
        };
        if !busy {
            tokio::spawn(async {
                let v = check_remote_image_newer().await;
                *REMOTE_CACHE.write().unwrap() = (v, Some(Instant::now()));
                *REMOTE_INFLIGHT.lock().unwrap() = false;
            });
            // 首次后台探测期间返回 None（未知不催更）
            return REMOTE_CACHE.read().unwrap().0;
        }
    }
    REMOTE_CACHE.read().unwrap().0
}

/// 纯函数（可单测）：本地 image ID 是否命中远程任一平台的 config digest（比较忽略 sha256: 前缀）。
fn config_digest_matches(local_id: &str, remote_configs: &[String]) -> bool {
    if local_id.is_empty() || remote_configs.is_empty() {
        return false;
    }
    let lid = local_id.trim_start_matches("sha256:");
    remote_configs.iter().any(|c| c.trim_start_matches("sha256:") == lid)
}

/// GET 各平台子 manifest（单架构则 GET 顶层），提取 `config.digest`（= docker image ID，由层内容决定）。
/// 用于 digest 漂移时的二次判定：镜像站缓存刷新 / 官方 index 重建只改外层 index digest，
/// 层内容不变时 image ID 不变。请求失败返回空列表（保持原 digest 判定结论，不引入新噪声）。
async fn fetch_config_digests(ref_: &ImageRef, top: &str, children: &[String]) -> Vec<String> {
    let client = crate::image_registry::apply_proxy(reqwest::Client::builder().timeout(Duration::from_secs(8)));
    let Ok((host, token)) = registry_auth(&client, ref_).await else {
        return Vec::new();
    };
    let mut targets: Vec<&str> = children.iter().map(|s| s.as_str()).collect();
    if targets.is_empty() {
        targets.push(top);
    }
    let mut out = Vec::new();
    for t in targets.into_iter().take(8) {
        let url = format!("https://{}/v2/{}/manifests/{}", host, ref_.repo, t);
        let mut req = client.get(&url).timeout(Duration::from_secs(8)).header("accept", MANIFEST_ACCEPT);
        if !token.is_empty() {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        if let Ok(r) = req.send().await {
            if let Ok(body) = r.json::<serde_json::Value>().await {
                if let Some(c) = body.get("config").and_then(|c| c.get("digest")).and_then(|d| d.as_str()) {
                    if !c.is_empty() {
                        out.push(c.to_string());
                    }
                }
            }
        }
    }
    out
}

/// 通用：给定任意镜像引用与本地 image id / repo_digests，判断远端同 tag 是否被覆盖为新构建。
/// 命中顶层 index digest、任一平台子 manifest digest、或任一平台 config digest（image ID）即视为一致；
/// 三项都不命中才判有新构建。离线 / 自建镜像无法判定返回 None（调用方不要把 None 当成「无更新」）。
pub async fn remote_tag_has_new_build(image_ref: &str, local_id: &str, local_digests: &[String]) -> Option<bool> {
    let ref_ = parse_image_ref(image_ref)?;
    match fetch_manifest_digests(&ref_).await {
        Ok((top, children)) => {
            if tag_digests_match_local(&top, &children, local_digests) {
                return Some(false);
            }
            if config_digest_matches(local_id, &fetch_config_digests(&ref_, &top, &children).await) {
                return Some(false);
            }
            Some(true)
        }
        _ => None,
    }
}

async fn check_remote_image_newer() -> Option<bool> {
    let image = wechat_image();
    let ref_ = parse_image_ref(&image)?;
    match docker().inspect_image(&image, None::<InspectImageOptions>).await {
        Err(_) => {
            // 本地没有：远程存在 → 有新版本可拉；不可达/确认缺失 → 未知
            match fetch_manifest_digests(&ref_).await {
                Ok(_) => Some(true),
                _ => None,
            }
        }
        Ok(local) => {
            let digests = local.repo_digests.clone().unwrap_or_default();
            if digests.is_empty() {
                return None; // 本地自建镜像，无从比较
            }
            remote_tag_has_new_build(&image, local.id.as_deref().unwrap_or(""), &digests).await
        }
    }
}

#[cfg(test)]
mod bundled_tag_tests {
    use super::*;
    #[test]
    fn bundled_tag_matches_known_auto_bindings() {
        // resolved 已切正式版时，老的 snapshot 绑定仍要能被识别并解除
        assert!(is_bundled_tag("1.1.0-snapshot", "1.1.0"));
        assert!(is_bundled_tag("1.1.0", "1.1.0"));
        assert!(!is_bundled_tag("1.1.0", "1.1.0-snapshot")); // resolved 为 snapshot 时，正式版 tag 不视为自动绑定
        // 用户自定义 tag 不属于自动绑定
        assert!(!is_bundled_tag("custom-tag", "1.1.0"));
        assert!(!is_bundled_tag("", "1.1.0"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_at_least_compares_semver_major_minor() {
        assert!(version_at_least("1.1.0", 1, 1));
        assert!(version_at_least("1.1.0-snapshot", 1, 1));
        assert!(version_at_least("1.2.1", 1, 1));
        assert!(version_at_least("v1.1.0", 1, 1));
        assert!(!version_at_least("1.0.1", 1, 1));
        assert!(!version_at_least("1.0.0", 1, 1));
        assert!(!version_at_least("latest", 1, 1));
        assert!(!version_at_least("", 1, 1));
        assert!(version_at_least("2.0.0", 1, 1));
    }

    #[test]
    fn release_version_tag_keeps_stable_and_excludes_snapshot() {
        assert!(is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.1"));
        assert!(is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-wechat:1.1.0"));
        assert!(is_release_version_tag("zhiwei-panel:1.3.0"));
        assert!(!is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-wechat:1.1.0-snapshot"));
        assert!(!is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-panel:1.3.0-snapshot"));
        assert!(!is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-wechat:latest"));
        assert!(!is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-wechat:1.2"));
        assert!(!is_release_version_tag("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.1-rc1"));
    }

    // WECHAT_IMAGE 是进程级全局：两个 fallback_latest_ref_* 测试并行写同一全局会互相串扰
    // （一个设 1.2.3、一个设 latest 交错时，前者读到 latest 得到 None → 假失败）。串行化它们。
    static WECHAT_IMAGE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn bearer_field_parses_realm_and_service() {
        let h = r#"Bearer realm="https://auth.example.com/token",service="ghcr.1ms.run""#;
        assert_eq!(bearer_field(h, "realm").as_deref(), Some("https://auth.example.com/token"));
        assert_eq!(bearer_field(h, "service").as_deref(), Some("ghcr.1ms.run"));
        assert_eq!(bearer_field(h, "scope"), None);
        assert_eq!(bearer_field("Basic realm=\"x\"", "realm").as_deref(), Some("x"));
        assert_eq!(bearer_field("", "realm"), None);
    }

    #[test]
    fn parse_image_ref_basic() {
        let r = parse_image_ref("sunnymoremore/zhiwei-wechat:1.2.3").unwrap();
        assert_eq!(r.registry, "docker.io");
        assert_eq!(r.repo, "sunnymoremore/zhiwei-wechat");
        assert_eq!(r.tag, "1.2.3");
    }

    #[test]
    fn parse_image_ref_registry_with_port() {
        let r = parse_image_ref("reg.example.com:5000/team/app:v1").unwrap();
        assert_eq!(r.registry, "reg.example.com:5000");
        assert_eq!(r.repo, "team/app");
        assert_eq!(r.tag, "v1");
    }

    #[test]
    fn parse_image_ref_strips_digest_and_defaults_latest() {
        let r = parse_image_ref("sunnymoremore/zhiwei-wechat@sha256:abc123").unwrap();
        assert_eq!(r.repo, "sunnymoremore/zhiwei-wechat");
        assert_eq!(r.tag, "latest");
        let r2 = parse_image_ref("sunnymoremore/zhiwei-wechat").unwrap();
        assert_eq!(r2.tag, "latest");
    }

    #[test]
    fn parse_image_ref_single_segment() {
        let r = parse_image_ref("ubuntu:24.04").unwrap();
        assert_eq!(r.registry, "docker.io");
        assert_eq!(r.repo, "ubuntu");
        assert_eq!(r.tag, "24.04");
    }

    #[test]
    fn parse_image_ref_empty() {
        assert!(parse_image_ref("").is_none());
    }

    #[test]
    fn tag_digest_match_local_hits_child_manifest() {
        // 本地记录平台子 manifest digest，仓库 tag 顶层是 index digest：旧逻辑会假阳性判为"有新版本"。
        // 新逻辑命中子 digest → 视为最新（返回 true）。
        let top = "sha256:indexaaa";
        let children = vec!["sha256:amd64bbb".to_string(), "sha256:arm64ccc".to_string()];
        let local = vec!["ghcr.io/sunnymoremore/zhiwei-wechat@sha256:arm64ccc".to_string()];
        assert!(tag_digests_match_local(top, &children, &local));
    }

    #[test]
    fn tag_digest_match_local_hits_top_index() {
        let top = "sha256:indexaaa";
        let children = vec!["sha256:amd64bbb".to_string()];
        let local = vec!["...zhiwei-wechat@sha256:indexaaa".to_string()];
        assert!(tag_digests_match_local(top, &children, &local));
    }

    #[test]
    fn tag_digest_match_local_flags_genuinely_old_image() {
        // 本地是旧 tag 推上来的 digest，既非现顶层也非现子 manifest → 判为有新版本（返回 false）。
        let top = "sha256:newindex";
        let children = vec!["sha256:newamd64".to_string(), "sha256:newarm64".to_string()];
        let local = vec!["...zhiwei-wechat@sha256:oldchild".to_string()];
        assert!(!tag_digests_match_local(top, &children, &local));
    }

    #[test]
    fn tag_digest_match_local_single_manifest() {
        // 单架构：无子 manifest，仅比顶层。
        let top = "sha256:single";
        let children: Vec<String> = vec![];
        assert!(tag_digests_match_local(top, &children, &vec!["repo@sha256:single".to_string()]));
        assert!(!tag_digests_match_local(top, &children, &vec!["repo@sha256:other".to_string()]));
    }

    #[test]
    fn fallback_latest_ref_with_version_tag() {
        let _g = WECHAT_IMAGE_LOCK.lock().unwrap();
        super::super::docker_shared::set_wechat_image("sunnymoremore/zhiwei-wechat:1.2.3".into());
        assert_eq!(fallback_latest_ref(), Some("sunnymoremore/zhiwei-wechat:latest".to_string()));
    }

    #[test]
    fn fallback_latest_ref_none_when_already_latest() {
        let _g = WECHAT_IMAGE_LOCK.lock().unwrap();
        super::super::docker_shared::set_wechat_image("sunnymoremore/zhiwei-wechat:latest".into());
        assert_eq!(fallback_latest_ref(), None);
    }

    // ---------- pick_local_wechat_fallback ----------

    #[test]
    fn fallback_exact_match_wins() {
        let tags = vec![
            "ghcr.io/sunnymoremore/zhiwei-wechat:latest".to_string(),
            "ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0".to_string(),
        ];
        let t = "ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0";
        assert_eq!(pick_local_wechat_fallback(t, &tags).as_deref(), Some(t));
    }

    #[test]
    fn fallback_version_tag_any_prefix_before_latest() {
        // 目标 :1.0.0 缺失，但有镜像站同名 :1.0.0 → 版本匹配优先于 latest
        let tags = vec![
            "docker.1ms.run/sunnymoremore/zhiwei-wechat:latest".to_string(),
            "docker.1ms.run/sunnymoremore/zhiwei-wechat:1.0.0".to_string(),
            "ghcr.io/sunnymoremore/zhiwei-panel:1.0.0".to_string(),
        ];
        assert_eq!(
            pick_local_wechat_fallback("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0", &tags).as_deref(),
            Some("docker.1ms.run/sunnymoremore/zhiwei-wechat:1.0.0")
        );
    }

    #[test]
    fn fallback_latest_before_higher_semver() {
        // 目标 :2.0.0 缺失 → 无版本匹配 → 优先 latest（而非 semver 更大的 1.2.0/9.9.9）
        let tags = vec![
            "zhiwei-wechat:9.9.9".to_string(),
            "zhiwei-wechat:1.2.0".to_string(),
            "zhiwei-wechat:latest".to_string(),
        ];
        assert_eq!(
            pick_local_wechat_fallback("ghcr.io/sunnymoremore/zhiwei-wechat:2.0.0", &tags).as_deref(),
            Some("zhiwei-wechat:latest")
        );
    }

    #[test]
    fn fallback_highest_semver_when_no_exact_no_latest() {
        let tags = vec![
            "zhiwei-wechat:1.2.0".to_string(),
            "zhiwei-wechat:2.0.0".to_string(),
            "zhiwei-wechat:1.10.0".to_string(),
        ];
        assert_eq!(
            pick_local_wechat_fallback("ghcr.io/sunnymoremore/zhiwei-wechat:3.0.0", &tags).as_deref(),
            Some("zhiwei-wechat:2.0.0")
        );
    }

    #[test]
    fn fallback_bare_name_when_only_latest_and_panel() {
        // panel 不得被误吃；镜像站 latest 可用
        let tags = vec![
            "ghcr.io/sunnymoremore/zhiwei-panel:1.0.0".to_string(),
            "reg.mirror.io/sunnymoremore/zhiwei-wechat:latest".to_string(),
        ];
        assert_eq!(
            pick_local_wechat_fallback("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0", &tags).as_deref(),
            Some("reg.mirror.io/sunnymoremore/zhiwei-wechat:latest")
        );
    }

    #[test]
    fn fallback_none_when_only_other_images() {
        let tags = vec![
            "alpine:3.19".to_string(),
            "ghcr.io/sunnymoremore/zhiwei-panel:1.0.0".to_string(),
            "nginx:latest".to_string(),
        ];
        assert_eq!(pick_local_wechat_fallback("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0", &tags), None);
    }

    #[test]
    fn fallback_any_tag_when_no_semver_no_latest() {
        // 无精确/版本/latest/semver，只有非 semver 自定义 tag → 兜底取它
        let tags = vec![
            "zhiwei-wechat:nightly".to_string(),
            "zhiwei-wechat:v1beta".to_string(),
        ];
        assert_eq!(
            pick_local_wechat_fallback("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0", &tags).as_deref(),
            Some("zhiwei-wechat:nightly")
        );
    }

    #[test]
    fn semver3_basic() {
        assert_eq!(is_semver3("1.2.3"), Some((1, 2, 3)));
        assert_eq!(is_semver3("1.2"), None);
        assert_eq!(is_semver3("latest"), None);
        assert_eq!(is_semver3("1.2.3.4"), None);
    }

    // ---------- config digest 假阳性治理 ----------

    #[test]
    fn config_digest_matches_hits_same_content() {
        // 镜像站缓存刷新只漂移 index digest；层内容不变时 image ID（config digest）应命中
        let cfgs = vec!["sha256:002bbfb440bc".to_string(), "sha256:008ca9ede1ea".to_string()];
        assert!(config_digest_matches("sha256:002bbfb440bc", &cfgs));
        assert!(config_digest_matches("002bbfb440bc", &cfgs)); // 本地 id 可不带前缀
        assert!(config_digest_matches("sha256:008ca9ede1ea", &cfgs));
    }

    #[test]
    fn config_digest_matches_rejects_drift_and_empty() {
        assert!(!config_digest_matches("sha256:localaaa", &["sha256:otherbbb".to_string()]));
        assert!(!config_digest_matches("sha256:localaaa", &[]));
        assert!(!config_digest_matches("", &["sha256:otherbbb".to_string()]));
    }

    // ---------- image_with_tag（单应用独立 tag 替换） ----------

    #[test]
    fn image_with_tag_replaces_trailing_tag() {
        assert_eq!(image_with_tag("ghcr.io/acme/zhiwei-wechat:1.0.1", "1.1.0-snapshot"), "ghcr.io/acme/zhiwei-wechat:1.1.0-snapshot");
        assert_eq!(image_with_tag("ghcr.1ms.run/acme/zhiwei-wechat:latest", "dev-1"), "ghcr.1ms.run/acme/zhiwei-wechat:dev-1");
        // registry 带端口：tag 冒号在最后一个 / 之后，端口冒号不能被误伤
        assert_eq!(image_with_tag("192.168.1.5:5000/acme/zhiwei-wechat:1.0.1", "latest"), "192.168.1.5:5000/acme/zhiwei-wechat:latest");
        // 无 tag 的引用：追加
        assert_eq!(image_with_tag("ghcr.io/acme/zhiwei-wechat", "1.0.1"), "ghcr.io/acme/zhiwei-wechat:1.0.1");
        assert_eq!(image_with_tag("192.168.1.5:5000/zhiwei-wechat", "1.0.1"), "192.168.1.5:5000/zhiwei-wechat:1.0.1");
    }

    // ---------- version_from_image_ref ----------
    #[test]
    fn version_from_image_ref_parses_release_and_snapshot() {
        assert_eq!(version_from_image_ref("ghcr.1ms.run/sunnymoremore/zhiwei-wechat:1.1.0-snapshot"), Some("1.1.0-snapshot".into()));
        assert_eq!(version_from_image_ref("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.1"), Some("1.0.1".into()));
        assert_eq!(version_from_image_ref("ghcr.io/sunnymoremore/zhiwei-wechat:v1.3.0-snapshot.2"), Some("1.3.0-snapshot.2".into()));
        assert_eq!(version_from_image_ref("ghcr.io/sunnymoremore/zhiwei-wechat:latest"), None);
        assert_eq!(version_from_image_ref("sha256:abcdef0123456789"), None);
        assert_eq!(version_from_image_ref("002bbfb440bc"), None);
    }

    #[test]
    fn version_from_container_prefers_config_image_over_image_id() {
        let info = ContainerInspectResponse {
            image: Some("sha256:6e218bab3bbeb449b809725a4360847ddc552ebb7b34d517a8d8c981f15230c5".into()),
            config: Some(ContainerConfig {
                image: Some("ghcr.1ms.run/sunnymoremore/zhiwei-wechat:1.1.0-snapshot".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(version_from_container(&info), Some("1.1.0-snapshot".into()));

        let latest = ContainerInspectResponse {
            image: Some("sha256:002bbfb440bc45b4f4f5e9a8eef71d0ff7e7434c6c0dd6554b35832947e8eb2f".into()),
            config: Some(ContainerConfig {
                image: Some("ghcr.io/sunnymoremore/zhiwei-wechat:1.0.1".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(version_from_container(&latest), Some("1.0.1".into()));
    }

    #[test]
    fn version_from_container_prefers_env_app_version_over_misleading_tag() {
        // tag 1.2.0 的镜像内容实为 1.0.0（guest 曾独立发版）：env 版本必须优先于 tag 数字，
        // 否则旧内容镜像会被误判为满足 guest>=1.1.0。
        let info = ContainerInspectResponse {
            image: Some("sha256:0dbad8575a88c33b6d750c1bc8be81f6814f7219c325925871056e755492c70d".into()),
            config: Some(ContainerConfig {
                image: Some("ghcr.1ms.run/sunnymoremore/zhiwei-wechat:1.2.0".into()),
                env: Some(vec!["ZW_APP_VERSION=1.0.0".into()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(version_from_container(&info), Some("1.0.0".into()));
    }

    // ---------- provision_pull_error 文案 ----------

    #[test]
    fn pull_error_contains_exact_ref_and_tag_recipe() {
        let img = "ghcr.io/sunnymoremore/zhiwei-wechat:1.0.0";
        for raw in [
            "no space left on device",
            "Get https://ghcr.io/v2/: dial tcp: i/o timeout",
            "toomanyrequests: rate limited",
            "manifest unknown",
        ] {
            let msg = provision_pull_error(raw, img);
            assert!(msg.contains(img), "分支 `{raw}` 未包含精确引用: {msg}");
            assert!(msg.contains("docker tag") && msg.contains(img), "分支 `{raw}` 未包含 docker tag 配方: {msg}");
            assert!(msg.contains("日志"), "分支 `{raw}` 未提示查看日志: {msg}");
            assert!(msg.contains("重试创建"), "分支 `{raw}` 丢失重试指引: {msg}");
        }
    }

    // ---------- 逐层拉取进度（当前层语义，防假回跳） ----------

    fn new_pull_state() -> PullState {
        PullState {
            image: "test:1".into(),
            started_at: 0,
            order: Vec::new(),
            layers: HashMap::new(),
            active_layer: None,
        }
    }

    #[test]
    fn pull_progress_tracks_current_layer_without_multi_layer_jump() {
        use super::{apply_pull_event, pull_progress_from_state};
        let mut st = new_pull_state();
        // 层 A 下到 706MB/1.0GB；此时层 B 才开始下载（current=2MB）
        apply_pull_event(&mut st, "Pulling fs layer", "A", None, None);
        apply_pull_event(&mut st, "Pulling fs layer", "B", None, None);
        apply_pull_event(&mut st, "Downloading", "A", Some(5 << 20), Some(1024 << 20));
        apply_pull_event(&mut st, "Downloading", "A", Some(706 << 20), Some(1024 << 20));
        apply_pull_event(&mut st, "Downloading", "B", Some(2 << 20), Some(512 << 20));
        // 当前活跃层是 B（最近一次 Downloading），不是把各层相加
        let p = pull_progress_from_state(&st);
        assert_eq!(p.downloaded_mb, 2);
        assert_eq!(p.total_mb, 512);
        assert_eq!(p.layer_index, 2);
        assert_eq!(p.layer_total, 2);
        assert_eq!(p.layers_done, 0);
        // 层 B 的 current 回落到更小值（如重试）也不回退
        apply_pull_event(&mut st, "Downloading", "B", Some(1 << 20), Some(512 << 20));
        let p = pull_progress_from_state(&st);
        assert_eq!(p.downloaded_mb, 2, "同一层 current 不得回退");
        // B 下载完成后，当前层切回仍未完成的 A（706MB）
        apply_pull_event(&mut st, "Download complete", "B", None, None);
        let p = pull_progress_from_state(&st);
        assert_eq!(p.downloaded_mb, 706);
        assert_eq!(p.total_mb, 1024);
        assert_eq!(p.layer_index, 1);
        assert_eq!(p.layers_done, 1);
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("docker_image.IMAGE_VERSIONS", || { IMAGE_VERSIONS.get().map(|m| m.try_lock().is_err()).unwrap_or(false) }); }
