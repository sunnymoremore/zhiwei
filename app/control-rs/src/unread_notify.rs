//! 未读通知：轮询各微信应用的未读红点并通过 SSE 推送状态变化（无→有）。
//! 对齐 Node ai/unreadNotify.ts。默认关（ZW_UNREAD_NOTIFY=1 作为旧部署的默认值）；
//! 总开关面板可切、持久化，轮询器常驻每轮动态读开关——面板点一下即生效，无需重启。
//! 只推「有没有未读」布尔 + 红点数，绝不推聊天内容。
use crate::adaptive_poll::{AdaptiveController, PollOutcome, resolve_profile};
use crate::ai_settings::AiSettings;
use crate::apps::AppRecord;
use crate::llm::ModelConn;
use crate::state::AppState;
use crate::unread_probe::probe_unread;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::broadcast;

const OFFICIAL_TTL_MS: i64 = 10 * 60_000; // 一批红点至多缓存 10 分钟后重判

struct NotifyInner {
    /// 每 app 一个广播通道（SSE 订阅者）。
    clients: HashMap<String, Vec<broadcast::Sender<Value>>>,
    /// 每 app 最近观测的未读态（无→有 转换检测 + SSE 初始快照）。
    last_state: HashMap<String, bool>,
    /// 公众号过滤判定缓存：{ badges, official, at }。
    official_cache: HashMap<String, (i64, Option<bool>, i64)>,
}

static NOTIFY: OnceLock<Mutex<NotifyInner>> = OnceLock::new();
/// 自适应状态（admin API 读 / 配置变更后重置）。
pub static ADAPTIVE: OnceLock<AdaptiveController> = OnceLock::new();

fn notify() -> &'static Mutex<NotifyInner> {
    NOTIFY.get_or_init(|| {
        Mutex::new(NotifyInner { clients: HashMap::new(), last_state: HashMap::new(), official_cache: HashMap::new() })
    })
}

pub fn adaptive() -> &'static AdaptiveController {
    ADAPTIVE.get_or_init(AdaptiveController::default)
}

fn inner() -> std::sync::MutexGuard<'static, NotifyInner> {
    notify().lock().unwrap_or_else(|e| e.into_inner())
}

/// 未读检测是否开（动态读面板设置；env 只提供默认值）。
pub fn is_unread_enabled(settings: &AiSettings) -> bool {
    settings.unread_notify_get().get("enabled").and_then(|v| v.as_bool()).unwrap_or(false)
}

/// 当前轮询间隔秒（动态）。
pub fn current_poll_sec(settings: &AiSettings) -> i64 {
    settings.unread_notify_get().get("pollSec").and_then(|v| v.as_i64()).unwrap_or(30)
}

/// 读某 app 当前缓存的未读态（SSE 连接时的初始快照）。
pub fn current_unread(id: &str) -> bool {
    inner().last_state.get(id).copied().unwrap_or(false)
}

/// 加 SSE 订阅者：立即推当前态快照，此后由轮询器驱动变化事件。
/// 返回 (Receiver, 取消句柄句数)——Receiver 由 SSE 流消费。
pub fn add_sse_client(id: &str, currently_unread: bool) -> broadcast::Receiver<Value> {
    let (tx, rx) = broadcast::channel(16);
    {
        let mut g = inner();
        g.clients.entry(id.to_string()).or_default().push(tx.clone());
    }
    let _ = tx.send(json!({ "instanceId": id, "hasUnread": currently_unread, "at": chrono::Utc::now().timestamp_millis() }));
    rx
}

/// 推未读状态变化给某 app 的全部订阅者。
fn broadcast_to(id: &str, has_unread: bool, badges: i64) {
    let msg = json!({ "instanceId": id, "hasUnread": has_unread, "badges": badges, "at": chrono::Utc::now().timestamp_millis() });
    let mut g = inner();
    if let Some(senders) = g.clients.get_mut(id) {
        senders.retain(|tx| tx.send(msg.clone()).is_ok());
        senders.retain(|tx| tx.receiver_count() > 0);
    }
}

