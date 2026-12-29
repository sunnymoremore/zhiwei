//! 文件中转与共享目录（对齐 Node `instances/docker/transfer.ts`）：
//! 桌面中转目录 /config/Desktop、全局共享 /shared、流式上传（边收边打 tar）、
//! 流式下载（docker exec cat，不整读内存）、磁盘余量预检、错误翻译。
use crate::docker_shared::{exec_capture, exec_create_stream};
use crate::tar;
use bytes::Bytes;
use futures_util::Stream;
use http_body_util::StreamBody;

pub const TRANSFER_DIR: &str = "/config/Desktop";
pub const SHARED_PATH: &str = "/shared";
const UPLOAD_TMP_DIR: &str = "/config/.zw-upload";
/// 在线编辑的历史备份目录：放在应用自身数据卷里，共享库目录保持干净，
/// 且位于 TRANSFER_DIR/SHARED_PATH 的子目录——find -maxdepth 1 天然不可见。
const BACKUP_DIR: &str = "/config/.zw-edit-backups";
pub const EDIT_SAVE_LIMIT: u64 = 100 * 1024 * 1024; // 在线编辑单次保存上限 100MB（内置 Office 编辑器保存整份二进制文档；流式落盘不占内存）
pub const EDIT_BACKUP_KEEP: usize = 10; // 每个文件保留最近 10 份历史
pub const SHARED_DIR_ENV: &str = "ZW_SHARED_DIR";

/// 面板是否配置了共享目录挂载（settings.sharedConfig 优先、ZW_SHARED_DIR env 兜底）。
pub fn shared_dir_configured() -> bool {
    !crate::docker_shared::shared_dir().is_empty()
}

/// 入库失败成因定位：共享功能未配置时容器根本没挂 /shared，裸 mkdir 抛 EACCES。
/// 统一守卫：容器内 /shared 不存在或不可写 → 人类可读错误（管理端配置+重建应用），不再裸抛。
pub const SHARED_NOT_MOUNTED_MSG: &str = "未挂载共享目录：请先在管理端「共享设置」配置共享目录，并重建该应用后再入库";
pub async fn ensure_shared_mounted(container: &str) -> Result<(), String> {
    if !shared_dir_configured() {
        return Err(SHARED_NOT_MOUNTED_MSG.into());
    }
    // exec_capture 非零退出即 Err：test 通过=挂载且可写
    exec_capture(container, &["sh", "-c", "test -d /shared && test -w /shared"], "abc")
        .await
        .map(|_| ())
        .map_err(|_| SHARED_NOT_MOUNTED_MSG.to_string())
}

// ---------- 文件名校验（对齐 safeName / assertSafeName / safeMediaName） ----------
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.contains('/')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

