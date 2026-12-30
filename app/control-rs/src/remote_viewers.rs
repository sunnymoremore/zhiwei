//! `/remote` 单链接接管（移植 Node `http/context.ts` 的 currentViewers/supersededViewers +
//! bindViewerSocket/takenOverBy）。
//!
//! 同一应用同一时间只在一处显示桌面：新页面(viewer)打开时，把旧 viewer 标记为 superseded 并
//! abort 其隧道任务（销毁其 socket），避免两条 VNC 链接并存把 Xvnc 挤到卡死；被接管的旧页面
//! 之后重连一律回 409（提示"在这里继续使用"），防止它反过来踢掉当前正在看的页面。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::task::AbortHandle;

const SUPERSEDED_KEEP: usize = 32;
/// 冻结页面提示保留时长（10 分钟）：超过后认为该旧窗口已关闭，避免反复进出累积「另有 N 个已冻结的旧窗口」。
const FROZEN_TTL_MS: u64 = 10 * 60 * 1000;
/// current 心跳超时（45 秒）：部分 App 内嵌 webview（如飞牛）关闭页面不触发 pagehide/beforeunload，
/// 旧 current 记录残留导致下次打开弹「正在其他窗口显示」。前端每 15s 发一次心跳，超时视为已关闭自动释放。
const CURRENT_STALE_MS: u64 = 45 * 1000;

#[derive(Clone)]
pub struct ReplacedBy {
    pub by: String,
    #[allow(dead_code)]
    pub at: u64,
}

/// 当前/已冻结 viewer 的描述信息（多端抢占交互：新页面打开前列出「还有哪些窗口开着」）。
#[derive(Clone)]
pub struct ViewerInfo {
    pub id: String,
    pub label: String,
    pub username: String,
    pub since_ms: u64,
}

struct Current {
    id: String,
    #[allow(dead_code)]
    username: String,
    label: String,
    since_ms: u64,
    /// 最近一次心跳时间：webview 被杀时 pagehide 不会触发，靠心跳停止判定 stale 自动释放。
    last_seen_ms: u64,
    handle: AbortHandle,
}

#[derive(Default)]
struct Registry {
    current: HashMap<String, Current>, // instId -> 当前显示桌面者
    superseded: HashMap<String, HashMap<String, ReplacedBy>>, // instId -> viewerId -> 被谁顶替
}

fn reg() -> &'static Mutex<Registry> {
    static R: std::sync::OnceLock<Mutex<Registry>> = std::sync::OnceLock::new();
    R.get_or_init(Default::default)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// viewer id 合法性（对齐 VIEWER_ID_RE /^[A-Za-z0-9_-]{8,64}$/）。
