//! 应用 store：对齐 Node `core/store/apps/{queries,mutations}` 的查询与写操作。
//! 只负责 registry 中的应用记录（不碰容器）；容器编排在 P5b（bollard）实现。
use crate::{
    error::{ApiError, ApiResult},
    registry::SharedRegistry,
    users::Account,
};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::RwLock;

/// 应用类型白名单（单一来源；routes_apps 等处直接引用，避免多份清单漂移）。
pub const APP_KINDS: [&str; 8] = ["wechat", "chromium", "qq", "custom", "github", "thunderbird", "betterbird", "workbuddy"];

fn iso_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NightRestart {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(rename = "stopAt", default, skip_serializing_if = "Option::is_none")]
    pub stop_at: Option<String>,
    #[serde(rename = "startAt", default, skip_serializing_if = "Option::is_none")]
    pub start_at: Option<String>,
}

fn default_idle_sleep_mode() -> String {
    "inherit".into()
}

/// 应用级休眠策略（1.4.0）：覆盖全局 panelConfig，实现「休眠不一定全局对所有应用生效」。
///   inherit（默认）：跟随全局开关/时长/定时与排除列表
///   off：永不休眠（覆盖全局）
///   custom：独立空闲时长与定时休眠/唤醒（覆盖全局；全局开关关闭时也可单独生效）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppIdleSleep {
    #[serde(default = "default_idle_sleep_mode")]
    pub mode: String,
    #[serde(rename = "idleMinutes", default, skip_serializing_if = "Option::is_none")]
    pub idle_minutes: Option<u32>,
    #[serde(rename = "sleepAt", default, skip_serializing_if = "Option::is_none")]
    pub sleep_at: Option<String>,
    #[serde(rename = "wakeAt", default, skip_serializing_if = "Option::is_none")]
    pub wake_at: Option<String>,
}

impl AppIdleSleep {
    pub fn inherit() -> Self {
        Self {
            mode: default_idle_sleep_mode(),
            idle_minutes: None,
            sleep_at: None,
            wake_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppRecord {
    pub id: String,
    pub name: String,
    #[serde(rename = "appType", default, skip_serializing_if = "Option::is_none")]
    pub app_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(rename = "containerName")]
    pub container_name: String,
    #[serde(rename = "volumeName")]
    pub volume_name: String,
    #[serde(rename = "kasmUser")]
    pub kasm_user: String,
    #[serde(rename = "kasmPassword")]
    pub kasm_password: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "createdBy")]
    pub created_by: String,
    #[serde(rename = "customLaunch", default, skip_serializing_if = "Option::is_none")]
    pub custom_launch: Option<String>,
    #[serde(rename = "memSoftLimitMB", default, skip_serializing_if = "Option::is_none")]
    pub mem_soft_limit_mb: Option<f64>,
    #[serde(rename = "memHardLimitMB", default, skip_serializing_if = "Option::is_none")]
    pub mem_hard_limit_mb: Option<f64>,
    #[serde(rename = "nightRestart", default, skip_serializing_if = "Option::is_none")]
    pub night_restart: Option<NightRestart>,
    #[serde(rename = "createError", default, skip_serializing_if = "Option::is_none")]
    pub create_error: Option<String>,
    #[serde(rename = "createErrorHint", default, skip_serializing_if = "Option::is_none")]
    pub create_error_hint: Option<String>,
    #[serde(rename = "createErrorAt", default, skip_serializing_if = "Option::is_none")]
    pub create_error_at: Option<String>,
    /// 单应用独立镜像 tag：设置后该应用按「全局镜像前缀:此 tag」拉取重建，不跟随全局「应用镜像 tag」；
    /// None / 空 = 回归跟随全局。用于预发布版本（snapshot）灰度到单个应用实测。
    #[serde(rename = "imageTag", default, skip_serializing_if = "Option::is_none")]
    pub image_tag: Option<String>,
    #[serde(rename = "idleSleep", default, skip_serializing_if = "Option::is_none")]
    pub idle_sleep: Option<AppIdleSleep>,
}

