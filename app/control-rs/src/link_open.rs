//! 链接快速打开（全自动，移植 Node `instances/linkOpen.ts`）。
//!
//! 场景：微信内建浏览器(WeChatAppEx/Chromium)读公众号/开链接很卡。无法拦截微信内点击，
//! 但可"检测内建浏览器弹窗 → 抓其 URL → 在独立 Chromium 应用打开 → 关掉卡的内建窗口"。
//! 全程仅 X11（xdotool/xprop/xclip），不碰微信协议/数据库。
//!
//! 取链接四路：A 进程 cmdline(零干扰，优先)；B 新弹窗地址栏复制(Ctrl+L/C)；
//! D 用户右键"复制链接地址"落剪贴板(最可靠)；C 兜底从会话消息文本取。
//! 打开受 autoOpenLink 开关 + 域名白名单 + URL 指纹去重约束；ask 模式只 SSE 提示不自动开。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::ai_alert::{clear_failures, report_failure};
use crate::apps::AppRecord;
use crate::atspi::{blocking_dialog_from_tree, read_chat_from_tree, read_window_tree, wechat_locked_from_tree};
use crate::docker_input::{key_in_instance, open_url_in_instance};
use crate::docker_shared::exec_capture;
use crate::journal;
use crate::link_prompt::issue_link_prompt;
use crate::remote_viewers;
use crate::state::AppState;

const SEEN_TTL_MS: u64 = 10 * 60 * 1000; // 10 分钟内同一 URL 不重复打开

#[derive(Default, Clone)]
struct Seen {
    windows: HashMap<String, u64>, // 已处理窗口 id（避免重复抓同一弹窗）
    urls: HashMap<String, u64>,    // 已打开 URL 指纹（避免重复标签）
    all: HashMap<String, u64>,     // 上轮可见窗口 id（判"新出现"）
    titles: HashMap<String, String>, // 窗口 id → 最近标题（判标题变化）
}

fn seen_by() -> &'static Mutex<HashMap<String, Seen>> {
    static M: OnceLock<Mutex<HashMap<String, Seen>>> = OnceLock::new();
    M.get_or_init(Default::default)
}
fn last_clip() -> &'static Mutex<HashMap<String, String>> {
    static M: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// 常驻主窗口/固定标签标题：class=wechat 且这些标题的窗口绝不是文章窗口。
fn generic_win_title(t: &str) -> bool {
    const TITLES: [&str; 13] = [
        "微信", "wechat", "qq", "图片和视频", "朋友圈", "视频号", "收藏", "聊天", "通讯录", "小程序面板", "看一看", "搜一搜", "文件传输助手",
    ];
    let s = t.trim().to_lowercase();
    TITLES.iter().any(|x| *x == s)
}

/// 从 URL 取小写主机名（无 scheme/解析失败返回空）。
fn host_of(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    host.split(':').next().unwrap_or(host).to_lowercase()
}

/// 域名白名单：空数组=不限；否则 host 命中条目或其子域。对齐 Node domainAllowed。
pub fn domain_allowed(url: &str, allowlist: &[String]) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    let host = host_of(url);
    if host.is_empty() {
        return false;
    }
    allowlist.iter().any(|raw| {
        let d = raw.trim().to_lowercase().trim_start_matches('.').to_string();
        !d.is_empty() && (host == d || host.ends_with(&format!(".{}", d)))
    })
}

/// 从文本里取第一条像样的 http(s) URL（去尾部标点，要求 host 含点）。对齐 Node extractUrl。
pub fn extract_url(text: &str) -> Option<String> {
    let re = regex::Regex::new(r#"https?://[^\s"'<>]+"#).ok()?;
    for m in re.find_iter(text) {
        let raw = m.as_str();
        let u = raw.trim_end_matches(|c| matches!(c, ',' | ';' | ')' | ']' | '}' | '"' | '\''));
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            continue;
        }
        let host = host_of(u);
        if host.contains('.') {
            return Some(u.to_string());
        }
    }
    None
}

#[derive(Clone, Debug)]
pub(crate) struct Win {
    pub(crate) id: String,
pub(crate) cls: String,
pub(crate) title: String,
pub(crate) w: u32,
pub(crate) h: u32,
}

