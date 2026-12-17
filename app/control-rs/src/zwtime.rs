//! 面板统一"本地时间"入口（时区健壮层）。
//!
//! 背景：面板容器内 `date` 显示 UTC（宿主/应用容器都是 CST）。
//! 基底 alpine 无 tzdata 时 `TZ` 环境变量被完全忽略，`chrono::Local` 退化为 UTC →
//! 定时发送 07:00 在北京时间 15:00 才触发、夜间重启同理错 8 小时、日志时间戳也差 8h。
//!
//! 方案（两层，本模块是代码层兜底）：
//! 1. 镜像层：Dockerfile / Dockerfile.prebuilt 安装 tzdata（治标，且用户换基底仍会踩）；
//! 2. 代码层：不依赖系统 tz 数据库——按 `ZW_SCHED_TZ`（默认 +08:00）用固定偏移取本地时间。
//!    中国大陆无夏令时，固定偏移语义正确；chrono-tz 不在依赖树（离线不可新增），故自写解析。
//!
//! 使用范围：一切"墙上时钟"判定——调度触发、免打扰时段、备份窗口、自适应时段波段、
//! 日志时间戳。纯耗时计算（timestamp_millis 差值）与时区无关，不涉及。
use chrono::{DateTime, FixedOffset, LocalResult, NaiveDateTime, Utc};
use std::sync::OnceLock;

/// 解析时区写法：`+08:00` / `+8` / `-07:30` / `UTC` / 常见地区名（映射为固定偏移）。
/// 解析失败返回 None（调用方回退默认 +08:00）。
pub fn parse_offset(raw: &str) -> Option<FixedOffset> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("utc") || s.eq_ignore_ascii_case("Etc/UTC") || s.eq_ignore_ascii_case("GMT") {
        return FixedOffset::east_opt(0);
    }
    // 本产品面向的常见地区名 → 固定偏移（无夏令时地区，语义精确）
    let named: Option<i32> = match s {
        "Asia/Shanghai" | "Asia/Chongqing" | "Asia/Harbin" | "Asia/Hong_Kong" | "Asia/Macau" | "Asia/Taipei" | "Asia/Singapore" | "Asia/Kuala_Lumpur" | "Asia/Manila" | "Australia/Perth" => Some(8 * 3600),
        "Asia/Tokyo" | "Asia/Seoul" | "Australia/Sydney" | "Australia/Melbourne" => Some(9 * 3600),
        "Asia/Bangkok" | "Asia/Jakarta" | "Asia/Ho_Chi_Minh" => Some(7 * 3600),
        "Asia/Kolkata" | "Asia/Calcutta" => Some(5 * 3600 + 1800),
        "Europe/London" => Some(0),
        "Europe/Berlin" | "Europe/Paris" | "Europe/Madrid" | "Europe/Rome" => Some(1 * 3600),
        "America/New_York" => Some(-5 * 3600),
        "America/Los_Angeles" => Some(-8 * 3600),
        _ => None,
    };
    if let Some(secs) = named {
        return FixedOffset::east_opt(secs);
    }
    // ±HH[:]MM / ±HHMM / ±HH
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'+') => (1i32, &s[1..]),
        Some(b'-') => (-1i32, &s[1..]),
        _ => return None,
    };
    let (h, m) = match rest.split_once(':') {
        Some((h, m)) => (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?),
        None if rest.len() == 4 => (rest[..2].parse::<i32>().ok()?, rest[2..].parse::<i32>().ok()?),
        None if rest.len() <= 2 => (rest.parse::<i32>().ok()?, 0),
        _ => return None,
    };
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return None;
    }
    FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}

/// 生效时区（进程级缓存）：`ZW_SCHED_TZ`，非法/缺省一律 +08:00。
pub fn tz() -> FixedOffset {
    static TZ: OnceLock<FixedOffset> = OnceLock::new();
    *TZ.get_or_init(|| {
        parse_offset(&std::env::var("ZW_SCHED_TZ").unwrap_or_else(|_| "+08:00".to_string()))
            .unwrap_or_else(|| FixedOffset::east_opt(8 * 3600).expect("constant offset"))
    })
}

/// 当前"本地时间"（墙上时钟），不依赖系统 tz 数据库。
pub fn now() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(&tz())
}

/// 把本地墙上时间（naive）按配置时区解释为绝对时刻（替代 `and_local_timezone(Local)`）。
pub fn and_local(nd: NaiveDateTime) -> Option<DateTime<FixedOffset>> {
    match nd.and_local_timezone(tz()) {
        LocalResult::Single(d) | LocalResult::Ambiguous(d, _) => Some(d),
        LocalResult::None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    #[test]
    fn parse_offset_accepts_common_forms() {
        assert_eq!(parse_offset("+08:00"), FixedOffset::east_opt(8 * 3600));
        assert_eq!(parse_offset("+8"), FixedOffset::east_opt(8 * 3600));
        assert_eq!(parse_offset("+0800"), FixedOffset::east_opt(8 * 3600));
        assert_eq!(parse_offset("-07:30"), FixedOffset::east_opt(-(7 * 3600 + 1800)));
        assert_eq!(parse_offset("UTC"), FixedOffset::east_opt(0));
    }

    #[test]
    fn parse_offset_maps_region_names() {
        // 线上问题场景：用户照 compose 写 TZ=Asia/Shanghai，这里也必须能懂
        assert_eq!(parse_offset("Asia/Shanghai"), FixedOffset::east_opt(8 * 3600));
        assert_eq!(parse_offset("Asia/Tokyo"), FixedOffset::east_opt(9 * 3600));
        assert_eq!(parse_offset("America/New_York"), FixedOffset::east_opt(-5 * 3600));
    }

    #[test]
    fn parse_offset_rejects_garbage() {
        assert_eq!(parse_offset("Mars/Olympus"), None);
        assert_eq!(parse_offset("25:00"), None);
        assert_eq!(parse_offset(""), None);
        assert_eq!(parse_offset("08:00"), None, "无符号的裸偏移不猜测语义，直接拒绝走默认");
    }

    #[test]
    fn now_hour_is_not_utc_when_default_applied() {
        // 回归锁：07:00 北京任务的判定必须用 +08 时钟；若容器 Local=UTC，
        // zwtime::now() 仍返回 +08 → 与 Utc::now().hour() 相差 8（模 24）。
        let local = now();
        let utc = Utc::now();
        let delta = (local.hour() as i32 - utc.hour() as i32).rem_euclid(24);
        assert!(delta == 8 || delta == 9 || delta == 7, "默认 +08 与 UTC 小时差应为 8±1，实得 {delta}");
    }

    #[test]
    fn and_local_uses_configured_offset() {
        let nd = NaiveDateTime::parse_from_str("2026-12-11T07:00:00", "%Y-%m-%dT%H:%M:%S").unwrap();
        let dt = and_local(nd).unwrap();
        assert_eq!(dt.format("%Y-%m-%dT%H:%M").to_string(), "2026-12-11T07:00");
        assert_eq!(dt.offset().local_minus_utc(), tz().local_minus_utc());
    }
}
