//! 定时发送引擎（对齐 Node `ai/scheduled.ts` 运行时部分）：
//! - dueFireKey 触发判定（一次性/每日/每周 + 30 分钟错过窗口防重发）
//! - runScheduledSend：确认框自愈 → 激活 → 关搜索浮层 → AT 定位优先/搜索+VLM 兜底 →
//!   目标核对 → 粘贴回车 → 指纹核对上屏（两次尝试）
//! - scheduledTick + 30s 调度器（reentrancy 防重叠）
use crate::apps::AppRecord;
use crate::atspi::{self};
use crate::auto_reply::{capture_chat_fingerprint, fingerprint_diff, read_open_chat_title, chat_targets_same};
use crate::chat_names::chat_names_match;
use crate::docker_input::{
    chat_window_geometry, click_chat_in_list, focus_chat_input, key_in_instance, paste_text_in_instance,
};
use crate::docker_shared::{exec_capture_binary, instance_runtime};
use crate::llm::{resolve_model_conn, ModelConn};
use crate::state::AppState;
use chrono::{Datelike, Timelike};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

/// 错过窗口：超过 30 分钟不再补发。
const MISSEND_WINDOW_MIN: i64 = 30;
/// 发送前失败（未进入粘贴/回车）的自动补偿：同一 30 分钟窗口内最多 3 次执行（首轮 + 2 次补偿），间隔 ≥ 60s。
/// 一旦进入粘贴/回车阶段，无论成功与否一律 retryable=false，杜绝双发。
const MAX_SCHED_ATTEMPTS: i64 = 3;
const SCHED_RETRY_GAP_MS: i64 = 60_000;

fn fail(detail: impl Into<String>, retryable: bool) -> Value {
    json!({ "ok": false, "detail": detail.into(), "retryable": retryable })
}

/// 搜索候选裁决（纯函数，便于回归锁）：
/// - 只接受「明确会话分区 / 泛搜索结果容器」且不在底部联想区（窗口 72% 以下）的项；
/// - 明确会话分区（群聊/联系人）优先于泛容器；同分区内按 y 从上到下；
/// - 排除上一轮已点错的位置（±60px），避免定位重试原地踏步。
fn pick_search_hit(
    tree: &atspi::AtspiTree,
    cands: &[atspi::SearchHit],
    exclude: &[(i64, i64)],
) -> SearchPick {
    let bottom = atspi::search_trusted_bottom_y(tree);
    let trusted: Vec<&atspi::SearchHit> = cands.iter().filter(|c| {
        let rank = atspi::search_section_rank(&c.section);
        let in_bottom = bottom.map(|by| c.point.y > by).unwrap_or(false);
        let near_excluded = exclude.iter().any(|(ex, ey)| (c.point.x - ex).abs() <= 60 && (c.point.y - ey).abs() <= 60);
        rank <= 1 && !in_bottom && !near_excluded
    }).collect();
    let Some(best_rank) = trusted.iter().map(|c| atspi::search_section_rank(&c.section)).min() else {
        return SearchPick::Untrusted;
    };
    let pool: Vec<&atspi::SearchHit> = trusted.into_iter()
        .filter(|c| atspi::search_section_rank(&c.section) == best_rank)
        .collect();
    let exacts: Vec<&atspi::SearchHit> = pool.iter().copied().filter(|c| c.exact).collect();
    let group = if !exacts.is_empty() { &exacts } else { &pool };
    // 规范化同名多行（搜索面板分组重复）视为同一目标取首行；异名共存判歧义。
    let mut distinct_names: Vec<String> = Vec::new();
    for c in group {
        let fold = atspi::fold_ascii(&c.name);
        if !distinct_names.contains(&fold) { distinct_names.push(fold); }
    }
    if distinct_names.len() > 1 {
        return SearchPick::Ambiguous(group.iter().map(|c| c.name.clone()).collect());
    }
    let mut best = group.first().copied().expect("group 非空");
    for c in group {
        if c.point.y < best.point.y { best = c; }
    }
    SearchPick::Point((best.point.x, best.point.y))
}

enum SearchPick {
    Point((i64, i64)),
    Ambiguous(Vec<String>),
    Untrusted,
}

static SCHED_BUSY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// 触发判定：返回 (应触发键, 错过窗口标记)。错过窗口时任务已标记 lastFiredKey，调用方须落盘。
fn due_fire_key(task: &mut Value, now: chrono::DateTime<chrono::FixedOffset>) -> (Option<String>, bool) {
    if !task["enabled"].as_bool().unwrap_or(false) {
        return (None, false);
    }
    let time = task["time"].as_str().unwrap_or("").to_string();
    let mut it = time.split(':');
    let hh = it.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let mm = it.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let now_min = now.hour() as i64 * 60 + now.minute() as i64;
    let sched_min = hh * 60 + mm;
    let day = now.format("%Y-%m-%d").to_string();
    let now_ms = now.timestamp_millis();
    let repeat = task["repeat"].as_str().unwrap_or("once").to_string();
    let last_fired = task["lastFiredKey"].as_str().unwrap_or("").to_string();
    if repeat == "once" {
        let date = task["date"].as_str().unwrap_or("").to_string();
        if date.is_empty() {
            return (None, false);
        }
        // at = date T time（按 ZW_SCHED_TZ 解释，不用 and_local_timezone(Local)——容器 Local 可能是 UTC）
        let Some(at) = chrono::NaiveDateTime::parse_from_str(&format!("{date}T{time}:00"), "%Y-%m-%dT%H:%M:%S")
            .ok()
            .and_then(crate::zwtime::and_local)
            .map(|dt| dt.timestamp_millis())
        else {
            return (None, false);
        };
        let key = format!("{date}T{time}");
        if now_ms >= at && now_ms < at + MISSEND_WINDOW_MIN * 60_000 && last_fired != key {
            return (Some(key), false);
        }
        if now_ms >= at + MISSEND_WINDOW_MIN * 60_000 && last_fired != key {
            task["lastFiredKey"] = json!(key);
            return (None, true);
        }
        return (None, false);
    }
    if repeat == "weekly" {
        let js_wd = now.weekday().num_days_from_sunday(); // 0=周日
        let want = task["weekday"].as_i64().unwrap_or(1).rem_euclid(7); // 1-7（1=周一…7=周日）；7%7=0 对齐周日
        if js_wd as i64 != want {
            return (None, false);
        }
    }
    if now_min >= sched_min && now_min < sched_min + MISSEND_WINDOW_MIN && last_fired != day {
        return (Some(day), false);
    }
    if now_min >= sched_min + MISSEND_WINDOW_MIN && last_fired != day {
        task["lastFiredKey"] = json!(day);
        return (None, false);
    }
    (None, false)
}

