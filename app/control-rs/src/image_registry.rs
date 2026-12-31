//! 镜像源与网络配置（系统管理「镜像与网络」）。
//!
//! 解决两类问题：
//! 1. 应用镜像拉取网络不稳定：Docker 守护进程执行 pull，面板无法对单次拉取挂代理，
//!    正解是「换镜像源前缀」——把 ghcr.io/sunnymoremore 换成国内可达的源（实测可用的免费公共
//!    同步副本）。配置持久化、保存即生效（内存覆盖 set_wechat_image），重启保留。
//! 2. 面板与微信应用镜像版本解耦：应用镜像 tag 不再跟随面板 ZW_VERSION，默认 `latest`，
//!    可在配置里显式指定（面板 1.2.1 只改面板时无需重发应用镜像，反之亦然）。
//!
//! 优先级：配置文件（管理界面保存）> 环境变量 ZW_WECHAT_IMAGE / ZW_WECHAT_TAG > 内置默认。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const MAX_LEN: usize = 200;
const DEFAULT_PREFIX: &str = "ghcr.io/sunnymoremore";
const WECHAT_REPO: &str = "zhiwei-wechat";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageConfig {
    /// 镜像源前缀（registry[/命名空间]），如 `ghcr.io/sunnymoremore` 或
    /// `ghcr.1ms.run/<ns>`（免费公共加速）。空 = 内置默认 GHCR 官方。
    #[serde(default, rename = "imagePrefix")]
    pub image_prefix: String,
    /// 应用镜像 tag（默认 latest；与面板版本独立）。
    #[serde(default, rename = "wechatTag")]
    pub wechat_tag: String,
    /// 面板出网代理（http://host:port）：仅用于面板自身的版本检查与 registry 探测。
    /// 应用镜像拉取由 Docker 守护进程执行，代理需配在 Docker 层（daemon.json / systemd）。
    #[serde(default, rename = "httpProxy")]
    pub http_proxy: String,
}

/// 配置文件路径（与 registry.json 同目录，随数据卷持久化）。
pub fn config_file() -> PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/data"))
        .join("image-registry.json")
}

pub fn load() -> ImageConfig {
    read_from(&config_file())
}

pub fn read_from(file: &std::path::Path) -> ImageConfig {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn validate_prefix(p: &str) -> Result<(), String> {
    if p.is_empty() {
        return Ok(());
    }
    if p.len() > MAX_LEN {
        return Err(format!("镜像源前缀长度不能超过 {MAX_LEN} 字符"));
    }
    if p.starts_with("http://") || p.starts_with("https://") {
        return Err("前缀不要带 http(s):// ，直接写 域名[/命名空间]".into());
    }
    if p.starts_with('/') || p.ends_with('/') {
        return Err("前缀不能以 / 开头或结尾".into());
    }
    if p.split('/').any(|s| s.is_empty()) {
        return Err("前缀不能包含连续或多余的 /".into());
    }
    if p.contains("..") || p.contains(' ') || p.contains('"') || p.contains('\'') {
        return Err("前缀包含非法字符".into());
    }
    Ok(())
}

/// 面板配套的应用镜像 tag：GitHub / 邮箱 / WorkBuddy 等 1.3.0 新类型依赖 guest 1.1.0 起的运行能力，
/// 全局应用镜像 tag 过旧（如 1.0.1）时按此 tag 为单应用自动灰度升级。
/// 发布正式版（panel 1.3.0 + guest 1.1.0）时同步把默认值改为正式版 tag。
pub fn bundled_guest_tag() -> String {
    std::env::var("ZW_BUNDLED_GUEST_TAG")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "1.1.0-snapshot".into())
}

pub fn validate_tag(t: &str) -> Result<(), String> {
    if t.is_empty() {
        return Ok(());
    }
    if t.len() > 128 || !t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-') {
        return Err("应用镜像 tag 只允许字母数字与 . _ -".into());
    }
    Ok(())
}

fn validate_proxy(p: &str) -> Result<(), String> {
    if p.is_empty() {
        return Ok(());
    }
    if !p.starts_with("http://") && !p.starts_with("https://") {
        return Err("代理必须以 http:// 或 https:// 开头".into());
    }
    if p.len() > MAX_LEN || p.contains(' ') {
        return Err("代理地址无效".into());
    }
    Ok(())
}

pub fn save(cfg: &ImageConfig) -> Result<(), String> {
    write_to(&config_file(), cfg)
}

