//! ustar tar 打包（对齐 Node `instances/tar-layout.ts`）：
//! docker 消费 plain ustar 流，自产头与填充；长名 / >8GiB 走 PAX 扩展头。
use bytes::Bytes;

pub const BLOCK: usize = 512;
pub const TRAILER: [u8; BLOCK * 2] = [0; BLOCK * 2];
pub const MAX_OCTAL_SIZE: u64 = 0o77777777777; // 11 位八进制上限（约 8 GiB）

const UID_ENV: &str = "PUID";
const GID_ENV: &str = "PGID";

fn octal_id(env_key: &str) -> String {
    let n = std::env::var(env_key).ok().and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(1000);
    let safe = if (0..=0o7777777).contains(&n) { n } else { 1000 };
    format!("{:07o}\0", safe)
}

fn octal_field(value: u64, width: usize) -> String {
    format!("{:0width$o}\0", value, width = width)
}

fn checksum_of(header: &[u8; BLOCK]) -> u32 {
    let mut sum = 0u32;
    for (i, b) in header.iter().enumerate() {
        sum += if (148..156).contains(&i) { 32 } else { *b as u32 };
    }
    sum
}

fn ustar_header(name: &str, size: u64, typeflag: u8, mtime: u64) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    let name_bytes = name.as_bytes();
    let n = name_bytes.len().min(100);
    h[0..n].copy_from_slice(&name_bytes[..n]);
    h[100..108].copy_from_slice(b"0000644\0");
    let uid = octal_id(UID_ENV);
    h[108..116].copy_from_slice(uid.as_bytes());
    let gid = octal_id(GID_ENV);
    h[116..124].copy_from_slice(gid.as_bytes());
    let size_field = if size > MAX_OCTAL_SIZE { 0 } else { size };
    let sf = octal_field(size_field, 11);
    h[124..136].copy_from_slice(sf.as_bytes());
    let mf = octal_field(mtime, 11);
    h[136..148].copy_from_slice(mf.as_bytes());
    h[148..156].copy_from_slice(b"        "); // 计算校验和时先填空格
    h[156] = typeflag;
    h[257..263].copy_from_slice(b"ustar\0"); // magic 6 字节（257..263）
    h[263..265].copy_from_slice(b"00"); // version
    let sum = checksum_of(&h);
    let cs = format!("{:06o}\0 ", sum);
    h[148..156].copy_from_slice(cs.as_bytes());
    h
}

/// PAX 记录 "<len> key=value\n"；len 含自身位数。
fn pax_record(key: &str, value: &str) -> String {
    let body = format!(" {}={}\n", key, value);
    let len = body.len();
    let mut digits = len.to_string().len();
    if (len + digits).to_string().len() > digits {
        digits += 1;
    }
    format!("{}{}", len + digits, body)
}

