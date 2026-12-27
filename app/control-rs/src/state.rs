//! 应用状态：共享会话库、用户库、应用库、登录限速器。
use crate::{
    ai_app_config::AppAiConfig,
    ai_settings::AiSettings,
    apps::AppStore,
    config::Config,
    registry::{RegistryDoc, SharedRegistry},
    routes::LoginGuard,
    sessions::SessionStore,
    users::UserStore,
};
use std::sync::Arc;

// 安全底线：自动关窗逻辑全库物理移除——任何配置项都不能重新启用它。
// ZW_AUTOCLOSE_DOC 保留在 .env/compose 里作为**兼容占位**，读取但不生效。

pub struct AppState {
    pub sessions: SessionStore,
    pub users: UserStore,
    pub apps: AppStore,
    /// AI 全局配置（全局模型/模型注册表/开关），与 users/apps 共享同一份 registry 文档。
    pub ai_settings: AiSettings,
    /// app 级 AI 配置（auto-reply config + scheduled 任务）。
    pub ai_app: Arc<AppAiConfig>,
    /// GitHub 应用 per-instance 配置（出口代理 + 账号保险库）。
    pub github: Arc<crate::github_config::GithubConfig>,
    /// 自动回复审计历史（P6b-3a）。
    pub ai_history: crate::ai_history::AiHistory,
    /// 风格样本 / 学习说话风格（P6b-3a）。
    pub ai_style: crate::ai_style::AiStyle,
    /// 持久层后端（S1 骨架，按 ZW_STORE 选择 json / sqlite）。
    /// 现阶段仅持有与自检，业务读写仍走各自文件；S2 起逐域接管。
    pub store: std::sync::Arc<dyn crate::store::DocStore>,
    pub login_guard: LoginGuard,
    session_days: u64,
    log_file: std::path::PathBuf,
    /// P5b：创建中的 app id → 开始时间（对齐 context.provisioning）。
    pub provisioning: Arc<tokio::sync::Mutex<std::collections::HashMap<String, i64>>>,
    /// P5b：单独升级中的 app id 集合（对齐 context.upgradingIds）。
    pub upgrading_ids: Arc<tokio::sync::Mutex<std::collections::HashSet<String>>>,
    /// P5b：一键升级进度（对齐 admin-instances.upgradeAllState）。
    pub upgrade_all_state: Arc<std::sync::RwLock<UpgradeAllState>>,
    /// 客户端卡死自愈限速：app id → 上次触发时间。
    pub last_heal_at: Arc<tokio::sync::Mutex<std::collections::HashMap<String, i64>>>,
}

/// 一键升级进度快照（序列化为 Node 的 upgradeAll 字段）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct UpgradeAllState {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    pub phase: String,
}

impl Default for UpgradeAllState {
    fn default() -> Self {
        Self { running: false, total: 0, done: 0, failed: 0, phase: String::new() }
    }
}

// ---------- 内存看门狗配置（对齐 context.ts 的 DEFAULT_SOFT_MB 等环境常量） ----------
fn env_mb(key: &str, fallback: f64) -> f64 {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(fallback).max(0.0)
}
pub fn default_soft_mb() -> f64 {
    env_mb("ZW_INSTANCE_MEM_SOFT_MB", 1500.0)
}
pub fn default_hard_mb() -> f64 {
    let hard = std::env::var("ZW_INSTANCE_MEM_HARD_MB").ok().and_then(|v| v.trim().parse::<f64>().ok());
    let limit = std::env::var("ZW_INSTANCE_MEM_LIMIT_MB").ok().and_then(|v| v.trim().parse::<f64>().ok());
    match (hard, limit) {
        (Some(h), _) => h.max(0.0),
        (None, Some(l)) => l.max(0.0),
        _ => 2500.0,
    }
}
pub fn watchdog_interval_sec() -> i64 {
    std::env::var("ZW_WATCHDOG_INTERVAL_SEC").ok().and_then(|v| v.parse::<i64>().ok()).unwrap_or(300).max(60)
}
pub fn watchdog_enabled() -> bool {
    default_soft_mb() > 0.0 || default_hard_mb() > 0.0
}