pub fn assert_safe_name(name: &str) -> Result<(), String> {
    if name.len() > 255 {
        return Err("文件名太长（最多 255 字节，约 85 个汉字），请改短后再上传".into());
    }
    if !safe_name(name) {
        return Err("文件名不合法".into());
    }
    Ok(())
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
/// 壁纸/字体等会被内插进 sh -c 的名字：再拒 shell 元字符。
pub fn safe_media_name(name: &str) -> bool {
    safe_name(name) && !name.chars().any(|c| "'\"$`\\;&|<>\r\n".contains(c))
}

// ---------- 余量预检与错误翻译（对齐 assertFreeSpace / friendlyWriteError） ----------
pub fn fmt_bytes(n: u64) -> String {
    if n >= 1024_u64.pow(3) {
        format!("{:.1} GB", n as f64 / (1024_u64.pow(3) as f64))
    } else {
        format!("{} MB", (n / (1024 * 1024)).max(1))
    }
}

async fn free_bytes_in(container: &str, dir: &str) -> Option<u64> {
    let out = exec_capture(container, &["df", "-Pk", dir], "abc").await.ok()?;
    let last = out.trim().lines().next_back()?;
    let kb: u64 = last.split_whitespace().nth(3)?.parse().ok()?;
    Some(kb * 1024)
}

pub async fn assert_free_space(container: &str, dir: &str, need: u64) -> Result<(), (u16, String)> {
    if let Some(free) = free_bytes_in(container, dir).await {
        if need + 64 * 1024 * 1024 > free {
            return Err((507, format!("应用数据盘空间不足：需要 {}，只剩 {}", fmt_bytes(need), fmt_bytes(free))));
        }
    }
    Ok(())
}

/// docker/CLI 英文错误 → 中文提示（对齐 friendlyWriteError）。返回 (statusCode, message)。
pub fn friendly_write_error(msg: &str) -> (u16, String) {
    let lower_err = msg;
    if lower_err.to_lowercase().contains("no space left on device") {
        return (507, "应用数据盘空间不足，文件没能写完".into());
    }
    if lower_err.contains("is not running") || lower_err.contains("is restarting") {
        return (400, "应用未运行，请先启动应用".into());
    }
    if lower_err.contains("cannot overwrite directory") || lower_err.contains("Is a directory") {
        return (400, "目标位置已有同名文件夹".into());
    }
    if lower_err.contains("File name too long") {
        return (400, "文件名太长".into());
    }
    if lower_err.contains("Could not find the file") {
        return (400, "包里有写不进去的路径（比如链接指向了不存在的位置），写到一半中断了".into());
    }
    (400, msg.to_string())
}

/// 上传暂存命名（ENOENT 定案）：tar 项名必须无目录分隔（解到 /tmp 可写层），
/// 暂存绝对路径与之一一对应——写与 mv 引用同一变量，杜绝根目录/part 错位复发。
pub fn upload_stage_names() -> (String, String) {
    let base = format!("part-{}-{}", chrono::Utc::now().timestamp_millis(), crate::apps::random_hex(4));
    (base.clone(), format!("/tmp/{base}"))
}

/// 流式上传（对齐 putFileStream）：先建目录/清理遗留临时件/预检余量，
/// 再把上传流边收边打 tar 写入临时名，最后 root 原子改名到目标。
/// `body` 为已按 Content-Length 校验过的字节流（Err=中途断开）；total 为声明长度。
pub async fn put_file_stream(
    container: &str,
    dir: &str,
    name: &str,
    total: u64,
    body: impl futures_util::Stream<Item = Result<Bytes, String>> + Send + Unpin + 'static,
) -> Result<(), (u16, String)> {
    assert_safe_name(name).map_err(|e| (400, e))?;
    exec_capture(container, &["mkdir", "-p", dir, UPLOAD_TMP_DIR], "abc")
        .await
        .map_err(|e| friendly_write_error(&e))?;
    // 清理面板异常退出留下的陈旧临时件（写一半的 mtime 一直在刷新，不会被命中）
    let _ = exec_capture(container, &["find", UPLOAD_TMP_DIR, "-maxdepth", "1", "-type", "f", "-mmin", "+180", "-delete"], "root").await;
    assert_free_space(container, UPLOAD_TMP_DIR, total).await?;
    // ENOENT 成因定位：docker archive 解包对 bind 挂载目录（/config/.zw-upload）不生效、
    // 裸名 tar 项 PUT 到 / 又落在容器根——part 从未出现在 mv 读取处。
    // 修正：tar 名携带目录前缀 + PUT 到容器可写层 /tmp（解包可靠），再 mv 跨入 bind 目标。
    let (base, stage) = upload_stage_names();
    let stream = tar::wrap_file_stream(&base, total, body);
    if let Err(e) = upload_tar_stream(container, stream).await {
        let _ = exec_capture(container, &["rm", "-f", "--", &stage], "root").await;
        return Err(friendly_write_error(&e));
    }
    // 落点复核（不再吞错）：stty 失败即报错上抛，绝不带着缺失的 part 走 mv
    if let Err(e) = exec_capture(container, &["sh", "-c", &format!("test -s {stage}")], "abc").await {
        let _ = exec_capture(container, &["rm", "-f", "--", &stage], "root").await;
        return Err((400, format!("上传的临时文件未落地（docker 解包异常）：{e}")));
    }
    match exec_capture(container, &["mv", "-fT", "--", &stage, &format!("{dir}/{name}")], "root").await {
        Ok(_) => Ok(()),
        Err(e) => {
            let _ = exec_capture(container, &["rm", "-f", "--", &stage], "root").await;
            Err(friendly_write_error(&e))
        }
    }
}

/// 把 tar Result 流 PUT 到容器（对齐 putArchiveStream）：
/// 遇 Err 停止供给（docker 收到截断体报错），错误原样带回。
pub async fn upload_tar_stream(
    container: &str,
    tar_stream: impl futures_util::Stream<Item = Result<Bytes, String>> + Send + 'static,
) -> Result<(), String> {
    upload_tar_to(container, "/tmp", tar_stream).await
}

/// 上传 ENOENT 定案：bollard upload_to_container 的 path 查询参数未达 daemon（实测内容
/// 恒解到容器根）。改走 hyperlocal 裸 PUT，URL/查询/头全自控；HTTP 状态与错误严格上抛。
pub async fn raw_put_archive<S>(container: &str, path: &str, body: S) -> Result<(), String>
where
    S: futures_util::Stream<Item = Result<Bytes, String>> + Send + 'static,
{
    #[derive(Clone)]
    struct UdsConnector(&'static str);
    impl tower::Service<hyper::Uri> for UdsConnector {
        type Response = hyper_util::rt::TokioIo<tokio::net::UnixStream>;
        type Error = std::io::Error;
        type Future = std::pin::Pin<Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send + 'static>>;
        fn poll_ready(&mut self, _cx: &mut std::task::Context<'_>) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn call(&mut self, _dst: hyper::Uri) -> Self::Future {
            let p = self.0.to_string();
            Box::pin(async move { tokio::net::UnixStream::connect(p).await.map(hyper_util::rt::TokioIo::new) })
        }
    }
    let client = hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
        .build(UdsConnector("/var/run/docker.sock"));
    let req = hyper::Request::builder()
        .method(hyper::Method::PUT)
        .uri(format!("http://localhost/v1.51/containers/{container}/archive?path={}", urlencoding(path)))
        .header(hyper::header::CONTENT_TYPE, "application/x-tar")
        .body(StreamBody::new(bytes_framed(body)))
        .map_err(|e| format!("构造上传请求失败: {e}"))?;
    let resp = client.request(req).await.map_err(|e| format!("docker PUT 失败: {e}"))?;
    let status = resp.status();
    if status.is_success() { Ok(()) } else { Err(format!("docker PUT 返回 {status}")) }
}

pub type BytesFramed = futures_util::stream::Map<
    std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, String>> + Send + 'static>>,
    fn(Result<Bytes, String>) -> Result<hyper::body::Frame<Bytes>, String>,
>;

fn bytes_framed<S>(s: S) -> BytesFramed
where
    S: futures_util::Stream<Item = Result<Bytes, String>> + Send + 'static,
{
    let boxed: std::pin::Pin<Box<dyn futures_util::Stream<Item = Result<Bytes, String>> + Send>> = Box::pin(s);
    futures_util::StreamExt::map(boxed, |r| r.map(hyper::body::Frame::data))
}

fn urlencoding(s: &str) -> String {
    s.bytes().map(|c| if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.') { (c as char).to_string() } else { format!("%{c:02X}") }).collect()
}

/// 把 tar Result 流 PUT 到容器内指定目录（对齐 putArchiveStream 的 path 参数）。
pub async fn upload_tar_to(
    container: &str,
    path: &str,
    tar_stream: impl futures_util::Stream<Item = Result<Bytes, String>> + Send + 'static,
) -> Result<(), String> {
    let (tx, rx) = tokio::sync::mpsc::channel::<Bytes>(8);
    let driver = tokio::spawn(async move {
        let mut s = std::pin::pin!(tar_stream);
        let mut first_err: Option<String> = None;
        while let Some(item) = futures_util::StreamExt::next(&mut s).await {
            match item {
                Ok(b) => {
                    if tx.send(b).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    first_err = Some(e);
                    break;
                }
            }
        }
        first_err
    });
    let ok_stream = futures_util::StreamExt::map(tokio_stream::wrappers::ReceiverStream::new(rx), Ok::<Bytes, String>);
    let res = raw_put_archive(container, path, ok_stream).await;
    let first_err = driver.await.unwrap_or_else(|_| Some("上传打包任务异常".into()));
    match res {
        Ok(()) => first_err.map_or(Ok(()), Err),
        Err(e) => Err(first_err.unwrap_or_else(|| e)),
    }
}

// ---------- 列表 / 删除 / 入库 ----------
#[derive(Debug, Clone, serde::Serialize)]
pub struct TransferFile {
    pub name: String,
    pub size: u64,
    pub mtime: i64,
}

fn parse_find_output(out: &str) -> Vec<TransferFile> {
    let mut files: Vec<TransferFile> = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let name = parts.next()?.to_string();
            let size = parts.next().unwrap_or("0").parse().unwrap_or(0);
            let mtime_f = parts.next().unwrap_or("0").parse::<f64>().unwrap_or(0.0);
            Some(TransferFile { name, size, mtime: mtime_f.floor() as i64 })
        })
        .collect();
    // mtime 降序，其次按名字（对齐 sort：b.mtime - a.mtime || a.name.localeCompare）
    files.sort_by(|a, b| b.mtime.cmp(&a.mtime).then_with(|| a.name.cmp(&b.name)));
    files
}

pub async fn list_instance_files(container: &str) -> Result<Vec<TransferFile>, String> {
    let out = exec_capture(
        container,
        &["sh", "-c", &format!("find {TRANSFER_DIR} -maxdepth 1 -type f -printf '%f\\t%s\\t%T@\\n' 2>/dev/null")],
        "abc",
    )
    .await?;
    Ok(parse_find_output(&out))
}

pub async fn list_shared_files(container: &str) -> Result<Vec<TransferFile>, String> {
    let out = exec_capture(
        container,
        &["sh", "-c", &format!("find {SHARED_PATH} -maxdepth 1 -type f -printf '%f\\t%s\\t%T@\\n' 2>/dev/null")],
        "abc",
    )
    .await?;
    Ok(parse_find_output(&out))
}

pub async fn delete_instance_file(container: &str, name: &str) -> Result<(), String> {
    if !safe_name(name) {
        return Err("文件名不合法".into());
    }
    exec_capture(container, &["rm", "-f", &format!("{TRANSFER_DIR}/{name}")], "abc").await.map(|_| ())
}

pub async fn delete_shared_file(container: &str, name: &str) -> Result<(), String> {
    if !safe_name(name) {
        return Err("文件名不合法".into());
    }
    exec_capture(container, &["rm", "-f", &format!("{SHARED_PATH}/{name}")], "abc").await.map(|_| ())
}

/// 一键入库：桌面文件复制进共享库（保留原件，目标同名覆盖）。
pub async fn collect_file_to_shared(container: &str, name: &str) -> Result<(), String> {
    if !safe_name(name) {
        return Err("文件名不合法".into());
    }
    ensure_shared_mounted(container).await?;
    exec_capture(container, &["mkdir", "-p", SHARED_PATH], "abc").await?;
    exec_capture(container, &["cp", "-f", "--", &format!("{TRANSFER_DIR}/{name}"), &format!("{SHARED_PATH}/{name}")], "abc")
        .await
        .map(|_| ())
}

// ---------- 下载（流式，对齐 streamRegularFile） ----------
pub struct FileDownload {
    pub size: u64,
    pub stream: std::pin::Pin<Box<dyn Stream<Item = Result<Bytes, String>> + Send>>,
}

async fn stream_regular_file(container: &str, abs_path: &str) -> Result<FileDownload, String> {
    // stat 先行：只允许普通文件（不跟随 symlink），错误在响应头发出前暴露
    let st = exec_capture(container, &["stat", "-c", "%F|%s", "--", abs_path], "root").await.unwrap_or_default();
    if st.trim().is_empty() {
        return Err("文件不存在或已被删除".into());
    }
    let (kind, size) = st.trim().split_once('|').unwrap_or(("", "0"));
    if kind != "regular file" && kind != "regular empty file" {
        return Err("不是普通文件".into());
    }
    let stream = exec_create_stream(container, &["cat", "--", abs_path], "root").await?;
    Ok(FileDownload { size: size.parse().unwrap_or(0), stream })
}

/// 流式下载容器内任意绝对路径的普通文件（对齐 streamRegularFile，供数据卷下载复用）。
pub async fn download_abs_file(container: &str, abs_path: &str) -> Result<FileDownload, String> {
    stream_regular_file(container, abs_path).await
}

pub async fn download_from_instance(container: &str, name: &str) -> Result<FileDownload, String> {
    if !safe_name(name) {
        return Err("文件名不合法".into());
    }
    stream_regular_file(container, &format!("{TRANSFER_DIR}/{name}")).await
}

pub async fn download_shared_file(container: &str, name: &str) -> Result<FileDownload, String> {
    if !safe_name(name) {
        return Err("文件名不合法".into());
    }
    stream_regular_file(container, &format!("{SHARED_PATH}/{name}")).await
}

/// 全部桌面文件打包 tar.gz 流式下载（tar -C + basenames，argv 数组防注入）。
pub async fn download_all_from_instance(container: &str) -> Result<FileDownload, String> {
    let files = list_instance_files(container).await?;
    let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).filter(|n| safe_name(n)).collect();
    if names.is_empty() {
        return Err("桌面暂无可下载的文件".into());
    }
    let mut cmd: Vec<&str> = vec!["tar", "-czf", "-", "-C", TRANSFER_DIR, "--"];
    cmd.extend(names);
    let stream = exec_create_stream(container, &cmd, "root").await?;
    Ok(FileDownload { size: 0, stream })
}