/// 窗口是否"像微信内建浏览器弹窗"：够大、非主窗/非 chromium/QQ/kasm、或带内建浏览器标记。
pub(crate) fn looks_like_builtin(win: &Win) -> bool {
    if win.w < 480 || win.h < 360 {
        return false;
    }
    let c = win.cls.to_lowercase();
    let t = win.title.to_lowercase();
    if c == "wechat" || c == "qq" || c == "chromium" || c.contains("kasm") {
        return false;
    }
    if t == "微信" || t == "wechat" || t == "qq" {
        return false;
    }
    if c.contains("wechatappex") || c.contains("wxwork") || c.contains("minibrowser") {
        return true;
    }
    !win.title.trim().is_empty()
}

/// 链接窗口候选（v0.6.9 纯函数）：内建浏览器特征直接候选；或"新出现的非固定标签标题"窗口。
/// F2（公众号误伤案）：文档/文件预览类窗口标题一律不碰——微信内置的 .doc/.xls/
/// 图片/视频预览窗与公众号阅读页同属 AppEx 窗口类，历史上的 activate+Ctrl 组合键骚扰
/// （甚至误触折叠）多源于把它们当成"链接弹窗候选"。判定 = 标题以已知文件后缀结尾。
pub(crate) const DOC_EXTS: &[&str] = &[
    ".xls", ".xlsx", ".xlsm", ".doc", ".docx", ".pdf", ".ppt", ".pptx", ".txt", ".csv", ".md",
    ".zip", ".rar", ".7z", ".apk", ".exe", ".dmg", ".png", ".jpg", ".jpeg", ".gif", ".bmp",
    ".mp4", ".avi", ".mov", ".wav", ".mp3",
];

/// 预检/记录侧复用的公开别名（语义同 is_document_title）。
pub fn title_has_doc_ext(t: &str) -> bool {
    is_document_title(t)
}

pub(crate) fn is_document_title(t: &str) -> bool {
    let low = t.trim().to_lowercase();
    DOC_EXTS.iter().any(|e| low.ends_with(e))
}

/// 反骚扰预算：窗口法取址（activate + Ctrl+L/A/C 按键注入）每应用 10 分钟最多 2 次。
/// 常驻/连续弹出的阅读页窗口不再被反复抢焦点；预算耗尽只走被动路径（A/D/C）。
fn key_budget_ok(id: &str, now: i64) -> bool {
    static BUDGET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (Vec<i64>, i64)>>> =
        std::sync::OnceLock::new();
    let m = BUDGET.get_or_init(Default::default);
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    let (hits, last_log) = g.entry(id.to_string()).or_default();
    hits.retain(|t| now - t < 600_000);
    if hits.len() >= 2 {
        if now - *last_log >= 600_000 {
            *last_log = now;
            crate::journal::append_instance(id, "[link-open] 窗口按键取址预算用尽（10 分钟 2 次，防骚扰），本轮起仅走被动路径");
        }
        return false;
    }
    hits.push(now);
    true
}

pub(crate) fn is_link_window_candidate(win: &Win, is_new_window: bool) -> bool {
    if looks_like_builtin(win) {
        return true;
    }
    if !is_new_window {
        return false;
    }
    if win.w < 480 || win.h < 360 {
        return false;
    }
    let c = win.cls.to_lowercase();
    if c == "chromium" || c.contains("kasm") || c == "qq" {
        return false;
    }
    if generic_win_title(&win.title) {
        return false;
    }
    !win.title.trim().is_empty()
}

/// 复用窗口标题变化候选（v0.7.3）：曾见窗口标题从"固定标签名"变为非固定名(文章名)。
pub(crate) fn is_title_change_candidate(prev_title: &str, win: &Win) -> bool {
    let prev = prev_title.trim();
    let cur = win.title.trim();
    if prev.is_empty() || prev == cur {
        return false;
    }
    if !generic_win_title(prev) {
        return false;
    }
    if win.w < 480 || win.h < 360 {
        return false;
    }
    let c = win.cls.to_lowercase();
    if c == "chromium" || c.contains("kasm") || c == "qq" {
        return false;
    }
    if generic_win_title(cur) {
        return false;
    }
    !cur.is_empty()
}

