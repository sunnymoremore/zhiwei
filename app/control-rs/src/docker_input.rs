//! 键盘/剪贴板自动化（对齐 Node `instances/docker/input.ts`）：
//! X 预检、借剪贴板打字（存/还/弃）、粘贴文本/文件路径/图片、读剪贴板图片、
//! 单键模拟、焦点窗口探测/激活、聊天输入框点击、窗口几何、浏览器开链接。
use crate::apps::AppRecord;
use crate::docker_shared::exec_capture;
use bytes::Bytes;
use std::collections::HashMap;
use std::sync::OnceLock;
use tokio::sync::Mutex;

const XDO_RELEASE_MODS: &str =
    "Control_L Control_R Shift_L Shift_R Alt_L Alt_R Meta_L Meta_R Super_L Super_R ISO_Level3_Shift";

pub fn xdo_key(key: &str) -> String {
    // 服务端按键总是"先释放 xdotool 自己压着的修饰键，再按"（不用 --clearmodifiers，#151）
    format!("xdotool keyup --delay 0 {XDO_RELEASE_MODS} key {key}")
}

pub const X_PRELUDE: &[&str] = &[
    "set -e",
    "display=\"${DISPLAY:-}\"",
    "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
    "export DISPLAY=\"${display:-:1}\"",
    "command -v xclip >/dev/null 2>&1 || { echo \"xclip not installed in instance image\" >&2; exit 127; }",
    "command -v xdotool >/dev/null 2>&1 || { echo \"xdotool not installed in instance image\" >&2; exit 127; }",
];

