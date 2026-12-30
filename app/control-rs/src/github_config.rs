//! GitHub 应用 per-instance 配置（ghforward P1 出口 + P2 账号密码 + 2FA TOTP）。
//!
//! 存储沿用 registry.json 的 `settings.githubProxy[id]` / `settings.githubAccounts[id]`：
//! 与 feedback.rs 的反馈 token 分域，继承同一套原子写（tmp → fsync → rename，0600）与
//! SQLite 主存镜像；对外 GET 一律脱敏，写操作时空字符串代表「不改该密钥」，防误清空与明文回填。
//!
//! 安全红线：出口默认只绑容器回环、final=direct、域名清单分流；账号密码与可选 TOTP 密钥只以 0600
//! 权限落盘，不进环境变量、不进日志、不进接口响应（连掩码都不回传），不生成含明文密码的命令或剪贴板内容。
use crate::error::{ApiError, ApiResult};
use crate::registry::SharedRegistry;
use serde_json::{json, Value};

/// 默认走出口的域名清单（对齐 guest/zw-github-proxy-gen.sh）。
pub const DEFAULT_DOMAINS: &[&str] = &[
    "github.com",
    "githubusercontent.com",
    "githubassets.com",
    "githubusercontent.net",
    "ghcr.io",
    "gist.github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    "api.github.com",
    "cap.github.com",
    "npm.pkg.github.com",
    "desktop.githubusercontent.com",
    "copilot-proxy.githubusercontent.com",
    "alive.github.com",
];

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn as_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(|x| x.as_str())
}

fn as_bool(v: Option<&Value>, default: bool) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        _ => default,
    }
}

fn sanitize_domain_list(v: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(arr)) = v else {
        return DEFAULT_DOMAINS.iter().map(|s| (*s).to_string()).collect();
    };
    let mut out = Vec::new();
    for x in arr {
        let Some(s) = x.as_str() else { continue };
        let d = s.trim().to_ascii_lowercase();
        if d.is_empty() || d.len() > 253 || d.chars().any(|c| !c.is_ascii_alphanumeric() && c != '.' && c != '-') {
            continue;
        }
        if !out.contains(&d) {
            out.push(d);
        }
        if out.len() >= 100 {
            break;
        }
    }
    out
}

fn sanitize_upstream(s: &str) -> ApiResult<String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    let (host, port) = s.rsplit_once(':').ok_or_else(|| ApiError::BadRequest("上游地址格式应为 host:port".into()))?;
    if host.is_empty() || host.len() > 253 || host.chars().any(|c| !c.is_ascii_alphanumeric() && c != '.' && c != '-' && c != '_') {
        return Err(ApiError::BadRequest("上游主机地址不合法".into()));
    }
    let port: u16 = port.parse().map_err(|_| ApiError::BadRequest("上游端口不合法".into()))?;
    if port == 0 {
        return Err(ApiError::BadRequest("上游端口不合法".into()));
    }
    Ok(format!("{host}:{port}"))
}

fn sanitize_proxy(raw: &Value) -> ApiResult<Value> {
    let enabled = as_bool(raw.get("enabled"), false);
    let upstream = sanitize_upstream(as_str(raw.get("upstream")).unwrap_or(""))?;
    let port = as_str(raw.get("port"))
        .unwrap_or("7890")
        .parse::<u16>()
        .unwrap_or(7890)
        .max(1024);
    let upstream_kind = match as_str(raw.get("upstreamKind")) {
        Some("http") => "http",
        _ => "socks5",
    };
    Ok(json!({
        "enabled": enabled,
        "upstream": if upstream.is_empty() { "192.168.31.150:7893".to_string() } else { upstream },
        "upstreamKind": upstream_kind,
        "port": port,
        "domains": sanitize_domain_list(raw.get("domains")),
        "updatedAt": as_str(raw.get("updatedAt")).unwrap_or("").to_string(),
    }))
}

