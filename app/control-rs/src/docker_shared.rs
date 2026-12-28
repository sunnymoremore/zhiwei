//! Docker 层共享设施（对齐 Node `instances/docker/shared.ts` + `net.ts` + `exec.ts`）。
//! bollard 0.22：Options 在 query_parameters，请求体/响应模型在 models。

use bollard::container::LogOutput;
use bollard::Docker;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use tokio::sync::Mutex;

use bollard::models::{ContainerInspectResponse, ContainerSummary, Ipam, IpamConfig};

// ---------- 应用镜像引用（对齐 shared.resolveWechatImage / setWechatImage） ----------
// 版本解耦（1.2.1 起）：应用镜像 tag 不再跟随面板 ZW_VERSION（面板与应用各自独立发版），
// 由 image_registry::effective_wechat_image() 统一解析：持久化配置（系统管理「镜像与网络」）
// 优先，其次 env ZW_WECHAT_IMAGE / ZW_WECHAT_TAG，最后内置默认 ghcr.io/sunnymoremore/zhiwei-wechat:latest。
// 启动时 image_registry::apply_to_runtime() 已把生效值写入 WECHAT_IMAGE 缓存；这里只做兜底。
fn resolve_wechat_image() -> String {
    crate::image_registry::effective_wechat_image()
}

static WECHAT_IMAGE: RwLock<Option<String>> = RwLock::new(None);

pub fn wechat_image() -> String {
    {
        let g = WECHAT_IMAGE.read().unwrap();
        if let Some(v) = g.as_ref() {
            return v.clone();
        }
    }
    let v = resolve_wechat_image();
    *WECHAT_IMAGE.write().unwrap() = Some(v.clone());
    v
}

pub fn set_wechat_image(v: String) {
    *WECHAT_IMAGE.write().unwrap() = Some(v);
}

// ---------- 环境配置常量（对齐 shared.ts） ----------
pub fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}
pub fn env_num(key: &str) -> f64 {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0.0)
}
pub fn env_bool_strict(key: &str) -> bool {
    matches!(std::env::var(key).unwrap_or_default().to_lowercase().as_str(), "1" | "true" | "yes")
}

pub fn puid() -> String {
    env_or("PUID", "1000")
}
pub fn pgid() -> String {
    env_or("PGID", "1000")
}
pub fn tz() -> String {
    env_or("TZ", "Asia/Shanghai")
}
pub const SHM_SIZE: i64 = 1024 * 1024 * 1024;
pub fn enable_gpu() -> bool {
    std::env::var("ZW_ENABLE_GPU").as_deref() == Ok("1")
}
pub fn spoof_os() -> bool {
    std::env::var("ZW_SPOOF_OS").as_deref() != Ok("0")
}
pub fn a11y_tree() -> bool {
    std::env::var("ZW_A11Y_TREE").as_deref() != Ok("0")
}
pub fn no_ipv6() -> bool {
    env_bool_strict("ZW_DISABLE_IPV6") || !Path::new("/proc/net/if_inet6").exists()
}
pub fn instance_mem() -> i64 {
    let gb = env_num("ZW_INSTANCE_MEM_GB");
    if gb > 0.0 {
        (gb * 1024.0 * 1024.0 * 1024.0).floor() as i64
    } else {
        0
    }
}
pub fn instance_cpu_quota() -> i64 {
    let cores = env_num("ZW_INSTANCE_CPU_CORES");
    if cores > 0.0 {
        (cores * 100000.0).round() as i64
    } else {
        0
    }
}
/// 容器实际 binds（漂移检测用）；容器不存在/inspect 失败 → 空。
pub async fn inspect_container_binds(container: &str) -> Option<Vec<String>> {
    let d = docker();
    let info = d.inspect_container(container, None).await.ok()?;
    Some(info.host_config.as_ref().and_then(|h| h.binds.clone()).unwrap_or_default())
}

/// docker inspect Mounts 的 Destination 集合（mount_drift 验收口径）。
pub async fn inspect_container_mount_destinations(container: &str) -> Vec<String> {
    let d = docker();
    match d.inspect_container(container, None).await.ok() {
        Some(info) => info
            .mounts
            .unwrap_or_default()
            .iter()
            .filter_map(|m| m.destination.clone())
            .collect(),
        None => Vec::new(),
    }
}

/// 纯函数（供单测）：Mounts.Destination 集合不含 /shared → mount_drift=true。
pub fn mount_drift_from_destinations(destinations: &[String]) -> bool {
    !destinations.iter().any(|d| d == "/shared")
}

pub fn shared_dir() -> String {
    if let Some(d) = shared_cfg_override().and_then(|c| c.dir) {
        return d;
    }
    env_or("ZW_SHARED_DIR", "").trim().to_string()
}

/// 测试专用：共享配置是进程级全局态（SHARED_CFG 覆盖 + env），涉它的测试必须持锁串行，
/// 否则并行测试互相覆盖导致偶发失败（v1.2.0-snapshot 实测）。
#[cfg(test)]
pub static SHARED_CFG_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub fn shared_ro() -> bool {
    if let Some(ro) = shared_cfg_override().and_then(|c| c.ro) {
        return ro;
    }
    env_bool_strict("ZW_SHARED_RO")
}
pub fn shared_isolation() -> &'static str {
    if let Some(iso) = shared_cfg_override().and_then(|c| c.isolation) {
        return if iso == "user" { "user" } else { "global" };
    }
    if env_or("ZW_SHARED_ISOLATION", "global").trim().to_lowercase() == "user" {
        "user"
    } else {
        "global"
    }
}

/// 共享文件库配置（面板「文件」菜单可改，settings 持久化优先、env 兜底）。
#[derive(Debug, Clone, Default)]
pub struct SharedCfg {
    pub dir: Option<String>,
    pub isolation: Option<String>,
    pub ro: Option<bool>,
}