/// 当前 30 分钟触发窗口的键（忽略 lastFiredKey，仅用于失败补偿判定）。
fn current_window_key(task: &Value, now: chrono::DateTime<chrono::FixedOffset>) -> Option<String> {
    if !task["enabled"].as_bool().unwrap_or(false) { return None; }
    let time = task["time"].as_str().unwrap_or("");
    let mut it = time.split(':');
    let hh = it.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let mm = it.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
    let sched_min = hh * 60 + mm;
    let now_min = now.hour() as i64 * 60 + now.minute() as i64;
    let repeat = task["repeat"].as_str().unwrap_or("once");
    if repeat == "once" {
        let date = task["date"].as_str().unwrap_or("");
        let at = chrono::NaiveDateTime::parse_from_str(&format!("{date}T{time}:00"), "%Y-%m-%dT%H:%M:%S")
            .ok().and_then(crate::zwtime::and_local).map(|dt| dt.timestamp_millis())?;
        let now_ms = now.timestamp_millis();
        if now_ms >= at && now_ms < at + MISSEND_WINDOW_MIN * 60_000 {
            return Some(format!("{date}T{time}"));
        }
        return None;
    }
    if repeat == "weekly" {
        let js_wd = now.weekday().num_days_from_sunday();
        let want = task["weekday"].as_i64().unwrap_or(1).rem_euclid(7);
        if js_wd as i64 != want { return None; }
    }
    if now_min >= sched_min && now_min < sched_min + MISSEND_WINDOW_MIN {
        return Some(now.format("%Y-%m-%d").to_string());
    }
    None
}

/// 发送前失败（retryable=true）的补偿判定：同一 30 分钟窗口内、间隔 ≥ 60s、总尝试 < 3 次才重试。
/// 已进入粘贴/回车阶段的失败一律 retryable=false，杜绝双发。
fn retry_due_key(task: &Value, now: chrono::DateTime<chrono::FixedOffset>) -> Option<String> {
    let key = current_window_key(task, now)?;
    if task["lastFiredKey"].as_str() != Some(key.as_str()) { return None; }
    let run = task["lastRun"].as_object()?;
    if run.get("ok").and_then(|v| v.as_bool()) != Some(false) { return None; }
    if run.get("retryable").and_then(|v| v.as_bool()) != Some(true) { return None; }
    let attempt = run.get("attempt").and_then(|v| v.as_i64()).unwrap_or(1);
    if attempt >= MAX_SCHED_ATTEMPTS { return None; }
    let at = run.get("at").and_then(|v| v.as_i64()).unwrap_or(0);
    if now.timestamp_millis() - at < SCHED_RETRY_GAP_MS { return None; }
    Some(key)
}

// ---------- 内容生成 ----------

fn sched_model_conn(s: &AppState, inst_id: &str, purpose: &str, _model_id: Option<&str>) -> Option<ModelConn> {
    resolve_model_conn(&s.ai_settings, &s.ai_app, inst_id, purpose)
}

/// live 模式发送前生成今日文案（服务端抓实时数据；失败 → 本次不发送）。
async fn compose_live_content(s: &AppState, inst_id: &str, note: &str, chat_type: &str, target: &str, model_id: Option<&str>) -> Result<String, String> {
    crate::llm::compose_scheduled_content(&s.ai_settings, &s.ai_app, inst_id, note, chat_type, target, model_id).await
}

// ---------- 搜索浮层 / 定位 ----------

/// 本轮是否由我们自己打开过搜索浮层（Esc 越权修复：只有 self_opened 才允许 Esc）。
static SEARCH_SELF_OPENED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

pub fn mark_search_opened(inst_id: &str) {
    SEARCH_SELF_OPENED.lock().unwrap_or_else(|e| e.into_inner()).insert(inst_id.to_string());
}

pub fn search_self_opened(inst_id: &str) -> bool {
    SEARCH_SELF_OPENED.lock().unwrap_or_else(|e| e.into_inner()).contains(inst_id)
}

pub fn clear_search_opened(inst_id: &str) {
    SEARCH_SELF_OPENED.lock().unwrap_or_else(|e| e.into_inner()).remove(inst_id);
}

/// Esc 三重闸门（安全约束）：本轮自开搜索 + AT 确认浮层在场 + **非阅读态**
/// （公众号/文章页签可见时 Esc=关页签，用户正在看的页面被"最小化"真凶）。
async fn escape_if_search_focused(inst: &AppRecord) {
    let opened = SEARCH_SELF_OPENED.lock().unwrap_or_else(|e| e.into_inner()).contains(inst.id.as_str());
    if !opened { return; }
    // 用户让行（用户正在输入）期间不注入 Esc（发布验收令）。
    // 注意：sched_ui_active 是我们自己定时流程的标记，不能拦自己的收尾 Esc——
    // 10:35 实测该误拦后浮层未关仍发送成功，但会留下搜索态给下一轮，属过度收紧，已正。
    if crate::pilot::ai_is_yielding(&inst.id) {
        crate::journal::append_instance(&inst.id, "[key-act] Escape 被拦截（用户让行窗口内）");
        clear_search_opened(&inst.id);
        return;
    }
    if let Some(tree) = atspi::read_window_tree(inst).await {
        let present = atspi::search_box_focused_from_tree(&tree) || atspi::search_overlay_present_from_tree(&tree);
        let reading = atspi::article_visible_from_tree(&tree);
        if atspi::escape_permit(reading, opened, present) {
            crate::journal::append_instance(&inst.id, "[key-act] 注入 Escape（本轮搜索浮层退场，非阅读态）");
            let _ = key_in_instance(inst, "Escape").await;
        } else {
            crate::journal::append_instance(&inst.id, &format!("[key-act] Escape 被拦截（阅读态={reading} 浮层在场={present}）"));
        }
    }
    clear_search_opened(&inst.id);
}

const LOCATE_W: i64 = 960;
const LOCATE_H: i64 = 540;

/// 全屏截图缩放到固定尺寸；VLM 用归一化坐标回答，调用层映射回实际像素。
async fn capture_screen_for_locate(inst: &AppRecord) -> Option<Vec<u8>> {
    let cmd = [
        "display=\"${DISPLAY:-}\"",
        "if [ -z \"$display\" ]; then for x in /tmp/.X11-unix/X*; do [ -e \"$x\" ] || continue; display=\":${x##*X}\"; break; done; fi",
        "export DISPLAY=\"${display:-:1}\"",
        "xwd -root -silent -out /tmp/.zw_sd.xwd 2>/dev/null || exit 3",
        &format!("ffmpeg -y -loglevel error -i /tmp/.zw_sd.xwd -vf \"scale={LOCATE_W}:{LOCATE_H}\" -f image2pipe -vcodec png pipe:1 2>/dev/null || exit 4"),
        "rm -f /tmp/.zw_sd.xwd",
    ]
    .join("\n");
    match exec_capture_binary(&inst.container_name, &["bash", "-c", &cmd], "abc").await {
        Ok(png) if !png.is_empty() => Some(png),
        _ => None,
    }
}