/// 宿主数据目录 + NAS 文件管理深链（对齐 provision.appHostDataDir / hostFileAppUrl）。
/// DATA_ROOT bind 型命名卷 → <DATA_ROOT>/volumes/<vol>；否则 null。
pub async fn app_host_data_dir(volume_name: &str) -> Option<String> {
    // 优先 ZW_DATA_ROOT（bind 型命名卷：宿主目录 = {root}/{volume_name}，见 ensure_instance_volume）
    if let Some(root) = std::env::var("ZW_DATA_ROOT").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        // 卷名只允许安全字符（与 is_volume_name 一致），防路径穿越
        if !crate::docker_provision::is_volume_name(volume_name) {
            return None;
        }
        // 与 ensure_instance_volume 一致：bind 型卷宿主目录 = {root}/{volume_name}
        let dir = format!("{root}/{volume_name}");
        // 目录真实存在才返回（Node 端 stat 后再返回）
        let exists = tokio::task::spawn_blocking({
            let dir = dir.clone();
            move || std::path::Path::new(&dir).is_dir()
        })
        .await
        .ok()
        .unwrap_or(false);
        if exists {
            return Some(dir);
        }
    }
    // 兜底：未设 ZW_DATA_ROOT 时应用卷是 Docker 普通命名卷，宿主路径以 local 驱动卷的
    // Mountpoint 为准（如 /vol1/docker/volumes/<卷>/_data）——Docker API 返回的是
    // 宿主上的真实路径，比猜测 docker 根目录可靠。仅信任 local 驱动。
    if !crate::docker_provision::is_volume_name(volume_name) {
        return None;
    }
    match crate::docker_shared::docker().inspect_volume(volume_name).await {
        Ok(v) if v.driver == "local" => {
            let mp = v.mountpoint.trim_end_matches('/').to_string();
            (mp.starts_with('/')).then_some(mp)
        }
        _ => None,
    }
}