/// 兼容旧版账号记录：优先 username，回退旧 login / label。
fn account_username(a: &Value) -> String {
    ["username", "login", "label"]
        .iter()
        .find_map(|k| as_str(a.get(*k)).map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("")
        .chars()
        .take(128)
        .collect()
}

/// 清理 GitHub 真实用户名（登录后经 meta[user-login] 绑定）；空=未绑定。
/// GitHub 用户名规则：1~39 位字母/数字/单连字符，首尾不可为连字符，不可连续连字符。
fn sanitize_github_user(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.len() > 39
        || !s.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-'))
        || s.starts_with('-')
        || s.ends_with('-')
        || s.contains("--")
    {
        return None;
    }
    Some(s.to_ascii_lowercase())
}

/// 规范化 Base32（Google Authenticator 设置密钥）：去空格与连字符、转大写，校验字符集与长度。
fn sanitize_totp_secret(raw: &str) -> ApiResult<String> {
    let s: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .collect::<String>()
        .to_ascii_uppercase();
    if s.len() < 16 || s.len() > 64 || !s.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7')) {
        return Err(ApiError::BadRequest("2FA 密钥格式不正确（应为 16~64 位 Base32 字符）".into()));
    }
    Ok(s)
}

/// RFC 6238 TOTP（SHA1 / 6 位 / 30 秒，与 GitHub 官方 Authenticator 参数一致）。
/// 仅后端在自动登录时计算一次性验证码，绝不回传密钥或验证码给前端持久化。
pub fn totp_code(secret: &str, now_secs: i64) -> Option<String> {
    let clean: String = secret
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-' && *c != '=')
        .collect::<String>()
        .to_ascii_uppercase();
    if clean.len() < 16 || clean.len() > 64 || !clean.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7')) {
        return None;
    }
    let mut key = Vec::with_capacity(clean.len() * 5 / 8);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for b in clean.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'2'..=b'7' => b - b'2' + 26,
            _ => return None,
        };
        acc = (acc << 5) | v as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            key.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    if key.is_empty() {
        return None;
    }
    let counter = (now_secs.div_euclid(30)).to_be_bytes();
    let hmac_key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &key);
    let tag = ring::hmac::sign(&hmac_key, &counter);
    let b = tag.as_ref();
    let offset = (b[b.len() - 1] & 0x0F) as usize;
    let bin = ((b[offset] & 0x7F) as u32) << 24
        | (b[offset + 1] as u32) << 16
        | (b[offset + 2] as u32) << 8
        | b[offset + 3] as u32;
    Some(format!("{:06}", bin % 1_000_000))
}

/// 同应用账号列表去重（历史重复记录自动合并）：同账号名（忽略大小写/首尾空格）只保留最早一条，
/// 若其后重复条目补了密码/TOTP/绑定而保留条缺失则补齐。读取时生效，无需迁移脚本。
fn dedup_accounts(list: Vec<Value>) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    for a in list {
        let key = as_str(a.get("username")).unwrap_or("").trim().to_ascii_lowercase();
        if key.is_empty() {
            kept.push(a);
            continue;
        }
        if let Some(first) = kept.iter_mut().find(|k| {
            as_str(k.get("username")).unwrap_or("").trim().to_ascii_lowercase() == key
        }) {
            // 补齐字段：保留条缺失而重复条有的值
            for field in ["password", "totpSecret", "githubUser", "note"] {
                let cur_empty = as_str(first.get(field)).unwrap_or("").is_empty();
                let dup_val = as_str(a.get(field)).unwrap_or("");
                if cur_empty && !dup_val.is_empty() {
                    first[field] = json!(dup_val);
                }
            }
            let dup_updated = as_str(a.get("updatedAt")).unwrap_or("");
            let first_updated = as_str(first.get("updatedAt")).unwrap_or("");
            if dup_updated > first_updated {
                first["updatedAt"] = json!(dup_updated);
            }
        } else {
            kept.push(a);
        }
    }
    kept
}

