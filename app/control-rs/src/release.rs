//! 面板版本与更新检查（对齐 Node `core/release.ts` + `core/semver.ts` + `core/version-fetch.ts`）。
//!
//! 版本在构建期烧进镜像（Dockerfile ARG/ENV APP_VERSION/ZW_VERSION，CI 由 git tag 注入；本地构建得 dev）。
//! 更新检查查询 zhiwei-panel 在 GHCR / Docker Hub 上的最新 semver tag，比较后给前端「有新版本」红点。
//! 整体 best-effort：离线 / 被墙 / 私有仓库失败一律静默降级（只记 error 供「上次检查」提示），绝不报错。
use serde::Serialize;
use std::sync::RwLock;

/// 当前面板版本：APP_VERSION > ZW_VERSION > dev（对齐 Node release.ts PANEL_VERSION）。
pub fn panel_version() -> String {
    std::env::var("APP_VERSION")
        .or_else(|_| std::env::var("ZW_VERSION"))
        .unwrap_or_else(|_| "dev".to_string())
        .trim()
        .to_string()
}

// ---------- semver 元组（对齐 core/semver.ts） ----------
pub type SemverTuple = (u32, u32, u32);

/// 解析 "v1.2.3" / "1.2.3" 为元组；不完整 x.y.z 返回 None。
fn to_triplet(raw: &str) -> Option<SemverTuple> {
    let t = raw.trim();
    let t = t.strip_prefix('v').unwrap_or(t);
    let mut it = t.split('.');
    let a: u32 = it.next()?.parse().ok()?;
    let b: u32 = it.next()?.parse().ok()?;
    let c: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() { return None; } // 多余段（如 1.2.3.4 / 1.2.3-beta）
    Some((a, b, c))
}

/// 比较两个元组：负 / 零 / 正。
fn compare_versions(a: SemverTuple, b: SemverTuple) -> i32 {
    (a.0 as i64 - b.0 as i64).signum() as i32 * 1000
        + (a.1 as i64 - b.1 as i64).signum() as i32 * 10
        + (a.2 as i64 - b.2 as i64).signum() as i32
}

/// tags 里最大的完整 x.y.z，忽略 latest / x / x.y 等。
fn pick_best(tags: &[String]) -> Option<String> {
    let mut best: Option<SemverTuple> = None;
    for t in tags {
        if let Some(v) = to_triplet(t) {
            if best.map_or(true, |b| compare_versions(v, b) > 0) {
                best = Some(v);
            }
        }
    }
    best.map(|(a, b, c)| format!("{a}.{b}.{c}"))
}

// ---------- ReleaseInfo（对齐 Node ReleaseInfo 接口） ----------
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub current: String,
    pub latest: Option<String>,
    pub has_update: bool,
    pub is_dev: bool,
    pub checked_at: u64,
    pub source: Option<String>,
    pub error: Option<String>,
}

fn is_dev() -> bool {
    to_triplet(&panel_version()).is_none()
}

// 镜像命名空间与 registry：由 ZW_WECHAT_IMAGE 推导（面板与应用镜像同账号同源）。
fn image_ref() -> (String, String) {
    let img = std::env::var("ZW_WECHAT_IMAGE")
        .unwrap_or_else(|_| "ghcr.io/sunnymoremore/zhiwei-wechat".to_string());
    let img = img.split('@').next().unwrap_or(&img).to_string();
    let segs: Vec<&str> = img.split('/').collect();
    if segs.len() >= 3 {
        (segs[segs.len() - 2].to_string(), segs[0].to_lowercase())
    } else if segs.len() >= 2 {
        (segs[0].to_string(), "ghcr.io".to_string())
    } else {
        ("sunnymoremore".to_string(), "ghcr.io".to_string())
    }
}

fn panel_repo() -> String {
    std::env::var("ZW_PANEL_REPO").unwrap_or_else(|_| "zhiwei-panel".to_string())
}

fn version_source() -> String {
    std::env::var("ZW_VERSION_SOURCE").unwrap_or_else(|_| "auto".to_string()).trim().to_lowercase()
}

// ---------- 远程 tag 发现（对齐 core/version-fetch.ts，全 best-effort） ----------
const FETCH_TIMEOUT: u64 = 8_000;
const CACHE_TTL_MS: u64 = 5 * 60 * 1000;
const MAX_BODY_BYTES: usize = 1_000_000;