/// 列可见窗口脚本（id|class|title|w|h）。WM_CLASS 内层引号必须转义，否则 shell 拆脚本返回空
/// （同 input.ts activeWindowClass v0.6.6 修过的坑）。导出供单测校验。
pub fn list_windows_script_named(name: &str) -> String {
    [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "command -v xdotool >/dev/null 2>&1 || exit 0",
        &format!("for w in $(xdotool search --onlyvisible --name \"{}\" 2>/dev/null); do", name),
        "  cls=$(xprop -id \"$w\" WM_CLASS 2>/dev/null | sed -n \"s/.*, *\\\"\\([^\\\"]*\\)\\\".*/\\1/p\")",
        "  nm=$(xdotool getwindowname \"$w\" 2>/dev/null | head -c 80 | tr \"|\" \" \")",
        "  ww=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Width: *\\([0-9]*\\).*/\\1/p\")",
        "  hh=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\")",
        "  printf \"%s|%s|%s|%s|%s\\n\" \"$w\" \"$cls\" \"$nm\" \"${ww:-0}\" \"${hh:-0}\"",
        "done",
    ]
    .join("\n")
}

/// 枚举 wechat 族全部可见窗口（含**无名**者——内嵌文档预览窗的 X11 名字为空）。
/// wechat 族全窗口（含无名）：把 name 过滤置空后复用同一枚举实现。
pub async fn list_family_windows(inst: &AppRecord) -> Vec<Win> {
    let mut seen = list_windows_named_any(inst).await;
    let cls: Vec<Win> = seen.drain(..).filter(|w| {
        let c = w.cls.to_lowercase();
        c.contains("wechat") || c.contains("minibrowser") || c.contains("weixin")
    }).collect();
    cls
}

async fn list_windows_named_any(inst: &AppRecord) -> Vec<Win> {
    let script = list_windows_script_named("");
    let out = match exec_capture(&inst.container_name, &["sh", "-c", &script], "abc").await {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    let mut rows = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split('|').collect();
        if f.len() < 5 || f[0].is_empty() || !f[0].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        rows.push(Win { id: f[0].to_string(), cls: f[1].to_string(), title: f[2].trim().to_string(), w: f[3].parse().unwrap_or(0), h: f[4].parse().unwrap_or(0) });
    }
    rows
}

pub(crate) async fn list_windows(inst: &AppRecord) -> Vec<Win> {
    let out = match exec_capture(&inst.container_name, &["sh", "-c", &list_windows_script_named(".")], "abc").await {
        Ok(o) => o,
        Err(_) => return Vec::new(),
    };
    let mut rows = Vec::new();
    for line in out.lines() {
        let f: Vec<&str> = line.split('|').collect();
        if f.len() < 5 {
            continue;
        }
        if f[0].is_empty() || !f[0].chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        rows.push(Win {
            id: f[0].to_string(),
            cls: f[1].to_string(),
            title: f[2].to_string(),
            w: f[3].parse().unwrap_or(0),
            h: f[4].parse().unwrap_or(0),
        });
    }
    rows
}

async fn url_from_process(inst: &AppRecord) -> Option<String> {
    let script = [
        "for p in /proc/[0-9]*; do",
        "  e=$(readlink \"$p/exe\" 2>/dev/null) || continue",
        "  case \"$e\" in *WeChatAppEx*|*wechatappex*) ;; *) continue ;; esac",
        "  tr \"\\0\" \" \" < \"$p/cmdline\" 2>/dev/null",
        "  echo",
        "done",
    ]
    .join("\n");
    match exec_capture(&inst.container_name, &["sh", "-c", &script], "abc").await {
        Ok(out) => extract_url(&out),
        Err(_) => None,
    }
}