// ---------- 借剪贴板打字（存/还/弃），见 input.ts 注释 ----------
pub const CLIP_DIR: &str = "/tmp/.zw-clip";
const CLIP_RESTORE_MS: u64 = 1000;
pub const CLIP_SAVE: &str = "D=/tmp/.zw-clip; mkdir -p \"$D\"
if [ ! -e \"$D/saved.type\" ] || [ $(( $(date +%s) - $(stat -c %Y \"$D/saved.type\") )) -gt 20 ]; then
  rm -f \"$D\"/saved.*; ty=none
  tg=$(timeout 1 xclip -o -selection clipboard -t TARGETS 2>/dev/null || true)
  for t in image/png text/uri-list x-special/gnome-copied-files UTF8_STRING text/plain STRING; do
    if printf '%s\\n' \"$tg\" | grep -qxF \"$t\"; then ty=$t; break; fi
  done
  if [ \"$ty\" != none ] && ! timeout 2 xclip -o -selection clipboard -t \"$ty\" > \"$D/saved.data\" 2>/dev/null; then ty=none; fi
  if [ \"$ty\" != none ] && [ \"$(stat -c %s \"$D/saved.data\" 2>/dev/null || echo 0)\" -gt 1000000 ]; then ty=none; rm -f \"$D/saved.data\"; fi
  echo \"$ty\" > \"$D/saved.type\"
else
  touch \"$D/saved.type\"
fi";
const CLIP_RESTORE: &str = "D=/tmp/.zw-clip
[ -e \"$D/saved.type\" ] || exit 0
ty=$(cat \"$D/saved.type\")
cur=$(timeout 1 xclip -o -selection clipboard -t UTF8_STRING 2>/dev/null || true)
if [ \"$ty\" != none ] && [ -e \"$D/typed.txt\" ] && [ \"$cur\" = \"$(cat \"$D/typed.txt\")\" ]; then
  xclip -selection clipboard -t \"$ty\" -i \"$D/saved.data\" >/dev/null 2>&1
fi
rm -f \"$D\"/saved.* \"$D/typed.txt\"";
pub const CLIP_DISCARD: &str = "rm -f /tmp/.zw-clip/saved.* /tmp/.zw-clip/typed.txt";

// ---------- 同应用剪贴板操作串行（对齐 withClipLock） ----------
fn clip_locks() -> &'static Mutex<HashMap<String, ArcMutex>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, ArcMutex>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}
type ArcMutex = std::sync::Arc<Mutex<()>>;

pub async fn with_clip_lock<F, T>(id: &str, f: F) -> T
where
    F: std::future::Future<Output = T>,
{
    let lock = {
        let mut map = clip_locks().lock().await;
        map.entry(id.to_string()).or_default().clone()
    };
    let _guard = lock.lock().await;
    f.await
}

// ---------- 借用恢复调度（对齐 scheduleClipRestore / cancelClipRestore） ----------
static RESTORE_TIMERS: OnceLock<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>> = OnceLock::new();
fn restore_timers() -> &'static Mutex<HashMap<String, tokio::task::JoinHandle<()>>> {
    RESTORE_TIMERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub async fn restore_clipboard(container: &str) {
    let cmd = format!("{}\n{CLIP_RESTORE}", X_PRELUDE.join("\n"));
    let _ = exec_capture(container, &["sh", "-c", &cmd], "abc").await;
}

pub async fn schedule_clip_restore(inst_id: &str, container: &str) {
    let container = container.to_string();
    let inst_id_owned = inst_id.to_string();
    let h = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(CLIP_RESTORE_MS)).await;
        restore_timers().lock().await.remove(&inst_id_owned);
        with_clip_lock(&inst_id_owned, restore_clipboard(&container)).await;
    });
    // 旧定时器若还在，先取消
    if let Some(old) = restore_timers().lock().await.insert(inst_id.to_string(), h) {
        old.abort();
    }
}

/// 取消挂起的恢复；返回是否真的取消了一个（对齐 cancelClipRestore 布尔语义）。
pub fn cancel_clip_restore(inst_id: &str) -> bool {
    if let Ok(mut map) = restore_timers().try_lock() {
        if let Some(h) = map.remove(inst_id) {
            h.abort();
            return true;
        }
    }
    false
}

/// 取消并立即执行恢复（读剪贴板图片 / Ctrl+V 前调用）。
pub async fn cancel_and_restore(inst_id: &str, container: &str) {
    if cancel_clip_restore(inst_id) {
        restore_clipboard(container).await;
    }
}

// ---------- 打字（借剪贴板 + Ctrl+V，事后恢复） ----------
pub async fn type_in_instance(inst: &AppRecord, text: &str) -> Result<(), String> {
    let b64 = base64_encode(text.as_bytes());
    let cmd = [
        X_PRELUDE.join("\n"),
        CLIP_SAVE.to_string(),
        format!("echo '{b64}' | base64 -d > {CLIP_DIR}/typed.txt"),
        // xclip -i 会常驻持有选区，必须重定向 + 后台，否则 exec 等 fds 关闭（~2s/次）
        format!("xclip -selection clipboard -i {CLIP_DIR}/typed.txt >/dev/null 2>&1"),
        xdo_key("ctrl+v"),
    ]
    .join("\n");
    with_clip_lock(&inst.id, async {
        cancel_clip_restore(&inst.id);
        let r = exec_capture(&inst.container_name, &["sh", "-c", &cmd], "abc").await;
        schedule_clip_restore(&inst.id, &inst.container_name).await;
        r.map(|_| ())
    })
    .await
}

// ---------- 粘贴文本（有意换内容：不恢复借用，文本留在容器剪贴板） ----------
pub async fn paste_text_in_instance(inst: &AppRecord, text: &str) -> Result<(), String> {
    let name = format!("zw-paste-{}.txt", chrono::Utc::now().timestamp_millis());
    let tar_bytes = crate::tar::tar_single_file(&name, text.as_bytes());
    let prelude = X_PRELUDE.join("\n");
    let cmd = format!(
        "{prelude}\n{CLIP_DISCARD}\nxclip -selection clipboard -i /tmp/{name} >/dev/null 2>&1\nrm -f /tmp/{name}\n{}",
        xdo_key("ctrl+v")
    );
    let tar_owned = Bytes::from(tar_bytes);
    with_clip_lock(&inst.id, async {
        cancel_clip_restore(&inst.id);
        put_archive(&inst.container_name, tar_owned).await?;
        exec_capture(&inst.container_name, &["bash", "-c", &cmd], "abc").await.map(|_| ())
    })
    .await
}

/// 把文件路径列表写入容器 X 剪贴板（text/uri-list），用户手动 Ctrl+V 领取。
pub async fn paste_file_path_in_instance(
    inst: &AppRecord,
    file_names: &[String],
    dir: &str,
) -> Result<(), String> {
    if file_names.is_empty() {
        return Ok(());
    }
    for n in file_names {
        crate::docker_transfer::assert_safe_name(n)?;
    }
    let tmp = format!("zw-uri-{}.txt", chrono::Utc::now().timestamp_millis());
    // file:// + encodeURIComponent：中文/空格按 URI 规则转义
    let uris: Vec<String> = file_names
        .iter()
        .map(|n| format!("file://{dir}/{}", uri_encode(n)))
        .collect();
    let uris = format!("{}\r\n", uris.join("\r\n"));
    let tar_bytes = crate::tar::tar_single_file(&tmp, uris.as_bytes());
    let prelude = X_PRELUDE.join("\n");
    let cmd = format!(
        "{prelude}\n{CLIP_DISCARD}\nxclip -selection clipboard -t text/uri-list -i /tmp/{tmp} >/dev/null 2>&1\nrm -f /tmp/{tmp}"
    );
    let tar_owned = Bytes::from(tar_bytes);
    with_clip_lock(&inst.id, async {
        cancel_clip_restore(&inst.id);
        put_archive(&inst.container_name, tar_owned).await?;
        exec_capture(&inst.container_name, &["bash", "-c", &cmd], "abc").await.map(|_| ())
    })
    .await
}

/// encodeURIComponent 对齐的最小 URI 编码（保留 unreserved 字符）。
pub fn uri_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || "-_.~".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------- 容器 tar 上传小助手 ----------
async fn put_archive(container: &str, tar_bytes: Bytes) -> Result<(), String> {
    let d = crate::docker_shared::docker();
    let mut opts = bollard::query_parameters::UploadToContainerOptions::default();
    opts.path = "/tmp".to_string();
    d.upload_to_container(
        container,
        Some(opts),
        bollard::body_stream(futures_util::stream::once(async move { tar_bytes })),
    )
    .await
    .map_err(|e| format!("{e}"))
}

// ---------- 活动窗口探测（对齐 activeWindowClass / activeWindowTitle） ----------
/// WM_CLASS 优先（小写），失败回退标题并归一化 wechat/qq。
pub fn active_window_class_command() -> String {
    [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "wid=$(xprop -root _NET_ACTIVE_WINDOW 2>/dev/null | sed -n \"s/.*# //p\")",
        "[ -z \"$wid\" ] && exit 0",
        "cls=$(xprop -id \"$wid\" WM_CLASS 2>/dev/null | sed -n \"s/.*= *\\\"\\([^\\\"]*\\)\\\".*/\\1/p\" | tr \"[:upper:]\" \"[:lower:]\")",
            "res=\"\"",
        "if [ -n \"$cls\" ] && ! printf \"%s\" \"$cls\" | grep -qi \"not found\"; then echo \"$cls\"; exit 0; fi",
        "title=$(xprop -id \"$wid\" _NET_WM_NAME 2>/dev/null | sed -n \"s/.*= *\\\"\\(.*\\)\\\"/\\1/p\")",
        "[ -z \"$title\" ] && title=$(xprop -id \"$wid\" WM_NAME 2>/dev/null | sed -n \"s/.*= *\\\"\\(.*\\)\\\"/\\1/p\")",
        "low=$(printf \"%s\" \"$title\" | tr \"[:upper:]\" \"[:lower:]\")",
        "case \"$low\" in *微信*|*wechat*|*weixin*) echo wechat;; *qq*) echo qq;; *) echo \"$low\";; esac",
    ]
    .join("\n")
}

pub async fn active_window_class(container: &str) -> String {
    match exec_capture(container, &["sh", "-c", &active_window_class_command()], "abc").await {
        Ok(out) => out.trim().lines().next().unwrap_or("").to_string(),
        Err(_) => String::new(),
    }
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 原始窗口标题（无归一化）：防"图片和视频/文章页"误发（对齐 activeWindowTitle）。
pub async fn active_window_title(container: &str) -> String {
    let cmd = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "wid=$(xprop -root _NET_ACTIVE_WINDOW 2>/dev/null | sed -n \"s/.*# //p\")",
        "[ -z \"$wid\" ] && exit 0",
        "title=$(xprop -id \"$wid\" _NET_WM_NAME 2>/dev/null | sed -n \"s/.*= *\\\"\\(.*\\)\\\"/\\1/p\")",
        "[ -z \"$title\" ] && title=$(xprop -id \"$wid\" WM_NAME 2>/dev/null | sed -n \"s/.*= *\\\"\\(.*\\)\\\"/\\1/p\")",
        "printf \"%s\" \"$title\"",
    ]
    .join("\n");
    exec_capture(container, &["sh", "-c", &cmd], "abc")
        .await
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
// ---------- 焦点激活（对齐 focusChatWindow / focusBrowserWindow） ----------
/// 激活聊天主窗口（按标题优先、类名兜底，取最大面积主窗）。
pub async fn focus_chat_window(container: &str, app_type: &str) -> String {
    let want_qq = app_type.to_lowercase().contains("qq");
    let (cls_pattern, title_pattern) = if want_qq { ("qq", "QQ") } else { ("wechat", "微信|wechat") };
    let x_prelude_no_xclip = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
    ]
    .join("\n");
    let cmd = format!(
        "{}\n{}",
        x_prelude_no_xclip,
        [
            "command -v xdotool >/dev/null 2>&1 || exit 0",
            &format!("ids1=$(xdotool search --onlyvisible --class '{cls_pattern}' 2>/dev/null)"),
            &format!("ids2=$(xdotool search --onlyvisible --name '{title_pattern}' 2>/dev/null)"),
            "if [ -n \"$(printf \"%s\" \"$ids2\" | tr -d \"[:space:]\")\" ]; then ids=\"$ids2\"; else ids=\"$ids1\"; fi",
            "[ -z \"$(printf \"%s\" \"$ids\" | tr -d \"[:space:]\")\" ] && exit 0",
            "best=\"\"; bestArea=0",
            "for w in $ids; do",
            "  geo=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Width: *\\([0-9]*\\).*/\\1/p\")",
            "  h=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\")",
            "  [ -z \"$geo\" ] && continue; [ -z \"$h\" ] && h=0",
            "  area=$((geo*h))",
            "  if [ \"$area\" -gt \"$bestArea\" ]; then bestArea=$area; best=$w; fi",
            "done",
            "[ -z \"$best\" ] && best=$(printf \"%s\" \"$ids\" | head -1)",
            "xdotool windowactivate --sync \"$best\" 2>/dev/null || exit 0",
            "xdotool windowraise \"$best\" 2>/dev/null || true",
            "sleep 0.2",
            "focus=$(xdotool getwindowfocus 2>/dev/null)",
            "[ \"$focus\" = \"$best\" ] || exit 0",
            "cls=$(xprop -id \"$focus\" WM_CLASS 2>/dev/null | sed -n \"s/.*= *\\\"\\([^\\\"]*\\)\\\".*/\\1/p\" | tr \"[:upper:]\" \"[:lower:]\")",
            "res=\"\"",
            "if [ -n \"$cls\" ] && ! printf \"%s\" \"$cls\" | grep -qi \"not found\"; then res=\"$cls\"; else",
            "title=$(xprop -id \"$focus\" _NET_WM_NAME 2>/dev/null | sed -n \"s/.*= *\\\"\\(.*\\)\\\"/\\1/p\")",
            "[ -z \"$title\" ] && title=$(xprop -id \"$focus\" WM_NAME 2>/dev/null | sed -n \"s/.*= *\\\"\\(.*\\)\\\"/\\1/p\")",
            "low=$(printf \"%s\" \"$title\" | tr \"[:upper:]\" \"[:lower:]\")",
            "case \"$low\" in *微信*|*wechat*|*weixin*) res=wechat;; *qq*) res=qq;; *) res=\"$low\";; esac",
            "fi",
            // 动作级日志（公众号最小化案取证）：回报被激活窗口 id+标题；解析后仅把类名交调用方。
            "nm=$(xdotool getwindowname \"$best\" 2>/dev/null | head -c 60 | tr \"\\n\\r|\" \"   \")",
            "echo \"R=$res|ACT=$best|$nm\"",
        ]
        .join("\n")
    );
    match exec_capture(container, &["sh", "-c", &cmd], "abc").await {
        Ok(out) => {
            let line = out.trim().lines().last().unwrap_or("").trim().to_string();
            if let Some(rest) = line.strip_prefix("R=") {
                if let Some(i) = rest.find("|ACT=") {
                    crate::journal::append_panel("INFO", &format!("[win-act] focus chat container={} {}", container, &rest[i + 5..]));
                    rest[..i].to_string()
                } else {
                    rest.to_string()
                }
            } else {
                line
            }
        }
        Err(_) => String::new(),
    }
}

/// 激活 chromium 窗口（对齐 focusBrowserWindow），返回小写类名。
pub async fn focus_browser_window(container: &str) -> String {
    let cmd = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "command -v xdotool >/dev/null 2>&1 || exit 0",
        "ids=$(xdotool search --onlyvisible --class 'chromium' 2>/dev/null)",
        "if [ -z \"$(printf \"%s\" \"$ids\" | tr -d \"[:space:]\")\" ]; then ids=$(xdotool search --onlyvisible --class \"Chromium\" 2>/dev/null); fi",
        "[ -z \"$(printf \"%s\" \"$ids\" | tr -d \"[:space:]\")\" ] && exit 0",
        "best=\"\"; bestArea=0",
        "for w in $ids; do",
        "  ww=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Width: *\\([0-9]*\\).*/\\1/p\")",
        "  hh=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\")",
        "  [ -z \"$ww\" ] && continue; [ -z \"$hh\" ] && hh=0",
        "  area=$((ww*hh))",
        "  if [ \"$area\" -gt \"$bestArea\" ]; then bestArea=$area; best=$w; fi",
        "done",
        "[ -z \"$best\" ] && best=$(printf \"%s\" \"$ids\" | head -1)",
        "xdotool windowactivate --sync \"$best\" 2>/dev/null || exit 0",
        "xdotool windowraise \"$best\" 2>/dev/null || true",
        "sleep 0.2",
        "focus=$(xdotool getwindowfocus 2>/dev/null)",
        "[ \"$focus\" = \"$best\" ] || exit 0",
        "cls=$(xprop -id \"$focus\" WM_CLASS 2>/dev/null | sed -n \"s/.*= *\\\"\\([^\\\"]*\\)\\\".*/\\1/p\" | tr \"[:upper:]\" \"[:lower:]\")",
        "[ -z \"$cls\" ] && cls=chromium",
        "echo \"$cls\"",
    ]
    .join("\n");
    match exec_capture(container, &["sh", "-c", &cmd], "abc").await {
        Ok(out) => out.trim().lines().next().unwrap_or("").to_string(),
        Err(_) => String::new(),
    }
}

/// 浏览器应用开链接：激活 → Ctrl+L → 粘贴 → 回车。只收 http/https。
pub async fn open_url_in_instance(inst: &AppRecord, url: &str) -> Result<String, String> {
    // 返回激活的窗口类名；Err(message) 为失败原因
    let lower = url.trim().to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("只支持 http/https 链接".into());
    }
    if url.len() > 4000 {
        return Err("链接过长".into());
    }
    if lower.contains(char::is_whitespace) || lower.chars().any(|c| c.is_control()) {
        return Err("链接格式不正确".into());
    }
    let cls = focus_browser_window(&inst.container_name).await;
    if cls.is_empty() {
        return Err("未找到浏览器窗口，请确认该应用的 Chromium 已打开".into());
    }
    key_in_instance(inst, "ctrl+l").await?;
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    paste_text_in_instance(inst, url.trim()).await?;
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    key_in_instance(inst, "Return").await?;
    Ok(cls)
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 聚焦聊天输入框：窗口中部偏下点击（对齐 focusChatInput 相对坐标）。
pub async fn focus_chat_input(container: &str, app_type: &str) -> bool {
    let want_qq = app_type.to_lowercase().contains("qq");
    let (cls_pattern, title_pattern) = if want_qq { ("qq", "QQ") } else { ("wechat", "微信|wechat") };
    let cmd = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "command -v xdotool >/dev/null 2>&1 || exit 1",
        &format!("ids1=$(xdotool search --onlyvisible --class '{cls_pattern}' 2>/dev/null)"),
        &format!("ids2=$(xdotool search --onlyvisible --name '{title_pattern}' 2>/dev/null)"),
        "if [ -n \"$(printf \"%s\" \"$ids2\" | tr -d \"[:space:]\")\" ]; then ids=\"$ids2\"; else ids=\"$ids1\"; fi",
        "[ -z \"$(printf \"%s\" \"$ids\" | tr -d \"[:space:]\")\" ] && exit 1",
        "best=\"\"; bestArea=0; bw=0; bh=0",
        "for w in $ids; do",
        "  ww=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Width: *\\([0-9]*\\).*/\\1/p\")",
        "  hh=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\")",
        "  [ -z \"$ww\" ] && continue; [ -z \"$hh\" ] && hh=0",
        "  area=$((ww*hh))",
        "  if [ \"$area\" -gt \"$bestArea\" ]; then bestArea=$area; best=$w; bw=$ww; bh=$hh; fi",
        "done",
        "[ -z \"$best\" ] && exit 1",
        "xdotool windowactivate --sync \"$best\" 2>/dev/null || exit 1",
        "xdotool windowraise \"$best\" 2>/dev/null || true",
        "sleep 0.15",
        "[ \"$bw\" -lt 400 ] && bw=1000; [ \"$bh\" -lt 300 ] && bh=600",
        "ix=$((bw*45/100)); iy=$((bh-55))",
        "xdotool mousemove --window \"$best\" \"$ix\" \"$iy\" click 1 2>/dev/null || exit 1",
        "sleep 0.15",
        "echo ok",
    ]
    .join("\n");
    exec_capture(container, &["sh", "-c", &cmd], "abc")
        .await
        .map(|s| s.trim().contains("ok"))
        .unwrap_or(false)
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 主窗口几何（root 绝对坐标），点击安全护栏数据源（对齐 chatWindowGeometry）。
pub async fn chat_window_geometry(container: &str, app_type: &str) -> Option<(i64, i64, i64, i64)> {
    let want_qq = app_type.to_lowercase().contains("qq");
    let (cls_pattern, title_pattern) = if want_qq { ("qq", "QQ") } else { ("wechat", "微信|wechat") };
    let cmd = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "command -v xdotool >/dev/null 2>&1 || exit 1",
        &format!("ids2=$(xdotool search --onlyvisible --name '{title_pattern}' 2>/dev/null)"),
        &format!("ids1=$(xdotool search --onlyvisible --class '{cls_pattern}' 2>/dev/null)"),
        "if [ -n \"$(printf \"%s\" \"$ids2\" | tr -d \"[:space:]\")\" ]; then ids=\"$ids2\"; else ids=\"$ids1\"; fi",
        "[ -z \"$(printf \"%s\" \"$ids\" | tr -d \"[:space:]\")\" ] && exit 1",
        "best=\"\"; bestArea=0",
        "for w in $ids; do",
        "  ww=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Width: *\\([0-9]*\\).*/\\1/p\")",
        "  hh=$(xwininfo -id \"$w\" 2>/dev/null | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\")",
        "  [ -z \"$ww\" ] && continue; [ -z \"$hh\" ] && hh=0",
        "  area=$((ww*hh))",
        "  if [ \"$area\" -gt \"$bestArea\" ]; then bestArea=$area; best=$w; fi",
        "done",
        "[ -z \"$best\" ] && exit 1",
        "xwininfo -id \"$best\" | sed -n \"s/.*Absolute upper-left X: */X=/p; s/.*Absolute upper-left Y: */Y=/p; s/.*Width: */W=/p; s/.*Height: */H=/p\" | tr \"\\n\" \" \"",
        "echo",
    ]
    .join("\n");
    let out = exec_capture(container, &["sh", "-c", &cmd], "abc").await.ok()?;
    let mut nums: Vec<i64> = Vec::new();
    for part in out.trim().split_whitespace() {
        let clean = part.trim_start_matches(['X', 'Y', 'W', 'H', '=']);
        if let Ok(n) = clean.parse::<i64>() {
            if n >= 0 {
                nums.push(n);
            }
        }
    }
    if nums.len() < 4 {
        return None;
    }
    let (x, y, w, h) = (nums[0], nums[1], nums[2], nums[3]);
    if w < 50 || h < 50 {
        return None;
    }
    Some((x, y, w, h))
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 点击会话列表指定行（root 绝对坐标，来自截图识别）。
pub async fn click_chat_in_list(container: &str, x: i64, y: i64) -> bool {
    let cmd = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "command -v xdotool >/dev/null 2>&1 || exit 1",
        &format!("xdotool mousemove {} {} click 1 2>/dev/null || exit 2", x.max(0), y.max(0)),
        "sleep 0.4",
        "echo ok",
    ]
    .join("\n");
    exec_capture(container, &["sh", "-c", &cmd], "abc")
        .await
        .map(|s| s.trim().contains("ok"))
        .unwrap_or(false)
}

/// 剪贴板写路径 + 焦点在聊天应用时自动 Ctrl+V（对齐 sendFilesToInstance）。
pub async fn send_files_to_instance(
    inst: &AppRecord,
    file_names: &[String],
    app_type: &str,
    dir: &str,
) -> Result<(bool, String), String> {
    paste_file_path_in_instance(inst, file_names, dir).await?;
    let cls = active_window_class(&inst.container_name).await;
    let wechat_like = cls.contains("wechat")
        || cls.contains("weixin")
        || cls.contains("qq")
        || (cls.is_empty() && (app_type.contains("wechat") || app_type.contains("qq")));
    if !wechat_like {
        return Ok((false, cls));
    }
    let cmd = format!("{}\n{}", X_PRELUDE.join("\n"), xdo_key("ctrl+v"));
    exec_capture(&inst.container_name, &["bash", "-c", &cmd], "abc").await?;
    Ok((true, cls))
}

// ---------- 图片粘贴 / 读取 ----------
pub const PASTE_IMAGE_PNG_MAX: usize = 1_000_000;
pub const PASTE_IMAGE_PNG_TOO_BIG: &str =
    "PNG 图片超过 1MB：放进容器剪贴板会让应用卡死（KasmVNC 取剪贴板的缺陷）。请刷新面板页面后重试（新版会自动压缩），或改用「文件」发送";
pub const CLIPBOARD_IMAGE_MAX: usize = 64 * 1024 * 1024;

fn paste_image_ext(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        _ => None,
    }
}

