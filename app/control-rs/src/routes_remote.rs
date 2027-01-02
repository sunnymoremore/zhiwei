//! 桌面反向代理 `/remote/{id}/*`（对齐 Node `index.ts` 的 httpxy 反代）。
//!
//! Node 用 httpxy 把浏览器对应用内 KasmVNC 的请求（含 `/websockify` WebSocket 升级）
//! 透传到 `http://{containerName}:3000`，并：注入 per-app Basic 凭据、剥离 cookie、
//! 去 KasmVNC 401 的 WWW-Authenticate、上游不可达时返回"自动重连"页。
//!
//! Rust 换栈此前缺这一整块 —— `/remote/*` 落到 ServeDir 的 SPA 回退，返回面板自己的
//! index.html，于是应用 iframe 里又渲染一整套面板（"打开应用变嵌套"）。本模块补齐：
//! - HTTP：reqwest 缓冲转发（KasmVNC 静态页 + 应用自身 HTTP API）。
//! - WebSocket：raw TcpStream + `copy_bidirectional` 透传 RFB 字节；101 响应由
//!   `on_upgrade` 合成并用原始 `Sec-WebSocket-Key` 现算 `Sec-WebSocket-Accept`
//!   （转发给上游的是同一 Key，故 accept 与上游一致，浏览器校验通过）。
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use base64::Engine;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use crate::apps::AppRecord;
use crate::remote_heal;
use std::os::unix::io::AsRawFd;
use crate::auth::CurrentUser;
use crate::error::ApiError;
use crate::state::AppState;

const KASM_PORT: u16 = 3000; // 对齐 appProxyTarget：http://{containerName}:3000
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// 上游→客户端 / 客户端→上游都要剥离的逐跳（hop-by-hop）头 + 需重算的头。
fn is_hop_by_hop(name: &HeaderName) -> bool {
    let n = name.as_str();
    matches!(
        n,
        "connection"
            | "proxy-connection"
            | "keep-alive"
            | "upgrade"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "content-length"
            | "host"
    )
}

/// 需要按原样（大小写）透传的 WebSocket 相关头。
fn ws_header_keep(name: &HeaderName) -> bool {
    let n = name.as_str();
    n.starts_with("sec-websocket")
}

/// 上游不可达时返回给浏览器的"自动重连"页（对齐 Node UPSTREAM_DOWN_HTML）。
/// iframe 每次加载都算成功 → 用 3s 定时 reload 自动重连；连续失败约 30s 降级为手动重试。
const DOWN_HTML: &str = concat!(
    "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">",
    "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>\u{684c}\u{9762}\u{8fde}\u{63a5}\u{4e2d}\u{2026}</title><style>",
    "html,body{height:100%;margin:0}body{display:flex;align-items:center;justify-content:center;background:#14161c;",
    "color:#e7eaef;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif}.box{text-align:center;",
    "max-width:340px;padding:24px}.sp{width:34px;height:34px;border:3px solid rgba(255,255,255,.16);border-top-color:#07C160;",
    "border-radius:50%;margin:0 auto 16px;animation:r 1s linear infinite}@keyframes r{to{transform:rotate(360deg)}}",
    ".t{font-size:15px;font-weight:600}.s{font-size:13px;color:#969ca6;margin-top:8px;line-height:1.6}.b{margin-top:18px;",
    "display:none}button{background:#07C160;color:#fff;border:0;border-radius:999px;padding:9px 22px;font-size:14px;cursor:pointer}",
    "</style></head><body><div class=\"box\"><div class=\"sp\" id=\"sp\"></div><div class=\"t\" id=\"t\">\u{684c}\u{9762}\u{6b63}\u{5728}\u{542f}\u{52a8} / \u{91cd}\u{8fde}\u{4e2d}\u{2026}</div>",
    "<div class=\"s\" id=\"s\">\u{5e94}\u{7528}\u{91cd}\u{542f}\u{6216}\u{521d}\u{59cb}\u{5316}\u{65f6}\u{4f1a}\u{77ed}\u{6682}\u{4e0d}\u{53ef}\u{7528}\u{ff0c}\u{5c06}\u{81ea}\u{52a8}\u{91cd}\u{8fde}\u{ff0c}\u{8bf7}\u{7a0d}\u{5019}\u{3002}</div>",
    "<div class=\"b\" id=\"b\"><button onclick=\"location.reload()\">\u{91cd}\u{8bd5}</button></div></div><script>(function(){",
    "function rl(){location.reload()}try{var K='zhiwei_up_retry',now=Date.now(),o={};try{o=JSON.parse(sessionStorage.getItem(K)||'{}')}catch(e){}",
    "var n=(now-(o.t||0)>20000)?1:((o.n||0)+1);sessionStorage.setItem(K,JSON.stringify({n:n,t:now}));",
    "if(n<=10){setTimeout(rl,7000)}else{document.getElementById('sp').style.display='none';document.getElementById('b').style.display='block';",
    "document.getElementById('t').textContent='\u{684c}\u{9762}\u{957f}\u{65f6}\u{95f4}\u{672a}\u{5c31}\u{7eea}';document.getElementById('s').textContent='\u{5e94}\u{7528}\u{53ef}\u{80fd}\u{5728}\u{91cd}\u{542f}\u{6216}\u{672a}\u{8fd0}\u{884c}\u{3002}\u{53ef}\u{7ee7}\u{7eed}\u{91cd}\u{8bd5}\u{ff0c}\u{6216}\u{7528}\u{5de6}\u{4e0a}\u{89d2}\u{83dc}\u{5355}\u{8fd4}\u{56de}\u{4e3b}\u{9875}\u{8ba9}\u{7cfb}\u{7edf}\u{7ba1}\u{7406}\u{5458}\u{68c0}\u{67e5}\u{3002}'",
    "}}catch(e){setTimeout(rl,7000)}})();</script></body></html>",
);

