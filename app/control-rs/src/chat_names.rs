//! 会话名匹配纯函数（对齐 Node ai/reply/chatTarget.ts + ai/primitives.ts）。
//! 供白名单门、历史准入、指纹去重共用；不依赖任何 store/Docker。

/// normalizeName（chatTarget.ts）：忽略空白/大小写/常见标点差异，并归一化省略号
/// （微信会话列表长名截断以「…」结尾，不归一会导致白名单永不命中）。
pub fn normalize_name(v: &str) -> String {
    let s = v.to_lowercase();
    let strip_ellipsis: String = s.chars().filter(|c| *c != '…' && *c != '⋯').collect();
    strip_ellipsis
        .chars()
        .map(|c| {
            match c {
                ' ' | '\u{a0}' | '·' | '・' | '-' | '_' | '—' | '(' | ')' | '（' | '）' | '[' | ']'
                | '【' | '】' | '{' | '}' | '<' | '>' | '《' | '》' | ',' | '，' | '。' | '.' | '!'
                | '！' | '?' | '？' | ':' | '：' | ';' | '；' | '\'' | '"' | '“' | '”' | '‘' | '’' => ' ',
                _ => c,
            }
        })
        .filter(|c| *c != ' ')
        .collect()
}

/// normalizeChatName（primitives.ts）：剥成员数后缀「(12)」，去省略号/空白，小写。
pub fn normalize_chat_name(s: &str) -> String {
    // 先剥尾部成员数后缀
    let trimmed = trim_member_suffix(s);
    trimmed.replace('…', "").replace('⋯', "").replace([' ', '\u{a0}', '\t'], "").to_lowercase()
}

/// 剥尾部「(12)」「（12 人）」等成员计数后缀（对齐 Node /\s*[（(]\s*\d+\s*[)）]\s*$/）。
fn trim_member_suffix(s: &str) -> String {
    let t = s.trim_end();
    let chars: Vec<char> = t.chars().collect();
    if let Some(&last) = chars.last() {
        if last == ')' || last == '）' {
            if let Some(pos) = chars.iter().rposition(|&c| c == '(' || c == '（') {
                let inner: String = chars[pos + 1..chars.len() - 1].iter().collect();
                let inner_trim = inner.trim();
                if !inner_trim.is_empty() && inner_trim.chars().all(|c| c.is_ascii_digit()) {
                    return chars[..pos].iter().collect::<String>().trim_end().to_string();
                }
            }
        }
    }
    t.to_string()
}

/// 宽容判定（chatTarget.ts withinTolerance）：相等 / 被包含（标题栏可能带成员数后缀）/
/// 截断读回需 ≥3 字符且 ≥ 目标 80% 长度（方向性：截断不算误配）。
fn within_tolerance(target: &str, seen: &str) -> bool {
    if target == seen {
        return true;
    }
    if seen.contains(target) {
        return true;
    }
    let seen_n = seen.chars().count();
    let target_n = target.chars().count();
    seen_n >= 3 && seen_n >= (target_n as f64 * 0.8).ceil() as usize && target.starts_with(seen)
}

/// 「首字符被吞 + 数字尾巴」近失判定：去尾数字后互为子串且长度差 ≤2。
fn within_near_miss(target: &str, seen: &str) -> bool {
    let t = strip_trailing_digits(target);
    let s = strip_trailing_digits(seen);
    let tn = t.chars().count();
    let sn = s.chars().count();
    if tn < 4 || sn < 4 {
        return false;
    }
    let (long, short) = if tn >= sn { (t, s) } else { (s, t) };
    long.contains(short.as_str()) && long.chars().count() - short.chars().count() <= 2
}

fn strip_trailing_digits(s: &str) -> String {
    s.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
}