async fn url_from_window(inst: &AppRecord, window_id: &str) -> Option<String> {
    let focus = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        &format!("xdotool windowactivate --sync {} 2>/dev/null || exit 1", window_id),
        &format!("xdotool windowraise {} 2>/dev/null || true", window_id),
        "sleep 0.2",
        &format!("nm=$(xdotool getwindowname {} 2>/dev/null | head -c 60 | tr \"\\n\\r|\" \"   \"); echo \"ACT {}|$nm\"", window_id, window_id),
    ]
    .join("\n");
    match exec_capture(&inst.container_name, &["sh", "-c", &focus], "abc").await {
        Ok(out) => {
            if let Some(l) = out.lines().find(|l| l.starts_with("ACT ")) {
                crate::journal::append_instance(&inst.id, &format!("[win-act] link-open activate {}", crate::txt::trunc_chars(l[4..].trim(), 90)));
            }
        }
        Err(_) => return None,
    }
    for (key, ms) in [("ctrl+l", 120u64), ("ctrl+a", 80), ("ctrl+c", 150)] {
        crate::journal::append_instance(&inst.id, &format!("[key-act] 注入 {key}（链接快开：取内置浏览器地址栏 URL）"));
        if key_in_instance(inst, key).await.is_err() {
            return None;
        }
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    }
    let out = exec_capture(&inst.container_name, &["sh", "-c", "timeout 2 xclip -o -selection clipboard -t UTF8_STRING 2>/dev/null"], "abc")
        .await
        .ok()?;
    extract_url(&out)
}

// 安全底线：自动关窗逻辑全库物理移除——link-open 内置浏览器窗不再自动关；用户手动关。

async fn url_from_chat_text(inst: &AppRecord, candidate_title: &str) -> Option<String> {
    let tree = read_window_tree(inst).await?;
    let chat = read_chat_from_tree(&tree)?;
    if !candidate_title.is_empty() && !chat.title.trim().is_empty() && chat.title.trim() == candidate_title.trim() {
        return None;
    }
    let n = chat.messages.len();
    for i in (0..n).rev().take(10) {
        if let Some(u) = extract_url(&chat.messages[i]) {
            return Some(u);
        }
    }
    None
}

async fn url_from_clipboard(inst: &AppRecord) -> Option<String> {
    let raw = exec_capture(&inst.container_name, &["sh", "-c", "xclip -selection clipboard -o 2>/dev/null | head -c 4000"], "abc")
        .await
        .ok()?;
    let prev = last_clip().lock().unwrap().get(&inst.id).cloned().unwrap_or_default();
    if raw == prev {
        return None;
    }
    last_clip().lock().unwrap().insert(inst.id.clone(), raw.clone());
    let t = raw.trim();
    // 必须整段就是一条 URL（避免把含 URL 的大段文本误判）
    let is_single_url = (t.starts_with("http://") || t.starts_with("https://")) && !t.chars().any(|c| c.is_whitespace());
    if !is_single_url {
        return None;
    }
    extract_url(t)
}

fn gc_seen(s: &mut Seen, now: u64) {
    s.windows.retain(|_, t| now.saturating_sub(*t) <= SEEN_TTL_MS);
    s.urls.retain(|_, t| now.saturating_sub(*t) <= SEEN_TTL_MS);
    s.all.retain(|_, t| now.saturating_sub(*t) <= SEEN_TTL_MS);
    s.titles.retain(|k, _| s.all.contains_key(k));
}

