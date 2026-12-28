//! AT-SPI widget tree reader (S3 persistence): runs the read-only /zw/tree-probe.py probe in the
//! container via docker exec, emitting a compact JSON tree. On any failure (probe missing from older
//! images / a11y bus not up / timeout) it returns None, and the caller falls back to the screenshot +
//! VLM path, never blocking the main flow.
//!
//! Pure heuristics below operate on the flattened node list; they are direct ports of the Node
//! implementation (behavior-preserving migration P6b-3c-i).
use crate::apps::AppRecord;
use crate::docker_shared::exec_capture;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct AtspiNode {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub bounds: Option<[i64; 4]>,
    #[serde(default)]
    pub children: Vec<AtspiNode>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AtspiApp {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub windows: Vec<AtspiNode>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AtspiTree {
    pub ok: bool,
    pub apps: Vec<AtspiApp>,
}

/// AT-SPI traversal can be slow on low-end NAS boxes; a timeout means unavailable (leaving the exec
/// process in the container is harmless; the probe has its own time budget).
const TREE_TIMEOUT_MS: u64 = 20_000;

pub async fn read_window_tree(inst: &AppRecord) -> Option<AtspiTree> {
    let fut = exec_capture(&inst.container_name, &["python3", "/zw/tree-probe.py"], "abc");
    let raw = tokio::time::timeout(std::time::Duration::from_millis(TREE_TIMEOUT_MS), fut)
        .await
        .ok()?
        .ok()?;
    let parsed: AtspiTree = serde_json::from_str(raw.trim()).ok()?;
    if !parsed.ok {
        return None;
    }
    Some(parsed)
}

/// Depth-first flattening (pre-order): all heuristics below operate on a flat node list.
pub fn flatten_tree(apps: &[AtspiApp]) -> Vec<AtspiNode> {
    let mut out = Vec::new();
    fn visit(nodes: &[AtspiNode], out: &mut Vec<AtspiNode>) {
        for n in nodes {
            out.push(n.clone());
            if !n.children.is_empty() {
                visit(&n.children, out);
            }
        }
    }
    for app in apps {
        visit(&app.windows, &mut out);
    }
    out
}

fn has(states: &[String], s: &str) -> bool {
    states.iter().any(|x| x == s)
}

fn is_visible(n: &AtspiNode) -> bool {
    has(&n.states, "showing") && has(&n.states, "visible")
}

/// The app's own window frame (the app name), not the chat title. The WeChat Linux client exposes the
/// chat title via AT-SPI as a role=frame "sub-window" node, while the app's root frame is named
/// "WeChat" — the latter must be excluded, otherwise the app name gets mistaken for the chat title.
fn is_app_frame_name(name: &str) -> bool {
    matches!(name.trim().to_lowercase().as_str(), "微信" | "wechat" | "wechatappex" | "weixin" | "qq")
}

/// Self-account label: the logged-in-user indicator at the top-left of the WeChat window
/// ("当前登录用户 Sunny") pollutes every title heuristic; exclude it from every title candidate.
pub fn is_self_label(name: &str) -> bool {
    name.contains("当前登录用户")
}

/// Split a list-item name at preview/time separators ("pinned / Today / Yesterday" plus
/// multi-space-separated previews), returning the head (the chat name part).
fn list_item_head(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let n = chars.len();
    let mut cut: Option<usize> = None;
    let mut i = 0;
    while i < n {
        // " 已置顶" / " 今天" / " 昨天": space followed by the marker（先于空白吞并检查，
        // 否则单空格被 \s{2,} 分支消费后标记不再匹配）
        let rest: String = chars[i..].iter().collect::<String>();
        if [" 已置顶", " 今天", " 昨天"].iter().any(|m| rest.starts_with(m)) {
            cut = Some(i);
            break;
        }
        // \s{2,}: two or more consecutive whitespace
        if chars[i].is_whitespace() {
            let mut j = i;
            while j < n && chars[j].is_whitespace() {
                j += 1;
            }
            if j - i >= 2 {
                cut = Some(i);
                break;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    let head = match cut {
        Some(c) => chars[..c].iter().collect::<String>(),
        None => name.to_string(),
    };
    head.trim().to_string()
}

/// Chat title: the current chat name at the top of the WeChat main window. Tree candidates are
/// "selected list items / tabs / title-like widgets" plus the role=frame chat sub-window; take visible
/// ones whose bounds sit near the top (titles are at the window top); among several take the longest
/// name (a truncated title is more specific). If bounds are unavailable, don't lose information: take
/// the longest-named visible frame, else the longest candidate name.
pub fn chat_title_from_tree(tree: &AtspiTree) -> String {
    let nodes = nodes_for_chat_read(tree);
    let role_title_like = |role: &str| {
        ["heading", "page tab", "list item", "static", "label", "title", "frame"]
            .iter()
            .any(|k| role.contains(k))
    };
    let candidates: Vec<&AtspiNode> = nodes
        .iter()
        .filter(|n| {
            if n.name.chars().count() < 2 {
                return false;
            }
            // doc 预览帧的标题不是会话名（幻影误读源头，定案）
            if n.role == "frame" && crate::link_open::title_has_doc_ext(&n.name) {
                return false;
            }
            if is_app_frame_name(&n.name) {
                return false;
            }
            if is_self_label(&n.name) {
                return false;
            }
            if !is_visible(n) {
                return false;
            }
            has(&n.states, "selected") || role_title_like(&n.role)
        })
        .collect();
    if candidates.is_empty() {
        return String::new();
    }
    // (1) bounds available: only trust candidates within the top 120px of the screen and take the
    //     longest name; if none there, don't guess.
    let with_bounds: Vec<&&AtspiNode> = candidates.iter().filter(|n| n.bounds.is_some()).collect();
    if !with_bounds.is_empty() {
        let mut top: Vec<&&AtspiNode> =
            with_bounds.into_iter().filter(|n| n.bounds.unwrap()[1] < 120).collect();
        top.sort_by(|a, b| b.name.chars().count().cmp(&a.name.chars().count()));
        return top.first().map(|n| n.name.clone()).unwrap_or_default();
    }
    // (2) bounds entirely unavailable: don't lose information; take the longest-named visible frame
    //     (the WeChat chat sub-window), else the longest candidate name.
    let frames: Vec<&&AtspiNode> = candidates.iter().filter(|n| n.role == "frame").collect();
    let mut pool: Vec<&&AtspiNode> = if frames.is_empty() { candidates.iter().collect() } else { frames };
    pool.sort_by(|a, b| b.name.chars().count().cmp(&a.name.chars().count()));
    pool.first().map(|n| n.name.clone()).unwrap_or_default()
}

/// Input box state: find a text widget carrying the editable state, preferring the focused one;
/// an empty string means "no input box found". Either name/text may hold the draft (Qt decides which
/// one; check both). Returns (text, focused) or None.
pub fn input_box_from_tree(tree: &AtspiTree) -> Option<(String, bool)> {
    let nodes = flatten_tree(&tree.apps);
    let boxes: Vec<&AtspiNode> = nodes
        .iter()
        .filter(|n| has(&n.states, "editable") && matches!(n.role.as_str(), "text" | "entry" | "terminal"))
        .collect();
    if boxes.is_empty() {
        return None;
    }
    let focused = boxes.iter().find(|n| has(&n.states, "focused")).copied();
    let pick = focused.unwrap_or_else(|| *boxes.last().unwrap());
    let text = if !pick.name.is_empty() { pick.name.clone() } else { pick.text.clone() };
    Some((text, focused.is_some()))
}

/// S3 草稿闸门：区分 读不到输入框 / 未聚焦(树污染) / 空 / 有草稿。
/// 无 focused 节点时 input_box_from_tree 会退取最后一个编辑框并把 focused 标 false——
/// 线上实锤：导航标题「特朗普签行政令…」（恰 7 字）被当成 7 字草稿导致发送误中止。
/// 因此**未聚焦一律不作为草稿依据**（宁可漏检一次污染，不可误杀正常发送）。
#[derive(Debug, PartialEq)]
pub enum DraftGate {
    NoBox,
    NotFocused,
    Empty,
    Draft(String),
}

pub fn draft_gate_from_tree(tree: &AtspiTree) -> DraftGate {
    let Some((text, focused)) = input_box_from_tree(tree) else {
        return DraftGate::NoBox;
    };
    if !focused {
        return DraftGate::NotFocused;
    }
    let t = text.trim().to_string();
    if t.is_empty() {
        DraftGate::Empty
    } else {
        DraftGate::Draft(t)
    }
}

fn norm_ws(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Send confirmation: whether a message from us matching the sent body appears at the end of the
/// message list. Heuristic: the tree contains a visible node whose name/text matches a normalized
/// prefix of the body (>= 8 chars to count as solid).
pub fn message_on_screen_from_tree(tree: &AtspiTree, sent_text: &str) -> bool {
    let want = norm_ws(sent_text);
    if want.chars().count() < 8 {
        return false; // body too short; high misjudgment risk, skip tree confirmation
    }
    let prefix: String = want.chars().take(40).collect();
    let nodes = flatten_tree(&tree.apps);
    nodes.iter().any(|n| {
        if !has(&n.states, "showing") {
            return false;
        }
        let t = norm_ws(&format!("{}{}", n.name, n.text));
        t.contains(&prefix)
    })
}

// ---------- v0.5.15: AT-first reading layer ----------
// Observed WeChat widget tree structure (selkies logged into the main UI, 173 nodes):
//   label "<chat name>" (top title, possibly a single char like "Dad")
//   list "Messages" → list item "<message text>" (message bubbles of the current chat, chronological)
//   list "Chats" → list item "<chat name> <preview> <time>" (chat list)
//   text "<draft>" [focused] (input box)
// Message bubbles carry no "mine/theirs" role distinction in the AT tree; we pass the message text
// verbatim to the text model and let it pick the last incoming message.

#[derive(Debug, Clone, PartialEq)]
pub struct ChatFromTree {
    pub title: String,    // current chat name
    pub messages: Vec<String>, // recent message bubbles of the current chat (chronological)
    pub draft: String,    // input box draft
}

fn is_nav_label(name: &str) -> bool {
    matches!(
        name.trim(),
        "图片和视频" | "收藏" | "聊天" | "通讯录" | "公众号" | "朋友圈" | "文件传输助手" | "小程序" | "看一看" | "搜一搜"
    )
}

fn is_conv_list_name(name: &str) -> bool {
    name.contains("会话") || name.to_lowercase().contains("conversation")
}

fn is_msg_list_name(name: &str) -> bool {
    name.contains("消息") || name.to_lowercase().contains("message")
}

/// True when the node name looks like a timestamp/time marker (regex /^\d{1,2}:\d{2}|昨天|今天|星期/).
fn is_timestamp_text(s: &str) -> bool {
    if s.contains("昨天") || s.contains("今天") || s.contains("星期") {
        return true;
    }
    // ^\d{1,2}:\d{2}
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut digits = 0;
    while i < chars.len() && chars[i].is_ascii_digit() && digits < 2 {
        i += 1;
        digits += 1;
    }
    if digits == 0 || i >= chars.len() || chars[i] != ':' {
        return false;
    }
    i += 1;
    let mut d2 = 0;
    while i < chars.len() && chars[i].is_ascii_digit() && d2 < 2 {
        i += 1;
        d2 += 1;
    }
    d2 == 2
}

/// AT-first reading layer: extract current chat title / recent message bubbles / input draft from one
/// widget tree read. Returns None when neither title nor messages can be derived (caller falls back
/// to the screenshot + VLM path).
/// 文本是否文档类标题（含内嵌预览帧的完整文件名形态）。
fn is_doc_title_text(t: &str) -> bool {
    crate::link_open::title_has_doc_ext(t) || t.contains(".doc") || t.contains(".xls") || t.contains(".pdf")
}

pub fn read_chat_from_tree(tree: &AtspiTree) -> Option<ChatFromTree> {
    let nodes = nodes_for_chat_read(tree);

    // (1) Current chat title: prefer a visible label (observed label "<chat name>", e.g. "Dad"),
    //     excluding the fixed labels of the left nav bar (after a restart the AT tree exposed the nav
    //     label "Photos & Videos", which unconstrained selection mistook for the chat title), then
    //     fall back to the selected chat item / chatTitleFromTree.
    let mut title = String::new();
    if let Some(label) = nodes.iter().find(|n| {
        n.role == "label"
            && !n.name.is_empty()
            && is_visible(n)
            && !is_self_label(&n.name)
            && !is_app_frame_name(&n.name)
            && !is_nav_label(&n.name)
            // 多帧定案：doc 预览是并列顶层帧，其标题 label 不得冒充聊天标题
            && !is_doc_title_text(&n.name)
    }) {
        title = label.name.clone();
    }
    if title.is_empty() {
        if let Some(selected) = nodes
            .iter()
            .find(|n| has(&n.states, "selected") && !n.name.is_empty() && (n.role.contains("list item") || n.role.contains("page tab")))
        {
            title = list_item_head(&selected.name);
        }
    }
    if title.is_empty() {
        title = chat_title_from_tree(tree);
    }

    // (2) Message bubbles: find a role=list container whose name contains "Messages" and take the text
    //     of its list item children. Exclude the chat list (name contains "Chats") so chat previews
    //     aren't mistaken for messages.
    let mut messages: Vec<String> = Vec::new();
    let msg_lists: Vec<&AtspiNode> = nodes.iter().filter(|n| n.role == "list" && is_msg_list_name(&n.name)).collect();
    fn collect_items(n: &AtspiNode, out: &mut Vec<String>) {
        if n.role == "list item" && !n.name.is_empty() {
            out.push(n.name.trim().to_string());
        }
        for c in &n.children {
            collect_items(c, out);
        }
    }
    for ml in &msg_lists {
        for c in &ml.children {
            collect_items(c, &mut messages);
        }
    }
    // Fallback: in some builds the message list has no name; take list items outside the "Chats" list
    // that sit in the chat area (noisy with timestamps/calls, but better than nothing). If still
    // unavailable, return None and let the caller fall back to VLM.
    if messages.is_empty() {
        let conv_lists: Vec<&AtspiNode> = nodes.iter().filter(|n| n.role == "list" && is_conv_list_name(&n.name)).collect();
        let conv_items: std::collections::HashSet<String> = conv_lists
            .iter()
            .flat_map(|cl| cl.children.iter())
            .filter(|c| !c.name.is_empty())
            .map(|c| c.name.trim().to_string())
            .collect();
        let orphans: Vec<String> = nodes
            .iter()
            .filter(|n| {
                n.role == "list item"
                    && !n.name.is_empty()
                    && is_visible(n)
                    && !conv_items.contains(&n.name.trim().to_string())
                    && !is_timestamp_text(&n.name)
            })
            .map(|n| n.name.trim().to_string())
            .collect();
        let start = orphans.len().saturating_sub(20);
        messages = orphans[start..].to_vec();
    }
    if title.is_empty() && messages.is_empty() {
        return None;
    }

    // (3) Input box draft: prefer a focused text/entry, falling back to inputBoxFromTree.
    let mut draft = String::new();
    if let Some((text, _)) = input_box_from_tree(tree) {
        draft = text;
    } else if let Some(tb) = nodes
        .iter()
        .find(|n| (n.role.contains("text") || n.role.contains("entry")) && has(&n.states, "focused") && is_visible(n))
    {
        draft = if !tb.name.is_empty() { tb.name.clone() } else { tb.text.clone() };
    }
    let mlen = messages.len();
    Some(ChatFromTree { title, messages: messages[mlen.saturating_sub(30)..].to_vec(), draft })
}

// —— v0.5.17: modal confirmation dialog detection / chat-list AT locating / click safety guard ——

/// Absolute screen coordinates (root coordinate system, same as xdotool mousemove).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreePoint {
    pub x: i64,
    pub y: i64,
}

fn norm_for_match(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '…' && !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Decorative-symbol fallback normalization: decorative symbols in chat names (crowns/emoji) often
/// differ between the hand-typed task name and the actual nickname, so char-level comparison always
/// fails and locating/verification breaks entirely. Strip all non-letter characters (keeping
/// letters/digits across languages) before comparing, only as a fallback after the primary match.
fn strip_decorations(s: &str) -> String {
    norm_for_match(s).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Name comparison with symbol fallback: char-level match first; on failure, strip decorative symbols
/// and compare again (bidirectional containment, both >= 2 chars to avoid false hits).
pub fn name_match_with_fallback(a: &str, b: &str) -> bool {
    let x = norm_for_match(a);
    let y = norm_for_match(b);
    if x.is_empty() || y.is_empty() {
        return false;
    }
    if x == y || x.contains(&y) || y.contains(&x) {
        return true;
    }
    let xs = strip_decorations(a);
    let ys = strip_decorations(b);
    if xs.chars().count() >= 2 && ys.chars().count() >= 2 {
        return xs.contains(&ys) || ys.contains(&xs);
    }
    false
}

/// Detects modal confirmation dialogs left on screen. Clicking ✕ in the WeChat main window pops up
/// "After logging out you won't receive new messages, confirm logout?" — this dialog covers the main
/// window and blocks sending. Match only known confirmation dialog texts, and only visible nodes
/// count (hidden leftovers don't), so normal windows aren't misjudged.
pub fn blocking_dialog_from_tree(tree: &AtspiTree) -> Option<String> {
    let nodes = flatten_tree(&tree.apps);
    let hit = nodes.iter().find(|n| {
        is_visible(n) && (n.name.contains("退出登录后将无法收到新消息") || n.name.contains("确定退出登录"))
    })?;
    Some(hit.name.trim().to_string())
}

/// WeChat locked state ("Linux WeChat is locked / unlock to continue"). While locked the main UI is
/// unusable and any automated click is unsafe. Only visible nodes count: after unlocking, the overlay
/// window often lingers hidden in the tree; without filtering this falsely reports locked.
pub fn wechat_locked_from_tree(tree: &AtspiTree) -> bool {
    let nodes = flatten_tree(&tree.apps);
    nodes.iter().any(|n| is_visible(n) && (n.name.contains("已被锁定") || n.name.contains("解锁以继续使用")))
}

/// Center of the "Cancel" button on a known modal confirmation dialog (observed: Esc can't close
/// these dialogs; clicking "Cancel" works and is safe: cancel = stay logged in). Returns only when
/// the dialog text matches a known signature and a visible button named exactly "Cancel" exists,
/// otherwise returns None so the caller abandons self-healing and aborts cleanly.
pub fn dialog_cancel_point_from_tree(tree: &AtspiTree) -> Option<TreePoint> {
    let nodes = flatten_tree(&tree.apps);
    let has_dialog = nodes
        .iter()
        .any(|n| n.name.contains("退出登录后将无法收到新消息") || n.name.contains("确定退出登录"));
    if !has_dialog {
        return None;
    }
    // WeChat's modal confirmation dialog buttons are standalone frame windows in the tree — relax the
    // role to button/window classes, requiring the name exactly "Cancel" plus visible with coordinates.
    let cancel = nodes.iter().find(|n| {
        n.name.trim() == "取消"
            && has(&n.states, "showing")
            && n.bounds.is_some()
            && matches!(n.role.as_str(), "push button" | "frame" | "window" | "dialog")
    })?;
    let [x, y, w, h] = cancel.bounds?;
    if w < 8 || h < 8 {
        return None;
    }
    Some(TreePoint { x: x + w / 2, y: y + h / 2 })
}

/// Locates a clickable position for the target chat in the widget tree: prefer list items under the
/// chat list (list "Chats"), falling back to any visible, name-matching list item (search
/// suggestions etc.). Never match message bubbles (inside list "Messages").
pub fn session_point_from_tree(tree: &AtspiTree, target: &str) -> Option<TreePoint> {
    if norm_for_match(target).is_empty() {
        return None;
    }
    let item_matches = |n: &AtspiNode| {
        let head = list_item_head(&n.name);
        if head.is_empty() {
            return false;
        }
        if name_match_with_fallback(&head, target) {
            return true;
        }
        // 补强：行首含目标全名（后接时间戳/摘要）且**全列表唯一**才接受——
        // 唯一性护栏杜绝"含目标串的他群行"误点。
        let core = strip_decorations(target);
        !core.is_empty() && strip_decorations(&head).contains(core.as_str())
    };
    let strict_matches = |n: &AtspiNode| {
        let head = list_item_head(&n.name);
        !head.is_empty() && name_match_with_fallback(&head, target)
    };
    let mut acc = Vec::<(TreePoint, bool)>::new(); // (点, 是否严格名匹配)
    fn visit(
        nodes: &[AtspiNode],
        in_msg_list: bool,
        item_matches: &dyn Fn(&AtspiNode) -> bool,
        strict_matches: &dyn Fn(&AtspiNode) -> bool,
        acc: &mut Vec<(TreePoint, bool)>,
    ) {
        for n in nodes {
            let is_msg = in_msg_list || (n.role == "list" && is_msg_list_name(&n.name));
            if n.role == "list item" && !in_msg_list && !is_msg && has(&n.states, "showing") {
                if let Some([x, y, w, h]) = n.bounds {
                    if w >= 8 && h >= 8 && item_matches(n) {
                        acc.push((TreePoint { x: x + w / 2, y: y + h / 2 }, strict_matches(n)));
                    }
                }
            }
            if !n.children.is_empty() {
                visit(&n.children, is_msg, item_matches, strict_matches, acc);
            }
        }
    }
    for app in &tree.apps {
        visit(&app.windows, false, &item_matches, &strict_matches, &mut acc);
    }
    let strict: Vec<TreePoint> = acc.iter().filter(|(_, st)| *st).map(|(p, _)| *p).collect();
    if !strict.is_empty() {
        return strict.into_iter().next();
    }
    // 仅包含命中：唯一才接受（多行含目标串 → 保守放弃，回退调用方兜底源）
    let loose: Vec<TreePoint> = acc.into_iter().map(|(p, _)| p).collect();
    if loose.len() == 1 {
        loose.into_iter().next()
    } else {
        None
    }
}

/// 搜索结果面板候选扫描（定案）：收集所有可见 list item 中与 target
/// 按"全等（码点级）/规范化全等/包含"三级命中的项。返回 (候选列表)。
/// 调用层据此做 fail-closed：唯一命中才点，多候选歧义中止并带诊断。
#[derive(Clone, Debug)]
pub struct SearchHit {
    pub name: String,
    pub point: TreePoint,
    pub exact: bool,
    /// 最近一层 list 容器的名称（如「群聊」「联系人」「搜索结果」），用于区分会话分区与底部联想区。
    pub section: String,
}

/// 会话分区可信度：0=明确会话分区（群聊/联系人/聊天/会话）；1=泛容器（搜索结果/无名）；2=其他。
pub fn search_section_rank(section: &str) -> u8 {
    let s = section.trim();
    if s.is_empty() || s == "搜索结果" { return 1; }
    if ["聊天", "联系人", "群聊", "会话"].iter().any(|k| s.contains(k)) && !is_non_chat_section_name(s) {
        return 0;
    }
    2
}

/// 主窗口外接矩形（取最大 showing 窗口），供点击护栏与搜索底部联想区判定共用。
pub fn main_window_bounds(tree: &AtspiTree) -> Option<[i64; 4]> {
    let mut win: Option<[i64; 4]> = None;
    for app in &tree.apps {
        for w in &app.windows {
            let Some(b) = w.bounds else { continue };
            if !has(&w.states, "showing") { continue; }
            let better = match win {
                None => true,
                Some(cur) => b[2] * b[3] > cur[2] * cur[3],
            };
            if better { win = Some(b); }
        }
    }
    win
}

/// 搜索浮层底部联想区起始 y（窗口高度的 72% 以下为「搜索网络结果」/收藏等非会话区）。
/// 12-23 命中 (233,919)、12-28 命中 (233,939) 均落在此带，点开后是搜索页而非会话。
pub fn search_trusted_bottom_y(tree: &AtspiTree) -> Option<i64> {
    let [_x, y, _w, h] = main_window_bounds(tree)?;
    if h <= 0 { return None; }
    Some(y + (h as f64 * 0.72).round() as i64)
}

/// NFKC-lite 规范化：剥变体选择符、全角拉丁/空格折叠、去省略号与空白、小写。
pub fn fold_ascii(s: &str) -> String {
    s.chars()
        .filter(|c| !('\u{FE00}'..='\u{FE0F}').contains(c) && !('\u{E0100}'..='\u{E01EF}').contains(c))
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            other => other,
        })
        .collect::<String>()
        .chars()
        .filter(|c| *c != '…' && !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 搜索结果浮层里非会话分区的名称特征（「搜索网络结果」含公众号文章/视频号/资讯联想项）。
/// 这些分区的 list item 与会话项同 role，仅凭行名匹配会误点进资讯搜索页。
fn is_non_chat_section_name(name: &str) -> bool {
    let l = name.to_lowercase();
    ["搜索网络结果", "搜索网络", "网络结果", "搜一搜", "资讯", "公众号", "文章", "视频号", "朋友圈", "收藏"]
        .iter()
        .any(|k| l.contains(k))
}

/// 显式会话分区（聊天/联系人/群聊/搜索结果容器）可覆盖从外层继承的非会话标记。
fn is_chat_section_name(name: &str) -> bool {
    ["聊天", "联系人", "群聊", "会话", "搜索结果"]
        .iter()
        .any(|k| name.contains(k))
}

/// 文章/资讯型列表行特征（标题带书名号、链接或公众号/视频号字样）。
fn looks_like_article_row(name: &str) -> bool {
    let l = name.to_lowercase();
    name.contains('《')
        || name.contains('》')
        || l.contains("http://")
        || l.contains("https://")
        || ["篇文章", "公众号", "视频号", "搜一搜", "资讯"].iter().any(|k| l.contains(k))
}

pub fn search_candidates_from_tree(tree: &AtspiTree, target: &str) -> Vec<SearchHit> {
    let core = strip_decorations(target);
    if core.is_empty() {
        return Vec::new();
    }
    let fold_t = fold_ascii(target);
    let mut out = Vec::new();
    fn visit(nodes: &[AtspiNode], in_msg: bool, in_non_chat: bool, section: &str, target: &str, core: &str, fold_t: &str, hits: &mut Vec<SearchHit>) {
        for n in nodes {
            let is_msg = in_msg || (n.role == "list" && is_msg_list_name(&n.name));
            // 分区判定：非会话分区的整个子树都不产出候选；显式会话分区可重置继承标记
            let child_non_chat = if is_chat_section_name(&n.name) && !is_non_chat_section_name(&n.name) {
                false
            } else {
                in_non_chat || (n.role != "list item" && is_non_chat_section_name(&n.name))
            };
            let child_section = if n.role == "list" { n.name.as_str() } else { section };
            if n.role == "list item" && !is_msg && !in_non_chat && has(&n.states, "showing") {
                if let Some([x, y, w, hgt]) = n.bounds {
                    if w >= 8 && hgt >= 8 && !looks_like_article_row(&n.name) {
                        let head = list_item_head(&n.name);
                        if !head.is_empty() {
                            let fold_h = fold_ascii(&head);
                            let exact_cp = head == target || (!fold_h.is_empty() && fold_h == fold_t);
                            let fuzzy = name_match_with_fallback(&head, target)
                                || {
                                    let hs = strip_decorations(&head);
                                    hs.chars().count() >= 2 && core.chars().count() >= 2 && (hs.contains(core) || core.contains(hs.as_str()))
                                };
                            if exact_cp || fuzzy {
                                hits.push(SearchHit { name: head, point: TreePoint { x: x + w / 2, y: y + hgt / 2 }, exact: exact_cp, section: section.to_string() });
                            }
                        }
                    }
                }
            }
            if !n.children.is_empty() {
                visit(&n.children, is_msg, child_non_chat, child_section, target, core, fold_t, hits);
            }
        }
    }
    for app in &tree.apps {
        visit(&app.windows, false, false, "", target, core.as_str(), &fold_t, &mut out);
    }
    out
}

/// 诊断用：可见列表行的名字（带截断），供失败日志列"实读候选"。
pub fn flatten_tree_items_for_diag(tree: &AtspiTree) -> Vec<String> {
    let mut out = Vec::new();
    fn visit(nodes: &[AtspiNode], out: &mut Vec<String>) {
        for n in nodes {
            if n.role == "list item" && has(&n.states, "showing") {
                let head = list_item_head(&n.name);
                if !head.is_empty() && out.len() < 12 {
                    out.push(format!("「{}」[{}]", if head.chars().count() > 12 { head.chars().take(12).collect::<String>() + "…" } else { head.clone() }, cp_diagnostic(&head)));
                }
            }
            visit(&n.children, out);
        }
    }
    for app in &tree.apps {
        visit(&app.windows, &mut out);
    }
    out
}

/// 候选名 → 带码点标注的诊断串（非 ASCII 打 U+XXXX），供失败取证日志。
pub fn cp_diagnostic(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii() { c.to_string() } else { format!("U+{:X}", c as u32) })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Visible list item in the chat list whose vertical position covers y (used by the v0.5.18
/// "● new message" locator). The unread-dot probe only knows pixel coordinates; the widget tree maps
/// them back to the chat list item, so we can both report the chat name and use the item's center as
/// a more reliable click point. Matches only within list "Chats" (never treats message bubbles as
/// chats); returns the first hit.
pub fn session_item_at_y(tree: &AtspiTree, y: i64) -> Option<(String, TreePoint)> {
    let mut hits: Vec<(String, TreePoint)> = Vec::new();
    fn visit(
        nodes: &[AtspiNode],
        in_msg_list: bool,
        in_conv_list: bool,
        y: i64,
        hits: &mut Vec<(String, TreePoint)>,
    ) {
        for n in nodes {
            let is_conv = in_conv_list || (n.role == "list" && is_conv_list_name(&n.name));
            let is_msg = in_msg_list || (n.role == "list" && is_msg_list_name(&n.name));
            if n.role == "list item" && !in_msg_list && !is_msg && is_conv && has(&n.states, "showing") {
                if let Some([x, ry, w, h]) = n.bounds {
                    if w >= 8 && h >= 8 && y >= ry && y <= ry + h {
                        hits.push((list_item_head(&n.name), TreePoint { x: x + w / 2, y: ry + h / 2 }));
                    }
                }
            }
            if !n.children.is_empty() {
                visit(&n.children, is_msg, is_conv, y, hits);
            }
        }
    }
    for app in &tree.apps {
        visit(&app.windows, false, false, y, &mut hits);
    }
    hits.into_iter().next()
}

/// In this WeChat build (4.x Linux), pressing Escape while a chat is open pops up "After logging out
/// you won't receive new messages, confirm logout?" directly. Only the search overlay's input box
/// (the focused editable at the window's top-left) may and can safely be closed with Esc; use this
/// to tell whether focus currently sits on the search box.
pub fn search_box_focused_from_tree(tree: &AtspiTree) -> bool {
    let nodes = flatten_tree(&tree.apps);
    nodes.iter().any(|n| {
        has(&n.states, "focused")
            && (n.role == "text" || n.role == "entry")
            && n.bounds
                .map(|b| b[0] < 300 && b[1] < 100)
                .unwrap_or(false)
    })
}

/// Click safety guard: blocks clicks that would land on the WeChat main window title bar (the strip
/// holding ✕/minimize/close at top right, ~44px tall) or outside the window rectangle. VLM fallback
/// locating once aimed a click at ✕, triggering the logout dialog — better to cancel than to click.
/// Lets clicks through when window geometry can't be read from the tree (preserves old behavior).
pub fn is_safe_click_point(point: TreePoint, tree: Option<&AtspiTree>) -> bool {
    let Some(tree) = tree else { return true };
    let Some([x, y, w, h]) = main_window_bounds(tree) else { return true };
    if point.x < x || point.x > x + w || point.y < y || point.y > y + h {
        return false;
    }
    point.y > y + 44
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, name: &str) -> AtspiNode {
        node_full(role, name, &["visible", "showing"], None)
    }
    fn node_b(role: &str, name: &str, bounds: [i64; 4]) -> AtspiNode {
        node_full(role, name, &["visible", "showing"], Some(bounds))
    }
    fn node_full(role: &str, name: &str, states: &[&str], bounds: Option<[i64; 4]>) -> AtspiNode {
        AtspiNode {
            role: role.into(),
            name: name.into(),
            text: String::new(),
            states: states.iter().map(|s| s.to_string()).collect(),
            bounds,
            children: Vec::new(),
        }
    }
    fn tree(windows: Vec<AtspiNode>) -> AtspiTree {
        AtspiTree { ok: true, apps: vec![AtspiApp { name: "微信".into(), windows }] }
    }

    // —— flattenTree ——
    #[test]
    fn flatten_dfs_keeps_all_nodes() {
        let t = tree(vec![node_b("frame", "微信", [0, 0, 800, 600])]);
        assert_eq!(flatten_tree(&t.apps).len(), 1);
        let mut nested = node("frame", "");
        nested.children.push(node("text", "hi"));
        assert_eq!(flatten_tree(&tree(vec![nested]).apps).len(), 2);
    }

    // —— chatTitleFromTree ——
    #[test]
    fn chat_title_takes_top_selected() {
        let t = tree(vec![
            node("page tab list", ""),
            node_b("page tab", "文件传输助手", [300, 8, 200, 28]),
            node_b("list item", "别的会话", [10, 300, 180, 40]),
        ]);
        assert_eq!(chat_title_from_tree(&t), "文件传输助手");
    }

    #[test]
    fn chat_title_longest_when_tied_at_top() {
        let t = tree(vec![
            node_b("heading", "小宝贝", [300, 8, 200, 28]),
            node_b("static", "小宝贝♚（备注名很长的那位）", [300, 8, 200, 28]),
        ]);
        assert_eq!(chat_title_from_tree(&t), "小宝贝♚（备注名很长的那位）");
    }

    #[test]
    fn chat_title_no_top_candidate_returns_empty() {
        let t = tree(vec![node_b("list item", "中部的会话", [10, 300, 180, 40])]);
        assert_eq!(chat_title_from_tree(&t), "");
    }

    #[test]
    fn chat_title_real_tree_excludes_app_root_frame() {
        let t = tree(vec![
            node_b("frame", "微信", [0, 0, 588, 1026]),
            node_b("frame", "文件传输助手", [0, 0, 588, 1026]),
        ]);
        assert_eq!(chat_title_from_tree(&t), "文件传输助手");
    }

    #[test]
    fn chat_title_no_bounds_falls_back_to_frames() {
        let t = tree(vec![node("frame", "微信"), node("frame", "小宝贝")]);
        assert_eq!(chat_title_from_tree(&t), "小宝贝");
    }

    #[test]
    fn chat_title_only_app_frame_returns_empty() {
        let t = tree(vec![node_b("frame", "微信", [0, 0, 588, 1026])]);
        assert_eq!(chat_title_from_tree(&t), "");
    }

    #[test]
    fn chat_title_excludes_self_label() {
        let t = tree(vec![
            node_b("label", "当前登录用户 Sunny", [8, 8, 180, 28]),
            node_b("label", "王宇涵", [300, 40, 120, 30]),
        ]);
        assert_eq!(chat_title_from_tree(&t), "王宇涵");
        let t2 = tree(vec![node_b("label", "当前登录用户 Sunny", [8, 8, 180, 28])]);
        assert_eq!(chat_title_from_tree(&t2), "");
    }

    // —— readChatFromTree ——
    #[test]
    fn read_chat_skips_self_label() {
        let mut frame = node_b("frame", "微信", [0, 0, 900, 600]);
        frame.children.push(node_b("label", "当前登录用户 Sunny", [8, 8, 180, 28]));
        frame.children.push(node_b("label", "王宇涵", [300, 40, 120, 30]));
        assert_eq!(read_chat_from_tree(&tree(vec![frame])).unwrap().title, "王宇涵");
    }

    #[test]
    fn read_chat_extracts_full_structure() {
        let mut frame = node_b("frame", "微信", [0, 0, 900, 600]);
        let mut nav = node("tool bar", "导航");
        nav.children.push(node("push button", "微信"));
        frame.children.push(nav);
        frame.children.push(node("label", "爸"));
        let mut msgs = node("list", "消息");
        msgs.children.push(node("list item", "爸 今天晚上小项不跳舞"));
        msgs.children.push(node("list item", "我们一起回去"));
        msgs.children.push(node("list item", "好的"));
        frame.children.push(msgs);
        frame.children.push(node_full("text", "爸", &["visible", "showing", "editable", "focused"], None));
        let mut convs = node("list", "会话");
        convs.children.push(node("list item", "幸福一家人 已置顶 爸: 好 19:48"));
        frame.children.push(convs);

        let r = read_chat_from_tree(&tree(vec![frame])).unwrap();
        assert_eq!(r.title, "爸");
        assert_eq!(r.messages, vec!["爸 今天晚上小项不跳舞", "我们一起回去", "好的"]);
        assert_eq!(r.draft, "爸");
    }

    #[test]
    fn read_chat_single_char_title() {
        let mut frame = node("frame", "微信");
        frame.children.push(node("label", "爸"));
        assert_eq!(read_chat_from_tree(&tree(vec![frame])).unwrap().title, "爸");
    }

    #[test]
    fn read_chat_empty_tree_returns_none() {
        let t = tree(vec![node("frame", "微信")]);
        assert!(read_chat_from_tree(&t).is_none());
    }

    // —— inputBoxFromTree ——
    #[test]
    fn input_box_prefers_focused() {
        let t = tree(vec![
            node_b("text", "搜索", [10, 10, 150, 24]),
            node_full("text", "残留草稿", &["visible", "showing", "editable", "focused"], Some([300, 500, 500, 60])),
        ]);
        assert_eq!(input_box_from_tree(&t), Some(("残留草稿".into(), true)));
    }

    #[test]
    fn input_box_empty_text() {
        let t = tree(vec![node_full(
            "text",
            "",
            &["visible", "showing", "editable", "focused"],
            Some([300, 500, 500, 60]),
        )]);
        assert_eq!(input_box_from_tree(&t), Some((String::new(), true)));
    }

    #[test]
    fn input_box_none_without_editable() {
        let t = tree(vec![node("push button", "发送")]);
        assert_eq!(input_box_from_tree(&t), None);
    }

    // —— messageOnScreenFromTree ——
    #[test]
    fn message_on_screen_confirms_visible_match() {
        let t = tree(vec![node_b("list item", "今天天气晴朗，适合出门散步，注意防晒。", [300, 520, 400, 40])]);
        assert!(message_on_screen_from_tree(&t, "今天天气晴朗，适合出门散步，注意防晒。"));
    }

    #[test]
    fn message_on_screen_short_body_skipped() {
        let t = tree(vec![node("list item", "好的")]);
        assert!(!message_on_screen_from_tree(&t, "好的"));
    }

    #[test]
    fn message_on_screen_ignores_hidden_nodes() {
        let t = tree(vec![node_full(
            "list item",
            "今天天气晴朗，适合出门散步，注意防晒。",
            &["visible"],
            Some([300, 520, 400, 40]),
        )]);
        assert!(!message_on_screen_from_tree(&t, "今天天气晴朗，适合出门散步，注意防晒。"));
    }

    // —— blockingDialog / wechatLocked ——
    fn mk_tree(names: &[&str]) -> AtspiTree {
        tree(names.iter().map(|n| node("frame", n)).collect())
    }

    #[test]
    fn blocking_dialog_detected_when_visible() {
        let t = mk_tree(&["退出登录后将无法收到新消息，确定退出登录?"]);
        assert!(blocking_dialog_from_tree(&t).unwrap().contains("退出登录"));
        assert!(blocking_dialog_from_tree(&mk_tree(&["微信"])).is_none());
    }

    #[test]
    fn blocking_dialog_hidden_remnant_not_blocking() {
        let t = tree(vec![node_full(
            "frame",
            "退出登录后将无法收到新消息，确定退出登录?",
            &["enabled", "sensitive"],
            None,
        )]);
        assert!(blocking_dialog_from_tree(&t).is_none());
    }

    #[test]
    fn locked_state_detection() {
        let locked = mk_tree(&["微信", "Linux 微信已被锁定", "解锁以继续使用"]);
        assert!(wechat_locked_from_tree(&locked));
        assert!(!wechat_locked_from_tree(&mk_tree(&["微信"])));
        // v0.5.18: after unlocking, the overlay window remains hidden (no showing/visible)
        let hidden = tree(vec![
            node("frame", "微信"),
            node_full("label", "Linux 微信已被锁定", &["enabled", "sensitive"], None),
            node_full("push button", "解锁以继续使用", &["enabled", "sensitive"], None),
        ]);
        assert!(!wechat_locked_from_tree(&hidden));
    }

    // —— dialogCancelPointFromTree ——
    #[test]
    fn dialog_cancel_point_found() {
        let t = tree(vec![
            node("frame", "退出登录后将无法收到新消息，确定退出登录?"),
            node_b("push button", "确定", [712, 438, 112, 30]),
            node_b("push button", "取消", [832, 438, 112, 30]),
        ]);
        assert_eq!(dialog_cancel_point_from_tree(&t), Some(TreePoint { x: 888, y: 453 }));
    }

    #[test]
    fn dialog_cancel_point_aborts_without_match() {
        let no_dialog = tree(vec![node_b("push button", "取消", [0, 0, 50, 30])]);
        assert_eq!(dialog_cancel_point_from_tree(&no_dialog), None);
        let no_button = tree(vec![node("frame", "退出登录后将无法收到新消息，确定退出登录?")]);
        assert_eq!(dialog_cancel_point_from_tree(&no_button), None);
    }

    // —— sessionPointFromTree ——
    fn item(name: &str, bounds: [i64; 4]) -> AtspiNode {
        node_b("list item", name, bounds)
    }

    #[test]
    fn session_point_prefers_conv_list() {
        let mut frame = node("frame", "微信");
        let mut convs = node("list", "会话");
        convs.children.push(item("幸福一家人 已置顶 爸: 好", [0, 100, 320, 38]));
        convs.children.push(item("小宝贝♚ 收到1条", [0, 150, 320, 38]));
        frame.children.push(convs);
        let p = session_point_from_tree(&tree(vec![frame]), "小宝贝");
        assert_eq!(p, Some(TreePoint { x: 160, y: 169 }));
    }

    #[test]
    fn session_point_never_matches_message_bubbles() {
        let mut frame = node("frame", "微信");
        let mut msgs = node("list", "消息");
        msgs.children.push(item("小宝贝发的消息内容", [0, 300, 500, 40]));
        let mut convs = node("list", "会话");
        convs.children.push(item("幸福一家人", [0, 100, 320, 38]));
        frame.children.push(msgs);
        frame.children.push(convs);
        assert_eq!(session_point_from_tree(&tree(vec![frame]), "小宝贝"), None);
    }

    #[test]
    fn session_point_target_missing_returns_none() {
        let mut frame = node("frame", "微信");
        let mut convs = node("list", "会话");
        convs.children.push(item("幸福一家人", [0, 100, 320, 38]));
        frame.children.push(convs);
        assert_eq!(session_point_from_tree(&tree(vec![frame]), "小宝贝"), None);
    }

    // —— sessionItemAtY ——
    #[test]
    fn session_item_at_y_maps_pixel_row() {
        let mut frame = node("frame", "微信");
        let mut convs = node("list", "会话");
        convs.children.push(item("小宝贝♚ 收到1条", [56, 100, 224, 38]));
        convs.children.push(item("爸 [语音]", [56, 150, 224, 38]));
        frame.children.push(convs);
        let t = tree(vec![frame]);
        assert_eq!(
            session_item_at_y(&t, 118),
            Some(("小宝贝♚ 收到1条".into(), TreePoint { x: 168, y: 119 }))
        );
        assert_eq!(session_item_at_y(&t, 170).unwrap().0, "爸 [语音]");
    }

    #[test]
    fn session_item_at_y_gap_and_outside() {
        let mut frame = node("frame", "微信");
        let mut convs = node("list", "会话");
        convs.children.push(item("幸福一家人", [56, 100, 224, 38]));
        frame.children.push(convs);
        let t = tree(vec![frame]);
        assert!(session_item_at_y(&t, 145).is_none());
        assert!(session_item_at_y(&t, 400).is_none());
    }

    #[test]
    fn session_item_at_y_ignores_msg_list_and_hidden() {
        let mut frame = node("frame", "微信");
        let mut msgs = node("list", "消息");
        msgs.children.push(item("这是消息气泡不是会话", [300, 100, 500, 40]));
        frame.children.push(msgs);
        assert!(session_item_at_y(&tree(vec![frame]), 118).is_none());

        let mut frame2 = node("frame", "微信");
        let mut convs = node("list", "会话");
        convs.children.push(node_full("list item", "小宝贝", &["enabled", "sensitive"], Some([56, 100, 224, 38])));
        frame2.children.push(convs);
        assert!(session_item_at_y(&tree(vec![frame2]), 118).is_none());
    }

    // —— isSafeClickPoint ——
    #[test]
    fn safe_click_guard() {
        let tree_with_win = tree(vec![node_b("frame", "微信", [0, 0, 1656, 834])]);
        let p = |x: i64, y: i64| TreePoint { x, y };
        assert!(is_safe_click_point(p(160, 169), Some(&tree_with_win)));
        // Title bar (close button area) blocked
        assert!(!is_safe_click_point(p(1633, 17), Some(&tree_with_win)));
        assert!(!is_safe_click_point(p(1633, 44), Some(&tree_with_win)));
        assert!(is_safe_click_point(p(1633, 45), Some(&tree_with_win)));
        // Outside the window rect blocked
        assert!(!is_safe_click_point(p(1700, 400), Some(&tree_with_win)));
        assert!(!is_safe_click_point(p(-5, 400), Some(&tree_with_win)));
        // Tree unavailable → let through (chat verification is the final net)
        assert!(is_safe_click_point(p(1633, 17), None));
    }

    // —— nameMatchWithFallback ——
    #[test]
    fn name_match_fallback_chain() {
        assert!(name_match_with_fallback("小宝贝", "小宝贝…"));
        assert!(name_match_with_fallback("Sweetie♚", "Sweetie♛"));
        assert!(!name_match_with_fallback("小宝", "小贝"));
        // single-char after stripping decorations → refuse fallback
        assert!(!name_match_with_fallback("a♛", "a♚♛"));
    }

    // —— list_item_head ——
    #[test]
    fn list_item_head_splits_previews() {
        assert_eq!(list_item_head("幸福一家人 已置顶 爸: 好"), "幸福一家人");
        assert_eq!(list_item_head("爸 今天晚上小项不跳舞"), "爸");
        assert_eq!(list_item_head("小宝贝"), "小宝贝");
    }

    // —— S3 草稿闸门（树污染误判回归）——
    fn tree_json(nodes: &str) -> AtspiTree {
        serde_json::from_str(&format!(
            r#"{{"ok":true,"apps":[{{"name":"wechat","windows":[{{"role":"frame","name":"微信","children":[{nodes}]}}]}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn draft_gate_unfocused_text_node_is_not_draft() {
        // 线上实锤场景：无 focused 态的编辑节点（导航标题污染）→ NotFocused，绝不据此中止
        let t = tree_json(
            r#"{"role":"text","name":"","text":"","states":["editable","showing"]},{"role":"text","name":"特朗普签行政令延长难民","text":"","states":["editable","showing"]}"#,
        );
        assert_eq!(draft_gate_from_tree(&t), DraftGate::NotFocused);
    }

    #[test]
    fn draft_gate_focused_nonempty_is_draft() {
        let t = tree_json(r#"{"role":"text","name":"","text":"明天三点开会","states":["editable","focusable","focused"]}"#);
        assert_eq!(draft_gate_from_tree(&t), DraftGate::Draft("明天三点开会".into()));
    }

    #[test]
    fn draft_gate_focused_empty_passes() {
        let t = tree_json(r#"{"role":"text","name":"","text":"   ","states":["editable","focused"]}"#);
        assert_eq!(draft_gate_from_tree(&t), DraftGate::Empty);
    }

    #[test]
    fn draft_gate_no_input_box_passes() {
        let t = tree_json(r#"{"role":"label","name":"聊天记录","text":"","states":["showing"]}"#);
        assert_eq!(draft_gate_from_tree(&t), DraftGate::NoBox);
    }
    #[test]
    fn name_match_symbol_tail_variants() {
        assert!(name_match_with_fallback("小宝贝♚", "小宝贝👑"));
        assert!(name_match_with_fallback("小宝贝👑", "小宝贝"));
        assert!(name_match_with_fallback("测试群(12)", "测试群"));
        assert!(!name_match_with_fallback("泛东亚地区无敌群", "才服务部培养群"));
    }

    fn s_item(name: &str, bounds: [i64; 4]) -> AtspiNode {
        AtspiNode { role: "list item".into(), name: name.into(), text: String::new(), states: vec!["showing".into(), "visible".into()], bounds: Some(bounds), children: vec![] }
    }
    fn s_tree(items: Vec<AtspiNode>) -> AtspiTree {
        let list = AtspiNode { role: "list".into(), name: "搜索结果".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([60, 90, 340, 500]), children: items };
        let win = AtspiNode { role: "frame".into(), name: "微信".into(), text: String::new(), states: vec!["showing".into(), "visible".into()], bounds: Some([0, 0, 1280, 720]), children: vec![list] };
        AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![win] }] }
    }

    #[test]
    fn search_hits_chess_variant_and_vs() {
        // ♚ 期望、行名带变体选择符 U+FE0E → 规范化全等 exact
        let t = s_tree(vec![s_item("小宝贝\u{FE0E}♚ 09:15", [73, 104, 320, 40])]);
        let hits = search_candidates_from_tree(&t, "小宝贝♚");
        // 行名尾带时间戳使规范化全等不成立，但唯一候选 + 尾符/VS 容忍必须命中（可点）
        assert_eq!(hits.len(), 1);
        assert!(!hits[0].exact || hits[0].name.contains("小宝贝"));
    }

    #[test]
    fn search_hits_fullwidth_fold() {
        let t = s_tree(vec![s_item("Ｘiao宝贝", [73, 104, 320, 40])]);
        let hits = search_candidates_from_tree(&t, "Xiao宝贝");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].exact, "全角折叠后应判全等");
    }

    #[test]
    fn search_prefers_exact_over_contains() {
        let t = s_tree(vec![
            s_item("小宝贝同学", [73, 200, 320, 40]),
            s_item("小宝贝", [73, 104, 320, 40]),
        ]);
        let hits = search_candidates_from_tree(&t, "小宝贝");
        let exacts: Vec<_> = hits.iter().filter(|h| h.exact).collect();
        assert_eq!(exacts.len(), 1);
        assert_eq!(exacts[0].point.y, 124);
    }

    #[test]
    fn search_multi_contains_ambiguous_has_no_exact() {
        let t = s_tree(vec![
            s_item("小宝贝群", [73, 104, 320, 40]),
            s_item("小宝贝👑", [73, 160, 320, 40]),
        ]);
        let hits = search_candidates_from_tree(&t, "小宝贝");
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| !h.exact), "无全等时两条均包含命中→调用层判歧义");
    }


    #[test]
    fn row_names_at_y_band_logic() {
        let row = AtspiNode { role: "list item".into(), name: "泛东亚地区无敌群15:02收到".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([10, 400, 300, 60]), children: vec![] };
        let tree = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![row.clone()] }] };
        let hits = row_names_at_y(&tree, 430).expect("行带内可见");
        assert!(hits.iter().any(|h| h.contains("泛东亚")));
        assert!(row_names_at_y(&tree, 900).is_none(), "远离行带→不可判(None)");
    }

    #[test]
    fn doc_frame_never_masquerades_as_chat_title() {
        let main = AtspiNode { role: "frame".into(), name: "微信".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([0, 0, 1176, 668]), children: vec![
            AtspiNode { role: "label".into(), name: "泛东亚地区无敌群".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([700, 20, 300, 30]), children: vec![] },
        ] };
        let doc = AtspiNode { role: "frame".into(), name: "会议通知(1).doc".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([0, 0, 1656, 834]), children: vec![] };
        let tree = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![doc, main] }] };
        let t = chat_title_from_tree(&tree);
        assert!(!t.contains(".doc"), "doc 帧标题冒充会话名: {t}");
    }

    #[test]
    fn row_anchor_requires_x_band_and_uniqueness() {
        // 目标 label 在列表列 (100,400) → 命中，x 固定 168
        let good = AtspiNode { role: "label".into(), name: "泛东亚地区无敌群15:02收到".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([100, 400, 200, 40]), children: vec![] };
        let tree = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![good.clone()] }] };
        let p = session_row_anchor(&tree, "泛东亚地区无敌群").expect("列表列唯一行锚");
        assert_eq!(p.x, 168);
        // 同名节点出现在聊天区（x=800）→ 不在列表带内 → None
        let mut off = good.clone(); off.bounds = Some([800, 400, 200, 40]);
        let t2 = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![off] }] };
        assert!(session_row_anchor(&t2, "泛东亚地区无敌群").is_none());
        // 双命中 → None（保守）
        let two = AtspiNode { role: "label".into(), name: "泛东亚地区无敌群".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([120, 600, 200, 40]), children: vec![] };
        let t3 = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![good, two] }] };
        assert!(session_row_anchor(&t3, "泛东亚地区无敌群").is_none());
    }

    #[test]
    fn label_row_finder_unique_hit_and_bounds() {
        let mut row = AtspiNode { role: "label".into(), name: "泛东亚地区无敌群15:02收到".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([10, 300, 300, 60]), children: vec![] };
        let other = AtspiNode { role: "label".into(), name: "松开发送给 群A".into(), text: String::new(), states: vec!["showing".into()], bounds: Some([900, 500, 200, 30]), children: vec![] };
        let tree = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![row.clone(), other.clone()] }] };
        let p = session_row_by_label(&tree, "泛东亚地区无敌群").expect("唯一行命中");
        assert!((100..480).contains(&p.x) && p.y > 300);
        row.name = "泛东亚地区无敌群".into();
        let t2 = AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: vec![row, other] }] };
        assert!(session_row_by_label(&t2, "不存在会话").is_none());
    }

    #[test]
    fn fold_ascii_codepoint_equal_and_distinct() {
        assert_eq!(fold_ascii("小宝贝♚"), fold_ascii("小宝贝♚"));
        assert_ne!(fold_ascii("小宝贝♚"), fold_ascii("小宝贝群"));
    }

    #[test]
    fn search_candidates_same_name_multi_rows_all_exact() {
        let t = s_tree(vec![
            s_item("小宝贝♚", [73, 104, 320, 40]),
            s_item("小宝贝♚", [73, 164, 320, 40]),
        ]);
        let hits = search_candidates_from_tree(&t, "小宝贝");
        assert_eq!(hits.len(), 2);
        assert!(hits.windows(2).all(|w| w[0].name == w[1].name), "双行原始名逐字全同（sched 层据此折叠为同一目标）");
    }

    #[test]
    fn search_candidates_exclude_news_sections() {
        // 定时发送 12-23 事故：微信搜索浮层「搜索网络结果」分区里含「小宝贝」的资讯/文章项
        // 排在 y=919，被 AT 候选当成会话点开，落入资讯搜索页而非聊天。
        let news_list = AtspiNode {
            role: "list".into(), name: "搜索网络结果".into(), text: String::new(),
            states: vec!["showing".into()], bounds: Some([60, 700, 340, 300]),
            children: vec![s_item("小宝贝", [73, 899, 320, 40])],
        };
        let chat_list = AtspiNode {
            role: "list".into(), name: "群聊".into(), text: String::new(),
            states: vec!["showing".into()], bounds: Some([60, 90, 340, 200]),
            children: vec![s_item("小宝贝", [73, 104, 320, 40])],
        };
        let t = s_tree(vec![chat_list, news_list]);
        let hits = search_candidates_from_tree(&t, "小宝贝");
        assert_eq!(hits.len(), 1, "只保留会话分区的同名项，排除搜索网络结果/资讯项");
        assert_eq!(hits[0].point.y, 124);
    }

    #[test]
    fn search_candidates_exclude_article_rows() {
        let t = s_tree(vec![
            s_item("《小宝贝》视频标注", [73, 104, 320, 40]),
            s_item("小宝贝", [73, 164, 320, 40]),
        ]);
        let hits = search_candidates_from_tree(&t, "小宝贝");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].point.y, 184);
    }

    #[test]
    fn search_section_rank_and_bottom_band_guard() {
        // 12-28 早间 07:00 事故：无名/泛列表底部 y=939 的「小宝贝」被当成会话点开。
        assert_eq!(search_section_rank("群聊"), 0);
        assert_eq!(search_section_rank("联系人"), 0);
        assert_eq!(search_section_rank("搜索结果"), 1);
        assert_eq!(search_section_rank(""), 1);
        assert_eq!(search_section_rank("搜索网络结果"), 2);
        let t: AtspiTree = serde_json::from_str(r#"{"ok":true,"apps":[{"name":"wechat","windows":[{"role":"frame","name":"微信","states":["showing"],"bounds":[0,0,1655,1080],"children":[]}]}]}"#).unwrap();
        assert_eq!(search_trusted_bottom_y(&t), Some(778));
    }
}