static SHARED_CFG: std::sync::RwLock<Option<SharedCfg>> = std::sync::RwLock::new(None);

pub fn shared_cfg_override() -> Option<SharedCfg> {
    SHARED_CFG.read().unwrap().clone()
}

/// 设置内存覆盖（不持久化；持久化由 admin 端点写 registry.settings.sharedConfig 完成）。
pub fn set_shared_override(cfg: SharedCfg) {
    *SHARED_CFG.write().unwrap() = Some(cfg);
}

/// 从 registry settings 恢复覆盖（面板启动时调用），无记录则保持 env 行为。
pub fn hydrate_shared_override(settings: &serde_json::Value) {
    let c = settings.get("sharedConfig");
    if c.is_none() {
        return;
    }
    let c = c.unwrap();
    set_shared_override(SharedCfg {
        dir: c.get("dir").and_then(|v| v.as_str()).map(|s| s.trim().to_string()),
        isolation: c.get("isolation").and_then(|v| v.as_str()).map(|s| s.to_string()),
        ro: c.get("ro").and_then(|v| v.as_bool()),
    });
}
pub fn pull_stall_ms() -> u64 {
    1000 * 60 * std::env::var("ZW_PULL_STALL_MIN").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(5).max(2)
}

// ---------- Docker 客户端单例 ----------
static DOCKER: OnceLock<Docker> = OnceLock::new();

/// 与 NAS docker daemon 协商的 API 版本（docker 28.5.2 最大支持 1.51；bollard 默认 1.57 太新会 400）。
const DOCKER_API_VERSION: &bollard::ClientVersion = &bollard::ClientVersion {
    major_version: 1,
    minor_version: 51,
};

/// 默认 Docker 地址：与历史行为一致，未设 DOCKER_HOST 时直连挂进来的 socket。
const DEFAULT_DOCKER_HOST: &str = "unix:///var/run/docker.sock";

/// Docker 连接地址解析结果（纯数据，便于单测，不依赖环境变量或真实连接）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum DockerEndpoint {
    /// Unix socket（含 `unix://` 前缀或裸路径）。
    Unix(String),
    /// TCP/HTTP（socket-proxy overlay 走这里，如 `tcp://socket-guard:2375`）。
    Http(String),
}

/// 把 DOCKER_HOST 取值解析为连接端点。规则对齐 Docker CLI / bollard：
/// - 空 / `unix://` / 裸路径 → Unix（裸路径按 unix 处理，兼容历史直接填 `/var/run/docker.sock`）；
/// - `tcp://` / `http://` → Http；`https://` 去掉前缀后同样交给 http（overlay 用不到 TLS，内部网明文）；
/// - 其它带 scheme 的按 Http 处理（bollard 的 connect_with_http 会自行剥离 scheme）。
fn parse_docker_host(host: &str) -> DockerEndpoint {
    let h = host.trim();
    if h.is_empty() {
        return DockerEndpoint::Unix("/var/run/docker.sock".into());
    }
    if let Some(rest) = h.strip_prefix("unix://") {
        return DockerEndpoint::Unix(rest.to_string());
    }
    // 裸路径（不含 ://）按 unix socket 处理。
    if !h.contains("://") {
        return DockerEndpoint::Unix(h.to_string());
    }
    let rest = h
        .strip_prefix("tcp://")
        .or_else(|| h.strip_prefix("http://"))
        .or_else(|| h.strip_prefix("https://"))
        .unwrap_or(h);
    DockerEndpoint::Http(rest.to_string())
}

/// 按端点构造 bollard 连接，统一保留 API 版本 1.51 与 30s 超时。
/// 显式 30s 请求超时（对齐 Node dockerode）：任一 docker API 调用（含流式 exec/attach）
/// 超过 30s 即返回 Err，绝不无限挂起——否则单 worker runtime 会被饿死、面板无响应。
fn connect_docker(host: &str) -> Result<Docker, bollard::errors::Error> {
    match parse_docker_host(host) {
        DockerEndpoint::Unix(path) => Docker::connect_with_unix(&path, 30, DOCKER_API_VERSION),
        DockerEndpoint::Http(addr) => Docker::connect_with_http(&addr, 30, DOCKER_API_VERSION),
    }
}

/// 当前生效的 Docker 地址：读 DOCKER_HOST，未设置时回退默认 socket。
fn docker_host() -> String {
    std::env::var("DOCKER_HOST").unwrap_or_else(|_| DEFAULT_DOCKER_HOST.to_string())
}

/// 必得的 Docker 连接。**绝不 panic**：无可用 Docker（本机开发/影子实例，或地址不可达）时
/// 回退到一个必然失败的 http 连接，后续所有操作返回 Err，由调用方已有的 `is_ok()/ok()/match` 优雅处理。
/// 需要真实 Docker 的端点应优先用 `docker_opt()` 做显式降级（返回 None 走 fail-closed）。
pub fn docker() -> &'static Docker {
    DOCKER.get_or_init(|| {
        connect_docker(&docker_host()).unwrap_or_else(|_| {
            // 优雅降级：指向本机一个无人监听的端口，任何操作立即 ECONNREFUSED → Err。
            Docker::connect_with_http("http://127.0.0.1:1", 1, DOCKER_API_VERSION)
                .expect("bollard http 客户端构造失败（内部错误，非环境问题）")
        })
    })
}

/// 可选的 Docker 连接：无可用 Docker 环境返回 None（调用方优雅降级，不 panic）。
/// 每次尝试真实连接——若 `docker()` 已缓存了降级 http 客户端，这里会用真连接覆盖。
pub fn docker_opt() -> Option<&'static Docker> {
    if let Ok(d) = connect_docker(&docker_host()) {
        let _ = DOCKER.set(d);
        return DOCKER.get();
    }
    None
}