/// 该应用 KasmVNC 是否不再取 image/png 剪贴板（大 PNG 不会卡死）：读运行中 Xvnc 的启动参数，
/// 按容器 id + 启动时间缓存；取不到时按"未修复"处理（宁可多压缩一次）。
pub async fn instance_accepts_large_png(container: &str) -> bool {
    let info = match crate::docker_shared::inspect_container(container).await {
        Some(i) => i,
        None => return false,
    };
    let id = info.id.clone().unwrap_or_default();
    let started_at = info
        .state
        .as_ref()
        .and_then(|s| s.started_at.clone())
        .map(|t| format!("{t:?}"))
        .unwrap_or_default();
    let key = format!("{id}@{started_at}");
    static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().await.get(&key) {
        return *hit;
    }
    let out = exec_capture(
        container,
        &["sh", "-c", "p=$(pgrep -x \"Xvnc|Xkasmvnc\" | head -1); [ -n \"$p\" ] && tr \"\\0\" \" \" < /proc/$p/cmdline"],
        "abc",
    )
    .await
    .unwrap_or_default();
    let safe = out
        .match_indices("-DLP_ClipTypes")
        .next()
        .and_then(|(i, _)| out[i + "-DLP_ClipTypes".len()..].split_whitespace().next().map(|s| s.to_string()))
        .map(|types| !types.split(',').any(|t| t == "image/png"))
        .unwrap_or(false);
    if !out.trim().is_empty() {
        let mut map = cache.lock().await;
        if map.len() > 200 {
            map.clear();
        }
        map.insert(key, safe);
    }
    safe
}

