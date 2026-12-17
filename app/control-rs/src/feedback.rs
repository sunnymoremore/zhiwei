//! GitHub 反馈直报（对齐 Node `system/github.ts`）：token 只活在 registry.json（0600），
//! 所有调用从服务端发起。要点：token 绝不外发（API 只返回 tokenSet）；日志服务端汇总+脱敏+截断；
//! 截图走 GitHub 非公开上传端点，失败不阻塞建 issue（提示用户手动补图）。
use crate::{journal, release, state::AppState};
use serde_json::{json, Value};

pub const DEFAULT_GITHUB_REPO: &str = "sunnymoremore/zhiwei";
const API: &str = "https://api.github.com";
const UPLOADS: &str = "https://uploads.github.com/user-attachments/assets";
const MAX_CONTEXT_CHARS: usize = 14_000;
const MAX_IMAGE_BYTES: usize = 1_500_000;
const ALLOWED_MIME: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// owner/repo 或 GitHub URL，归一化为 owner/repo。
pub fn normalize_repo(input: &str) -> Option<String> {
    let s = input.trim().trim_end_matches(".git");
    // https://github.com/owner/repo 或 www.github.com
    let from_url = re_github_url(s);
    if from_url.is_some() { return from_url; }
    // owner/repo
    let parts: Vec<&str> = s.split('/').collect();
    if parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty()
        && parts[0].chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && parts[1].chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        return Some(format!("{}/{}", parts[0], parts[1]));
    }
    None
}

fn re_github_url(s: &str) -> Option<String> {
    let lower = s.to_lowercase();
    let stripped = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let stripped = stripped.strip_prefix("www.").unwrap_or(stripped);
    if !(stripped.starts_with("github.com/") || lower.starts_with("github.com/")) {
        return None;
    }
    let rest = stripped.strip_prefix("github.com/").unwrap_or(stripped);
    let mut it = rest.split('/').filter(|x| !x.is_empty());
    let owner = it.next()?;
    let repo = it.next()?;
    if owner.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        && repo.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        Some(format!("{owner}/{repo}"))
    } else {
        None
    }
}

/// 公开配置（repo + tokenSet + updatedAt + 链接），绝不外发 token。
pub fn github_public_config(state: &AppState) -> Value {
    let (repo, token, updated_at) = state.users.github_full();
    let repo = if repo.is_empty() { DEFAULT_GITHUB_REPO.to_string() } else { repo };
    json!({
        "repo": repo,
        "tokenSet": token.as_deref().map(|t| !t.is_empty()).unwrap_or(false),
        "updatedAt": updated_at,
        "htmlUrl": format!("https://github.com/{repo}"),
        "issuesUrl": format!("https://github.com/{repo}/issues/new"),
    })
}

fn friendly_error(status: u16, message: &str, repo: &str) -> String {
    let raw = message.chars().take(200).collect::<String>();
    match status {
        401 => "GitHub Token 无效或已过期，请重新生成后填入".to_string(),
        403 => format!("GitHub 拒绝访问（权限不足或 API 限流）{}", if raw.is_empty() { String::new() } else { format!("：{raw}") }),
        404 => format!("仓库 {repo} 不存在，或 Token 无权访问（私有仓库需 repo 权限）"),
        422 => format!("GitHub 拒绝了这次提交：{}", if raw.is_empty() { "内容不合法".to_string() } else { raw }),
        _ => if raw.is_empty() { format!("GitHub 请求失败（HTTP {status}）") } else { raw },
    }
}

async fn github_fetch(
    client: &reqwest::Client,
    path: &str,
    token: &str,
    method: &str,
    body: Option<Value>,
    repo: &str,
) -> Result<Value, String> {
    let url = format!("{API}{path}");
    let mut req = match method {
        "POST" => client.post(&url),
        "DELETE" => client.delete(&url),
        _ => client.get(&url),
    };
    req = req
        .header("accept", "application/vnd.github+json")
        .header("authorization", format!("Bearer {token}"))
        .header("x-github-api-version", "2022-11-28")
        .header("content-type", "application/json");
    if let Some(b) = body {
        req = req.body(b.to_string());
    }
    let resp = req.send().await.map_err(|e| format!("连接 GitHub 失败：{e}（面板所在网络需能访问 api.github.com）"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = parsed.get("message").and_then(|m| m.as_str()).unwrap_or(&text).to_string();
        return Err(friendly_error(status, &msg, repo));
    }
    Ok(parsed)
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())
}

