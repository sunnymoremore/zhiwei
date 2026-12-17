//! 诊断包（对齐 Node `instances/docker/diag.ts` buildDiagnostics）：多文件 tar.gz，
//! 内容为系统/Docker 信息、面板全局日志、逐应用容器状态+持久/实时日志+运行资源、容器清单。
//! ⚠️ 崩溃转储只给文件清单（数量/大小/时间），不含 minidump 二进制解析——Rust 影子版未内置
//! minidump 解析器，绝不把转储本体打进包（含进程内存，可能有聊天内容）。
use crate::{apps::AppRecord, docker_shared, journal, release};
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;

pub const DIAG_TIME_RANGES: [&str; 4] = ["24h", "7d", "30d", "1y"];

fn range_to_ms(range: &str) -> u64 {
    match range {
        "7d" => 7 * 24 * 3_600_000,
        "30d" => 30 * 24 * 3_600_000,
        "1y" => 365 * 24 * 3_600_000,
        _ => 24 * 3_600_000,
    }
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

// bollard 枚举 → 字符串（这些枚举不实现 Display/Default，手工映射）。
fn cgroup_driver_str(v: &bollard::models::SystemInfoCgroupDriverEnum) -> &'static str {
    use bollard::models::SystemInfoCgroupDriverEnum as E;
    match v { E::CGROUPFS => "cgroupfs", E::SYSTEMD => "systemd", E::NONE => "none", E::EMPTY => "" }
}
fn cgroup_version_str(v: &bollard::models::SystemInfoCgroupVersionEnum) -> &'static str {
    use bollard::models::SystemInfoCgroupVersionEnum as E;
    match v { E::_1 => "1", E::_2 => "2", E::EMPTY => "" }
}
fn container_status_str(v: &bollard::models::ContainerStateStatusEnum) -> &'static str {
    use bollard::models::ContainerStateStatusEnum as E;
    match v {
        E::CREATED => "created", E::RUNNING => "running", E::PAUSED => "paused",
        E::RESTARTING => "restarting", E::REMOVING => "removing", E::EXITED => "exited",
        E::DEAD => "dead", E::STOPPING => "stopping", E::STOPPED => "stopped", E::EMPTY => "",
    }
}
fn container_summary_state_str(v: &bollard::models::ContainerSummaryStateEnum) -> &'static str {
    use bollard::models::ContainerSummaryStateEnum as E;
    match v {
        E::CREATED => "created", E::RUNNING => "running", E::PAUSED => "paused",
        E::RESTARTING => "restarting", E::REMOVING => "removing", E::EXITED => "exited",
        E::DEAD => "dead", E::STOPPING => "stopping", E::STOPPED => "stopped", E::EMPTY => "",
    }
}

fn mib(n: f64) -> String {
    if n < 1_048_576.0 {
        format!("{:.0} KiB", (n / 1024.0).ceil())
    } else {
        let v = n / 1_048_576.0;
        format!("{:.1} MiB", v)
    }
}

/// 应用运行资源（/dev/shm、cgroup 限制、CPU 级别、微信/内置浏览器版本、进程分组）。
const RUNTIME_SCRIPT: &str = r#"
echo '[/dev/shm]'
df -kP /dev/shm 2>/dev/null | awk 'NR==2{printf "容量 %.0f MiB · 已用 %.0f MiB · 剩余 %.0f MiB（%s）\n",$2/1024,$3/1024,$4/1024,$5}'
echo "文件数: $(find /dev/shm -xdev -mindepth 1 2>/dev/null | wc -l)"
echo
echo '[cgroup 限制]'
cg=/sys/fs/cgroup
if [ -f $cg/cgroup.controllers ]; then
  for f in memory.max memory.current memory.peak memory.swap.max pids.max pids.current; do [ -r $cg/$f ] && echo "$f = $(cat $cg/$f)"; done
else
  for f in memory/memory.limit_in_bytes memory/memory.usage_in_bytes memory/memory.max_usage_in_bytes memory/memory.failcnt pids/pids.max pids/pids.current; do [ -r $cg/$f ] && echo "$f = $(cat $cg/$f)"; done