/// 公众号判定的前置条件：开启「忽略公众号/服务号」且存在可用视觉模型（非 ocr）。
/// 对齐 Node `isUnreadSessionOfficial` 的 `!cfg.ignoreOfficial || !cfg.apiKey || /ocr/i.test(cfg.model)`。
fn official_check_conn(state: &AppState, inst: &AppRecord) -> Option<ModelConn> {
    let cfg = state.ai_app.config_get(&inst.id);
    if !cfg.get("ignoreOfficial").and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    let conn = crate::llm::resolve_model_conn(&state.ai_settings, &state.ai_app, &inst.id, "vision")?;
    if conn.model.to_lowercase().contains("ocr") {
        return None;
    }
    Some(conn)
}

/// 解析「最靠上带红点会话是否为公众号」的 YES/NO 回答。
/// 只有明确 YES 且不含 NO 才判 true；NO 或含糊一律 Some(false)（照常提醒，宁可错报不漏报）。
fn parse_official_answer(text: &str) -> Option<bool> {
    let upper = text.to_uppercase();
    let has_word = |word: &str| upper.split(|c: char| !c.is_ascii_alphabetic()).any(|w| w == word);
    let yes = has_word("YES");
    let no = has_word("NO");
    Some(yes && !no)
}

/// 公众号判定钩子：对齐 Node `isUnreadSessionOfficial`（P6b-3c）。
/// 只在 AI 已配置且 none→有 转换时判一次；看带红色未读角标会话里位置最靠上的那一个，
/// 是公众号/服务号/订阅号则抑制本次提醒。引擎未就绪或截图/模型失败返回 None
/// （失败一律按「不是公众号」处理——宁可错报不漏报）。
async fn is_unread_session_official(state: &AppState, inst: &AppRecord) -> Option<bool> {
    let conn = official_check_conn(state, inst)?;
    let cmd = [
        crate::auto_reply::x_prelude(),
        "xwd -root -silent -out /tmp/.zw_off.xwd 2>/dev/null || exit 3".into(),
        "ffmpeg -y -loglevel error -i /tmp/.zw_off.xwd -vf \"crop=256:ih:0:0,scale=512:-2\" -f image2pipe -vcodec png pipe:1 2>/dev/null || exit 4".into(),
        "rm -f /tmp/.zw_off.xwd".into(),
    ]
    .join("\n");
    let png = crate::docker_shared::exec_capture_binary(&inst.container_name, &["bash", "-c", &cmd], "abc").await.ok()?;
    let prompt = "这是微信桌面端会话列表截图。看带红色未读数角标的会话里位置最靠上的那一个，判断它是不是公众号、服务号或订阅号（而不是普通好友或群聊）。只回答 YES 或 NO，不要别的。";
    let answer = crate::llm::chat_completion(&conn, prompt, Some(&png), false, None).await.ok()?;
    parse_official_answer(&answer)
}

/// 立即探测指定 app 并广播（前端「检查未读」按钮手动触发）。
pub async fn poll_once(state: &AppState, inst: &AppRecord) -> Value {
    let r = probe_unread(inst).await;
    let id = &inst.id;
    let prev = current_unread(id);
    let mut effective = r["hasUnread"].as_bool().unwrap_or(false);
    let badges = r["badges"].as_i64().unwrap_or(0);

    // 无→有 转换：公众号过滤（引擎未就绪时恒判 false，仍提醒）。
    if !prev && effective {
        let cached = {
            let g = inner();
            g.official_cache.get(id).cloned()
        };
        let official = match cached {
            Some((b, o, at)) if b == badges && chrono::Utc::now().timestamp_millis() - at < OFFICIAL_TTL_MS => o,
            _ => {
                let o = is_unread_session_official(state, inst).await;
                inner().official_cache.insert(id.clone(), (badges, o, chrono::Utc::now().timestamp_millis()));
                o
            }
        };
        if official == Some(true) {
            effective = false;
        }
    }
    if !r["hasUnread"].as_bool().unwrap_or(false) {
        inner().official_cache.remove(id); // 红点归零清缓存，下一批重新判（对齐 Node；抑制提醒时保留缓存避免反复调模型）
    }

    inner().last_state.insert(id.clone(), effective);
    // 只在真实状态变化时广播：红点持续期不重复响铃；消失时推一次让前端撤铃。
    if prev != effective {
        broadcast_to(id, effective, if effective { badges } else { 0 });
    }
    // 返回值保持真实红点态（供 config 查询），广播带过滤后的生效值。
    json!({ "hasUnread": r["hasUnread"], "badges": badges, "error": r.get("error").cloned().unwrap_or(Value::Null) })
}