/// 诊断：可见会话行头部文本（点击源回退时留现场）。
pub fn visible_row_heads(tree: &AtspiTree, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    fn visit(nodes: &[AtspiNode], in_msg: bool, out: &mut Vec<String>, max: usize) {
        for n in nodes {
            if out.len() >= max { return; }
            let is_msg = in_msg || (n.role == "list" && is_msg_list_name(&n.name));
            if n.role == "list item" && !in_msg && !is_msg && has(&n.states, "showing") {
                let head = list_item_head(&n.name);
                if !head.is_empty() { out.push(crate::txt::trunc_chars(&head, 14).to_string()); }
            }
            if !n.children.is_empty() { visit(&n.children, is_msg, out, max); }
        }
    }
    for app in &tree.apps { visit(&app.windows, false, &mut out, max); }
    out
}

/// 按名找会话行（布局适配）：不限 list item——label 节点名以目标开头（行=「会话名+时间+摘要」拼接）
/// 且位于左列（x<480）、行高合理者视为候选；唯一命中给行中心点。
pub fn session_row_by_label(tree: &AtspiTree, target: &str) -> Option<TreePoint> {
    let core = strip_decorations(target);
    if core.chars().count() < 2 {
        return None;
    }
    let mut hits: Vec<TreePoint> = Vec::new();
    fn visit(nodes: &[AtspiNode], core: &str, hits: &mut Vec<TreePoint>) {
        for n in nodes {
            if matches!(n.role.as_str(), "label" | "static" | "text") {
                let head = list_item_head(&n.name);
                if head.chars().count() >= core.chars().count() {
                    let hst = strip_decorations(&head);
                    if hst.starts_with(core) {
                        if let Some([x, y, w, h]) = n.bounds {
                            if x < 480 && w >= 60 && h >= 24 && h <= 140 {
                                hits.push(TreePoint { x: x + 90, y: y + h / 2 });
                            }
                        }
                    }
                }
            }
            visit(&n.children, core, hits);
        }
    }
    for app in &tree.apps {
        visit(&app.windows, core.as_str(), &mut hits);
    }
    if hits.len() == 1 {
        hits.into_iter().next()
    } else {
        None
    }
}