/// 粘贴图片：写容器 X 剪贴板（指定 MIME）→ 确认可读 → Ctrl+V。
/// 旧应用大 PNG 直接拒绝（png_too_big 语义由调用方转换）。
pub async fn paste_image_in_instance(
    inst: &AppRecord,
    mime: &str,
    content: &[u8],
    allow_large_png: bool,
) -> Result<(), String> {
    let ext = paste_image_ext(mime).ok_or("不支持的图片类型")?;
    if mime == "image/png" && content.len() > PASTE_IMAGE_PNG_MAX && !allow_large_png {
        return Err(format!("PNG_TOO_BIG: {PASTE_IMAGE_PNG_TOO_BIG}"));
    }
    let name = format!("zw-paste-{}.{ext}", chrono::Utc::now().timestamp_millis());
    let tar_bytes = crate::tar::tar_single_file(&name, content);
    let prelude = X_PRELUDE.join("\n");
    let script = [
        prelude,
        CLIP_DISCARD.into(),
        "find /tmp -maxdepth 1 -name 'zw-paste-*' -mmin +10 -delete 2>/dev/null || true".into(),
        "pkill -f '^xclip .*-i /tmp/' 2>/dev/null || true".into(),
        format!("xclip -selection clipboard -t {mime} -i /tmp/{name} >/dev/null 2>&1"),
        // 粘贴前确认剪贴板可读（rc=124 = 真卡死）：放弃并杀掉卡住的 xclip
        "n=0".into(),
        "while :; do".into(),
        "  tg=$(timeout 2 xclip -o -selection clipboard -t TARGETS 2>/dev/null) && rc=0 || rc=$?".into(),
        format!("  if printf '%s\\n' \"$tg\" | grep -qxF '{mime}'; then break; fi"),
        "  n=$((n + 1))".into(),
        "  if [ \"$rc\" = 124 ] || [ \"$n\" -ge 20 ]; then".into(),
        format!("    pkill -f '^xclip .*-i /tmp/{name}' 2>/dev/null || true"),
        "    echo '容器剪贴板没有响应，已放弃这次粘贴（图片可能太大，请改用「文件」发送）' >&2; exit 3".into(),
        "  fi".into(),
        "  sleep 0.05".into(),
        "done".into(),
        xdo_key("ctrl+v"),
    ]
    .join("\n");
    let tar_owned = Bytes::from(tar_bytes);
    with_clip_lock(&inst.id, async {
        cancel_clip_restore(&inst.id); // 有意换成这张图：打字借用的剪贴板不再恢复
        put_archive(&inst.container_name, tar_owned).await?;
        exec_capture(&inst.container_name, &["bash", "-c", &script], "abc").await.map(|_| ())
    })
    .await
}

