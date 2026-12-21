//! 会话存储：对齐 Node `core/authSessions.ts`。
//! - Map 与落盘均以 token 的 SHA-256 为键，明文 token 只在返回 cookie 时出现。
//! - 升级前的旧会话以明文 token 为键，首次访问自动迁移成哈希键（不踢下线）。
//! - 滑动过期：剩余不足一半时续期到满。
//! - 原子落盘：先写 .tmp 再 rename，权限 0600。
use crate::store::DocStore;
use crate::{config::Config, error::ApiResult};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::RwLock,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    #[serde(rename = "userId")]
    pub user_id: String,
    /// 过期时间（毫秒 epoch），与 Node Date.now() 对齐。
    pub expires: u64,
    /// 本次调用刚续期（auth 层据此刷新 cookie）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slid: Option<bool>,
}

fn hash_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    hex::encode(h.finalize())
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

pub struct SessionStore {
    tokens: RwLock<HashMap<String, SessionRecord>>,
    /// userId → 当前会话键集合（键与 tokens 一致：新会话哈希、旧会话明文）。
    user_tokens: RwLock<HashMap<String, HashSet<String>>>,
    ttl_ms: u64,
    data_file: std::path::PathBuf,
}

impl SessionStore {
    /// 冻结诊断探针：任一会话锁被持有（try_lock 失败）即 true。watchdog OS 线程调用。
    pub fn probe_held(&self) -> bool {
        self.tokens.try_read().is_err() || self.user_tokens.try_read().is_err()
    }

    pub fn load(config: &Config) -> ApiResult<Self> {
        let ttl_ms = config.session_days.saturating_mul(86_400_000);
        let store = Self {
            tokens: RwLock::new(HashMap::new()),
            user_tokens: RwLock::new(HashMap::new()),
            ttl_ms,
            data_file: config.sessions_file(),
        };
        store.restore();
        Ok(store)
    }

    pub fn new(data_file: std::path::PathBuf, ttl_ms: u64) -> Self {
        let store = Self {
            tokens: RwLock::new(HashMap::new()),
            user_tokens: RwLock::new(HashMap::new()),
            ttl_ms,
            data_file,
        };
        store.restore();
        store
    }

    fn link(&self, user_id: &str, key: &str) {
        self.user_tokens.write().unwrap()
            .entry(user_id.to_string()).or_default().insert(key.to_string());
    }

    fn unlink(&self, user_id: &str, key: &str) {
        let mut map = self.user_tokens.write().unwrap();
        if let Some(set) = map.get_mut(user_id) {
            set.remove(key);
            if set.is_empty() { map.remove(user_id); }
        }
    }

    fn restore(&self) {
        // sqlite 主存模式优先读库；无则回退文件（镜像 / 首启兜底）。json 模式行为不变。
        let raw = match crate::store::global_sqlite() {
            Some(st) => match st.load_doc(crate::store::DOC_SESSIONS) {
                Ok(Some(v)) => serde_json::to_string(&v).unwrap_or_default(),
                _ => std::fs::read_to_string(&self.data_file).unwrap_or_default(),
            },
            None => std::fs::read_to_string(&self.data_file).unwrap_or_default(),
        };
        if raw.is_empty() { return; }
        let Ok(saved) = serde_json::from_str::<HashMap<String, SessionRecord>>(&raw) else { return };
        let now = now_ms();
        for (key, rec) in saved {
            if rec.expires > now {
                self.link(&rec.user_id, &key);
                self.tokens.write().unwrap().insert(key, rec);
            }
        }
    }

    fn flush(&self) {
        let now = now_ms();
        let guard = self.tokens.read().unwrap();
        let active: HashMap<&str, &SessionRecord> = guard.iter()
            .filter(|(_, r)| r.expires > now)
            .map(|(k, r)| (k.as_str(), r))
            .collect();
        let value = serde_json::to_value(&active).unwrap_or_else(|_| serde_json::json!({}));
        drop(guard);
        // sqlite 主存：写库失败必须可见；JSON 文件同步镜像写（回滚通道，失败仅告警）。
        if let Some(st) = crate::store::global_sqlite() {
            if let Err(e) = st.save_doc(crate::store::DOC_SESSIONS, value.clone()) {
                tracing::error!("[sessions] 登录会话写入 SQLite 失败：{e}");
            }
        }
        // 会话落盘失败必须可见：它会让用户在面板重启后被静默踢出（旧实现直接 return 丢弃错误）。
        if let Err(e) = crate::fsutil::write_json_atomic(&self.data_file, &value) {
            tracing::error!("[sessions] 登录会话落盘失败：{e}");
        }
    }

    /// 新建会话，返回明文 token（只此一处出现）。
    pub fn create(&self, user_id: &str) -> String {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        let key = hash_token(&token);
        self.tokens.write().unwrap().insert(key.clone(), SessionRecord {
            user_id: user_id.to_string(),
            expires: now_ms() + self.ttl_ms,
            slid: None,
        });
        self.link(user_id, &key);
        self.flush();
        token
    }

