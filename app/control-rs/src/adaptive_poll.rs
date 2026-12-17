//! 自适应轮询间隔（对齐 Node core/adaptivePoll.ts，0.2.2）。
//! 命中→快速缩短；连续未命中→按步增长；时段基线（高峰<1、夜间>1）+ 抖动防齐射。
//! 纯逻辑、无 Docker/存储依赖；状态按 app 进程内存保存（重启归零，无副作用）。
use chrono::Timelike;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollOutcome {
    Hit,
    Miss,
    Error,
}

#[derive(Clone, Copy, Debug)]
pub struct Band {
    pub start_hour: i32, // 含头 0-23
    pub end_hour: i32,   // 排尾；可小于 start（跨午夜，如 23→7）
    pub mult: f64,       // <1 高峰更勤、>1 低谷更省
}

#[derive(Clone, Copy, Debug)]
pub struct AdaptiveProfile {
    pub grow_factor: f64,
    pub grow_every: u32,
    pub shrink_factor: f64,
    pub min_sec: f64,
    pub max_sec: f64,
}

/// 三个文件化预设。约束：min>=3、max<=300（至少 5 分钟探测一次）。
pub fn resolve_profile(name: Option<&str>) -> AdaptiveProfile {
    match name.unwrap_or("") {
        "eco" => AdaptiveProfile { grow_factor: 1.8, grow_every: 2, shrink_factor: 0.62, min_sec: 12.0, max_sec: 240.0 },
        "responsive" => AdaptiveProfile { grow_factor: 1.3, grow_every: 3, shrink_factor: 0.5, min_sec: 5.0, max_sec: 90.0 },
        _ => AdaptiveProfile { grow_factor: 1.5, grow_every: 2, shrink_factor: 0.55, min_sec: 8.0, max_sec: 150.0 },
    }
}

/// 默认时段表：早晚高峰更短、夜间更长、其余 1.0。23→7 跨午夜用 start>end。
pub const DEFAULT_BANDS: [Band; 4] = [
    Band { start_hour: 8, end_hour: 10, mult: 0.7 },
    Band { start_hour: 12, end_hour: 14, mult: 0.7 },
    Band { start_hour: 18, end_hour: 22, mult: 0.7 },
    Band { start_hour: 23, end_hour: 7, mult: 1.5 },
];

fn band_index_at(hour: i32, bands: &[Band]) -> i32 {
    for (i, b) in bands.iter().enumerate() {
        let hit = if b.start_hour <= b.end_hour {
            hour >= b.start_hour && hour < b.end_hour
        } else {
            hour >= b.start_hour || hour < b.end_hour
        };
        if hit {
            return i as i32;
        }
    }
    -1
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
pub fn band_factor_at(hour: i32, bands: &[Band]) -> f64 {
    let i = band_index_at(hour, bands);
    if i < 0 { 1.0 } else { bands[i as usize].mult }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandKind {
    Peak,
    Off,
    Night,
    Flat,
}

impl BandKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BandKind::Peak => "peak",
            BandKind::Off => "off",
            BandKind::Night => "night",
            BandKind::Flat => "flat",
        }
    }
}

fn band_kind(mult: f64) -> BandKind {
    if mult < 0.9 {
        BandKind::Peak
    } else if mult > 1.2 {
        BandKind::Night
    } else if mult == 1.0 {
        BandKind::Flat
    } else {
        BandKind::Off
    }
}

#[derive(Clone, Debug)]
pub struct AdaptiveState {
    pub cur_sec: f64,
    pub miss_streak: u32,
    pub band_key: String,
    pub last_reason: String,
    pub band_kind: BandKind,
    pub band_mult: f64,
}

