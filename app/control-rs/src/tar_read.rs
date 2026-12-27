//! tar 读取（对齐 Node `instances/tar-read.ts` + `tar-probe.ts` + `tar-bytecursor.ts`）：
//! 流式顺序扫描归档头（PAX/GNU 长名扩展、校验和、设备文件/越界路径校验所需字段）。
//! 不缓冲 payload 区（数据块边扫边跳过），内存恒定。
use std::io::Read;

pub const BLOCK: usize = 512;

/// 归档格式探测结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Tar,
    Gzip,
    Zip,
    Other,
}

/// 单个 tar 条目（扫描回调）。
#[derive(Debug, Clone)]
pub struct TarEntry {
    pub name: String,
    pub typeflag: u8, // '0' 普通文件 '5' 目录 '2' 符号链接 '1' 硬链接 …
    pub size: u64,
    pub linkname: String,
}

// ---------- 字段解码（对齐 tar-bytecursor） ----------
fn decode_number(b: &[u8]) -> Result<u64, String> {
    if b.is_empty() { return Ok(0); }
    if b[0] & 0x80 != 0 {
        let mut n = (b[0] & 0x7f) as u64;
        for &byte in &b[1..] {
            n = n.wrapping_mul(256).wrapping_add(byte as u64);
        }
        return Ok(n);
    }
    // 八进制文本（只取 [0-7]，忽略空格/\0 填充）
    let s: String = b.iter().map(|&c| c as char).collect();
    let oct: String = s.chars().filter(|c| ('0'..='7').contains(c)).collect();
    if oct.is_empty() { return Ok(0); }
    u64::from_str_radix(&oct, 8).map_err(|_| "tar 头部损坏".to_string())
}

fn checksum_matches(header: &[u8]) -> bool {
    if header.len() < 512 { return false; }
    let stored_str: String = header[148..156].iter().map(|&c| c as char).collect();
    let stored_digits: String = stored_str.chars().filter(|c| ('0'..='7').contains(c)).collect();
    if stored_digits.is_empty() { return false; }
    let stored = u64::from_str_radix(&stored_digits, 8).unwrap_or(0);
    let mut unsigned = 0u64;
    let mut signed = 0i64;
    for (i, &value) in header[..512].iter().enumerate() {
        let v = if (148..156).contains(&i) { 32 } else { value as i64 };
        unsigned = unsigned.wrapping_add(v as u64);
        signed = signed.wrapping_add(if v > 127 { v - 256 } else { v });
    }
    stored == unsigned || stored == (signed as u64)
}

fn nul_string(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

fn parse_pax_records(body: &[u8]) -> Result<std::collections::HashMap<String, String>, String> {
    let mut out = std::collections::HashMap::new();
    let mut offset = 0usize;
    while offset < body.len() {
        let Some(space) = body[offset..].iter().position(|&c| c == b' ') else { break };
        let space = offset + space;
        let len_str = String::from_utf8_lossy(&body[offset..space]).to_string();
        let length: usize = len_str.trim().parse().map_err(|_| "tar 扩展头损坏".to_string())?;
        if length == 0 || offset + length > body.len() {
            return Err("tar 扩展头损坏".to_string());
        }
        let record = String::from_utf8_lossy(&body[space + 1..offset + length - 1]).to_string();
        if let Some(eq) = record.find('=') {
            out.insert(record[..eq].to_string(), record[eq + 1..].to_string());
        }
        offset += length;
    }
    Ok(out)
}

fn _sum_dbg(h:&[u8])->u64{let mut s=0u64;for(i,&v)in h[..512].iter().enumerate(){s+=if (148..156).contains(&i){32}else{v as u64}}s}
// ---------- 嗅探 ----------
/// 从文件头探测格式（对齐 Node sniffArchive：先判 gzip/zip magic，再判 tar 头校验和）。
pub fn sniff_archive(path: &str) -> Result<ArchiveKind, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("打开压缩包失败：{e}"))?;
    let mut magic = [0u8; 4];
    let n = f.read(&mut magic).map_err(|e| e.to_string())?;
    if n >= 2 && magic[0] == 0x1f && magic[1] == 0x8b { return Ok(ArchiveKind::Gzip); }
    if n >= 4 && magic[0] == 0x50 && magic[1] == 0x4b && (magic[2] == 3 || magic[2] == 5) { return Ok(ArchiveKind::Zip); }
    // 回卷后读满 512 判 tar 头；短文件（<512）判 Other
    use std::io::Seek;
    f.seek(std::io::SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut head = [0u8; BLOCK];
    if std::io::Read::read_exact(&mut f, &mut head).is_err() {
        return Ok(ArchiveKind::Other);
    }
    Ok(if checksum_matches(&head) { ArchiveKind::Tar } else { ArchiveKind::Other })
}

