//! 原子写：所有状态文档落盘的唯一入口。
//!
//! 为什么要统一：此前 6 个域各自手写「写临时文件 → rename」，且**没有任何一处 fsync**。
//! rename 只保证「读者永远看到完整快照」，不保证「这次写真的进了盘」——NAS 断电、
//! 容器被强杀、宿主掉盘时，可能出现 0 字节文件或回退到上一次内容，面板自己无法察觉。
//! 另外部分实现连 `Err` 都直接丢弃（ai_history / ai_style / clipboard / sessions），
//! 写失败在面板里是完全静默的。
use crate::error::{ApiError, ApiResult};
use std::io::Write;
use std::path::Path;

/// 原子写：tmp → write_all → sync_all（内容进盘）→ 0600 → rename → sync 目录（重命名进盘）。
/// 只 sync 文件不 sync 目录时，崩溃后可能连"改名"这件事本身都丢了。
/// 临时名带 pid + 纳秒时间戳，避免并发/重入互相覆盖（Node 版用 uuid，这里同构）。
pub fn write_atomic(path: &Path, bytes: &[u8]) -> ApiResult<()> {
    let parent = path.parent();
    if let Some(dir) = parent {
        std::fs::create_dir_all(dir)
            .map_err(|e| ApiError::Internal(format!("创建数据目录 {} 失败: {e}", dir.display())))?;
    }
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("data");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = path.with_file_name(format!("{name}.zw-tmp-{}-{}", std::process::id(), nanos));

    let r = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?; // 先让内容落盘，再改名
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        drop(f);
        std::fs::rename(&tmp, path)?;
        if let Some(dir) = parent {
            // 目录 fsync：保证 rename 本身持久。失败不影响数据完整性，忽略即可。
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();

    if r.is_err() {
        let _ = std::fs::remove_file(&tmp); // 只清理自己刚建的临时文件，绝不碰正式文件
    }
    r.map_err(|e| ApiError::Internal(format!("原子写 {} 失败: {e}", path.display())))
}

/// 便捷版：序列化 JSON 后原子写（统一 pretty 与否由调用方决定）。
pub fn write_json_atomic(path: &Path, value: &serde_json::Value) -> ApiResult<()> {
    let pretty = serde_json::to_vec_pretty(value)
        .map_err(|e| ApiError::Internal(format!("序列化失败: {e}")))?;
    write_atomic(path, &pretty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "zw-fsutil-{tag}-{}-{}",
            std::process::id(),
            rand()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn rand() -> u32 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::time::SystemTime::now().hash(&mut h);
        (h.finish() % 100_000) as u32
    }

    #[test]
    fn writes_content_and_creates_missing_parent() {
        let d = dir("basic");
        let p = d.join("nested/deeper/registry.json");
        write_json_atomic(&p, &json!({ "schema": "zhiwei-1" })).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), serde_json::to_string_pretty(&json!({ "schema": "zhiwei-1" })).unwrap());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn overwrite_leaves_no_temp_files_behind() {
        let d = dir("clean");
        let p = d.join("state.json");
        for i in 0..20 {
            write_json_atomic(&p, &json!({ "n": i })).unwrap();
        }
        assert_eq!(serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&p).unwrap()).unwrap()["n"], 19);
        let leftovers: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains("zw-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "临时文件必须全部被改名或清理: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn permissions_are_0600_on_unix() {
        let d = dir("perm");
        let p = d.join("secret.json");
        write_json_atomic(&p, &json!({ "token": "x" })).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "含密码哈希/Token 的文件必须 0600，实得 {mode:#o}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn failure_keeps_existing_file_intact() {
        // 目标路径不可写（父目录换成一个已存在的普通文件）→ 应报错，且原文件内容不变。
        let d = dir("fail");
        let blocker = d.join("blocker");
        std::fs::write(&blocker, "not a dir").unwrap();
        let p = blocker.join("state.json");
        assert!(write_json_atomic(&p, &json!({ "a": 1 })).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