// ---------- 伪装身份派生（对齐 realisticHostname / realisticMac） ----------
pub fn realistic_hostname(id: &str) -> String {
    let words = ["deepin", "lenovo", "thinkpad", "matebook", "xiaoxin", "legion", "dell", "asus", "desktop", "home"];
    let mut h: u32 = 0;
    for c in id.chars() {
        h = h.wrapping_mul(31).wrapping_add(c as u32);
    }
    let w = words[(h % words.len() as u32) as usize];
    let n = ((h >> 8) % 900) + 100;
    format!("{w}-pc-{n}")
}

pub fn realistic_mac(id: &str) -> String {
    let ouis = ["001b21", "8c1645", "00e04c", "0021cc", "3c970e", "001422", "b827eb"];
    let mut h: u32 = 0;
    for c in id.chars() {
        h = h.wrapping_mul(131).wrapping_add(c as u32);
    }
    let oui = ouis[(h % ouis.len() as u32) as usize];
    let hex = |n: u32| format!("{:02x}", n & 0xff);
    let tail = format!("{}{}{}", hex(h >> 3), hex(h >> 11), hex(h >> 19));
    let full = format!("{oui}{tail}");
    let chars: Vec<char> = full.chars().collect();
    let parts: Vec<String> = chars.chunks(2).map(|c| c.iter().collect()).collect();
    parts.join(":")
}

// ---------- 同一应用重建串行化（对齐 withLifecycle） ----------
static LIFECYCLE_CHAINS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
fn chains() -> &'static Mutex<HashMap<String, Arc<Mutex<()>>>> {
    LIFECYCLE_CHAINS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub async fn with_lifecycle<F, T>(inst_id: &str, f: F) -> T
where
    F: std::future::Future<Output = T>,
{
    let lock = {
        let mut map = chains().lock().await;
        map.entry(inst_id.to_string()).or_default().clone()
    };
    let _guard = lock.lock().await;
    f.await
}

// ---------- exec（对齐 exec.ts） ----------
/// 容器内执行命令并返回 stdout；失败时优先带出 stderr。user 默认 abc。
/// "用户未就绪"错误短暂重试（容器初始化中 abc 用户可能尚未建好）。
pub async fn exec_capture(container_name: &str, cmd: &[&str], user: &str) -> Result<String, String> {
    let Some(d) = docker_opt() else { return Err("docker.sock 不可用".into()) };
    let mut last_err = String::new();
    for _ in 0..8 {
        let opts = bollard::exec::CreateExecOptions::<String> {
            cmd: Some(cmd.iter().map(|s| s.to_string()).collect()),
            attach_stdout: Some(true),
            attach_stderr: Some(true),
            tty: Some(false),
            user: Some(user.to_string()),
            ..Default::default()
        };
    match d.create_exec(container_name, opts).await {
        Ok(res) => return exec_collect_with_stdin(d, &res.id, None).await,
        Err(e) => {
                let msg = format!("{e}");
                if !msg.contains("no matching entries in passwd") && !msg.to_lowercase().contains("unable to find user") {
                    return Err(msg);
                }
                last_err = msg;
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            }
        }
    }
    Err(format!("容器仍在初始化（桌面用户未就绪），请等待约十几秒后重试（{last_err}）"))
}

/// 与 `exec_capture` 相同，但通过 stdin 传入敏感数据（如 GitHub 登录密码），
/// 避免出现在命令行参数、环境变量或进程列表里。stdout/stderr 仍按整体 UTF-8 解码。
pub async fn exec_capture_stdin(container_name: &str, cmd: &[&str], user: &str, stdin: Vec<u8>) -> Result<String, String> {
    let Some(d) = docker_opt() else { return Err("docker.sock 不可用".into()) };
    let opts = bollard::exec::CreateExecOptions::<String> {
        cmd: Some(cmd.iter().map(|s| s.to_string()).collect()),
        attach_stdin: Some(true),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(false),
        user: Some(user.to_string()),
        ..Default::default()
    };
    let res = d.create_exec(container_name, opts).await.map_err(|e| format!("{e}"))?;
    exec_collect_with_stdin(d, &res.id, Some(stdin)).await
}

async fn exec_collect_with_stdin(d: &Docker, exec_id: &str, stdin: Option<Vec<u8>>) -> Result<String, String> {
    let started = d
        .start_exec(exec_id, Some(bollard::exec::StartExecOptions { detach: false, tty: false, output_capacity: None }))
        .await
        .map_err(|e| format!("{e}"))?;
    // 先攒原始字节、最后整体解码一次：docker exec 流按网络分块，多字节 UTF-8 字符
    // （如中文文件名）可能被拆到两个 chunk，逐 chunk lossy 解码会把半个字符变成 U+FFFD（♦♦♦）。
    let mut out: Vec<u8> = Vec::new();
    let mut err: Vec<u8> = Vec::new();
    if let bollard::exec::StartExecResults::Attached { mut output, mut input } = started {
        let writer = stdin.map(|payload| {
            tokio::spawn(async move {
                use tokio::io::AsyncWriteExt;
                let _ = input.write_all(&payload).await;
                let _ = input.flush().await;
                let _ = input.shutdown().await;
            })
        });
        while let Some(chunk) = output.next().await {
            match chunk {
                Ok(LogOutput::StdOut { message }) | Ok(LogOutput::Console { message }) => out.extend_from_slice(&message),
                Ok(LogOutput::StdErr { message }) => err.extend_from_slice(&message),
                Ok(_) => {}
                Err(e) => return Err(format!("{e}")),
            }
        }
        if let Some(w) = writer {
            let _ = w.await;
        }
    }
    let out = decode_stream(&out);
    let err = decode_stream(&err);
    let info = d.inspect_exec(exec_id).await.map_err(|e| format!("{e}"))?;
    if let Some(code) = info.exit_code {
        if code != 0 {
            let msg = if !err.trim().is_empty() {
                err
            } else if !out.trim().is_empty() {
                out
            } else {
                format!("命令执行失败，退出码 {code}")
            };
            return Err(msg.trim().to_string());
        }
    }
    Ok(if out.trim().is_empty() { err } else { out })
}