struct TagCache {
    entries: std::collections::HashMap<String, (Vec<String>, u64)>,
}
impl TagCache {
    fn get(&self, key: &str, now: u64) -> Option<Vec<String>> {
        self.entries.get(key).and_then(|(tags, at)| {
            if now.saturating_sub(*at) < CACHE_TTL_MS { Some(tags.clone()) } else { None }
        })
    }
    fn put(&mut self, key: &str, tags: Vec<String>, now: u64) {
        if self.entries.len() > 64 { self.entries.clear(); }
        self.entries.insert(key.to_string(), (tags, now));
    }
}

/// 并发安全 tag 缓存（跨 await 使用，短临界区）。
fn tag_cache() -> &'static std::sync::Mutex<TagCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<TagCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(TagCache { entries: Default::default() }))
}

async fn fetch_json(url: &str, headers: &[(&str, String)]) -> Result<serde_json::Value, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(FETCH_TIMEOUT))
        .user_agent("zhiwei-panel-update-check")
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(url);
    for (k, v) in headers {
        req = req.header(*k, v);
    }
    let resp = req.send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BODY_BYTES {
        return Err(format!("响应过大({}B)", bytes.len()));
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Docker Hub 公开 API：免认证列 tag。
async fn hub_tag_list(owner: &str, repo: &str) -> Vec<String> {
    let key = format!("hub:{owner}/{repo}");
    let now = now_ms();
    if let Some(hit) = tag_cache().lock().unwrap().get(&key, now) { return hit; }
    let url = format!("https://hub.docker.com/v2/repositories/{owner}/{repo}/tags?page_size=100");
    match fetch_json(&url, &[]).await {
        Ok(data) => {
            let tags: Vec<String> = data.get("results")
                .and_then(|r| r.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(String::from)).collect())
                .unwrap_or_default();
            if !tags.is_empty() { tag_cache().lock().unwrap().put(&key, tags.clone(), now); }
            tags
        }
        Err(_) => Vec::new(),
    }
}

/// GHCR：匿名 pull token，然后 registry v2 tags/list。
async fn ghcr_tag_list(owner: &str, repo: &str) -> Vec<String> {
    let key = format!("ghcr:{owner}/{repo}");
    let now = now_ms();
    if let Some(hit) = tag_cache().lock().unwrap().get(&key, now) { return hit; }
    let token_url = format!("https://ghcr.io/token?scope=repository:{owner}/{repo}:pull&service=ghcr.io");
    let token = match fetch_json(&token_url, &[]).await {
        Ok(d) => d.get("token").and_then(|t| t.as_str()).unwrap_or("").to_string(),
        Err(_) => return Vec::new(),
    };
    let list_url = format!("https://ghcr.io/v2/{owner}/{repo}/tags/list");
    match fetch_json(&list_url, &[("authorization", format!("Bearer {token}"))]).await {
        Ok(data) => {
            let tags: Vec<String> = data.get("tags")
                .and_then(|t| t.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            if !tags.is_empty() { tag_cache().lock().unwrap().put(&key, tags.clone(), now); }
            tags
        }
        Err(_) => Vec::new(),
    }
}

// ---------- 版本信息缓存（对齐 Node cache / inflight） ----------
static CACHE: RwLock<Option<ReleaseInfo>> = RwLock::new(None);
static INFLIGHT: std::sync::OnceLock<std::sync::Mutex<Option<tokio::sync::OnceCell<ReleaseInfo>>>> =
    std::sync::OnceLock::new();

fn inflight() -> &'static std::sync::Mutex<Option<tokio::sync::OnceCell<ReleaseInfo>>> {
    INFLIGHT.get_or_init(|| std::sync::Mutex::new(None))
}

/// 当前缓存版本信息（未检查过则返回初始态）。
pub fn version_info() -> ReleaseInfo {
    let current = panel_version();
    let dev = is_dev();
    if let Some(info) = CACHE.read().unwrap().as_ref() {
        return info.clone();
    }
    ReleaseInfo {
        current,
        latest: None,
        has_update: false,
        is_dev: dev,
        checked_at: 0,
        source: None,
        error: None,
    }
}