/// 应用能力清单（对齐 Node APP_FEATURES / appHasFeature）：app 级菜单按类型开门，
/// config 按应用 id 隔离。display 所有桌面应用都有；notify/ai/sched 目前只有微信有
/// 可用的读取+发送链路；link = 微信（取链接）+ Chromium（打开目标）。
pub fn app_has_feature(kind: &str, feature: &str) -> bool {
    const FEATURES: [(&str, [&str; 5]); 8] = [
        ("wechat", ["display", "notify", "ai", "sched", "link"]),
        ("qq", ["display", "link", "", "", ""]),
        ("chromium", ["display", "link", "", "", ""]),
        ("custom", ["display", "", "", "", ""]),
        ("github", ["display", "link", "", "", ""]),
        ("thunderbird", ["display", "", "", "", ""]),
        ("betterbird", ["display", "", "", "", ""]),
        ("workbuddy", ["display", "", "", "", ""]),
    ];
    FEATURES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, fs)| fs.contains(&feature))
        .unwrap_or(true) // 未知类型按微信处理（与 kind() 兜底一致）
}

impl AppRecord {
    pub fn kind(&self) -> &str {
        match &self.app_type {
            Some(t) if APP_KINDS.contains(&t.as_str()) => t.as_str(),
            _ => "wechat",
        }
    }

    /// 对齐 publicAppView：剥离容器/Kasm 凭据与构建错误。
    pub fn public_view(&self) -> serde_json::Value {
        json!({
            "id": self.id,
            "name": self.name,
            "kind": self.kind(),
            "icon": self.icon,
            "createdAt": self.created_at,
            "createdBy": self.created_by,
            "memSoftLimitMB": self.mem_soft_limit_mb,
            "memHardLimitMB": self.mem_hard_limit_mb,
            "nightRestart": self.night_restart,
            "customLaunch": self.custom_launch,
            "imageTag": self.image_tag,
            "idleSleep": self.idle_sleep,
        })
    }
}

pub struct AppStore {
    apps: RwLock<Vec<AppRecord>>,
    registry: SharedRegistry,
}

impl AppStore {
    /// 冻结诊断探针：apps 表锁或 registry 文档锁被持有即 true。watchdog OS 线程调用。
    pub fn probe_held(&self) -> bool {
        self.apps.try_read().is_err() || self.registry.doc_held()
    }

    /// 从共享 registry 文档的 apps 键载入（兼容 instances 键名）。
    /// 单条记录损坏时跳过该条（对齐 Node 的容错：坏数据不拖垮整个面板）。
    pub fn load(registry: SharedRegistry) -> ApiResult<Self> {
        let value = registry.get("apps").or_else(|| registry.get("instances"));
        let apps: Vec<AppRecord> = match value {
            Some(v) if v.is_array() => v.as_array().unwrap()
                .iter()
                .filter_map(|item| serde_json::from_value(item.clone()).ok())
                .collect(),
            _ => Vec::new(),
        };
        Ok(Self { apps: RwLock::new(apps), registry })
    }

    /// 测试用：直接从内存构造。
    pub fn from_apps(apps: Vec<AppRecord>) -> Self {
        Self {
            apps: RwLock::new(apps),
            registry: std::sync::Arc::new(crate::registry::RegistryDoc::memory()),
        }
    }

    fn persist(&self) -> ApiResult<()> {
        let apps = self.apps.read().unwrap();
        let payload = json!(apps.as_slice());
        drop(apps);
        let key = if self.registry.get("apps").is_some() || self.registry.get("instances").is_none() {
            "apps"
        } else {
            "instances"
        };
        self.registry.set_and_persist(key, payload)
    }

    pub fn list(&self) -> Vec<AppRecord> {
        let mut apps = self.apps.read().unwrap().clone();
        apps.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        apps
    }

    pub fn find(&self, id: &str) -> Option<AppRecord> {
        self.apps.read().unwrap().iter().find(|a| a.id == id).cloned()
    }

    /// 对齐 appsOfMember：admin 全部，sub 按 allowedInstances 过滤。
    pub fn apps_of_member(&self, user: &Account) -> Vec<AppRecord> {
        if user.role == "admin" {
            return self.list();
        }
        let allowed: std::collections::HashSet<&str> = user.allowed_instances.iter().map(|s| s.as_str()).collect();
        self.list().into_iter().filter(|a| allowed.contains(a.id.as_str())).collect()
    }

    /// 对齐 memberCanOpen：admin 需 app 存在，sub 需授权且 app 存在。
    pub fn can_open(&self, user: &Account, id: &str) -> bool {
        if self.find(id).is_none() {
            return false;
        }
        user.role == "admin" || user.allowed_instances.iter().any(|x| x == id)
    }

    fn mut_one<F: FnOnce(&mut AppRecord) -> ApiResult<serde_json::Value>>(&self, id: &str, f: F) -> ApiResult<serde_json::Value> {
        let mut apps = self.apps.write().unwrap();
        let app = apps.iter_mut().find(|a| a.id == id)
            .ok_or_else(|| ApiError::BadRequest("应用不存在".into()))?;
        let result = f(app)?;
        drop(apps);
        self.persist()?;
        Ok(result)
    }

