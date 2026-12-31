//! 首批路由：与 Node `http/routes/auth.ts` 的公开端点行为对齐。
//! 迁移范围：/api/public/version、/api/session/open|close|whoami。
use crate::{
    error::{ApiError, ApiResult},
    state::AppState,
    users::UserStore,
};
use axum::{
    extract::State,
    http::{header::SET_COOKIE, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const COOKIE: &str = "zhiwei_sess";

#[derive(Debug, Deserialize)]
pub struct LoginBody {
    pub username: Option<String>,
    pub password: Option<String>,
}

/// 简易登录失败计数（对齐 Node 的 ip/user 双键限速，15 分钟窗口）+ 登录路由级 30 次/分钟。
#[derive(Debug, Default)]
pub struct LoginGuard {
    fails: Mutex<std::collections::HashMap<String, (u32, Instant)>>,
    hits: Mutex<std::collections::HashMap<String, Vec<Instant>>>,
}

impl LoginGuard {
    pub fn allowed(&self, key: &str, max: u32) -> bool {
        let mut map = self.fails.lock().unwrap();
        let now = Instant::now();
        map.retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(900));
        let count = map.get(key).map(|(c, _)| *c).unwrap_or(0);
        count < max
    }
    pub fn record(&self, key: &str) {
        let mut map = self.fails.lock().unwrap();
        let entry = map.entry(key.to_string()).or_insert((0, Instant::now()));
        entry.0 += 1;
        entry.1 = Instant::now();
    }
    pub fn clear(&self, key: &str) {
        self.fails.lock().unwrap().remove(key);
    }
    /// 登录路由级限速（对齐 Node @fastify/rate-limit 30/min/IP）：60s 滑动窗口内第 31 次起拒绝。
    /// 每次尝试（无论成败）都计数，防暴力枚举撞库。
    pub fn route_ok(&self, ip: &str) -> bool {
        const WINDOW: Duration = Duration::from_secs(60);
        const MAX_PER_MIN: usize = 30;
        let mut map = self.hits.lock().unwrap();
        let now = Instant::now();
        let list = map.entry(format!("r:{ip}")).or_default();
        list.retain(|t| now.duration_since(*t) < WINDOW);
        let ok = list.len() < MAX_PER_MIN;
        if ok {
            list.push(now);
        }
        ok
    }
}

/// 真实客户端 IP：security_gate 中间件解析（可信代理才采信 XFF）并插入扩展；
/// 测试/直连场景缺扩展时回退 "unknown"，与 Node trustProxy 语义对齐。
#[derive(Clone, Debug)]
pub struct ClientIp(pub String);

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        let ip = parts.extensions.get::<ClientIp>().cloned().unwrap_or(ClientIp("unknown".into()));
        std::future::ready(Ok(ip))
    }
}

/// GET /api/public/version —— 只返回 current，与 Node 一致。
/// 对齐 Node `core/release.ts`：APP_VERSION 优先、ZW_VERSION 兜底、都没有则 dev。
/// 灰度切流后前端登录页版本号由本端点提供，硬编码 version 会显示错误，必须读 env。
pub async fn public_version(State(_s): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let version = std::env::var("APP_VERSION")
        .or_else(|_| std::env::var("ZW_VERSION"))
        .unwrap_or_else(|_| "dev".to_string());
    // 面板二进制按 amd64/arm64 分别构建，进程 ARCH 即宿主架构（x86_64 / aarch64）。
    // 前端据此隐藏该架构不支持的应用类型（如 Betterbird 仅 x86）。
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    };
    Json(json!({ "current": version.trim(), "arch": arch }))
}

/// 从 HeaderMap 取 cookie 值。
fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get("cookie")?.to_str().ok()?.split(';')
        .find_map(|part| {
            let mut kv = part.trim().splitn(2, '=');
            if kv.next()? == name { kv.next().map(|v| v.to_string()) } else { None }
        })
}

/// POST /api/session/open
pub async fn session_open(
    State(s): State<Arc<AppState>>,
    ip: ClientIp,
    _headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> ApiResult<Response> {
    // 限速三层（对齐 Node）：①登录路由 30 次/分钟/IP；②失败计数 ip:20；③失败计数 ip|user:5。
    // IP 由 security_gate 按"可信代理才采信 XFF"解析——经 fnConnect/反代时各用户各自计数，
    // 不会被反代 IP 连坐锁死；XFF 伪造在直连场景下无效。
    let peer = ip.0;
    if !s.login_guard.route_ok(&peer) {
        return Err(ApiError::TooManyLogins);
    }
    let ip_key = format!("ip:{peer}");
    let username = body.username.clone().unwrap_or_default();
    let user_key = format!("u:{peer}|{username}");
    if !s.login_guard.allowed(&ip_key, 20) || !s.login_guard.allowed(&user_key, 5) {
        return Err(ApiError::TooManyLogins);
    }

    let u = s.users.find_by_name(&username);
    let ok = u.as_ref().map(|u| !u.disabled && UserStore::check_password(u, &body.password.clone().unwrap_or_default()))
        .unwrap_or(false);
    if !ok {
        s.login_guard.record(&ip_key);
        s.login_guard.record(&user_key);
        return Err(ApiError::BadCredentials);
    }
    let u = u.unwrap();
    s.login_guard.clear(&ip_key);
    s.login_guard.clear(&user_key);
    // 对齐 Node：记录 lastLoginAt（失败不影响登录响应）。
    s.users.touch_login(&u.id);
    let token = s.sessions.create(&u.id);
    let max_age = s.session_days() * 86_400;
    let cookie = format!(
        "{COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}"
    );
    Ok((StatusCode::OK, [(SET_COOKIE, cookie)], Json(json!({ "user": u.public_view() }))).into_response())
}

/// POST /api/session/close
pub async fn session_close(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    s.sessions.destroy(cookie_value(&headers, COOKIE).as_deref());
    let clear = format!("{COOKIE}=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax");
    (StatusCode::OK, [(SET_COOKIE, clear)], Json(json!({ "ok": true }))).into_response()
}

/// GET /api/session/whoami
pub async fn session_whoami(
    State(s): State<Arc<AppState>>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    let token = cookie_value(&headers, COOKIE).ok_or(ApiError::Unauthorized)?;
    let rec = s.sessions.get(&token).ok_or(ApiError::Unauthorized)?;
    let u = s.users.find_by_id(&rec.user_id).ok_or(ApiError::Unauthorized)?;
    Ok(Json(json!({ "user": u.public_view() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 登录路由级限速：同 IP 60s 内第 31 次起拒绝；不同 IP 互不影响。
    #[test]
    fn login_guard_route_limit_30_per_min() {
        let g = LoginGuard::default();
        for i in 0..30 {
            assert!(g.route_ok("1.2.3.4"), "第 {} 次应放行", i + 1);
        }
        assert!(!g.route_ok("1.2.3.4"), "第 31 次应拒绝");
        assert!(g.route_ok("5.6.7.8"), "不同 IP 互不影响");
        assert!(g.route_ok("2001:db8::1"), "IPv6 键正常");
    }
}
