//! 后台循环可观测性：last-tick 注册表 + 低频存活心跳 + panic→journal。
//!
//! 背景（2026-12-11~14）：旧容器多个后台循环先后**静默僵死**（ai-reply 02:16 后无输出、
//! link-open 08:47 后无输出、sched 12-13 起 07:00 不触发），新容器 link-open 又因字节切片
//! panic 当场死——但 panic 只进 stdout（随容器销毁即丢），循环停摆对日志完全隐形。本模块补齐：
//! 1. 每个循环每轮 `beat(name)`（无论门控是否跳过，只要循环体在动就算存活）；
//! 2. 低频 `[hb]` 存活行（默认 10 分钟一条，防刷屏；看门狗线程重启后也会补发）；
//! 3. 全局 panic hook：任何 tokio 任务的 panic 落进面板 journal（stderr 原样保留）；
//! 4. 供 watchdog OS 线程的 `watch_pass()`：某循环超过阈值没有 tick → journal WARN。
//!    **只告警不自愈**（保守：先积累观测样本，误报代价低；自动重启另行评估）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

/// 心跳 journal 行的最小间隔（10 分钟，含启动首条）。
pub const HB_LINE_MS: i64 = 600_000;
/// 循环停摆判定阈值：远大于任何循环的 tick 周期（最慢 sched 30s，自适应上限 150s），保守取 10 分钟。
pub const STALL_MS: i64 = 600_000;

/// 阶段名全局表：set_stage 存下标（AtomicUsize），停摆 WARN 直接报"卡在哪个阶段"。
/// 新增长度须同步 STAGE_MAX；越界回落 usize::MAX（显示 unknown）。
pub const STAGES: &[&str] = &[
    "tick", "gate", "wait", "round-spawn", "probe", "红点枚举", "点击", "预检", "LLM",
    "发送", "收尾", "feedback", "join", "skipped",
];
const STAGE_NONE: usize = usize::MAX;

struct Entry {
    last_ms: AtomicI64,
    rounds: AtomicU64,
    last_line_ms: AtomicI64,
    last_warn_ms: AtomicI64,
    stage: AtomicUsize,
}

impl Default for Entry {
    fn default() -> Self {
        // last_ms 初始化为"现在"：新注册（含重启后）先给一个周期的宽限，避免开机瞬时报停摆。
        Entry {
            last_ms: AtomicI64::new(now_ms()),
            rounds: AtomicU64::new(0),
            last_line_ms: AtomicI64::new(0),
            last_warn_ms: AtomicI64::new(0),
            stage: AtomicUsize::new(STAGE_NONE),
        }
    }
}

static LOOPS: LazyLock<Mutex<HashMap<&'static str, Entry>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 循环每轮开头调用：推进注册表。锁竞争极短（纯 atomic 更新）。
pub fn beat(name: &'static str) {
    if let Ok(mut g) = LOOPS.lock() {
        let e = g.entry(name).or_default();
        e.last_ms.store(now_ms(), Ordering::Relaxed);
        e.rounds.fetch_add(1, Ordering::Relaxed);
    }
}

/// 记录当前执行阶段（非阻塞，锁窗口极短；停摆现场由 watch_pass 读出并写入告警）。
pub fn set_stage(name: &'static str, stage: &'static str) {
    let idx = STAGES.iter().position(|s| *s == stage).unwrap_or(usize::MAX);
    if let Ok(g) = LOOPS.lock() {
        if let Some(e) = g.get(name) {
            e.stage.store(idx, Ordering::Relaxed);
        }
    }
}

/// 当前阶段名（供超时/告警文案复用）。
pub fn stage_of(name: &'static str) -> String {
    LOOPS.lock().ok().and_then(|g| g.get(name).and_then(|e| {
        let i = e.stage.load(Ordering::Relaxed);
        STAGES.get(i).copied().map(str::to_string)
    })).unwrap_or_else(|| "unknown".to_string())
}

/// 低频 `[hb]` 存活行：距上次落行 ≥HB_LINE_MS 才写；写前把 last_line_ms 提前，防并发重复。
pub fn heartbeat_line(name: &'static str) {
    let now = now_ms();
    if let Ok(g) = LOOPS.lock() {
        if let Some(e) = g.get(name) {
            let prev = e.last_line_ms.load(Ordering::Relaxed);
            if prev != 0 && now - prev < HB_LINE_MS {
                return;
            }
            e.last_line_ms.store(now, Ordering::Relaxed);
            crate::journal::append_panel("INFO", &format!("[hb] {name} 存活 · tick#{}", e.rounds.load(Ordering::Relaxed)));
        }
    }
}