fn collect_subtree(nodes: &[AtspiNode], out: &mut Vec<AtspiNode>) {
    for n in nodes {
        out.push(n.clone());
        collect_subtree(&n.children, out);
    }
}

/// 主窗优先的节点集（读标题链路统一入口）。
pub fn nodes_for_chat_read(tree: &AtspiTree) -> Vec<AtspiNode> {
    if let Some(m) = main_window_nodes(tree) {
        let mut v = Vec::new();
        collect_subtree(m, &mut v);
        if !v.is_empty() {
            return v;
        }
    }
    flatten_tree(&tree.apps)
}

/// 取证定案：微信 AT 顶层窗列表含 doc 预览帧（名为文件名）——凡读"当前会话标题"
/// 必须优先选主窗（名=微信）内节点，doc 帧标题不得冒充会话名（幻影误读源头治理）。
pub fn main_window_nodes(tree: &AtspiTree) -> Option<&[AtspiNode]> {
    for app in &tree.apps {
        for w in &app.windows {
            if w.role == "frame" && (w.name == "微信" || w.name == "WeChat" || w.name.eq_ignore_ascii_case("wechat")) {
                return Some(&w.children);
            }
        }
    }
    None
}

/// 点击前核行（安全策略）：列出与点击 y 同行带（±30px）内的会话行名。
/// 返回 Some(names) 表示 AT 能看到行数据（可信核对）；None 表示该带无任何行节点（不可判）。
pub fn row_names_at_y(tree: &AtspiTree, y: i64) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    fn visit(nodes: &[AtspiNode], y: i64, out: &mut Vec<String>) {
        for n in nodes {
            if matches!(n.role.as_str(), "list item" | "label" | "static" | "text") {
                if let Some([x, ny, w, h]) = n.bounds {
                    if x < 320 && w >= 40 && h >= 12 && (ny + h / 2 - y).abs() <= 30 {
                        let head = list_item_head(&n.name);
                        if !head.is_empty() {
                            out.push(head);
                        }
                    }
                }
            }
            visit(&n.children, y, out);
        }
    }
    for app in &tree.apps {
        visit(&app.windows, y, &mut out);
    }
    if out.is_empty() { None } else { Some(out) }
}

