//! 锁持有探针（诊断 watchdog 判定的"运行时冻结"元凶）。
//!
//! 思路：watchdog 跑在**独立 OS 线程**（运行时冻结时它仍能动）。检测到心跳停时，对每个可疑的
//! **全局 std Mutex** 做 `try_lock`：能抢到=空闲（立即释放），抢不到=正被某个卡住的 worker 持有
//! → 即护航/死锁的元凶。把被持有的锁名写进面板日志，再自愈重启。这样"正常用 + 一旦冻结日志自动
//! 记下是哪个锁"，无需人工在冻结瞬间抓栈。
//!
//! 若 held() 返回空（没有任何全局 std Mutex 被持有），说明冻结不是 std Mutex 护航，而是 tokio
//! 运行时/定时器层面的问题（或实例级 RwLock），据此缩小方向。
use std::sync::{Arc, Mutex, OnceLock};

type Probe = (&'static str, Arc<dyn Fn() -> bool + Send + Sync>);

fn probes() -> &'static Mutex<Vec<Probe>> {
    static P: OnceLock<Mutex<Vec<Probe>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Vec::new()))
}

/// 注册一个探针：name + 返回"该锁当前被持有(try_lock 失败)"的闭包。
/// 闭包形式使实例级锁（捕获 Arc<AppState> 的 registry/sessions 等）也能被探。
pub fn register(name: &'static str, held: impl Fn() -> bool + Send + Sync + 'static) {
    if let Ok(mut v) = probes().lock() {
        v.push((name, Arc::new(held)));
    }
}

/// 返回当前被持有的锁名列表。watchdog 冻结时调用（在 OS 线程上，不受运行时冻结影响）。
pub fn held() -> Vec<&'static str> {
    match probes().lock() {
        Ok(v) => v.iter().filter(|(_, f)| (f)()).map(|(n, _)| *n).collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static T: OnceLock<Mutex<u32>> = OnceLock::new();
    fn t() -> &'static Mutex<u32> {
        T.get_or_init(|| Mutex::new(0))
    }
    #[test]
    fn detects_held_lock() {
        register("test-lock", || t().try_lock().is_err());
        // 空闲：held() 不应包含 test-lock
        assert!(!held().contains(&"test-lock"));
        // 持有：held() 应包含
        let g = t().lock().unwrap();
        assert!(held().contains(&"test-lock"));
        drop(g);
        assert!(!held().contains(&"test-lock"));
    }
}