/// 分块字节流的整体 UTF-8 解码（无效字节替换为 U+FFFD，但不因 chunk 边界误伤完整字符）。
fn decode_stream(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::decode_stream;

    /// 「金」= E9 87 91，被网络分块拆成 E9 | 87 91…：逐 chunk lossy 会产出 3 个 U+FFFD，
    /// 整体解码必须还原完整字符（文件列表偶发 ♦♦♦ 乱码的回归测试）。
    #[test]
    fn multibyte_char_split_across_chunks_survives() {
        let mut full = Vec::new();
        full.extend_from_slice("金保信".as_bytes());
        full.push(b'\t');
        full.extend_from_slice(b"16384");
        // 模拟坏分块：在「金」的 3 字节中间切开
        let a = &full[..2]; // E9 87
        let b = &full[2..]; // 91 保信 \t 16384
        let joined = decode_stream(&[a, b].concat());
        assert_eq!(joined, "金保信\t16384");
        // 对照：逐 chunk 解码确实会坏（证明测试有效）
        let per_chunk = format!("{}{}", String::from_utf8_lossy(a), String::from_utf8_lossy(b));
        assert_ne!(per_chunk, joined);
    }

    #[test]
    fn genuinely_invalid_bytes_still_replace() {
        assert_eq!(decode_stream(&[0xFF, b'a']), "\u{FFFD}a");
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 同 exec_capture 但收集二进制 stdout（截图等），非零退出抛错。
pub async fn exec_capture_binary(container_name: &str, cmd: &[&str], user: &str) -> Result<Vec<u8>, String> {
    let d = docker();
    let opts = bollard::exec::CreateExecOptions::<String> {
        cmd: Some(cmd.iter().map(|s| s.to_string()).collect()),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(false),
        user: Some(user.to_string()),
        ..Default::default()
    };
    let res = d.create_exec(container_name, opts).await.map_err(|e| format!("{e}"))?;
    let started = d
        .start_exec(&res.id, Some(bollard::exec::StartExecOptions { detach: false, tty: false, output_capacity: None }))
        .await
        .map_err(|e| format!("{e}"))?;
    let mut out: Vec<u8> = Vec::new();
    let mut err = String::new();
    if let bollard::exec::StartExecResults::Attached { mut output, .. } = started {
        while let Some(chunk) = output.next().await {
            match chunk {
                Ok(LogOutput::StdOut { message }) | Ok(LogOutput::Console { message }) => out.extend_from_slice(&message),
                Ok(LogOutput::StdErr { message }) => err.push_str(&String::from_utf8_lossy(&message)),
                Ok(_) => {}
                Err(e) => return Err(format!("{e}")),
            }
        }
    }
    let info = d.inspect_exec(&res.id).await.map_err(|e| format!("{e}"))?;
    if let Some(code) = info.exit_code {
        if code != 0 && !err.trim().is_empty() {
            return Err(err.trim().to_string());
        }
    }
    Ok(out)
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 触发应用安装/更新（分离模式，立即返回）。
pub async fn trigger_app_ops(container_name: &str, app_type: &str, action: &str) -> Result<(), String> {
    let script = format!("if [ -x /zw/app-ops.sh ]; then /zw/app-ops.sh {app_type} {action}; else /zw/wechat-ops.sh {action}; fi");
    let d = docker();
    let opts = bollard::exec::CreateExecOptions::<String> {
        cmd: Some(vec!["bash".into(), "-c".into(), script]),
        attach_stdout: Some(false),
        attach_stderr: Some(false),
        user: Some("abc".into()),
        ..Default::default()
    };
    let res = d.create_exec(container_name, opts).await.map_err(|e| format!("{e}"))?;
    d.start_exec(&res.id, Some(bollard::exec::StartExecOptions { detach: true, tty: false, output_capacity: None }))
        .await
        .map_err(|e| format!("{e}"))?;
    Ok(())
}

// ---------- 容器 inspect 缓存（1s TTL，对齐 lifecycle.inspectContainer） ----------
type InspectCache = Arc<RwLock<HashMap<String, (std::time::Instant, Arc<ContainerInspectResponse>)>>>;
static INSPECT_CACHE: OnceLock<InspectCache> = OnceLock::new();
fn inspect_cache() -> &'static InspectCache {
    INSPECT_CACHE.get_or_init(|| Arc::new(RwLock::new(HashMap::new())))
}

pub async fn inspect_container(container_name: &str) -> Option<Arc<ContainerInspectResponse>> {
    const TTL: std::time::Duration = std::time::Duration::from_secs(1);
    let cache = inspect_cache();
    if let Some((at, v)) = cache.read().unwrap().get(container_name) {
        if at.elapsed() < TTL {
            return Some(v.clone());
        }
    }
    match docker().inspect_container(container_name, None).await {
        Ok(info) => {
            let arc = Arc::new(info);
            cache.write().unwrap().insert(container_name.to_string(), (std::time::Instant::now(), arc.clone()));
            Some(arc)
        }
        Err(e) => {
            // 区分「容器确实不存在（404）」与「瞬时失败（守护进程忙/超时/套接字抖动）」。
            let gone = matches!(
                &e,
                bollard::errors::Error::DockerResponseServerError { status_code: 404, .. }
            );
            if gone {
                // 确证移除：清缓存返回 None，让上层如实显示 missing。
                cache.write().unwrap().remove(container_name);
                return None;
            }
            // 瞬时失败：复用上一次成功值（哪怕已过期），绝不用「空默认值」投毒缓存。
            // 否则 instance_runtime 会把伪响应判成 stopped → 前端 offline → 拆掉正在用的
            // 桌面 iframe → 重连风暴诱发 KasmVNC 多连接卡死（kasmtech/KasmVNC#371）。
            cache.read().unwrap().get(container_name).map(|(_, v)| v.clone())
        }
    }
}

pub fn invalidate_inspect(container_name: &str) {
    inspect_cache().write().unwrap().remove(container_name);
}

/// 容器运行态：running / stopped / missing。
pub async fn instance_runtime(container_name: &str) -> &'static str {
    match inspect_container(container_name).await {
        None => "missing",
        Some(info) => match info.state.as_ref().and_then(|s| s.running) {
            Some(true) => "running",
            _ => "stopped",
        },
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
pub async fn app_uptime_seconds(container_name: &str) -> Option<f64> {
    let info = inspect_container(container_name).await?;
    if info.state.as_ref().and_then(|s| s.running) != Some(true) {
        return None;
    }
    let started = info.state.as_ref().and_then(|s| s.started_at.as_deref()).unwrap_or("");
    let t = chrono::DateTime::parse_from_rfc3339(started).ok()?;
    Some(((chrono::Utc::now() - t.to_utc()).num_milliseconds() as f64 / 1000.0).max(0.0))
}

// ---------- 容器日志 tail（对齐 transfer.instanceLogs） ----------
pub async fn instance_logs(container_name: &str, tail: usize) -> Result<String, String> {
    let opts = bollard::query_parameters::LogsOptions {
        stdout: true,
        stderr: true,
        tail: tail.to_string(),
        timestamps: true,
        follow: false,
        ..Default::default()
    };
    let stream = docker().logs(container_name, Some(opts));
    let mut out = String::new();
    let mut stream = std::pin::pin!(stream);
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(LogOutput::StdOut { message }) | Ok(LogOutput::StdErr { message }) | Ok(LogOutput::Console { message }) => {
                out.push_str(&String::from_utf8_lossy(&message));
            }
            Ok(_) => {}
            Err(e) => return Err(format!("{e}")),
        }
    }
    Ok(out)
}

// ---------- 应用内存占用（对齐 lifecycle.appMemoryCapMB / instanceMemoryForView） ----------
type MemCache = Arc<RwLock<HashMap<String, (std::time::Instant, i64)>>>;
static MEM_VIEW_CACHE: OnceLock<MemCache> = OnceLock::new();
fn mem_view_cache() -> &'static MemCache {
    MEM_VIEW_CACHE.get_or_init(|| Arc::new(RwLock::new(HashMap::new())))
}