/// NAS 文件管理器深链（对齐 hostFileAppUrl：模板含 {path} 占位）。
pub fn host_file_app_url(path: &str, app_id: &str) -> Option<String> {
    let tpl = std::env::var("ZW_HOST_FILEAPP_URL").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())?;
    let url = tpl.replace("{path}", path).replace("{appId}", app_id);
    Some(url)
}

// ---------- 在线编辑：安全保存管道 + 冲突指纹 + 可回滚历史 ----------
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileFingerprint {
    pub mtime: i64,
    pub size: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct EditBackup {
    pub ts: i64,
    pub size: u64,
}

pub enum SaveError {
    BadRequest(String),
    Http(u16, String),
    /// 冲突：expect 指纹与当前文件不符（None = 文件已被删除）
    Conflict(Option<FileFingerprint>),
}

pub fn scope_dir(scope: &str) -> Result<&'static str, String> {
    match scope {
        "desktop" => Ok(TRANSFER_DIR),
        "shared" => Ok(SHARED_PATH),
        _ => Err("scope 不合法".into()),
    }
}

fn backup_scope_dir(scope: &str) -> Result<String, String> {
    match scope {
        "desktop" => Ok(format!("{BACKUP_DIR}/desktop")),
        "shared" => Ok(format!("{BACKUP_DIR}/shared")),
        _ => Err("scope 不合法".into()),
    }
}