/// VLM 在搜索结果截图里找目标会话项，返回实际屏幕像素坐标。
/// 【v0.5.20】同名项可能出现在多个分区，后端确定性地选「群聊/联系人」分区项。
async fn locate_target_in_search(s: &AppState, inst: &AppRecord, target: &str, chat_type: &str) -> Option<(i64, i64)> {
    let conn = sched_model_conn(s, &inst.id, "vision", None)?;
    let png = capture_screen_for_locate(inst).await?;
    // 实际屏幕尺寸（归一化 → 像素）；读不到回退 1920x1080
    let (mut sw, mut sh) = (0i64, 0i64);
    if let Ok(dim) = exec_capture_binary(
        &inst.container_name,
        &["bash", "-c", "export DISPLAY=\"${DISPLAY:-:1}\"; xwininfo -root | sed -n \"s/.*Width: *\\([0-9]*\\).*/\\1/p\"; xwininfo -root | sed -n \"s/.*Height: *\\([0-9]*\\).*/\\1/p\""],
        "abc",
    )
    .await
    {
        let nums: Vec<i64> = String::from_utf8_lossy(&dim)
            .split_whitespace()
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .filter(|n| *n > 0)
            .collect();
        if nums.len() >= 2 {
            sw = nums[0];
            sh = nums[1];
        }
    }
    if sw == 0 || sh == 0 {
        sw = 1920;
        sh = 1080;
    }
    let want_section = if chat_type == "group" { "群聊" } else { "联系人" };
    let prompt = format!(
        "这是微信/QQ 桌面端\"搜索会话\"后的截图（{LOCATE_W}x{LOCATE_H}）。我要打开{want_section}「{target}」。\
搜索结果浮层从上到下依次是：「群聊」分区（群聊项）、「收藏」分区、「搜索网络结果」分区（带放大镜的搜索联想项）。\
请列出所有名称与「{target}」一致或相近（忽略省略号/空格/人数后缀(数字)/装饰符号/表情）的项，\
每项输出名称、所在分区、中心点归一化坐标(0~1000)。\
输出严格 JSON：{{\"candidates\":[{{\"name\":\"..\",\"section\":\"群聊或收藏或搜索网络结果\",\"x\":数字,\"y\":数字}}]}}。\
若某候选无法判断分区，section 填 null；找不到输出 {{\"candidates\":[]}}。只输出 JSON。"
    );
    let out = match crate::llm::chat_completion(&conn, &prompt, Some(&png), false, None).await {
        Ok(v) => v,
        Err(e) => {
            crate::journal::append_instance(&inst.id, &format!("[sched] 搜索定位模型调用失败：{e}"));
            return None;
        }
    };
    let raw = crate::auto_reply::extract_json_object(&out)?;
    let j: Value = serde_json::from_str(&raw).ok()?;
    let mut cands: Vec<Value> = j.get("candidates").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if cands.is_empty() && j["found"].as_bool().unwrap_or(false) && j["x"].is_number() && j["y"].is_number() {
        cands = vec![json!({ "name": j["name"], "section": Value::Null, "x": j["x"], "y": j["y"] })];
    }
    if cands.is_empty() {
        return None;
    }
    let sec = |c: &Value| c.get("section").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let is_group_section = |sv: &str| sv == "群聊" || (!sv.is_empty() && sv.contains("群") && !sv.contains("网络"));
    let by_section: Vec<&Value> = cands
        .iter()
        .filter(|c| {
            let sv = sec(c);
            if want_section == "群聊" {
                is_group_section(&sv)
            } else {
                sv.contains("联系人") || sv.contains("直接") || sv.contains("私聊")
            }
        })
        .collect();
    let pick = by_section
        .first()
        .copied()
        .or_else(|| cands.iter().find(|c| {
            let sv = sec(c);
            !sv.contains("搜索网络结果") && !sv.contains("网络") && sv != "收藏"
        }))?;
    let px_n = pick["x"].as_f64()?;
    let py_n = pick["y"].as_f64()?;
    // 显示名兜底核对（人数后缀/装饰符号/误读统一由 chatNamesMatch 承担）
    let name = pick["name"].as_str().unwrap_or("").trim().to_string();
    if !name.is_empty() && !chat_names_match(&name, target) {
        crate::journal::append_instance(&inst.id, &format!("[sched] 搜索结果定位到「{name}」与目标「{target}」不一致，已取消发送"));
        return None;
    }
    let px = ((px_n / 1000.0) * sw as f64).round() as i64;
    let py = ((py_n / 1000.0) * sh as f64).round() as i64;
    if px < 0 || py < 0 || px > sw || py > sh {
        return None;
    }
    Some((px, py))
}

// ---------- 发送前核对（scheduled 版：fail-closed） ----------

/// 定时发送前核对：VLM 读标题 + 语义判定；未配置模型时跳过（checked=false）。
async fn verify_chat_target_sched(s: &AppState, inst: &AppRecord, target: &str) -> (bool, bool, String) {
    let mut tree_title = String::new();
    if let Some(tree) = atspi::read_window_tree(inst).await {
        if let Some(chat) = atspi::read_chat_from_tree(&tree) {
            tree_title = chat.title;
        }
        if !tree_title.is_empty() && (tree_title.contains("退出登录后将无法收到新消息") || tree_title.contains("确定退出登录")) {
            return (true, false, "屏幕上有「退出登录」确认框遮挡（核对读到的是对话框文案），已取消发送；请到桌面关掉该确认框后重试".into());
        }
    }
    let Some(conn) = sched_model_conn(s, &inst.id, "verify", None) else {
        return (false, true, "未配置模型，跳过校验".into());
    };
    // 纯 async 截图。不得再退回 block_in_place + block_on：该组合是 tokio 官方文档
    // 明示的死锁反模式（嵌套 block_on 占用 worker core，runtime 事件循环可整体僵死）。
    let png = crate::auto_reply::capture_chat_png(&inst.container_name).await;
    match read_open_chat_title(&conn, png, &tree_title).await {
        Ok(title) => match chat_targets_same(&title, target, Some(&conn)).await {
            Ok(detail) => (true, true, detail),
            Err(detail) => (true, false, format!("{detail}，已取消发送")),
        },
        Err(detail) => (true, false, format!("{detail}，已取消发送")),
    }
}

// ---------- 发送执行 ----------