/// 后台轮询器：定时器常驻但每轮动态读开关——面板开/关即时生效。
/// 间隔也动态读：5s 心跳 + 距上次实际探测的累计时间决定是否运行。
/// 只查 wechat 应用；有界并发（4）探测，通知延迟不随应用数增长。
pub fn start_unread_poller(state: Arc<crate::state::AppState>) {
    tokio::spawn(async move {
        let last_run: Mutex<HashMap<String, i64>> = Mutex::new(HashMap::new());
        // 启动等一轮再开始，避开面板启动高峰。
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            crate::loops::beat("unread");
            crate::loops::heartbeat_line("unread");
            if !is_unread_enabled(&state.ai_settings) {
                continue;
            }
            let poll_sec = current_poll_sec(&state.ai_settings);
            let adaptive_cfg = state.ai_settings.adaptive_poll_get();
            let adaptive_on = adaptive_cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
            let profile = resolve_profile(adaptive_cfg.get("profile").and_then(|v| v.as_str()));
            let now = chrono::Utc::now().timestamp_millis();
            let mut eligible: Vec<AppRecord> = Vec::new();
            for inst in state.apps.list() {
                if inst.kind() != "wechat" {
                    continue;
                }
                let wait = if adaptive_on { adaptive().wait_for(&inst.id, poll_sec as f64) } else { poll_sec * 1000 };
                let last = last_run.lock().unwrap_or_else(|e| e.into_inner()).get(&inst.id).copied().unwrap_or(0);
                if now - last < wait {
                    continue;
                }
                last_run.lock().unwrap_or_else(|e| e.into_inner()).insert(inst.id.clone(), now);
                eligible.push(inst);
            }
            // 有界并发 4 探测
            for chunk in eligible.chunks(4) {
                let mut jobs = Vec::new();
                for inst in chunk {
                    let state = state.clone();
                    let inst = inst.clone();
                    jobs.push(tokio::spawn(async move {
                        let r = poll_once(&state, &inst).await;
                        if adaptive_on {
                            let err = r.get("error").map(|v| !v.is_null()).unwrap_or(false);
                            let outcome = if err {
                                PollOutcome::Error
                            } else if r["hasUnread"].as_bool().unwrap_or(false) {
                                PollOutcome::Hit
                            } else {
                                PollOutcome::Miss
                            };
                            let app_id = inst.id.clone();
                            adaptive().feedback(&app_id, outcome, poll_sec as f64, &profile, Some(&|msg| {
                                crate::journal::append_instance(&app_id, msg);
                            }));
                        }
                    }));
                }
                for j in jobs {
                    let _ = j.await;
                }
            }
        }
    });
}