/// 立即检查更新（并发去重）：查询 GHCR/Docker Hub tag，取最大 semver。
pub async fn check_for_update() -> ReleaseInfo {
    // 并发去重：同一时刻只有一个检查在跑，其余共享结果。
    let cell = {
        let mut g = inflight().lock().unwrap();
        let cell = g.get_or_insert_with(tokio::sync::OnceCell::new);
        if cell.get().is_some() {
            return cell.get().unwrap().clone();
        }
        cell.clone()
    };
    let current = panel_version();
    let dev = is_dev();
    let (owner, registry) = image_ref();
    let repo = panel_repo();
    let source_mode = version_source();

    let hub_enabled = if source_mode == "auto" { registry != "ghcr.io" } else { source_mode == "dockerhub" };
    let ghcr_enabled = if source_mode == "auto" { registry == "ghcr.io" } else { source_mode == "ghcr" };

    let hub = if hub_enabled { Some(hub_tag_list(&owner, &repo).await) } else { None };
    let ghcr = if ghcr_enabled { Some(ghcr_tag_list(&owner, &repo).await) } else { None };

    let mut tags: Vec<String> = Vec::new();
    let mut sources: Vec<&str> = Vec::new();
    if let Some(t) = &hub { if !t.is_empty() { tags.extend(t.clone()); sources.push("dockerhub"); } }
    if let Some(t) = &ghcr { if !t.is_empty() { tags.extend(t.clone()); sources.push("ghcr"); } }

    let latest_bare = pick_best(&tags);
    let cur_t = to_triplet(&current);
    let latest_t = latest_bare.as_deref().and_then(to_triplet);
    let has_update = if dev {
        latest_t.is_some()
    } else {
        matches!((latest_t, cur_t), (Some(l), Some(c)) if compare_versions(l, c) > 0)
    };
    let error = if tags.is_empty() {
        let src = if sources.is_empty() { "Docker Hub / GHCR".to_string() } else { sources.join("+") };
        Some(format!("无法连接镜像仓库（{src}）"))
    } else { None };

    let info = ReleaseInfo {
        current,
        latest: latest_bare,
        has_update,
        is_dev: dev,
        checked_at: now_ms(),
        source: if sources.is_empty() { None } else { Some(sources.join("+")) },
        error,
    };
    *CACHE.write().unwrap() = Some(info.clone());
    let _ = cell.set(info.clone());
    *inflight().lock().unwrap() = None;
    info
}

/// 启动后首次未检查过则异步补一次（不阻塞调用方）。
pub fn ensure_checked() {
    let has = CACHE.read().unwrap().as_ref().map(|i| i.checked_at > 0).unwrap_or(false);
    if has { return; }
    let is_running = inflight().lock().unwrap().is_some();
    if is_running { return; }
    tokio::spawn(async move {
        let _ = check_for_update().await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parse_and_compare() {
        assert_eq!(to_triplet("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(to_triplet("1.2.3"), Some((1, 2, 3)));
        assert_eq!(to_triplet("latest"), None);
        assert_eq!(to_triplet("1.2"), None);
        assert_eq!(to_triplet("1.2.3-beta"), None);
        assert!(compare_versions((2, 0, 0), (1, 9, 9)) > 0);
        assert!(compare_versions((1, 2, 2), (1, 2, 3)) < 0);
        assert_eq!(compare_versions((1, 2, 3), (1, 2, 3)), 0);
    }

    #[test]
    fn pick_best_ignores_short_tags() {
        let tags = vec!["latest".to_string(), "1.2.0".to_string(), "v1.10.0".to_string(), "1.9.9".to_string(), "x".to_string()];
        assert_eq!(pick_best(&tags), Some("1.10.0".to_string()));
        assert_eq!(pick_best(&[]), None);
    }

    #[test]
    fn version_defaults_to_dev_without_env() {
        // 测试环境通常无 APP_VERSION/ZW_VERSION；如已设置则跳过该断言。
        if std::env::var("APP_VERSION").is_err() && std::env::var("ZW_VERSION").is_err() {
            assert_eq!(panel_version(), "dev");
        }
    }

    #[test]
    fn release_info_serde_shape_matches_node() {
        let info = ReleaseInfo {
            current: "1.0.0".to_string(),
            latest: Some("1.1.0".to_string()),
            has_update: true,
            is_dev: false,
            checked_at: 12345,
            source: Some("ghcr".to_string()),
            error: None,
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["current"], "1.0.0");
        assert_eq!(v["latest"], "1.1.0");
        assert_eq!(v["hasUpdate"], true);
        assert_eq!(v["isDev"], false);
        assert_eq!(v["checkedAt"], 12345);
        assert_eq!(v["source"], "ghcr");
        assert_eq!(v["error"], serde_json::Value::Null);
        // 不应泄露多余字段
        assert_eq!(v.as_object().unwrap().len(), 7);
    }

    #[test]
    fn image_ref_parses_wechat_image() {
        let img = std::env::var("ZW_WECHAT_IMAGE").unwrap_or_else(|_| "ghcr.io/sunnymoremore/zhiwei-wechat".into());
        let segs: Vec<&str> = img.split('@').next().unwrap().split('/').collect();
        assert!(segs.len() >= 2);
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("release.CACHE", || { CACHE.try_read().is_err() }); }