fn backup_file_path(scope: &str, name: &str, ts: i64) -> Result<String, String> {
    assert_safe_name(name)?;
    Ok(format!("{}/{name}.bak-{ts}", backup_scope_dir(scope)?))
}

/// 当前文件指纹（stat 整数秒 mtime + size，与列表 %T@ 截断取整口径完全一致）。
/// 注意：列表解析用 floor 而非 round——若列表 round、此处 %Y 截断，mtime 小数 >=0.5 的文件
/// 每次打开编辑都会带上比实际大 1 秒的 expect_mtime，保存必然误报 409「其他端修改」。
pub async fn file_fingerprint(container: &str, scope: &str, name: &str) -> Option<FileFingerprint> {
    if !safe_name(name) {
        return None;
    }
    let dir = scope_dir(scope).ok()?;
    let out = exec_capture(container, &["stat", "-c", "%Y|%s", "--", &format!("{dir}/{name}")], "root")
        .await
        .ok()?;
    let (mtime, size) = out.trim().split_once('|')?;
    Some(FileFingerprint { mtime: mtime.parse().ok()?, size: size.parse().ok()? })
}

/// 列出某文件的历史备份（按 ts 降序，仅读子目录，不污染文件列表）。
pub async fn list_edit_backups(container: &str, scope: &str, name: &str) -> Result<Vec<EditBackup>, String> {
    assert_safe_name(name)?;
    let bdir = backup_scope_dir(scope)?;
    let out = exec_capture(container, &["find", &bdir, "-maxdepth", "1", "-type", "f", "-printf", "%f\t%s\n"], "root").await?;
    let prefix = format!("{name}.bak-");
    let mut list: Vec<EditBackup> = out
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(2, '\t');
            let file = parts.next()?;
            let size = parts.next()?.parse().unwrap_or(0);
            let ts = file.strip_prefix(&prefix)?.parse().ok()?;
            Some(EditBackup { ts, size })
        })
        .collect();
    list.sort_by(|a, b| b.ts.cmp(&a.ts));
    Ok(list)
}