/// 诊断辅助（自回复链路取证用）。
pub fn flatten_all(tree: &AtspiTree) -> Vec<AtspiNode> { flatten_tree(&tree.apps) }
pub fn strip_decorations_dbg(t: &str) -> String { strip_decorations(t) }
pub fn list_item_head_dbg(t: &str) -> String { list_item_head(t) }

/// 会话列表行锚（深夜新增）：红点像素枚举不可信（9≠1 实证）时，
/// 直接用 AT 文本节点定位目标会话行——节点名以目标剥装饰后开头、位于左列 x∈[60,260]、
/// 行高合理；唯一命中才返回 (x+90, y+h/2)。多命中/零命中 → None（交回原链路）。
pub fn session_row_anchor(tree: &AtspiTree, target: &str) -> Option<TreePoint> {
    let core = strip_decorations(target);
    if core.chars().count() < 2 {
        return None;
    }
    let mut hits: Vec<TreePoint> = Vec::new();
    fn visit(nodes: &[AtspiNode], core: &str, hits: &mut Vec<TreePoint>) {
        for n in nodes {
            let role_ok = matches!(n.role.as_str(), "label" | "static" | "text" | "paragraph" | "section");
            if role_ok && has(&n.states, "showing") {
                let hst = strip_decorations(&list_item_head(&n.name));
                if hst.len() >= core.len() && hst.starts_with(core) {
                    if let Some([x, y, w, h]) = n.bounds {
                        if x >= 60 && x <= 260 && w >= 40 && h >= 16 && h <= 150 {
                            hits.push(TreePoint { x: 168, y: y + h / 2 });
                        }
                    }
                }
            }
            visit(&n.children, core, hits);
        }
    }
    for app in &tree.apps {
        visit(&app.windows, core.as_str(), &mut hits);
    }
    if hits.len() == 1 {
        hits.into_iter().next()
    } else {
        None
    }
}