/// 最小账号字段：账号（username）+ 密码（password）+ 备注（note）+ 可选 2FA 密钥（totpSecret）。
/// 密码与 TOTP 密钥均不 trim（首尾空格可能是密码本身）；空字符串 = 保留原值，clearPassword / clearTotp = 显式清空。
fn sanitize_account(raw: &Value, existing: Option<&Value>) -> ApiResult<Value> {
    let base = existing.cloned().unwrap_or_else(|| json!({}));
    let text = |k: &str, max: usize| -> String {
        as_str(raw.get(k))
            .or_else(|| as_str(base.get(k)))
            .unwrap_or("")
            .trim()
            .chars()
            .take(max)
            .collect()
    };
    let username = text("username", 128);
    if username.is_empty() {
        return Err(ApiError::BadRequest("请填写账号".into()));
    }
    let note = text("note", 300);
    // githubUser：登录后从 GitHub 页面真实用户名绑定；仅接受合法用户名，非法值视为未绑定（不覆盖既有绑定）。
    let github_user = match as_str(raw.get("githubUser")) {
        Some(v) => sanitize_github_user(v).unwrap_or_else(|| as_str(base.get("githubUser")).unwrap_or("").to_string()),
        None => as_str(base.get("githubUser")).unwrap_or("").to_string(),
    };
    let password = if raw.get("clearPassword").and_then(|v| v.as_bool()).unwrap_or(false) {
        String::new()
    } else {
        match raw.get("password").and_then(|v| v.as_str()) {
            Some(p) if !p.is_empty() => {
                if p.chars().count() > 1024 {
                    return Err(ApiError::BadRequest("密码过长（最多 1024 字符）".into()));
                }
                if p.contains('\0') {
                    return Err(ApiError::BadRequest("密码包含非法字符".into()));
                }
                p.to_string()
            }
            _ => {
                let old = as_str(base.get("password")).unwrap_or("").to_string();
                if old.is_empty() {
                    // 兼容旧版 pat 字段：首次编辑时用户若未重填密码，不搬运旧 PAT 到密码字段。
                    String::new()
                } else {
                    old
                }
            }
        }
    };
    let totp_secret = if raw.get("clearTotp").and_then(|v| v.as_bool()).unwrap_or(false) {
        String::new()
    } else {
        match raw.get("totpSecret").and_then(|v| v.as_str()) {
            Some(s) if !s.is_empty() => sanitize_totp_secret(s)?,
            _ => as_str(base.get("totpSecret")).unwrap_or("").to_string(),
        }
    };
    // 更新时 id 不可变，沿用既有记录；仅新建时生成。
    let id = match existing.and_then(|e| as_str(e.get("id"))) {
        Some(old) => old.to_string(),
        None => as_str(raw.get("id"))
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect::<String>())
            .unwrap_or_else(|| {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                format!("acc{stamp}{}", &uuid::Uuid::new_v4().simple().to_string()[..6])
            }),
    };
    Ok(json!({
        "id": id,
        "username": username,
        "githubUser": github_user,
        "password": password,
        "totpSecret": totp_secret,
        "note": note,
        "updatedAt": now_iso(),
    }))
}

/// 对外脱敏：只构造白名单字段，绝不回传密码、TOTP 密钥或任何掩码，也顺带清掉旧版 PAT/SSH 字段。
fn public_account(a: &Value) -> Value {
    json!({
        "id": as_str(a.get("id")).unwrap_or(""),
        "username": account_username(a),
        "githubUser": as_str(a.get("githubUser")).unwrap_or(""),
        "note": as_str(a.get("note")).unwrap_or(""),
        "passwordSet": !as_str(a.get("password")).unwrap_or("").is_empty(),
        "totpSet": !as_str(a.get("totpSecret")).unwrap_or("").is_empty(),
        "updatedAt": as_str(a.get("updatedAt")).unwrap_or(""),
    })
}

pub struct GithubConfig {
    registry: SharedRegistry,
}

impl GithubConfig {
    pub fn new(registry: SharedRegistry) -> Self {
        Self { registry }
    }

    fn section(&self, key: &str) -> Value {
        self.registry.get("settings").unwrap_or_else(|| json!({}))
            .get(key).and_then(|v| v.as_object())
            .map(|o| Value::Object(o.clone()))
            .unwrap_or_else(|| json!({}))
    }

    fn save_section(&self, key: &str, value: Value) -> ApiResult<()> {
        let mut settings = self.registry.get("settings").unwrap_or_else(|| json!({}));
        if !settings.is_object() {
            settings = json!({});
        }
        settings.as_object_mut().unwrap().insert(key.into(), value);
        self.registry.set_and_persist("settings", settings)
    }