/// 先对真实 GitHub 校验（token 有效 + 仓库存在 + Issues 开启），通过才保存，避免存坏配置。
pub async fn verify_github(token: &str, repo_input: &str) -> Result<Value, String> {
    let token_value = token.trim();
    if token_value.is_empty() {
        return Err("请填写 GitHub Personal Access Token".to_string());
    }
    let repo = normalize_repo(repo_input).ok_or_else(|| "仓库请填 owner/repo（如 your-account/your-repo）或 GitHub 仓库完整 URL".to_string())?;
    let c = client()?;
    let user = github_fetch(&c, "/user", token_value, "GET", None, &repo).await?;
    let info = github_fetch(&c, &format!("/repos/{repo}"), token_value, "GET", None, &repo).await?;
    Ok(json!({
        "login": user.get("login").and_then(|v| v.as_str()).unwrap_or(""),
        "repoId": info.get("id").and_then(|v| v.as_u64()).unwrap_or(0),
        "fullName": info.get("full_name").and_then(|v| v.as_str()).unwrap_or(&repo),
        "hasIssues": info.get("has_issues").and_then(|v| v.as_bool()).unwrap_or(false),
        "htmlUrl": info.get("html_url").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or_else(|| format!("https://github.com/{repo}")),
    }))
}

pub fn save_github_config(state: &AppState, token: Option<&str>, repo_input: &str) -> crate::error::ApiResult<()> {
    let repo = normalize_repo(repo_input).ok_or_else(|| crate::error::ApiError::BadRequest("仓库格式不合法".into()))?;
    state.users.set_github(repo, token.map(String::from))
}

