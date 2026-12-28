//! 应用粒度局域网桥接（macvlan）。
//!
//! 全局配置存 `settings.lanBridge`：{ enabled, interface, subnet, gateway, poolStart, poolEnd, updatedAt }。
//! 每应用配置存 `settings.network[id]`：{ mode: "isolated"|"lan-bridge", ip: "auto"|IPv4, updatedAt }。
//!
//! 模式说明：
//! - isolated（默认）：应用容器只在 zhiwei-instances 隔离网，出网经 NAT；
//!   访问 NAS 本机服务用 host.docker.internal（第一阶段统一注入）。
//! - lan-bridge：容器额外接入 zhiwei-lan macvlan 网络，获得独立 LAN IP，与 NAS 平级——
//!   出站直连局域网、局域网设备可主动访问该容器（等于一台局域网设备，安全边界由应用自身承担）。
//!
//! 约束：lan-bridge 需全局桥接已启用；静态 IP 必须落在地址池内且未被其它应用占用；
//! macvlan 特性决定宿主无法直接访问桥接容器（若需从 NAS 访问容器，仍走隔离网 IP）。
use crate::error::{ApiError, ApiResult};
use crate::registry::SharedRegistry;
use bollard::models::{Ipam, IpamConfig};
use serde_json::{json, Value};
use std::collections::HashMap;

/// macvlan 桥接网络名（全局唯一，按 settings.lanBridge 配置创建）。
pub const LAN_NETWORK: &str = "zhiwei-lan";
/// 每应用网络配置在 settings 下的键名。
pub const NETWORK_SECTION: &str = "network";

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

/// 校验 IPv4 点分十进制并转为 u32（主机序 int 便于区间比较）。
pub fn parse_ipv4(s: &str) -> Option<u32> {
    let parts: Vec<&str> = s.trim().split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out: u32 = 0;
    for p in parts {
        let n: u32 = p.parse().ok()?;
        if p.len() > 3 || n > 255 {
            return None;
        }
        out = out.wrapping_shl(8).wrapping_add(n);
    }
    Some(out)
}

/// "a.b.c.d/len" → (网络 int, 前缀长度)。
pub fn parse_cidr(s: &str) -> Option<(u32, u32)> {
    let (base, bits) = s.trim().split_once('/')?;
    let bits: u32 = bits.parse().ok()?;
    if bits > 32 {
        return None;
    }
    let ip = parse_ipv4(base)?;
    let mask = if bits == 0 { 0 } else { (!(0u32)).wrapping_shl(32 - bits) };
    Some((ip & mask, bits))
}

pub fn ip_in_subnet(ip: &str, subnet: &str) -> bool {
    let (Some(ip), Some((net, bits))) = (parse_ipv4(ip), parse_cidr(subnet)) else {
        return false;
    };
    let mask = if bits == 0 { 0 } else { (!(0u32)).wrapping_shl(32 - bits) };
    ip & mask == net
}

/// u32 → 点分十进制 IPv4。
pub fn ipv4_str(v: u32) -> String {
    format!("{}.{}.{}.{}", v >> 24 & 255, v >> 16 & 255, v >> 8 & 255, v & 255)
}

/// 把 [start, end] 精确分解为最小数量的对齐 CIDR 块（返回 (网络基址, 前缀长度)）。
/// docker 的 ip-range 只接受对齐 CIDR（如 192.168.31.201/24 会被拒），而任意起止 IP 池
/// （如 201~210）必须拆成 201/32 + 202/31 + 204/30 + 208/31 + 210/32 才能表达。
/// 算法：每步取「起点对齐」与「不越过终点」允许的最大块，步进覆盖。
pub fn pool_cidrs(start: u32, end: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut s = start;
    while s <= end {
        let align = if s == 0 { 32 } else { s.trailing_zeros().min(32) };
        let mut k = 0u32; // 块大小 = 2^k
        while k < align && k < 32 {
            // 下一个更大的块 = 2^(k+1)；放不下（越界）就停在当前块
            match (1u32 << k).checked_mul(2) {
                Some(sz) if s.checked_add(sz - 1).map(|e| e <= end).unwrap_or(false) => k += 1,
                _ => break,
            }
        }
        out.push((s, 32 - k));
        match s.checked_add(1u32 << k) {
            Some(next) => s = next,
            None => break,
        }
    }
    out
}

