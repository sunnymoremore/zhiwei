//! 运行时看护（runtime watchdog）：检测 tokio 事件循环整体僵死并自愈重启。
//!
//! 背景（2026-12-07 生产切流后两次面板僵死）：
//! - 第一次（Threads 2）：单 worker + bollard 无超时 → 挂起占满 worker 饿死 HTTP。已修复
//!   （worker_threads=4 + bollard 30s 超时）。
//! - 第 2 次（Threads 5，全 Sleeping、CPU 0%）：worker 未饿死但事件循环整体僵死——所有
//!   worker 停在一个 sync 原语/嵌套运行时入口上，reactor 不再被驱动，对外连接全部超时。
//!   根因是 `block_in_place + block_on` 反模式（tokio 官方文档明示可死锁），已从调度路径移除。
//!
//! 本模块是兜底安全网：**独立 OS 线程**（不依赖 tokio 运行时，运行时僵死不影响它）周期检查
//! 一个由运行时任务推进的心跳计数。若心跳超过阈值未推进 → 判定运行时僵死 → 落盘线程态诊断
//! → `std::process::exit(1)`。容器 `restart: unless-stopped` 随即拉起进程，面板自愈。
//!
//! 阈值保守：heartbeat 5s、stall 90s（18 次未推进才判死），杜绝健康但偶发慢时的误杀。
use std::sync::atomic::{AtomicU64, Ordering};

static HEARTBEAT: AtomicU64 = AtomicU64::new(0);

/// 运行时任务调用：推进心跳。运行时存活则必然定期推进。
fn beat() {
    HEARTBEAT.fetch_add(1, Ordering::Relaxed);
}

/// 启动看护。`heartbeat_secs` 心跳周期；`stall_secs` 连续无推进判定僵死的阈值。
/// 在 `main` 里调用（运行时已就绪）。返回 ()，看护线程常驻。
pub fn start(heartbeat_secs: u64, stall_secs: u64) {
    // 1) 心跳推进任务：跑在 tokio 运行时上。运行时僵死 → 该任务停摆 → 心跳不再推进。
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(heartbeat_secs));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            beat();
        }
    });

    // 2) 看护线程：独立 OS 线程，绝不依赖运行时；僵死时唯一能动的线程。
    std::thread::spawn(move || {
        let mut last = HEARTBEAT.load(Ordering::Relaxed);
        let mut misses: u64 = 0;
        let stall_checks = (stall_secs / heartbeat_secs).max(2);
        let mut cycle: u64 = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(heartbeat_secs));
            cycle += 1;
            // 周期性锁竞争采样（每 ~30s）：即便没到冻结阈值，也把"此刻被持有的全局 std Mutex"记下来，
            // 提高捕获短暂护航/嫌疑锁的概率。仅在非空时记，避免刷屏。
            if cycle % 6 == 0 {
                let held = crate::lock_probe::held();
                if !held.is_empty() {
                    crate::journal::append_panel("WARN", &format!("[watchdog] 锁竞争采样：被持有 {}", held.join(", ")));
                    if let Some(r) = crate::auto_reply::engine_hold_report(std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)) {
                        crate::journal::append_panel("WARN", &format!("[watchdog] 持锁者：{r}"));
                    }
                }
            }
            // 内存看护（每 ~60s，对齐 Node watchdog soft/hard）：
            // hard 超限 → 无条件自愈重启；soft 超限且无活跃桌面会话 → 自愈重启（有人在看则不打扰，仅记一次）。
            // 防 Node 版内存泄漏慢性膨胀到容器 mem_limit 1g 被 OOM 硬杀（无优雅路径）。
            if cycle % 12 == 0 {
                memory_guard();
                // 按循环存活巡检（保守：只 WARN 不重启）：某循环长期无 tick=任务僵挂/死亡，
                // 此时全局心跳可能仍正常（其余任务活着），单靠全局阈值抓不到局部瘫痪。
                crate::loops::watch_pass(chrono::Utc::now().timestamp_millis(), crate::loops::STALL_MS);
            }
            let cur = HEARTBEAT.load(Ordering::Relaxed);
            if cur == last {
                misses += 1;
                if misses >= stall_checks {
                    // 冻结诊断：在 OS 线程上 try_lock 各全局 std Mutex，记下"被持有=卡住 worker"的元凶。
                    let held = crate::lock_probe::held();
                    let held_str = if held.is_empty() {
                        "(无全局 std Mutex 被持有 → 非 std 锁护航，疑 tokio 运行时/定时器或实例级 RwLock)".to_string()
                    } else {
                        format!("被持有: {}", held.join(", "))
                    };
                    crate::journal::append_panel("ERROR", &format!("[watchdog] 冻结诊断 · {}", held_str));
                    crate::journal::append_panel(
                        "ERROR",
                        &format!(
                            "[watchdog] 运行时僵死：心跳 {misses} 次（约 {}s）未推进，自愈重启",
                            misses * heartbeat_secs
                        ),
                    );
                    dump_thread_states();
                    // 结束进程 → 容器 restart: unless-stopped 拉起，面板自愈。
                    std::process::exit(1);
                }
            } else {
                misses = 0;
                last = cur;
            }
        }
    });
}

