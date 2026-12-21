//! 文本剪贴板历史（对齐 Node `core/clipboardHistory.ts`）：
//! 全局单桶（所有应用共享）、≤8KB 内存内联、大文本落盘 blob、上限 30 条、
//! 与上一条相同则只刷新时间戳、AI 代发回声抑制（synthetic sends）。
//! 持久化：<PANEL_DATA 父目录>/clipboard-history.zw.json + clipboard-blobs/。
use crate::store::DocStore;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const MAX_HISTORY_ITEMS: usize = 30;
pub const MEMORY_INLINE_LIMIT: usize = 8 * 1024;
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const PREVIEW_CHARS: usize = 80;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardHistoryItem {
    pub id: String,
    pub at: i64,
    pub size: usize,
    pub preview: String,
    pub storage: String, // "memory" | "disk"
    #[serde(skip_serializing, default)]
    pub text: Option<String>,
    #[serde(skip_serializing, default)]
    pub file: Option<String>,
}

struct State {
    items: Vec<ClipboardHistoryItem>,
    loaded: bool,
    synthetic: std::collections::HashMap<String, (String, i64)>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { items: Vec::new(), loaded: false, synthetic: std::collections::HashMap::new() }))
}

fn data_file() -> PathBuf {
    let panel_data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    std::path::Path::new(&panel_data)
        .parent()
        .unwrap_or(std::path::Path::new("/data"))
        .join("clipboard-history.zw.json")
}

fn blob_dir() -> PathBuf {
    data_file().parent().unwrap_or(std::path::Path::new("/data")).join("clipboard-blobs")
}

/// 索引文件可能被手改：只接受纯文件名，防 ../ 穿越。
fn blob_path(file: &str) -> Option<PathBuf> {
    if file.is_empty() || std::path::Path::new(file).file_name().map(|n| n.to_string_lossy() != file).unwrap_or(true) {
        return None;
    }
    Some(blob_dir().join(file))
}

fn make_preview(text: &str) -> String {
    let one_line = text.replace(['\r', '\n'], " ").replace('\t', " ");
    if one_line.chars().count() > PREVIEW_CHARS {
        let truncated: String = one_line.chars().take(PREVIEW_CHARS).collect();
        format!("{truncated}…")
    } else {
        one_line
    }
}

fn load_locked(st: &mut State) {
    if st.loaded {
        return;
    }
    st.loaded = true;
    // sqlite 主存模式优先读库（序列化回字符串复用同一套校验），无则回退文件。
    let raw = match crate::store::global_sqlite() {
        Some(st) => match st.load_doc(crate::store::DOC_CLIPBOARD) {
            Ok(Some(v)) => serde_json::to_string(&v).unwrap_or_default(),
            _ => std::fs::read_to_string(data_file()).unwrap_or_default(),
        },
        None => std::fs::read_to_string(data_file()).unwrap_or_default(),
    };
    let mut stored: Vec<ClipboardHistoryItem> = serde_json::from_str(&raw).unwrap_or_default();
    // 校验：memory 必须带 text；disk 必须有对应 blob
    stored.retain(|it| {
        if it.id.is_empty() {
            return false;
        }
        match it.storage.as_str() {
            "memory" => it.text.is_some(),
            _ => blob_path(it.file.as_deref().unwrap_or("")).map(|p| p.is_file()).unwrap_or(false),
        }
    });
    stored.truncate(MAX_HISTORY_ITEMS);
    st.items = stored;
}

fn save_locked(st: &State) {
    let path = data_file();
    let value = serde_json::to_value(&st.items).unwrap_or_else(|_| serde_json::json!([]));
    // sqlite 主存：写库失败必须可见；JSON 文件同步镜像写（回滚通道）。
    if let Some(sq) = crate::store::global_sqlite() {
        if let Err(e) = sq.save_doc(crate::store::DOC_CLIPBOARD, value.clone()) {
            tracing::error!("[clipboard] 剪贴板历史写入 SQLite 失败：{e}");
        }
    }
    if let Err(e) = crate::fsutil::write_json_atomic(&path, &value) {
        tracing::error!("[clipboard] 剪贴板历史落盘失败：{e}");
    }
}

fn full_text(item: &ClipboardHistoryItem) -> String {
    match item.storage.as_str() {
        "memory" => item.text.clone().unwrap_or_default(),
        _ => {
            let Some(p) = blob_path(item.file.as_deref().unwrap_or("")) else { return String::new() };
            std::fs::read_to_string(p).unwrap_or_default()
        }
    }
}

