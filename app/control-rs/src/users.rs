//! 用户库：读写 registry.json（Rust 后端的唯一主存储）。
//! 注：Node 版后端曾以 SQLite（zhiwei.sqlite）为生产默认主库、registry.json 为镜像；
//! Rust 换栈未保留 SQLite 层（见 README「存储演进」），故此处不再声称与 SQLite 主库互为镜像。
//! 密码用 bcrypt 校验/生成（兼容 Node bcryptjs 产出的 $2a$/$2b$ hash）。
//! 与 Node `core/store/users.ts` 的 publicUserView / 各 mutate 行为逐条对齐。
use crate::{
    error::{ApiError, ApiResult},
    registry::SharedRegistry,
};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub username: String,
    pub role: String,
    #[serde(rename = "passwordHash")]
    pub password_hash: String,
    #[serde(default)]
    pub disabled: bool,
    #[serde(rename = "createdAt", default)]
    pub created_at: Option<String>,
    #[serde(rename = "allowedInstances", default)]
    pub allowed_instances: Vec<String>,
    #[serde(rename = "mustChangePassword", default)]
    pub must_change_password: bool,
    #[serde(rename = "lastLoginAt", default, skip_serializing_if = "Option::is_none")]
    pub last_login_at: Option<String>,
    #[serde(rename = "resetPassword", default, skip_serializing_if = "Option::is_none")]
    pub reset_password: Option<bool>,
    #[serde(rename = "reset_password", default, skip_serializing_if = "Option::is_none")]
    pub reset_password_snake: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct Registry {
    #[serde(default)]
    users: Vec<Account>,
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default)]
    settings: Option<Settings>,
}