/// 上游尚未就绪（guest nginx auth_basic 未收敛 / KasmVNC 6900 启动期 401）时返回给浏览器的
/// "应用启动中，自动重试"页。面板会话即鉴权边界，正常链路不会向上游发 Basic 认证，
/// 因此来自上游的 401 都属于启动瞬态，绝不应把 nginx 默认 401 错误页暴露给用户
/// （用户截图曾看到 `401 Unauthorized nginx/1.22.1`，误以为 GitHub 打不开而反复重试）。
/// 与 DOWN_HTML 区别：重试更快（2.5s）、文案明确"正在启动/自动刷新，无需重复点击打开"。
const STARTING_HTML: &str = concat!(
    "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">",
    "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>\u{5e94}\u{7528}\u{542f}\u{52a8}\u{4e2d}\u{2026}</title><style>",
    "html,body{height:100%;margin:0}body{display:flex;align-items:center;justify-content:center;background:#14161c;",
    "color:#e7eaef;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif}.box{text-align:center;",
    "max-width:340px;padding:24px}.sp{width:34px;height:34px;border:3px solid rgba(255,255,255,.16);border-top-color:#07C160;",
    "border-radius:50%;margin:0 auto 16px;animation:r 1s linear infinite}@keyframes r{to{transform:rotate(360deg)}}",
    ".t{font-size:15px;font-weight:600}.s{font-size:13px;color:#969ca6;margin-top:8px;line-height:1.6}.b{margin-top:18px;",
    "display:none}button{background:#07C160;color:#fff;border:0;border-radius:999px;padding:9px 22px;font-size:14px;cursor:pointer}",
    "</style></head><body><div class=\"box\"><div class=\"sp\" id=\"sp\"></div><div class=\"t\" id=\"t\">\u{5e94}\u{7528}\u{542f}\u{52a8}\u{4e2d}\u{ff0c}\u{6b63}\u{5728}\u{81ea}\u{52a8}\u{5237}\u{65b0}\u{2026}</div>",
    "<div class=\"s\" id=\"s\">\u{684c}\u{9762}\u{670d}\u{52a1}\u{521d}\u{59cb}\u{5316}\u{9700}\u{8981}\u{4e00}\u{4e9b}\u{65f6}\u{95f4}\u{ff0c}\u{8bf7}\u{7a0d}\u{5019}\u{ff0c}\u{65e0}\u{9700}\u{91cd}\u{590d}\u{70b9}\u{51fb}\u{201c}\u{6253}\u{5f00}\u{201d}\u{3002}</div>",
    "<div class=\"b\" id=\"b\"><button onclick=\"location.reload()\">\u{91cd}\u{8bd5}</button></div></div><script>(function(){",
    "function rl(){location.reload()}try{var K='zhiwei_up_retry',now=Date.now(),o={};try{o=JSON.parse(sessionStorage.getItem(K)||'{}')}catch(e){}",
    "var n=(now-(o.t||0)>20000)?1:((o.n||0)+1);sessionStorage.setItem(K,JSON.stringify({n:n,t:now}));",
    "if(n<=20){setTimeout(rl,2500)}else{document.getElementById('sp').style.display='none';document.getElementById('b').style.display='block';",
    "document.getElementById('t').textContent='\u{5e94}\u{7528}\u{542f}\u{52a8}\u{8f83}\u{6162}';document.getElementById('s').textContent='\u{53ef}\u{7ee7}\u{7eed}\u{91cd}\u{8bd5}\u{ff0c}\u{6216}\u{5728}\u{5e94}\u{7528}\u{5361}\u{7247}\u{91cd}\u{542f}\u{5e94}\u{7528}\u{3002}'",
    "}}catch(e){setTimeout(rl,2500)}})();</script></body></html>",
);

/// 从 `/remote/{id}/{rest}` 路径解析 id 与去掉前缀后的上游路径（不含 query）。
fn split_remote_path(path: &str) -> Option<(String, String)> {
    let tail = path.strip_prefix("/remote/")?;
    if tail.is_empty() {
        return None;
    }
    let (id, sub) = match tail.find('/') {
        Some(i) => (&tail[..i], &tail[i + 1..]),
        None => (tail, ""),
    };
    let valid = id.len() >= 6 && id.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid {
        return None;
    }
    let upath = if sub.is_empty() { "/".to_string() } else { format!("/{}", sub) };
    Some((id.to_ascii_lowercase(), upath))
}

/// 浏览器导航请求（Accept: text/html）→ 自动重连页；其余子资源 → 纯文本 502。
fn down_response(accept: &str) -> Response {
    if accept.contains("text/html") {
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(DOWN_HTML))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from("\u{684c}\u{9762}\u{670d}\u{52a1}\u{6682}\u{65f6}\u{4e0d}\u{53ef}\u{7528}"))
            .unwrap()
    }
}

