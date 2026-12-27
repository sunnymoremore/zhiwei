//! GitHub 应用 per-instance 配置（ghforward P1 出口 + P2 账号保险库）。
//!
//! 存储沿用 registry.json 的 `settings.githubProxy[id]` / `settings.githubAccounts[id]`：
//! 与 feedback.rs 的反馈 token 分域，继承同一套原子写（tmp → fsync → rename，0600）与
//! SQLite 主存镜像；对外 GET 一律脱敏，写操作时空字符串代表「不改该密钥」，防误清空与明文回填。
//!
//! 安全红线：出口默认只绑容器回环、final=direct、域名清单分流；PAT/SSH 仅落盘不进环境变量，
//! 命令生成用交互式读变量，不把明文 token 内联进命令或剪贴板。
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

/// 脱敏：保留首尾 3 字符 + 长度，短串一律 ****。
pub fn mask_secret(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 10 {
        return "****".into();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 3..].iter().collect();
    format!("{head}…{tail}({})", chars.len())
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

/// 账号密钥合并规则：空字符串 = 不改该密钥；clearPat / clearSshKey = 显式清空。
fn merge_secret(existing: &Value, patch: &Value, field: &str, clear_field: &str) -> String {
    let clear = patch.get(clear_field).and_then(|v| v.as_bool()).unwrap_or(false);
    if clear {
        return String::new();
    }
    let incoming = as_str(patch.get(field)).unwrap_or("").trim();
    if !incoming.is_empty() {
        return incoming.chars().take(20000).collect();
    }
    as_str(existing.get(field)).unwrap_or("").to_string()
}

fn sanitize_account(raw: &Value, existing: Option<&Value>) -> ApiResult<Value> {
    let base = existing.cloned().unwrap_or_else(|| json!({}));
    let get = |k: &str| -> String {
        as_str(raw.get(k))
            .or_else(|| as_str(base.get(k)))
            .unwrap_or("")
            .trim()
            .chars()
            .take(200)
            .collect()
    };
    let label = get("label");
    let login = get("login");
    if label.is_empty() && login.is_empty() && existing.is_none() {
        return Err(ApiError::BadRequest("请填写账号名称或 GitHub 用户名".into()));
    }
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
        "label": if label.is_empty() { login.clone() } else { label },
        "login": login,
        "gitName": get("gitName"),
        "gitEmail": get("gitEmail"),
        "ghcrUser": get("ghcrUser"),
        "pat": merge_secret(&base, raw, "pat", "clearPat"),
        "sshKey": merge_secret(&base, raw, "sshKey", "clearSshKey"),
        "note": get("note"),
        "active": as_bool(raw.get("active"), as_bool(base.get("active"), false)),
        "updatedAt": now_iso(),
    }))
}