    // ---------- P1：出口代理 ----------
    /// 未配置过的 GitHub 应用默认开启出口（上游默认 192.168.31.150:7893），
    /// 避免新建应用因直连 github.com 不通而出现「点登录没反应」；用户可在应用设置里显式关闭。
    pub fn proxy_get(&self, id: &str) -> Value {
        let raw = self.section("githubProxy");
        let v = raw.get(id).cloned().unwrap_or_else(|| json!({"enabled": true}));
        sanitize_proxy(&v).unwrap_or_else(|_| json!({
            "enabled": true, "upstream": "192.168.31.150:7893", "upstreamKind": "socks5",
            "port": 7890, "domains": DEFAULT_DOMAINS, "updatedAt": ""
        }))
    }

    pub fn proxy_public(&self, id: &str) -> Value {
        let mut v = self.proxy_get(id);
        if let Some(o) = v.as_object_mut() {
            o.insert("updatedAt".into(), json!(as_str(o.get("updatedAt")).unwrap_or("")));
        }
        v
    }

    /// 部分补丁合并（保留未提交字段；enabled=false 时仍保留上游与域名，方便重新开启）。
    pub fn proxy_save(&self, id: &str, patch: &Value) -> ApiResult<Value> {
        let existing = self.proxy_get(id);
        let mut merged = existing.as_object().cloned().unwrap_or_default();
        for (k, v) in patch.as_object().cloned().unwrap_or_default() {
            if k == "updatedAt" {
                continue;
            }
            merged.insert(k, v);
        }
        merged.insert("updatedAt".into(), json!(now_iso()));
        let clean = sanitize_proxy(&Value::Object(merged))?;
        let mut section = self.section("githubProxy");
        section.as_object_mut().unwrap().insert(id.into(), clean.clone());
        self.save_section("githubProxy", section)?;
        Ok(self.proxy_public(id))
    }

    /// 容器 env 注入（仅 github kind 且 enabled=true）。字段经 sanitize，无注入面。
    pub fn proxy_env(kind: &str, id: &str) -> Vec<String> {
        if kind != "github" {
            return Vec::new();
        }
        let cfg = match crate::registry::global() {
            Some(reg) => Self::new(reg.clone()).proxy_get(id),
            None => return Vec::new(),
        };
        if as_bool(cfg.get("enabled"), false) {
            let port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(7890).max(1024).min(65535);
            let domains = cfg.get("domains").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            vec![
                "ZW_PROXY_ENABLED=1".into(),
                format!("ZW_PROXY_UPSTREAM={}", as_str(cfg.get("upstream")).unwrap_or("")),
                format!("ZW_PROXY_PORT={port}"),
                format!("ZW_PROXY_DOMAINS={domains}"),
                format!("ZW_GITHUB_PROXY=http://127.0.0.1:{port}"),
            ]
        } else {
            vec!["ZW_PROXY_ENABLED=0".into()]
        }
    }

    // ---------- P2：账号密码（最小字段：账号 + 密码 + 备注） ----------
    fn accounts_raw(&self, id: &str) -> Vec<Value> {
        let section = self.section("githubAccounts");
        let list = section.get(id).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        dedup_accounts(list)
    }

    fn save_accounts(&self, id: &str, list: Vec<Value>) -> ApiResult<()> {
        let mut section = self.section("githubAccounts");
        section.as_object_mut().unwrap().insert(id.into(), json!(list));
        self.save_section("githubAccounts", section)
    }

    /// 仅供后端一键登录使用：返回含密码的原始记录，绝不接入任何对外响应或日志。
    pub fn account_secret(&self, id: &str, aid: &str) -> Option<Value> {
        self.accounts_raw(id).into_iter().find(|a| as_str(a.get("id")) == Some(aid))
    }

    pub fn accounts_public(&self, id: &str) -> Value {
        let list = self.accounts_raw(id).iter().map(public_account).collect::<Vec<_>>();
        json!({ "accounts": list })
    }

    pub fn account_create(&self, id: &str, body: &Value) -> ApiResult<Value> {
        let mut list = self.accounts_raw(id);
        if list.len() >= 50 {
            return Err(ApiError::BadRequest("单应用最多保存 50 个账号".into()));
        }
        let acc = sanitize_account(body, None)?;
        // 去重校验：同应用内同账号名（忽略大小写/首尾空格）不允许重复添加，
        // 避免账号列表出现多条同名记录、切号匹配混乱。
        let dup = list
            .iter()
            .find(|a| as_str(a.get("username")).unwrap_or("").trim().eq_ignore_ascii_case(as_str(acc.get("username")).unwrap_or("").trim()));
        if dup.is_some() {
            return Err(ApiError::BadRequest("该账号已存在，无需重复添加".into()));
        }
        list.push(acc.clone());
        self.save_accounts(id, list)?;
        Ok(public_account(&acc))
    }