/// 上游启动期 401 → 友好自动重试页（浏览器导航）或纯文本 503（子资源）。
fn starting_response(accept: &str) -> Response {
    if accept.contains("text/html") {
        Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(STARTING_HTML))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from("\u{5e94}\u{7528}\u{542f}\u{52a8}\u{4e2d}\u{ff0c}\u{8bf7}\u{7a0d}\u{5019}\u{91cd}\u{8bd5}"))
            .unwrap()
    }
}

/// 构造 per-app Basic 凭据。当前转发链路已不注入认证（KasmVNC 1.5.2 收到认证头会死锁
/// http 服务线程），保留实现与单测作为口径锚点。
#[allow(dead_code)]
fn basic_auth(inst: &AppRecord) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", inst.kasm_user, inst.kasm_password));
    format!("Basic {}", token)
}

fn is_upgrade(headers: &HeaderMap) -> bool {
    let up = headers
        .get(header::CONNECTION)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase().contains("upgrade"))
        .unwrap_or(false);
    let ws = headers
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase() == "websocket")
        .unwrap_or(false);
    up && ws
}

/// RFC 3174 SHA-1（内联实现，避免引入新 crate——仅用于 WS 握手 accept，非安全用途）。
fn sha1(msg: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let ml = (msg.len() as u64) * 8;
    let mut data = msg.to_vec();
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&ml.to_be_bytes());
    for chunk in data.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for i in 0..5 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

/// RFC6455 Sec-WebSocket-Accept 计算。当前转发上游真实 101 头（含 accept），此函数保留作
/// 单测锚点与未来需要本地合成 101 时的实现（如上游不回 accept 的兜底）。
#[allow(dead_code)]
fn ws_accept(key: &str) -> String {
    let mut buf = key.as_bytes().to_vec();
    buf.extend_from_slice(WS_GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(sha1(&buf))
}

fn reqwest_client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            // 注：reqwest 以 default-features=false 编译，未启用 gzip/brotli/deflate 特性，
            // 故不会自动解压——上游 body 天然原样透传（透明反代）。
            // KasmVNC 静态服务是 HTTP/1.1，跳过 h2/ALPN 协商开销；连接池化并行复用 + nodelay + keepalive。
            .http1_only()
            .tcp_nodelay(true)
            .tcp_keepalive(Duration::from_secs(30))
            .pool_max_idle_per_host(64)
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .expect("reqwest client build")
    })
}

/// 进程关停信号（SIGTERM/SIGINT 时置 true）。升级中的 WS 隧道据此尽快退出、关闭 socket，
/// 避免面板重启后残留半开链接被 Xvnc 当作在线（ghost session）→ 挤爆导致卡死（对齐 Node liveSockets 关停）。
fn shutdown_watch() -> &'static tokio::sync::watch::Sender<bool> {
    static S: std::sync::OnceLock<tokio::sync::watch::Sender<bool>> = std::sync::OnceLock::new();
    S.get_or_init(|| tokio::sync::watch::channel(false).0)
}

/// 由 main 的 SIGTERM/SIGINT 处理器调用：通知所有活跃隧道退出。
pub fn signal_shutdown() {
    let _ = shutdown_watch().send(true);
}

/// 桌面链路失败日志节流（对齐 Node wsRejectSeen）：同一「应用|原因」60s 内只记一次。
/// 重连风暴（客户端 2~4s 一次重试）不再刷爆实例日志；自愈计数 record_down/stall 不受影响。
fn ws_reject_throttled(id: &str, reason: &str) -> bool {
    static SEEN: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Instant>>> =
        std::sync::OnceLock::new();
    let map = SEEN.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let key = format!("{id}|{reason}");
    let now = Instant::now();
    let mut m = map.lock().unwrap();
    if m.len() > 200 {
        m.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
    }
    match m.get(&key) {
        Some(t) if now.duration_since(*t) < Duration::from_secs(60) => true,
        _ => {
            m.insert(key, now);
            false
        }
    }
}

/// HTTP 转发上游结果分类：正常响应 / 连接层失败(拒连/DNS) / 卡死无响应(读超时)。
/// 用于把 Node monitorUpstream 的"僵死"与"连不上"两类区分开，分别触发 record_stall / record_down。
enum HttpUpstream {
    Ok(Response),
    ConnectRefused,
    TimedOut,
}

/// 带总超时转发一个 reqwest 请求（send + 读体都在超时内）。websockify 的 copy_bidirectional
/// 不走这里，故不会误切断正常桌面流。dur 到而响应头/体未回 → TimedOut（上游卡死）。
/// 注：响应体整块缓冲——noVNC 静态资源体量小，缓冲延迟可忽略；真正的桌面流走 WS 隧道。
async fn forward_http(rb: reqwest::RequestBuilder, dur: Duration, accept: &str) -> HttpUpstream {
    let accept_inner = accept.to_string();
    let fut = async move {
        let r = rb.send().await?;
        let status = StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let mut b = Response::builder().status(status);
        if let Some(hm) = b.headers_mut() {
            for (k, v) in r.headers() {
                if is_hop_by_hop(k) || k.as_str().eq_ignore_ascii_case("www-authenticate") {
                    continue;
                }
                hm.insert(k.clone(), v.clone());
            }
        }
        let bytes = r.bytes().await.unwrap_or_default();
        Ok::<_, reqwest::Error>(b.body(Body::from(bytes)).unwrap_or_else(|_| down_response(&accept_inner)))
    };
    match tokio::time::timeout(dur, fut).await {
        Ok(Ok(resp)) => HttpUpstream::Ok(resp),
        Ok(Err(_)) => HttpUpstream::ConnectRefused,
        Err(_) => HttpUpstream::TimedOut,
    }
}