    /// 对齐 createApp：生成 id/容器名/卷名/kasm 凭据 + 授权成员。
    pub fn create(
        &self,
        name: &str,
        created_by: &str,
        allowed_user_ids: &[String],
        reuse_volume: Option<&str>,
        app_type: &str,
        custom_launch: Option<&str>,
        users: &crate::users::UserStore,
    ) -> ApiResult<AppRecord> {
        let kind = if APP_KINDS.contains(&app_type) { app_type } else { "wechat" };
        let mut id = random_hex(5);
        let mut volume_name = format!("zhiwei-data-{id}");
        if let Some(reuse) = reuse_volume {
            // 复用卷：尝试从 <prefix>-data-<10hex> 解析出原 id（对齐 volumeToAppId）。
            if let Some(reused_id) = volume_to_app_id(reuse) {
                if self.find(&reused_id).is_none() {
                    id = reused_id;
                }
            }
            volume_name = reuse.to_string();
        }
        let display = if name.trim().is_empty() {
            auto_app_name(kind, &self.list())
        } else {
            name.trim().to_string()
        };
        let app = AppRecord {
            id: id.clone(),
            name: display,
            app_type: if kind == "wechat" { None } else { Some(kind.to_string()) },
            icon: None,
            container_name: format!("zhiwei-app-{id}"),
            volume_name,
            kasm_user: format!("u{}", random_hex(4)),
            kasm_password: random_hex(24),
            created_at: iso_now(),
            created_by: created_by.to_string(),
            custom_launch: if kind == "custom" { custom_launch.map(|s| s.trim().to_string()) } else { None },
            mem_soft_limit_mb: None,
            mem_hard_limit_mb: None,
            night_restart: None,
            create_error: None,
            create_error_hint: None,
            create_error_at: None,
            image_tag: None,
            idle_sleep: None,
        };
        self.apps.write().unwrap().push(app.clone());
        // 授权成员（对齐 createApp 的 allowedUserIds 循环）。
        for uid in allowed_user_ids {
            users.grant_app(uid, &id);
        }
        self.persist()?;
        Ok(app)
    }

    pub fn rename(&self, id: &str, name: &str) -> ApiResult<serde_json::Value> {
        let n = name.trim().to_string();
        if n.is_empty() || n.chars().count() > 30 {
            return Err(ApiError::BadRequest("应用名称为 1-30 个字符".into()));
        }
        self.mut_one(id, |app| {
            app.name = n;
            Ok(app.public_view())
        })
    }

    pub fn set_avatar(&self, id: &str, icon: Option<&str>) -> ApiResult<serde_json::Value> {
        let v = icon.unwrap_or("").trim().to_string();
        if v.is_empty() {
            return self.mut_one(id, |app| {
                app.icon = None;
                Ok(app.public_view())
            });
        }
        let builtin = {
            let parts: Vec<&str> = v.split(':').collect();
            parts.len() == 2 && parts[0] == "builtin"
                && parts[1].len() >= 1 && parts[1].len() <= 32
                && parts[1].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        };
        if !builtin && !(v.starts_with("data:image/") && v.len() <= 300000) {
            return Err(ApiError::BadRequest("图标格式不合法或过大".into()));
        }
        self.mut_one(id, |app| {
            app.icon = Some(v);
            Ok(app.public_view())
        })
    }

    pub fn set_launch(&self, id: &str, launch: &str) -> ApiResult<serde_json::Value> {
        let cmd = launch.trim();
        if cmd.is_empty() {
            return Err(ApiError::BadRequest("启动命令不能为空".into()));
        }
        if cmd.len() > 500 {
            return Err(ApiError::BadRequest("启动命令最多 500 个字符".into()));
        }
        self.mut_one(id, |app| {
            if app.kind() != "custom" {
                return Err(ApiError::BadRequest("只有自定义应用可以设置启动命令".into()));
            }
            app.custom_launch = Some(cmd.to_string());
            Ok(app.public_view())
        })
    }