    pub fn account_update(&self, id: &str, aid: &str, body: &Value) -> ApiResult<Option<Value>> {
        let mut list = self.accounts_raw(id);
        let Some(idx) = list.iter().position(|a| as_str(a.get("id")) == Some(aid)) else {
            return Ok(None);
        };
        let acc = sanitize_account(body, Some(&list[idx]))?;
        list[idx] = acc.clone();
        self.save_accounts(id, list)?;
        Ok(Some(public_account(&acc)))
    }

    /// 登录成功后把 GitHub 真实用户名绑定到账号记录：仅改 githubUser/updatedAt，密码与 TOTP 原样保留。
    /// 返回脱敏记录，供前端展示「已绑定 GitHub: xxx」；后续切号按该值匹配头像切换器。
    pub fn account_bind_github_user(&self, id: &str, aid: &str, user: &str) -> ApiResult<Option<Value>> {
        let Some(clean) = sanitize_github_user(user) else {
            return Ok(None);
        };
        let mut list = self.accounts_raw(id);
        let Some(idx) = list.iter().position(|a| as_str(a.get("id")) == Some(aid)) else {
            return Ok(None);
        };
        list[idx]["githubUser"] = json!(clean);
        list[idx]["updatedAt"] = json!(now_iso());
        let public = public_account(&list[idx]);
        self.save_accounts(id, list)?;
        Ok(Some(public))
    }

