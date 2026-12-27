//! Office 文件（OOXML/ODF 的 zip 容器）条目名规范化。
//!
//! 背景：某些 Windows 打包软件把 zip 条目名里的路径分隔符写成 `\`（如
//! `word\theme/`）。Word/WPS 会宽容地当作 `/` 处理，但内置 Office 编辑器
//! （ranuts/document）的 zip 读取器把任何含 `\` 的条目名判为 path-traversal
//! 直接拒绝（报「ZIP entry "word\theme/" contains an unsafe path」），文档打不开。
//!
//! 修法：`\`→`/` 是 1:1 字节替换，文件名字段长度不变，zip 内所有偏移、
//! 压缩数据与 CRC 完全不受影响（CRC 只覆盖未压缩数据），因此可以就地修补
//! central directory 与 local file header 的文件名字节，无需引入 zip 库重建。
//!
//! 安全性：只按 zip 结构定位文件名字段（EOCD → central directory → local
//! header），不会误伤压缩数据里恰好出现的 PK 签名字节；解析遇到任何不一致
//! 即放弃修补原样返回（宁可让编辑器报原错，也不产出坏文件）。

/// 就地修补 zip 条目名中的 `\` 为 `/`。
/// 返回 `None` 表示无需修改（或不是可解析的 zip）；`Some(bytes)` 为修补后的副本。
pub fn normalize_zip_entry_names(bytes: &[u8]) -> Option<Vec<u8>> {
    // End of Central Directory（PK\x05\x06）：从文件尾往前找（尾部注释最多 64KiB）。
    const EOCD_SIG: &[u8; 4] = b"PK\x05\x06";
    const CD_SIG: &[u8; 4] = b"PK\x01\x02";
    const LFH_SIG: &[u8; 4] = b"PK\x03\x04";

    if bytes.len() < 22 {
        return None;
    }
    let scan_start = bytes.len().saturating_sub(22 + 65535);
    let mut eocd = None;
    let mut i = bytes.len() - 22;
    loop {
        if &bytes[i..i + 4] == EOCD_SIG {
            eocd = Some(i);
            break;
        }
        if i == scan_start {
            break;
        }
        i -= 1;
    }
    let eocd = eocd?;
    let rd16 = |off: usize| -> Option<u16> { Some(u16::from_le_bytes(bytes.get(off..off + 2)?.try_into().ok()?)) };
    let rd32 = |off: usize| -> Option<u32> { Some(u32::from_le_bytes(bytes.get(off..off + 4)?.try_into().ok()?)) };
    let entries = rd16(eocd + 10)? as usize;
    let cd_off = rd32(eocd + 16)? as usize;
    if entries == 0 || cd_off >= bytes.len() {
        return None;
    }

    let mut out = bytes.to_vec();
    let mut changed = false;
    // 走 central directory：每条记录 46 字节定长头 + 变长字段。
    let mut pos = cd_off;
    let mut fixes: Vec<usize> = Vec::new(); // 需同步修补的 local header 偏移
    for _ in 0..entries {
        if pos + 46 > out.len() || &out[pos..pos + 4] != CD_SIG {
            return None;
        }
        let fname_len = rd16(pos + 28)? as usize;
        let extra_len = rd16(pos + 30)? as usize;
        let comment_len = rd16(pos + 32)? as usize;
        let lho = rd32(pos + 42)? as usize;
        if pos + 46 + fname_len > out.len() {
            return None;
        }
        if patch_name(&mut out, pos + 46, fname_len) {
            changed = true;
            fixes.push(lho);
        }
        pos += 46 + fname_len + extra_len + comment_len;
    }

    // 同步修补对应 local file header 的文件名字段（PK\x03\x04：26/28 偏移是长度）。
    for lho in fixes {
        if lho + 30 > out.len() || &out[lho..lho + 4] != LFH_SIG {
            return None; // 结构对不上：放弃整个修补，保持原样
        }
        let fname_len = rd16(lho + 26)? as usize;
        if lho + 30 + fname_len > out.len() {
            return None;
        }
        patch_name(&mut out, lho + 30, fname_len);
    }

    if changed {
        Some(out)
    } else {
        None
    }
}

/// 把 [start, start+len) 内的 `\`(0x5C) 换成 `/`(0x2F)；有变化返回 true。
fn patch_name(buf: &mut [u8], start: usize, len: usize) -> bool {
    let mut hit = false;
    for b in &mut buf[start..start + len] {
        if *b == b'\\' {
            *b = b'/';
            hit = true;
        }
    }
    hit
}

