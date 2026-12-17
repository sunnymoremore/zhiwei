//! P3 只读端点（无 Docker 依赖）：
//!   GET /api/admin/feedback/categories  —— 静态分类表
//!   GET /api/public/community           —— 社区入口链接（登录可读）
//!   GET /api/admin/service-log          —— 面板日志按时间范围过滤（管理员）
//! 依赖 Docker 的 /api/apps 与 /api/admin/inspect 推迟到 P5（bollard 就绪）。
use crate::{
    auth::{AdminUser, CurrentUser},
    error::{ApiError, ApiResult},
    state::AppState,
};
use axum::{extract::{Query, State}, response::IntoResponse, Json};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

const DEFAULT_GITHUB_REPO: &str = "sunnymoremore/zhiwei";

#[derive(Debug, Deserialize)]
pub struct RangeQuery {
    pub range: Option<String>,
}

/// GET /api/admin/feedback/categories
pub async fn feedback_categories(_admin: AdminUser) -> Json<serde_json::Value> {
    Json(json!({ "items": [
        { "key": "bug",    "label": "功能异常" },
        { "key": "deploy", "label": "安装部署" },
        { "key": "idea",   "label": "功能建议" },
        { "key": "other",  "label": "其他" },
    ]}))
}

/// GET /api/public/community
pub async fn public_community(
    State(s): State<Arc<AppState>>,
    _user: CurrentUser,
) -> Json<serde_json::Value> {
    let (repo, updated_at) = s.github_public();
    let repo = if repo.is_empty() { DEFAULT_GITHUB_REPO.to_string() } else { repo };
    let html = format!("https://github.com/{repo}");
    Json(json!({
        "repo": repo,
        "star": format!("{html}#readme"),
        "fork": format!("https://github.com/{repo}/fork"),
        "issues": format!("https://github.com/{repo}/issues"),
        "pullRequests": format!("https://github.com/{repo}/pulls"),
        "contributing": format!("https://github.com/{repo}/blob/main/CONTRIBUTING.md"),
        "configured": updated_at.is_some(),
    }))
}

fn range_to_ms(range: Option<&str>) -> Option<u64> {
    let hours = match range.unwrap_or("24h") {
        "24h" => 24u64,
        "7d" => 7 * 24,
        "30d" => 30 * 24,
        "1y" => 365 * 24,
        _ => return None,
    };
    Some(hours * 3_600_000)
}

/// 解析行首时间戳（本地墙上时间 `2026-12-01 20:52:10.123` 或旧 ISO `...Z`）。
/// 与 Node `stampToMs` 一致：本地格式按本地时区解释；旧 ISO 走 Date.parse 等价。
fn stamp_to_ms(stamp: &str) -> Option<i64> {
    let b = stamp.as_bytes();
    if b.len() >= 23 && b[4] == b'-' && b[7] == b'-' && b[10] == b' ' {
        let num = |a: usize, z: usize| -> Option<i64> {
            std::str::from_utf8(&b[a..z]).ok()?.parse().ok()
        };
        if let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se), Some(ms)) =
            (num(0,4), num(5,7), num(8,10), num(11,13), num(14,16), num(17,19), num(20,23))
        {
            // 本地时区偏移（秒），用于把墙上时间换算成 epoch
            let offset = local_offset_secs();
            let days = days_from_civil(y, mo, d);
            return Some((days * 86400 + h * 3600 + mi * 60 + se - offset) * 1000 + ms);
        }
    }
    // 旧 ISO 格式：交给 chrono 风格的手动解析（YYYY-MM-DDTHH:MM:SS.sssZ）
    if b.len() >= 24 && b[10] == b'T' && b[b.len()-1] == b'Z' {
        let num = |a: usize, z: usize| -> Option<i64> {
            std::str::from_utf8(&b[a..z]).ok()?.parse().ok()
        };
        if let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) =
            (num(0,4), num(5,7), num(8,10), num(11,13), num(14,16), num(17,19))
        {
            let days = days_from_civil(y, mo, d);
            return Some((days * 86400 + h * 3600 + mi * 60 + se) * 1000);
        }
    }
    None
}