    /// 对齐 setAppResources：1-20480 整数，soft < hard，null 清除。
    pub fn set_resources(&self, id: &str, soft: Option<f64>, hard: Option<f64>) -> ApiResult<serde_json::Value> {
        let norm = |v: Option<f64>| -> ApiResult<Option<f64>> {
            match v {
                None => Ok(None),
                Some(x) if x.is_finite() && x.fract() == 0.0 && x >= 1.0 && x <= 20480.0 => Ok(Some(x)),
                _ => Err(ApiError::BadRequest("阈值需为 1-20480 之间的整数（MiB）".into())),
            }
        };
        let s = norm(soft)?;
        let h = norm(hard)?;
        if let (Some(sv), Some(hv)) = (s, h) {
            if sv >= hv {
                return Err(ApiError::BadRequest("soft 阈值需小于 hard 阈值".into()));
            }
        }
        self.mut_one(id, |app| {
            app.mem_soft_limit_mb = s;
            app.mem_hard_limit_mb = h;
            Ok(app.public_view())
        })
    }

    /// 对齐 setInstanceNightRestart：HH:MM 校验、stop != start。
    /// 单应用独立镜像 tag：Some(非空) 指定（validate_tag 校验），Some("") / None 清除回归全局。
    pub fn set_image_tag(&self, id: &str, tag: Option<&str>) -> ApiResult<serde_json::Value> {
        let tag = tag.map(str::trim).unwrap_or("");
        crate::image_registry::validate_tag(tag).map_err(ApiError::BadRequest)?;
        self.mut_one(id, |app| {
            app.image_tag = if tag.is_empty() { None } else { Some(tag.to_string()) };
            Ok(app.public_view())
        })
    }

    /// 记录/清除创建失败原因（对齐 Node repo.apps.setCreateError）。
    /// Some((error, hint)) 写入；None 清除。at 字段随写入刷新。
    pub fn set_create_error(&self, id: &str, v: Option<(&str, &str)>) -> ApiResult<()> {
        if self.find(id).is_none() {
            return Err(ApiError::BadRequest("应用不存在".into()));
        }
        self.mut_one(id, |app| {
            match v {
                Some((err, hint)) => {
                    app.create_error = Some(err.to_string());
                    app.create_error_hint = if hint.is_empty() { None } else { Some(hint.to_string()) };
                    app.create_error_at = Some(chrono::Utc::now().to_rfc3339());
                }
                None => {
                    app.create_error = None;
                    app.create_error_hint = None;
                    app.create_error_at = None;
                }
            }
            Ok(serde_json::Value::Null)
        })
        .map(|_| ())
    }

    pub fn set_night_restart(
        &self,
        id: &str,
        enabled: Option<bool>,
        stop_at: Option<&str>,
        start_at: Option<&str>,
    ) -> ApiResult<serde_json::Value> {
        let hhmm = |v: Option<&str>, fallback: String| -> ApiResult<String> {
            match v {
                None => Ok(fallback),
                Some(s) => {
                    let t = s.trim();
                    if valid_hhmm(t) {
                        Ok(t.to_string())
                    } else {
                        Err(ApiError::BadRequest("时间需为 HH:MM（24 小时制）".into()))
                    }
                }
            }
        };
        self.mut_one(id, |app| {
            let cur = app.night_restart.clone().unwrap_or(NightRestart {
                enabled: None, stop_at: None, start_at: None,
            });
            let stop = hhmm(stop_at, cur.stop_at.clone().unwrap_or_else(|| "23:30".into()))?;
            let start = hhmm(start_at, cur.start_at.clone().unwrap_or_else(|| "01:30".into()))?;
            if stop == start {
                return Err(ApiError::BadRequest("停止时间与启动时间不能相同".into()));
            }
            let next = NightRestart {
                enabled: Some(enabled.unwrap_or(cur.enabled.unwrap_or(false))),
                stop_at: Some(stop),
                start_at: Some(start),
            };
            app.night_restart = Some(next);
            Ok(app.public_view())
        })
    }