    /// 按明文 token 查会话；兼容旧明文键并自动迁移；命中时处理续期与 slid 标记。
    pub fn get(&self, token: &str) -> Option<SessionRecord> {
        let hashed = hash_token(token);
        let now = now_ms();
        // 先查哈希键；未命中再查旧明文键（渐进迁移，不踢下线）
        let (mut rec, from_legacy) = {
            let map = self.tokens.read().unwrap();
            if let Some(r) = map.get(&hashed) {
                if r.expires > now { (Some(r.clone()), false) } else { (None, false) }
            } else {
                let r = map.get(token).filter(|r| r.expires > now).cloned();
                (r, true)
            }
        };
        if from_legacy {
            if let Some(ref mut migrated) = rec {
                let mut map = self.tokens.write().unwrap();
                if let Some(old) = map.remove(token) {
                    map.insert(hashed.clone(), old);
                }
                let user_id = migrated.user_id.clone();
                self.unlink(&user_id, token);
                self.link(&user_id, &hashed);
            }
        }
        let mut rec = rec?;
        // 滑动续期：剩余不足一半
        let remaining = rec.expires.saturating_sub(now);
        if remaining < self.ttl_ms / 2 {
            rec.expires = now + self.ttl_ms;
            rec.slid = Some(true);
            self.tokens.write().unwrap().insert(hash_token(token), rec.clone());
            self.flush();
        }
        Some(rec)
    }

    pub fn destroy(&self, token: Option<&str>) {
        let Some(token) = token else { return };
        let key = hash_token(token);
        let mut map = self.tokens.write().unwrap();
        let removed = map.remove(&key).or_else(|| map.remove(token));
        if let Some(rec) = removed {
            drop(map);
            self.unlink(&rec.user_id, &key);
            self.flush();
        }
    }

    /// 删除某用户除 keep_token 外的所有会话（改密/禁用/删号踢人）。
    pub fn destroy_for_user(&self, user_id: &str, keep_token: Option<&str>) {
        let keep_key = keep_token.map(hash_token);
        let keys: Vec<String> = self.user_tokens.read().unwrap()
            .get(user_id).map(|s| s.iter().cloned().collect()).unwrap_or_default();
        let mut map = self.tokens.write().unwrap();
        for key in keys {
            if keep_key.as_ref() == Some(&key) { continue }
            if let Some(rec) = map.remove(&key) {
                drop(map);
                self.unlink(user_id, &key);
                map = self.tokens.write().unwrap();
                let _ = rec;
            }
        }
        drop(map);
        self.flush();
    }

    pub fn active_count(&self) -> usize {
        let now = now_ms();
        self.tokens.read().unwrap().values().filter(|r| r.expires > now).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_file(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("zw-rs-sess-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn token_hashed_at_rest_and_login_roundtrip() {
        let file = tmp_file("hash");
        let store = SessionStore::new(file.clone(), 30 * 86_400_000);
        let token = store.create("u-1");
        assert_ne!(token.len(), 0);
        let raw = std::fs::read_to_string(&file).unwrap();
        assert!(!raw.contains(&token), "明文 token 不得落盘");
        assert!(raw.contains(&hash_token(&token)), "落盘应为 SHA-256 键");
        let rec = store.get(&token).unwrap();
        assert_eq!(rec.user_id, "u-1");
    }

    #[test]
    fn legacy_plaintext_session_migrates_without_logout() {
        let file = tmp_file("legacy");
        let legacy_token = "plaintext-legacy-token";
        let legacy = serde_json::json!({
            legacy_token: { "userId": "u-old", "expires": now_ms() + 86_400_000 }
        }).to_string();
        std::fs::write(&file, legacy).unwrap();
        let store = SessionStore::new(file.clone(), 30 * 86_400_000);
        let rec = store.get(legacy_token).expect("旧会话须仍有效");
        assert_eq!(rec.user_id, "u-old");
        let raw = std::fs::read_to_string(&file).unwrap();
        assert!(!raw.contains(legacy_token), "迁移后明文键须消失");
        assert!(raw.contains(&hash_token(legacy_token)));
    }

    #[test]
    fn destroy_removes_session() {
        let file = tmp_file("destroy");
        let store = SessionStore::new(file, 30 * 86_400_000);
        let token = store.create("u-2");
        assert!(store.get(&token).is_some());
        store.destroy(Some(&token));
        assert!(store.get(&token).is_none());
    }

    #[test]
    fn sliding_renewal_marks_slid() {
        let file = tmp_file("sliding");
        let ttl = 100_000;
        let store = SessionStore::new(file, ttl);
        let token = store.create("u-3");
        // 人为把过期时间压到剩余不足一半
        {
            let mut map = store.tokens.write().unwrap();
            let key = hash_token(&token);
            map.get_mut(&key).unwrap().expires = now_ms() + 10_000;
        }
        let rec = store.get(&token).unwrap();
        assert_eq!(rec.slid, Some(true));
    }
}