#[derive(Debug, Default, Deserialize)]
struct Settings {
    #[serde(default)]
    github: Option<GithubConfig>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct GithubConfig {
    #[serde(default)]
    pub repo: String,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PublicUser {
    pub id: String,
    pub username: String,
    pub role: String,
    pub disabled: bool,
    #[serde(rename = "createdAt")]
    pub created_at: Option<String>,
    #[serde(rename = "permittedApps")]
    pub permitted_apps: Vec<String>,
    #[serde(rename = "mustChangePassword")]
    pub must_change_password: bool,
    #[serde(rename = "lastLoginAt")]
    pub last_login_at: Option<String>,
}

impl Account {
    pub fn public_view(&self) -> PublicUser {
        let permitted = if self.role == "admin" { Vec::new() } else { self.allowed_instances.clone() };
        PublicUser {
            id: self.id.clone(),
            username: self.username.clone(),
            role: self.role.clone(),
            disabled: self.disabled,
            created_at: self.created_at.clone(),
            permitted_apps: permitted,
            must_change_password: self.must_change_password,
            last_login_at: self.last_login_at.clone(),
        }
    }
}

/// Node 的 byCreatedAt：admin 置顶，其余按 createdAt 字符串升序。
fn sort_panel_users(users: &mut [Account]) {
    users.sort_by(|a, b| {
        if a.role == b.role {
            a.created_at.cmp(&b.created_at)
        } else if a.role == "admin" {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
}

fn iso_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub struct UserStore {
    accounts: RwLock<Vec<Account>>,
    github: std::sync::Mutex<GithubConfig>,
    /// 与 AppStore 共享的 registry 文档（统一写回，避免互相覆盖）。
    registry: SharedRegistry,
}

impl UserStore {
    /// 从共享 registry 文档载入（兼容 `users` 与 `accounts` 两种键名）。
    pub fn load(registry: SharedRegistry) -> ApiResult<Self> {
        let reg: Registry = serde_json::from_value(registry.snapshot()).unwrap_or_default();
        let mut accounts = reg.users;
        if accounts.is_empty() {
            accounts = reg.accounts;
        }
        let github = reg.settings.and_then(|s| s.github).unwrap_or_default();
        Ok(Self {
            accounts: RwLock::new(accounts),
            github: std::sync::Mutex::new(github),
            registry,
        })
    }

    /// 启动收尾（Node 语义，Rust 迁移时缺口，此处补齐）：
    /// 1) 账号表为空 → 按环境变量种子唯一系统管理员。全新安装若没有这一步，任何人都无法登录，
    ///    而面板又没有注册入口（设计如此），因此这是首启的**唯一**可用登录路径。
    /// 2) 消费 `resetPassword` 标记：人工编辑 registry.json 给账号加该标记并重启后，
    ///    把密码重置为 admin_password 并清除标记（忘记密码的官方恢复路径，README 已引用）。
    /// 返回值：本次处理的账号数（0 = 无事发生）。
    pub fn bootstrap_admin(&self, admin_user: &str, admin_password: &str) -> ApiResult<usize> {
        let empty = self.accounts.read().unwrap().is_empty();
        if empty {
            let username = if admin_user.trim().is_empty() { "admin".to_string() } else { admin_user.trim().to_string() };
            let password = if admin_password.is_empty() { "wechat".to_string() } else { admin_password.to_string() };
            self.create_member(&username, &password, &[], "admin")?;
            // 出厂默认口令（wechat）首登必须改密——README / CHANGELOG 承诺的「强制安全设置向导」口径，
            // 由 Shell.tsx 依据 mustChangePassword 呈现；Rust 迁移时这段判定缺失，此处补回。
            if password == "wechat" {
                {
                    let mut accounts = self.accounts.write().unwrap();
                    if let Some(acc) = accounts.iter_mut().find(|a| a.username == username) {
                        acc.must_change_password = true;
                    }
                }
                self.persist()?;
            }
            tracing::warn!(
                "[seed] 已按环境变量创建首个系统管理员「{username}」。若密码仍是默认值，请立即在面板「账号」里修改；\
                 对外暴露前请同时配置 ZW_ALLOWED_HOSTS 与反向代理。"
            );
        }
        // resetPassword 标记消费（两种命名都兼容，与 Node 落盘格式一致）
        let mut handled = 0usize;
        // 同型修复：bcrypt 哈希（百 ms 级 CPU）与错误日志（IO）移出 accounts 写锁——
        // 先在短读锁里收集名单，锁外逐条哈希，短写锁回填，失败行释放锁后再打。
        let targets: Vec<String> = {
            let accounts = self.accounts.read().unwrap();
            accounts.iter()
                .filter(|a| a.reset_password == Some(true) || a.reset_password_snake == Some(true))
                .map(|a| a.username.clone())
                .collect()
        };
        let mut hashed: Vec<(String, String)> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        for u in &targets {
            match bcrypt::hash(admin_password, 10) {
                Ok(h) => hashed.push((u.clone(), h)),
                Err(e) => failures.push(format!("{u}：{e}")),
            }
        }
        if !hashed.is_empty() {
            let mut accounts = self.accounts.write().unwrap();
            for acc in accounts.iter_mut() {
                if !(acc.reset_password == Some(true) || acc.reset_password_snake == Some(true)) {
                    continue;
                }
                if let Some((_, h)) = hashed.iter().find(|(u, _)| u == &acc.username) {
                    acc.password_hash = h.clone();
                    acc.reset_password = None;
                    acc.reset_password_snake = None;
                    acc.must_change_password = true;
                    handled += 1;
                }
            }
        }
        for f in &failures {
            tracing::error!("[reset] 密码哈希失败，已跳过 {f}");
        }
        if handled > 0 {
            self.persist()?;
            tracing::warn!("[reset] 已按 resetPassword 标记重置 {handled} 个账号密码，下次登录须改密");
        }
        Ok(if empty { handled + 1 } else { handled })
    }

    /// 测试用：直接从内存构造（不落盘）。
    pub fn from_accounts(accounts: Vec<Account>) -> Self {        Self {
            accounts: RwLock::new(accounts),
            github: std::sync::Mutex::new(GithubConfig::default()),
            registry: Arc::new(crate::registry::RegistryDoc::memory()),
        }
    }

    /// GitHub 公开配置（repo + updatedAt，不含 token）。
    pub fn github_public(&self) -> (String, Option<String>) {
        let g = self.github.lock().unwrap();
        (g.repo.clone(), g.updated_at.clone())
    }

    /// GitHub 完整配置（含 token，仅供服务端 feedback 模块使用，绝不外发）。
    pub fn github_full(&self) -> (String, Option<String>, Option<String>) {
        let g = self.github.lock().unwrap();
        (g.repo.clone(), g.token.clone(), g.updated_at.clone())
    }

    /// 保存 GitHub 配置并原子落盘（只改 settings.github，保留 accounts/apps/schema）。
    /// 对齐 Node `settings.setGithub`：token Some(非空) 设置 token；None/空 保留既有 token
    /// （仅更新 repo + updatedAt）。撤销 token 走 [`Self::clear_github`]。
    pub fn set_github(&self, repo: String, token: Option<String>) -> ApiResult<()> {
        let (_, existing_token, _) = self.github_full();
        let updated_at = iso_now();
        let mut settings = self.registry.get("settings").unwrap_or_else(|| serde_json::json!({}));
        if let Some(obj) = settings.as_object_mut() {
            let mut gh = obj.get("github").cloned().unwrap_or_else(|| serde_json::json!({}));
            if let Some(go) = gh.as_object_mut() {
                go["repo"] = serde_json::json!(repo);
                if let Some(t) = &token {
                    if !t.is_empty() {
                        go["token"] = serde_json::json!(t);
                    }
                    // 空 token：保留既有 token（与 Node setGithubConfig 一致）
                }
                go["updatedAt"] = serde_json::json!(updated_at);
            }
            obj["github"] = gh;
        }
        self.registry.set_and_persist("settings", settings)?;
        // 更新内存缓存（token 不落内存明文之外，仅服务端使用）。
        let final_token = match token {
            Some(t) if !t.is_empty() => Some(t),
            _ => existing_token,
        };
        *self.github.lock().unwrap() = GithubConfig { repo, updated_at: Some(updated_at), token: final_token };
        Ok(())
    }

    /// 撤销 token（保留 repo），对齐 DELETE /api/admin/feedback/config。
    pub fn clear_github(&self) -> ApiResult<()> {
        let (repo, _, _) = self.github_full();
        let updated_at = iso_now();
        let mut settings = self.registry.get("settings").unwrap_or_else(|| serde_json::json!({}));
        if let Some(obj) = settings.as_object_mut() {
            let mut gh = obj.get("github").cloned().unwrap_or_else(|| serde_json::json!({}));
            if let Some(go) = gh.as_object_mut() {
                go["repo"] = serde_json::json!(repo);
                go.remove("token");
                go["updatedAt"] = serde_json::json!(updated_at);
            }
            obj["github"] = gh;
        }
        self.registry.set_and_persist("settings", settings)?;
        *self.github.lock().unwrap() = GithubConfig { repo, updated_at: Some(updated_at), token: None };
        Ok(())
    }

    pub fn find_by_name(&self, username: &str) -> Option<Account> {
        let lower = username.to_lowercase();
        self.accounts.read().unwrap().iter()
            .find(|u| u.username.to_lowercase() == lower)
            .cloned()
    }

    pub fn find_by_id(&self, id: &str) -> Option<Account> {
        self.accounts.read().unwrap().iter()
            .find(|u| u.id == id)
            .cloned()
    }

    /// 校验 bcrypt hash（兼容 Node bcryptjs 生成的 $2a$/$2b$）。
    pub fn check_password(u: &Account, password: &str) -> bool {
        bcrypt::verify(password, &u.password_hash).unwrap_or(false)
    }

    pub fn row_count(&self) -> usize {
        self.accounts.read().unwrap().len()
    }

    /// GET /api/admin/accounts 的账号列表（对齐 listPanelUsers）。
    pub fn list(&self) -> Vec<PublicUser> {
        let mut users = self.accounts.read().unwrap().clone();
        sort_panel_users(&mut users);
        users.iter().map(|u| u.public_view()).collect()
    }

    /// 原子写回 registry.json：只改 accounts/users 键，保留 apps/settings/schema。
    fn persist(&self) -> ApiResult<()> {
        let accounts = self.accounts.read().unwrap();
        let payload = json!(accounts.as_slice());
        drop(accounts);
        let key = if self.registry.get("accounts").is_some() || self.registry.get("users").is_none() {
            "accounts"
        } else {
            "users"
        };
        self.registry.set_and_persist(key, payload)
    }

    /// 暴露共享 registry（供 AppStore 共用同一份文档）。
    pub fn shared_registry(&self) -> SharedRegistry {
        self.registry.clone()
    }

    /// 过滤 app id：只保留 registry.apps 中存在的 id（对齐 normalizeAppIds）。
    fn normalize_app_ids(&self, ids: &[String]) -> Vec<String> {
        let apps = self.registry.get("apps").or_else(|| self.registry.get("instances"))
            .and_then(|v| v.as_array().cloned()).unwrap_or_default();
        let valid: std::collections::HashSet<String> = apps
            .iter().filter_map(|i| i.get("id").and_then(|v| v.as_str()).map(str::to_string)).collect();
        let mut seen = std::collections::HashSet::new();
        ids.iter().filter(|id| valid.contains(id.as_str()) && seen.insert(id.as_str()))
            .cloned().collect()
    }

    /// POST /api/admin/accounts —— createMemberWithRole。
    pub fn create_member(&self, username: &str, password: &str, permitted: &[String], role: &str) -> ApiResult<PublicUser> {
        if self.find_by_name(username).is_some() {
            return Err(ApiError::BadRequest("用户名已存在".into()));
        }
        let account = Account {
            id: uuid::Uuid::new_v4().to_string(),
            username: username.to_string(),
            role: role.to_string(),
            password_hash: bcrypt::hash(password, 10)
                .map_err(|e| ApiError::Internal(format!("密码哈希失败: {e}")))?,
            disabled: false,
            created_at: Some(iso_now()),
            allowed_instances: self.normalize_app_ids(permitted),
            must_change_password: false,
            last_login_at: None,
            reset_password: None,
            reset_password_snake: None,
        };
        self.accounts.write().unwrap().push(account.clone());
        self.persist()?;
        Ok(account.public_view())
    }

    /// POST /api/admin/accounts/:id/role —— admin 不可改。
    pub fn set_role(&self, id: &str, role: &str) -> ApiResult<PublicUser> {
        let mut accounts = self.accounts.write().unwrap();
        let u = accounts.iter_mut().find(|u| u.id == id)
            .ok_or_else(|| ApiError::BadRequest("用户不存在".into()))?;
        if u.role == "admin" {
            return Err(ApiError::BadRequest("不能修改系统管理员的角色".into()));
        }
        u.role = role.to_string();
        let view = u.public_view();
        drop(accounts);
        self.persist()?;
        Ok(view)
    }

    /// POST /api/admin/accounts/:id/apps。
    pub fn set_instances(&self, id: &str, app_ids: &[String]) -> ApiResult<PublicUser> {
        let normalized = self.normalize_app_ids(app_ids);
        let mut accounts = self.accounts.write().unwrap();
        let u = accounts.iter_mut().find(|u| u.id == id)
            .ok_or_else(|| ApiError::BadRequest("用户不存在".into()))?;
        if u.role != "admin" {
            u.allowed_instances = normalized;
        }
        let view = u.public_view();
        drop(accounts);
        self.persist()?;
        Ok(view)
    }

    /// POST /api/admin/accounts/:id/disable —— admin 不可禁用。
    pub fn set_enabled(&self, id: &str, disabled: bool) -> ApiResult<PublicUser> {
        let mut accounts = self.accounts.write().unwrap();
        let u = accounts.iter_mut().find(|u| u.id == id)
            .ok_or_else(|| ApiError::BadRequest("用户不存在".into()))?;
        if u.role == "admin" {
            return Err(ApiError::BadRequest("不能禁用系统管理员".into()));
        }
        u.disabled = disabled;
        let view = u.public_view();
        drop(accounts);
        self.persist()?;
        Ok(view)
    }

    /// POST /api/admin/accounts/:id/reset —— 重置密码并清除 mustChangePassword。
    pub fn reset_password(&self, id: &str, password: &str) -> ApiResult<PublicUser> {
        let hash = bcrypt::hash(password, 10)
            .map_err(|e| ApiError::Internal(format!("密码哈希失败: {e}")))?;
        let mut accounts = self.accounts.write().unwrap();
        let u = accounts.iter_mut().find(|u| u.id == id)
            .ok_or_else(|| ApiError::BadRequest("用户不存在".into()))?;
        u.password_hash = hash;
        u.must_change_password = false;
        let view = u.public_view();
        drop(accounts);
        self.persist()?;
        Ok(view)
    }

    /// POST /api/admin/accounts/:id/rename —— 会话绑定 userId，改名不影响登录态。
    pub fn rename(&self, id: &str, username: &str) -> ApiResult<PublicUser> {
        let name = username.trim().to_string();
        if let Some(existing) = self.find_by_name(&name) {
            if existing.id != id {
                return Err(ApiError::BadRequest("用户名已存在".into()));
            }
        }
        let mut accounts = self.accounts.write().unwrap();
        let u = accounts.iter_mut().find(|u| u.id == id)
            .ok_or_else(|| ApiError::BadRequest("用户不存在".into()))?;
        u.username = name;
        let view = u.public_view();
        drop(accounts);
        self.persist()?;
        Ok(view)
    }

    /// DELETE /api/admin/accounts/:id —— admin 不可删除。
    pub fn remove(&self, id: &str) -> ApiResult<()> {
        let mut accounts = self.accounts.write().unwrap();
        let u = accounts.iter().find(|u| u.id == id)
            .ok_or_else(|| ApiError::BadRequest("用户不存在".into()))?;
        if u.role == "admin" {
            return Err(ApiError::BadRequest("不能删除系统管理员".into()));
        }
        accounts.retain(|u| u.id != id);
        drop(accounts);
        self.persist()?;
        Ok(())
    }

    /// 登录成功后记录 lastLoginAt（不阻塞登录响应）。
    pub fn touch_login(&self, id: &str) {
        {
            let mut accounts = self.accounts.write().unwrap();
            if let Some(u) = accounts.iter_mut().find(|u| u.id == id) {
                u.last_login_at = Some(iso_now());
            }
        }
        let _ = self.persist();
    }

    // ---- 应用授权辅助（供 AppStore 调用；对齐 createApp/setAppMembers/deleteApp 的用户侧更新） ----

    /// 给单个用户授权一个应用（admin 跳过；已授权则幂等）。
    pub fn grant_app(&self, user_id: &str, app_id: &str) {
        let mut accounts = self.accounts.write().unwrap();
        if let Some(u) = accounts.iter_mut().find(|u| u.id == user_id) {
            if u.role != "admin" && !u.allowed_instances.iter().any(|x| x == app_id) {
                u.allowed_instances.push(app_id.to_string());
            }
        }
        drop(accounts);
        let _ = self.persist();
    }

    /// 按成员集合重设某应用的所有者（对齐 setAppMembers）。
    pub fn set_app_members(&self, app_id: &str, allow: &std::collections::HashSet<&str>) {
        let mut accounts = self.accounts.write().unwrap();
        for u in accounts.iter_mut() {
            if u.role == "admin" {
                continue;
            }
            let has = u.allowed_instances.iter().any(|x| x == app_id);
            if allow.contains(u.id.as_str()) && !has {
                u.allowed_instances.push(app_id.to_string());
            } else if !allow.contains(u.id.as_str()) && has {
                u.allowed_instances.retain(|x| x != app_id);
            }
        }
        drop(accounts);
        let _ = self.persist();
    }

    /// 从所有用户可见列表移除一个应用（对齐 deleteApp）。
    pub fn revoke_app(&self, app_id: &str) {
        let mut accounts = self.accounts.write().unwrap();
        for u in accounts.iter_mut() {
            u.allowed_instances.retain(|x| x != app_id);
        }
        drop(accounts);
        let _ = self.persist();
    }

    /// 测试/迁移辅助：以明文密码构造账户（内建 bcrypt hash）。
    pub fn make_test_account(username: &str, password: &str, role: &str) -> Account {
        Account {
            id: format!("test-{}", username),
            username: username.to_string(),
            role: role.to_string(),
            password_hash: bcrypt::hash(password, 10).unwrap_or_default(),
            disabled: false,
            created_at: Some("2026-01-01T00:00:00.000Z".to_string()),
            allowed_instances: Vec::new(),
            must_change_password: false,
            last_login_at: None,
            reset_password: None,
            reset_password_snake: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bcrypt_compatible_with_node_hash() {
        let acc = UserStore::make_test_account("admin", "test-secret-pw", "admin");
        assert!(UserStore::check_password(&acc, "test-secret-pw"));
        assert!(!UserStore::check_password(&acc, "wrong"));
        assert!(acc.password_hash.starts_with("$2"));
    }

    #[test]
    fn admin_permitted_apps_empty() {
        let acc = UserStore::make_test_account("admin", "pw", "admin");
        assert!(acc.public_view().permitted_apps.is_empty());
    }

    #[test]
    fn admin_sorted_first() {
        let store = UserStore::from_accounts(vec![
            UserStore::make_test_account("sub", "pw", "sub"),
            UserStore::make_test_account("admin", "pw", "admin"),
        ]);
        let list = store.list();
        assert_eq!(list[0].role, "admin");
    }

    // —— 首启种子 / 忘记密码恢复（开源全新安装必须能登录）——
    #[test]
    fn bootstrap_seeds_first_admin_on_empty_store() {
        let store = UserStore::from_accounts(vec![]);
        assert_eq!(store.bootstrap_admin("admin", "wechat").unwrap(), 1);
        let acc = store.find_by_name("admin").expect("空库必须种子首管理员");
        assert_eq!(acc.role, "admin");
        assert!(UserStore::check_password(&acc, "wechat"));
        assert!(acc.must_change_password, "出厂默认口令必须强制首登改密（README 承诺）");
    }

    #[test]
    fn bootstrap_strong_env_password_does_not_force_change() {
        let store = UserStore::from_accounts(vec![]);
        store.bootstrap_admin("admin", "Str0ng-Pass!2026").unwrap();
        let acc = store.find_by_name("admin").unwrap();
        assert!(!acc.must_change_password, "用户已自带强口令，不再强制改密");
        assert!(UserStore::check_password(&acc, "Str0ng-Pass!2026"));
    }

    #[test]
    fn bootstrap_does_not_touch_existing_accounts() {
        let store = UserStore::from_accounts(vec![UserStore::make_test_account("admin", "test-secret-pw", "admin")]);
        assert_eq!(store.bootstrap_admin("admin", "wechat").unwrap(), 0);
        assert_eq!(store.row_count(), 1, "已有账号时不得重复建号");
        assert!(UserStore::check_password(&store.find_by_name("admin").unwrap(), "test-secret-pw"), "存量密码不得被覆盖");
    }

    #[test]
    fn bootstrap_consumes_reset_password_flag() {
        let mut acc = UserStore::make_test_account("admin", "oldpw", "admin");
        acc.reset_password = Some(true);
        let store = UserStore::from_accounts(vec![acc]);
        assert_eq!(store.bootstrap_admin("admin", "newpw").unwrap(), 1);
        let acc = store.find_by_name("admin").unwrap();
        assert!(UserStore::check_password(&acc, "newpw"));
        assert_eq!(acc.reset_password, None, "标记必须消费掉，否则每次重启都会重置密码");
        assert!(acc.must_change_password, "重置后下次登录要求改密");
    }
}