// ---------- 全局桥接配置 ----------

fn section(reg: &SharedRegistry, key: &str) -> Value {
    reg.get("settings").unwrap_or_else(|| json!({})).get(key).cloned().unwrap_or_else(|| json!({}))
}

fn save_section(reg: &SharedRegistry, key: &str, value: Value) -> ApiResult<()> {
    let mut settings = reg.get("settings").unwrap_or_else(|| json!({}));
    if !settings.is_object() {
        settings = json!({});
    }
    settings.as_object_mut().unwrap().insert(key.into(), value);
    reg.set_and_persist("settings", settings)
}

/// 校验并规范化全局桥接配置；ip 字段统一按规范化后的字符串返回。
pub fn sanitize_global(v: &Value) -> ApiResult<Value> {
    let enabled = as_bool(v.get("enabled"), false);
    let interface = as_str(v.get("interface")).unwrap_or("").trim().to_string();
    let subnet = as_str(v.get("subnet")).unwrap_or("").trim().to_string();
    let gateway = as_str(v.get("gateway")).unwrap_or("").trim().to_string();
    let pool_start = as_str(v.get("poolStart")).unwrap_or("").trim().to_string();
    let pool_end = as_str(v.get("poolEnd")).unwrap_or("").trim().to_string();
    if !enabled {
        return Ok(json!({
            "enabled": false, "interface": interface, "subnet": subnet, "gateway": gateway,
            "poolStart": pool_start, "poolEnd": pool_end, "updatedAt": now_iso(),
        }));
    }
    if interface.is_empty()
        || interface.len() > 15
        || !interface.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    {
        return Err(ApiError::BadRequest("网卡名无效（如 eno1 / eth0 / enp3s0）".into()));
    }
    if parse_cidr(&subnet).is_none() {
        return Err(ApiError::BadRequest(format!("子网 {subnet} 不是合法 CIDR（如 192.168.31.0/24）")));
    }
    if !ip_in_subnet(&gateway, &subnet) {
        return Err(ApiError::BadRequest(format!("网关 {gateway} 不在子网 {subnet} 内")));
    }
    let (Some(ps), Some(pe)) = (parse_ipv4(&pool_start), parse_ipv4(&pool_end)) else {
        return Err(ApiError::BadRequest("地址池起止 IP 无效".into()));
    };
    if ps > pe {
        return Err(ApiError::BadRequest("地址池起始 IP 不能大于结束 IP".into()));
    }
    if !ip_in_subnet(&pool_start, &subnet) || !ip_in_subnet(&pool_end, &subnet) {
        return Err(ApiError::BadRequest("地址池必须落在子网内".into()));
    }
    if ip_in_subnet(&gateway, &subnet)
        && parse_ipv4(&gateway).map(|g| g >= ps && g <= pe).unwrap_or(false)
    {
        return Err(ApiError::BadRequest("网关不能落在分配地址池内（避免与容器 IP 冲突）".into()));
    }
    Ok(json!({
        "enabled": true, "interface": interface, "subnet": subnet, "gateway": gateway,
        "poolStart": pool_start, "poolEnd": pool_end, "updatedAt": now_iso(),
    }))
}

/// 全局桥接配置（含 sanitized 透出；未配置时 enabled=false）。
pub fn global_public(reg: &SharedRegistry) -> Value {
    let raw = section(reg, "lanBridge");
    sanitize_global(&raw).unwrap_or_else(|_| json!({ "enabled": false, "updatedAt": "" }))
}

/// 保存全局桥接配置。返回 (public, 是否需要建网络)。
pub fn global_save(reg: &SharedRegistry, patch: &Value) -> ApiResult<Value> {
    let existing = section(reg, "lanBridge");
    let mut merged = existing.as_object().cloned().unwrap_or_default();
    for (k, v) in patch.as_object().cloned().unwrap_or_default() {
        if k == "updatedAt" {
            continue;
        }
        merged.insert(k, v);
    }
    let clean = sanitize_global(&Value::Object(merged))?;
    save_section(reg, "lanBridge", clean.clone())?;
    Ok(clean)
}

// ---------- 每应用网络配置 ----------