/// 本地时区 UTC 偏移（秒，东八区 = -28800）。用 libc localtime_r 的逆推：
/// 比较 localtime 与 gmtime 同一时刻的差。
fn local_offset_secs() -> i64 {
    // 简化：macOS/Linux 通过 /etc/localtime 的 TZ 判断过于复杂；
    // 用 std::time 无法直接取时区，故尝试读 TZ 环境变量，默认按系统时区。
    // 实际部署在 NAS（Docker，通常 UTC 或宿主时区），这里用更稳妥的方式：
    // 调用 date +%z 解析。仅首次调用，成本可忽略。
    use std::process::Command;
    if let Ok(out) = Command::new("date").arg("+%z").output() {
        if let Ok(s) = String::from_utf8(out.stdout) {
            let s = s.trim();
            if s.len() == 5 {
                let sign = if &s[0..1] == "-" { -1i64 } else { 1 };
                if let (Ok(h), Ok(m)) = (s[1..3].parse::<i64>(), s[3..5].parse::<i64>()) {
                    // UTC 偏移（秒）：东八区 +0800 → +28800。
                    // epoch = 本地墙上时间对应的 UTC 秒 = wall - 28800（见 stamp_to_ms）。
                    return sign * (h * 3600 + m * 60);
                }
            }
        }
    }
    0
}

/// Howard Hinnant 的 civil date → days since 1970-01-01。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 对齐 Node filterSince：无时间戳的行继承上一行判定，保留多行堆栈。
fn filter_since(text: &str, since_ms: i64) -> String {
    if text.is_empty() { return String::new(); }
    let mut out = Vec::new();
    let mut keep = false;
    for line in text.split('\n') {
        if let Some(stamp) = leading_stamp(line) {
            if let Some(at) = stamp_to_ms(stamp) {
                keep = at >= since_ms;
            }
        }
        if keep { out.push(line); }
    }
    out.join("\n")
}

/// 提取行首 `[stamp ...]` 中的 stamp。
fn leading_stamp(line: &str) -> Option<&str> {
    let s = line.strip_prefix('[')?;
    let end = s.find(']')?;
    let inner = &s[..end];
    // 新格式 `[2026-12-01 20:52:10.123 LEVEL]` → stamp 是前 23 字符
    if inner.len() >= 23 && inner.is_char_boundary(23) && inner.as_bytes()[4] == b'-' && inner.as_bytes()[10] == b' ' {
        return Some(&inner[..23]);
    }
    // 旧格式 `[2026-12-01T20:52:10.123Z]`
    if inner.len() >= 24 && inner.as_bytes()[10] == b'T' {
        return Some(inner);
    }
    None
}

/// GET /api/admin/service-log?range=24h|7d|30d|1y
pub async fn service_log(
    State(s): State<Arc<AppState>>,
    _admin: AdminUser,
    Query(q): Query<RangeQuery>,
) -> ApiResult<axum::response::Response> {
    let ms = range_to_ms(q.range.as_deref())
        .ok_or_else(|| ApiError::BadRequest("时间范围非法（24h/7d/30d/1y）".to_string()))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let since = now - ms as i64;
    let text = std::fs::read_to_string(s.log_file())
        .unwrap_or_default();
    let filtered = filter_since(&text, since).trim_end().to_string();
    let body = if filtered.is_empty() { "（暂无面板日志）".to_string() } else { filtered };
    Ok(([(axum::http::header::CONTENT_TYPE, "text/plain; charset=utf-8")], body).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_values_match_node() {
        assert_eq!(range_to_ms(None), Some(24 * 3_600_000));
        assert_eq!(range_to_ms(Some("7d")), Some(7 * 24 * 3_600_000));
        assert_eq!(range_to_ms(Some("1y")), Some(365 * 24 * 3_600_000));
        assert_eq!(range_to_ms(Some("bogus")), None);
    }

    #[test]
    fn filter_since_keeps_multiline_stack() {
        let text = [
            "[2026-12-01 10:00:00.000 INFO] old entry",
            "[2026-12-07 10:00:00.000 INFO] new entry",
            "  at handler.ts:42",
            "[2026-12-07 10:01:00.000 ERROR] another new",
        ].join("\n");
        // since = 2026-12-05 → 只保留新条目 + 无时间戳的堆栈行
        let since = stamp_to_ms("2026-12-05 00:00:00.000").unwrap();
        let out = filter_since(&text, since);
        assert!(!out.contains("old entry"), "旧行须被过滤");
        assert!(out.contains("new entry"), "新行须保留");
        assert!(out.contains("at handler.ts:42"), "无时间戳行须继承上一行判定");
        assert!(out.contains("another new"));
    }

    #[test]
    fn civil_date_epoch_matches_utc() {
        // 1970-01-01 → 0；2000-01-01 → 946684800
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 1, 1), 10957);
    }
}

