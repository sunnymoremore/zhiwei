//! Host 头白名单策略（忠实移植 Node `system/hostguard/{ip,policy}.ts`）。
//!
//! 用途：DNS 重绑定守卫。反代/公网部署时，浏览器可能把 Host 指向攻击者可控的多级域名，
//! 而 X-Forwarded-Host 伪造内部地址。仅当 Host 本身可信（白名单或内网地址）时才信任
//! X-Forwarded-Host。`/remote` 桌面反代（含 WebSocket 升级）与 `/api` 都应过此门。

use std::sync::OnceLock;

/// 去掉 Host 头的端口并小写；保留 IPv6 方括号（使 `[::1]` 被 loopback 判定识别）。
pub fn parse_host(header_host: Option<&str>) -> String {
    let raw = match header_host {
        Some(s) => s.trim(),
        None => return String::new(),
    };
    if raw.is_empty() {
        return String::new();
    }
    if raw.starts_with('[') {
        return match raw.find(']') {
            Some(end) => raw[..=end].to_lowercase(),
            None => String::new(),
        };
    }
    match raw.rfind(':') {
        Some(port_at) if port_at > 0 => raw[..port_at].to_lowercase(),
        _ => raw.to_lowercase(),
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

fn octets_of(host: &str) -> Option<[u8; 4]> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out = [0u8; 4];
    for (i, p) in parts.iter().enumerate() {
        // 仅接受 1~3 位十进制、无符号、≤255
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let n: u32 = p.parse().ok()?;
        if n > 255 {
            return None;
        }
        out[i] = n as u8;
    }
    Some(out)
}

fn in_v4_network(octets: [u8; 4], base: [u8; 4], prefix: u32) -> bool {
    let to_u32 = |o: [u8; 4]| u32::from_be_bytes(o);
    let mask = if prefix == 0 {
        0u32
    } else {
        (!0u32) << (32 - prefix)
    };
    (to_u32(octets) & mask) == (to_u32(base) & mask)
}

/// 私网/内网 IPv4：10/8、172.16/12、192.168/16、169.254/16(link-local)、100.64/10(CGNAT)。
pub fn is_private_ipv4(host: &str) -> bool {
    let Some(oct) = octets_of(host) else {
        return false;
    };
    const NETS: [([u8; 4], u32); 5] = [
        ([10, 0, 0, 0], 8),
        ([172, 16, 0, 0], 12),
        ([192, 168, 0, 0], 16),
        ([169, 254, 0, 0], 16),
        ([100, 64, 0, 0], 10),
    ];
    NETS.iter().any(|(b, p)| in_v4_network(oct, *b, *p))
}

/// IPv6 字面量：fc00::/7（含 Tailscale ULA）与 fe80::/10 link-local 视为私网。
pub fn is_private_ipv6(host: &str) -> bool {
    let mut value = host.to_string();
    if value.starts_with('[') && value.ends_with(']') {
        value = value[1..value.len() - 1].to_string();
    }
    if let Some(zone) = value.find('%') {
        value = value[..zone].to_string();
    }
    value = value.to_lowercase();
    if !value.contains(':') || !value.chars().all(|c| c.is_ascii_hexdigit() || c == ':') {
        return false;
    }
    let first = value.split(':').next().unwrap_or("");
    if first.is_empty() {
        return false; // "::1" 由 loopback 判定处理
    }
    let padded = format!("{:0>4}", first);
    let hi = match usize::from_str_radix(&crate::txt::trunc_chars(&padded, 2), 16) {
        Ok(v) => v,
        Err(_) => return false,
    };
    if hi == 0xfc || hi == 0xfd {
        return true;
    }
    if hi == 0xfe {
        let next = match usize::from_str_radix(&padded[2..4], 16) {
            Ok(v) => v,
            Err(_) => return false,
        };
        return (0x80..=0xbf).contains(&next);
    }
    false
}

fn is_ip_literal(bare: &str) -> bool {
    bare.parse::<std::net::Ipv4Addr>().is_ok() || bare.parse::<std::net::Ipv6Addr>().is_ok()
}

/// 面板在反代后 Host 头常见形态：IP、localhost、或单标签容器名——绝不可能是可控的多级域名。
pub fn is_internal_upstream_host(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    let bare = if host.starts_with('[') {
        host.trim_matches(|c| c == '[' || c == ']')
    } else {
        host
    };
    is_loopback_host(host) || is_ip_literal(bare) || !bare.contains('.')
}

/// 解析 `ZW_ALLOWED_HOSTS`（逗号分隔，小写去重）。
pub fn parse_allowed_hosts(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else { return Vec::new() };
    let mut v: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    v.sort();
    v.dedup();
    v
}

pub fn is_allowed_host(host: &str, allowlist: &[String]) -> bool {
    if host.is_empty() {
        return false;
    }
    if is_loopback_host(host) || is_private_ipv4(host) || is_private_ipv6(host) {
        return true;
    }
    for entry in allowlist {
        if entry == host {
            return true;
        }
        if !entry.starts_with("*.") {
            continue;
        }
        let suffix = &entry[1..]; // ".example.com"：匹配子域，不匹配裸域
        if host.len() > suffix.len() && host.ends_with(suffix) {
            return true;
        }
    }
    false
}

/// 给定 Host + X-Forwarded-Host + 白名单 → 是否放行（对齐 isRequestHostAllowed）。
pub fn is_request_host_allowed(
    host_header: Option<&str>,
    forwarded_host_header: Option<&str>,
    allowlist: &[String],
) -> bool {
    let host = parse_host(host_header);
    if is_allowed_host(&host, allowlist) {
        return true;
    }
    if !is_internal_upstream_host(&host) {
        return false;
    }
    let Some(fwd) = forwarded_host_header else { return false };
    let first = fwd.split(',').next().unwrap_or("").trim();
    if first.is_empty() {
        return false;
    }
    is_allowed_host(&parse_host(Some(first)), allowlist)
}

/// 进程级白名单（读一次 `ZW_ALLOWED_HOSTS`）。
pub fn allowed_hosts() -> &'static Vec<String> {
    static H: OnceLock<Vec<String>> = OnceLock::new();
    H.get_or_init(|| parse_allowed_hosts(std::env::var("ZW_ALLOWED_HOSTS").ok().as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_host_strips_port_lowercases() {
        assert_eq!(parse_host(Some("Example.COM:8080")), "example.com");
        assert_eq!(parse_host(Some("example.com")), "example.com");
        assert_eq!(parse_host(Some("[::1]:28888")), "[::1]");
        assert_eq!(parse_host(None), "");
    }

    #[test]
    fn loopback_and_private() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_private_ipv4("10.1.2.3"));
        assert!(is_private_ipv4("172.20.0.1"));
        assert!(!is_private_ipv4("172.32.0.1")); // 172.16/12 不含 172.32
        assert!(is_private_ipv4("192.168.1.20"));
        assert!(is_private_ipv4("169.254.1.1"));
        assert!(is_private_ipv4("100.64.5.6")); // CGNAT
        assert!(!is_private_ipv4("100.128.0.1")); // 100.64/10 不含 100.128
        assert!(is_private_ipv6("fd7a:112c::1")); // ULA
        assert!(is_private_ipv6("fe80::1%eth0")); // link-local + zone
        assert!(!is_private_ipv6("2606:4700::1")); // public
    }

    #[test]
    fn internal_upstream_host() {
        assert!(is_internal_upstream_host("127.0.0.1"));
        assert!(is_internal_upstream_host("192.168.1.5"));
        assert!(is_internal_upstream_host("panel")); // 单标签容器名
        assert!(is_internal_upstream_host("[::1]"));
        assert!(!is_internal_upstream_host("evil.example.com")); // 多级域名不可控
    }

    #[test]
    fn wildcard_allowlist() {
        let allow = parse_allowed_hosts(Some("nas.example.com, *.home.arpa, nas.example.com"));
        assert_eq!(allow.len(), 2); // 去重
        assert!(is_allowed_host("nas.example.com", &allow));
        assert!(is_allowed_host("a.home.arpa", &allow)); // 子域匹配
        assert!(!is_allowed_host("home.arpa", &allow)); // 裸域不匹配 *.home.arpa
        assert!(!is_allowed_host("evil.com", &allow));
    }

    #[test]
    fn request_host_trusts_forwarded_only_when_host_internal() {
        let allow = parse_allowed_hosts(Some("public.example.com"));
        // 白名单命中
        assert!(is_request_host_allowed(Some("public.example.com"), None, &allow));
        // 内网地址直接放行
        assert!(is_request_host_allowed(Some("192.168.1.10:28888"), None, &allow));
        // Host 是可控多级域名且不在白名单 → 拒绝（即便伪造 XFH）
        assert!(!is_request_host_allowed(Some("evil.attacker.com"), Some("public.example.com"), &allow));
        // Host 是内部地址、XFH 是白名单域 → 放行（反代链）
        assert!(is_request_host_allowed(Some("127.0.0.1:8080"), Some("public.example.com"), &allow));
    }
}