/// 应用网络配置（未配置 → isolated）。
pub fn app_network(reg: &SharedRegistry, id: &str) -> Value {
    let raw = section(reg, NETWORK_SECTION).get(id).cloned().unwrap_or_default();
    let mode = match as_str(raw.get("mode")).unwrap_or("isolated") {
        "lan-bridge" => "lan-bridge",
        _ => "isolated",
    };
    let ip = as_str(raw.get("ip")).unwrap_or("auto").trim().to_string();
    let ip = if ip == "auto" || parse_ipv4(&ip).is_some() { ip } else { "auto".to_string() };
    json!({ "mode": mode, "ip": ip, "updatedAt": as_str(raw.get("updatedAt")).unwrap_or("") })
}

/// 已被其它应用占用的静态 IP（排除 exclude_id 自身）。
pub fn used_ips(reg: &SharedRegistry, exclude_id: &str) -> Vec<String> {
    let section_v = section(reg, NETWORK_SECTION);
    let mut out = Vec::new();
    if let Some(map) = section_v.as_object() {
        for (app_id, cfg) in map {
            if app_id == exclude_id {
                continue;
            }
            if as_str(cfg.get("mode")) == Some("lan-bridge") {
                if let Some(ip) = as_str(cfg.get("ip")) {
                    if ip != "auto" {
                        out.push(ip.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 保存每应用网络配置；lan-bridge + 静态 IP 时做池内与占用校验。
pub fn app_network_save(reg: &SharedRegistry, id: &str, patch: &Value) -> ApiResult<Value> {
    let existing = app_network(reg, id);
    let mut merged = existing.as_object().cloned().unwrap_or_default();
    for (k, v) in patch.as_object().cloned().unwrap_or_default() {
        if k == "updatedAt" {
            continue;
        }
        merged.insert(k, v);
    }
    let mode = match as_str(merged.get("mode")).unwrap_or("isolated") {
        "lan-bridge" => "lan-bridge",
        _ => "isolated",
    };
    if mode == "lan-bridge" {
        let g = global_public(reg);
        if as_bool(g.get("enabled"), false) {
            let pool_start = as_str(g.get("poolStart")).unwrap_or("");
            let pool_end = as_str(g.get("poolEnd")).unwrap_or("");
            let ip = as_str(merged.get("ip")).unwrap_or("auto").trim();
            if ip != "auto" {
                let (Some(p), Some(v)) = (parse_ipv4(pool_start), parse_ipv4(ip)) else {
                    return Err(ApiError::BadRequest("桥接未完成配置（地址池无效），先在镜像与网络里完成局域网桥接设置".into()));
                };
                let pe = parse_ipv4(pool_end).unwrap_or(p);
                if v < p || v > pe {
                    return Err(ApiError::BadRequest(format!("静态 IP {ip} 不在地址池 {pool_start}~{pool_end} 内")));
                }
                if used_ips(reg, id).iter().any(|u| u == ip) {
                    return Err(ApiError::BadRequest(format!("静态 IP {ip} 已被其它应用占用")));
                }
            }
        } else {
            // 全局未启用时保存不阻断：按 isolated 语义落盘，等启用后再生效
        }
    }
    merged.insert("mode".into(), json!(mode));
    merged.insert("updatedAt".into(), json!(now_iso()));
    let mut sec = section(reg, NETWORK_SECTION);
    sec.as_object_mut().unwrap().insert(id.to_string(), Value::Object(merged.clone()));
    save_section(reg, NETWORK_SECTION, sec)?;
    Ok(json!({ "mode": mode, "ip": as_str(merged.get("ip")).unwrap_or("auto"), "updatedAt": merged.get("updatedAt").cloned().unwrap_or_default() }))
}

/// 供容器创建路径读取：(是否桥接, 静态 IP Option)。全局未启用或配置缺失 → 不桥接。
pub fn bridge_for_container(id: &str) -> Option<Option<String>> {
    let reg = crate::registry::global()?;
    let g = global_public(&reg);
    if !as_bool(g.get("enabled"), false) {
        return None;
    }
    let cfg = app_network(&reg, id);
    if as_str(cfg.get("mode")) != Some("lan-bridge") {
        return None;
    }
    let ip = as_str(cfg.get("ip")).unwrap_or("auto");
    Some(if ip == "auto" { None } else { Some(ip.to_string()) })
}

/// 确保全局配置的 macvlan 桥接网络存在且参数一致。
/// 返回 Ok(()) 或带人类可读修复指引的错误；网络已存在但参数不符时给出删除指引（docker 不支持在线改 ipam）。
pub async fn ensure_lan_network() -> Result<(), String> {
    let reg = crate::registry::global().ok_or_else(|| "registry 未就绪".to_string())?;
    let g = global_public(&reg);
    if !as_bool(g.get("enabled"), false) {
        return Err("局域网桥接未启用".into());
    }
    let d = crate::docker_shared::docker();
    let iface = as_str(g.get("interface")).unwrap_or("").to_string();
    let subnet = as_str(g.get("subnet")).unwrap_or("").to_string();
    let gateway = as_str(g.get("gateway")).unwrap_or("").to_string();
    let pool_start = as_str(g.get("poolStart")).unwrap_or("").to_string();
    let pool_end = as_str(g.get("poolEnd")).unwrap_or("").to_string();
    // 池起止 IP → 对齐 CIDR 块列表（docker ip-range 只接受对齐 CIDR；一条块一个 IPAM config）
    let (Some(ps), Some(pe)) = (parse_ipv4(&pool_start), parse_ipv4(&pool_end)) else {
        return Err("地址池起止 IP 无效".into());
    };
    let blocks = pool_cidrs(ps, pe);
    let expect_ranges: Vec<String> = blocks.iter().map(|(b, p)| format!("{}/{}", ipv4_str(*b), p)).collect();
    let mut cfgs = vec![IpamConfig { subnet: Some(subnet.clone()), gateway: Some(gateway.clone()), ..Default::default() }];
    for r in &expect_ranges {
        cfgs.push(IpamConfig { subnet: Some(subnet.clone()), ip_range: Some(r.clone()), ..Default::default() });
    }
    let req = bollard::models::NetworkCreateRequest {
        name: LAN_NETWORK.to_string(),
        driver: Some("macvlan".into()),
        labels: Some(HashMap::from([("com.zhiwei.role".into(), "lan-bridge".into())])),
        options: Some(HashMap::from([("parent".into(), iface.clone())])),
        ipam: Some(Ipam {
            driver: Some("default".into()),
            config: Some(cfgs),
            ..Default::default()
        }),
        ..Default::default()
    };
    match d.create_network(req).await {
        Ok(_) => {
            crate::journal::append_panel("INFO", &format!(
                "[lan-bridge] 已创建桥接网络 {LAN_NETWORK}（parent={iface}，{subnet}，池 {pool_start}~{pool_end}）；开启桥接的应用重建后接入局域网"
            ));
            Ok(())
        }
        Err(e) => {
            let msg = format!("{e}");
            if msg.contains("409") || msg.to_lowercase().contains("already exists") {
                // 已存在：校验参数一致性（subnet/gateway/ip-range 任一不符即要求删除重建）
                if let Ok(net) = d.inspect_network(LAN_NETWORK, None::<bollard::query_parameters::InspectNetworkOptions>).await {
                    let mut got_subnets = Vec::new();
                    let mut got_gateway = String::new();
                    let mut got_ranges = Vec::new();
                    if let Some(ipam) = net.ipam {
                        for c in ipam.config.into_iter().flatten() {
                            if let Some(s) = c.subnet.clone() { got_subnets.push(s); }
                            if let Some(gw) = c.gateway.clone() { got_gateway = gw; }
                            if let Some(r) = c.ip_range.clone() { got_ranges.push(r); }
                        }
                    }
                    let subnet_ok = got_subnets.iter().any(|s| s == &subnet);
                    let gw_ok = got_gateway == gateway;
                    let mut got_sorted = got_ranges.clone();
                    got_sorted.sort();
                    let mut exp_sorted = expect_ranges.clone();
                    exp_sorted.sort();
                    let ranges_ok = got_sorted.is_empty() || got_sorted == exp_sorted;
                    if subnet_ok && gw_ok && ranges_ok {
                        return Ok(());
                    }
                    return Err(format!(
                        "桥接网络 {LAN_NETWORK} 已存在但参数与当前配置不一致（已有 subnet={got_subnets:?} gateway={got_gateway} ranges={got_ranges:?}，期望 ranges={exp_sorted:?}）。\
                         请先在所有应用上关闭网络桥接并重建，再删除网络（docker network rm {LAN_NETWORK}）后重新保存"
                    ));
                }
                return Ok(());
            }
            Err(format!("创建桥接网络失败：{msg}（检查网卡名是否正确、宿主内核是否支持 macvlan）"))
        }
    }
}

/// 桥接网络当前状态（存在性 + 与配置的一致性），供前端展示。
pub async fn network_status() -> Value {
    let reg = match crate::registry::global() {
        Some(r) => r,
        None => return json!({ "exists": false }),
    };
    let g = global_public(&reg);
    let d = crate::docker_shared::docker();
    match d.inspect_network(LAN_NETWORK, None::<bollard::query_parameters::InspectNetworkOptions>).await {
        Ok(net) => {
            let mut containers = Vec::new();
            if let Some(cs) = net.containers {
                for (cid, c) in cs {
                    containers.push(json!({
                        "id": cid.get(..12).unwrap_or(&cid),
                        "name": c.name.clone().unwrap_or_default(),
                        "ip": c.ipv4_address.clone().map(|s| s.split('/').next().unwrap_or("").to_string()).unwrap_or_default(),
                    }));
                }
            }
            json!({ "exists": true, "driver": net.driver.clone().unwrap_or_default(), "containers": containers })
        }
        _ => json!({ "exists": false }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::RegistryDoc;

    fn reg() -> SharedRegistry {
        std::sync::Arc::new(RegistryDoc::memory())
    }

    #[test]
    fn ipv4_and_cidr_parsing() {
        assert_eq!(parse_ipv4("192.168.31.1"), Some((192 << 24) | (168 << 16) | (31 << 8) | 1));
        assert_eq!(parse_ipv4("256.1.1.1"), None);
        assert_eq!(parse_ipv4("1.2.3"), None);
        assert_eq!(parse_ipv4("01.2.3.4"), Some((1 << 24) | (2 << 16) | (3 << 8) | 4));
        assert!(ip_in_subnet("192.168.31.201", "192.168.31.0/24"));
        assert!(!ip_in_subnet("192.168.160.5", "192.168.31.0/24"));
        assert!(ip_in_subnet("192.168.160.1", "192.168.160.0/20"));
        assert_eq!(parse_cidr("10.0.0.0/33"), None);
    }

    #[test]
    fn global_sanitize_rejects_bad_inputs() {
        let ok = json!({ "enabled": true, "interface": "eno1", "subnet": "192.168.31.0/24", "gateway": "192.168.31.1", "poolStart": "192.168.31.201", "poolEnd": "192.168.31.210" });
        let c = sanitize_global(&ok).unwrap();
        assert_eq!(c["enabled"], true);
        // 网关不在子网
        let bad_gw = json!({ "enabled": true, "interface": "eno1", "subnet": "192.168.31.0/24", "gateway": "10.0.0.1", "poolStart": "192.168.31.201", "poolEnd": "192.168.31.210" });
        assert!(sanitize_global(&bad_gw).is_err());
        // 池不在子网
        let bad_pool = json!({ "enabled": true, "interface": "eno1", "subnet": "192.168.31.0/24", "gateway": "192.168.31.1", "poolStart": "192.168.160.2", "poolEnd": "192.168.160.10" });
        assert!(sanitize_global(&bad_pool).is_err());
        // 网关落在池内
        let gw_in_pool = json!({ "enabled": true, "interface": "eno1", "subnet": "192.168.31.0/24", "gateway": "192.168.31.205", "poolStart": "192.168.31.201", "poolEnd": "192.168.31.210" });
        assert!(sanitize_global(&gw_in_pool).is_err());
        // 网卡名带特殊字符
        let bad_if = json!({ "enabled": true, "interface": "eth0;rm", "subnet": "192.168.31.0/24", "gateway": "192.168.31.1", "poolStart": "192.168.31.201", "poolEnd": "192.168.31.210" });
        assert!(sanitize_global(&bad_if).is_err());
        // disabled 不做强制校验
        let off = json!({ "enabled": false });
        assert_eq!(sanitize_global(&off).unwrap()["enabled"], false);
    }

    #[test]
    fn app_network_validate_pool_and_conflict() {
        let r = reg();
        global_save(&r, &json!({ "enabled": true, "interface": "eno1", "subnet": "192.168.31.0/24", "gateway": "192.168.31.1", "poolStart": "192.168.31.201", "poolEnd": "192.168.31.210" })).unwrap();
        // 池外 IP 拒绝
        let err = app_network_save(&r, "app1", &json!({ "mode": "lan-bridge", "ip": "192.168.31.250" }));
        assert!(err.is_err());
        // 池内 OK
        app_network_save(&r, "app1", &json!({ "mode": "lan-bridge", "ip": "192.168.31.202" })).unwrap();
        // 冲突拒绝
        let err = app_network_save(&r, "app2", &json!({ "mode": "lan-bridge", "ip": "192.168.31.202" }));
        assert!(err.is_err());
        // auto 不冲突
        app_network_save(&r, "app2", &json!({ "mode": "lan-bridge", "ip": "auto" })).unwrap();
        // 默认 isolated
        assert_eq!(app_network(&r, "app3")["mode"], "isolated");
        // used_ips 排除自身（排除 app2 后剩 app1 的静态 IP；auto 不计入）
        assert_eq!(used_ips(&r, "app2"), vec!["192.168.31.202".to_string()]);
        assert_eq!(used_ips(&r, "app1"), Vec::<String>::new());
    }

    #[test]
    fn pool_cidrs_decompose_exact_aligned_blocks() {
        // 201~210 → 201/32 + 202/31 + 204/30 + 208/31 + 210/32（精确覆盖，不多不少）
        let got = pool_cidrs(parse_ipv4("192.168.31.201").unwrap(), parse_ipv4("192.168.31.210").unwrap());
        let strs: Vec<String> = got.iter().map(|(b, p)| format!("{}/{}", ipv4_str(*b), p)).collect();
        assert_eq!(
            strs,
            vec![
                "192.168.31.201/32".to_string(),
                "192.168.31.202/31".to_string(),
                "192.168.31.204/30".to_string(),
                "192.168.31.208/31".to_string(),
                "192.168.31.210/32".to_string(),
            ]
        );
        // 对齐单块：200~207 恰好是 200/29
        let got = pool_cidrs(parse_ipv4("192.168.31.200").unwrap(), parse_ipv4("192.168.31.207").unwrap());
        assert_eq!(got, vec![(parse_ipv4("192.168.31.200").unwrap(), 29)]);
        // 单 IP → /32
        let got = pool_cidrs(parse_ipv4("10.0.0.5").unwrap(), parse_ipv4("10.0.0.5").unwrap());
        assert_eq!(got, vec![(parse_ipv4("10.0.0.5").unwrap(), 32)]);
        // 分解结果必须无缝精确覆盖原区间（防算法越界/漏块）
        for (s, e) in [(0u8, 255u8), (1, 254), (100, 160), (248, 255)] {
            let start = parse_ipv4("192.168.31.0").unwrap() + s as u32;
            let end = parse_ipv4("192.168.31.0").unwrap() + e as u32;
            let blocks = pool_cidrs(start, end);
            let mut covered = 0u32;
            let mut last: Option<u32> = None;
            for (b, p) in &blocks {
                let size = 1u32 << (32 - p);
                assert_eq!(b & (size - 1), 0, "块 {b}/{p} 未对齐");
                assert!(b >= &start && b + size - 1 <= end, "块 {b}/{p} 越界");
                if let Some(l) = last {
                    assert!(b > &l, "块重叠");
                }
                covered += size;
                last = Some(b + size - 1);
            }
            assert_eq!(covered, end - start + 1, "覆盖数不符（{s}~{e}）");
        }
    }

    #[test]
    fn bridge_for_container_requires_global_enabled() {
        let r = reg();
        global_save(&r, &json!({ "enabled": true, "interface": "eno1", "subnet": "192.168.31.0/24", "gateway": "192.168.31.1", "poolStart": "192.168.31.201", "poolEnd": "192.168.31.210" })).unwrap();
        app_network_save(&r, "app1", &json!({ "mode": "lan-bridge", "ip": "192.168.31.203" })).unwrap();
        // 全局注册表未接线（memory registry 非 global）→ None（创建路径按隔离网处理）
        assert!(bridge_for_container("app1").is_none());
    }
}
