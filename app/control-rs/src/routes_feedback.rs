//! GitHub 反馈端点（切流补齐，对齐 Node `http/routes/feedback.ts`）：
//!   GET    /api/admin/feedback/config   —— 公开配置（repo/tokenSet/updatedAt，绝不外发 token）
//!   POST   /api/admin/feedback/config   —— 先对 GitHub 校验通过再保存（token 有效 + 仓库可见 + Issues 开启）
//!   DELETE /api/admin/feedback/config   —— 仅撤销 token，保留 repo
//!   GET    /api/admin/feedback/preview  —— 预览自动附带的环境快照（与真实提交同一函数）
//!   POST   /api/admin/feedback/issue    —— 提交反馈 issue（截图上传失败不阻塞建 issue）
use crate::{
    auth::AdminUser,
    error::{ApiError, ApiResult},
    feedback,
    state::AppState,
};
use axum::{
    extract::{Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubConfigBody {
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackPreviewQuery {
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotBody {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub data: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackIssueBody {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub screenshots: Option<Vec<ScreenshotBody>>,
}

/// GET /api/admin/feedback/config —— 公开配置，token 只以 tokenSet 布尔形式返回。
pub async fn config_get(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> Json<Value> {
    Json(feedback::github_public_config(&s))
}

/// POST /api/admin/feedback/config —— 校验通过才保存；空 token 保留既有 token。
pub async fn config_save(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<GithubConfigBody>,
) -> ApiResult<Json<Value>> {
    let token = body.token.unwrap_or_default().trim().to_string();
    let repo_input = body.repo.unwrap_or_default().trim().to_string();
    if repo_input.is_empty() {
        return Err(ApiError::BadRequest("请填写目标仓库（owner/repo）".into()));
    }
    let checked = feedback::verify_github(&token, &repo_input).await
        .map_err(ApiError::BadRequest)?;
    let token_arg = if token.is_empty() { None } else { Some(token.as_str()) };
    feedback::save_github_config(&s, token_arg, &repo_input)?;
    crate::journal::append_panel(
        "INFO",
        &format!(
            "GitHub 反馈配置已更新：{}（@{}）",
            checked.get("fullName").and_then(|v| v.as_str()).unwrap_or(""),
            checked.get("login").and_then(|v| v.as_str()).unwrap_or(""),
        ),
    );
    let mut cfg = feedback::github_public_config(&s);
    cfg["verified"] = checked;
    Ok(Json(cfg))
}

/// DELETE /api/admin/feedback/config —— 撤销 token（保留 repo，About 页 Star/Fork 链接仍可用）。
pub async fn config_delete(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
) -> ApiResult<Json<Value>> {
    s.users.clear_github()?;
    crate::journal::append_panel("INFO", "GitHub 反馈令牌已撤销");
    Ok(Json(feedback::github_public_config(&s)))
}

/// GET /api/admin/feedback/preview —— 预览自动附带环境快照。
pub async fn preview(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Query(q): Query<FeedbackPreviewQuery>,
) -> Json<Value> {
    let text = feedback::build_issue_context(&s, q.range.as_deref().unwrap_or("24h"), q.app_id.as_deref());
    Json(json!({ "text": text }))
}

/// POST /api/admin/feedback/issue —— 提交反馈 issue。
pub async fn issue(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Json(body): Json<FeedbackIssueBody>,
) -> ApiResult<Json<Value>> {
    let screenshots = body.screenshots.unwrap_or_default()
        .into_iter()
        .map(|sc| json!({
            "name": sc.name.unwrap_or_default(),
            "mime": sc.mime.unwrap_or_default(),
            "data": sc.data.unwrap_or_default(),
        }))
        .collect::<Vec<Value>>();
    let input = feedback::IssueInput {
        title: body.title.unwrap_or_default(),
        description: body.description.unwrap_or_default(),
        category: body.category.unwrap_or_else(|| "other".to_string()),
        range: body.range.unwrap_or_else(|| "24h".to_string()),
        app_id: body.app_id,
        screenshots,
    };
    match feedback::create_issue(&s, input).await {
        Ok(v) => Ok(Json(v)),
        Err(msg) => {
            crate::journal::append_panel("WARN", &format!("GitHub 反馈提交失败：{msg}"));
            Err(ApiError::BadRequest(msg))
        }
    }
}