/// 对外脱敏：只暴露 patSet / sshKeySet 与掩码，绝不回传明文。
fn public_account(a: &Value) -> Value {
    let mut o = a.as_object().cloned().unwrap_or_default();
    let pat = as_str(o.get("pat")).unwrap_or("").to_string();
    let ssh = as_str(o.get("sshKey")).unwrap_or("").to_string();
    o.remove("pat");
    o.remove("sshKey");
    o.insert("patSet".into(), json!(!pat.is_empty()));
    o.insert("sshKeySet".into(), json!(!ssh.is_empty()));
    o.insert("patMask".into(), json!(if pat.is_empty() { String::new() } else { mask_secret(&pat) }));
    o.insert("sshKeyMask".into(), json!(if ssh.is_empty() { String::new() } else { mask_secret(ssh.split_whitespace().next().unwrap_or("")) }));
    Value::Object(o)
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

    // ---------- P2：账号保险库 ----------
    fn accounts_raw(&self, id: &str) -> Vec<Value> {
        let section = self.section("githubAccounts");
        section.get(id).and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }

    fn save_accounts(&self, id: &str, list: Vec<Value>) -> ApiResult<()> {
        let mut section = self.section("githubAccounts");
        section.as_object_mut().unwrap().insert(id.into(), json!(list));
        self.save_section("githubAccounts", section)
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
        let first = list.is_empty() || !list.iter().any(|a| as_bool(a.get("active"), false));
        let mut acc = acc.as_object().unwrap().clone();
        if first {
            acc.insert("active".into(), json!(true));
        }
        let acc = Value::Object(acc);
        list.push(acc.clone());
        self.save_accounts(id, list)?;
        Ok(public_account(&acc))
    }

    pub fn account_update(&self, id: &str, aid: &str, body: &Value) -> ApiResult<Option<Value>> {
        let mut list = self.accounts_raw(id);
        let Some(idx) = list.iter().position(|a| as_str(a.get("id")) == Some(aid)) else {
            return Ok(None);
        };
        let existing = list[idx].clone();
        let mut acc = sanitize_account(body, Some(&existing))?;
        // 不允许通过普通 update 把 active 关掉而不指定其它激活账号（保持一致有一个当前账号）。
        if !as_bool(acc.get("active"), false) && as_bool(existing.get("active"), false) {
            acc.as_object_mut().unwrap().insert("active".into(), json!(true));
        }
        list[idx] = acc.clone();
        self.save_accounts(id, list)?;
        Ok(Some(public_account(&acc)))
    }

    pub fn account_delete(&self, id: &str, aid: &str) -> ApiResult<bool> {
        let mut list = self.accounts_raw(id);
        let Some(idx) = list.iter().position(|a| as_str(a.get("id")) == Some(aid)) else {
            return Ok(false);
        };
        let was_active = as_bool(list[idx].get("active"), false);
        list.remove(idx);
        if was_active && !list.is_empty() && !list.iter().any(|a| as_bool(a.get("active"), false)) {
            list[0].as_object_mut().unwrap().insert("active".into(), json!(true));
        }
        self.save_accounts(id, list)?;
        Ok(true)
    }

    pub fn account_activate(&self, id: &str, aid: &str) -> ApiResult<Option<Value>> {
        let mut list = self.accounts_raw(id);
        if !list.iter().any(|a| as_str(a.get("id")) == Some(aid)) {
            return Ok(None);
        }
        for a in &mut list {
            let active = as_str(a.get("id")) == Some(aid);
            a.as_object_mut().unwrap().insert("active".into(), json!(active));
        }
        self.save_accounts(id, list.clone())?;
        Ok(list.iter().find(|a| as_str(a.get("id")) == Some(aid)).map(public_account))
    }

    /// 生成在实例内执行的配置命令（交互式读取 PAT，避免明文落命令与剪贴板）。
    pub fn account_commands(&self, id: &str, aid: &str, port: u16) -> ApiResult<Option<Value>> {
        let Some(acc) = self.accounts_raw(id).into_iter().find(|a| as_str(a.get("id")) == Some(aid)) else {
            return Ok(None);
        };
        let login = as_str(acc.get("login")).unwrap_or("").to_string();
        let git_name = as_str(acc.get("gitName")).unwrap_or("").to_string();
        let git_email = as_str(acc.get("gitEmail")).unwrap_or("").to_string();
        let ghcr_user = as_str(acc.get("ghcrUser")).unwrap_or("").to_string();
        let ghcr_user = if ghcr_user.is_empty() { login.clone() } else { ghcr_user };
        let has_pat = !as_str(acc.get("pat")).unwrap_or("").is_empty();
        let has_ssh = !as_str(acc.get("sshKey")).unwrap_or("").is_empty();

        let mut cmds: Vec<Value> = Vec::new();
        cmds.push(json!({
            "title": "gh CLI 登录",
            "cmd": "read -rsp 'GitHub PAT: ' GH_PAT; printf '%s' \"$GH_PAT\" | gh auth login --hostname github.com --with-token; unset GH_PAT"
        }));
        let mut git_lines = Vec::new();
        if !git_name.is_empty() {
            git_lines.push(format!("git config --global user.name '{}'", git_name.replace('\'', "'\\''")));
        }
        if !git_email.is_empty() {
            git_lines.push(format!("git config --global user.email '{}'", git_email.replace('\'', "'\\''")));
        }
        git_lines.push("git config --global credential.helper store".into());
        git_lines.push("printf 'https://%s:%s@github.com\\n' \"$GH_USER\" \"$GH_PAT\" >> ~/.git-credentials".into());
        cmds.push(json!({
            "title": "git 身份与凭据",
            "cmd": format!("read -rsp 'GitHub PAT: ' GH_PAT; GH_USER='{}'; {}; unset GH_PAT", ghcr_user.replace('\'', "'\\''"), git_lines.join("; "))
        }));
        if !ghcr_user.is_empty() {
            cmds.push(json!({
                "title": "docker login ghcr.io",
                "cmd": "read -rsp 'GitHub PAT: ' GH_PAT; printf '%s' \"$GH_PAT\" | docker login ghcr.io -u '$GH_USER' --password-stdin; unset GH_PAT"
                    .replace("$GH_USER", &ghcr_user.replace('\'', "'\\''"))
            }));
        }
        if has_ssh && !login.is_empty() {
            cmds.push(json!({
                "title": "SSH 别名",
                "cmd": format!(
                    "mkdir -p ~/.ssh; printf 'Host github.com-{login}\\n  HostName github.com\\n  User git\\n  IdentityFile ~/.ssh/id_ed25519_{login}\\n' >> ~/.ssh/config"
                )
            }));
        }
        cmds.push(json!({
            "title": "本实例出口环境变量",
            "cmd": format!("export HTTPS_PROXY=http://127.0.0.1:{port} HTTP_PROXY=http://127.0.0.1:{port}")
        }));
        Ok(Some(json!({
            "account": public_account(&acc),
            "patSet": has_pat,
            "sshKeySet": has_ssh,
            "commands": cmds,
        })))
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
        let a = c.account_create("a1", &json!({"label": "公司号", "login": "octocat", "pat": "ghp_1234567890abcdefghijABCDEFGHIJ", "sshKey": "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI"})).unwrap();
        assert_eq!(a["patSet"], true);
        assert_eq!(a["patMask"], "ghp…HIJ(34)");
        assert!(a.get("pat").is_none(), "明文 PAT 绝不出接口");
        assert!(a.get("sshKey").is_none(), "明文 SSH key 绝不出接口");
        // 空字符串代表不改密钥
        let b = c.account_update("a1", a["id"].as_str().unwrap(), &json!({"label": "改名", "pat": ""})).unwrap().unwrap();
        assert_eq!(b["label"], "改名");
        assert_eq!(b["patSet"], true);
        // 显式清空
        let d = c.account_update("a1", a["id"].as_str().unwrap(), &json!({"clearPat": true})).unwrap().unwrap();
        assert_eq!(d["patSet"], false);
        assert!(c.accounts_public("a1")["accounts"].as_array().unwrap().iter().all(|x| x.get("pat").is_none()));
    }

    #[test]
    fn account_activate_delete_and_commands() {
        let c = cfg();
        let a1 = c.account_create("a1", &json!({"label": "A", "login": "octocat"})).unwrap();
        let a2 = c.account_create("a1", &json!({"label": "B", "login": "hubot", "gitName": "Hubot", "gitEmail": "hubot@example.com"})).unwrap();
        assert_eq!(a1["active"], true, "首个账号自动激活");
        assert_eq!(a2["active"], false);
        let act = c.account_activate("a1", a2["id"].as_str().unwrap()).unwrap().unwrap();
        assert_eq!(act["active"], true);
        let list = c.accounts_public("a1")["accounts"].as_array().unwrap().clone();
        assert_eq!(list.iter().filter(|x| x["active"] == true).count(), 1);
        // 删除当前激活账号后自动补激活
        assert!(c.account_delete("a1", a2["id"].as_str().unwrap()).unwrap());
        let list = c.accounts_public("a1")["accounts"].as_array().unwrap().clone();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["active"], true);
        let cmds = c.account_commands("a1", a1["id"].as_str().unwrap(), 7890).unwrap().unwrap();
        let joined = cmds["commands"].to_string();
        assert!(joined.contains("gh auth login"));
        assert!(joined.contains("127.0.0.1:7890"));
        assert!(joined.contains("read -rsp"), "交互式读取 PAT，不内联明文");
    }

    #[test]
    fn mask_secret_short_and_long() {
        assert_eq!(mask_secret("abc"), "****");
        assert_eq!(mask_secret("ghp_1234567890abcdefghijABCDEFGHIJ"), "ghp…HIJ(34)");
    }
}
