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

// ---------- semver 元组（对齐 core/semver.ts，扩展 prerelease） ----------
pub type SemverTuple = (u32, u32, u32);

/// 全序版本：(base 三元组, prerelease 序号)。
/// `1.2.3` -> ((1,2,3), None)；`1.2.3-snapshot` -> ((1,2,3), Some(0))；`1.2.3-snapshot.2` -> ((1,2,3), Some(2))。
/// prerelease 只认 `-名字[.序号]` 形态，序号取最后一段数字（无则 0）；其余形态视为非版本号。
pub(crate) fn parse_version(raw: &str) -> Option<(SemverTuple, Option<u32>)> {
    let t = raw.trim();
    let t = t.strip_prefix('v').unwrap_or(t);
    let (base, pre) = match t.find('-') {
        Some(i) => (&t[..i], Some(&t[i + 1..])),
        None => (t, None),
    };
    let mut it = base.split('.');
    let a: u32 = it.next()?.parse().ok()?;
    let b: u32 = it.next()?.parse().ok()?;
    let c: u32 = it.next()?.parse().ok()?;
    if it.next().is_some() { return None; } // 多余段（如 1.2.3.4）
    let pre_num = pre.map(|p| {
        p.rsplit('.')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0)
    });
    Some(((a, b, c), pre_num))
}

/// 全序比较（semver 语义）：先比 base；base 相等时 正式版 > prerelease，
/// 两个 prerelease 按序号比（snapshot.2 > snapshot.1 > snapshot）。
/// 负 / 零 / 正。
pub(crate) fn compare_full(a: &(SemverTuple, Option<u32>), b: &(SemverTuple, Option<u32>)) -> i32 {
    let base = compare_versions(a.0, b.0);
    if base != 0 { return base; }
    match (a.1, b.1) {
        (None, None) => 0,
        (None, Some(_)) => 1,  // 正式版 > prerelease：1.2.0 > 1.2.0-snapshot
        (Some(_), None) => -1,
        (Some(x), Some(y)) => (x as i64 - y as i64).signum() as i32,
    }
}

/// 比较两个元组：负 / 零 / 正。
fn compare_versions(a: SemverTuple, b: SemverTuple) -> i32 {
    (a.0 as i64 - b.0 as i64).signum() as i32 * 1000
        + (a.1 as i64 - b.1 as i64).signum() as i32 * 10
        + (a.2 as i64 - b.2 as i64).signum() as i32
}

/// tags 里最大的**正式版** tag：snapshot / rc / beta 等 prerelease 一律排除。
/// 返回裸版本号（拉镜像 / UI 展示都用它）；不做格式化改写之外的处理。
fn pick_best_stable(tags: &[String]) -> Option<String> {
    let mut best: Option<(SemverTuple, String)> = None;
    for t in tags {
        let Some((base, pre)) = parse_version(t) else { continue };
        if pre.is_some() {
            continue; // 检查更新 / 自动更新永不命中预发布 tag
        }
        if best.as_ref().map_or(true, |(b, _)| compare_versions(base, *b) > 0) {
            best = Some((base, t.trim().trim_start_matches('v').to_string()));
        }
    }
    best.map(|(_, tag)| tag)
}

/// 解析「检查更新 / 自动更新」的目标与 has_update：只认正式版，无论当前运行的是正式版还是快照。
/// 快照迭代与首次引导到快照一律走显式指定版本升级，不进入自动发现链路。
fn resolve_update(tags: &[String], current: &str) -> (Option<String>, bool) {
    let cur_full = parse_version(current);
    let dev = cur_full.is_none();
    let latest = pick_best_stable(tags);
    let has_update = if dev {
        latest.is_some()
    } else {
        match (latest.as_deref().and_then(parse_version), cur_full) {
            (Some(l), Some(c)) => compare_full(&l, &c) > 0,
            _ => false,
        }
    };
    (latest, has_update)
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
    parse_version(&panel_version()).is_none()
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
    // 版本检查走「镜像与网络」配置的出网代理（系统管理可配）。
    let client = crate::image_registry::apply_proxy(
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(FETCH_TIMEOUT))
            .user_agent("zhiwei-panel-update-check"),
    );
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