/// 读恰好 `n` 字节或干净 EOF。返回 Ok(false) 表示 EOF（未读到任何字节）。
fn read_block<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<bool, String> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => {
                if filled == 0 { return Ok(false); }
                return Err("压缩包不完整（可能上传中断或文件已损坏）".to_string());
            }
            Ok(k) => filled += k,
            Err(e) => return Err(format!("读取失败：{e}")),
        }
    }
    Ok(true)
}

/// 顺序扫描 tar 流，逐条目回调。返回条目数。`on_entry` 返回 Err 立即终止。
pub fn scan_reader<R: Read>(
    r: &mut R,
    on_entry: &mut dyn FnMut(&TarEntry) -> Result<(), String>,
) -> Result<usize, String> {
    let mut count = 0usize;
    let mut carry_pax = std::collections::HashMap::<String, String>::new();
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    loop {
        let mut header = [0u8; BLOCK];
        if !read_block(r, &mut header)? {
            break; // 干净 EOF
        }
        if header.iter().all(|&b| b == 0) {
            break; // 尾部零块
        }
        if !checksum_matches(&header) {
            return Err("不是有效的 tar 包（或文件已损坏）".to_string());
        }
        let typeflag = if header[156] == 0 { b'0' } else { header[156] };
        let size = decode_number(&header[124..136])?;
        let linkname = nul_string(&header[157..257]);

        // 元数据扩展头：吸收 body 后循环（作用于下一个真实条目）
        if typeflag == b'x' || typeflag == b'g' || typeflag == b'L' || typeflag == b'K' {
            if size > 8 * 1024 * 1024 {
                return Err("tar 扩展头过大（文件可能已损坏）".to_string());
            }
            let mut body = vec![0u8; size as usize];
            let padded = ((size as usize + BLOCK - 1) / BLOCK) * BLOCK;
            let mut pad_buf = vec![0u8; padded - size as usize];
            if !read_block(r, &mut body)? { return Err("压缩包不完整".to_string()); }
            if !pad_buf.is_empty() && !read_block(r, &mut pad_buf)? { return Err("压缩包不完整".to_string()); }
            match typeflag {
                b'x' => carry_pax = parse_pax_records(&body)?,
                b'L' => long_name = Some(nul_string(&body)),
                b'K' => long_link = Some(nul_string(&body)),
                _ => {}
            }
            continue;
        }

        // 真实条目：名字（PAX/longname 优先，否则 ustar prefix/base）
        let magic = &header[257..263];
        let base = nul_string(&header[0..100]);
        let mut name = if magic == b"ustar\0" {
            let prefix = nul_string(&header[345..500]);
            if prefix.is_empty() { base } else { format!("{prefix}/{base}") }
        } else { base };
        if let Some(p) = carry_pax.get("path") { name = p.clone(); }
        else if let Some(l) = &long_name { name = l.clone(); }
        let mut ln = linkname;
        if let Some(p) = carry_pax.get("linkpath") { ln = p.clone(); }
        else if let Some(l) = &long_link { ln = l.clone(); }

        carry_pax.clear();
        long_name = None;
        long_link = None;

        // 头部类型（目录/符号链接/硬链接无数据体）
        let has_data = !(typeflag == b'5' || typeflag == b'2' || typeflag == b'1');
        let data_len = if has_data { size } else { 0 };

        let entry = TarEntry { name, typeflag, size: data_len, linkname: ln };
        on_entry(&entry)?;
        count += 1;

        // 跳过数据区（size + 填充到 512 倍数）
        let total = data_len as usize + ((BLOCK - data_len as usize % BLOCK) % BLOCK);
        let mut remaining = total;
        let mut scratch = [0u8; 8192];
        while remaining > 0 {
            let step = remaining.min(scratch.len());
            if !read_block(r, &mut scratch[..step])? {
                return Err("压缩包不完整（数据区提前结束）".to_string());
            }
            remaining -= step;
        }
    }
    Ok(count)
}