/// admin API 读某 app 的自适应状态（P6b-3c 起随前端展示启用）。
#[allow(dead_code)]
pub fn adaptive_snapshot(id: &str, poll_sec: i64) -> Value {
    adaptive().snapshot(id, poll_sec as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_fixture(tag: &str) -> Arc<AppState> {
        let path = std::env::temp_dir().join(format!("zw-unread-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let config = crate::config::Config::with_data_dir(path);
        let sessions = crate::sessions::SessionStore::new(config.sessions_file(), 30 * 86_400_000);
        let users = crate::users::UserStore::from_accounts(vec![
            crate::users::UserStore::make_test_account("admin", "test-secret-pw", "admin"),
        ]);
        let apps = crate::apps::AppStore::from_apps(vec![]);
        Arc::new(AppState::new(sessions, users, apps, 30).with_log_file(config.log_file()))
    }

    fn inst_fixture(id: &str) -> AppRecord {
        serde_json::from_value(json!({
            "id": id, "name": "微信", "containerName": "zhiwei-app-pt1", "volumeName": "zhiwei-data-pt1",
            "kasmUser": "u1", "kasmPassword": "deadbeef", "createdBy": "test",
            "createdAt": "2026-01-01T00:00:00.000Z"
        }))
        .unwrap()
    }

    #[test]
    fn parse_official_answer_only_explicit_yes_suppresses() {
        assert_eq!(parse_official_answer("YES"), Some(true));
        assert_eq!(parse_official_answer("  yes.\n"), Some(true));
        assert_eq!(parse_official_answer("NO"), Some(false));
        assert_eq!(parse_official_answer("YES 或 NO"), Some(false), "同时出现 YES/NO 时按不抑制处理");
        assert_eq!(parse_official_answer("这是一个公众号"), Some(false), "含糊回答不抑制，宁可错报不漏报");
        assert_eq!(parse_official_answer(""), Some(false));
    }

    #[test]
    fn official_check_conn_requires_ignore_official_and_vision_model() {
        let state = state_fixture("official-gate");
        let inst = inst_fixture("og1");
        assert!(official_check_conn(&state, &inst).is_none(), "未开忽略公众号时不判");

        state.ai_app.config_save(&inst.id, &json!({ "ignoreOfficial": true })).unwrap();
        assert!(official_check_conn(&state, &inst).is_none(), "未配视觉模型时不判");

        state.ai_app.config_save(&inst.id, &json!({
            "baseURL": "https://example.invalid/v1", "apiKey": "test-key", "model": "gpt-4o-mini"
        })).unwrap();
        let conn = official_check_conn(&state, &inst).expect("应解析出视觉连接");
        assert_eq!(conn.model, "gpt-4o-mini");

        state.ai_app.config_save(&inst.id, &json!({ "model": "ocr-local" })).unwrap();
        assert!(official_check_conn(&state, &inst).is_none(), "ocr 模型不做语义判定");
    }

    #[test]
    fn current_unread_defaults_false() {
        let key = format!("t-{}", std::process::id());
        assert!(!current_unread(&key));
    }

    #[test]
    fn sse_client_receives_initial_snapshot() {
        let key = format!("sse-{}", chrono::Utc::now().timestamp_nanos_opt().unwrap());
        let mut rx = add_sse_client(&key, true);
        let msg = rx.try_recv().expect("应有初始快照");
        assert_eq!(msg["instanceId"], key);
        assert_eq!(msg["hasUnread"], true);
    }

    #[test]
    fn broadcast_only_reaches_same_app() {
        let key = format!("bc-{}", chrono::Utc::now().timestamp_nanos_opt().unwrap());
        let mut rx = add_sse_client(&key, false);
        assert!(rx.try_recv().is_ok(), "初始快照");
        broadcast_to(&key, true, 3);
        assert!(rx.try_recv().is_ok(), "变化广播");
        broadcast_to("别的app", true, 1);
        assert!(rx.try_recv().is_err(), "其它 app 的广播不串台");
    }

    #[tokio::test]
    async fn poll_once_updates_state() {
        let state = state_fixture("poll-once");
        let inst = inst_fixture("pt1");
        let r = poll_once(&state, &inst).await;
        // 无 docker 环境：探测失败 → hasUnread=false + error，但状态仍落 lastState
        assert_eq!(r["hasUnread"], false);
        assert!(!current_unread("pt1"));
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("unread.NOTIFY+ADAPTIVE", || { (NOTIFY.get().map(|m| m.try_lock().is_err()).unwrap_or(false)) || ADAPTIVE.get().map(|a| a.probe_held()).unwrap_or(false) }); }