pub fn create_state(base_sec: f64) -> AdaptiveState {
    AdaptiveState {
        cur_sec: base_sec,
        miss_streak: 0,
        band_key: String::new(),
        last_reason: "初始（基础间隔）".into(),
        band_kind: BandKind::Flat,
        band_mult: 1.0,
    }
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub delay_ms: i64,
    pub effective_sec: f64,
    pub band: BandKind,
    pub band_mult: f64,
    pub reason: String,
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

/// 每次探测后调用：回填结果调整状态并返回下一次等待。
/// `hour` 注入便于单测；`jitter_ratio=0` 时结果确定。
pub fn decide(
    state: &mut AdaptiveState,
    outcome: PollOutcome,
    base_sec: f64,
    profile: &AdaptiveProfile,
    hour: i32,
    bands: &[Band],
    jitter_ratio: f64,
) -> Decision {
    let idx = band_index_at(hour, bands);
    let mult = if idx < 0 { 1.0 } else { bands[idx as usize].mult };
    let key = idx.to_string();
    let eff_base = clamp(base_sec * mult, profile.min_sec, profile.max_sec);

    // 时段切换：间隔立即回到该时段基线，避免高峰被夜间的超长间隔拖住漏消息。
    if state.band_key != key {
        state.band_key = key.clone();
        state.cur_sec = eff_base;
        state.miss_streak = 0;
    }

    match outcome {
        PollOutcome::Hit => {
            state.cur_sec = (state.cur_sec * profile.shrink_factor).max(profile.min_sec);
            state.miss_streak = 0;
            state.last_reason = format!("命中 → 缩短到 {:.1}s（下限 {}s）", state.cur_sec, profile.min_sec);
        }
        PollOutcome::Error => {
            // 探测失败是暂态：保持当前间隔不计 miss，一次性抖动不会持续拉长间隔。
            state.last_reason = format!("探测失败 → 间隔保持 {:.1}s", state.cur_sec);
        }
        PollOutcome::Miss => {
            state.miss_streak += 1;
            if state.miss_streak % profile.grow_every == 0 {
                state.cur_sec = (state.cur_sec * profile.grow_factor).min(profile.max_sec);
                state.last_reason =
                    format!("连续 {} 次未命中 → 延长到 {:.1}s（上限 {}s）", state.miss_streak, state.cur_sec, profile.max_sec);
            } else {
                state.last_reason = format!("未命中（累计 {} 次，暂不延长）", state.miss_streak);
            }
        }
    }

    state.cur_sec = clamp(state.cur_sec, profile.min_sec, profile.max_sec);
    state.band_kind = band_kind(mult);
    state.band_mult = mult;

    let jitter = 1.0 + (rand_jitter()) * jitter_ratio;
    let effective_sec = clamp(state.cur_sec * jitter, profile.min_sec, profile.max_sec);
    Decision {
        delay_ms: (effective_sec * 1000.0).round() as i64,
        effective_sec: (effective_sec * 10.0).round() / 10.0,
        band: state.band_kind,
        band_mult: mult,
        reason: state.last_reason.clone(),
    }
}

/// ±1 之间的伪随机抖动因子（Node 用 Math.random()；此处用轻量时间熵）。
fn rand_jitter() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    (nanos % 2000) as f64 / 1000.0 - 1.0
}

/// 按 app 维护自适应状态（对齐 AdaptiveController）。
pub struct AdaptiveController {
    inner: Mutex<ControllerInner>,
}

struct ControllerInner {
    states: HashMap<String, AdaptiveState>,
    delays: HashMap<String, i64>,
    last_band: HashMap<String, BandKind>,
    last_change_log: HashMap<String, i64>,
}

impl Default for AdaptiveController {
    fn default() -> Self {
        Self { inner: Mutex::new(ControllerInner { states: HashMap::new(), delays: HashMap::new(), last_band: HashMap::new(), last_change_log: HashMap::new() }) }
    }
}

impl AdaptiveController {
    /// 冻结诊断：控制器内部 std Mutex 是否被持有（watchdog 线程调用）。
    pub fn probe_held(&self) -> bool { self.inner.try_lock().is_err() }