/// 测试可见的构造器（auto_reply 自愈单测复用）。
pub fn s_frame(name: &str) -> AtspiNode {
    AtspiNode { role: "frame".into(), name: name.into(), text: String::new(), states: vec!["showing".into()], bounds: Some([0, 0, 100, 40]), children: vec![] }
}
pub fn s_tree_pub(nodes: Vec<AtspiNode>) -> AtspiTree {
    AtspiTree { ok: true, apps: vec![AtspiApp { name: "wechat".into(), windows: nodes }] }
}

/// 漂移恢复点位选择（阅读页退化态成因定位回放）：
/// 今晨 dump 证明阅读页/锁定态下 AT 树可整列丢失（57 节点 vs 正常 185），
/// 此时 `session_point_from_tree` 永远 miss，旧逻辑直接放弃中止。
/// 新优先级：树命中 > 本轮红点 spot 坐标 > 无（None=按旧路中止）。
pub fn drift_retry_point(tree_pt: Option<TreePoint>, spot: Option<(i64, i64)>) -> Option<TreePoint> {
    tree_pt.or_else(|| spot.map(|(x, y)| TreePoint { x, y }))
}

#[cfg(test)]
mod drift_retry_tests {
    use super::*;

    fn n(path: &str, role: &str, name: &str, shown: bool) -> AtspiNode {
        AtspiNode {
            role: role.into(),
            name: name.into(),
            text: String::new(),
            states: if shown { vec!["showing".into(), "visible".into()] } else { vec![] },
            bounds: Some([0, 0, 100, 40]),
            children: vec![],
        }
    }