/// 反向读取容器剪贴板 image/png（只读不按键）。容器内 base64 转文本回传。
pub async fn read_clipboard_image(inst: &AppRecord) -> Result<Vec<u8>, String> {
    with_clip_lock(&inst.id, async {
        cancel_and_restore(&inst.id, &inst.container_name).await;
        let prelude = X_PRELUDE.join("\n");
        let cmd = format!(
            "{prelude}\ntimeout 1 xclip -o -selection clipboard -t TARGETS 2>/dev/null | grep -qxF image/png || {{ echo \"应用剪贴板里没有图片：请先在应用里右键图片「复制」\" >&2; exit 3; }}\ntimeout 5 xclip -o -selection clipboard -t image/png 2>/dev/null | head -c {} | base64 -w0",
            CLIPBOARD_IMAGE_MAX + 1
        );
        let b64 = exec_capture(&inst.container_name, &["bash", "-c", &cmd], "abc")
            .await
            .map_err(|e| if e.contains("没有图片") { e } else { format!("读取应用剪贴板图片失败: {e}") })?;
        let content = base64_decode(b64.trim())?;
        if content.len() > CLIPBOARD_IMAGE_MAX {
            return Err("图片超过 64 MiB".into());
        }
        const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
        if content.len() < 8 || content[..8] != PNG_SIG {
            return Err("读取到的剪贴板图片无效".into());
        }
        Ok(content)
    })
    .await
}