#[allow(clippy::too_many_arguments)]
async fn tick_one(
    state: &Arc<AppState>,
    inst: &AppRecord,
    browser_id: &str,
    close_builtin: bool,
    allowlist: &[String],
    alert_enabled: bool,
    alert_threshold: i64,
    ask_before: bool,
    title_reuse: bool,
) {
    let now = now_ms();
    let mut url = url_from_process(inst).await; // Path A：进程 cmdline，成功即不碰窗口

    let wins = list_windows(inst).await;
    let (mut target_window, mut target_title, mut via_title_change) = (String::new(), String::new(), false);
    if url.is_none() {
        // Path B：新弹窗/标题变化 → 地址栏复制
        let snap = seen_by().lock().unwrap().get(&inst.id).cloned().unwrap_or_default();
        for w in &wins {
            let is_new = !snap.all.contains_key(&w.id);
            // F2：文档/预览类窗口整窗不碰（不 activate、不按键、不作为聊天猜测目标）。
            if is_document_title(&w.title) {
                continue;
            }
            let prev_title = snap.titles.get(&w.id).cloned().unwrap_or_default();
            // F4：标题变化复用候选默认关闭（linkTitleChangeReuse），开启才允许对旧窗做键注入。
            let title_changed = title_reuse && !is_new && is_title_change_candidate(&prev_title, w);
            if !is_link_window_candidate(w, is_new) && !title_changed {
                continue;
            }
            if snap.windows.contains_key(&w.id) {
                continue;
            }
            target_window = w.id.clone();
            target_title = w.title.clone();
            via_title_change = title_changed;
            // 键注入预算：耗尽则本窗跳过（target 保留给 Path C 猜测语义不变）。
            if key_budget_ok(&inst.id, now as i64) {
                if let Some(u) = url_from_window(inst, &w.id).await {
                    url = Some(u);
                    break;
                }
            }
        }
    }
    // 刷新"上轮可见窗口 + 标题"
    {
        let mut reg = seen_by().lock().unwrap();
        let s = reg.entry(inst.id.clone()).or_default();
        gc_seen(s, now);
        for w in &wins {
            s.all.insert(w.id.clone(), now);
            s.titles.insert(w.id.clone(), w.title.clone());
        }
    }

    if url.is_none() {
        // Path D：剪贴板"复制链接地址"
        if let Some(u) = url_from_clipboard(inst).await {
            url = Some(u.clone());
            journal::append_instance(&inst.id, &format!("[link-open] 从剪贴板取到复制链接：{}", crate::txt::trunc_chars(&u, 90)));
        }
    }

    if url.is_none() {
        // Path C：会话消息文本兜底
        if target_window.is_empty() {
            return;
        }
        match url_from_chat_text(inst, &target_title).await {
            Some(u) => {
                url = Some(u);
                journal::append_instance(
                    &inst.id,
                    &format!("[link-open] 弹窗（标题={}{}）未取到地址栏 URL，改用会话消息里的链接", crate::txt::trunc_chars(&target_title, 40), if via_title_change { "，复用窗口标题变化" } else { "" }),
                );
            }
            None => {
                journal::append_instance(
                    &inst.id,
                    &format!("[link-open] 检测到内置浏览器窗口（id={} 标题={}{}）但未取到 URL，跳过", target_window, crate::txt::trunc_chars(&target_title, 40), if via_title_change { "，复用窗口标题变化" } else { "" }),
                );
                seen_by().lock().unwrap().entry(inst.id.clone()).or_default().windows.insert(target_window, now);
                return;
            }
        }
    }
    let url = url.unwrap();

    if !domain_allowed(&url, allowlist) {
        journal::append_instance(&inst.id, &format!("[link-open] 链接域名不在白名单，跳过：{}", crate::txt::trunc_chars(&url, 90)));
        if !target_window.is_empty() {
            seen_by().lock().unwrap().entry(inst.id.clone()).or_default().windows.insert(target_window, now);
        }
        clear_failures(&inst.id, "link");
        return;
    }

    let fp = {
        let h = host_of(&url);
        let path = url.split("://").nth(1).unwrap_or("").split(['?', '#']).next().unwrap_or("");
        let path_only = path.split('/').skip(1).collect::<Vec<_>>().join("/");
        if h.is_empty() { crate::txt::trunc_chars(&url, 200) } else { format!("h{}p{}", h, path_only) }
    };
    if seen_by().lock().unwrap().get(&inst.id).map(|s| s.urls.contains_key(&fp)).unwrap_or(false) {
        return;
    }

    let browser = match state.apps.find(browser_id) {
        Some(b) if b.kind() == "chromium" => b,
        _ => {
            journal::append_instance(&inst.id, &format!("[link-open] 取到链接 {}… 但目标浏览器应用无效（{}），跳过", crate::txt::trunc_chars(&url, 80), if browser_id.is_empty() { "未选" } else { browser_id }));
            return;
        }
    };

    // AT 安全门：动作前确认微信未锁定、无遗留确认框（读树失败不阻断）。
    if let Some(tree) = read_window_tree(inst).await {
        if let Some(blocker) = blocking_dialog_from_tree(&tree) {
            journal::append_instance(&inst.id, &format!("[link-open] 检测到未处理确认框「{}」，跳过本次链接", crate::txt::trunc_chars(&blocker, 24)));
            return;
        }
        if wechat_locked_from_tree(&tree) {
            journal::append_instance(&inst.id, "[link-open] 微信处于锁定态，跳过本次链接");
            return;
        }
    }

    if ask_before {
        let issued = issue_link_prompt(&inst.id, &url, &target_window, browser_id, close_builtin).is_some();
        if issued {
            let mut reg = seen_by().lock().unwrap();
            let s = reg.entry(inst.id.clone()).or_default();
            s.urls.insert(fp.clone(), now);
            if !target_window.is_empty() {
                s.windows.insert(target_window.clone(), now);
            }
        } else {
            journal::append_instance(&inst.id, &format!("[link-open] 检测到链接但面板页面未打开（无人接收弹窗），打开面板页面后会自动重新提示：{}", crate::txt::trunc_chars(&url, 80)));
        }
        return;
    }

    match open_url_in_instance(&browser, &url).await {
        Ok(_) => {}
        Err(reason) => {
            journal::append_instance(&inst.id, &format!("[link-open] 在浏览器打开失败：{}（{}…）", reason, crate::txt::trunc_chars(&url, 80)));
            report_failure(&inst.id, "link", &reason, alert_enabled, alert_threshold);
            return;
        }
    }
    clear_failures(&inst.id, "link");
    {
        let mut reg = seen_by().lock().unwrap();
        let s = reg.entry(inst.id.clone()).or_default();
        s.urls.insert(fp, now);
        if !target_window.is_empty() {
            s.windows.insert(target_window.clone(), now);
        }
    }
    journal::append_instance(&inst.id, &format!("[link-open] 已自动在浏览器打开：{}{}", crate::txt::trunc_chars(&url, 100), if url.chars().count() > 100 { "…" } else { "" }));
    if close_builtin && !target_window.is_empty() {
        journal::append_instance(&inst.id, &format!("[win-act] link-open no-op：close_builtin=true 但自动关窗已物理移除（不执行任何关窗命令），请手动关闭内置浏览器窗 {}", target_window));
    }
}