/// 内存看护（对齐 Node watchdog：soft 默认 1500 MiB、hard 默认 2500 MiB，ZW_WATCHDOG_SOFT_MB/
/// ZW_WATCHDOG_HARD_MB 可调）。hard 超限无条件重启；soft 超限仅当无活跃桌面会话才重启
/// （有人在看桌面时不打扰，只记一次 WARN）。重启 = exit(1) 靠容器 restart 拉起。
fn memory_guard() {
    static SOFT_WARNED: AtomicU64 = AtomicU64::new(0);
    let Some(rss_mb) = process_rss_mb() else { return };
    let soft: u64 = std::env::var("ZW_WATCHDOG_SOFT_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
    let hard: u64 = std::env::var("ZW_WATCHDOG_HARD_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(2500);
    if rss_mb >= hard {
        crate::journal::append_panel("ERROR", &format!("[watchdog] 内存硬阈值：RSS {rss_mb}MiB ≥ {hard}MiB，自愈重启"));
        std::process::exit(1);
    }
    if rss_mb >= soft {
        if crate::remote_viewers::any_active_viewer() {
            if SOFT_WARNED.swap(1, Ordering::Relaxed) == 0 {
                crate::journal::append_panel(
                    "WARN",
                    &format!("[watchdog] 内存软阈值：RSS {rss_mb}MiB ≥ {soft}MiB，但有活跃桌面会话，暂不重启"),
                );
            }
        } else {
            crate::journal::append_panel(
                "WARN",
                &format!("[watchdog] 内存软阈值：RSS {rss_mb}MiB ≥ {soft}MiB 且无活跃会话，自愈重启"),
            );
            std::process::exit(1);
        }
    } else {
        SOFT_WARNED.store(0, Ordering::Relaxed);
    }
}

/// 当前进程 RSS（MiB）。读 /proc/self/status 的 VmRSS；非 Linux 或解析失败返回 None（跳过看护）。
fn process_rss_mb() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        parse_vm_rss_kb(&status).map(|kb| kb / 1024)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// 从 /proc/self/status 文本解析 VmRSS 的 kB 值（纯函数，单测覆盖）。
fn parse_vm_rss_kb(text: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix("VmRSS:")).and_then(|rest| {
        rest.trim().split_whitespace().next().and_then(|v| v.parse::<u64>().ok())
    })
}

/// 落盘各线程内核等待态（futex/epoll 等）+ 用户态指令地址，供事后定位僵死点。
fn dump_thread_states() {    let mut out = String::new();
    out.push_str(&format!("[watchdog] pid={} 线程数=", std::process::id()));
    let tasks: Vec<_> = match std::fs::read_dir("/proc/self/task") {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(_) => Vec::new(),
    };
    out.push_str(&tasks.len().to_string());
    out.push('\n');
    for task in &tasks {
        let tid = task.file_name().and_then(|s| s.to_str()).unwrap_or("?").to_string();
        let stat = std::fs::read_to_string(task.join("stat"))
            .unwrap_or_default()
            .split(' ')
            .nth(2)
            .unwrap_or("?")
            .to_string();
        let wchan = std::fs::read_to_string(task.join("wchan")).unwrap_or_default();
        // 停摆案补盲：syscall 行给出 系统调用号+futex 地址+PC（离线对 map 可 addr2line 定位卡点）。
        let syscall = std::fs::read_to_string(task.join("syscall")).unwrap_or_default();
        let fields: Vec<&str> = syscall.split_whitespace().collect();
        out.push_str(&format!("  tid={tid} state={stat} wchan={wchan} syscall=[{}]\n", fields.join(" ")));
        // 诊断 v2：读 /proc/self/mem 抓 sp 起 1KB 栈窗口，把落在代码段区间的 qword（疑似返回地址）
        // 记进日志——离线对 zhiwei-control 二进制 addr2line 即得持锁线程完整调用栈，无需 gdb。
        if let (Some(sp), Some(pc)) = (fields.get(7), fields.get(8)) {
            if let (Ok(sp), Ok(pc)) = (u64::from_str_radix(sp.trim_start_matches("0x"), 16), u64::from_str_radix(pc.trim_start_matches("0x"), 16)) {
                let rets = stack_scan(&task.join("mem").to_string_lossy(), sp, pc);
                if !rets.is_empty() {
                    out.push_str(&format!("    tid={tid} ret=[{}]\n", rets.join(" ")));
                }
            }
        }
    }
    crate::journal::append_panel("ERROR", &out);
}


/// 诊断 v2：从 /proc/<pid>/task/<tid>/mem 的 sp 处读 1KB，筛选代码段区间内的 qword 作疑似返回地址。
/// pc 本身去重（它就是当前函数）。失败静默（dump 场景绝不能再引入阻塞——read 限定 1KB，纯 pread）。
fn stack_scan(mem_path: &str, sp: u64, pc: u64) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let lo: u64 = 0x100_000;
    let hi: u64 = 0x8_000_000; // musl 静态无 PIE：text 段实测在 0x20xxxx 一带，留足余量
    let mut f = match std::fs::File::open(mem_path) { Ok(f) => f, Err(_) => return Vec::new() };
    if f.seek(SeekFrom::Start(sp)).is_err() { return Vec::new(); }
    let mut buf = [0u8; 1024];
    let n = match f.read(&mut buf) { Ok(n) => n, Err(_) => return Vec::new() };
    let mut seen: Vec<u64> = Vec::new();
    for w in buf[..n.saturating_sub(7)].chunks_exact(8) {
        let v = u64::from_le_bytes(w.try_into().unwrap());
        if v >= lo && v < hi && v != pc && !seen.contains(&v) && seen.len() < 16 {
            seen.push(v);
        }
    }
    seen.iter().map(|v| format!("{v:#x}")).collect()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heartbeat_advances_when_beaten() {
        let before = HEARTBEAT.load(Ordering::Relaxed);
        beat();
        let after = HEARTBEAT.load(Ordering::Relaxed);
        assert_eq!(after, before + 1);
    }

    #[test]
    fn stack_scan_filters_text_range_qwords() {
        // 临时文件模拟 /proc/pid/mem 栈窗口：命中 [lo,hi) 代码段区间的 qword 入选；pc 去重、越界剔除。
        let dir = std::env::temp_dir().join(format!("zw-stack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mem");
        let mut raw: Vec<u8> = Vec::new();
        for v in [0x205fab3u64, 0x9, 0x7ffd4232d240, 0x300fff, 0x205fab3, 0xdead_0000_0000] {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&path, &raw).unwrap();
        let hits = stack_scan(&path.to_string_lossy(), 0, 0x205fab3);
        assert_eq!(hits, vec!["0x300fff".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_vm_rss_kb_extracts_kilobytes() {
        let status = "Name:\tzhiwei-control\nVmPeak:\t 123456 kB\nVmRSS:\t  6420 kB\nThreads:\t6\n";
        assert_eq!(parse_vm_rss_kb(status), Some(6420));
        assert_eq!(parse_vm_rss_kb("VmSize:\t 999 kB\n"), None, "无 VmRSS 行返回 None");
        assert_eq!(parse_vm_rss_kb("VmRSS:\tgarbage\n"), None);
    }
}