// ---------- 单键模拟 ----------
/// key 为 xdotool keysym（可带至多 3 个修饰前缀），白名单防 shell 注入。
pub fn valid_key(key: &str) -> bool {
    let mut rest = key;
    let mut mods = 0;
    loop {
        let Some(idx) = rest.find('+') else { break };
        let prefix = &rest[..idx];
        if matches!(prefix, "ctrl" | "shift" | "alt" | "super") {
            mods += 1;
            if mods > 3 {
                return false;
            }
            rest = &rest[idx + 1..];
        } else {
            return false;
        }
    }
    !rest.is_empty() && rest.len() <= 20 && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 带审计的按键（杜绝静默注入）：每个键都落 [key-act] 日志（键名+原因）。
pub async fn key_act(inst: &AppRecord, key: &str, reason: &str) -> Result<(), String> {
    crate::journal::append_instance(&inst.id, &format!("[key-act] 注入 {key}（{reason}）"));
    key_in_instance(inst, key).await
}

pub async fn key_in_instance(inst: &AppRecord, key: &str) -> Result<(), String> {
    if !valid_key(key) {
        return Err("按键名不合法".into());
    }
    let cmd = format!("{}\n{}", X_PRELUDE.join("\n"), xdo_key(key));
    if key.eq_ignore_ascii_case("ctrl+v") {
        // 粘贴：若打字借用的剪贴板还没恢复，先恢复（否则贴出去的是打字内容）
        with_clip_lock(&inst.id, async {
            cancel_and_restore(&inst.id, &inst.container_name).await;
            exec_capture(&inst.container_name, &["sh", "-c", &cmd], "abc").await.map(|_| ())
        })
        .await
    } else {
        exec_capture(&inst.container_name, &["sh", "-c", &cmd], "abc").await.map(|_| ())
    }
}

// ---------- base64 小助手 ----------
pub fn base64_encode(data: &[u8]) -> String {
    const TBL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], chunk.get(1).copied().unwrap_or(0), chunk.get(2).copied().unwrap_or(0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TBL[(n >> 18) as usize & 63] as char);
        out.push(TBL[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TBL[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TBL[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let mut rev = [255u8; 256];
    const TBL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (i, c) in TBL.iter().enumerate() {
        rev[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for c in s.bytes() {
        if c == b'=' || c == b'\n' || c == b'\r' {
            continue;
        }
        let v = rev[c as usize];
        if v == 255 {
            return Err("剪贴板内容 base64 解码失败".into());
        }
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_whitelist() {
        assert!(valid_key("ctrl+v"));
        assert!(valid_key("Return"));
        assert!(valid_key("ctrl+shift+Tab"));
        assert!(!valid_key("rm -rf"));
        assert!(!valid_key("ctrl+shift+alt+ctrl+x")); // 4 个修饰
        assert!(!valid_key("$(x)"));
        assert!(!valid_key("a;b"));
    }

    #[test]
    fn base64_roundtrip() {
        let cases = ["", "h", "he", "hello", "你好，世界", "line1\nline2 中文 🎉"];
        for c in cases {
            assert_eq!(String::from_utf8(base64_decode(&base64_encode(c.as_bytes())).unwrap()).unwrap(), c);
        }
    }

    #[test]
    fn uri_encode_matches_component() {
        assert_eq!(uri_encode("a b/中.txt"), "a%20b%2F%E4%B8%AD.txt");
        assert_eq!(uri_encode("abc-_.~123"), "abc-_.~123");
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("docker_input.RESTORE_TIMERS", || { RESTORE_TIMERS.get().map(|m| m.try_lock().is_err()).unwrap_or(false) }); }