/// 启动链接快开轮询（2s tick，对齐 Node startLinkOpenPoller）。仅对启用了 autoOpenLink 的微信应用动作。
pub fn start_link_open_poller(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_run: HashMap<String, u64> = HashMap::new();
        let mut first = true;
        loop {
            ticker.tick().await;
            crate::loops::beat("link-open");
            crate::loops::heartbeat_line("link-open");
            // Node：setTimeout 15s 首跑 + setInterval 2s。这里首轮跳过一次近似（前几秒不抢焦点）。
            if first {
                first = false;
                continue;
            }
            let now = now_ms();
            let mut eligible: Vec<(AppRecord, String, bool, Vec<String>, bool, i64, bool, bool)> = Vec::new();
            for inst in state.apps.list() {
                if inst.kind() != "wechat" {
                    continue;
                }
                let cfg = state.ai_app.config_get(&inst.id);
                if !cfg.get("autoOpenLink").and_then(|v| v.as_bool()).unwrap_or(false) {
                    continue;
                }
                let browser_id = cfg.get("linkBrowserId").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if browser_id.is_empty() {
                    continue;
                }
                let ask = cfg.get("linkAskBeforeOpen").and_then(|v| v.as_bool()).unwrap_or(false);
                // 自动开模式：用户正在看桌面时不抢焦点；ask 模式可检测（提示不抢桌面焦点）。
                if !ask && remote_viewers::has_viewer(&inst.id) {
                    continue;
                }
                let last = last_run.get(&inst.id).copied().unwrap_or(0);
                if now.saturating_sub(last) < 2000 {
                    continue;
                }
                last_run.insert(inst.id.clone(), now);
                let close_builtin = cfg.get("closeBuiltinBrowser").and_then(|v| v.as_bool()).unwrap_or(true);
                let allowlist: Vec<String> = cfg
                    .get("linkDomainAllowlist")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                    .unwrap_or_default();
                let title_reuse = cfg.get("linkTitleChangeReuse").and_then(|v| v.as_bool()).unwrap_or(false);
                let alert_enabled = cfg.get("failureAlertEnabled").and_then(|v| v.as_bool()).unwrap_or(true);
                let alert_threshold = cfg.get("failureAlertThreshold").and_then(|v| v.as_i64()).unwrap_or(3);
                eligible.push((inst, browser_id, close_builtin, allowlist, alert_enabled, alert_threshold, ask, title_reuse));
            }
            // 各 app 独立容器，并发处理（上限 4），慢 tick 不串行拖累其它。
            let futs = eligible.into_iter().map(|(inst, browser_id, close_builtin, allowlist, alert_enabled, alert_threshold, ask, title_reuse)| {
                let st = state.clone();
                async move {
                    tick_one(&st, &inst, &browser_id, close_builtin, &allowlist, alert_enabled, alert_threshold, ask, title_reuse).await;
                }
            });
            futures_util::future::join_all(futs).await;
        }
    });
    journal::append_panel("INFO", "[link-open] 链接快开轮询已启用（2s tick，默认按 app 开关）");
}