async fn rotate_backups(container: &str, scope: &str, name: &str, bdir: &str) {
    if let Ok(list) = list_edit_backups(container, scope, name).await {
        for old in list.iter().skip(EDIT_BACKUP_KEEP) {
            let path = format!("{bdir}/{name}.bak-{}", old.ts);
            let _ = exec_capture(container, &["rm", "-f", "--", &path], "root").await;
        }
    }
}

/// 安全保存：冲突指纹校验 → 备份原件 → 复用 put_file_stream（/tmp 暂存 + mv -fT 原子改名）→ 备份轮转。
/// 任一步失败即清理临时件，正文绝不直接覆盖目标文件。
pub async fn save_file_stream(
    container: &str,
    scope: &str,
    name: &str,
    expect: Option<FileFingerprint>,
    total: u64,
    body: impl futures_util::Stream<Item = Result<Bytes, String>> + Send + Unpin + 'static,
) -> Result<(), SaveError> {
    assert_safe_name(name).map_err(SaveError::BadRequest)?;
    let dir = scope_dir(scope).map_err(SaveError::BadRequest)?;
    let bdir = backup_scope_dir(scope).map_err(SaveError::BadRequest)?;
    let cur = file_fingerprint(container, scope, name).await;
    if let Some(expect) = expect {
        match cur {
            None => return Err(SaveError::Conflict(None)),
            Some(c) if c != expect => return Err(SaveError::Conflict(Some(c))),
            _ => {}
        }
    }
    // 备份原件：失败不阻断保存（磁盘满时仍允许用户尝试写回），但成功时保证可回滚
    if let Some(_) = cur {
        let ts = chrono::Utc::now().timestamp_millis();
        let bak = format!("{bdir}/{name}.bak-{ts}");
        let _ = exec_capture(container, &["mkdir", "-p", &bdir], "root").await;
        let _ = exec_capture(container, &["cp", "-p", "--", &format!("{dir}/{name}"), &bak], "root").await;
    }
    put_file_stream(container, dir, name, total, body)
        .await
        .map_err(|(code, msg)| SaveError::Http(code, msg))?;
    rotate_backups(container, scope, name, &bdir).await;
    Ok(())
}