/// 校验 + 原子落盘（测试可直接指定路径，不依赖 PANEL_DATA 环境变量）。
pub fn write_to(file: &std::path::Path, cfg: &ImageConfig) -> Result<(), String> {
    let prefix = cfg.image_prefix.trim().trim_matches('/').to_string();
    validate_prefix(&prefix)?;
    let tag = cfg.wechat_tag.trim().to_string();
    validate_tag(&tag)?;
    let proxy = cfg.http_proxy.trim().to_string();
    validate_proxy(&proxy)?;
    let norm = ImageConfig {
        image_prefix: prefix,
        wechat_tag: tag,
        http_proxy: proxy,
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec_pretty(&norm).map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(())
}

fn configured_tag(cfg: &ImageConfig) -> String {
    if !cfg.wechat_tag.trim().is_empty() {
        return cfg.wechat_tag.trim().to_string();
    }
    if let Ok(t) = std::env::var("ZW_WECHAT_TAG") {
        let t = t.trim().trim_start_matches('v').to_string();
        if !t.is_empty() {
            return t;
        }
    }
    "latest".into()
}

/// 计算当前生效的应用镜像引用（不落运行时缓存，供展示与探测）。
pub fn effective_wechat_image() -> String {
    let cfg = load();
    let prefix = cfg.image_prefix.trim().trim_matches('/').to_string();
    let tag = configured_tag(&cfg);
    if !prefix.is_empty() {
        return format!("{prefix}/{WECHAT_REPO}:{tag}");
    }
    // 配置未设置：回落环境变量（部署模板兼容），最后是内置默认。
    if let Ok(raw) = std::env::var("ZW_WECHAT_IMAGE") {
        let raw = raw.trim().to_string();
        if !raw.is_empty() {
            return raw;
        }
    }
    format!("{DEFAULT_PREFIX}/{WECHAT_REPO}:{tag}")
}

/// 保存后立即把生效镜像写入运行时缓存（对齐 shared.setWechatImage）。
pub fn apply_to_runtime() {
    crate::docker_shared::set_wechat_image(effective_wechat_image());
    // tag / 镜像源切换后，旧引用的「远程有新版本」与「最新镜像 id」结论必须立即失效，
    // 否则更新横幅会按旧 tag 的判定继续挂 30 分钟（远程缓存 TTL）。
    crate::docker_image::invalidate_remote_image_cache();
    crate::docker_image::invalidate_latest_image_id_cache();
}

/// 面板出网代理（版本检查 / registry 探测用）：配置优先，空则不显式设置
/// （reqwest 默认继承进程 HTTPS_PROXY 环境变量）。
pub fn proxy_url() -> Option<String> {
    let p = load().http_proxy.trim().to_string();
    if p.is_empty() { None } else { Some(p) }
}

/// 给 reqwest 构建器挂上配置的代理并构建 Client（统一出口，调用方各自保留超时等设置）。
pub fn apply_proxy(b: reqwest::ClientBuilder) -> reqwest::Client {
    let b = if let Some(p) = proxy_url() {
        if let Ok(px) = reqwest::Proxy::all(&p) { b.proxy(px) } else { b }
    } else {
        b
    };
    b.build().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_fields() {
        assert!(validate_prefix("ghcr.io/sunnymoremore").is_ok());
        assert!(validate_prefix("registry.cn-hangzhou.aliyuncs.com/sunnymoremore").is_ok());
        assert!(validate_prefix("").is_ok());
        assert!(validate_prefix("https://ghcr.io").is_err());
        assert!(validate_prefix("/ghcr.io").is_err());
        assert!(validate_prefix("ghcr.io/").is_err());
        assert!(validate_prefix("a//b").is_err());
        assert!(validate_prefix("a ..b").is_err());
        assert!(validate_tag("").is_ok());
        assert!(validate_tag("1.2.0").is_ok());
        assert!(validate_tag("latest").is_ok());
        assert!(validate_tag("bad tag").is_err());
        assert!(validate_proxy("").is_ok());
        assert!(validate_proxy("http://127.0.0.1:7890").is_ok());
        assert!(validate_proxy("127.0.0.1:7890").is_err());
    }

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("zw-imgcfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("image-registry.json");
        let cfg = ImageConfig {
            image_prefix: "registry.cn-hangzhou.aliyuncs.com/zwtest".into(),
            wechat_tag: "1.2.0".into(),
            http_proxy: "http://127.0.0.1:7890".into(),
        };
        write_to(&file, &cfg).unwrap();
        let back = read_from(&file);
        assert_eq!(back, cfg);
        std::fs::remove_dir_all(&dir).ok();
    }
}
