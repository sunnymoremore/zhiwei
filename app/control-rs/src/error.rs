//! 统一错误体：对齐 Node 侧 `errorBodyOf` 的 `{ error: String }` 形状。
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("未登录")]
    Unauthorized,
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    ApiError409(String),
    #[error("用户名或密码错误")]
    BadCredentials,
    #[error("登录失败次数过多，请 15 分钟后再试")]
    TooManyLogins,
    #[error("Host header not allowed")]
    BadHost,
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Internal(String),
    /// 自定义状态码 + 原始 JSON 体（桌面域 413/507/503/422 与 busy 附加字段等）。
    #[error("{1}")]
    Raw(StatusCode, serde_json::Value),
}

impl ApiError {
    fn status(&self) -> StatusCode {
        match self {
            ApiError::Unauthorized | ApiError::BadCredentials => StatusCode::UNAUTHORIZED,
            ApiError::Forbidden(_) => StatusCode::FORBIDDEN,
            ApiError::NotFound(_) => StatusCode::NOT_FOUND,
            ApiError::ApiError409(_) => StatusCode::CONFLICT,
            ApiError::TooManyLogins => StatusCode::TOO_MANY_REQUESTS,
            ApiError::BadHost => StatusCode::BAD_REQUEST,
            ApiError::BadRequest(_) => StatusCode::BAD_REQUEST,
            ApiError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            ApiError::Raw(code, _) => *code,
        }
    }
}

impl ApiError {
    fn body(&self) -> serde_json::Value {
        match self {
            ApiError::Raw(_, body) => body.clone(),
            _ => serde_json::json!({ "error": self.to_string() }),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = self.body();
        let msg = if let Some(s) = body.get("error").and_then(|v| v.as_str()) { s.to_string() } else { self.to_string() };
        if status.is_server_error() {
            tracing::error!(error = %msg, "未处理异常");
        } else {
            tracing::info!(status = %status, error = %msg, "拒绝请求");
        }
        (status, Json(body)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