pub async fn app_memory_cap_mb(container_name: &str) -> i64 {
    let opts = bollard::query_parameters::StatsOptions { stream: false, one_shot: false };
    let stream = docker().stats(container_name, Some(opts));
    let mut stream = std::pin::pin!(stream);
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(s) => {
                let usage = s.memory_stats.as_ref().and_then(|m| m.usage).unwrap_or(0);
                let inactive = s
                    .memory_stats
                    .as_ref()
                    .and_then(|m| m.stats.as_ref())
                    .map(|st| {
                        st.get("inactive_file").copied().or_else(|| st.get("total_inactive_file").copied()).unwrap_or(0)
                    })
                    .unwrap_or(0);
                let bytes = (usage as i64 - inactive as i64).max(0);
                return (bytes / 1024 / 1024) as i64;
            }
            Err(_) => return 0,
        }
    }
    0
}

/// 前端"安全"对话框 5s 轮询复用 3s 内的值。
pub async fn instance_memory_for_view(inst_id: &str, container_name: &str) -> i64 {
    const TTL: std::time::Duration = std::time::Duration::from_secs(3);
    let cache = mem_view_cache();
    if let Some((at, v)) = cache.read().unwrap().get(inst_id) {
        if at.elapsed() < TTL {
            return *v;
        }
    }
    let v = app_memory_cap_mb(container_name).await;
    cache.write().unwrap().insert(inst_id.to_string(), (std::time::Instant::now(), v));
    v
}

// ---------- 面板自身容器发现与应用网络（对齐 net.ts 核心） ----------
static EXPLICIT_NETWORK: OnceLock<Option<String>> = OnceLock::new();
pub fn explicit_network() -> Option<String> {
    EXPLICIT_NETWORK
        .get_or_init(|| {
            let n = env_or("ZW_DOCKER_NETWORK", "").trim().to_string();
            if n.is_empty() { None } else { Some(n) }
        })
        .clone()
}
pub const INSTANCE_NETWORK: &str = "zhiwei-instances";
/// 应用容器统一注入的宿主别名：host.docker.internal → 应用专用网络网关 IP。
/// 注意不能用 dockerd 的 host-gateway 关键字——它解析到 docker0 默认网桥地址（172.17.0.1），
/// 从自定义网络容器访问同样被宿主 hairpin 丢包（NAS 实锤）；必须直接写 zhiwei-instances 的网关 IP。
/// 子网已随 INSTANCE_NET_SUBNET 锁定，两者一致性由单测保证。
pub const HOST_ALIAS_NAME: &str = "host.docker.internal";
/// 应用专用网络固定子网：别名指向其网关 IP，子网漂移会导致别名失效，创建时锁定。
pub const INSTANCE_NET_SUBNET: &str = "192.168.160.0/20";
/// 应用专用网络固定网关（= INSTANCE_NET_SUBNET 的网关地址，也是 host.docker.internal 的实际落点）。
pub const INSTANCE_NET_GATEWAY: &str = "192.168.160.1";
/// extra_hosts 注入项（host:ip 格式）。
pub fn host_alias_entry() -> String {
    format!("{HOST_ALIAS_NAME}:{INSTANCE_NET_GATEWAY}")
}

