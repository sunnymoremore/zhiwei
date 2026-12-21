//! 配置加载：对齐 Node 侧环境变量口径（PANEL_DATA / ZW_SESSION_DAYS）。
use std::path::PathBuf;

/// 持久层后端。S1 阶段 SQLite 只完成骨架（开库/建表/具名文档往返），
/// 业务读写仍全部走 JSON；逐域接管与双写镜像在 S2/S3 落地。
/// 环境变量名沿用 Node 版 `ZW_STORE`，便于同一份 .env 在两个后端之间对照。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreBackend {
    Json,
    Sqlite,
}

impl StoreBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            StoreBackend::Json => "json",
            StoreBackend::Sqlite => "sqlite",
        }
    }

    /// 解析 ZW_STORE：缺省 = sqlite（1.1.0 起主存切换，首次启动自动从 JSON 导入）；
    /// 显式 "json" 回退 JSON 主存；非法值一律 json（安全侧），由调用方告警。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "sqlite" => Some(StoreBackend::Sqlite),
            "json" => Some(StoreBackend::Json),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    /// ZW_AUTOCLOSE_DOC：历史兼容占位，无任何效果。本版本已从代码里物理移除全部自动关窗
    /// 逻辑（grep 字面=0），任何取值都不会关闭任何窗口；空名/类名自名/主窗/公众号/服务号永不碰。
    pub autoclose_doc: bool,

    /// 数据目录（registry.json 所在目录），与 Node 的 PANEL_DATA 一致。
    pub data_dir: PathBuf,
    /// 会话有效期天数（Node: ZW_SESSION_DAYS，默认 30）。
    pub session_days: u64,
    /// 监听地址（面板与 Node 并存时错开端口）。
    pub bind_addr: String,
    /// 首个系统管理员账号（仅账号表为空时使用；compose 传 PANEL_ADMIN_USER，兜底 ZW_USER）。
    pub admin_user: String,
    /// 首个系统管理员密码（同上；默认 wechat，面板会在日志里提示改密）。
    pub admin_password: String,
    /// 持久层后端（ZW_STORE=json|sqlite，缺省 sqlite；1.1.0 起主存切换，JSON 为镜像/回滚通道）。
    pub store_backend: StoreBackend,
}

impl Config {
    pub fn from_env() -> Self {

        let panel_data = std::env::var("PANEL_DATA")
            .unwrap_or_else(|_| "/data/registry.json".to_string());
        let data_dir = PathBuf::from(&panel_data)
            .parent()
            .unwrap_or_else(|| std::path::Path::new("/data"))
            .to_path_buf();
        let session_days = std::env::var("ZW_SESSION_DAYS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v >= 1)
            .unwrap_or(30);
        let bind_addr = std::env::var("ZW_RS_BIND")
            .unwrap_or_else(|_| "0.0.0.0:8080".to_string());
        // 首管理员口径与 compose / README 一致：PANEL_ADMIN_* 优先，ZW_* 兜底，最后 admin/wechat。
        let pick = |a: &str, b: &str, d: &str| {
            std::env::var(a).ok().filter(|v| !v.trim().is_empty())
                .or_else(|| std::env::var(b).ok().filter(|v| !v.trim().is_empty()))
                .unwrap_or_else(|| d.to_string())
        };
        let admin_user = pick("PANEL_ADMIN_USER", "ZW_USER", "admin");
        let admin_password = pick("PANEL_ADMIN_PASSWORD", "ZW_PASSWORD", "wechat");
        // ZW_STORE 缺省 = sqlite（1.1.0 主存切换，首启自动导入 JSON）；非法值回退 json 并告警。
        let autoclose_doc = std::env::var("ZW_AUTOCLOSE_DOC").map(|v| v.trim() == "1").unwrap_or(false);
        let raw_store = std::env::var("ZW_STORE").unwrap_or_default();
        let store_backend = StoreBackend::parse(&raw_store).unwrap_or_else(|| {
            tracing::warn!("[config] 无法识别的 ZW_STORE={raw_store:?}，按 json 启动（可选值：json / sqlite）");
            StoreBackend::Json
        });
        Self { data_dir, session_days, bind_addr, admin_user, admin_password, store_backend, autoclose_doc }
    }

    /// 测试用：指定数据目录。
    pub fn with_data_dir(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            session_days: 30,
            bind_addr: "127.0.0.1:0".to_string(),
            admin_user: "admin".to_string(),
            admin_password: "wechat".to_string(),
            store_backend: StoreBackend::Json,
            autoclose_doc: false,
        }
    }

    /// SQLite 主档路径。与 Node 版同名（`dirname(PANEL_DATA)/zhiwei.sqlite`），
    /// 便于「Node → Rust 升档」时同一份数据目录被两个后端识别。
    pub fn sqlite_file(&self) -> PathBuf {
        self.data_dir.join("zhiwei.sqlite")
    }

    pub fn sessions_file(&self) -> PathBuf {
        self.data_dir.join("auth-sessions.zw.json")
    }

    pub fn registry_file(&self) -> PathBuf {
        self.data_dir.join("registry.json")
    }

    /// 定时发送任务存储（对齐 Node SCHED_FILE = dirname(PANEL_DATA)/scheduled-sends.json）。
    pub fn scheduled_file(&self) -> PathBuf {
        self.data_dir.join("scheduled-sends.json")
    }

    /// 自动回复审计历史（对齐 Node HISTORY_FILE = dirname(PANEL_DATA)/auto-reply-history.json）。
    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join("auto-reply-history.json")
    }

    /// 风格样本（对齐 Node STYLE_FILE = dirname(PANEL_DATA)/style-samples.json）。
    pub fn style_file(&self) -> PathBuf {
        self.data_dir.join("style-samples.json")
    }

    pub fn log_file(&self) -> PathBuf {
        self.data_dir.join("logs").join("panel.zw.log")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_node_compatible() {
        let c = Config::with_data_dir(PathBuf::from("/tmp/zw-test"));
        assert_eq!(c.session_days, 30);
        assert_eq!(c.sessions_file(), PathBuf::from("/tmp/zw-test/auth-sessions.zw.json"));
        assert_eq!(c.registry_file(), PathBuf::from("/tmp/zw-test/registry.json"));
        // SQLite 与 Node 版同路径同文件名，避免两套后端各写一份数据库
        assert_eq!(c.sqlite_file(), PathBuf::from("/tmp/zw-test/zhiwei.sqlite"));
        assert_eq!(c.store_backend, StoreBackend::Json, "S1 阶段默认必须是 json");
    }

    #[test]
    fn store_backend_parse_matrix() {
        // 缺省（未设置）= sqlite：1.1.0 主存切换；显式 json 显式回退
        assert_eq!(StoreBackend::parse(""), Some(StoreBackend::Sqlite));
        assert_eq!(StoreBackend::parse("json"), Some(StoreBackend::Json));
        assert_eq!(StoreBackend::parse(" sqlite "), Some(StoreBackend::Sqlite));
        assert_eq!(StoreBackend::parse("SQLITE"), Some(StoreBackend::Sqlite), "大小写不敏感");
        // 未识别值必须回退（返回 None 由调用方告警 + 落 json），不能猜
        assert_eq!(StoreBackend::parse("postgres"), None);
        assert_eq!(StoreBackend::parse("mysql"), None);
        assert_eq!(StoreBackend::Sqlite.as_str(), "sqlite");
    }
}