fi
echo
echo '[微信]'
[ -f /config/wechat/.zw-version ] && echo "版本: $(cat /config/wechat/.zw-version)"
x=/config/wechat/opt/wechat/RadiumWMPF/guest/WeChatAppEx
[ -f "$x" ] && echo "内置浏览器内核: $(head -c 67108864 "$x" | grep -a -o -m1 'Chrome/[0-9][0-9.]*' | head -n1)"
echo '内置浏览器进程（WeChatAppEx，按 --type 分组）:'
for p in /proc/[0-9]*; do
  e=$(readlink "$p/exe" 2>/dev/null) || continue
  case "$e" in */WeChatAppEx*) ;; *) continue ;; esac
  t=$(tr '\0' '\n' < "$p/cmdline" 2>/dev/null | sed -n 's/^--type=//p' | head -n1)
  [ -n "$t" ] || t=browser
  echo "$t|$(awk '/^VmRSS/{print $2}' "$p/status" 2>/dev/null)|$e"
done | awk -F'|' '{c++; n[$1]++; r[$1]+=$2; x[$3]=1} END {if (!c) print "  （未运行）"; for (k in n) printf "  %s × %d · RSS 合计 %d MiB\n", k, n[k], r[k]/1024; for (e in x) print "  可执行文件: " e}'
true
"#;

const DIAG_SEG: &str = "@@@ZWDIAG:";

const DIAG_ABC_SCRIPT: &str = r#"
printf '\n@@@ZWDIAG:status@@@\n'
cat /config/.zw-state/status.json 2>/dev/null || true
printf '\n@@@ZWDIAG:install@@@\n'
tail -n 50 /config/.zw-state/install.log 2>/dev/null || true
printf '\n@@@ZWDIAG:guest@@@\n'
"#;

const DIAG_ROOT_SCRIPT: &str = r#"
printf '\n@@@ZWDIAG:desktop@@@\n'
echo '[监听端口]'; ss -ltn 2>/dev/null | grep -E ':(3000|6901) ' || echo '（3000/6901 均未监听）'
echo; echo '[nginx error.log 尾 30 行]'; tail -n 30 /var/log/nginx/error.log 2>/dev/null || true
printf '\n@@@ZWDIAG:crashes@@@\n'
find "$@" -type f -printf '%T@\t%s\t%p\n' 2>/dev/null | sort -rn | awk -F'\t' '
  { n++; b += $2; if ($3 ~ /\.dmp$/) { d++; db += $2; if (d <= 20) printf "D\t%d\t%s\t%s\n", $1, $2, $3 } }
  END { printf "T\t%d\t%d\t%d\t%d\n", n, b, d, db }'
true
"#;

fn split_diag_segments(raw: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let mut cur = String::new();
    let mut start = 0usize;
    let mut idx = 0usize;
    while let Some(rel) = raw[idx..].find(DIAG_SEG) {
        let mstart = idx + rel;
        // 匹配 @@@ZWDIAG:(\w+)@@@
        let rest = &raw[mstart + DIAG_SEG.len()..];
        let name_end = rest.find("@@@").unwrap_or(0);
        let seg = &rest[..name_end];
        if seg.chars().all(|c| c.is_alphanumeric()) && !seg.is_empty() {
            if !cur.is_empty() {
                out.insert(cur, raw[start..mstart].trim_end().to_string());
            }
            cur = seg.to_string();
            start = mstart + DIAG_SEG.len() + seg.len() + 3;
            // 吞掉标记后的一个换行（对齐 Node 正则的 \n?）
            if raw[start..].starts_with('\n') { start += 1; }
        }
        idx = mstart + DIAG_SEG.len();
        if name_end == 0 { break; }
    }
    if !cur.is_empty() {
        out.insert(cur, raw[start..].trim_end().to_string());
    }
    out
}

fn mask_wxid(s: &str) -> String {
    // wxid_xxx → wxid_***（路径中常含）
    if s.contains("wxid_") {
        let re = regex::Regex::new(r"wxid_[A-Za-z0-9_-]+").unwrap();
        re.replace_all(s, "wxid_***").into_owned()
    } else {
        s.to_string()
    }
}

