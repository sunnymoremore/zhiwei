//! 外部文件打开配置（系统管理 → 运维 → 文件打开方式）：
//! - 深链模板按扩展名无关的占位符渲染，Office 等面板内不直接编辑的文件可一键跳到外部编辑器；
//! - 已实测探明的飞牛 fnOS 深链（SPA 从 location.search / hash ?参数 唤起）：
//!   · 万能编辑器：`http://<NAS>:5666/app/all.editor/index.cgi?path=<URL编码的绝对路径>`
//!     （index.cgi 直接输出 dist/index.html，SPA 用 URLSearchParams 读取 path 打开对应文件，
//!      文本/代码/md/html/pdf 及 doc/docx/xls/xlsx/ppt/pptx 均可预览+编辑）；
//!   · 系统文件管理：`http://<NAS>:5666/#/trim.file-manager?path=<URL编码的绝对路径>`
//!     （桌面 SPA 启动时解析 hash 中 `?` 后参数调用 openApp，应用名 trim.file-manager）；
//! - Mac/Windows 无 NAS 网页会话时走 SMB：`smb://<host>/<rel>`（Finder）与 `file://<host>/<rel>`（资源管理器）；
//! - 存储为数据目录下 file-open-config.json（与 panel-upgrade-state.json 同模式），
//!   旧环境变量 ZW_HOST_FILEAPP_URL 仍作为 web 深链的兜底，配置面板里的设置优先。
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_TEMPLATE_LEN: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileOpenConfig {
    /// 网页深链模板（{path}/{rel}/{name} 占位符，http/https 自动 URL 编码）
    #[serde(default, rename = "webTemplate")]
    pub web_template: String,
    /// Mac SMB 模板（smb://…/{rel}，Finder 打开后可直接编辑共享目录内文件）
    #[serde(default, rename = "smbTemplate")]
    pub smb_template: String,
    /// Windows 模板（file://…/{rel}，资源管理器 UNC 路径）
    #[serde(default, rename = "fileTemplate")]
    pub file_template: String,
}

/// 配置文件路径（与 registry.json 同目录，随数据卷持久化）。
pub fn config_file() -> PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    std::path::Path::new(&panel_data)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/data"))
        .join("file-open-config.json")
}

pub fn load() -> FileOpenConfig {
    read_from(&config_file())
}

pub fn read_from(file: &Path) -> FileOpenConfig {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save(cfg: &FileOpenConfig) -> Result<(), String> {
    for (label, tpl) in [
        ("网页深链", &cfg.web_template),
        ("Mac SMB", &cfg.smb_template),
        ("Windows", &cfg.file_template),
    ] {
        validate_template(tpl).map_err(|e| format!("{label}模板：{e}"))?;
    }
    let file = config_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(())
}

fn validate_template(tpl: &str) -> Result<(), String> {
    let t = tpl.trim();
    if t.is_empty() {
        return Ok(());
    }
    if t.len() > MAX_TEMPLATE_LEN {
        return Err(format!("长度不能超过 {MAX_TEMPLATE_LEN} 字符"));
    }
    let ok = ["http://", "https://", "smb://", "file://"].iter().any(|p| t.starts_with(p));
    if !ok {
        return Err("必须以 http:// https:// smb:// 或 file:// 开头".into());
    }
    if t.contains("..") {
        return Err("不能包含 ..".into());
    }
    Ok(())
}

/// 占位符渲染：{path}=绝对路径（含前导 /）、{rel}=去前导 / 的路径、{name}=文件名。
/// http/https 模板对三个值做 URL 编码（fnOS SPA 用 URLSearchParams 读取，必须编码）；
/// smb/file 模板保持原样（操作系统协议处理器按原路径处理）。
pub fn resolve(template: &str, path: &str, name: &str) -> Option<String> {
    let t = template.trim();
    if t.is_empty() || !t.contains('{') {
        return None;
    }
    let encode = t.starts_with("http://") || t.starts_with("https://");
    let (path, rel, name) = if encode {
        (
            uri_encode_component(path),
            uri_encode_component(path.trim_start_matches('/')),
            uri_encode_component(name),
        )
    } else {
        (path.to_string(), path.trim_start_matches('/').to_string(), name.to_string())
    };
    let out = t
        .replace("{path}", &path)
        .replace("{rel}", &rel)
        .replace("{name}", &name);
    (!out.is_empty()).then_some(out)
}

/// 与前端 encodeURIComponent 一致的编码（保留 - _ . ! ~ * ' ( )）。
fn uri_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{b:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_encodes_web_placeholders() {
        let t = "http://nas:5666/app/all.editor/index.cgi?path={path}";
        let r = resolve(t, "/vol3/1000/app/桌面/我的 文件.docx", "我的 文件.docx").unwrap();
        assert_eq!(r, "http://nas:5666/app/all.editor/index.cgi?path=%2Fvol3%2F1000%2Fapp%2F%E6%A1%8C%E9%9D%A2%2F%E6%88%91%E7%9A%84%20%E6%96%87%E4%BB%B6.docx");
    }

    #[test]
    fn resolve_smb_keeps_raw_path() {
        let t = "smb://192.168.31.160/{rel}";
        let r = resolve(t, "/vol3/1000/app/桌面/a b.docx", "a b.docx").unwrap();
        assert_eq!(r, "smb://192.168.31.160/vol3/1000/app/桌面/a b.docx");
    }

    #[test]
    fn resolve_file_unc_and_name() {
        let t = "file://nas/{rel}";
        assert_eq!(resolve(t, "/vol1/x/y.txt", "y.txt").unwrap(), "file://nas/vol1/x/y.txt");
        let t2 = "http://nas:5666/#/trim.file-manager?path={path}&n={name}";
        assert_eq!(
            resolve(t2, "/vol1/x/y.txt", "y.txt").unwrap(),
            "http://nas:5666/#/trim.file-manager?path=%2Fvol1%2Fx%2Fy.txt&n=y.txt"
        );
    }

    #[test]
    fn resolve_empty_or_placeholderless_is_none() {
        assert!(resolve("", "/a/b", "b").is_none());
        assert!(resolve("http://nas:5666/", "/a/b", "b").is_none());
    }

    #[test]
    fn validate_rejects_bad_scheme_and_dotdot() {
        assert!(validate_template("").is_ok());
        assert!(validate_template("http://nas/{rel}").is_ok());
        assert!(validate_template("smb://host/{rel}").is_ok());
        assert!(validate_template("file://host/{rel}").is_ok());
        assert!(validate_template("javascript:alert(1)").is_err());
        assert!(validate_template("http://nas/../../etc").is_err());
        assert!(validate_template(&"x".repeat(501)).is_err());
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("zw-file-open-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 临时替换 PANEL_DATA 指向测试目录（单测自隔离，不影响其它测试）
        let saved = std::env::var("PANEL_DATA").ok();
        std::env::set_var("PANEL_DATA", dir.join("registry.json"));
        let cfg = FileOpenConfig {
            web_template: "http://nas:5666/app/all.editor/index.cgi?path={path}".into(),
            smb_template: "smb://nas/{rel}".into(),
            file_template: String::new(),
        };
        save(&cfg).unwrap();
        assert_eq!(read_from(&config_file()), cfg);
        // 拒绝非法模板
        assert!(save(&FileOpenConfig { web_template: "javascript:x".into(), ..Default::default() }).is_err());
        match saved {
            Some(v) => std::env::set_var("PANEL_DATA", v),
            None => std::env::remove_var("PANEL_DATA"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