    #[test]
    fn degraded_tree_falls_back_to_spot() {
        // 回放 09:12 形态：列表整列不在树中（只有导航/按钮），目标名 miss
        let win = n("a0/w0", "frame", "微信", true);
        let tree = AtspiTree { ok: true, apps: vec![AtspiApp { name: "微信".into(), windows: vec![win] }] };
        let miss = session_point_from_tree(&tree, "泛东亚地区无敌群");
        assert!(miss.is_none(), "退化树按名必 miss（与现网一致）");
        // 树 miss → 用本轮红点 spot
        let got = drift_retry_point(miss, Some((168, 679)));
        assert_eq!((got.unwrap().x, got.unwrap().y), (168, 679));
        // 树命中优先于 spot
        let hit = Some(TreePoint { x: 140, y: 300 });
        assert_eq!(drift_retry_point(hit, Some((168, 679))).unwrap().x, 140);
        // 双无 → None（保持旧中止语义）
        assert!(drift_retry_point(None, None).is_none());
    }
}

/// 阅读态判定（Esc 越权修复）：任一**可见** frame 是浏览页（is_non_chat_title：
/// 朋友圈/视频号/搜一搜…）、标题含公众号/服务号/订阅号、或带文档扩展名 →
/// 用户正在阅读，禁止一切 Escape 注入（微信 Esc=关当前页签）。
pub fn article_visible_from_tree(tree: &AtspiTree) -> bool {
    let windows: Vec<&AtspiNode> = tree.apps.iter().flat_map(|a| a.windows.iter()).collect();
    windows.iter().any(|w| {
        let showing = w.states.iter().any(|x| x == "showing");
        if !showing { return false; }
        let n = &w.name;
        crate::auto_reply::is_non_chat_title(n.trim())
            || crate::auto_reply::BROWSING_PREFIX.iter().any(|p| n.starts_with(p))
            || n.contains("公众号") || n.contains("服务号") || n.contains("订阅号")
            || crate::link_open::is_document_title(n)
    })
}

