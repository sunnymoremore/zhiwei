//! 应用本体（第三方客户端）官方版本更新检查与提醒（v1.4.0）。
//!
//! 与「面板版本」(release.rs)、「应用镜像 / guest 版本」(docker_image.rs) 完全独立：
//! 本模块只查 WorkBuddy / QQ / Thunderbird / 微信官网最新清单，与已安装版本比对，
//! 结果缓存到 <PANEL_DATA>/app-updates.json，随 /api/apps 下发 appUpdate 字段供前端提醒。
//!
//! best-effort：外网失败静默降级、绝不报错；只检查运行中且已安装的应用，
//! 不唤醒休眠应用、不启动停用应用。
use crate::{apps::AppRecord, state::AppState};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{OnceLock, RwLock},
    time::Duration,
};

/// 后台检查周期：6 小时。启动后 20s 首检，避免拖慢面板启动。
const CHECK_INTERVAL_SECS: u64 = 6 * 3600;
const FIRST_CHECK_DELAY_SECS: u64 = 20;
const HTTP_TIMEOUT_SECS: u64 = 10;
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/154.0.0.0 Safari/537.36";

/// 下发到前端的单应用更新提醒（仅 available=true 时下发）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppUpdateInfo {
    pub current: String,
    pub latest: String,
    pub available: bool,
    pub checked_at: u64,
    #[serde(default)]
    pub note: String,
}

#[derive(Default, Serialize, Deserialize)]
struct UpdateFile {
    #[serde(default)]
    updates: HashMap<String, AppUpdateInfo>,
    /// 微信固定 deb 链接无版本清单，用 Last-Modified 作基线（首次仅记录，不提醒）。
    #[serde(default)]
    wechat_baseline: HashMap<String, String>,
}

fn state_file() -> std::path::PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".to_string());
    std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("/data"))
        .join("app-updates.json")
}

fn cache() -> &'static RwLock<UpdateFile> {
    static M: OnceLock<RwLock<UpdateFile>> = OnceLock::new();
    M.get_or_init(|| {
        let loaded = std::fs::read_to_string(state_file())
            .ok()
            .and_then(|s| serde_json::from_str::<UpdateFile>(&s).ok())
            .unwrap_or_default();
        RwLock::new(loaded)
    })
}