/// 供看门狗线程周期调用：对停摆的循环写 WARN（同一循环最长 10 分钟一条）。返回本轮告警文本（单测用）。
pub fn watch_pass(now: i64, stall_ms: i64) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(g) = LOOPS.lock() {
        for (name, e) in g.iter() {
            let age = now - e.last_ms.load(Ordering::Relaxed);
            if age > stall_ms && now - e.last_warn_ms.load(Ordering::Relaxed) >= HB_LINE_MS {
                e.last_warn_ms.store(now, Ordering::Relaxed);
                let stage = STAGES.get(e.stage.load(Ordering::Relaxed)).copied().unwrap_or("unknown");
                let msg = format!("[watchdog] 循环停摆：{name} 已 {}s 无 tick（累计 tick#{}，最后阶段={stage}），请人工检查（保守：不自动重启）", age / 1000, e.rounds.load(Ordering::Relaxed));
                crate::journal::append_panel("WARN", &msg);
                out.push(msg);
            }
        }
    }
    out
}

static IN_PANIC_HOOK: AtomicBool = AtomicBool::new(false);

/// 安装全局 panic hook：保留 stderr 输出的同时把 panic 落进面板 journal。
/// 选型说明：用 set_hook 而非逐循环 catch_unwind——一处覆盖全部任务、零侵入；当前诉求是
/// 「死也要死得看得见」，停摆检测已由 watch_pass 兜底，任务保活重构（子任务 join 模式）留待观测数据充分后再做。
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "(非字符串 panic payload)".to_string()
        };
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        let line = format!("[panic] thread panicked at {loc}: {payload}");
        eprintln!("{line}\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace");
        // 防递归：journal 写入若再次 panic，跳过落盘（stderr 已写）。
        if !IN_PANIC_HOOK.swap(true, Ordering::SeqCst) {
            crate::journal::append_panel("ERROR", &line);
            IN_PANIC_HOOK.store(false, Ordering::SeqCst);
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_registers_and_watch_pass_detects_stall() {
        let name = "test-loop-a";
        beat(name);
        let now = now_ms();
        // 刚 beat 过：不应告警
        assert!(watch_pass(now, STALL_MS).iter().all(|m| !m.contains(name)));
        // 把 last_ms 拨回 11 分钟前 → 应告警，且节流生效（第 2 次不重复报）
        {
            let g = LOOPS.lock().unwrap();
            let e = g.get(name).unwrap();
            e.last_ms.store(now - 11 * 60_000, Ordering::Relaxed);
        }
        let hits = watch_pass(now, STALL_MS);
        assert!(hits.iter().any(|m| m.contains(name)));
        assert!(watch_pass(now + 1000, STALL_MS).iter().all(|m| !m.contains(name)), "10 分钟内应节流");
        // 恢复 beat → 之后不再报
        beat(name);
        assert!(watch_pass(now_ms() + 2_000, STALL_MS).iter().all(|m| !m.contains(name)));
    }

    #[test]
    fn stage_stamp_and_warn_message_contains_stage() {
        let name = "test-loop-stage";
        beat(name);
        set_stage(name, "LLM");
        assert_eq!(stage_of(name), "LLM");
        {
            let g = LOOPS.lock().unwrap();
            let e = g.get(name).unwrap();
            e.last_ms.store(now_ms() - 700_000, Ordering::Relaxed);
        }
        let hits = watch_pass(now_ms(), STALL_MS);
        let m = hits.iter().find(|m| m.contains(name)).expect("should warn");
        assert!(m.contains("最后阶段=LLM"), "WARN 必须带阶段: {m}");
        set_stage(name, "未知阶段X"); // 越界名 → unknown，不 panic
        assert_eq!(stage_of(name), "unknown");
    }

    #[test]
    fn panic_hook_records_to_journal() {
        // 面板 journal 走 tmp 环境（与 journal 既有测试一致的方式）：此处仅验证 hook 不炸、幂等安装。
        install_panic_hook();
        install_panic_hook(); // 双装不应 panic
        let r = std::panic::catch_unwind(|| panic!("hook-probe"));
        assert!(r.is_err());
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("loops.LOOPS", || { LOOPS.try_lock().is_err() }); }