/// 搜索浮层在场判定（功能回归修复）：左上区存在**可见** text/entry 节点即算——
/// 旧门只认 focused，粘贴关键词后焦点漂移会漏关浮层（07:00 天气链病灶）。
pub fn search_overlay_present_from_tree(tree: &AtspiTree) -> bool {
    let nodes = flatten_tree(&tree.apps);
    nodes.iter().any(|n| {
        (n.role == "text" || n.role == "entry")
            && n.states.iter().any(|x| x == "showing")
            && n.bounds.map(|b| b[0] < 300 && b[1] < 110).unwrap_or(false)
    })
}

/// Esc 许可判定（纯函数，供单测）：三条件缺一不可——
/// 非阅读态（article=false）+ 本轮自己开过搜索（opened=true）+ AT 确认搜索浮层在场（present=true）。
pub fn escape_permit(article: bool, opened: bool, present: bool) -> bool {
    !article && opened && present
}

#[cfg(test)]
mod esc_guard_tests {
    use super::*;

    fn win(name: &str, showing: bool) -> AtspiNode {
        AtspiNode {
            role: "frame".into(), name: name.into(), text: String::new(),
            states: if showing { vec!["showing".into(), "visible".into()] } else { vec![] },
            bounds: Some([0, 0, 800, 600]), children: vec![],
        }
    }
    fn tree(ws: Vec<AtspiNode>) -> AtspiTree {
        AtspiTree { ok: true, apps: vec![AtspiApp { name: "微信".into(), windows: ws }] }
    }

