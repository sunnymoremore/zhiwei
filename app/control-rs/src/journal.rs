//! 持久日志（对齐 Node `core/journal.ts`）：logs/panel.zw.log 全局 + logs/<appId>.log 单应用。
//! 行戳本地时间 `[2026-12-01 20:52:10.123 LEVEL]`；单文件 512KB 截半保留。

use chrono::{Datelike, Timelike};
use std::io::Write;
use std::path::PathBuf;

const FILE_CAP_BYTES: u64 = 512 * 1024;
const SAFE_ID_RE_LIMIT: usize = 32;

pub fn panel_log_dir() -> PathBuf {
    let data = std::env::var("PANEL_DATA").unwrap_or_else(|_| "/data/registry.json".into());
    PathBuf::from(data).parent().map(|p| p.join("logs")).unwrap_or_else(|| PathBuf::from("/data/logs"))
}

fn stamp_line(level: &str, message: &str) -> String {
    let now = crate::zwtime::now();
    let stamp = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second(),
        now.timestamp_subsec_millis()
    );
    format!("[{stamp} {level}] {message}\n")
}

/// 追加到文件，超过 512KB 截掉前一半（保留最近内容）。
fn append_capped(file: &PathBuf, line: &str) {
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = f.write_all(line.as_bytes());
    }
    if let Ok(meta) = std::fs::metadata(file) {
        if meta.len() > FILE_CAP_BYTES {
            if let Ok(content) = std::fs::read(file) {
                let half = content.len() / 2;
                // 从字节中点向前找换行，截掉前一半
                let cut = content[half..].iter().position(|b| *b == b'\n').map(|i| half + i + 1).unwrap_or(half);
                let tmp = file.with_extension("tmp");
                if std::fs::write(&tmp, &content[cut..]).is_ok() {
                    let _ = std::fs::rename(&tmp, file);
                }
            }
        }
    }
}

/// 全局面板日志（对齐 appendPanelLog）。
pub fn append_panel(level: &str, message: &str) {
    let line = stamp_line(level, message);
    append_capped(&panel_log_dir().join("panel.zw.log"), &line);
    tracing::info!("{level}: {message}");
}

/// 单应用持久日志（对齐 appendInstanceLog）；id 必须是 hex 防路径穿越。
pub fn append_instance(inst_id: &str, message: &str) {
    if !safe_app_id(inst_id) {
        return;
    }
    let line = stamp_line("INFO", message);
    append_capped(&panel_log_dir().join(format!("{inst_id}.log")), &line);
}

/// 读单应用日志全文（对齐 readInstanceLog）。
pub fn read_instance(inst_id: &str) -> String {
    if !safe_app_id(inst_id) {
        return String::new();
    }
    std::fs::read_to_string(panel_log_dir().join(format!("{inst_id}.log"))).unwrap_or_default()
}

/// 读面板全局日志全文（对齐 readPanelLog）。
pub fn read_panel() -> String {
    std::fs::read_to_string(panel_log_dir().join("panel.zw.log")).unwrap_or_default()
}

/// 删除单应用日志（整卷删除时清日志；对齐 deleteInstanceLog）。
pub fn delete_instance(inst_id: &str) {
    if !safe_app_id(inst_id) {
        return;
    }
    let _ = std::fs::remove_file(panel_log_dir().join(format!("{inst_id}.log")));
}

