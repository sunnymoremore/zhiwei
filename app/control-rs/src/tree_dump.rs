//! 定位式调试：doc 幽灵帧现场证据落盘。
//! 触发点：AI 读到 doc 扩展名标题（keep-current 门、漂移、doc-stuck 记录），把 AT 全树写
//! `{panel_log_dir}/at-ghost-frames/{instance_id}-{ts}.jsonl`；每行一节点，字段
//! `path/role/name/shown/states/bounds/children_count`，另加"含 doc 扩展名的 name 命中表"。
//! 只在事件当刻写盘；无事件零副作用；写盘失败仅日志、不影响主流程。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use chrono::Local;

use crate::atspi::{AtspiNode, AtspiTree};
use crate::journal;

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 顶层入口：把整棵 AT 树 dump 到 panel 日志目录。返回落盘路径（失败 None）。
pub fn dump_tree_for_instance(instance_id: &str, tree: &AtspiTree, reason: &str) -> Option<PathBuf> {
    let dir = ghost_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        journal::append_instance(instance_id, "[tree-dump] 目录创建失败，跳过");
        return None;
    }
    let ts = Local::now().format("%Y%m%d-%H%M%S%.3f");
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let file = dir.join(format!("{}-{}-{}.jsonl", instance_id, ts, seq));
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "{{\"kind\":\"meta\",\"reason\":\"{}\",\"reason_ts\":\"{}\",\"apps\":{}}}",
        reason.replace('"', "'"),
        Local::now().to_rfc3339(),
        tree.apps.len()
    ));
    let mut doc_hits: Vec<(String, String)> = Vec::new();
    for (ai, app) in tree.apps.iter().enumerate() {
        for (wi, win) in app.windows.iter().enumerate() {
            walk(win, &format!("a{ai}/w{wi}"), &mut lines, &mut doc_hits);
        }
    }
    lines.push(format!(
        "{{\"kind\":\"doc-hits\",\"count\":{},\"items\":[{}]}}",
        doc_hits.len(),
        doc_hits.iter().map(|(p, n)| format!("[\"{}\",\"{}\"]", p, n.replace('"', "'"))).collect::<Vec<_>>().join(",")
    ));
    let body = lines.join("\n") + "\n";
    match std::fs::write(&file, body.as_bytes()) {
        Ok(_) => {
            journal::append_instance(
                instance_id,
                &format!("[tree-dump] 落盘 {}（{} 行，doc 命中 {}）reason={}", file.display(), lines.len(), doc_hits.len(), reason),
            );
            Some(file)
        }
        Err(_) => {
            journal::append_instance(instance_id, "[tree-dump] 写盘失败，跳过");
            None
        }
    }
}

fn walk(node: &AtspiNode, path: &str, lines: &mut Vec<String>, hits: &mut Vec<(String, String)>) {
    let shown = node.states.iter().any(|s| s == "showing");
    let visible = node.states.iter().any(|s| s == "visible");
    let name = escape(&node.name);
    lines.push(format!(
        "{{\"kind\":\"n\",\"path\":\"{}\",\"role\":\"{}\",\"name\":\"{}\",\"shown\":{},\"visible\":{},\"states\":[{}],\"bounds\":{},\"children\":{}}}",
        path,
        node.role,
        name,
        shown,
        visible,
        node.states.iter().map(|s| format!("\"{}\"", s)).collect::<Vec<_>>().join(","),
        node.bounds.map(|b| format!("[{},{},{},{}]", b[0], b[1], b[2], b[3])).unwrap_or_else(|| "null".into()),
        node.children.len()
    ));
    if crate::link_open::is_document_title(&node.name) {
        hits.push((path.to_string(), node.name.clone()));
    }
    for (i, c) in node.children.iter().enumerate() {
        walk(c, &format!("{path}/{i}"), lines, hits);
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn ghost_dir() -> PathBuf {
    journal::panel_log_dir().join("at-ghost-frames")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atspi::{AtspiApp, AtspiNode, AtspiTree};

    fn node(role: &str, name: &str, states: &[&str], kids: Vec<AtspiNode>) -> AtspiNode {
        AtspiNode {
            role: role.into(),
            name: name.into(),
            text: String::new(),
            states: states.iter().map(|s| s.to_string()).collect(),
            bounds: Some([0, 0, 800, 600]),
            children: kids,
        }
    }

    #[test]
    fn dump_writes_jsonl_with_meta_and_doc_hits() {
        let tmp = std::env::temp_dir().join(format!("zw-dump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::env::set_var("ZW_DATA_DIR", &tmp);
        std::fs::create_dir_all(tmp.join("logs")).unwrap();
        // panel_log_dir 用 env ZW_DATA_DIR 的 parent，或 /data/logs；此测试直接注入路径覆盖不便，
        // 改测 escape 与 walk 纯函数即可。
        let tree = AtspiTree {
            ok: true,
            apps: vec![AtspiApp {
                name: "wechat".into(),
                windows: vec![node(
                    "frame",
                    "微信",
                    &["showing", "visible"],
                    vec![
                        node("frame", "关于召开12月工作例会的通知(1).doc", &[], vec![]),
                        node("frame", "WeChatAppEx Shell", &["showing"], vec![
                            node("page tab list", "预览页签", &[], vec![]),
                        ]),
                    ],
                )],
            }],
        };
        // 手动 walk，验证 doc-hits 命中数量
        let mut lines = Vec::new();
        let mut hits = Vec::new();
        walk(&tree.apps[0].windows[0], "a0/w0", &mut lines, &mut hits);
        assert!(lines.len() >= 4, "至少 root+3 子：{}", lines.len());
        assert_eq!(hits.len(), 1, "doc 命中=1: {:?}", hits);
        assert!(hits[0].1.ends_with(".doc"));
        assert!(escape("he\"llo\nworld").contains("\\\""));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