/// 升级后的双向管道：客户端升级完成后，把上游已连好的 socket 与之双向透传。
/// `first` = 上游 101 头之后已读到的首包（RFB 版本等），先补给客户端；若为空则带 25s 看门狗等首包。
/// 双侧 keepalive；进程关停信号退出管道；结束记日志。
async fn tunnel_ws(upgraded: hyper::upgrade::Upgraded, mut up: TcpStream, mut first: Vec<u8>, inst: AppRecord) {
    let started = Instant::now();
    let mut client = hyper_util::rt::TokioIo::new(upgraded);
    if first.is_empty() {
        // 101 后首包看门狗：健康应用毫秒内送 RFB 版本；超时=升级线程卡死→记无应答。
        let mut buf = vec![0u8; 4096];
        match tokio::time::timeout(
            Duration::from_millis(remote_heal::UPSTREAM_HANG_MS),
            tokio::io::AsyncReadExt::read(&mut up, &mut buf),
        )
        .await
        {
            Ok(Ok(m)) if m > 0 => first = buf[..m].to_vec(),
            Ok(_) => return,
            Err(_) => {
                remote_heal::record_stall(&inst, "桌面连接（升级后没有任何数据）").await;
                return;
            }
        }
    }
    if !first.is_empty() {
        let _ = client.write_all(&first).await;
    }
    crate::journal::append_instance(&inst.id, "[vnc] 上游已接受(101) · 桌面隧道建立");

    // 双向管道：拆成两个方向的任务 + 客户端半开检测（根治 KasmVNC 卡死的关键）。
    // 根因链：手机锁屏/后台冻结 → 浏览器停止读 ws → TCP 零窗口 → KasmVNC 服务线程在
    // "写帧给客户端"上永久阻塞 → 其 web/ws 事件循环整体冻死（X 与应用照常运行，
    // 故通知还在、6900 却无响应）。面板 copy_bidirectional 会忠实替客户端堵住上游，
    // 等于帮凶——故下行方向加 60s 写进度看门狗：客户端半开即主动断开隧道，
    // 给上游发 FIN 解除阻塞，卡死从根上不发生。noVNC 自带自动重连，用户回到前台即恢复。
    let stalled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stalled2 = stalled.clone();
    let (mut cr, mut cw) = tokio::io::split(client);
    let (mut ur, mut uw) = tokio::io::split(up);
    // 下行：上游 → 客户端（60s 写不完成 = 客户端半开）
    let mut down = tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match tokio::io::AsyncReadExt::read(&mut ur, &mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    let write = async {
                        tokio::io::AsyncWriteExt::write_all(&mut cw, &buf[..n]).await?;
                        tokio::io::AsyncWriteExt::flush(&mut cw).await
                    };
                    match tokio::time::timeout(Duration::from_secs(60), write).await {
                        Ok(Ok(())) => {}
                        Ok(Err(_)) => return,
                        Err(_) => {
                            stalled2.store(true, std::sync::atomic::Ordering::Relaxed);
                            return;
                        }
                    }
                }
            }
        }
    });
    // 上行：客户端 → 上游（普通复制；客户端长期无输入是正常态，不加超时）
    let mut up = tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match tokio::io::AsyncReadExt::read(&mut cr, &mut buf).await {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    if tokio::io::AsyncWriteExt::write_all(&mut uw, &buf[..n]).await.is_err() {
                        return;
                    }
                    let _ = tokio::io::AsyncWriteExt::flush(&mut uw).await;
                }
            }
        }
    });
    let mut rx = shutdown_watch().subscribe();
    tokio::select! {
        _ = &mut down => {}
        _ = &mut up => {}
        _ = rx.changed() => { /* 进程关停：退出并关闭两侧 socket，避免残留半开链接 */ }
    }
    // 中止仍存活方向的任务：其持有的半部被 drop → 关闭对应 socket（给上游 FIN）。
    up.abort();
    down.abort();
    // 半开判定：主动断开并给上游 FIN，解除 KasmVNC 的写阻塞（非上游故障，不记 stall）。
    if stalled.load(std::sync::atomic::Ordering::Relaxed) {
        crate::journal::append_instance(
            &inst.id,
            "[vnc] 客户端停止接收数据超过 60s（锁屏/断网的半开连接），已断开隧道以免卡死上游",
        );
    }
    crate::journal::append_instance(
        &inst.id,
        &format!("[vnc] 桌面隧道结束（持续 {}s，客户端或上游断开）", started.elapsed().as_secs()),
    );
}