fn safe_app_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= SAFE_ID_RE_LIMIT && id.chars().all(|c| c.is_ascii_hexdigit())
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 按起始时间戳过滤日志行（对齐 filterSince）：无时间戳的行沿用上一行的判定，保留多行堆栈完整。
pub fn filter_since(text: &str, since_ms: i64) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut lines: Vec<&str> = Vec::new();
    let mut keep = false;
    for line in text.split('\n') {
        if let Some(ms) = line_stamp_ms(line) {
            keep = ms >= since_ms;
        }
        if keep {
            lines.push(line);
        }
    }
    lines.join("\n")
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 解析行首 `[YYYY-MM-DD HH:MM:SS.mmm`（兼容旧 UTC ISO 格式）→ epoch ms。
fn line_stamp_ms(line: &str) -> Option<i64> {
    let s = line.strip_prefix('[')?;
    // 新格式
    if let Some(end) = s.find(' ') {
        let date = &s[..end];
        let rest = &s[end + 1..];
        if let Some(sp) = rest.find(|c: char| c == ' ' || c == ']') {
            let time = &rest[..sp];
            let parts: Vec<&str> = time.split('.').collect();
            if parts.len() == 2 {
                let d: Vec<&str> = date.split('-').collect();
                let t: Vec<&str> = parts[0].split(':').collect();
                if d.len() == 3 && t.len() == 3 {
                    let y: i32 = d[0].parse().ok()?;
                    let mo: u32 = d[1].parse().ok()?;
                    let day: u32 = d[2].parse().ok()?;
                    let h: u32 = t[0].parse().ok()?;
                    let mi: u32 = t[1].parse().ok()?;
                    let sec: u32 = t[2].parse().ok()?;
                    let millis: u32 = parts[1].trim_end_matches(|c| c == ']' || c == ' ').parse().ok()?;
                    let dt = chrono::NaiveDate::from_ymd_opt(y, mo, day)?
                        .and_hms_milli_opt(h, mi, sec, millis)?;
                    return Some(dt.and_local_timezone(crate::zwtime::tz()).single()?.with_timezone(&chrono::Utc).timestamp_millis());
                }
            }
        }
    }
    // 旧格式：UTC ISO
    let legacy = s.split(']').next()?;
    let dt = chrono::DateTime::parse_from_rfc3339(legacy.trim()).ok()?;
    Some(dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn stamp_line(offset_ms: i64, level: &str, msg: &str) -> String {
        // 用应用固定时区（zwtime::tz()）而非系统 Local 生成裸时间戳，
        // 与 line_stamp_ms 的「新格式按 zwtime::tz() 解释」一致，使测试不依赖运行机器的系统时区。
        let t = chrono::Utc::now().with_timezone(&crate::zwtime::tz()) - chrono::Duration::milliseconds(offset_ms);
        format!(
            "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {level}] {msg}",
            t.year(), t.month(), t.day(), t.hour(), t.minute(), t.second(), t.nanosecond() / 1_000_000
        )
    }

    #[test]
    fn filter_since_keeps_new_lines_and_attached_stack() {
        let old = stamp_line(60_000, "INFO", "old line");
        let new = stamp_line(1_000, "INFO", "new line");
        let text = format!("{old}\n{new}\n    at foo.bar(baz.java:1)\n    at x.y(z.java:2)");
        let out = filter_since(&text, crate::zwtime::now().timestamp_millis() - 30_000);
        assert!(out.contains("new line"));
        assert!(out.contains("at foo.bar"));
        assert!(!out.contains("old line"));
    }

    #[test]
    fn filter_since_empty_input() {
        assert_eq!(filter_since("", 0), "");
    }

    #[test]
    fn safe_app_id_rejects_path_traversal() {
        assert!(!super::safe_app_id("../etc/passwd"));
        assert!(!super::safe_app_id(""));
        assert!(!super::safe_app_id(&"a".repeat(33)));
        assert!(super::safe_app_id("abc123"));
    }

    #[test]
    fn line_stamp_legacy_utc_iso() {
        // Node STAMP_RE_LEGACY：[2026-01-02T03:04:05.678Z] 无 LEVEL 后缀
        let ms = line_stamp_ms("[2026-01-02T03:04:05.678Z] old legacy line");
        assert!(ms.is_some());
        // 新格式带 LEVEL
        assert!(line_stamp_ms("[2026-01-02 03:04:05.678 INFO] x").is_some());
        assert!(line_stamp_ms("no stamp here").is_none());
    }

    #[test]
    fn instance_log_roundtrip_and_delete() {
        std::env::set_var("PANEL_DATA", std::env::temp_dir().join(format!("zw-journal-test-{}", std::process::id())));
        append_instance("deadbeef", "hello journal");
        assert!(read_instance("deadbeef").contains("hello journal"));
        delete_instance("deadbeef");
        assert!(!read_instance("deadbeef").contains("hello journal"));
        // 非法 id 不落盘
        append_instance("../evil", "nope");
        assert_eq!(read_instance("../evil"), "");
    }
}