    fn ensure(&self, inner: &mut ControllerInner, id: &str, base_sec: f64) {
        if !inner.states.contains_key(id) {
            inner.states.insert(id.to_string(), create_state(base_sec));
            inner.delays.insert(id.to_string(), (base_sec * 1000.0) as i64);
        }
    }

    /// 该 app 下次探测前的等待毫秒数。
    pub fn wait_for(&self, id: &str, base_sec: f64) -> i64 {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure(&mut inner, id, base_sec);
        inner.delays.get(id).copied().unwrap_or((base_sec * 1000.0) as i64)
    }

    /// 探测后回填：hit/miss/error；返回本次决策（含下次等待 ms）。
    /// 日志限速：每 app 每 10 分钟至多一条跨时段日志。
    pub fn feedback(
        &self,
        id: &str,
        outcome: PollOutcome,
        base_sec: f64,
        profile: &AdaptiveProfile,
        log: Option<&dyn Fn(&str)>,
    ) -> Decision {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure(&mut inner, id, base_sec);
        let mut state = inner.states.get(id).unwrap().clone();
        // 时段系数按 ZW_SCHED_TZ 取小时（zwtime::now 为唯一本地时钟入口），而非容器系统时区，
        // 否则在 UTC 容器上会整体错 8 小时选错峰谷带；也让单测的期望与实现一致、不依赖运行机时区。
        let d = decide(&mut state, outcome, base_sec, profile, crate::zwtime::now().hour() as i32, &DEFAULT_BANDS, 0.12);
        inner.states.insert(id.to_string(), state);
        inner.delays.insert(id.to_string(), d.delay_ms);
        let prev_band = inner.last_band.get(id).copied();
        let band_changed = prev_band.is_some() && prev_band != Some(d.band);
        inner.last_band.insert(id.to_string(), d.band);
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(log) = log {
            if d.band != BandKind::Flat && (band_changed || now - inner.last_change_log.get(id).copied().unwrap_or(0) > 10 * 60_000) {
                inner.last_change_log.insert(id.to_string(), now);
                log(&format!("[adaptive] {} 时段={}({}) 间隔={}s · {}", id, d.band.as_str(), d.band_mult, d.effective_sec, d.reason));
            }
        }
        d
    }

    /// 前端展示当前状态（隐藏内部细节）。
    pub fn snapshot(&self, id: &str, base_sec: f64) -> serde_json::Value {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure(&mut inner, id, base_sec);
        let s = inner.states.get(id).unwrap();
        serde_json::json!({
            "currentSec": (s.cur_sec * 10.0).round() / 10.0,
            "band": s.band_kind.as_str(),
            "bandMult": s.band_mult,
            "reason": s.last_reason,
            "missStreak": s.miss_streak,
        })
    }

    #[allow(dead_code)] // P6b-3c 引擎接入后消费
    pub fn reset(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.states.remove(id);
        inner.delays.remove(id);
        inner.last_band.remove(id);
        inner.last_change_log.remove(id);
    }