/// 立即检查更新（并发去重）：查询 GHCR/Docker Hub tag，取最大**正式版** semver。
/// snapshot 等预发布 tag 永不进入检查更新 / 自动更新结果（当前跑快照时同样如此）。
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

    // 无论当前跑正式版还是快照，自动发现只认正式版；快照升级必须显式指定版本。
    let (latest_bare, has_update) = resolve_update(&tags, &current);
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
        assert_eq!(parse_version("v1.2.3").map(|(t, _)| t), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2.3").map(|(t, _)| t), Some((1, 2, 3)));
        assert_eq!(parse_version("latest"), None);
        assert_eq!(parse_version("1.2"), None);
        // prerelease 解析
        assert_eq!(parse_version("1.2.3-snapshot"), Some(((1, 2, 3), Some(0))));
        assert_eq!(parse_version("1.2.3-snapshot.2"), Some(((1, 2, 3), Some(2))));
        assert_eq!(parse_version("1.2.3-rc.1"), Some(((1, 2, 3), Some(1))));
        assert_eq!(parse_version("1.2.3.4"), None);
        // 全序比较：正式版 > 同 base prerelease；prerelease 按序号
        let snap0 = parse_version("1.2.0-snapshot").unwrap();
        let snap2 = parse_version("1.2.0-snapshot.2").unwrap();
        let rel = parse_version("1.2.0").unwrap();
        let old = parse_version("1.1.0").unwrap();
        assert!(compare_full(&rel, &snap0) > 0);
        assert!(compare_full(&snap2, &snap0) > 0);
        assert!(compare_full(&snap0, &rel) < 0);
        assert_eq!(compare_full(&rel, &rel), 0);
        assert!(compare_full(&rel, &old) > 0);
    }

    #[test]
    fn pick_best_stable_ignores_short_and_prerelease_tags() {
        let tags = vec![
            "latest".to_string(), "1.2.0".to_string(), "v1.10.0".to_string(),
            "1.9.9".to_string(), "x".to_string(), "2.0.0-snapshot".to_string(),
            "2.0.0-snapshot.9".to_string(), "1.11.0-rc.1".to_string(), "1.12.0-beta".to_string(),
        ];
        assert_eq!(pick_best_stable(&tags), Some("1.10.0".to_string()));
        assert_eq!(pick_best_stable(&[]), None);
        // 只有 snapshot 时无正式版可发现
        assert_eq!(pick_best_stable(&["1.2.0-snapshot".into(), "1.2.0-snapshot.3".into()]), None);
    }

    #[test]
    fn resolve_update_never_returns_snapshot() {
        let tags = vec![
            "1.1.0".to_string(), "1.2.0".to_string(), "1.3.0-snapshot".to_string(),
            "1.3.0-snapshot.7".to_string(), "latest".to_string(),
        ];
        // 正式版运行：只看到正式版 1.2.0
        assert_eq!(resolve_update(&tags, "1.1.0"), (Some("1.2.0".to_string()), true));
        assert_eq!(resolve_update(&tags, "1.2.0"), (Some("1.2.0".to_string()), false));
        // 快照运行：仓库里的 1.3.0-snapshot / .7 永不被发现；这里唯一更高的是正式版 1.2.0
        // （semver 下 1.2.0 > 1.2.0-snapshot），且自动更新仍被 auto_eligible 拦住，不会自动执行。
        assert_eq!(resolve_update(&tags, "1.2.0-snapshot"), (Some("1.2.0".to_string()), true));
        assert_eq!(resolve_update(&tags, "1.2.0-snapshot.3"), (Some("1.2.0".to_string()), true));
        // 更高的正式版发布后，快照运行也只看到正式版，snapshot 仍不可见
        let tags2 = vec!["1.2.0-snapshot".into(), "1.3.0".into(), "1.4.0-snapshot.2".into()];
        assert_eq!(resolve_update(&tags2, "1.2.0-snapshot"), (Some("1.3.0".to_string()), true));
        // 只有 snapshot 的仓库，快照运行不会报告任何更新
        assert_eq!(
            resolve_update(&["1.2.0-snapshot".into(), "1.2.0-snapshot.9".into()], "1.2.0-snapshot"),
            (None, false),
        );
        // dev 构建同样只认正式版
        assert_eq!(resolve_update(&tags, "dev"), (Some("1.2.0".to_string()), true));
        // 仓库只有快照时，dev 也不报告有更新
        assert_eq!(
            resolve_update(&["1.2.0-snapshot".into()], "dev"),
            (None, false),
        );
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