fn self_id_from_mounts() -> Option<String> {
    if let Ok(m) = std::fs::read_to_string("/proc/self/mountinfo") {
        for line in m.lines() {
            if let Some(idx) = line.find("/etc/") {
                let head = &line[..idx];
                for seg in head.split('/').rev() {
                    if seg.len() == 64 && seg.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Some(seg.to_string());
                    }
                }
                if let Some(pos) = head.find("overlay-containers/") {
                    let rest = &head[pos + "overlay-containers/".len()..];
                    let id = rest.split('/').next().unwrap_or("");
                    if id.len() == 64 && id.chars().all(|c| c.is_ascii_hexdigit()) {
                        return Some(id.to_string());
                    }
                }
            }
        }
    }
    None
}

/// 找面板自身容器（mountinfo ID → hostname → 已知名）。
pub async fn inspect_self() -> Option<ContainerInspectResponse> {
    let candidates = [
        self_id_from_mounts(),
        Some(std::fs::read_to_string("/etc/hostname").unwrap_or_default().trim().to_string()),
        Some(env_or("ZW_PANEL_CONTAINER", "zhiwei-panel")),
    ];
    for cand in candidates.into_iter().flatten() {
        if cand.is_empty() {
            continue;
        }
        if let Ok(info) = docker().inspect_container(&cand, None).await {
            return Some(info);
        }
    }
    None
}

fn nets_of(self_info: &ContainerInspectResponse) -> Vec<String> {
    let mut names: Vec<String> = self_info
        .network_settings
        .as_ref()
        .and_then(|ns| ns.networks.as_ref())
        .map(|n| n.keys().cloned().collect())
        .unwrap_or_default();
    names.retain(|n| n != "none" && n != "host");
    names.sort();
    names
}

static ISOLATED_NET: RwLock<Option<(String, String)>> = RwLock::new(None); // (subnet, gateway)
static NETWORK_NAME: RwLock<Option<String>> = RwLock::new(None);
static NETWORK_WARNED: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
#[allow(dead_code)] // P6b-3c 引擎接入后消费
static DOCKER_READY: AtomicBool = AtomicBool::new(false);