async fn collect_diag_text(inst: &AppRecord) -> (String, String, String, String, String) {
    let mut abc_raw = String::new();
    let mut root_raw = String::new();
    let script_abc = format!("{DIAG_ABC_SCRIPT}\n{RUNTIME_SCRIPT}\n");
    if let Ok(out) = docker_shared::exec_capture(&inst.container_name, &["bash", "-c", &script_abc], "abc").await {
        abc_raw = out;
    }
    if let Ok(out) = docker_shared::exec_capture(
        &inst.container_name,
        &["bash", "-c", DIAG_ROOT_SCRIPT, "bash", "/config/.xwechat/crashinfo"],
        "root",
    ).await {
        root_raw = out;
    }
    let abc = split_diag_segments(&abc_raw);
    let root = split_diag_segments(&root_raw);
    (
        abc.get("status").cloned().unwrap_or_default(),
        abc.get("install").cloned().unwrap_or_default(),
        mask_wxid(abc.get("guest").map(|s| s.as_str()).unwrap_or("")),
        root.get("desktop").cloned().unwrap_or_default(),
        root.get("crashes").cloned().unwrap_or_default(),
    )
}

fn describe_crashes(raw: &str) -> String {
    // 只给文件清单摘要，不给转储本体（含进程内存，可能泄露聊天内容）。
    if raw.trim().is_empty() {
        return "（没有崩溃转储：内置浏览器未崩溃过，或转储已被应用启动时的 1 天清理删掉）".to_string();
    }
    let mut total = [0u64; 4];
    let mut dumps: Vec<(f64, u64, String)> = Vec::new();
    for line in raw.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f[0] == "T" {
            for (i, v) in f.iter().skip(1).enumerate() {
                if i < 4 { total[i] = v.parse().unwrap_or(0); }
            }
        } else if f[0] == "D" && f.len() >= 4 {
            dumps.push((f[1].parse().unwrap_or(0.0), f[2].parse().unwrap_or(0), f[3..].join("\t")));
        }
    }
    let (n_files, n_bytes, n_dumps, dump_bytes) = (total[0], total[1], total[2], total[3]);
    if n_files == 0 {
        return "（没有崩溃转储）".to_string();
    }
    let mut s = format!(
        "共 {n_files} 个文件 / {}；其中转储(.dmp) {n_dumps} 个 / {}\n",
        mib(n_bytes as f64), mib(dump_bytes as f64)
    );
    s += "（Rust 影子版只给文件清单，不做 minidump 解析，不含转储本体与任何内存内容）\n";
    for (i, (mtime, size, path)) in dumps.iter().enumerate() {
        let rel = path.split('/').filter(|x| !x.is_empty()).last().unwrap_or("").to_string();
        let shown = if rel.len() > 8 {
            let mut c = rel.chars();
            let head: String = c.by_ref().take(8).collect();
            format!("{head}…")
        } else { rel };
        s += &format!("[{}] {} 写入 · {} · {}\n", i + 1,
            chrono::DateTime::from_timestamp_millis((mtime * 1000.0) as i64)
                .map(|t| t.to_rfc3339()).unwrap_or_default(),
            mib(*size as f64), shown);
        if i >= 5 { break; }
    }
    s.trim_end().to_string()
}

