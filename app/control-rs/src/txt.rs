//! UTF-8 安全的文本截断工具。
//!
//! 背景（2026-生产事故）：`link_open.rs` 对含中文的窗口标题做 `&s[..s.len().min(40)]`
//! 字节切片，第 40 字节落在「记」字中间 → `byte index is not a char boundary` panic，
//! 链接快开循环当场死亡。日志/展示类截断一律走本模块，禁止再对 `str` 做裸字节下标。

/// 按**字符**数截断（≤n chars），用于日志文案。绝不切断多字节字符。
pub fn trunc_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// 按**字节预算**截断：返回不超过 `max_bytes` 的最长合法前缀，用于有宽度/体积约束的展示。
pub fn trunc_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_slice_panic_repro_and_fix() {
        // 复现 09:19 的线上场景：'记'（3 字节）恰好横跨第 40 字节。
        let mut title = "a".repeat(39);
        title.push('记'); // bytes 39..42 → 40 不是字符边界
        title.push_str("载了很长的中文标题");
        assert_eq!(title.len().min(40), 40);
        assert!(!title.is_char_boundary(40));
        // 旧写法 `&title[..title.len().min(40)]` 必 panic（回归证明，捕获后不断言输出）。
        let old = std::panic::catch_unwind(|| {
            let s = title.clone();
            let _ = &s[..s.len().min(40)];
        });
        assert!(old.is_err(), "旧式字节切片在该场景必须 panic");
        // 新工具绝不 panic。
        assert_eq!(trunc_chars(&title, 40).chars().count(), 40);
        assert_eq!(trunc_bytes(&title, 40), "a".repeat(39)); // 退回合法边界 39
    }

    #[test]
    fn trunc_edges() {
        assert_eq!(trunc_chars("知微", 5), "知微");
        assert_eq!(trunc_chars("", 3), "");
        assert_eq!(trunc_bytes("知微", 6), "知微"); // 恰好整串
        assert_eq!(trunc_bytes("知微", 1), ""); // 首字符都放不下
        assert_eq!(trunc_bytes("知微", 4), "知"); // 断在第二字中间 → 回退
        assert_eq!(trunc_bytes("abc", 10), "abc");
    }
}