pub fn valid_viewer(v: &str) -> bool {
    (8..=64).contains(&v.len()) && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// 从 query 串里取 zhiwei_viewer 参数（对齐 desktopUrl 的 `zhiwei_viewer=`）。
pub fn parse_viewer(query: Option<&str>) -> Option<String> {
    let q = query?;
    for pair in q.split('&') {
        let mut kv = pair.splitn(2, '=');
        if kv.next()? == "zhiwei_viewer" {
            let val = kv.next().unwrap_or("");
            if valid_viewer(val) {
                return Some(val.to_string());
            }
            return None;
        }
    }
    None
}

/// 该 viewer 是否已被别处接管（重连应被拒 409）。
pub fn is_superseded(inst: &str, viewer: &str) -> Option<ReplacedBy> {
    let r = reg().lock().unwrap();
    r.superseded.get(inst).and_then(|m| m.get(viewer)).cloned()
}

/// 把 viewer 设为当前显示者；返回被顶替的旧 viewer (id, handle)（同 id 重连返回 None）。
/// 调用方需对返回的 handle 执行 abort()。
pub fn bind(inst: &str, viewer: &str, username: &str, by_label: &str, handle: AbortHandle) -> Option<(String, AbortHandle)> {
    let mut r = reg().lock().unwrap();
    let cur = r.current.get(inst);
    if let Some(c) = cur {
        if c.id == viewer {
            // 同一页面重连：仅刷新 handle，不产生接管。
            let since = c.since_ms; // 重连不算重新打开，保留首次打开时间
            r.current.insert(
                inst.into(),
                Current {
                    id: viewer.into(),
                    username: username.into(),
                    label: by_label.into(),
                    since_ms: since,
                    last_seen_ms: now_ms(),
                    handle,
                },
            );
            return None;
        }
        let old_id = c.id.clone();
        let old_handle = c.handle.clone();
        let m = r.superseded.entry(inst.into()).or_default();
        m.insert(old_id.clone(), ReplacedBy { by: by_label.into(), at: now_ms() });
        if m.len() > SUPERSEDED_KEEP {
            // 记不住太多就整体收敛（丢最旧无妨：被遗忘的页面重连只会再踢一次）。
            let keep: Vec<String> = m.keys().take(SUPERSEDED_KEEP).cloned().collect();
            m.retain(|k, _| keep.contains(k));
        }
        r.current.insert(
            inst.into(),
            Current {
                id: viewer.into(),
                username: username.into(),
                label: by_label.into(),
                since_ms: now_ms(),
                last_seen_ms: now_ms(),
                handle,
            },
        );
        return Some((old_id, old_handle));
    }
    r.current.insert(
        inst.into(),
        Current {
            id: viewer.into(),
            username: username.into(),
            label: by_label.into(),
            since_ms: now_ms(),
            last_seen_ms: now_ms(),
            handle,
        },
    );
    None
}

/// 前端心跳（15s 间隔）：刷新 current 的 last_seen，防活跃页面被 stale 判定误清。
/// viewer 不匹配（已被顶替）时静默忽略。
pub fn heartbeat(inst: &str, viewer: &str) {
    let mut r = reg().lock().unwrap();
    if let Some(c) = r.current.get_mut(inst) {
        if c.id == viewer {
            c.last_seen_ms = now_ms();
        }
    }
}

/// 清理 stale 的 current 记录（心跳超时视为页面已关闭）：返回被清理的 (instId, handle) 列表供调用方 abort。
fn sweep_stale_locked(r: &mut Registry) -> Vec<(String, AbortHandle)> {
    let now = now_ms();
    let stale: Vec<String> = r
        .current
        .iter()
        .filter(|(_, c)| now.saturating_sub(c.last_seen_ms) > CURRENT_STALE_MS)
        .map(|(k, _)| k.clone())
        .collect();
    stale
        .into_iter()
        .filter_map(|k| r.current.remove(&k).map(|c| (k, c.handle)))
        .collect()
}

/// 隧道任务结束时释放：仅当自己仍是当前显示者才摘除（避免误删已接管的新页面）。
pub fn release(inst: &str, viewer: &str) {
    let mut r = reg().lock().unwrap();
    if r.current.get(inst).map(|c| c.id == viewer).unwrap_or(false) {
        r.current.remove(inst);
    }
}

/// 页面离开/关闭时主动释放：除 release 的当前摘除外，还清掉该 viewer 自己作为「已冻结旧窗口」的记录，
/// 并顺带清理过期的冻结记录，避免多次进入后冻结窗口数不断累积。
pub fn leave(inst: &str, viewer: &str) {
    let mut r = reg().lock().unwrap();
    if r.current.get(inst).map(|c| c.id == viewer).unwrap_or(false) {
        r.current.remove(inst);
    }
    if let Some(m) = r.superseded.get_mut(inst) {
        m.remove(viewer);
        let now = now_ms();
        m.retain(|_, rep| now.saturating_sub(rep.at) <= FROZEN_TTL_MS);
    }
}

/// 该应用当前是否有人在看桌面（近似 Node isUserActive：自动开链接时避免抢占正在操作用户的焦点）。
pub fn has_viewer(inst: &str) -> bool {
    let mut r = reg().lock().unwrap();
    for (_, h) in sweep_stale_locked(&mut r) {
        h.abort();
    }
    r.current.contains_key(inst)
}

/// 当前正在显示桌面的 viewer 信息（无则 None）。多端抢占交互用：新页面打开前先问「还有谁在看」。
pub fn describe(inst: &str) -> Option<ViewerInfo> {
    let mut r = reg().lock().unwrap();
    // 先清理心跳超时的 stale current：webview 关闭不触发 pagehide 时，这里兜底释放，
    // 让下一次打开不再弹「该桌面正在其他窗口显示」。被清理的隧道句柄 abort（socket 断开无害）。
    for (_, h) in sweep_stale_locked(&mut r) {
        h.abort();
    }
    r.current.get(inst).map(|c| ViewerInfo {
        id: c.id.clone(),
        label: c.label.clone(),
        username: c.username.clone(),
        since_ms: c.since_ms,
    })
}

/// 该应用已被顶替、但页面可能仍开着的 viewer 列表（label=顶替者的设备标签，since_ms=被顶替时间）。
/// 仅返回 FROZEN_TTL_MS 内的记录：过期视为已关闭，避免旧窗口计数无限累积。
pub fn frozen(inst: &str) -> Vec<ViewerInfo> {
    let r = reg().lock().unwrap();
    let now = now_ms();
    r.superseded
        .get(inst)
        .map(|m| {
            m.iter()
                .filter(|(_, rep)| now.saturating_sub(rep.at) <= FROZEN_TTL_MS)
                .map(|(id, rep)| ViewerInfo { id: id.clone(), label: rep.by.clone(), username: String::new(), since_ms: rep.at })
                .collect()
        })
        .unwrap_or_default()
}

/// 是否存在任一活跃桌面 viewer（watchdog 内存软阈值"无活跃会话才重启"的判定；对齐 Node soft）。
pub fn any_active_viewer() -> bool {
    let mut r = reg().lock().unwrap();
    for (_, h) in sweep_stale_locked(&mut r) {
        h.abort();
    }
    !r.current.is_empty()
}

/// 向 lock_probe 注册本模块全局 std Mutex 探针。
pub fn register_probes() {
    crate::lock_probe::register("remote_viewers.reg", || reg().try_lock().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_handle() -> AbortHandle {
        // 立刻退出的任务，只为拿到一个 AbortHandle。
        tokio::spawn(async {}).abort_handle()
    }

    #[test]
    fn viewer_valid_and_parse() {
        assert!(valid_viewer("abcdefgh")); // 8 位合法
        assert!(!valid_viewer("short")); // <8
        assert!(!valid_viewer("has space1")); // 非法字符
        assert_eq!(parse_viewer(Some("resize=remote&zhiwei_viewer=abcd1234")), Some("abcd1234".into()));
        assert_eq!(parse_viewer(Some("zhiwei_viewer=short")), None);
        assert_eq!(parse_viewer(Some("resize=remote")), None);
        assert_eq!(parse_viewer(None), None);
    }

    #[tokio::test]
    async fn any_active_viewer_reflects_current_map() {
        // 串行测试环境：先清掉其它用例可能残留的登记，保证起点为空。
        for inst in ["vt-inst-a", "vt-inst-b"] {
            release(inst, "viewer-any");
        }
        assert!(!any_active_viewer(), "无登记时应为 false");
        bind("vt-inst-a", "viewer-any", "admin", "测试（web）", dummy_handle());
        assert!(any_active_viewer(), "有 viewer 后应为 true");
        release("vt-inst-a", "viewer-any");
        assert!(!any_active_viewer(), "释放后应回到 false");
    }

    #[tokio::test]
    async fn stale_current_released_after_heartbeat_timeout() {
        let inst = "testinst-stale01";
        release(inst, "viewerStale1");
        bind(inst, "viewerStale1", "admin", "测试（web）", dummy_handle());
        assert!(has_viewer(inst));
        // 心跳保活
        heartbeat(inst, "viewerStale1");
        assert!(describe(inst).is_some(), "刚心跳过不应被清理");
        // 不再心跳：把 last_seen 拨回超时之前，模拟 webview 被杀
        {
            let mut r = reg().lock().unwrap();
            let now = now_ms();
            if let Some(c) = r.current.get_mut(inst) {
                c.last_seen_ms = now.saturating_sub(CURRENT_STALE_MS + 1000);
            }
        }
        assert!(describe(inst).is_none(), "心跳超时应被自动释放");
        assert!(!has_viewer(inst), "has_viewer 同步生效");
        // 被顶替的旧 viewer 不能靠心跳复活：heartbeat 对不匹配 id 静默忽略
        bind(inst, "viewerStale2", "admin", "测试（web）", dummy_handle());
        heartbeat(inst, "viewerStale1");
        assert_eq!(describe(inst).unwrap().id, "viewerStale2");
        release(inst, "viewerStale2");
    }

    #[tokio::test]
    async fn takeover_marks_superseded_and_returns_old() {
        let inst = "testinst0001";
        // 先清干净（其它测试可能污染全局，用唯一 inst id）
        release(inst, "viewerAAA");
        release(inst, "viewerBBB");
        let h1 = dummy_handle();
        // 首次绑定：无顶替
        assert!(bind(inst, "viewerAAA", "admin", "Chrome", h1.clone()).is_none());
        // 第二个 viewer 顶替第一个
        let h2 = dummy_handle();
        let old = bind(inst, "viewerBBB", "bob", "iPhone · Safari", h2.clone());
        assert!(old.is_some());
        let (old_id, _) = old.unwrap();
        assert_eq!(old_id, "viewerAAA");
        // 被顶替的 viewerAAA 重连应判定 superseded
        assert!(is_superseded(inst, "viewerAAA").is_some());
        assert!(is_superseded(inst, "viewerBBB").is_none());
        // 同 id 重连不产生接管
        assert!(bind(inst, "viewerBBB", "bob", "x", dummy_handle()).is_none());
        release(inst, "viewerBBB");
    }

    #[tokio::test]
    async fn release_only_when_current() {
        let inst = "testinst0002";
        release(inst, "v1");
        release(inst, "v2");
        bind(inst, "v1", "u", "x", dummy_handle());
        // 非当前 viewer 的 release 不动 current
        release(inst, "v2");
        assert!(is_superseded(inst, "v1").is_none());
        // v2 顶替 v1
        bind(inst, "v2", "u", "y", dummy_handle());
        // v1 的 release 不应移除当前 v2
        release(inst, "v1");
        assert!(is_superseded(inst, "v1").is_some());
        release(inst, "v2");
    }

    #[tokio::test]
    async fn describe_and_frozen_expose_viewer_info() {
        let inst = "testinst0003";
        release(inst, "vA");
        release(inst, "vB");
        assert!(describe(inst).is_none());
        assert!(frozen(inst).is_empty());
        // 首个 viewer：describe 应带 label/since
        bind(inst, "vA", "admin", "办公室 Chrome", dummy_handle());
        let d = describe(inst).expect("当前 viewer 应存在");
        assert_eq!(d.id, "vA");
        assert_eq!(d.username, "admin");
        assert_eq!(d.label, "办公室 Chrome");
        assert!(d.since_ms > 0);
        assert!(frozen(inst).is_empty(), "尚未发生顶替");
        // 第二个 viewer 顶替：describe 换人，frozen 记录被顶替者
        bind(inst, "vB", "bob", "手机 Safari", dummy_handle());
        let d2 = describe(inst).expect("顶替后仍有当前 viewer");
        assert_eq!(d2.id, "vB");
        assert_eq!(d2.label, "手机 Safari");
        let fz = frozen(inst);
        assert_eq!(fz.len(), 1);
        assert_eq!(fz[0].id, "vA");
        assert_eq!(fz[0].label, "手机 Safari", "frozen.label=顶替者");
        assert!(fz[0].since_ms > 0);
        // 释放后 describe 清空，frozen 仍保留（页面可能还开着）
        release(inst, "vB");
        assert!(describe(inst).is_none());
        assert_eq!(frozen(inst).len(), 1);
        // 冻结页主动离开：清掉自己作为旧窗口的记录，不再计入 frozen
        leave(inst, "vA");
        assert!(frozen(inst).is_empty());
    }

    #[tokio::test]
    async fn leave_clears_current_and_frozen() {
        let inst = "testinst0004";
        release(inst, "vLeaveA");
        release(inst, "vLeaveB");
        bind(inst, "vLeaveA", "admin", "Chrome", dummy_handle());
        bind(inst, "vLeaveB", "admin", "iPhone", dummy_handle());
        assert_eq!(describe(inst).map(|v| v.id), Some("vLeaveB".into()));
        assert_eq!(frozen(inst).len(), 1);
        // 当前页离开：current 清掉，自己的 frozen 记录清掉；被顶替的 vLeaveA 页面可能仍开着，其冻结记录保留（TTL 兜底）
        leave(inst, "vLeaveB");
        assert!(describe(inst).is_none());
        assert_eq!(frozen(inst).len(), 1, "被顶替的旧窗口记录保留，等待 TTL 或其主动离开");
        assert!(is_superseded(inst, "vLeaveA").is_some(), "旧页重连仍应被拒，防止反踢");
        assert!(is_superseded(inst, "vLeaveB").is_none(), "离开者的冻结记录已清");
        // 被顶替页也离开：冻结记录随之清掉
        leave(inst, "vLeaveA");
        assert!(frozen(inst).is_empty());
    }
}