/// 流式下载某份历史备份（供「下载旧版本」入口）。
pub async fn download_edit_backup(container: &str, scope: &str, name: &str, ts: i64) -> Result<FileDownload, String> {
    stream_regular_file(container, &backup_file_path(scope, name, ts)?).await
}

/// 从历史备份恢复：把备份内容按安全保存管道写回（会先备份当前版本，恢复本身亦可再回滚）。
pub async fn restore_edit_backup(container: &str, scope: &str, name: &str, ts: i64) -> Result<(), SaveError> {
    let dl = download_edit_backup(container, scope, name, ts).await.map_err(SaveError::BadRequest)?;
    save_file_stream(container, scope, name, None, dl.size, dl.stream).await
}

/// 删除单份历史备份。
pub async fn delete_edit_backup(container: &str, scope: &str, name: &str, ts: i64) -> Result<(), String> {
    exec_capture(container, &["rm", "-f", "--", &backup_file_path(scope, name, ts)?], "root").await.map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn stage_names_consistent_and_bare() {
        let (base, stage) = super::upload_stage_names();
        assert!(!base.contains('/'), "tar 项名必须无路径分隔: {base}");
        assert!(base.starts_with("part-"));
        assert_eq!(stage, format!("/tmp/{base}"));
    }

    #[test]
    fn list_mtime_floor_matches_stat_y_fingerprint() {
        // %T@ 小数 >= 0.5 时若用 round，列表 mtime 会比 stat %Y（整秒截断）大 1 秒，
        // 前端打开编辑后首次保存必然 409 假冲突「文件已被其他端修改」。
        let list = super::parse_find_output("a.xlsx\t1234\t1735500000.75\n");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "a.xlsx");
        assert_eq!(list[0].size, 1234);
        assert_eq!(list[0].mtime, 1735500000);
    }

    #[test]
    fn edit_backup_paths_scope_isolated_and_safe() {
        let desktop = super::backup_file_path("desktop", "a.txt", 123).unwrap();
        let shared = super::backup_file_path("shared", "a.txt", 123).unwrap();
        assert!(desktop.starts_with("/config/.zw-edit-backups/desktop/"));
        assert!(shared.starts_with("/config/.zw-edit-backups/shared/"));
        assert!(desktop.ends_with("/a.txt.bak-123"));
        assert!(super::backup_file_path("desktop", "../evil", 1).is_err());
        assert!(super::backup_file_path("other", "a.txt", 1).is_err());
    }
}