/// 上游 ws 握手结果。
enum WsUpstream {
    Ok { up: TcpStream, head: Vec<u8>, leftover: Vec<u8> },
    Refused(&'static str),
    NoHead,
    NotUpgrade(String),
    Stalled,
}

/// 在返回客户端 101 之前完成上游 ws 握手（对齐 Node httpxy：浏览器拿到的是上游真实协商结果，
/// 含 permessage-deflate 等扩展——此前合成 101 丢了扩展头导致客户端与上游压缩认知不一致、
/// 协议失步、会话数秒即断并诱发 KasmVNC 多连接卡死 kasmtech/KasmVNC#371）。
async fn ws_connect_upstream(target_host: &str, head_bytes: &[u8]) -> WsUpstream {
    let Ok(mut up) = TcpStream::connect(target_host).await else {
        return WsUpstream::Refused("拒绝连接");
    };
    let _ = up.set_nodelay(true);
    set_tcp_keepalive(up.as_raw_fd());
    if up.write_all(head_bytes).await.is_err() {
        return WsUpstream::Refused("写升级请求失败");
    }
    let mut buf = vec![0u8; 8192];
    let mut n = 0usize;
    let mut head_end = None;
    while n < buf.len() {
        match tokio::time::timeout(
            Duration::from_millis(remote_heal::UPSTREAM_HANG_MS),
            tokio::io::AsyncReadExt::read(&mut up, &mut buf[n..]),
        )
        .await
        {
            Ok(Ok(0)) => break,
            Ok(Ok(m)) => {
                n += m;
                if let Some(p) = buf[..n].windows(4).position(|w| w == b"\r\n\r\n") {
                    head_end = Some(p + 4);
                    break;
                }
            }
            Ok(Err(_)) => break,
            Err(_) => return WsUpstream::Stalled,
        }
    }
    let Some(after) = head_end else {
        return WsUpstream::NoHead;
    };
    let head = String::from_utf8_lossy(&buf[..n]).to_string();
    if !head.starts_with("HTTP/1.1 101") && !head.starts_with("HTTP/1.0 101") {
        let code = head.split_whitespace().nth(1).unwrap_or("?").to_string();
        return WsUpstream::NotUpgrade(code);
    }
    WsUpstream::Ok { up, head: buf[..after].to_vec(), leftover: buf[after..n].to_vec() }
}

/// 把上游真实 101 响应头转成给客户端的响应（保留 sec-websocket-accept/extensions/protocol 等协商结果）。
fn build_101_from_head(head: &[u8]) -> Option<axum::http::response::Builder> {
    let mut hs = [httparse::EMPTY_HEADER; 32];
    let mut resp = httparse::Response::new(&mut hs);
    if resp.parse(head).is_err() {
        return None;
    }
    let mut b = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
    for h in hs.iter() {
        let name = h.name.to_ascii_lowercase();
        if name == "transfer-encoding" || name == "content-length" || name == "date" || name == "server" {
            continue;
        }
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(h.name.as_bytes()),
            HeaderValue::from_bytes(h.value),
        ) {
            b = b.header(k, v);
        }
    }
    Some(b)
}

/// 上游 socket TCP keepalive：30s 空闲后每 10s 探测 6 次，快速回收半死链接（对齐 Node setKeepAlive 30s）。
#[cfg(target_os = "linux")]
fn set_tcp_keepalive(fd: i32) {
    unsafe {
        let one: libc::c_int = 1;
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, &one as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        let idle: libc::c_int = 30;
        libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, &idle as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        let intvl: libc::c_int = 10;
        libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, &intvl as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
        let cnt: libc::c_int = 6;
        libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_KEEPCNT, &cnt as *const _ as *const libc::c_void, std::mem::size_of::<libc::c_int>() as libc::socklen_t);
    }
}

#[cfg(not(target_os = "linux"))]
fn set_tcp_keepalive(_fd: i32) {}