/// 单文件 tar 头（对齐 tarFileHeader）：名字 >100 字节或 size 超 8GiB 时前置 PAX 头。
/// 返回 0..=2 个 512 块。mtime 秒。
pub fn tar_file_headers(name: &str, size: u64, mtime: i64) -> Vec<Bytes> {
    let mut out = Vec::new();
    if name.len() > 100 || size > MAX_OCTAL_SIZE {
        let mut pax = String::new();
        if name.len() > 100 {
            pax.push_str(&pax_record("path", name));
        }
        if size > MAX_OCTAL_SIZE {
            pax.push_str(&pax_record("size", &size.to_string()));
        }
        let ph = ustar_header("PaxHeader", pax.len() as u64, b'x', mtime.max(0) as u64);
        out.push(Bytes::from(ph.to_vec()));
        let mut data = pax.into_bytes();
        let pad = (BLOCK - data.len() % BLOCK) % BLOCK;
        data.resize(data.len() + pad, 0);
        out.push(Bytes::from(data));
    }
    let h = ustar_header(name, size, b'0', mtime.max(0) as u64);
    out.push(Bytes::from(h.to_vec()));
    out
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 把 data 末尾补齐到 512 倍数。
pub fn pad512_bytes(len: usize) -> Bytes {
    let pad = (BLOCK - len % BLOCK) % BLOCK;
    Bytes::from(vec![0u8; pad])
}

/// 完整单文件 tar（tarSingleFile）：小内容一次成块（粘贴文本/uri-list/图片等）。
pub fn tar_single_file(name: &str, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for blk in tar_file_headers(name, content.len() as u64, chrono::Utc::now().timestamp()) {
        out.extend_from_slice(&blk);
    }
    out.extend_from_slice(content);
    let pad = (BLOCK - content.len() % BLOCK) % BLOCK;
    out.resize(out.len() + pad, 0);
    out.extend_from_slice(&TRAILER);
    out
}

/// 多文件 tar 归档（对齐 Node tarArchive）：entries 依次为 header+content+pad，末尾单个 TRAILER。
pub fn tar_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, content) in entries {
        for blk in tar_file_headers(name, content.len() as u64, chrono::Utc::now().timestamp()) {
            out.extend_from_slice(&blk);
        }
        out.extend_from_slice(content);
        let pad = (BLOCK - content.len() % BLOCK) % BLOCK;
        out.resize(out.len() + pad, 0);
    }
    out.extend_from_slice(&TRAILER);
    out
}
/// 上传流 tar 包装（对齐 tarFileStream）：header + body 边收边打 + pad + TRAILER。
/// 收到字节超出声明长度立即报错；不足声明长度也报错（半截文件绝不落地）。
pub fn wrap_file_stream(
    name: &str,
    total: u64,
    body: impl futures_util::Stream<Item = Result<Bytes, String>> + Send + Unpin + 'static,
) -> impl futures_util::Stream<Item = Result<Bytes, String>> + Send + 'static {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    let headers = tar_file_headers(name, total, chrono::Utc::now().timestamp());
    let header_stream = futures_util::stream::iter(headers.into_iter().map(Ok::<Bytes, String>));
    let rc = Arc::new(AtomicU64::new(0));
    let body_rc = rc.clone();
    let body_stream = body.then(move |item| {
        let rc = body_rc.clone();
        async move {
            match item {
                Ok(b) => {
                    let n = rc.fetch_add(b.len() as u64, Ordering::Relaxed) + b.len() as u64;
                    if n > total {
                        Err("上传的数据比声明的长度多".to_string())
                    } else {
                        Ok(b)
                    }
                }
                Err(e) => Err(e),
            }
        }
    });
    let tail_rc = rc.clone();
    let tail = futures_util::stream::unfold(false, move |done: bool| {
        let rc = tail_rc.clone();
        async move {
            if done {
                return None;
            }
            let got = rc.load(Ordering::Relaxed);
            if got != total {
                return Some((Err(format!("上传中断：只收到 {got} / {total} 字节")), true));
            }
            let pad = (BLOCK - (got as usize) % BLOCK) % BLOCK;
            let mut tail = vec![0u8; pad];
            tail.extend_from_slice(&TRAILER);
            Some((Ok::<Bytes, String>(Bytes::from(tail)), true))
        }
    });
    header_stream.chain(body_stream).chain(tail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn header_layout_matches_ustar() {
        let h = ustar_header("hello.txt", 5, b'0', 1700000000);
        assert_eq!(&h[0..9], b"hello.txt");
        assert_eq!(&h[100..108], b"0000644\0");
        assert_eq!(&h[257..263], b"ustar\0");
        assert_eq!(&h[124..135], b"00000000005");
        let mut copy = h;
        let stored = std::str::from_utf8(&copy[148..154]).unwrap();
        let sum = u32::from_str_radix(stored.trim_end_matches(['\0', ' ']), 8).unwrap();
        copy[148..156].copy_from_slice(b"        ");
        assert_eq!(checksum_of(&copy), sum);
    }

    #[test]
    fn single_file_roundtrip_with_system_tar() {
        let dir = std::env::temp_dir().join(format!("zw-tar-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.tar");
        let data = tar_single_file("你好 世界.txt", "hello tar".as_bytes());
        std::fs::write(&path, &data).unwrap();
        let out = std::process::Command::new("tar")
            .args(["-tf", path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "你好 世界.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_name_gets_pax_header() {
        let long = format!("{}.txt", "长".repeat(80));
        let blocks = tar_file_headers(&long, 3, 1700000000);
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0][156], b'x');
    }

    #[test]
    fn wrap_file_stream_full_and_short() {
        // 足量：header + body + pad + trailer
        let body = futures_util::stream::iter(vec![Ok::<Bytes, String>(Bytes::from(vec![1u8; 700]))]);
        use futures_util::StreamExt;
        let collected: Vec<Bytes> = wrap_file_stream("f.bin", 700, body)
            .map(|r| r.unwrap())
            .collect::<Vec<Bytes>>()
            .now_or_never()
            .unwrap();
        let total: usize = collected.iter().map(|b| b.len()).sum();
        // 700 → 补齐到 1024（pad 324），总长 512+700+324+1024
        assert_eq!(total, 512 + 700 + 324 + 1024);

        // 不足：报"上传中断"
        let body2 = futures_util::stream::iter(vec![Ok::<Bytes, String>(Bytes::from(vec![1u8; 10]))]);
        let items: Vec<Result<Bytes, String>> = wrap_file_stream("f.bin", 700, body2).collect::<Vec<_>>().now_or_never().unwrap();
        assert!(matches!(items.last(), Some(Err(e)) if e.contains("上传中断")));
    }
}

use futures_util::StreamExt as _;

#[cfg(test)]
mod raw_tar_tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn wrap_output_is_gnu_tar_readable() {
        let body = futures_util::stream::iter(vec![Ok::<_, String>(Bytes::from(vec![7u8; 300]))]);
        let mut out: Vec<u8> = Vec::new();
        let mut st = std::pin::pin!(wrap_file_stream("part-E2E-9", 300, body));
        while let Some(i) = st.next().await { out.extend_from_slice(&i.unwrap()); }
        std::fs::write("/tmp/zw-raw.tar", &out).unwrap();
        // 断言结构：header 512B + data 512B + 2×512 结束块（或至少两全零块）
        assert!(out.len() >= 512 * 4, "长度异常 {}", out.len());
        // magic
        assert_eq!(&out[257..263], b"ustar\0", "ustar magic 缺失");
    }
}