    #[test]
    fn escape_blocked_while_reading() {
        // 09:4x 事故场景（dump 现网词）：「腾讯新闻」阅读页签可见 → 即使自认"搜索聚焦"也禁 Esc
        let t = tree(vec![win("微信", true), win("腾讯新闻", true)]);
        assert!(article_visible_from_tree(&t));
        // 公众号文章页（带后缀名形态）同样禁
        let t1 = tree(vec![win("微信", true), win("某公众号文章", true)]);
        assert!(article_visible_from_tree(&t1));
        assert!(!escape_permit(true, true, true), "阅读态禁一切 Esc");
        // 隐藏的历史公众号窗不触发
        let t2 = tree(vec![win("微信", true), win("某某公众号", false)]);
        assert!(!article_visible_from_tree(&t2));
        // 浮层在场=可见 entry/text（失焦也算，07:00 病灶回归锁）
        let ov = AtspiNode {
            role: "entry".into(), name: String::new(), text: String::new(),
            states: vec!["showing".into(), "visible".into()],
            bounds: Some([120, 40, 180, 30]), children: vec![],
        };
        let t3 = tree(vec![win("微信", true), ov]);
        assert!(search_overlay_present_from_tree(&t3), "失焦浮层仍判定在场");
        // 正常聊天：只允许"本轮开过搜索+浮层在场"
        assert!(escape_permit(false, true, true));
        assert!(!escape_permit(false, false, true), "没开过搜索不许盲按");
        assert!(!escape_permit(false, true, false), "浮层不在场不许盲按");
    }
}

/// 空树（读取失败兜底，判定一律 false=不误伤正常流程）。
pub fn empty_tree() -> AtspiTree {
    AtspiTree { ok: false, apps: vec![] }
}

/// [view-act] 干扰成因定位（纯函数）：本轮动作前 reading=true、动作后 reading=false
/// → 阅读页签被本轮动作切走（点行/按键皆可能），上层据此落 [interfere-alert]。
pub fn view_flip_interfered(before_reading: bool, after_reading: bool) -> bool {
    before_reading && !after_reading
}

/// 阅读让行计数（纯函数）：连续第 n 轮让行，n 达阈值当轮返回 true（上层每阈值告警一次）。
pub fn yield_streak_should_warn(n: u32, threshold: u32) -> bool {
    n >= threshold && n % threshold == 0
}

#[cfg(test)]
mod view_act_tests {
    use super::*;

    #[test]
    fn flip_and_yield_bound_rules() {
        assert!(view_flip_interfered(true, false), "阅读态→非阅读态=本轮干扰");
        assert!(!view_flip_interfered(true, true));
        assert!(!view_flip_interfered(false, false));
        assert!(!view_flip_interfered(false, true));
        // 让行告警：第 10/20 轮触发，第 11 轮不重复
        assert!(!yield_streak_should_warn(9, 10));
        assert!(yield_streak_should_warn(10, 10));
        assert!(!yield_streak_should_warn(11, 10));
        assert!(yield_streak_should_warn(20, 10));
    }
}