/// 供错误页判断 Accept（从已克隆的 headers 取）。
fn accept_for_response(headers: &HeaderMap) -> String {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

/// 从 User-Agent 粗判设备标签（对齐 Node clientDeviceLabel），用于接管提示。
fn client_device_label(ua: Option<&str>) -> String {
    let s = ua.unwrap_or("");
    let os = if s.contains("iPhone") {
        "iPhone"
    } else if s.contains("iPad") {
        "iPad"
    } else if s.contains("Android") {
        "Android"
    } else if s.contains("Macintosh") || s.contains("Mac OS X") {
        "Mac"
    } else if s.contains("Windows") {
        "Windows"
    } else if s.contains("Linux") {
        "Linux"
    } else {
        ""
    };
    let br = if s.contains("Edg/") {
        "Edge"
    } else if s.contains("Firefox/") {
        "Firefox"
    } else if s.contains("Chrome/") {
        "Chrome"
    } else if s.contains("Safari/") {
        "Safari"
    } else {
        ""
    };
    let parts: Vec<&str> = [os, br].into_iter().filter(|x| !x.is_empty()).collect();
    if parts.is_empty() {
        "另一台设备".to_string()
    } else {
        parts.join(" · ")
    }
}

/// `/remote/{id}` 与 `/remote/{id}/*` 的统一入口。
pub async fn remote_proxy(
    State(s): State<Arc<AppState>>,
    current: CurrentUser,
    mut request: Request,
) -> Result<Response, ApiError> {
    let uri = request.uri().clone();
    let headers = request.headers().clone();
    let method = request.method().clone();

    // DNS 重绑定守卫（对齐 Node isRequestHostAllowed）：HTTP 与 WebSocket 升级都在此过门。
    // 反代/公网部署需把域名加入 ZW_ALLOWED_HOSTS；内网 IP/localhost/单标签容器名直接放行。
    let host_val = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let xfh = headers.get("x-forwarded-host").and_then(|v| v.to_str().ok());
    if !crate::hostguard::is_request_host_allowed(host_val, xfh, crate::hostguard::allowed_hosts()) {
        return Err(ApiError::BadHost);
    }

    let (id, upath) = split_remote_path(uri.path()).ok_or(ApiError::Forbidden("\u{65e0}\u{6743}\u{8bbf}\u{95ee}\u{8be5}\u{5e94}\u{7528}".into()))?;

    let account = s.users.find_by_id(&current.0.id).ok_or(ApiError::Unauthorized)?;
    if !s.apps.can_open(&account, &id) {
        return Err(ApiError::Forbidden("\u{65e0}\u{6743}\u{8bbf}\u{95ee}\u{8be5}\u{5e94}\u{7528}".into()));
    }
    let inst = s.apps.find(&id).ok_or_else(|| ApiError::NotFound("\u{5e94}\u{7528}\u{4e0d}\u{5b58}\u{5728}".into()))?;
    // 空闲自动休眠的唤醒兜底：任何端（Web/小程序/直接 URL）打开桌面都经过此反代入口，
    // 若该应用此前被自动休眠，先原地 start_container + 等待启动，再继续反代（未休眠时仅一次内存查找，零开销）。
    if crate::idle_sleep::is_sleeping(&inst.id).is_some() {
        crate::idle_sleep::wake(&inst).await.map_err(ApiError::Internal)?;
    }
    // 不再向上游注入 Basic 认证（见下方两处注释）：面板会话即鉴权边界。
    let target_host = format!("{}:{}", inst.container_name, KASM_PORT);
    let query = uri.query().map(|q| format!("?{}", q)).unwrap_or_default();
    let upstream_path = format!("{}{}", upath, query);

    // ---------- WebSocket（/websockify 桌面主链路、音频桥等）----------
    if is_upgrade(&headers) {
        // 只读成员不得进入桌面（对齐 Node viewer + /websockify 拦截，此处直接拒整个 /remote）。
        if account.role == "viewer" {
            return Err(ApiError::Forbidden("\u{53ea}\u{8bfb}\u{6210}\u{5458}\u{4e0d}\u{80fd}\u{8fdb}\u{5165}\u{684c}\u{9962}".into()));
        }
        // 单链接接管：仅 VNC 主链路(/websockify)参与；音频桥等辅助 ws 不接管（对齐 Node isVnc 门）。
        let is_vnc = upath.starts_with("/websockify");
        let viewer = if is_vnc { crate::remote_viewers::parse_viewer(uri.query()) } else { None };
        crate::journal::append_instance(
            &id,
            &format!("[vnc] 连接尝试 user={} vnc={} viewer={}", account.username, is_vnc, viewer.as_deref().unwrap_or("-")),
        );
        if let Some(v) = &viewer {
            if let Some(rep) = crate::remote_viewers::is_superseded(&id, v) {
                // 被别处接管的旧页面在自动重连 → 409 拒绝，避免它反过来踢掉当前正在看的页面。
                crate::journal::append_instance(&id, "[vnc] 已被别处接管的页面在自动重连，已拒绝（该页面会提示「在这里继续使用」）");
                let body = format!(
                    "{{\"error\":\"superseded\",\"message\":\"「{}」已在别处打开这个应用，这个页面不能再操作\",\"code\":\"superseded\"}}",
                    rep.by.replace('"', "\\\"")
                );
                return Ok(Response::builder()
                    .status(StatusCode::CONFLICT)
                    .header(header::CONNECTION, HeaderValue::from_static("close"))
                    .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
                    .body(Body::from(body))
                    .unwrap());
            }
        }
        // 重放给上游的升级请求头：逐跳/敏感头剥离，保留 sec-websocket-*。
        // 注意：不注入 Authorization——实测 KasmVNC 1.5.2 http 层收到认证头会死锁（监听但
        // 不响应，整个 web 层冻死=桌面蓝屏），而容器端口只对面板开放、面板已有会话鉴权，
        // Basic 认证是冗余的历史遗留，去掉后此挂死路径不复存在。
        let mut head_bytes: Vec<u8> = Vec::with_capacity(512);
        head_bytes.extend_from_slice(format!("GET {} HTTP/1.1\r\n", upstream_path).as_bytes());
        head_bytes.extend_from_slice(format!("Host: {}\r\n", target_host).as_bytes());
        head_bytes.extend_from_slice("Connection: Upgrade\r\nUpgrade: websocket\r\n".as_bytes());
        for (k, v) in headers.iter() {
            let ks = k.as_str().to_ascii_lowercase();
            if ks == "cookie" || ks == "host" || ks == "connection" || ks == "upgrade" || ks == "authorization" {
                continue;
            }
            if ws_header_keep(k) || (ks != "content-length" && !is_hop_by_hop(k)) {
                head_bytes.extend_from_slice(format!("{}: ", k.as_str()).as_bytes());
                head_bytes.extend_from_slice(v.as_bytes());
                head_bytes.extend_from_slice(b"\r\n");
            }
        }
        head_bytes.extend_from_slice(b"\r\n");

        // 取出 hyper 升级句柄（axum 把 OnUpgrade 放进 request extensions）。
        let on_upgrade = request
            .extensions_mut()
            .remove::<hyper::upgrade::OnUpgrade>();
        let Some(on_upgrade) = on_upgrade else {
            return Err(ApiError::BadRequest("\u{5347}\u{7ea7}\u{8bf7}\u{6c42}\u{65e0}\u{6548}".into()));
        };

        // 先完成上游 ws 握手（对齐 Node httpxy），再决定回什么：
        // - 成功 101：把上游真实协商头转发给浏览器（含 permessage-deflate），spawn 双向管道，登记接管。
        // - 失败：不 abort 旧会话（新会话连不上不该踢正在看的），按类型记 down/stall + 回自动重连页。
        return match ws_connect_upstream(&target_host, &head_bytes).await {
            WsUpstream::Ok { up, head, leftover } => {
                let Some(b) = build_101_from_head(&head) else {
                    return Ok(down_response(&accept_for_response(&headers)));
                };
                let inst_id = id.clone();
                let viewer_for_release = viewer.clone();
                let join = tokio::spawn(async move {
                    if let Ok(upgraded) = on_upgrade.await {
                        tunnel_ws(upgraded, up, leftover, inst).await;
                    }
                    if let Some(v) = viewer_for_release {
                        crate::remote_viewers::release(&inst_id, &v);
                    }
                });
                // 登记当前 viewer；顶替旧页面则 abort 其隧道任务（销毁其 socket）。
                if let Some(v) = &viewer {
                    let device = client_device_label(headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()));
                    let by_label = format!("{}（{}）", account.username, device);
                    if let Some((old_id, old_handle)) =
                        crate::remote_viewers::bind(&id, v, &account.username, &by_label, join.abort_handle())
                    {
                        old_handle.abort();
                        // 同步给 pilot：被顶替页面 3s 轮询 /pilot 即可看到 superseded，显示「已在别处打开」冻结提示层
                        //（此前 mark_superseded 无人调用，旧页面只能靠 ws 被断 + 重连 409 冻在最后一帧）。
                        crate::pilot::mark_superseded(&id, &old_id, &by_label);
                        crate::journal::append_instance(
                            &id,
                            &format!("[vnc] {} 打开了桌面，接管了 {} 的页面（同一应用同一时间只在一处显示）", by_label, old_id),
                        );
                    }
                }
                Ok(b.body(Body::empty()).unwrap_or_else(|_| down_response(&accept_for_response(&headers))))
            }
            WsUpstream::Refused(why) => {
                if is_vnc {
                    remote_heal::record_down(&inst, why).await;
                }
                if !ws_reject_throttled(&id, why) {
                    crate::journal::append_instance(&id, &format!("[vnc] 桌面连接失败：{why}"));
                }
                Ok(down_response(&accept_for_response(&headers)))
            }
            WsUpstream::NotUpgrade(code) => {
                if !ws_reject_throttled(&id, &format!("HTTP {code}")) {
                    crate::journal::append_instance(&id, &format!("[vnc] 上游未返回 101（HTTP {code}）· 桌面连接失败"));
                }
                if is_vnc {
                    remote_heal::record_down(&inst, &format!("HTTP {}", code)).await;
                }
                Ok(down_response(&accept_for_response(&headers)))
            }
            WsUpstream::NoHead => {
                if is_vnc {
                    remote_heal::record_down(&inst, "升级无响应头").await;
                }
                if !ws_reject_throttled(&id, "无响应头") {
                    crate::journal::append_instance(&id, "[vnc] 桌面连接失败：升级无响应头");
                }
                Ok(down_response(&accept_for_response(&headers)))
            }
            WsUpstream::Stalled => {
                if is_vnc {
                    remote_heal::record_stall(&inst, "桌面连接（升级无响应头）").await;
                }
                Ok(down_response(&accept_for_response(&headers)))
            }
        }
    }

    // ---------- 普通 HTTP ----------
    let (parts, body) = request.into_parts();
    let body_bytes = axum::body::to_bytes(body, 64 * 1024 * 1024)
        .await
        .map_err(|_| ApiError::BadRequest("\u{8bf7}\u{6c42}\u{4f53}\u{8bfb}\u{53d6}\u{5931}\u{8d25}".into()))?;
    let accept = parts
        .headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let url = format!("http://{}{}", target_host, upstream_path);
    let mut out = HeaderMap::new();
    for (k, v) in parts.headers.iter() {
        let ks = k.as_str().to_ascii_lowercase();
        if ks == "cookie" || ks == "host" || ks == "authorization" || ks == "content-length" || is_hop_by_hop(k) {
            continue;
        }
        out.insert(k.clone(), v.clone());
    }
    // 不注入 Authorization（同 ws 路径）：KasmVNC 1.5.2 收到认证头会死锁 http 服务线程；
    // guest nginx 的 auth_basic 已由 runtime-tune 关闭，认证统一收敛到面板会话层。

    let mut rb = reqwest_client()
        .request(reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET), &url)
        .headers(out);
    if !body_bytes.is_empty() {
        rb = rb.body(body_bytes);
    }
    // 上游读超时（对齐 Node monitorUpstream 25s）：KasmVNC 静态服务卡死时，reqwest 无读超时会
    // 一直挂起返回 000（既不回重连页也不触发自愈）。桌面页 25s、其它 60s；卡死→record_stall
    // （累计达阈值→keep_image 自愈重启 app）+ 回自动重连页；拒连→record_down。
    let is_page = upstream_path.starts_with("/vnc/index.html");
    let dur = Duration::from_secs(if is_page { 25 } else { 60 });
    match forward_http(rb, dur, &accept).await {
        HttpUpstream::Ok(resp) => {
            // 上游 401 只可能是 guest nginx auth_basic 尚未收敛或 KasmVNC 6900 未就绪的启动瞬态：
            // 面板会话已是鉴权边界，不向上游发 Basic 认证，故不该把 nginx 默认 401 页透给用户。
            if resp.status() == StatusCode::UNAUTHORIZED {
                Ok(starting_response(&accept))
            } else {
                Ok(resp)
            }
        }
        HttpUpstream::ConnectRefused => {
            if is_page {
                remote_heal::record_down(&inst, "拒绝连接").await;
            }
            Ok(down_response(&accept))
        }
        HttpUpstream::TimedOut => {
            if is_page {
                remote_heal::record_stall(&inst, "桌面页面").await;
            }
            Ok(down_response(&accept))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_remote_path_basic() {
        assert_eq!(split_remote_path("/remote/bca943998a/vnc/index.html").unwrap().0, "bca943998a");
        assert_eq!(split_remote_path("/remote/bca943998a/vnc/index.html").unwrap().1, "/vnc/index.html");
        assert_eq!(split_remote_path("/remote/bca943998a").unwrap().1, "/");
        assert_eq!(split_remote_path("/remote/bca943998a/").unwrap().1, "/");
    }

    #[test]
    fn split_rejects_bad_id() {
        assert!(split_remote_path("/remote/nothexxyz/vnc").is_none());
        assert!(split_remote_path("/remote/abc/vnc").is_none()); // <6 位
        assert!(split_remote_path("/login").is_none());
        assert!(split_remote_path("/remote/").is_none());
    }

    #[test]
    fn ws_accept_matches_rfc6455() {
        // RFC 6455 示例：key "dGhlIHNhbXBsZSBub25jZQ==" → "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        assert_eq!(ws_accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn down_response_content_type() {
        let r = down_response("text/html,application/xhtml+xml");
        assert_eq!(r.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(r.headers().get(header::CONTENT_TYPE).unwrap(), "text/html; charset=utf-8");
        let r2 = down_response("*/*");
        assert_eq!(r2.headers().get(header::CONTENT_TYPE).unwrap(), "text/plain; charset=utf-8");
    }

    #[test]
    fn starting_response_replaces_upstream_401() {
        let r = starting_response("text/html,application/xhtml+xml");
        assert_eq!(r.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(r.headers().get(header::CONTENT_TYPE).unwrap(), "text/html; charset=utf-8");
        assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        let r2 = starting_response("*/*");
        assert_eq!(r2.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(r2.headers().get(header::CONTENT_TYPE).unwrap(), "text/plain; charset=utf-8");
    }

    #[test]
    fn hop_by_hop_filtered() {
        assert!(is_hop_by_hop(&HeaderName::from_static("connection")));
        assert!(is_hop_by_hop(&HeaderName::from_static("upgrade")));
        assert!(is_hop_by_hop(&HeaderName::from_static("transfer-encoding")));
        assert!(!is_hop_by_hop(&HeaderName::from_static("content-type")));
        assert!(!is_hop_by_hop(&header::ACCEPT));
    }

    #[test]
    fn basic_auth_encodes_kasm_pair() {
        let inst: AppRecord = serde_json::from_str(
            r#"{"id":"bca943998a","name":"t","containerName":"zhiwei-app-bca943998a","volumeName":"v","kasmUser":"u1234","kasmPassword":"abcd","createdAt":"x","createdBy":"y"}"#,
        )
        .unwrap();
        let exp = base64::engine::general_purpose::STANDARD.encode("u1234:abcd");
        assert_eq!(basic_auth(&inst), format!("Basic {}", exp));
    }

    #[test]
    fn is_upgrade_detects_websocket() {
        let mut h = HeaderMap::new();
        h.insert(header::CONNECTION, HeaderValue::from_static("keep-alive, Upgrade"));
        h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        assert!(is_upgrade(&h));
        let mut h2 = HeaderMap::new();
        h2.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
        assert!(!is_upgrade(&h2));
    }

    // 上游卡死（accept 但永不回响应）→ forward_http 判 TimedOut（handler 据此对桌面页 record_stall）。
    #[tokio::test]
    async fn forward_http_times_out_on_wedged_upstream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                if let Ok((sock, _)) = listener.accept().await {
                    // 持有连接但不回任何字节，模拟 KasmVNC 静态服务卡死。
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                        drop(sock);
                    });
                }
            }
        });
        let rb = reqwest::Client::new().get(format!("http://{}/vnc/index.html", addr));
        let out = forward_http(rb, Duration::from_millis(200), "text/html").await;
        assert!(matches!(out, HttpUpstream::TimedOut), "卡死上游应判 TimedOut");
    }

    // 端口没人监听 → 连接被拒 → ConnectRefused（handler 据此对桌面页 record_down）。
    #[tokio::test]
    async fn forward_http_connect_refused() {
        // 绑一个端口再立即 drop listener → 该端口无人监听。
        let addr = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap()
        };
        let rb = reqwest::Client::new().get(format!("http://{}/vnc/index.html", addr));
        let out = forward_http(rb, Duration::from_millis(200), "text/html").await;
        assert!(matches!(out, HttpUpstream::ConnectRefused), "无监听端口应判 ConnectRefused");
    }

    /// 失败日志节流：同「应用|原因」60s 内第 2 次起被抑制；不同原因/应用互不影响。
    #[test]
    fn ws_reject_throttle_dedupes_same_reason() {
        assert!(!ws_reject_throttled("app-1", "拒绝连接"), "首次应记日志");
        assert!(ws_reject_throttled("app-1", "拒绝连接"), "60s 内重复应被抑制");
        assert!(!ws_reject_throttled("app-1", "HTTP 404"), "不同原因不抑制");
        assert!(!ws_reject_throttled("app-2", "拒绝连接"), "不同应用不抑制");
    }
}