/// 构建诊断包（gzipped tar）。`apps` 为已登记应用；`range` 限定日志时间范围。
pub async fn build_diagnostics(apps: &[AppRecord], range: &str) -> Result<Vec<u8>, String> {
    let range = if DIAG_TIME_RANGES.contains(&range) { range } else { "24h" };
    let since = chrono::Utc::now().timestamp_millis() as u64 - range_to_ms(range);
    let stamp = now_iso();
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    // README.txt
    let readme = format!(
        "知微 · 诊断包\n生成时间: {stamp}\n时间范围: 最近 {range}\n\n内容：\n  system.txt        系统/Docker/镜像信息\n  panel.log         面板全局运维日志\n  containers.txt    所有 zw-* 容器清单（含残留/未登记）\n  instances/<id>.log 每个应用：容器状态 + 持久日志 + 应用安装状态/日志 + 桌面服务 + 运行资源 + 崩溃转储清单 + 实时容器日志\n\n把本压缩包发给维护者即可协助排查（不含密码/密钥等敏感信息）。\n崩溃转储只给文件清单，不含转储文件本身，也不含任何内存/聊天内容。\n"
    );
    entries.push(("README.txt".into(), readme.into_bytes()));

    // system.txt
    let mut sys = format!("生成时间: {stamp}\n时间范围: 最近 {range}\n知微版本: {}\n\n", release::panel_version());
    let d = docker_shared::docker();
    match d.version().await {
        Ok(v) => {
            sys += &format!(
                "Docker 版本: {} (API {})\n",
                v.version.unwrap_or_default(),
                v.api_version.unwrap_or_default()
            );
        }
        Err(e) => sys += &format!("Docker 版本: 获取失败 {e}\n"),
    }
    match d.info().await {
        Ok(info) => {
            sys += &format!(
                "容器: {}（运行 {}） · 镜像: {}\n内核: {} · OS: {}\nCPU: {} 核 · 内存: {} GiB\ncgroup: v{}/{} · 存储驱动: {}\n",
                info.containers.unwrap_or(0),
                info.containers_running.unwrap_or(0),
                info.images.unwrap_or(0),
                info.kernel_version.unwrap_or_default(),
                info.operating_system.unwrap_or_default(),
                info.ncpu.unwrap_or(0),
                (info.mem_total.unwrap_or(0) as f64 / 1_073_741_824.0),
                info.cgroup_version.as_ref().map(cgroup_version_str).unwrap_or("?"),
                info.cgroup_driver.as_ref().map(cgroup_driver_str).unwrap_or("?"),
                info.driver.unwrap_or_default(),
            );
            if let Some(sec) = info.security_options {
                let opts: Vec<String> = sec.iter().map(|s| s.replace("name=", "")).collect();
                if !opts.is_empty() { sys += &format!("安全选项: {}\n", opts.join(", ")); }
            }
        }
        Err(e) => sys += &format!("Docker info: 获取失败 {e}\n"),
    }
    // 宿主 CPU / 内存策略
    sys += "\n宿主 CPU（/proc/cpuinfo）:\n";
    if let Ok(cpu) = std::fs::read_to_string("/proc/cpuinfo") {
        let model = cpu.lines().find(|l| l.starts_with("model name"))
            .map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string())
            .unwrap_or_default();
        let cores = cpu.lines().filter(|l| l.starts_with("processor")).count();
        sys += &format!("型号: {} · 逻辑核: {}\n", if model.is_empty() { "（未知）" } else { &model }, cores);
    } else {
        sys += "读取失败（非 Linux 宿主）\n";
    }
    if let Ok(mem) = std::fs::read_to_string("/proc/sys/vm/overcommit_memory") {
        sys += &format!("内存 overcommit 策略: {}（vm.overcommit_memory）\n", mem.trim());
    }
    sys += &format!("\n应用数: {}\n", apps.len());
    entries.push(("system.txt".into(), sys.into_bytes()));

    // panel.log
    let panel = journal::filter_since(&journal::read_panel(), since as i64);
    entries.push(("panel.log".into(), if panel.is_empty() { "（无面板日志）".into() } else { panel }.into_bytes()));

    // per app
    for inst in apps {
        let mut c = format!(
            "应用: {}\nID: {}\n容器: {}\n类型: {}\n数据卷: {}\n创建: {}\n\n",
            inst.name, inst.id, inst.container_name, inst.kind(), inst.volume_name, inst.created_at
        );
        match docker_shared::inspect_container(&inst.container_name).await {
            Some(info) => {
                let s = info.state.clone().unwrap_or_default();
                c += &format!(
                    "===== 容器状态 =====\n运行: {} · 状态: {} · 退出码: {}\nOOMKilled: {} · 重启次数: {}\n启动于: {}\n",
                    s.running.unwrap_or(false),
                    s.status.as_ref().map(container_status_str).unwrap_or(""),
                    s.exit_code.unwrap_or(0),
                    s.oom_killed.unwrap_or(false),
                    info.restart_count.unwrap_or(0),
                    s.started_at.clone().unwrap_or_default(),
                );
                if let Some(err) = &s.error { c += &format!("错误: {err}\n"); }
                if s.running.unwrap_or(false) {
                    let mem = docker_shared::app_memory_cap_mb(&inst.container_name).await;
                    if mem > 0 { c += &format!("当前内存占用: {mem} MiB\n"); }
                }
                c += &format!("镜像: {}\n", info.image.clone().unwrap_or_default());
                let hc = info.host_config.clone().unwrap_or_default();
                let shm = hc.shm_size.unwrap_or(0);
                c += &format!(
                    "运行参数: shm={} · 安全选项={} · 特权={}\n",
                    if shm > 0 { mib(shm as f64) } else { "默认(64MiB)".into() },
                    hc.security_opt.clone().unwrap_or_default().join(","),
                    hc.privileged.unwrap_or(false),
                );
                c += "\n";
            }
            None => c += "===== 容器状态 =====\n无法读取（容器可能未创建/已删除）\n\n",
        }
        let hist = journal::filter_since(&journal::read_instance(&inst.id), since as i64);
        c += &format!("===== 持久化日志（最近 {range}） =====\n{}\n\n", if hist.is_empty() { "（无）".into() } else { hist });
        let (status, install, guest, desktop, crashes) = collect_diag_text(inst).await;
        c += &format!("===== 应用安装状态（status.json） =====\n{}\n\n", if status.is_empty() { "（无 / 尚未触发安装）".into() } else { status });
        c += &format!("===== 安装日志（install.log 尾 50 行） =====\n{}\n\n", if install.is_empty() { "（无 / 旧镜像未记录）".into() } else { install });
        c += &format!("===== 桌面服务（nginx / KasmVNC） =====\n{}\n\n", if desktop.is_empty() { "（无 / 容器可能未运行）".into() } else { desktop });
        c += &format!("===== 运行资源（/dev/shm、cgroup 限制、微信版本、内置浏览器进程） =====\n{}\n\n", if guest.is_empty() { "（无 / 容器可能未运行）".into() } else { guest });
        c += &format!("===== 崩溃转储（/config/.xwechat/crashinfo） =====\n{}\n\n", describe_crashes(&crashes));
        match docker_shared::instance_logs(&inst.container_name, 300).await {
            Ok(live) => c += &format!("===== 本次容器日志（实时 tail 300） =====\n{}\n", live.trim_end()),
            Err(e) => c += &format!("===== 本次容器日志 =====\n获取失败：{e}\n"),
        }
        entries.push((format!("instances/{}.log", inst.id), c.into_bytes()));
    }

    // containers.txt
    let mut ctxt = "所有 zw-* 容器：\n\n".to_string();
    match d.list_containers(Some(bollard::query_parameters::ListContainersOptions { all: true, ..Default::default() })).await {
        Ok(all) => {
            let known: std::collections::HashSet<&str> = apps.iter().map(|a| a.container_name.as_str()).collect();
            for ct in all {
                let names: Vec<String> = ct.names.clone().unwrap_or_default().iter()
                    .map(|n| n.trim_start_matches('/').to_string()).collect();
                if !names.iter().any(|n| n.starts_with("zw-")) { continue; }
                let nm = names.join(",");
                let tag = if nm.contains("zhiwei-panel") { "面板" } else if known.contains(nm.as_str()) { "已登记应用" } else { "未登记/残留" };
                ctxt += &format!("[{tag}] {nm} · {}/{} · {}\n",
                    ct.state.as_ref().map(container_summary_state_str).unwrap_or(""),
                    ct.status.clone().unwrap_or_default(),
                    ct.image.clone().unwrap_or_default());
            }
        }
        Err(e) => ctxt += &format!("获取失败：{e}\n"),
    }
    entries.push(("containers.txt".into(), ctxt.into_bytes()));

    // tar + gzip
    let tar_refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, c)| (n.as_str(), c.as_slice())).collect();
    let tar = crate::tar::tar_archive(&tar_refs);
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&tar).map_err(|e| format!("gzip 失败：{e}"))?;
    enc.finish().map_err(|e| format!("gzip 失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_segments_basic() {
        let raw = "\n@@@ZWDIAG:status@@@\n{\"a\":1}\n@@@ZWDIAG:install@@@\nline1\n";
        let m = split_diag_segments(raw);
        assert_eq!(m.get("status").map(|s| s.as_str()), Some("{\"a\":1}"));
        assert_eq!(m.get("install").map(|s| s.as_str()), Some("line1"));
    }

    #[test]
    fn mask_wxid_in_path() {
        assert_eq!(mask_wxid("/a/wxid_abc123/x"), "/a/wxid_***/x");
        assert_eq!(mask_wxid("no-wxid-here"), "no-wxid-here");
    }

    #[test]
    fn describe_crashes_summary() {
        let raw = "T\t3\t100\t1\t40\nD\t1700000000\t1024\t/config/.xwechat/crashinfo/a.dmp\n";
        let s = describe_crashes(raw);
        assert!(s.contains("共 3 个文件"));
        assert!(s.contains(".dmp"));
        assert!(!s.contains("minidump本体"));
    }
}