    /// 设置单应用休眠策略（1.4.0）：inherit 跟随全局 / off 永不休眠 / custom 独立策略。
    pub fn set_idle_sleep(
        &self,
        id: &str,
        mode: &str,
        idle_minutes: Option<u32>,
        sleep_at: Option<&str>,
        wake_at: Option<&str>,
    ) -> ApiResult<serde_json::Value> {
        let mode = mode.trim();
        if !matches!(mode, "inherit" | "off" | "custom") {
            return Err(ApiError::BadRequest("休眠模式需为 inherit / off / custom".into()));
        }
        let next = if mode == "custom" {
            let minutes = idle_minutes.map(|v| v.clamp(crate::idle_sleep::MIN_IDLE_MINUTES, crate::idle_sleep::MAX_IDLE_MINUTES));
            let hhmm = |v: Option<&str>| -> ApiResult<Option<String>> {
                match v.map(str::trim).filter(|s| !s.is_empty()) {
                    None => Ok(None),
                    Some(s) => crate::idle_sleep::parse_hhmm(s)
                        .map(Some)
                        .ok_or_else(|| ApiError::BadRequest("时间需为 HH:MM（24 小时制）".into())),
                }
            };
            let sleep = hhmm(sleep_at)?;
            let wake = hhmm(wake_at)?;
            if sleep.is_some() && sleep == wake {
                return Err(ApiError::BadRequest("定时休眠与定时唤醒的时刻不能相同".into()));
            }
            if minutes.is_none() && sleep.is_none() && wake.is_none() {
                return Err(ApiError::BadRequest("请至少设置空闲时长或定时休眠/唤醒时刻".into()));
            }
            AppIdleSleep { mode: mode.into(), idle_minutes: minutes, sleep_at: sleep, wake_at: wake }
        } else {
            AppIdleSleep { mode: mode.into(), idle_minutes: None, sleep_at: None, wake_at: None }
        };
        self.mut_one(id, |app| {
            app.idle_sleep = Some(next);
            Ok(app.public_view())
        })
    }

    /// 对齐 setAppMembers：更新所有非 admin 用户的 allowedInstances。
    pub fn set_members(&self, id: &str, member_ids: &[String], users: &crate::users::UserStore) -> ApiResult<()> {
        if self.find(id).is_none() {
            return Err(ApiError::BadRequest("应用不存在".into()));
        }
        let allow: std::collections::HashSet<&str> = member_ids.iter().map(|s| s.as_str()).collect();
        users.set_app_members(id, &allow);
        self.persist()?;
        Ok(())
    }

    /// 对齐 deleteApp：删记录 + 从所有账号可见列表移除。
    pub fn remove(&self, id: &str, users: &crate::users::UserStore) -> ApiResult<()> {
        if self.find(id).is_none() {
            return Err(ApiError::BadRequest("应用不存在".into()));
        }
        self.apps.write().unwrap().retain(|a| a.id != id);
        users.revoke_app(id);
        self.persist()?;
        Ok(())
    }
}

pub fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn volume_to_app_id(volume: &str) -> Option<String> {
    let rest = volume.split("-data-").nth(1)?;
    if rest.len() == 10 && rest.chars().all(|c| c.is_ascii_hexdigit() && c.is_ascii_lowercase() || c.is_ascii_digit()) {
        Some(rest.to_string())
    } else {
        None
    }
}

fn auto_app_name(kind: &str, apps: &[AppRecord]) -> String {
    let label = match kind {
        "chromium" => "Chromium",
        "qq" => "QQ",
        "github" => "GitHub",
        "thunderbird" => "Thunderbird",
        "betterbird" => "Betterbird",
        "workbuddy" => "WorkBuddy",
        "custom" => "自定义应用",
        _ => "微信",
    };
    let used: std::collections::HashSet<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    for n in 1.. {
        let name = format!("{label} {n}");
        if !used.contains(name.as_str()) {
            return name;
        }
    }
    String::new()
}

fn valid_hhmm(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 5 || b[2] != b':' {
        return false;
    }
    let hh = (b[0] as char).to_digit(10).unwrap_or(99) * 10 + (b[1] as char).to_digit(10).unwrap_or(99);
    let mm = (b[3] as char).to_digit(10).unwrap_or(99) * 10 + (b[4] as char).to_digit(10).unwrap_or(99);
    hh < 24 && mm < 60
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hhmm_validation() {
        assert!(valid_hhmm("00:00"));
        assert!(valid_hhmm("23:59"));
        assert!(!valid_hhmm("24:00"));
        assert!(!valid_hhmm("12:60"));
        assert!(!valid_hhmm("1:30"));
    }

    #[test]
    fn github_kind_is_recognized_with_display_and_link_only() {
        assert!(APP_KINDS.contains(&"github"));
        assert!(app_has_feature("github", "display"));
        assert!(app_has_feature("github", "link"));
        assert!(!app_has_feature("github", "ai"));
        assert!(!app_has_feature("github", "notify"));
        assert!(!app_has_feature("github", "sched"));
        assert!(format!("{} 1", auto_app_name("github", &[])).starts_with("GitHub"));
    }

    #[test]
    fn volume_to_id_parses_legacy() {
        assert_eq!(volume_to_app_id("zhiwei-data-abc123def0"), Some("abc123def0".into()));
        assert_eq!(volume_to_app_id("oldapp-data-abc123def0"), Some("abc123def0".into()));
        assert_eq!(volume_to_app_id("zhiwei-data-short"), None);
    }
}