fn warn_network_once(key: &str, msg: &str) {
    // 用 try_lock 而非 blocking_lock：后者在 tokio 异步 runtime 工作线程内阻塞会 panic
    // （"Cannot block the current thread from within a runtime"），导致 handler 断连。
    // 争用仅发生在并发首告警瞬间，best-effort 去重，争用时跳过告警即可。
    let set = NETWORK_WARNED.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
    let Ok(mut s) = set.try_lock() else { return };
    if s.insert(key.to_string()) {
        super::journal::append_panel("WARN", msg);
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 等待 Docker 可达（对齐 awaitDockerReady；本机无 docker.sock 返回 false）。
pub async fn await_docker_ready(max_ms: u64) -> bool {
    if std::env::var("DOCKER_HOST").is_err() && !Path::new("/var/run/docker.sock").exists() {
        return false;
    }
    let t0 = std::time::Instant::now();
    let mut last_err = String::new();
    while t0.elapsed().as_millis() < max_ms as u128 {
        match docker().ping().await {
            Ok(_) => {
                DOCKER_READY.store(true, Ordering::Relaxed);
                return true;
            }
            Err(e) => {
                last_err = format!("{e}");
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        }
    }
    super::journal::append_panel(
        "ERROR",
        &format!(
            "{} 秒内连不上 Docker（{last_err}），应用相关功能暂不可用；请检查 docker.sock 挂载或 socket-proxy 容器",
            max_ms / 1000
        ),
    );
    false
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
pub fn docker_ready() -> bool {
    DOCKER_READY.load(Ordering::Relaxed)
}

async fn attach_self_to_instance_network(self_info: &ContainerInspectResponse) -> Result<(), String> {
    let d = docker();
    let mut info = d.inspect_network(INSTANCE_NETWORK, None).await.ok();
    if info.is_none() {
        let req = bollard::models::NetworkCreateRequest {
            name: INSTANCE_NETWORK.to_string(),
            driver: Some("bridge".into()),
            labels: Some(HashMap::from([("com.zhiwei.role".into(), "instances".into())])),
            // 固定子网：应用容器注入的 host.docker.internal 指向网关 IP（192.168.160.1），
            // 子网一旦漂移该别名失效，因此创建时显式锁定。
            ipam: Some(Ipam {
                driver: Some("default".into()),
                config: Some(vec![IpamConfig {
                    subnet: Some(INSTANCE_NET_SUBNET.into()),
                    gateway: Some(INSTANCE_NET_GATEWAY.into()),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Err(e) = d.create_network(req).await {
            let msg = format!("{e}");
            if !msg.contains("409") && !msg.to_lowercase().contains("already exists") {
                return Err(msg);
            }
        }
        info = d.inspect_network(INSTANCE_NETWORK, None).await.ok();
        super::journal::append_panel(
            "INFO",
            &format!("已创建应用专用网络 {INSTANCE_NETWORK}，之后新建 / 重启的应用都接到这里，与面板所在的其它网络隔离"),
        );
    }
    let self_id = self_info.id.clone().unwrap_or_default();
    if !nets_of(self_info).iter().any(|n| n == INSTANCE_NETWORK) {
        let conn = bollard::models::NetworkConnectRequest {
            container: self_id,
            endpoint_config: Some(bollard::models::EndpointSettings {
                gw_priority: Some(-1),
                ..Default::default()
            }),
        };
        if let Err(e) = d.connect_network(INSTANCE_NETWORK, conn).await {
            let msg = format!("{e}");
            if !msg.to_lowercase().contains("already exists") && !msg.to_lowercase().contains("already attached") {
                return Err(msg);
            }
        }
    }
    if let Some(net) = info {
        for c in net.ipam.and_then(|i| i.config).unwrap_or_default() {
            if let Some(subnet) = c.subnet {
                if !subnet.contains(':') {
                    *ISOLATED_NET.write().unwrap() = Some((subnet, c.gateway.unwrap_or_default()));
                    break;
                }
            }
        }
    }
    Ok(())
}

/// 应用是否来自隔离子网（拦截应用→面板调用；对齐 isFromInstanceNetwork）。
pub fn is_from_instance_network(addr: &str) -> bool {
    let net = match ISOLATED_NET.read().unwrap().clone() {
        Some(n) => n,
        None => return false,
    };
    let ip = addr.trim_start_matches("::ffff:").to_string();
    if ip.is_empty() || ip == net.1 || ip.contains(':') {
        return false;
    }
    let (base, bits) = match net.0.split_once('/') {
        Some(v) => v,
        None => return false,
    };
    let bits: u32 = match bits.parse() {
        Ok(b) if b <= 32 => b,
        _ => return false,
    };
    let to_int = |x: &str| -> u32 {
        x.split('.').fold(0u32, |a, o| a.wrapping_shl(8).wrapping_add(o.parse::<u32>().unwrap_or(0) & 255))
    };
    let mask = if bits == 0 { 0 } else { (!(0u32)).wrapping_shl(32 - bits) };
    to_int(&ip) & mask == to_int(base) & mask
}

/// 直连对端是否为可信反向代理（登录限速采信 XFF 的前提；对齐 Node 可信代理论证）。
/// 判定：环回、docker 默认网段族 172.16/12（fnOS 上全部 compose/bridge 网络的实际落点）、
/// 以及 ZW_ALLOWED_HOSTS 式的环境变量 ZW_TRUSTED_PROXIES（逗号分隔 IP/CIDR）。
/// 局域网直连（如 192.168.1.x）不可信 → XFF 一律不采信，杜绝伪造绕过限速。
pub fn is_trusted_proxy(addr: &str) -> bool {
    let ip = addr.trim().trim_start_matches("::ffff:").to_string();
    if ip.is_empty() || ip.contains(':') {
        // IPv6 仅认环回
        return ip == "::1";
    }
    if ip == "127.0.0.1" || ip.starts_with("127.") {
        return true;
    }
    // 172.16.0.0/12 前缀检查
    if let Ok(o) = ip.parse::<std::net::Ipv4Addr>() {
        let o = u32::from(o);
        let a = (o >> 24) & 255;
        let b = (o >> 16) & 255;
        if a == 172 && (16..=31).contains(&b) {
            return true;
        }
    }
    // 环境变量白名单：精确 IP 或 CIDR（ZW_TRUSTED_PROXIES，逗号分隔）
    if let Ok(list) = std::env::var("ZW_TRUSTED_PROXIES") {
        let to_int = |x: &str| -> u32 {
            x.split('.').fold(0u32, |a, o| a.wrapping_shl(8).wrapping_add(o.parse::<u32>().unwrap_or(0) & 255))
        };
        for entry in list.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            if let Some((b, bits)) = entry.split_once('/') {
                let bits: u32 = bits.parse().unwrap_or(32);
                let mask = if bits == 0 { 0 } else { (!(0u32)).wrapping_shl(32 - bits) };
                if to_int(&ip) & mask == to_int(b) & mask {
                    return true;
                }
            } else if entry == ip {
                return true;
            }
        }
    }
    false
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
pub fn instance_network_name() -> Option<String> {
    if ISOLATED_NET.read().unwrap().is_some() {
        Some(INSTANCE_NETWORK.to_string())
    } else {
        None
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// Docker 网段子网（登录限速"对端是不是反代"判断用；对齐 dockerProxySubnets）。
pub async fn docker_proxy_subnets() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(nets) = docker().list_networks(None).await {
        for n in nets {
            let name = n.name.clone().unwrap_or_default();
            for c in n.ipam.and_then(|i| i.config).unwrap_or_default() {
                if name == INSTANCE_NETWORK {
                    if let Some(g) = c.gateway {
                        out.push(g);
                    }
                } else if let Some(s) = c.subnet {
                    out.push(s);
                }
            }
        }
    }
    out
}

/// 新建/重建应用接哪个网络（对齐 resolveNetwork/ensureNetwork）。
pub async fn ensure_network() -> Option<String> {
    if let Some(n) = NETWORK_NAME.read().unwrap().clone() {
        return Some(n);
    }
    if let Some(explicit) = explicit_network() {
        *NETWORK_NAME.write().unwrap() = Some(explicit.clone());
        return Some(explicit);
    }
    let self_info = inspect_self().await;
    if let Some(si) = &self_info {
        if attach_self_to_instance_network(si).await.is_ok() {
            *NETWORK_NAME.write().unwrap() = Some(INSTANCE_NETWORK.to_string());
            return Some(INSTANCE_NETWORK.to_string());
        }
        let fallback = nets_of(si).iter().find(|n| *n != "bridge").cloned();
        if let Some(n) = &fallback {
            *NETWORK_NAME.write().unwrap() = Some(n.clone());
        }
        return fallback;
    }
    warn_network_once(
        "none",
        "找不到面板自身容器，无法确定它所在的 Docker 网络，新建/重启的应用将落到默认 bridge，桌面可能打不开（502）。可在 .env 设 ZW_DOCKER_NETWORK=<面板所在网络名>",
    );
    None
}

/// 向 lock_probe 注册本模块全局 std RwLock 探针（冻结诊断；try_read 失败=写锁被持有）。
pub fn register_probes() {
    crate::lock_probe::register("docker_shared.isolated_net", || ISOLATED_NET.try_read().is_err());
    crate::lock_probe::register("docker_shared.network_name", || NETWORK_NAME.try_read().is_err());
}

// ---------- 快照容器日志到持久日志（对齐 transfer.snapshotContainerLog） ----------
pub async fn snapshot_container_log(inst_id: &str, container_name: &str, reason: &str) {
    if let Ok(logs) = instance_logs(container_name, 200).await {
        let trimmed = logs.trim_end();
        if !trimmed.is_empty() {
            super::journal::append_instance(
                inst_id,
                &format!("──── {reason} ────\n{trimmed}\n──── 上一容器日志快照结束 ────"),
            );
        }
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
// 供 sibling 模块复用的容器汇总字段访问
pub fn container_names(c: &ContainerSummary) -> Vec<String> {
    c.names.clone().unwrap_or_default().into_iter().map(|n| n.trim_start_matches('/').to_string()).collect()
}

/// 流式 exec（对齐 streamRegularFile/downloadAll 的 docker exec cat/tar 用法）：
/// 仅 stdout，bollard 已按 8 字节帧解复用为 LogOutput，映射为 Bytes 流。
/// 客户端断开时下游 drop 该流，tokio 会终止读取并结束进程侧连接。
pub async fn exec_create_stream(
    container_name: &str,
    cmd: &[&str],
    user: &str,
) -> Result<std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<bytes::Bytes, String>> + Send>>, String> {
    let d = docker();
    let opts = bollard::exec::CreateExecOptions::<String> {
        cmd: Some(cmd.iter().map(|s| s.to_string()).collect()),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(false),
        user: Some(user.to_string()),
        ..Default::default()
    };
    let res = d.create_exec(container_name, opts).await.map_err(|e| format!("{e}"))?;
    let started = d
        .start_exec(&res.id, Some(bollard::exec::StartExecOptions { detach: false, tty: false, output_capacity: None }))
        .await
        .map_err(|e| format!("{e}"))?;
    match started {
        bollard::exec::StartExecResults::Attached { output, .. } => {
            let mapped = output.filter_map(|chunk| async move {
                match chunk {
                    Ok(LogOutput::StdOut { message }) | Ok(LogOutput::Console { message }) => {
                        Some(Ok(bytes::Bytes::from(message)))
                    }
                    Ok(_) => None,
                    Err(e) => Some(Err(format!("{e}"))),
                }
            });
            Ok(Box::pin(mapped))
        }
        bollard::exec::StartExecResults::Detached => Err("exec 未附加输出流".into()),
    }
}

#[cfg(test)]
mod mount_drift_tests {
    use super::mount_drift_from_destinations;

    #[test]
    fn mount_drift_parity() {
        // Mounts 含 /shared → false（无漂移）
        let with = vec!["/config".to_string(), "/shared".to_string()];
        assert!(!mount_drift_from_destinations(&with));
        // 缺 /shared → true（待重建）
        let without = vec!["/config".to_string()];
        assert!(mount_drift_from_destinations(&without));
        // 空挂载 → true
        assert!(mount_drift_from_destinations(&[]));
    }
}

#[cfg(test)]
mod docker_host_tests {
    use super::{parse_docker_host, DockerEndpoint};

    #[test]
    fn parse_docker_host_schemes() {
        // 未设置/空 → 默认 socket
        assert_eq!(parse_docker_host(""), DockerEndpoint::Unix("/var/run/docker.sock".into()));
        assert_eq!(parse_docker_host("   "), DockerEndpoint::Unix("/var/run/docker.sock".into()));
        // unix scheme
        assert_eq!(parse_docker_host("unix:///var/run/docker.sock"), DockerEndpoint::Unix("/var/run/docker.sock".into()));
        assert_eq!(parse_docker_host("unix:///custom/docker.sock"), DockerEndpoint::Unix("/custom/docker.sock".into()));
        // 裸路径（历史直接填法）按 unix 处理
        assert_eq!(parse_docker_host("/var/run/docker.sock"), DockerEndpoint::Unix("/var/run/docker.sock".into()));
        // socket-proxy overlay 的 tcp://
        assert_eq!(parse_docker_host("tcp://socket-guard:2375"), DockerEndpoint::Http("socket-guard:2375".into()));
        assert_eq!(parse_docker_host("http://127.0.0.1:2375"), DockerEndpoint::Http("127.0.0.1:2375".into()));
        assert_eq!(parse_docker_host("https://d.example:2376"), DockerEndpoint::Http("d.example:2376".into()));
        // 前后空白
        assert_eq!(parse_docker_host("  tcp://guard:2375  "), DockerEndpoint::Http("guard:2375".into()));
    }
    #[test]
    fn host_alias_and_fixed_subnet() {
        use super::{host_alias_entry, INSTANCE_NET_GATEWAY, INSTANCE_NET_SUBNET};
        // 别名必须是 host:ip 格式且指向应用专用网络网关（host-gateway 关键字会解析到 docker0，hairpin 丢包不可用）
        let entry = host_alias_entry();
        let (name, target) = entry.split_once(':').expect("alias must be host:ip");
        assert_eq!(name, "host.docker.internal");
        assert_eq!(target, INSTANCE_NET_GATEWAY);
        // 固定子网与网关必须配套，且网关恰为子网内首个地址（别名实际落点）
        let (base, bits) = INSTANCE_NET_SUBNET.split_once('/').expect("subnet must be cidr");
        assert_eq!(bits, "20");
        assert_eq!(INSTANCE_NET_GATEWAY, format!("{}.1", base.rsplit_once('.').unwrap().0));
    }
}