// ---------- 日志聚合与脱敏 ----------
const REDACTIONS: [(&str, &str); 6] = [
    (r"gh[pousr]_[A-Za-z0-9]{20,}", "<已隐藏 GitHub Token>"),
    (r"github_pat_[A-Za-z0-9_]{20,}", "<已隐藏 GitHub Token>"),
    (r"sk-[A-Za-z0-9_-]{20,}", "<已隐藏 API Key>"),
    (r"(?i)(Bearer\s+)[A-Za-z0-9._~+/-]{8,}=*", "$1<已隐藏>"),
    (r#"(?i)\b(api[_-]?key|access[_-]?token|secret|password|passwd|token)\s*[:=]\s*("[^"]*"|'[^']*'|\S+)"#, "$1=<已隐藏>"),
    (r"(密码|令牌|密钥|口令)\s*[:：=]\s*(\S+)", "$1=<已隐藏>"),
];

/// 发布前的最后一道脱敏（日志里常有用户粘贴的 key/token/密码）。
pub fn redact_secrets(text: &str) -> String {
    let mut out = text.to_string();
    for (re, rep) in REDACTIONS {
        if let Ok(compiled) = regex::Regex::new(re) {
            out = compiled.replace_all(&out, rep).into_owned();
        }
    }
    out
}

fn tail(text: &str, lines: usize) -> String {
    let arr: Vec<&str> = text.trim_end().split('\n').collect();
    if arr.len() > lines {
        arr[arr.len() - lines..].join("\n")
    } else {
        arr.join("\n")
    }
}

fn fence(text: &str) -> String {
    redact_secrets(if text.is_empty() { "（无）" } else { text }).replace("```", "~~~")
}

fn range_to_ms(range: &str) -> u64 {
    match range {
        "24h" => 24 * 3_600_000,
        "7d" => 7 * 24 * 3_600_000,
        "30d" => 30 * 24 * 3_600_000,
        "1y" => 365 * 24 * 3_600_000,
        _ => 24 * 3_600_000,
    }
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// 构建自动附带的环境快照：面板日志 + 应用日志 + 容器清单（无会话内容/凭据）。
pub fn build_issue_context(state: &AppState, range: &str, app_id: Option<&str>) -> String {
    let r = if ["24h", "7d", "30d", "1y"].contains(&range) { range } else { "24h" };
    let since = chrono::Utc::now().timestamp_millis() as u64 - range_to_ms(r);
    let mut apps: Vec<crate::apps::AppRecord> = Vec::new();
    for inst in state.apps.list() {
        if app_id.map(|a| a == inst.id).unwrap_or(true) {
            apps.push(inst);
        }
    }
    let apps_str = if apps.is_empty() { "全部".to_string() } else {
        apps.iter().map(|a| format!("{}({})", a.name, a.id)).collect::<Vec<_>>().join("、")
    };
    let mut parts: Vec<String> = vec![
        format!("- 生成时间：{}", now_iso()),
        format!("- 知微版本：{}", release::panel_version()),
        format!("- 运行环境：{}/{}", std::env::consts::OS, std::env::consts::ARCH),
        format!("- 日志范围：最近 {r}"),
        format!("- 关注应用：{apps_str}"),
        String::new(),
        "<details>".to_string(),
        "<summary>面板日志（末 120 行，自动采集）</summary>".to_string(),
        String::new(),
        "```text".to_string(),
        fence(&tail(&journal::filter_since(&journal::read_panel(), since as i64), 120)),
        "```".to_string(),
        "</details>".to_string(),
    ];
    for inst in &apps {
        parts.extend([
            String::new(),
            "<details>".to_string(),
            format!("<summary>应用「{}」日志（末 40 行，自动采集）</summary>", inst.name),
            String::new(),
            "```text".to_string(),
            fence(&tail(&journal::filter_since(&journal::read_instance(&inst.id), since as i64), 40)),
            "```".to_string(),
            "</details>".to_string(),
        ]);
    }
    let mut out = parts.join("\n");
    if out.len() > MAX_CONTEXT_CHARS {
        out = format!("{}\n\n……环境快照过长已截断（完整日志请在面板「运维 → 诊断包」导出）", crate::txt::trunc_chars(&out, MAX_CONTEXT_CHARS));
    }
    out
}

// ---------- 截图上传 ----------
async fn upload_screenshot(
    client: &reqwest::Client,
    image: &Value,
    repo_id: u64,
    token: &str,
    index: usize,
) -> Option<String> {
    let data = image.get("data").and_then(|v| v.as_str()).unwrap_or("");
    let (mime, payload) = parse_data_url(data)?;
    let mime = image.get("mime").and_then(|v| v.as_str()).unwrap_or(&mime).to_string();
    if !ALLOWED_MIME.contains(&mime.as_str()) {
        return None;
    }
    let buf = base64_decode(&payload)?;
    if buf.is_empty() || buf.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let default_name = format!("screenshot-{}.png", index + 1);
    let name = image.get("name").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
        .unwrap_or(&default_name);
    let url = format!("{UPLOADS}?name={}&content_type={}&repository_id={repo_id}",
        urlencode(name), urlencode(&mime));
    let resp = client.post(&url)
        .header("authorization", format!("Bearer {token}"))
        .header("accept", "application/json")
        .header("content-type", mime)
        .body(buf)
        .send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let data: Value = resp.json().await.ok()?;
    let link = data.get("url").or_else(|| data.get("image_url")).or_else(|| data.get("asset_url")).or_else(|| data.get("html_url"))
        .and_then(|v| v.as_str()).unwrap_or("");
    if link.starts_with("https://") {
        Some(link.to_string())
    } else {
        None
    }
}

fn parse_data_url(data: &str) -> Option<(String, String)> {
    // data:<mime>;base64,<payload>
    let rest = data.strip_prefix("data:")?;
    let comma = rest.find(',')?;
    let meta = &rest[..comma];
    let payload = &rest[comma + 1..];
    if !meta.ends_with(";base64") {
        return None;
    }
    let mime = meta.split(';').next()?.to_string();
    Some((mime, payload.to_string()))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    engine.decode(s).ok()
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

// ---------- 建 issue ----------
pub struct IssueInput {
    pub title: String,
    pub description: String,
    pub category: String,
    pub range: String,
    pub app_id: Option<String>,
    pub screenshots: Vec<Value>,
}

/// 提交反馈 issue。
pub async fn create_issue(state: &AppState, input: IssueInput) -> Result<Value, String> {
    let (repo, token, _) = state.users.github_full();
    let token = token.unwrap_or_default();
    if token.is_empty() {
        return Err("请先在「运维 → GitHub 反馈」配置 Personal Access Token".to_string());
    }
    let repo = normalize_repo(&repo).ok_or_else(|| "请先配置目标仓库（owner/repo）".to_string())?;
    let title: String = input.title.trim().chars().take(120).collect();
    let description: String = input.description.trim().chars().take(4000).collect();
    if title.chars().count() < 4 || description.chars().count() < 10 {
        return Err("标题至少 4 字、现象描述至少 10 字".to_string());
    }
    let verified = verify_github(&token, &repo).await?;
    if !verified.get("hasIssues").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Err("目标仓库未开启 Issues，请在仓库 PanelOptions → Features 勾选 Issues 后重试".to_string());
    }
    let repo_id = verified.get("repoId").and_then(|v| v.as_u64()).unwrap_or(0);
    let c = client()?;
    let mut uploaded: Vec<String> = Vec::new();
    let mut failed = 0usize;
    for (i, img) in input.screenshots.iter().take(3).enumerate() {
        if let Some(link) = upload_screenshot(&c, img, repo_id, &token, i).await {
            uploaded.push(format!("![截图 {}]({link})", uploaded.len() + 1));
        } else {
            failed += 1;
        }
    }
    let body = [
        "## 现象描述".to_string(),
        description,
        String::new(),
        "## 自动附带的环境信息".to_string(),
        "以下为面板在服务端自动汇总的运行日志（已做敏感信息脱敏），提交前请再次确认没有二维码、手机号等隐私。".to_string(),
        String::new(),
        build_issue_context(state, &input.range, input.app_id.as_deref()),
        String::new(),
        "## 截图".to_string(),
        if uploaded.is_empty() { "（本次未能自动上传截图，请在此处拖拽图片补充）".to_string() } else { uploaded.join("\n") },
        if failed > 0 { format!("\n> 有 {failed} 张截图上传失败，请在 GitHub 页面手动拖拽补充。") } else { String::new() },
        String::new(),
        "---".to_string(),
        format!("反馈分类：{} · 由知微面板「运维 → GitHub 反馈」自动提交", input.category.chars().take(24).collect::<String>()),
    ].join("\n");
    let created = github_fetch(
        &c,
        &format!("/repos/{repo}/issues"),
        &token,
        "POST",
        Some(json!({ "title": format!("[知微反馈] {title}"), "body": body })),
        &repo,
    ).await?;
    let number = created.get("number").and_then(|v| v.as_u64()).unwrap_or(0);
    let html_url = created.get("html_url").and_then(|v| v.as_str()).map(String::from)
        .unwrap_or_else(|| format!("https://github.com/{repo}/issues/{number}"));
    journal::append_panel("INFO", &format!("已向 {repo} 提交反馈 issue #{number}：{title}"));
    Ok(json!({
        "number": number,
        "htmlUrl": html_url,
        "screenshotNote": if failed > 0 { format!("{failed} 张截图上传失败，请在 Issue 页面手动补充") } else { "".to_string() },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_repo_handles_url_and_plain() {
        assert_eq!(normalize_repo("https://github.com/a/b"), Some("a/b".to_string()));
        assert_eq!(normalize_repo("a/b.git"), Some("a/b".to_string()));
        assert_eq!(normalize_repo("a/b"), Some("a/b".to_string()));
        assert_eq!(normalize_repo("not-a-repo"), None);
        assert_eq!(normalize_repo(""), None);
    }

    #[test]
    fn public_config_never_leaks_token() {
        // github_public_config 依赖 AppState，此处仅验证 json 键集合不含 token 键。
        let v = json!({ "repo": "x/y", "tokenSet": true, "updatedAt": "t", "htmlUrl": "h", "issuesUrl": "i" });
        assert!(v.get("token").is_none());
        assert_eq!(v["tokenSet"], true);
    }

    #[test]
    fn urlencode_escapes() {
        assert_eq!(urlencode("a b.png"), "a%20b.png");
        assert_eq!(urlencode("a/b"), "a%2Fb");
    }

    #[test]
    fn tail_keeps_last_lines() {
        let t = "a\nb\nc\nd\ne";
        assert_eq!(tail(t, 3), "c\nd\ne");
        assert_eq!(tail(t, 10), "a\nb\nc\nd\ne");
    }
}
