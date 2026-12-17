//! 认证中间件：对齐 Node `http/hooks.ts` 的 authed / adminOnly。
//! 从 cookie 解会话 → 查用户 → 注入 req extensions；角色不符返回 403。
use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    users::PublicUser,
};
use axum::{
    extract::FromRequestParts,
    http::request::Parts,
};
use std::sync::Arc;

use crate::routes::COOKIE;

/// 由中间件解析出的当前用户，注入 request extensions。
#[derive(Debug, Clone)]
pub struct CurrentUser(pub PublicUser);

fn cookie_value(parts: &Parts, name: &str) -> Option<String> {
    parts.headers.get("cookie")?.to_str().ok()?.split(';')
        .find_map(|part| {
            let mut kv = part.trim().splitn(2, '=');
            if kv.next()? == name { kv.next().map(|v| v.to_string()) } else { None }
        })
}

/// 401 拒绝诊断（上传报障）：方法/路径/cookie 指纹摘要——只记 hash 前 8 位，不落敏感值。
fn deny_log(parts: &Parts, why: &str) {
    let fingerprint = cookie_value(parts, COOKIE)
        .map(|t| format!("{:08x}", rustix_hash_prefix(&t)))
        .unwrap_or_else(|| "-".to_string());
    tracing::info!(
        method = %parts.method,
        path = %parts.uri.path(),
        why,
        cookie_fp = %fingerprint,
        "[auth] 401 诊断"
    );
}

fn rustix_hash_prefix(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() { h ^= *b as u64; h = h.wrapping_mul(0x100000001b3); }
    h
}

/// 实现 FromRequestParts：任何 handler 声明 `user: CurrentUser` 即自动要求登录。
/// 未登录 → 401 {error:"未登录"}（与 Node authed 一致）。
impl FromRequestParts<Arc<AppState>> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let token = match cookie_value(parts, COOKIE) {
            Some(t) => t,
            None => { deny_log(parts, "无会话 cookie"); return Err(ApiError::Unauthorized); }
        };
        let rec = match state.sessions.get(&token) {
            Some(r) => r,
            None => { deny_log(parts, "cookie 指纹失效（会话不存在/过期）"); return Err(ApiError::Unauthorized); }
        };
        let account = match state.users.find_by_id(&rec.user_id) {
            Some(a) => a,
            None => { deny_log(parts, "会话指向的账号不存在"); return Err(ApiError::Unauthorized); }
        };
        if account.disabled { deny_log(parts, "账号已禁用"); return Err(ApiError::Unauthorized); }
        Ok(CurrentUser(account.public_view()))
    }
}

/// 系统管理员门禁：在 CurrentUser 之上校验 role == admin。
/// 未登录 → 401；角色不符 → 403 {error:"需要系统管理员权限"}。
#[allow(dead_code)]
pub struct AdminUser(pub PublicUser);

impl FromRequestParts<Arc<AppState>> for AdminUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> ApiResult<Self> {
        let CurrentUser(user) = CurrentUser::from_request_parts(parts, state).await?;
        if user.role != "admin" {
            return Err(ApiError::Forbidden("需要系统管理员权限".to_string()));
        }
        Ok(AdminUser(user))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_prefix_stable_and_distinguishing() {
        assert_eq!(rustix_hash_prefix("token-a"), rustix_hash_prefix("token-a"));
        assert_ne!(rustix_hash_prefix("token-a"), rustix_hash_prefix("token-b"));
    }
}