/// 扫描磁盘上的归档文件（可选 gzip 解压），逐条目回调。
pub fn scan_archive(
    path: &str,
    gzip: bool,
    on_entry: &mut dyn FnMut(&TarEntry) -> Result<(), String>,
) -> Result<usize, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("打开压缩包失败：{e}"))?;
    let mut reader: Box<dyn Read> = if gzip {
        Box::new(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))
    } else {
        Box::new(std::io::BufReader::new(file))
    };
    scan_reader(&mut reader, on_entry)
}

/// 逐条目解包 tar/tar.gz 流到目标目录（普通文件与目录；符号链接/设备等特殊条目跳过并回调）。
/// 路径穿越防护：条目名逃出目标目录即报错中止（目标目录先清空由调用方负责）。
/// 与 scan_reader 复用同一套头解析逻辑（PAX/长名/ustar prefix）；scan_reader 只扫元数据，
/// 本函数还要写数据体，故独立成环（结构对齐，改头解析时需两边同步）。
pub fn extract_reader<R: Read>(
    r: &mut R,
    dest: &std::path::Path,
    on_entry: &mut dyn FnMut(&TarEntry) -> Result<(), String>,
) -> Result<usize, String> {
    extract_reader_strip(r, dest, None, on_entry)
}

/// 同 extract_reader，但可剥离公共前缀（如 docker archive 的 `/public` 导出条目均带 `public/` 前缀），
/// 并跳过前缀不匹配的条目（其数据区仍会正确消费，不破坏流对齐）。
pub fn extract_reader_strip<R: Read>(
    r: &mut R,
    dest: &std::path::Path,
    strip_prefix: Option<&str>,
    on_entry: &mut dyn FnMut(&TarEntry) -> Result<(), String>,
) -> Result<usize, String> {
    let mut count = 0usize;
    let mut carry_pax = std::collections::HashMap::<String, String>::new();
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    let dest = dest.canonicalize().unwrap_or_else(|_| dest.to_path_buf());
    loop {
        let mut header = [0u8; BLOCK];
        if !read_block(r, &mut header)? {
            break; // 干净 EOF
        }
        if header.iter().all(|&b| b == 0) {
            break; // 尾部零块
        }
        if !checksum_matches(&header) {
            return Err("不是有效的 tar 包（或文件已损坏）".to_string());
        }
        let typeflag = if header[156] == 0 { b'0' } else { header[156] };
        let size = decode_number(&header[124..136])?;
        let linkname = nul_string(&header[157..257]);

        if typeflag == b'x' || typeflag == b'g' || typeflag == b'L' || typeflag == b'K' {
            if size > 8 * 1024 * 1024 {
                return Err("tar 扩展头过大（文件可能已损坏）".to_string());
            }
            let mut body = vec![0u8; size as usize];
            let padded = ((size as usize + BLOCK - 1) / BLOCK) * BLOCK;
            let mut pad_buf = vec![0u8; padded - size as usize];
            if !read_block(r, &mut body)? { return Err("压缩包不完整".to_string()); }
            if !pad_buf.is_empty() && !read_block(r, &mut pad_buf)? { return Err("压缩包不完整".to_string()); }
            match typeflag {
                b'x' => carry_pax = parse_pax_records(&body)?,
                b'L' => long_name = Some(nul_string(&body)),
                b'K' => long_link = Some(nul_string(&body)),
                _ => {}
            }
            continue;
        }

        let magic = &header[257..263];
        let base = nul_string(&header[0..100]);
        let mut name = if magic == b"ustar\0" {
            let prefix = nul_string(&header[345..500]);
            if prefix.is_empty() { base } else { format!("{prefix}/{base}") }
        } else { base };
        if let Some(p) = carry_pax.get("path") { name = p.clone(); }
        else if let Some(l) = &long_name { name = l.clone(); }
        let mut ln = linkname;
        if let Some(p) = carry_pax.get("linkpath") { ln = p.clone(); }
        else if let Some(l) = &long_link { ln = l.clone(); }

        carry_pax.clear();
        long_name = None;
        long_link = None;

        // 可选剥离公共前缀（docker archive 导出目录时条目名带目录名本身）
        let keep = if let Some(prefix) = strip_prefix {
            if let Some(rest) = name.strip_prefix(prefix) {
                name = rest.trim_start_matches('/').to_string();
                !name.is_empty()
            } else {
                false
            }
        } else {
            !name.is_empty()
        };

        let has_data = !(typeflag == b'5' || typeflag == b'2' || typeflag == b'1' || typeflag == b'3' || typeflag == b'4' || typeflag == b'6');
        let data_len = if has_data { size } else { 0 };
        // 前缀不匹配的条目：不回调、不落地，但仍消费其数据区以保持流对齐
        if keep {
            let segs: Vec<&str> = name.split('/').filter(|x| !x.is_empty() && *x != ".").collect();
            if segs.contains(&"..") || (typeflag == b'1' && ln.split('/').any(|x| x == "..")) {
                return Err(format!("压缩包里有越出目标目录的路径（{name}），已拒绝"));
            }
            let entry = TarEntry { name: name.clone(), typeflag, size, linkname: ln };
            on_entry(&entry)?;
            count += 1;

            let target = dest.join(name.replace('\\', "/"));
            if typeflag == b'5' {
                std::fs::create_dir_all(&target).map_err(|e| format!("创建目录 {} 失败：{e}", target.display()))?;
            } else if has_data {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| format!("创建目录 {} 失败：{e}", parent.display()))?;
                }
                let mut out = std::fs::File::create(&target).map_err(|e| format!("创建文件 {} 失败：{e}", target.display()))?;
                let mut remaining = data_len as usize;
                let mut buf = vec![0u8; 256 * 1024];
                while remaining > 0 {
                    let step = remaining.min(buf.len());
                    if !read_block(r, &mut buf[..step])? { return Err("压缩包不完整（数据区提前结束）".to_string()); }
                    std::io::Write::write_all(&mut out, &buf[..step]).map_err(|e| format!("写出 {} 失败：{e}", target.display()))?;
                    remaining -= step;
                }
            }
        }

        // 写出阶段已从流里消费 data_len 字节（keep && has_data 时），这里补齐剩余数据区与填充块。
        // （血泪教训：早先这里误按 data_len+填充再跳一遍，第一个带数据的条目写出后
        // 流就错位到下一个条目的数据区中间，校验和必挂，报「不是有效的 tar 包」。）
        let mut remaining = (data_len as usize + (BLOCK - data_len as usize % BLOCK) % BLOCK)
            - if keep && has_data { data_len as usize } else { 0 };
        let mut scratch = [0u8; 8192];
        while remaining > 0 {
            let step = remaining.min(scratch.len());
            if !read_block(r, &mut scratch[..step])? {
                return Err("压缩包不完整（数据区提前结束）".to_string());
            }
            remaining -= step;
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_tar(entries: &[(&str, &[u8])]) -> Vec<u8> {
        crate::tar::tar_archive(entries)
    }

    #[test]
    fn sniff_detects_tar_and_gzip() {
        let dir = std::env::temp_dir().join(format!("zw-tarsniff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tar_path = dir.join("a.tar");
        let tar = make_tar(&[("config/x", b"hello")]);
        std::fs::write(&tar_path, &tar).unwrap();
        assert_eq!(sniff_archive(tar_path.to_str().unwrap()).unwrap(), ArchiveKind::Tar);
        // gzip
        use flate2::write::GzEncoder;
        use std::io::Write;
        let mut enc = GzEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&tar).unwrap();
        let gz_path = dir.join("a.tar.gz");
        std::fs::write(&gz_path, enc.finish().unwrap()).unwrap();
        assert_eq!(sniff_archive(gz_path.to_str().unwrap()).unwrap(), ArchiveKind::Gzip);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_reads_entries() {
        let dir = std::env::temp_dir().join(format!("zw-tarscan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("b.tar");
        let tar = make_tar(&[("config/a.txt", b"abc"), ("config/sub/b.txt", b"defgh")]);
        std::fs::write(&p, &tar).unwrap();
        let mut names = Vec::new();
        let n = scan_archive(p.to_str().unwrap(), false, &mut |e: &TarEntry| {
            names.push(e.name.clone());
            Ok(())
        }).unwrap();
        assert_eq!(n, 2);
        assert_eq!(names, vec!["config/a.txt".to_string(), "config/sub/b.txt".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_rejects_bad_checksum() {
        let dir = std::env::temp_dir().join(format!("zw-tarbad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("bad.tar");
        std::fs::write(&p, b"this is not a tar archive at all, just text padding to 512".to_vec()).unwrap();
        let r = scan_archive(p.to_str().unwrap(), false, &mut |_: &TarEntry| Ok(()));
        assert!(r.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 回归：extract_reader 早先在写出条目数据后又按 data_len+填充跳过一遍，
    /// 第二个条目起流错位、校验和必挂（编辑器安装 431MB 资源解包全部失败的根因）。
    #[test]
    fn extract_multiple_files_survives_padding() {
        let dir = std::env::temp_dir().join(format!("zw-tarextract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 三个文件：非 512 倍数大小（强制有填充），第二个文件的头必须落在正确位置
        let tar = make_tar(&[
            ("p/a.json", &[7u8; 55925]), // 第一个真实文件（编辑器 manifest.json 同量级）
            ("p/b.html", b"hello editor"),
            ("p/sub/c.txt", &[1u8; 513]),
        ]);
        let tar_path = dir.join("multi.tar");
        std::fs::write(&tar_path, &tar).unwrap();
        let dest = dir.join("out");
        let mut file = std::fs::File::open(&tar_path).unwrap();
        let mut names = Vec::new();
        let n = extract_reader(&mut file, &dest, &mut |e: &TarEntry| {
            names.push(e.name.clone());
            Ok(())
        }).expect("多文件解包不应失败");
        assert_eq!(n, 3, "应解出 3 个条目，实际 {names:?}");
        assert_eq!(std::fs::read(dest.join("p/a.json")).unwrap().len(), 55925);
        assert_eq!(std::fs::read(dest.join("p/b.html")).unwrap(), b"hello editor");
        assert_eq!(std::fs::read(dest.join("p/sub/c.txt")).unwrap().len(), 513);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 回归：docker archive 导出 `/public` 时条目带 `public/` 前缀，须剥离并跳过前缀外条目。
    #[test]
    fn extract_strip_prefix_drops_outer_entries() {
        let dir = std::env::temp_dir().join(format!("zw-tarstrip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tar = make_tar(&[
            ("public/", b""),
            ("public/editor.html", b"<html>editor</html>"),
            ("public/assets/a.js", &[9u8; 600]),
            ("other/ignored.txt", b"should not be extracted"),
        ]);
        let dest = dir.join("out");
        let mut cursor = std::io::Cursor::new(tar);
        let mut names = Vec::new();
        let n = extract_reader_strip(&mut cursor, &dest, Some("public"), &mut |e: &TarEntry| {
            names.push(e.name.clone());
            Ok(())
        }).expect("带前缀解包不应失败");
        assert_eq!(n, 2, "应解出 2 个条目，实际 {names:?}");
        assert_eq!(std::fs::read(dest.join("editor.html")).unwrap(), b"<html>editor</html>");
        assert_eq!(std::fs::read(dest.join("assets/a.js")).unwrap().len(), 600);
        assert!(!dest.join("other/ignored.txt").exists());
        assert!(!dest.join("public").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