    pub fn account_delete(&self, id: &str, aid: &str) -> ApiResult<bool> {
        let mut list = self.accounts_raw(id);
        let Some(idx) = list.iter().position(|a| as_str(a.get("id")) == Some(aid)) else {
            return Ok(false);
        };
        list.remove(idx);
        self.save_accounts(id, list)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::RegistryDoc;

    fn cfg() -> GithubConfig {
        GithubConfig::new(std::sync::Arc::new(RegistryDoc::memory()))
    }

    #[test]
    fn proxy_save_merges_partial_and_validates() {
        let c = cfg();
        assert!(c.proxy_get("a1")["enabled"].as_bool().unwrap(), "未配置过的 GitHub 应用默认开启出口");
        let v = c.proxy_save("a1", &json!({"enabled": true, "upstream": "192.168.31.150:7893", "domains": ["github.com", "ghcr.io", "bad<script>"]})).unwrap();
        assert_eq!(v["enabled"], true);
        assert_eq!(v["upstream"], "192.168.31.150:7893");
        assert_eq!(v["domains"], json!(["github.com", "ghcr.io"]));
        // 部分补丁不得重置未提交字段
        let v2 = c.proxy_save("a1", &json!({"enabled": false})).unwrap();
        assert_eq!(v2["upstream"], "192.168.31.150:7893");
        assert_eq!(v2["domains"], json!(["github.com", "ghcr.io"]));
        assert!(c.proxy_save("a1", &json!({"upstream": "bad"})).is_err());
        assert!(c.proxy_save("a1", &json!({"upstream": "host:99999"})).is_err());
    }

    #[test]
    fn account_secret_never_leaks_and_empty_patch_keeps_it() {
        let c = cfg();
        let secret = "My-Secret-P@ss 1234567890";
        let a = c.account_create("a1", &json!({"username": "octocat", "password": secret, "note": "公司号"})).unwrap();
        assert_eq!(a["username"], "octocat");
        assert_eq!(a["note"], "公司号");
        assert_eq!(a["passwordSet"], true);
        assert!(a.get("password").is_none(), "明文密码绝不出接口");
        assert!(a.get("passwordMask").is_none(), "连掩码都不回传，避免泄漏密码片段");
        // 全量对外响应也不得出现明文密码或旧版密钥字段
        let dump = c.accounts_public("a1").to_string();
        assert!(!dump.contains(secret), "GET 响应不得包含明文密码");
        assert!(!dump.contains("\"pat\"") && !dump.contains("\"sshKey\""), "旧版密钥字段不得回传");
        assert!(c.accounts_raw("a1")[0]["password"] == json!(secret), "0600 存储中保留密码供后续使用");
        // 空字符串代表不改密码；密码首尾空格必须原样保留
        let b = c.account_update("a1", a["id"].as_str().unwrap(), &json!({"username": "octocat2", "password": "", "note": "改名"})).unwrap().unwrap();
        assert_eq!(b["username"], "octocat2");
        assert_eq!(b["note"], "改名");
        assert_eq!(b["passwordSet"], true);
        assert_eq!(c.accounts_raw("a1")[0]["password"], json!(secret), "空密码补丁不得覆盖原密码");
        // 显式清空
        let d = c.account_update("a1", a["id"].as_str().unwrap(), &json!({"clearPassword": true})).unwrap().unwrap();
        assert_eq!(d["passwordSet"], false);
        // 必填校验与长度限制
        assert!(c.account_create("a1", &json!({"password": "x"})).is_err(), "账号必填");
        assert!(c.account_create("a1", &json!({"username": "u", "password": "p".repeat(1025)})).is_err());
        assert!(c.account_create("a1", &json!({"username": "u", "password": "a\0b"})).is_err());
    }

    #[test]
    fn totp_code_matches_rfc6238_and_public_never_leaks_secret() {
        // RFC 6238 附录 B 测试向量（SHA1 8 位为 94287082 / 07081804 / 89005924，取低 6 位）
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(totp_code(secret, 59).as_deref(), Some("287082"));
        assert_eq!(totp_code(secret, 1111111109).as_deref(), Some("081804"));
        assert_eq!(totp_code(secret, 1234567890).as_deref(), Some("005924"));
        assert_eq!(totp_code(&format!("{secret}===="), 59).as_deref(), Some("287082"), "兼容 Base32 填充");
        assert_eq!(totp_code("INVALID!!!", 59), None);

        let c = cfg();
        let a = c.account_create("a1", &json!({"username": "octocat", "password": "pw", "totpSecret": "gezd gnbv gy3t qojq gezd gnbv gy3t qojq"})).unwrap();
        assert_eq!(a["totpSet"], true);
        assert!(a.get("totpSecret").is_none(), "TOTP 密钥绝不出接口");
        assert!(c.accounts_public("a1").to_string().contains("GEZDGNBV") == false);
        let aid = a["id"].as_str().unwrap();
        assert_eq!(c.account_secret("a1", aid).unwrap()["totpSecret"], json!(secret));
        // 空补丁保留密钥
        let b = c.account_update("a1", aid, &json!({"note": "新备注"})).unwrap().unwrap();
        assert_eq!(b["totpSet"], true);
        assert_eq!(c.account_secret("a1", aid).unwrap()["totpSecret"], json!(secret));
        // 显式清除
        let d = c.account_update("a1", aid, &json!({"clearTotp": true})).unwrap().unwrap();
        assert_eq!(d["totpSet"], false);
        assert!(c.account_create("a1", &json!({"username": "u", "totpSecret": "short"})).is_err());
    }

    #[test]
    fn account_secret_is_backend_only() {
        let c = cfg();
        let a = c.account_create("a1", &json!({"username": "octocat", "password": "pw-xyz"})).unwrap();
        let aid = a["id"].as_str().unwrap();
        let priv_rec = c.account_secret("a1", aid).unwrap();
        assert_eq!(priv_rec["username"], "octocat");
        assert_eq!(priv_rec["password"], "pw-xyz");
        assert!(c.account_secret("a1", "missing").is_none());
        assert!(c.accounts_public("a1").to_string().contains("pw-xyz") == false);
    }

    #[test]
    fn github_user_binding_validates_and_never_leaks_secret() {
        let c = cfg();
        let a = c.account_create("a1", &json!({"username": "公司号", "password": "pw-xyz", "note": "别名"})).unwrap();
        let aid = a["id"].as_str().unwrap();
        assert_eq!(a["githubUser"], json!(""), "未登录前未绑定真实用户名");
        // 非法用户名不绑定
        assert!(c.account_bind_github_user("a1", aid, "--bad--").unwrap().is_none());
        assert!(c.account_bind_github_user("a1", aid, "has space").unwrap().is_none());
        // 合法真实用户名绑定，大小写归一
        let b = c.account_bind_github_user("a1", aid, "SunnyMoreMore").unwrap().unwrap();
        assert_eq!(b["githubUser"], json!("sunnymoremore"));
        assert_eq!(b["username"], json!("公司号"));
        assert_eq!(c.account_secret("a1", aid).unwrap()["password"], json!("pw-xyz"), "绑定不影响密码");
        assert!(!c.accounts_public("a1").to_string().contains("pw-xyz"));
        // 编辑其他字段不丢绑定
        let d = c.account_update("a1", aid, &json!({"note": "新备注"})).unwrap().unwrap();
        assert_eq!(d["githubUser"], json!("sunnymoremore"));
        assert_eq!(c.account_secret("a1", aid).unwrap()["githubUser"], json!("sunnymoremore"));
        assert!(c.account_bind_github_user("a1", "missing", "octocat").unwrap().is_none());
    }

    #[test]
    fn account_create_rejects_duplicate_and_read_dedups_history() {
        let c = cfg();
        let a = c.account_create("a2", &json!({"username": "498364417@qq.com", "note": "第一个"})).unwrap();
        // 同名重复添加被拒（忽略大小写/空格）
        assert!(c.account_create("a2", &json!({"username": "498364417@qq.com"})).is_err());
        assert!(c.account_create("a2", &json!({"username": " 498364417@QQ.com "})).is_err());
        // 不同名不受影响
        c.account_create("a2", &json!({"username": "zsunny@yeah.net"})).unwrap();
        let list = c.accounts_public("a2")["accounts"].as_array().unwrap().clone();
        assert_eq!(list.len(), 2, "重复添加被拒后仅两条");
        assert_eq!(list[0]["id"], a["id"], "保留最早一条");
        // 历史重复（直接写底层模拟旧数据）：合并为一条且补齐密码
        {
            let mut section = c.section("githubAccounts");
            section.as_object_mut().unwrap().insert(
                "a3".into(),
                json!([
                    {"id": "x1", "username": "dup@qq.com", "password": "", "note": "旧一"},
                    {"id": "x2", "username": "Dup@qq.com", "password": "pw2", "note": "旧二"}
                ]),
            );
            c.save_section("githubAccounts", section).unwrap();
        }
        let list3 = c.accounts_public("a3")["accounts"].as_array().unwrap().clone();
        assert_eq!(list3.len(), 1, "历史重复读取时合并");
        assert_eq!(list3[0]["id"], json!("x1"), "保留最早 id");
        assert_eq!(c.account_secret("a3", "x1").unwrap()["password"], json!("pw2"), "缺失密码从重复条补齐");
    }

    #[test]
    fn account_create_delete_and_legacy_fields_dropped_on_save() {
        let c = cfg();
        let a1 = c.account_create("a1", &json!({"username": "alice", "password": "pw1", "note": "个人"})).unwrap();
        let a2 = c.account_create("a1", &json!({"username": "bob", "note": "备用"})).unwrap();
        assert_eq!(a2["passwordSet"], false);
        assert_eq!(c.accounts_public("a1")["accounts"].as_array().unwrap().len(), 2);
        assert!(c.account_delete("a1", a2["id"].as_str().unwrap()).unwrap());
        let list = c.accounts_public("a1")["accounts"].as_array().unwrap().clone();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["username"], "alice");
        assert!(!c.account_delete("a1", "missing").unwrap());
        // 旧版字段回退展示，且编辑后彻底清除旧 PAT/SSH 等杂项
        let mut legacy = c.accounts_raw("a1");
        legacy[0] = json!({"id": "old1", "label": "旧号", "login": "olduser", "pat": "ghp_legacy", "note": "历史"});
        c.save_accounts("a1", legacy).unwrap();
        let pub_list = c.accounts_public("a1")["accounts"].as_array().unwrap().clone();
        assert_eq!(pub_list[0]["username"], "olduser");
        assert_eq!(pub_list[0]["passwordSet"], false);
        assert!(!pub_list[0].to_string().contains("ghp_legacy"));
        let updated = c.account_update("a1", "old1", &json!({"username": "newuser", "password": "newpw"})).unwrap().unwrap();
        assert_eq!(updated["username"], "newuser");
        let raw = c.accounts_raw("a1");
        assert!(raw[0].get("pat").is_none() && raw[0].get("sshKey").is_none(), "保存后旧版密钥字段应清除");
    }
}