fn remove_blob(item: &ClipboardHistoryItem) {
    if item.storage == "disk" {
        if let Some(p) = blob_path(item.file.as_deref().unwrap_or("")) {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn public_item(item: &ClipboardHistoryItem) -> ClipboardHistoryItem {
    ClipboardHistoryItem {
        id: item.id.clone(),
        at: item.at,
        size: item.size,
        preview: item.preview.clone(),
        storage: item.storage.clone(),
        text: None,
        file: None,
    }
}

// ---------- AI 代发回声抑制（对齐 recordSyntheticSend / isSyntheticSend） ----------
const SYNTH_TTL_MS: i64 = 20_000;
const SYNTH_WINDOW_MS: i64 = 4_000;

#[allow(dead_code)] // P6b-3c 引擎接入后消费
pub fn record_synthetic_send(instance_id: &str, text: &str) {
    let mut st = state().lock().unwrap();
    st.synthetic.insert(instance_id.to_string(), (text.trim().to_string(), now_ms()));
}

pub fn is_synthetic_send(instance_id: &str, text: &str) -> bool {
    let mut st = state().lock().unwrap();
    let Some((sent, at)) = st.synthetic.get(instance_id).cloned() else { return false };
    let age = now_ms() - at;
    if age > SYNTH_TTL_MS {
        st.synthetic.remove(instance_id);
        return false;
    }
    if age <= SYNTH_WINDOW_MS {
        return true;
    }
    sent == text.trim()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 追加一条。与上一条相同则只刷新时间戳，避免重复发送刷屏。
pub fn add_entry(text: &str) -> Result<ClipboardHistoryItem, String> {
    if text.trim().is_empty() {
        return Err("内容不能为空".into());
    }
    let size = text.len();
    if size > MAX_TEXT_BYTES {
        return Err(format!("内容超过 {}MB，未写入历史", MAX_TEXT_BYTES / 1024 / 1024));
    }
    let mut st = state().lock().unwrap();
    load_locked(&mut st);
    if st.items.first().map(|first| full_text(first) == text).unwrap_or(false) {
        if let Some(first) = st.items.first_mut() {
            first.at = now_ms();
        }
        save_locked(&st);
        return Ok(public_item(&st.items[0]));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let item = if size > MEMORY_INLINE_LIMIT {
        let _ = std::fs::create_dir_all(blob_dir());
        let file = format!("{id}.txt");
        std::fs::write(blob_dir().join(&file), text).map_err(|e| format!("写盘失败: {e}"))?;
        ClipboardHistoryItem { id: id.clone(), at: now_ms(), size, preview: make_preview(text), storage: "disk".into(), text: None, file: Some(file) }
    } else {
        ClipboardHistoryItem { id: id.clone(), at: now_ms(), size, preview: make_preview(text), storage: "memory".into(), text: Some(text.to_string()), file: None }
    };
    st.items.insert(0, item.clone());
    while st.items.len() > MAX_HISTORY_ITEMS {
        if let Some(removed) = st.items.pop() {
            remove_blob(&removed);
        }
    }
    save_locked(&st);
    Ok(public_item(&item))
}

pub fn list_entries() -> Vec<ClipboardHistoryItem> {
    let mut st = state().lock().unwrap();
    load_locked(&mut st);
    st.items.iter().map(public_item).collect()
}

pub fn get_entry(id: &str) -> Option<String> {
    let mut st = state().lock().unwrap();
    load_locked(&mut st);
    st.items.iter().find(|it| it.id == id).map(full_text)
}

pub fn delete_entry(id: &str) -> bool {
    let mut st = state().lock().unwrap();
    load_locked(&mut st);
    let Some(idx) = st.items.iter().position(|it| it.id == id) else { return false };
    remove_blob(&st.items[idx]);
    st.items.remove(idx);
    save_locked(&st);
    true
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 用户确认"在浏览器打开"后移除对应条目（打开用的链接不是要留存的复制内容）。
pub fn remove_entry_by_text(text: &str) -> bool {
    let want = text.trim();
    if want.is_empty() {
        return false;
    }
    let mut st = state().lock().unwrap();
    load_locked(&mut st);
    let Some(idx) = st.items.iter().position(|it| full_text(it).trim() == want) else { return false };
    remove_blob(&st.items[idx]);
    st.items.remove(idx);
    save_locked(&st);
    true
}

pub fn clear_entries() {
    let mut st = state().lock().unwrap();
    load_locked(&mut st);
    for item in st.items.drain(..) {
        remove_blob(&item);
    }
    save_locked(&st);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_env() {
        let dir = std::env::temp_dir().join(format!("zw-clip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("PANEL_DATA", dir.join("registry.json"));
    }

    #[test]
    fn entry_lifecycle_and_dedupe() {
        setup_env();
        clear_entries();
        let item = add_entry("hello world").unwrap();
        assert_eq!(item.storage, "memory");
        assert_eq!(list_entries().len(), 1);
        // 相同内容只刷新时间戳，不新增
        add_entry("hello world").unwrap();
        assert_eq!(list_entries().len(), 1);
        // 大文本落盘
        let big = "x".repeat(MEMORY_INLINE_LIMIT + 1);
        let big_item = add_entry(&big).unwrap();
        assert_eq!(big_item.storage, "disk");
        assert_eq!(get_entry(&big_item.id).unwrap(), big);
        // 删除 disk 条目连带 blob
        assert!(delete_entry(&big_item.id));
        assert_eq!(get_entry(&big_item.id), None);
        // 清空
        clear_entries();
        assert!(list_entries().is_empty());
    }

    #[test]
    fn rejects_empty_and_oversize() {
        setup_env();
        assert!(add_entry("   ").is_err());
        let huge = "y".repeat(MAX_TEXT_BYTES + 1);
        assert!(add_entry(&huge).is_err());
    }

    #[test]
    fn synthetic_send_suppression() {
        setup_env();
        record_synthetic_send("inst-1", "AI 回复内容 ");
        assert!(is_synthetic_send("inst-1", "AI 回复内容"));
        // 双保险①：发送后 4s 短窗内一律视为回声（不依赖文本一致）
        assert!(is_synthetic_send("inst-1", "别的"));
        assert!(!is_synthetic_send("inst-2", "AI 回复内容"));
        // 清掉登记后不再抑制
        state().lock().unwrap().synthetic.remove("inst-1");
        assert!(!is_synthetic_send("inst-1", "别的"));
    }
}

/// 冻结诊断探针（watchdog OS 线程 try_lock）：登记本模块全局 std 锁（停摆案补盲）。
pub fn register_probes() { crate::lock_probe::register("clipboard.state", || state().try_lock().is_err()); }