/// P6b-3a：历史/风格存储构造（策略闭包从 ai_app 配置派生）。
fn build_ai_stores(config: &Config, ai_app: Arc<AppAiConfig>) -> (crate::ai_history::AiHistory, crate::ai_style::AiStyle) {
    let policy_app = ai_app.clone();
    let policy: crate::ai_history::PolicyFn =
        Arc::new(move |id: &str, chat_type: &str| policy_app.history_policy_for(id, chat_type));
    let history = crate::ai_history::AiHistory::new(config.history_file(), policy);
    let style = crate::ai_style::AiStyle::new(config.style_file());
    (history, style)
}

/// 每个 AppState 实例的存储目录唯一（测试并行不串扰）。
fn unique_state_seq() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

impl AppState {
    pub fn load(config: &Config) -> Result<Self, String> {
        let sessions = SessionStore::load(config).map_err(|e| e.to_string())?;
        // users 与 apps 共享同一份 registry 文档，避免写回互相覆盖。
        let registry: SharedRegistry = Arc::new(RegistryDoc::load(config.registry_file()));
        let users = UserStore::load(registry.clone()).map_err(|e| e.to_string())?;
        // 空库种子首管理员 + 消费 resetPassword 标记（全新安装唯一的可登录路径）
        users.bootstrap_admin(&config.admin_user, &config.admin_password).map_err(|e| e.to_string())?;
        let apps = AppStore::load(registry.clone()).map_err(|e| e.to_string())?;
        let ai_settings = AiSettings::new(registry.clone());
        let ai_app = Arc::new(AppAiConfig::new(registry.clone(), config.scheduled_file()).map_err(|e| e.to_string())?);
        let github = Arc::new(crate::github_config::GithubConfig::new(registry.clone()));
        if !cfg!(test) {
            crate::registry::set_global(registry);
        }
        let (ai_history, ai_style) = build_ai_stores(config, ai_app.clone());
        // 持久层后端（ZW_STORE 缺省 json）。sqlite 打开失败要显式报错，
        // 不允许静默退化成 json——那会让「以为在用数据库、其实在用文件」这种状态无人察觉。
        let store = crate::store::open(config).map_err(|e| e.to_string())?;
        tracing::info!(backend = store.backend(), sqlite = %config.sqlite_file().display(), "持久层后端");
        Ok(Self {
            sessions,
            users,
            apps,
            ai_settings,
            ai_app,
            github,
            ai_history,
            ai_style,
            store,
            login_guard: LoginGuard::default(),
            session_days: config.session_days,
            log_file: config.log_file(),
            provisioning: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            upgrading_ids: Arc::new(tokio::sync::Mutex::new(std::collections::HashSet::new())),
            upgrade_all_state: Arc::new(std::sync::RwLock::new(UpgradeAllState::default())),
            last_heal_at: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        })
    }

    pub fn new(sessions: SessionStore, users: UserStore, apps: AppStore, session_days: u64) -> Self {
        let registry = users.shared_registry();
        let ai_settings = AiSettings::new(registry.clone());
        let ai_app = Arc::new(
            AppAiConfig::new(registry.clone(), std::env::temp_dir().join("zhiwei-scheduled.zw.json"))
                .unwrap_or_else(|_| AppAiConfig::new(users.shared_registry(), std::env::temp_dir().join("zhiwei-scheduled.zw.json")).unwrap()),
        );
        let github = Arc::new(crate::github_config::GithubConfig::new(registry));
        let cfg = Config::with_data_dir(std::env::temp_dir().join(format!("zw-state-{}-{}", std::process::id(), unique_state_seq())));
        let (ai_history, ai_style) = build_ai_stores(&cfg, ai_app.clone());
        Self {
            sessions, users, apps, ai_settings, ai_app, github, ai_history, ai_style,
            store: std::sync::Arc::new(crate::store::json::JsonDocStore::new(cfg.data_dir.clone())),
            login_guard: LoginGuard::default(), session_days,
            log_file: std::env::temp_dir().join("zhiwei-panel.zw.log"),
            provisioning: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
            upgrading_ids: Arc::new(tokio::sync::Mutex::new(std::collections::HashSet::new())),
            upgrade_all_state: Arc::new(std::sync::RwLock::new(UpgradeAllState::default())),
            last_heal_at: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        }
    }

    /// 测试用：指定日志文件路径。
    pub fn with_log_file(mut self, path: std::path::PathBuf) -> Self {
        self.log_file = path;
        self
    }

    pub fn session_days(&self) -> u64 { self.session_days }
    pub fn github_public(&self) -> (String, Option<String>) { self.users.github_public() }
    pub fn log_file(&self) -> &std::path::Path { &self.log_file }
}