fn persist(f: &UpdateFile) {
    let json = serde_json::to_string_pretty(f).unwrap_or_default();
    let path = state_file();
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// 查询某应用的更新提醒（仅 available=true 时返回 Some）。
pub fn get(inst_id: &str) -> Option<AppUpdateInfo> {
    cache().read().ok()?.updates.get(inst_id).filter(|u| u.available).cloned()
}

/// 当前有可用更新的应用数量（供汇总/日志）。
pub fn available_count() -> usize {
    cache().read().map(|f| f.updates.values().filter(|u| u.available).count()).unwrap_or(0)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// 把版本字符串解析成前导数字段数组（容忍 v 前缀、Debian epoch `1:`、后缀字母如 `162.0a1`）。
/// 无法解析时返回 None（宁可不提醒，也不误报）。
pub fn parse_nums(raw: &str) -> Option<Vec<u32>> {
    let t = raw.trim().trim_start_matches('v');
    let t = match t.split_once(':') {
        Some((epoch, rest)) if epoch.bytes().all(|b| b.is_ascii_digit()) && !epoch.is_empty() => rest,
        _ => t,
    };
    let mut out = Vec::new();
    for seg in t.split('.') {
        let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        out.push(digits.parse::<u32>().ok()?);
    }
    if out.is_empty() { None } else { Some(out) }
}

/// 官网版本是否比本地版本新。
/// 只比较双方共有段数，且共有段全相同时一律视为「无新版本」：
/// 例如 WorkBuddy 官方清单 `5.11.8.45417984` vs 本地 deb 版本 `5.11.8` 属同一版本，不误报。
pub fn version_newer(latest: &str, current: &str) -> Option<bool> {
    let a = parse_nums(latest)?;
    let b = parse_nums(current)?;
    let n = a.len().min(b.len());
    for i in 0..n {
        if a[i] != b[i] {
            return Some(a[i] > b[i]);
        }
    }
    Some(false)
}

/// 从 JSON / JS 文本里取 `"key":"value"` 的第一处字符串值（QQ linuxConfig.js、WorkBuddy 清单同格式）。
fn extract_json_string(body: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    let i = body.find(&needle)? + needle.len();
    let rest = body[i..].trim_start();
    let s = rest.strip_prefix('"')?;
    let end = s.find('"')?;
    Some(s[..end].to_string())
}

fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .user_agent(UA)
        .build()
        .ok()
}

async fn fetch_text(c: &reqwest::Client, url: &str) -> Option<String> {
    c.get(url).send().await.ok()?.error_for_status().ok()?.text().await.ok()
}

/// 按应用类型查官网最新版本；返回 (latest_version, note)。
/// 微信无独立版本清单，用 HEAD 响应的 Last-Modified 变化判定，返回空 version + 专门 note。
async fn latest_upstream(kind: &str, c: &reqwest::Client) -> Option<(String, String)> {
    let arm = cfg!(target_arch = "aarch64");
    match kind {
        "workbuddy" => {
            let platform = if arm { "workbuddy-linux-arm64-deb" } else { "workbuddy-linux-x64-deb" };
            let url = format!("https://copilot.tencent.com/v2/update?platform={platform}");
            let body = fetch_text(c, &url).await?;
            let ver = extract_json_string(&body, "version")
                .or_else(|| extract_json_string(&body, "productVersion"))?;
            Some((ver, String::new()))
        }
        "qq" => {
            let url = "https://cdn-go.cn/qq-web/im.qq.com_new/latest/rainbow/linuxConfig.js";
            let body = fetch_text(c, url).await?;
            let ver = extract_json_string(&body, "version")?;
            Some((ver, String::new()))
        }
        "thunderbird" => {
            let url = "https://product-details.mozilla.org/1.0/thunderbird_versions.json";
            let body = fetch_text(c, url).await?;
            let ver = extract_json_string(&body, "LATEST_THUNDERBIRD_VERSION")?;
            Some((ver, String::new()))
        }
        "wechat" => {
            let deb = if arm { "WeChatLinux_arm64.deb" } else { "WeChatLinux_x86_64.deb" };
            let url = format!("https://dldir1v6.qq.com/weixin/Universal/Linux/{deb}");
            let resp = c.head(&url).send().await.ok()?.error_for_status().ok()?;
            let lm = resp.headers().get(reqwest::header::LAST_MODIFIED)?.to_str().ok()?.to_string();
            Some((lm, "微信官方安装包有更新，可点「更新微信」重新安装".into()))
        }
        _ => None,
    }
}

/// 单应用检查并更新缓存，返回是否「新发现」可用更新（用于写日志）。
async fn check_one(inst: &AppRecord, c: &reqwest::Client, was_available: bool) -> Option<bool> {
    let current = crate::app_status::app_status(inst).await;
    let installed = current.get("installed").and_then(|v| v.as_bool()) == Some(true);
    let cur = current.get("version").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if !installed || cur.is_empty() {
        return None;
    }
    let kind = inst.kind();
    let (upstream, note) = latest_upstream(kind, c).await?;
    let (available, latest) = if kind == "wechat" {
        // 微信：首次只记基线不提醒；后续 Last-Modified 与基线不同即提醒。
        let mut f = cache().write().ok()?;
        let prev = f.wechat_baseline.get(&inst.id).cloned();
        let changed = prev.as_deref().map(|p| p != upstream).unwrap_or(false);
        f.wechat_baseline.insert(inst.id.clone(), upstream.clone());
        (changed, if changed { "官方安装包已更新".to_string() } else { cur.clone() })
    } else {
        let newer = version_newer(&upstream, &cur)?;
        (newer, upstream)
    };
    let info = AppUpdateInfo { current: cur, latest, available, checked_at: now_secs(), note };
    let mut f = cache().write().ok()?;
    if available {
        f.updates.insert(inst.id.clone(), info);
    } else {
        f.updates.remove(&inst.id);
    }
    persist(&f);
    Some(available && !was_available)
}

/// 全量检查一次（运行中且已安装的应用；休眠/停用跳过）。
pub async fn check_all(s: &AppState) -> (usize, usize) {
    let Some(c) = client() else { return (0, 0) };
    let apps = s.apps.list();
    let mut tasks = Vec::new();
    for inst in apps {
        let kind = inst.kind().to_string();
        if !matches!(kind.as_str(), "workbuddy" | "qq" | "thunderbird" | "wechat") {
            continue;
        }
        // 不唤醒休眠应用、不碰停用/未运行容器
        if crate::docker_shared::instance_runtime(&inst.container_name).await != "running" {
            continue;
        }
        let was_available = get(&inst.id).is_some();
        let c = c.clone();
        tasks.push(async move {
            let newly = check_one(&inst, &c, was_available).await;
            if newly == Some(true) {
                crate::journal::append_panel(
                    "INFO",
                    &format!("[app-updates] 应用「{}」({kind}) 有新版本可用", inst.name),
                );
            }
            newly.is_some()
        });
    }
    let results = futures_util::future::join_all(tasks).await;
    let checked = results.iter().filter(|x| **x).count();
    (checked, available_count())
}

/// 启动后台版本检查器（启动 20s 后首检，之后每 6 小时）。
pub fn start(state: std::sync::Arc<AppState>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(FIRST_CHECK_DELAY_SECS)).await;
        loop {
            check_all(&state).await;
            tokio::time::sleep(Duration::from_secs(CHECK_INTERVAL_SECS)).await;
        }
    });
}

/// 管理员手动触发检查的响应体（供「立即检查」按钮）。
pub async fn check_now(s: &AppState) -> Value {
    let (checked, available) = check_all(s).await;
    json!({ "ok": true, "checked": checked, "available": available })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_compare_avoids_build_suffix_false_positive() {
        // WorkBuddy 官网 4 段 build 号 vs 本地 deb 3 段版本：同一版本，不误报
        assert_eq!(version_newer("5.11.8.45417984", "5.11.8"), Some(false));
        assert_eq!(version_newer("5.11.9.1", "5.11.8"), Some(true));
        assert_eq!(version_newer("5.10.9.1", "5.11.8"), Some(false));
        assert_eq!(version_newer("3.2.36", "3.2.36"), Some(false));
        assert_eq!(version_newer("3.2.37", "3.2.36"), Some(true));
        assert_eq!(version_newer("162.0", "162.0"), Some(false));
        assert_eq!(version_newer("162.1", "162.0"), Some(true));
        assert_eq!(version_newer("1:162.0", "162.0"), Some(false));
        assert_eq!(version_newer("162.0a1", "162.0"), Some(false));
        assert_eq!(version_newer("bad", "1.2.3"), None);
    }

    #[test]
    fn extract_json_string_reads_first_match() {
        let body = r#"{"version":"5.11.8.45417984","productVersion":"5.11.8.45417984"}"#;
        assert_eq!(extract_json_string(body, "version").as_deref(), Some("5.11.8.45417984"));
        assert_eq!(extract_json_string(body, "missing"), None);
    }
}