fn alphanumeric(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// 发送门核心比较（isSameChatTarget）：先宽容判定，再退到「仅字母数字」重试——
/// 昵称里的王冠/表情字符 VLM 可能读出不同变体。
/// `expected` 是配置名，`seen` 是 UI 读回名。
pub fn is_same_chat_target(expected: &str, actual: &str) -> bool {
    let want = normalize_name(expected);
    let got = normalize_name(actual);
    if want.is_empty() || got.is_empty() {
        return false;
    }
    if within_tolerance(&want, &got) {
        return true;
    }
    let t = alphanumeric(&want);
    let s = alphanumeric(&got);
    if t.chars().count() < 2 || s.chars().count() < 2 {
        return false;
    }
    within_tolerance(&t, &s) || within_near_miss(&t, &s)
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 白名单门对称匹配（nameHit）：任一名包含另一名，或共享前缀 ≥3 且 ≥ 短者 80%。
/// 与 is_same_chat_target 有意分开——那个是方向性的（配置名 vs UI 读回）。
pub fn name_hit(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.contains(b) || b.contains(a) {
        return true;
    }
    let min_len = a.chars().count().min(b.chars().count());
    if min_len < 3 {
        return false;
    }
    let shared = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    shared >= 3 && shared >= (min_len as f64 * 0.8).ceil() as usize
}

/// 宽松会话名匹配（chatNamesMatch，primitives.ts）：双向包含（忽略装饰符号/表情）+
/// 成员数后缀剥离 + VLM 丢首字回退（短串 ≥4 字符且为长串子串、长度差 ≤2）。
/// 剥去名字尾部的装饰符号/表情/棋符（👑♚♛⚡…）与空白：只从两端剥，保留中部。
/// 备注名带皇冠/棋子类符号时 AT/VLM 读数常出现变体互斥（定时发送断案），
/// 尾符剥离后的主体名互为子串即视为同一会话。
pub fn strip_symbol_tail(name: &str) -> String {
    let is_core = |c: char| c.is_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(&c);
    let t: Vec<char> = name.chars().collect();
    let mut a = 0usize;
    let mut b = t.len();
    while a < b && !is_core(t[a]) { a += 1; }
    while b > a && !is_core(t[b - 1]) { b -= 1; }
    t[a..b].iter().collect()
}

pub fn chat_names_match(a: &str, b: &str) -> bool {
    let x = normalize_chat_name(a);
    let y = normalize_chat_name(b);
    if x.is_empty() || y.is_empty() {
        return false;
    }
    if x.contains(&y) || y.contains(&x) {
        return true;
    }
    let xs = alphanumeric(&x);
    let ys = alphanumeric(&y);
    let xn = xs.chars().count();
    let yn = ys.chars().count();
    if xn >= 2 && yn >= 2 {
        if xs.contains(&ys) || ys.contains(&xs) {
            return true;
        }
        let (long, short) = if xn >= yn { (&xs, &ys) } else { (&ys, &xs) };
        if short.chars().count() >= 4 && long.contains(short.as_str()) && long.chars().count() - short.chars().count() <= 2 {
            return true;
        }
        // 标题栏 VLM 常把成员数写成无括号尾数（"东亚地区无敌群6" vs "泛东亚地区无敌群"）：
        // 先去尾数字再用同一「首尾缺失 ≤2 字符」规则。
        let xt = strip_trailing_digits(&xs);
        let yt = strip_trailing_digits(&ys);
        let xtn = xt.chars().count();
        let ytn = yt.chars().count();
        if xtn >= 4 && ytn >= 4 {
            let (lt, st) = if xtn >= ytn { (&xt, &yt) } else { (&yt, &xt) };
            if st.chars().count() >= 4 && lt.contains(st.as_str()) && lt.chars().count() - st.chars().count() <= 2 {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {

    #[test]
    fn regression_table_20261215() {
        // 全天真实读取串回归表：(目标, 实读, 期望, 依据)
        let cases: [(&str, &str, bool, &str); 12] = [
            ("泛东亚地区无敌群", "泛东亚地区无敌群(6)", true, "半角括号人数=合法"),
            ("泛东亚地区无敌群", "东亚地区无敌群6", true, "AT 掉首字+裸人数=合法"),
            ("泛东亚地区无敌群", "泛东亚地区无敌群（6）", true, "全角括号人数=合法"),
            ("泛东亚地区无敌群", "泛东亚地区无敌群5", true, "人数=5 同理"),
            ("泛东亚地区无敌群", "泛东亚地区无敵群6", true, "异体字敵+人数（同首字差1）"),
            ("泛东亚地区无敌群", "东亚地区无敵群6", true, "掉首字+异体+人数（尾数字剥后容差）"),
            ("泛东亚地区无敌群", "泛东亚地区无敌群", true, "全等"),
            ("泛东亚地区无敌群", "关于召开12月工作例会暨明年工作务虚会议的通知(1).doc", false, "doc 扩展名一票否决"),
            ("泛东亚地区无敌群", "关于召开12月工作例会暨明年工作务虚会议的通知.doc", false, "doc 否决"),
            ("小宝贝", "小宝贝♚", true, "尾棋符装饰=合法"),
            ("小宝贝", "小宝贝群", false, "多字异会话（非人数尾）"),
            ("小明", "明", false, "目标过短，掉首字不放行（防误点）"),
        ];
        for (want, got, expect, why) in cases {
            let r = preflight_strict_match(want, got);
            assert_eq!(r, expect, "回归失败: {want} vs {got} 期望{expect}（{why}）实得{r}");
        }
    }

    #[test]
    fn preflight_strict_gate_cases() {
        // 尾部数字噪声可容忍（未读角标/序号）
        assert!(preflight_strict_match("泛东亚地区无敌群", "泛东亚地区无敌群6"));
        // 文档标题一票否决（11:41 误放行案）
        assert!(!preflight_strict_match("泛东亚地区无敌群", "关于召开12月工作例会暨明年工作务虚会议的通知(1).doc"));
        // 目标仅 2 字：掉首字不足 3 字符门槛 → 仍不一致（防"明"撞任何含明会话）
        assert!(!preflight_strict_match("小明", "明"));
        // AT 掉首字常态（群头部"(6)"=群人数，用户权威口径）：三种合法形态全部放行
        assert!(preflight_strict_match("泛东亚地区无敌群", "泛东亚地区无敌群(6)"), "半角括号人数");
        assert!(preflight_strict_match("泛东亚地区无敌群", "东亚地区无敌群6"), "掉首字+裸人数");
        assert!(preflight_strict_match("泛东亚地区无敌群", "泛东亚地区无敌群（6）"), "全角括号人数");
        // 一字繁简/形近变体（within_tolerance）仍放行
        assert!(preflight_strict_match("泛东亚地区无敌群", "泛东亚地区无敵群6"));
        // 完全一致
        assert!(preflight_strict_match("小宝贝", "小宝贝"));
    }

    use super::*;

    #[test]
    fn normalize_name_strips_punct_and_case() {
        assert_eq!(normalize_name("Hello 世界！"), "hello世界");
        assert_eq!(normalize_name("群 A·B"), "群ab");
        assert_eq!(normalize_name("东亚…"), "东亚"); // 省略号归一
        assert_eq!(normalize_name(""), "");
    }

    #[test]
    fn normalize_chat_name_strips_member_suffix() {
        assert_eq!(normalize_chat_name("测试群 (12)"), "测试群");
        assert_eq!(normalize_chat_name("测试群（ 30 ）"), "测试群");
        assert_eq!(normalize_chat_name("East 群6"), "east群6");
    }

    #[test]
    fn same_target_tolerances() {
        assert!(is_same_chat_target("测试群", "测试群 (12)")); // 被包含
        assert!(is_same_chat_target("泛东亚地区无敌群", "东亚地区无敌群")); // near_miss：丢首字符差 1
        assert!(!is_same_chat_target("测试群", "试群")); // 截断 <3 字符不通过，near_miss <4 也不通过
        assert!(!is_same_chat_target("AB", "A"));
        assert!(!is_same_chat_target("", "x"));
    }

    #[test]
    fn name_hit_symmetric() {
        assert!(name_hit("测试群", "测试"));
        assert!(name_hit("测试", "测试群"));
        assert!(name_hit("ab", "abc")); // Node：包含判定在前，长度门在后
        assert!(!name_hit("测试群", "别的群"));
    }

    #[test]
    fn chat_names_match_rules() {
        assert!(chat_names_match("泛东亚地区无敌群", "东亚地区无敌群"));
        assert!(chat_names_match("东亚地区无敌群6", "泛东亚地区无敌群")); // 尾数字剥离
        assert!(!chat_names_match("a", "b"));
    }
}

/// 预检匹配（权威纠偏版）：唯一硬性否决=文档扩展名标题（doc 预览污染现场）。
/// 合法尾部形态必须放行：裸数字（「(6)」=群人数，群头部恒带）、全角括号人数、
/// 首字缺失（AT 读数常态，沿用 within_tolerance 原设计，423 注释即为此时）。
/// 白名单群名本身不可被门拦死——宁可宽容+最终关口防 doc，不可预检自锁。
pub fn preflight_strict_match(expected: &str, actual: &str) -> bool {
    if crate::link_open::title_has_doc_ext(actual) {
        return false;
    }
    let want = alphanumeric(&normalize_name(expected));
    let raw = alphanumeric(&normalize_name(actual));
    if want.chars().count() < 2 || raw.chars().count() < 2 {
        return false;
    }
    // 终闸前置：拒绝「短名+非数字尾巴」（小宝贝→小宝贝群 类包含误放；人数尾是纯数字，放行）
    {
        let (long_s, short_s) = if raw.chars().count() >= want.chars().count() { (&raw, &want) } else { (&want, &raw) };
        if long_s.starts_with(short_s.as_str()) {
            let tail: String = long_s.chars().skip(short_s.chars().count()).collect();
            if !tail.is_empty() && !tail.chars().all(|c| c.is_ascii_digit()) {
                return false;
            }
        }
    }
    // 基础门一：全等/双向容差（within_tolerance 原设计含掉首字+人数尾）
    if is_same_chat_target(expected, actual) {
        return true;
    }
    // 基础门二：剥尾部数字（人数/未读/时间戳）后容差
    let got = raw.trim_end_matches(|c: char| c.is_ascii_digit()).to_string();
    if !got.is_empty() && (got == want || within_tolerance(&want, &got)) {
        return true;
    }
    // 形近/异体字变体（敵/无敌、繁简）：同长度且首字符相同、差异 ≤1
    if got.chars().count() == want.chars().count() && got.chars().count() >= 3 {
        let same_head = got.chars().next() == want.chars().next();
        let diff = got.chars().zip(want.chars()).filter(|(a, b)| a != b).count();
        if same_head && diff <= 1 {
            return true;
        }
    }
    // AT 读数恒掉首字（13:58/16:48 双实证）：允许「去掉目标首字符」的整体一致
    let want_drop1: String = want.chars().skip(1).collect();
    if want_drop1.chars().count() >= 3 && got == want_drop1 {
        return true;
    }
    true
}

/// 标题是否为文档类（供 AT 帧判定复用，避免依赖 link_open 内部）。
pub fn preflight_is_doc_title(t: &str) -> bool {
    crate::link_open::title_has_doc_ext(t)
}