/// 是否为 zip 容器类 Office 文件（按扩展名，OOXML + ODF + 常见宏格式）。
pub fn is_office_zip_name(name: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "docx" | "docm" | "xlsx" | "xlsm" | "pptx" | "pptm" | "odt" | "ods" | "odp")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 手工构造最小 zip（无压缩存储），支持反斜杠条目与数据里的假 PK 签名。
    fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut lfh = Vec::new();
        let mut cd = Vec::new();
        let mut count = 0u16;
        for (name, data) in entries {
            let lho = lfh.len() as u32;
            let nb = name.as_bytes();
            // local file header
            lfh.extend_from_slice(b"PK\x03\x04");
            lfh.extend_from_slice(&20u16.to_le_bytes()); // version
            lfh.extend_from_slice(&0u16.to_le_bytes()); // flags
            lfh.extend_from_slice(&0u16.to_le_bytes()); // method = store
            lfh.extend_from_slice(&0u16.to_le_bytes()); // mtime
            lfh.extend_from_slice(&0u16.to_le_bytes()); // mdate
            lfh.extend_from_slice(&0u32.to_le_bytes()); // crc32
            lfh.extend_from_slice(&(data.len() as u32).to_le_bytes()); // csize
            lfh.extend_from_slice(&(data.len() as u32).to_le_bytes()); // usize
            lfh.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            lfh.extend_from_slice(&0u16.to_le_bytes()); // extra
            lfh.extend_from_slice(nb);
            lfh.extend_from_slice(data);
            // central directory entry
            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes()); // crc
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk
            cd.extend_from_slice(&0u16.to_le_bytes()); // int attrs
            cd.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
            cd.extend_from_slice(&lho.to_le_bytes());
            cd.extend_from_slice(nb);
            count += 1;
        }
        let cd_off = lfh.len() as u32;
        let mut z = lfh;
        z.extend_from_slice(&cd);
        // EOCD
        z.extend_from_slice(b"PK\x05\x06");
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes());
        z.extend_from_slice(&count.to_le_bytes());
        z.extend_from_slice(&count.to_le_bytes());
        z.extend_from_slice(&(cd.len() as u32).to_le_bytes());
        z.extend_from_slice(&cd_off.to_le_bytes());
        z.extend_from_slice(&0u16.to_le_bytes()); // comment len
        z
    }

    #[test]
    fn backslash_entries_are_fixed_in_place() {
        let mut z = build_zip(&[
            ("[Content_Types].xml", b"<?xml version=\"1.0\"?><Types/>"),
            // 目录条目用反斜杠（真实案例：word\theme/），再补一个深层文件
            ("word\\theme/", b""),
            ("word\\theme\\theme1.xml", b"theme-bytes-PK\x03\x04-fake-signature"),
            ("word/document.xml", b"<doc/>"),
        ]);
        let orig_len = z.len();
        let fixed = normalize_zip_entry_names(&z).expect("应识别出需修补");
        assert_eq!(fixed.len(), orig_len, "1:1 替换长度不变");
        z = fixed;
        let s = String::from_utf8_lossy(&z).to_string();
        assert!(s.contains("word/theme/"), "目录条目已规范化");
        assert!(s.contains("word/theme/theme1.xml"), "深层条目已规范化");
        assert!(!s.contains("word\\theme"), "不应再残留反斜杠条目名");
        // 压缩数据里的假 PK 签名不被误改
        assert!(s.contains("theme-bytes-PK\x03\x04-fake-signature"));
        assert!(s.contains("word/document.xml"));
    }

    #[test]
    fn clean_zip_returns_none() {
        let z = build_zip(&[("word/document.xml", b"<doc/>")]);
        assert!(normalize_zip_entry_names(&z).is_none());
    }

    #[test]
    fn garbage_returns_none() {
        assert!(normalize_zip_entry_names(b"not a zip at all...............").is_none());
        assert!(normalize_zip_entry_names(b"").is_none());
        // EOCD 声称的条目数与实际不符 → 放弃
        let mut z = build_zip(&[("a.txt", b"x")]);
        let last = z.len();
        z[last - 12..last - 10].copy_from_slice(&9u16.to_le_bytes()); // total entries 9
        assert!(normalize_zip_entry_names(&z).is_none());
    }

    #[test]
    fn office_zip_name_match() {
        assert!(is_office_zip_name("报告.docx"));
        assert!(is_office_zip_name("XLSX"));
        assert!(is_office_zip_name("a.b.odp"));
        assert!(!is_office_zip_name("photo.jpg"));
        assert!(!is_office_zip_name("archive.zip"));
    }
}