    /// 配置变更后清空全部状态，新参数下立即收敛。
    pub fn reset_all(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.states.clear();
        inner.delays.clear();
        inner.last_band.clear();
        inner.last_change_log.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: AdaptiveProfile = AdaptiveProfile { grow_factor: 1.5, grow_every: 2, shrink_factor: 0.55, min_sec: 8.0, max_sec: 150.0 };

    #[test]
    fn band_factor_including_midnight_span() {
        assert!((band_factor_at(9, &DEFAULT_BANDS) - 0.7).abs() < 1e-9); // 早高峰
        assert!((band_factor_at(14, &DEFAULT_BANDS) - 1.0).abs() < 1e-9); // 平峰
        assert!((band_factor_at(2, &DEFAULT_BANDS) - 1.5).abs() < 1e-9); // 夜间（跨午夜段）
        assert!((band_factor_at(23, &DEFAULT_BANDS) - 1.5).abs() < 1e-9);
        assert!((band_factor_at(7, &DEFAULT_BANDS) - 1.0).abs() < 1e-9); // 7 点排尾不含
    }

    #[test]
    fn hit_shrinks_miss_grows_error_keeps() {
        let mut st = create_state(30.0);
        // 平峰（band -1 → mult 1）
        let _d = decide(&mut st, PollOutcome::Hit, 30.0, &PROFILE, 14, &DEFAULT_BANDS, 0.0);
        assert_eq!(st.cur_sec, 16.5); // 30 × 0.55
        assert_eq!(st.miss_streak, 0);
        // 连续 2 次 miss 触发增长
        decide(&mut st, PollOutcome::Miss, 30.0, &PROFILE, 14, &DEFAULT_BANDS, 0.0);
        assert_eq!(st.cur_sec, 16.5, "第 1 次 miss 不增长");
        let d2 = decide(&mut st, PollOutcome::Miss, 30.0, &PROFILE, 14, &DEFAULT_BANDS, 0.0);
        assert_eq!(st.cur_sec, 24.75, "第 2 次 miss ×1.5");
        assert!(d2.delay_ms > 0);
        // error 保持
        decide(&mut st, PollOutcome::Error, 30.0, &PROFILE, 14, &DEFAULT_BANDS, 0.0);
        assert_eq!(st.cur_sec, 24.75);
    }

    #[test]
    fn band_switch_snaps_to_baseline() {
        let mut st = create_state(30.0);
        // 夜间（hour=2，mult 1.5）→ effBase = 45
        decide(&mut st, PollOutcome::Hit, 30.0, &PROFILE, 2, &DEFAULT_BANDS, 0.0);
        assert_eq!(st.cur_sec, 45.0 * 0.55, "切换到夜间基线后命中缩短");
        // 回到平峰 → 基线回到 30（miss 不增长：missStreak 归零后 1 次）
        decide(&mut st, PollOutcome::Miss, 30.0, &PROFILE, 14, &DEFAULT_BANDS, 0.0);
        assert_eq!(st.cur_sec, 30.0, "时段切换立即回基线");
        assert_eq!(st.miss_streak, 1);
    }

    #[test]
    fn controller_wait_and_feedback() {
        let ctrl = AdaptiveController::default();
        assert_eq!(ctrl.wait_for("a", 30.0), 30_000, "初始等待 = 基线");
        ctrl.feedback("a", PollOutcome::Hit, 30.0, &PROFILE, None);
        let wait = ctrl.wait_for("a", 30.0);
        // 命中后缩短到 55%×时段系数×基线，再乘 ±12% 抖动。decide 内用 crate::zwtime::now().hour()
        // 取当前时段系数，故用同源 zwtime 动态推导期望范围，使断言不依赖运行机器的系统时区。
        let mult = band_factor_at(crate::zwtime::now().hour() as i32, &DEFAULT_BANDS);
        let base = 30.0 * mult * 0.55;
        let lo = (base * 0.88 * 1000.0).round() as i64;
        let hi = (base * 1.12 * 1000.0).round() as i64;
        assert!((lo..=hi).contains(&wait), "{base}s × 抖动 ±12% 实际 {wait}ms");
        let snap = ctrl.snapshot("a", 30.0);
        assert_eq!(snap["missStreak"], 0);
        ctrl.reset_all();
        assert_eq!(ctrl.wait_for("a", 30.0), 30_000, "重置后回基线");
    }

    #[test]
    fn profile_resolution() {
        assert_eq!(resolve_profile(Some("eco")).min_sec, 12.0);
        assert_eq!(resolve_profile(Some("responsive")).max_sec, 90.0);
        assert_eq!(resolve_profile(Some("bogus")).min_sec, 8.0, "未知名回 balanced");
        assert_eq!(resolve_profile(None).min_sec, 8.0);
    }
}