/// 立即/定时发送一条消息（对齐 Node runScheduledSend）。返回 { ok, detail, sent? }。
/// 单轮发送后是否还要再试（纯函数，单测锁死——双发回归锁）。
/// - sent_ok → 绝不第二轮：第二轮会重新粘贴+回车 = 重复发送（2026-12 线上双发根因）；
/// - ratio<0（指纹不可用）→ 消息可能已发出，重试粘贴有重复风险 → 停，交人工核对（原语义）；
/// - 其余（有指纹差异但未过阈值）→ 允许第 2 次。
fn should_retry_after_send(sent_ok: bool, ratio: f64) -> bool {
    !(sent_ok || ratio < 0.0)
}

pub async fn run_scheduled_send(s: &AppState, inst: &AppRecord, task: &Value, manual: bool) -> Value {
    if SCHED_BUSY.lock().unwrap_or_else(|e| e.into_inner()).contains(&inst.id) {
        return fail("该应用正有发送在执行，跳过", false);
    }
    SCHED_BUSY.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone());
    let result = run_scheduled_send_inner(s, inst, task, manual).await;
    SCHED_BUSY.lock().unwrap_or_else(|e| e.into_inner()).remove(&inst.id);
    result
}

async fn run_scheduled_send_inner(s: &AppState, inst: &AppRecord, task: &Value, manual: bool) -> Value {
    // 竞态修复：整条执行链持有实例占屏锁，ai-reply 相应让行（Drop 释放）。
    let _sched_guard = crate::pilot::sched_ui_guard(&inst.id);
    if instance_runtime(&inst.container_name).await != "running" {
        return fail("应用未运行", true);
    }
    // live 模式：发送前一刻在线生成今日内容。失败 → 本次不发送。
    let mut content = task["content"].as_str().unwrap_or("").to_string();
    if task["mode"].as_str().unwrap_or("fixed") == "live" {
        match compose_live_content(
            s,
            &inst.id,
            task["note"].as_str().unwrap_or(""),
            task["chatType"].as_str().unwrap_or("direct"),
            task["target"].as_str().unwrap_or(""),
            task["modelId"].as_str(),
        )
        .await
        {
            Ok(c) if !c.is_empty() => content = c,
            Ok(_) => {
                let detail = "实时内容生成失败，本次未发送：生成内容为空";
                crate::journal::append_instance(&inst.id, &format!("[sched] {detail}"));
                return fail(detail, false);
            }
            Err(e) => {
                let detail = format!("实时内容生成失败，本次未发送：{e}");
                crate::journal::append_instance(&inst.id, &format!("[sched] {detail}"));
                return fail(detail, false);
            }
        }
    }
    crate::journal::append_instance(
        &inst.id,
        &format!(
            "[sched] {}发送 → {}（{}字{}）",
            if manual { "手动" } else { "定时" },
            task["target"].as_str().unwrap_or(""),
            content.chars().count(),
            if task["mode"].as_str().unwrap_or("fixed") == "live" { "，实时生成" } else { "" }
        ),
    );

    // 1) 确认框/锁定自愈必须先于窗口激活（只依赖控件树，不依赖焦点）
    {
        let mut tree = atspi::read_window_tree(inst).await;
        let mut blocker = tree.as_ref().and_then(atspi::blocking_dialog_from_tree);
        if blocker.is_some() {
            // F3（公众号误伤案）：确认框自愈弃用盲按 Esc——公众号/内置浏览器子窗在场时
            // Esc 的落点不可控（可能折叠阅读窗或触发微信 4.x 的退出确认链）。只点控件树里的「取消」坐标。
            if let Some(t) = tree.as_ref() {
                if let Some(pt) = atspi::dialog_cancel_point_from_tree(t) {
                    crate::journal::append_instance(&inst.id, &format!("[win-act] sched click-cancel({},{}) 确认框自愈", pt.x, pt.y));
                    let _ = click_chat_in_list(&inst.container_name, pt.x, pt.y).await;
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    tree = atspi::read_window_tree(inst).await;
                    blocker = tree.as_ref().and_then(atspi::blocking_dialog_from_tree);
                    if blocker.is_none() {
                        crate::journal::append_instance(&inst.id, "[sched] 已自动关闭残留的确认框（点击「取消」，不退出登录）");
                    }
                }
            }
            if let Some(b) = blocker.clone() {
                let short: String = b.chars().take(40).collect();
                let detail = format!("微信屏幕上有未处理的确认框「{short}」，无法安全发送；请到桌面手动处理后再试");
                crate::journal::append_instance(&inst.id, &format!("[sched] {detail}"));
                return fail(detail, false);
            }
            crate::journal::append_instance(&inst.id, "[sched] 已清除残留确认框，继续发送");
        }
        if let Some(ref t) = tree {
            if atspi::wechat_locked_from_tree(t) {
                let detail = "微信处于锁定状态（Linux 微信已被锁定），请在手机微信会话列表顶部状态栏解锁后重试";
                crate::journal::append_instance(&inst.id, &format!("[sched] {detail}"));
                return fail(detail, false);
            }
        }
    }

    // 1.1) 激活聊天主窗口
    let low = |c: &str| {
        let l = c.to_lowercase();
        l.contains("wechat") || l.contains("weixin") || l.contains("qq")
    };
    let mut cls = crate::docker_input::active_window_class(&inst.container_name).await;
    if !low(&cls) {
        cls = crate::docker_input::focus_chat_window(&inst.container_name, inst.kind()).await;
    }
    if !low(&cls) {
        return fail(format!("找不到微信/QQ 窗口{}", if cls.is_empty() { String::new() } else { format!("（当前焦点：{cls}）") }), true);
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;

    // 1.6) 关闭可能残留的搜索浮层（仅搜索框持焦时按 Esc）
    escape_if_search_focused(inst).await;
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;

    // 2~4) 定位目标会话 → 点击 → 核对（发送前闭环，最多 2 轮）：
    // 12-28 早间事故：搜索底部联想项 (233,939) 被误点进搜索页，fail-closed 取消后
    // lastFiredKey 已领取、30 分钟窗口内不再重试。现改为发送前定位失败自动重试一轮，
    // 全程尚未粘贴/回车，绝无双发风险；成功进入目标会话后才进入第 5 步发送。
    let target_name = task["target"].as_str().unwrap_or("").to_string();
    let chat_type = task["chatType"].as_str().unwrap_or("direct").to_string();
    let mut excluded_points: Vec<(i64, i64)> = Vec::new();
    let mut last_detail = String::from("未能定位目标会话");
    let mut verified = false;
    for locate_attempt in 1..=2 {
        if locate_attempt > 1 {
            // 第一轮误落入「搜一搜」页面时，先重新激活聊天主窗口再重定位。
            let _ = crate::docker_input::focus_chat_window(&inst.container_name, inst.kind()).await;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        let mut clicked = false;
        let mut clicked_via = String::new();
        let mut click_point: Option<(i64, i64)> = None;
        if locate_attempt == 1 {
            if let Some(tree) = atspi::read_window_tree(inst).await {
                if let Some(pt) = atspi::session_point_from_tree(&tree, &target_name) {
                    if atspi::is_safe_click_point(pt, Some(&tree)) {
                        clicked = click_chat_in_list(&inst.container_name, pt.x, pt.y).await;
                        clicked_via = "控件树定位".into();
                        click_point = Some((pt.x, pt.y));
                    }
                }
            }
        }
        if !clicked {
            if atspi::article_visible_from_tree(&atspi::read_window_tree(inst).await.unwrap_or_else(|| atspi::empty_tree())) {
                crate::journal::append_instance(&inst.id, "[view-act] yield:reading-late（定时发送开搜索前前检：用户阅读中，本轮放弃，稍后重试）");
                escape_if_search_focused(inst).await;
                return fail("用户正在阅读公众号/文章，定时发送让行（稍后自动重试）", true);
            }
            crate::journal::append_instance(&inst.id, "[key-act] 注入 ctrl+f（定时发送：打开搜索定位会话）");
            mark_search_opened(&inst.id);
            if key_in_instance(inst, "ctrl+f").await.is_err() {
                return fail("按键失败：无法打开搜索框", true);
            }
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            if paste_text_in_instance(inst, &target_name).await.is_err() {
                return fail("粘贴失败：无法输入搜索关键词", true);
            }
            // 搜索结果浮层渲染有延迟：自适应轮询 AT 树；候选必须过「会话分区 + 非底部联想区」裁决，
            // 不信任时直接交 VLM（VLM prompt 明确区分群聊/联系人与搜索网络结果分区）。
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            let mut pos_opt: Option<(i64, i64)> = None;
            let mut ambiguous_names: Option<Vec<String>> = None;
            for k in 0..6 {
                if k > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                }
                if let Some(t) = atspi::read_window_tree(inst).await {
                    let cands = atspi::search_candidates_from_tree(&t, &target_name);
                    if !cands.is_empty() {
                        match pick_search_hit(&t, &cands, &excluded_points) {
                            SearchPick::Point(pos) => {
                                if atspi::is_safe_click_point(atspi::TreePoint { x: pos.0, y: pos.1 }, Some(&t)) {
                                    pos_opt = Some(pos);
                                    let hit = cands.iter().find(|c| c.point.x == pos.0 && c.point.y == pos.1);
                                    crate::journal::append_instance(&inst.id, &format!(
                                        "[sched] 搜索结果树回读命中「{}」({},{}，分区「{}」)",
                                        hit.map(|c| c.name.as_str()).unwrap_or(""), pos.0, pos.1,
                                        hit.map(|c| c.section.as_str()).unwrap_or("")
                                    ));
                                }
                            }
                            SearchPick::Ambiguous(names) => ambiguous_names = Some(names),
                            SearchPick::Untrusted => {
                                crate::journal::append_instance(&inst.id, "[sched] AT 候选落在底部联想区/未知分区，改交 VLM 分区语义定位");
                            }
                        }
                        break;
                    }
                }
            }
            if let Some(names) = ambiguous_names {
                last_detail = format!("搜索结果多候选歧义（{} 项），已取消发送：{}", names.len(), names.iter().map(|n| format!("「{n}」")).collect::<Vec<_>>().join(" vs "));
                crate::journal::append_instance(&inst.id, &format!("[sched] {last_detail}"));
                escape_if_search_focused(inst).await;
                continue;
            }
            if pos_opt.is_none() {
                pos_opt = locate_target_in_search(s, inst, &target_name, &chat_type).await;
            }
            let Some(pos) = pos_opt else {
                let mut detail = format!("未能在搜索结果中定位到「{target_name}」，已取消发送（避免点错会话）期望码点[{}]", atspi::cp_diagnostic(&target_name));
                if let Some(t) = atspi::read_window_tree(inst).await {
                    let items: Vec<String> = atspi::flatten_tree_items_for_diag(&t);
                    if !items.is_empty() {
                        detail.push_str(&format!("；实读可见行前6：{}", items.iter().take(6).cloned().collect::<Vec<_>>().join(" | ")));
                    }
                }
                last_detail = detail;
                crate::journal::append_instance(&inst.id, &format!("[sched] {last_detail}"));
                escape_if_search_focused(inst).await;
                continue;
            };
            // fail-closed 护栏：坐标必须过安全护栏才点击（控件树 → 窗口几何兜底；都不可得 → 放弃）
            let mut safe = false;
            let mut guard_note = String::new();
            if let Some(tree) = atspi::read_window_tree(inst).await {
                safe = atspi::is_safe_click_point(atspi::TreePoint { x: pos.0, y: pos.1 }, Some(&tree));
                guard_note = "控件树护栏".into();
            }
            if !safe {
                if let Some((gx, gy, gw, gh)) = chat_window_geometry(&inst.container_name, inst.kind()).await {
                    safe = pos.0 >= gx && pos.0 <= gx + gw && pos.1 > gy + 44 && pos.1 <= gy + gh;
                    guard_note = "窗口几何护栏".into();
                }
            }
            if !safe {
                last_detail = format!("定位坐标（{},{}）无法确认安全（窗口几何不可得），已取消发送（防止误点关闭按钮）", pos.0, pos.1);
                crate::journal::append_instance(&inst.id, &format!("[sched] {last_detail}"));
                escape_if_search_focused(inst).await;
                continue;
            }
            clicked = click_chat_in_list(&inst.container_name, pos.0, pos.1).await;
            clicked_via = format!("搜索+VLM 定位（{guard_note}）");
            click_point = Some(pos);
            if !clicked {
                last_detail = format!("点击会话「{target_name}」失败（{},{}），已取消发送", pos.0, pos.1);
                crate::journal::append_instance(&inst.id, &format!("[sched] {last_detail}"));
                escape_if_search_focused(inst).await;
                continue;
            }
        }
        crate::journal::append_instance(&inst.id, &format!("[sched] 已点击目标会话（第 {locate_attempt} 轮，{clicked_via}）"));
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        escape_if_search_focused(inst).await;
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        // 4) 核对打开的会话确实是目标：fail-closed；未命中则同轮重试定位（尚未发送任何内容）
        let (checked, ok, detail) = verify_chat_target_sched(s, inst, &target_name).await;
        if !checked || ok {
            verified = true;
            break;
        }
        last_detail = detail;
        if let Some(pt) = click_point { excluded_points.push(pt); }
        crate::journal::append_instance(&inst.id, &format!("[sched] 第 {locate_attempt} 轮定位未进入目标会话：{last_detail}（尚未输入任何内容，无双发风险）"));
        if locate_attempt < 2 {
            escape_if_search_focused(inst).await;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }
    if !verified {
        escape_if_search_focused(inst).await;
        let detail = format!("{last_detail}（已重试定位仍未进入目标会话，未发送任何内容）");
        crate::journal::append_instance(&inst.id, &format!("[sched] 已取消：{detail}"));
        return fail(detail, true);
    }

    // 5) 聚焦输入 → 粘贴 → 回车 → 指纹核对上屏（最多两次尝试）
    let mut sent_ok = false;
    let mut send_note = String::new();
    let mut last_ratio = -1.0;
    for attempt in 1..=2 {
        if attempt > 1 {
            crate::journal::append_instance(&inst.id, "[sched] 第 2 次尝试：重新聚焦输入框后再发送");
        }
        let input_focused = focus_chat_input(&inst.container_name, inst.kind()).await;
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        // 【S3 输入框非空中止】要求 focused 才算草稿（未聚焦=树污染，见 atspi::DraftGate）
        if let Some(tree) = atspi::read_window_tree(inst).await {
            match atspi::draft_gate_from_tree(&tree) {
                atspi::DraftGate::Draft(leftover) => {
                    let head: String = leftover.chars().take(10).collect();
                    crate::journal::append_instance(
                        &inst.id,
                        &format!("[sched] 输入框有未发送的草稿（{}字「{head}」），已中止定时发送", leftover.chars().count()),
                    );
                    return fail("输入框已有草稿内容，为避免把草稿连同定时消息一起发出，本次已中止；请到桌面确认处理后再试。", false);
                }
                atspi::DraftGate::NotFocused => {
                    crate::journal::append_instance(&inst.id, "[sched] 输入框树未聚焦，跳过草稿检查");
                }
                _ => {}
            }
        }
        let before_fp = capture_chat_fingerprint(&inst.container_name).await;
        if paste_text_in_instance(inst, &content).await.is_err() {
            return fail("粘贴失败：无法写入输入框", false);
        }
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        let _ = key_in_instance(inst, "Return").await;
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        let after_fp1 = capture_chat_fingerprint(&inst.container_name).await;
        let mut ratio = match (&before_fp, &after_fp1) {
            (Some(b), Some(a)) => fingerprint_diff(b, a),
            _ => -1.0,
        };
        if (0.0..=0.01).contains(&ratio) {
            tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
            if let Some(after_fp2) = capture_chat_fingerprint(&inst.container_name).await {
                if let Some(b) = &before_fp {
                    ratio = fingerprint_diff(b, &after_fp2);
                }
            }
        }
        last_ratio = ratio;
        sent_ok = ratio > 0.01;
        // 指纹不可用 ≠ 没上屏：用控件树兜底（本条正文出现在消息列表末尾才算）
        if ratio < 0.0 {
            if let Some(tree) = atspi::read_window_tree(inst).await {
                if atspi::message_on_screen_from_tree(&tree, &content) {
                    sent_ok = true;
                    send_note = "，指纹不可用，控件树核对已确认上屏".into();
                }
            }
        }
        send_note = format!(
            "输入框聚焦{}{}",
            if input_focused { "成功" } else { "未确认" },
            if ratio >= 0.0 {
                format!("，画面差异={:.1}%{}", ratio * 100.0, if sent_ok { "，已确认上屏" } else { "，未检出新消息" })
            } else if send_note.is_empty() {
                "，指纹不可用".into()
            } else {
                send_note.clone()
            }
        );
        crate::journal::append_instance(&inst.id, &format!("[sched] 发送尝试 {attempt}：{}", if sent_ok { "已确认上屏".to_string() } else { format!("未确认上屏（{send_note}）") }));
        // 成功即退出（防双发回归锁）；指纹不可用同样退出交人工核对（重试有重复发送风险）
        if !should_retry_after_send(sent_ok, ratio) {
            break;
        }
    }
    let mut result_task = task.clone();
    if task["mode"].as_str().unwrap_or("fixed") == "live" && sent_ok {
        result_task["lastContent"] = json!(content);
    }
    crate::journal::append_instance(
        &inst.id,
        &format!("[sched] {} → {}（{send_note}）", if sent_ok { "已发送" } else { "未确认发送" }, target_name),
    );
    if !sent_ok {
        // 已进入粘贴/回车阶段，可能已上屏但指纹不可用 → 一律不可自动重试，防双发。
        return fail(if last_ratio < 0.0 {
            "无法确认消息是否上屏（画面指纹不可用）。为避免假成功本次记为失败；请先在聊天记录里核对，未收到再手动重发。"
        } else {
            "消息未确认上屏（输入框焦点未落上，重试仍失败）。为避免假成功本次记为失败，请手动重发或在面板重试。"
        }, false);
    }
    // 可解释性：定时发送同样进「回复记录」（source=sched，前端可见可筛）
    s.ai_history.push_history(
        &inst.id,
        json!({
            "id": uuid::Uuid::new_v4().to_string(),
            "at": chrono::Utc::now().timestamp_millis(),
            "contact": target_name,
            "chatType": if task["chatType"].as_str() == Some("group") { "group" } else { "direct" },
            "speaker": "",
            "message": format!("定时任务触发（{}）", task["time"].as_str().unwrap_or("")),
            "context": [],
            "reply": content,
            "reason": "",
            "status": "sent",
            "tagged": false,
            "tagText": "",
            "source": "sched",
        }),
    );
    crate::journal::append_panel("INFO", &format!("[hist] sched 已落库：contact={target_name}"));
    json!({ "ok": true, "detail": format!("已发送给「{target_name}」"), "sent": content })
}

/// 调度 tick：遍历全部应用，对到期任务领取触发槽并执行（对齐 Node scheduledTick）。
pub async fn scheduled_tick(s: &AppState) {
    for inst in s.apps.list() {
        let tasks: Vec<Value> = s
            .ai_app
            .scheduled_all(&inst.id)
            .into_iter()
            .filter(|t| t["enabled"].as_bool().unwrap_or(false))
            .collect();
        if tasks.is_empty() {
            continue;
        }
        let now = crate::zwtime::now();
        for mut task in tasks {
            let tid = task["id"].as_str().unwrap_or("").to_string();
            // 发送前失败（定位/核对/窗口未就绪）在同一 30 分钟窗口内做有限补偿重试；
            // 已领取 lastFiredKey 不会重复首轮触发。
            let retry_key = retry_due_key(&task, now);
            let (key, missed) = if retry_key.is_some() {
                (retry_key, false)
            } else {
                due_fire_key(&mut task, now)
            };
            let Some(key) = key else {
                // 错过窗口的标记也要落盘（防反复评估）
                if missed {
                    s.ai_app.scheduled_mark_fired(&inst.id, &tid, task["lastFiredKey"].as_str().unwrap_or(""));
                    s.ai_app.scheduled_record_run(&inst.id, &tid, false, "已错过发送时间（超 30 分钟）", None, false);
                }
                continue;
            };
            let attempt = task["lastRun"].as_object()
                .and_then(|r| r.get("attempt"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                + 1;
            // 先领取去重槽，执行结果随后覆盖
            s.ai_app.scheduled_mark_fired(&inst.id, &tid, &key);
            // 外层超时护栏：单次发送（含 live 内容生成 + 定位 + 发送核对）最多 150s，
            // 绝不无限挂起占住调度器；任何一步内部已有 30s(bollard)/30-120s(LLM) 超时。
            let guarded = tokio::time::timeout(
                std::time::Duration::from_secs(150),
                run_scheduled_send(s, &inst, &task, false),
            )
            .await;
            match guarded {
                Ok(r) if r["ok"].as_bool().unwrap_or(false) => {
                    let detail = r["detail"].as_str().unwrap_or("");
                    let sent = r["sent"].as_str();
                    s.ai_app.scheduled_record_run(&inst.id, &tid, true, detail, sent, false);
                    if task["repeat"].as_str().unwrap_or("once") == "once" {
                        s.ai_app.scheduled_update(&inst.id, &tid, &json!({ "enabled": false })).ok();
                    }
                    crate::journal::append_instance(&inst.id, &format!("[sched] 完成（第 {attempt} 次）：{detail}"));
                }
                Ok(r) => {
                    let detail = r["detail"].as_str().unwrap_or("").to_string();
                    let retryable = r["retryable"].as_bool().unwrap_or(false);
                    s.ai_app.scheduled_record_run(&inst.id, &tid, false, &detail, None, retryable);
                    crate::journal::append_instance(&inst.id, &format!("[sched] 失败（第 {attempt} 次{}）：{detail}",
                        if retryable { "，60s 后自动补偿重试" } else { "" }));
                }
                Err(_) => {
                    let detail = "定时发送超时（>150s），已中止本次执行".to_string();
                    s.ai_app.scheduled_record_run(&inst.id, &tid, false, &detail, None, false);
                    crate::journal::append_instance(&inst.id, &format!("[sched] 失败：{detail}"));
                }
            }
        }
    }
}

/// 启动定时发送调度器（30s tick；reentrancy 防重叠——一轮发送可达 30-60s）。
pub fn start_scheduled_scheduler(s: std::sync::Arc<AppState>) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            crate::loops::beat("sched");
            crate::loops::heartbeat_line("sched");
            // 上一轮未结束则跳过本轮（对齐 reentrancyGuard）
            if SCHED_BUSY.lock().unwrap_or_else(|e| e.into_inner()).len() > 0 {
                continue;
            }
            let _ = scheduled_tick(s.as_ref()).await;
        }
    });
    crate::journal::append_panel("INFO", "[sched] 定时发送调度已启用（30s tick）");
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— dueFireKey 触发判定 ——
    fn base_task(repeat: &str) -> Value {
        json!({
            "id": "t1", "enabled": true, "repeat": repeat, "time": "08:00",
            "target": "爸", "chatType": "direct", "mode": "fixed", "content": "早安",
        })
    }

    fn local_at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> chrono::DateTime<chrono::FixedOffset> {
        chrono::NaiveDateTime::parse_from_str(&format!("{y}-{mo:02}-{d:02}T{h:02}:{mi:02}:00"), "%Y-%m-%dT%H:%M:%S")
            .unwrap()
            .and_local_timezone(crate::zwtime::tz())
            .single()
            .unwrap()
    }

    #[test]
    fn due_fire_uses_configured_wall_clock_not_utc() {
        // 时区回归锁：容器 Local 曾为 UTC（alpine 无 tzdata），07:00 任务在北京 15:01 误触发。
        // 现统一走 zwtime（ZW_SCHED_TZ，默认 +08:00）墙上时钟。
        let mut t = base_task("daily");
        t["time"] = json!("07:00");
        assert_eq!(due_fire_key(&mut t, local_at(2026, 12, 11, 7, 1)).0, Some("2026-12-11".to_string()));
        let mut t2 = base_task("daily");
        t2["time"] = json!("07:00");
        let (key, _) = due_fire_key(&mut t2, local_at(2026, 12, 11, 15, 1));
        assert_eq!(key, None, "15:01（旧 UTC 时钟下的 07:01）绝不能再算作 07:00 的触发点");
        assert_eq!(t2["lastFiredKey"], "2026-12-11", "超窗应仅标记过期，不补发");
    }

    #[test]
    fn due_fire_once_in_window() {
        let now = local_at(2026, 12, 7, 8, 10);
        let mut t = base_task("once");
        t["date"] = json!("2026-12-07");
        assert_eq!(due_fire_key(&mut t, now), (Some("2026-12-07T08:00".to_string()), false));
        // 已领取（lastFiredKey 相同）→ 不重复触发
        t["lastFiredKey"] = json!("2026-12-07T08:00");
        assert_eq!(due_fire_key(&mut t, now), (None, false));
    }

    #[test]
    fn due_fire_once_missed_window_marks() {
        let now = local_at(2026, 12, 7, 9, 0); // 超 30 分钟
        let mut t = base_task("once");
        t["date"] = json!("2026-12-07");
        assert_eq!(due_fire_key(&mut t, now), (None, true), "错过窗口应返回 miss 标记");
        assert_eq!(t["lastFiredKey"], "2026-12-07T08:00", "错过窗口标记 lastFiredKey 防止反复评估");
    }

    #[test]
    fn due_fire_daily_window() {
        let now = local_at(2026, 12, 7, 8, 5);
        let mut t = base_task("daily");
        assert_eq!(due_fire_key(&mut t, now), (Some("2026-12-07".to_string()), false));
        t["lastFiredKey"] = json!("2026-12-07");
        assert_eq!(due_fire_key(&mut t, now), (None, false));
        // 窗口前不触发
        let early = local_at(2026, 12, 7, 7, 30);
        let mut t2 = base_task("daily");
        assert_eq!(due_fire_key(&mut t2, early), (None, false));
    }

    #[test]
    fn due_fire_weekly_matches_weekday() {
        // 2026-12-07 是周一
        let now = local_at(2026, 12, 7, 8, 5);
        let mut t = base_task("weekly");
        t["weekday"] = json!(1); // 周一
        assert_eq!(due_fire_key(&mut t, now), (Some("2026-12-07".to_string()), false));
        // 周三(3)的任务在周一不触发
        let mut t2 = base_task("weekly");
        t2["weekday"] = json!(3);
        assert_eq!(due_fire_key(&mut t2, now), (None, false));
    }

    #[test]
    fn due_fire_disabled_never() {
        let now = local_at(2026, 12, 7, 8, 5);
        let mut t = base_task("daily");
        t["enabled"] = json!(false);
        assert_eq!(due_fire_key(&mut t, now), (None, false));
    }

    // —— extract_json_object 复用自 auto_reply ——
    #[test]
    fn locate_prompt_json_extraction() {
        let out = r#"好的 {"candidates":[{"name":"工作群","section":"群聊","x":120,"y":340}]} 完成"#;
        let raw = crate::auto_reply::extract_json_object(out).unwrap();
        let j: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(j["candidates"][0]["section"], "群聊");
    }

    // —— 双发回归锁（2026-12 线上事故：07:00 任务成功上屏后又跑第二轮重粘贴，消息发了两条）——
    #[test]
    fn sent_ok_never_retries_second_attempt() {
        assert!(!should_retry_after_send(true, 0.5), "已确认上屏绝不能进第二轮");
        assert!(!should_retry_after_send(true, -1.0), "指纹不可用但树已兜底确认上屏 → 同样不重试");
    }

    #[test]
    fn fingerprint_unavailable_stops_for_manual_check() {
        assert!(!should_retry_after_send(false, -1.0), "指纹不可用且未确认 → 停，交人工核对");
    }

    #[test]
    fn unconfirmed_with_fingerprint_retries_once() {
        assert!(should_retry_after_send(false, 0.004), "有指纹差异但未过阈值 → 允许第 2 次");
        assert!(should_retry_after_send(false, 0.0), "画面无变化（未发出去）→ 允许第 2 次");
    }

    // —— 12-28 早间事故回归锁：搜索底部联想项误点 + 一次性 fail-closed ——
    fn hit(name: &str, x: i64, y: i64, exact: bool, section: &str) -> atspi::SearchHit {
        atspi::SearchHit {
            name: name.into(), point: atspi::TreePoint { x, y }, exact, section: section.into(),
        }
    }
    fn window_tree() -> atspi::AtspiTree {
        // 1655x1080，可信底部 y = 778
        serde_json::from_str(r#"{"ok":true,"apps":[{"name":"wechat","windows":[{"role":"frame","name":"微信","states":["showing"],"bounds":[0,0,1655,1080],"children":[]}]}]}"#).unwrap()
    }

    #[test]
    fn pick_search_hit_rejects_bottom_network_result() {
        let t = window_tree();
        let cands = vec![hit("小宝贝", 233, 939, true, "搜索结果")];
        assert!(matches!(pick_search_hit(&t, &cands, &[]), SearchPick::Untrusted), "底部联想区 y=939 不可点");
    }

    #[test]
    fn pick_search_hit_prefers_chat_section_and_excludes_last_bad_point() {
        let t = window_tree();
        let cands = vec![
            hit("小宝贝", 233, 136, false, "群聊"),
            hit("小宝贝", 233, 939, true, "搜索结果"),
        ];
        assert!(matches!(pick_search_hit(&t, &cands, &[]), SearchPick::Point((233, 136))));
        // 第一轮点错 (233,136) 后，第二轮排除该点，不得原地踏步
        assert!(matches!(pick_search_hit(&t, &cands, &[(233, 136)]), SearchPick::Untrusted));
    }

    #[test]
    fn pick_search_hit_collapses_duplicate_rows_and_flags_ambiguous() {
        let t = window_tree();
        let same = vec![hit("小宝贝♚", 233, 136, true, "联系人"), hit("小宝贝♚", 233, 196, true, "联系人")];
        assert!(matches!(pick_search_hit(&t, &same, &[]), SearchPick::Point((233, 136))));
        let diff = vec![hit("小宝贝群", 233, 136, true, "群聊"), hit("小宝贝", 233, 196, true, "联系人")];
        assert!(matches!(pick_search_hit(&t, &diff, &[]), SearchPick::Ambiguous(_)));
    }

    #[test]
    fn retry_due_key_allows_only_pre_send_failures_within_window() {
        let now = local_at(2026, 12, 28, 7, 1);
        let mut t = base_task("daily");
        t["time"] = json!("07:00");
        t["lastFiredKey"] = json!("2026-12-28");
        // 发送前失败，60s 后 → 允许补偿
        t["lastRun"] = json!({ "at": now.timestamp_millis() - 60_000, "ok": false, "detail": "未进入会话", "retryable": true, "attempt": 1 });
        assert_eq!(retry_due_key(&t, now), Some("2026-12-28".into()));
        // 间隔不足 60s → 不重试
        t["lastRun"]["at"] = json!(now.timestamp_millis() - 10_000);
        assert_eq!(retry_due_key(&t, now), None);
        // 已进入粘贴/回车阶段（false）→ 永不重试（防双发）
        t["lastRun"]["at"] = json!(now.timestamp_millis() - 90_000);
        t["lastRun"]["retryable"] = json!(false);
        assert_eq!(retry_due_key(&t, now), None);
        // 已达最大尝试次数 → 不重试
        t["lastRun"]["retryable"] = json!(true);
        t["lastRun"]["attempt"] = json!(MAX_SCHED_ATTEMPTS);
        assert_eq!(retry_due_key(&t, now), None);
        // 超过 30 分钟窗口 → 不重试
        t["lastRun"]["attempt"] = json!(1);
        assert_eq!(retry_due_key(&t, local_at(2026, 12, 28, 7, 31)), None);
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("sched.SCHED_BUSY", || SCHED_BUSY.try_lock().is_err()); }

#[cfg(test)]
mod esc_state_tests {
    use super::*;

    #[test]
    fn self_opened_allows_and_unopened_denies() {
        let id = "esc-unit-app";
        clear_search_opened(id);
        assert!(!SEARCH_SELF_OPENED.lock().unwrap().contains(id), "初始无状态位");
        mark_search_opened(id);
        assert!(SEARCH_SELF_OPENED.lock().unwrap().contains(id), "开搜索后置位");
        // 状态位 true + 浮层在 + 非阅读 → 允许（功能回归路径）
        assert!(atspi::escape_permit(false, true, true));
        // 状态位 false（任何"疑似"）→ 拒绝（零干扰路径）
        assert!(!atspi::escape_permit(false, false, true));
        // 阅读态一票否决
        assert!(!atspi::escape_permit(true, true, true));
        clear_search_opened(id);
        assert!(!SEARCH_SELF_OPENED.lock().unwrap().contains(id), "收尾必须清位");
    }
}