/// 向 lock_probe 注册本模块全局 std Mutex 探针。
pub fn register_probes() {
    crate::lock_probe::register("link_open.seen_by", || seen_by().try_lock().is_err());
    crate::lock_probe::register("link_open.last_clip", || last_clip().try_lock().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(cls: &str, title: &str, w: u32, h: u32) -> Win {
        Win { id: "1".into(), cls: cls.into(), title: title.into(), w, h }
    }

    #[test]
    fn document_title_guard_boundaries() {
        assert!(is_document_title("OA账号开通信息表.xls"));
        assert!(is_document_title("报告 .PDF"));   // 大小写不敏感 + 尾部空格
        assert!(is_document_title("季度总结.docx"));
        assert!(!is_document_title("杭州市人才集团第三工会小组")); // 公众号标题不是文档
        assert!(!is_document_title("微信"));
        assert!(!is_document_title(""));
    }

    #[test]
    fn key_budget_two_per_window() {
        let id = "test-budget-app";
        let t0 = 1_000_000_000_000i64;
        assert!(key_budget_ok(id, t0));
        assert!(key_budget_ok(id, t0 + 1_000));
        assert!(!key_budget_ok(id, t0 + 2_000), "10 分钟内第三次必须拒绝");
        assert!(key_budget_ok(id, t0 + 601_000), "窗口滑过后恢复额度");
    }

    #[test]
    fn domain_allowed_empty_unrestricted() {
        assert!(domain_allowed("https://x.com/a", &[]));
    }
    #[test]
    fn domain_allowed_host_and_subdomain() {
        let al = vec!["mp.weixin.qq.com".to_string()];
        assert!(domain_allowed("https://mp.weixin.qq.com/s/abc", &al));
        assert!(!domain_allowed("https://zhihu.com/a", &al));
        let al2 = vec!["qq.com".to_string()];
        assert!(domain_allowed("https://mp.weixin.qq.com/x", &al2)); // 子域命中 qq.com
    }

    #[test]
    fn extract_url_picks_web_and_strips_trailing() {
        // 正则到空白才停；URL 后紧跟空格分隔才干净取到
        assert_eq!(extract_url("看 https://a.com/p?x=1 完").as_deref(), Some("https://a.com/p?x=1"));
        assert_eq!(extract_url("--url=https://zhihu.com/q,").as_deref(), Some("https://zhihu.com/q"));
        assert_eq!(extract_url("no url here"), None);
        assert_eq!(extract_url("http://localhost/x"), None); // host 不含点
    }

    #[test]
    fn link_window_candidate() {
        assert!(is_link_window_candidate(&win("WeChatAppEx", "文章标题", 800, 600), false));
        // 主窗口(wechat class + 固定标题)非新窗不算候选
        assert!(!is_link_window_candidate(&win("wechat", "微信", 800, 600), false));
        // 新出现的 wechat class 非固定标题窗口 = 候选
        assert!(is_link_window_candidate(&win("wechat", "某公众号文章", 800, 600), true));
        // 太小不算
        assert!(!is_link_window_candidate(&win("", "标题", 300, 200), true));
    }

    #[test]
    fn title_change_candidate() {
        // 从固定标签名变文章名
        assert!(is_title_change_candidate("图片和视频", &win("wechat", "新文章", 800, 600)));
        // 从文章名变固定名 → 不算
        assert!(!is_title_change_candidate("新文章", &win("wechat", "图片和视频", 800, 600)));
        // 不变
        assert!(!is_title_change_candidate("新文章", &win("wechat", "新文章", 800, 600)));
    }

    #[test]
    fn list_windows_script_has_escaped_wmclass() {
        let s = list_windows_script_named(".");
        // WM_CLASS sed 内层引号必须转义，否则 shell 拆脚本返回空（历史静默 bug）
        assert!(s.contains(r#"s/.*, *\"\([^\"]*\)\".*/\1/p"#));
    }
}
