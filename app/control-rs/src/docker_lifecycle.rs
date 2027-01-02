//! 容器生命周期（对齐 Node `instances/docker/lifecycle.ts`）：
//! 重建/启停/升级/删除、孤儿卷与残留容器、设备身份重置。

use super::docker_image::{ensure_image, ensure_image_ref, instance_image, pull_image_for};
use super::docker_provision::*;
use super::docker_shared::*;
use crate::apps::AppRecord;
use crate::journal;
use bollard::models::{ContainerCreateBody, EndpointSettings, HostConfig};
use bollard::query_parameters::{
    CreateContainerOptions, ListContainersOptions, RemoveContainerOptions, RestartContainerOptions, StopContainerOptions,
};
use std::collections::HashMap;

const STOP_GRACE_SEC: i32 = 15;

/// 容器名 → 数据卷名的挂载提取。
fn mounted_volume_names(summary: &bollard::models::ContainerSummary) -> Vec<String> {
    summary
        .mounts
        .clone()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| m.name)
        .filter(|n| is_volume_name(n))
        .collect()
}

// ---------- 重建容器（对齐 runInstance/runInstanceNow） ----------
pub async fn run_instance(inst: &AppRecord, keep_image: bool) -> Result<(), String> {
    with_lifecycle(&inst.id, run_instance_now(inst.to_owned(), keep_image, true)).await
}

/// 重建容器但保持停止（数据目录迁移对「迁移前未运行」的应用使用：
/// 避免短暂启动 guest 后又被硬杀——应用自身数据库可能非干净关闭，且 dbus/日志等易变文件会被重新生成）。
pub async fn recreate_instance_stopped(inst: &AppRecord) -> Result<(), String> {
    with_lifecycle(&inst.id, run_instance_now(inst.to_owned(), true, false)).await
}

async fn run_instance_now(inst: AppRecord, keep_image: bool, start: bool) -> Result<(), String> {
    let d = docker();
    let net = ensure_network().await;
    let existing = d.inspect_container(&inst.container_name, None).await.ok();
    let image_override: Option<String> = match (&existing, keep_image) {
        // 修正：keep_image 记 **具名镜像引用（tag）**，不记 image id/digest——
        // 裸 digest 会把旧账固化（重建也拿不到更新），tag 引用让"重建"语义=按现有 tag 重跑。
        (Some(info), true) => info
            .config
            .as_ref()
            .and_then(|c| c.image.clone())
            .filter(|s| !s.is_empty()),
        _ => None,
    };
    // 旧镜像已不在本机（同名 tag 被更新过）→ 原地重启，不换版本
    if let Some(ov) = &image_override {
        if d.inspect_image(ov, None::<bollard::query_parameters::InspectImageOptions>).await.is_err() {
            if !start {
                return Err("应用镜像已不在本机，无法保持停止换卷；请先启动一次应用再重试迁移".into());
            }
            return restart_in_place(&inst, ov).await;
        }
    }
    // 目标镜像：keep_image 重建沿用容器具名引用；否则单应用独立 tag 或全局锁定 tag。
    let target_image = image_override.clone().unwrap_or_else(|| instance_image(&inst));
    if image_override.is_none() {
        // 独立 tag 应用按自身引用确保镜像（不走全局本地回退，避免改写全局镜像选择）
        let has_own_tag = inst.image_tag.as_deref().map(|t| !t.trim().is_empty()).unwrap_or(false);
        if has_own_tag {
            ensure_image_ref(&target_image, Some(&inst.id)).await?;
        } else {
            ensure_image(Some(&inst.id)).await?;
        }
    }
    if let Some(_info) = &existing {
        // 重建前快照旧容器日志
        snapshot_container_log(&inst.id, &inst.container_name, "容器重建（重启/升级/自愈），保留上一容器最后日志").await;
        let _ = d
            .stop_container(&inst.container_name, Some(StopContainerOptions { signal: None, t: Some(STOP_GRACE_SEC) }))
            .await;
        let _ = d
            .remove_container(
                &inst.container_name,
                Some(RemoveContainerOptions { force: true, ..Default::default() }),
            )
            .await;
        invalidate_inspect(&inst.container_name);
    }
    ensure_instance_volume(&inst, image_override.as_deref().unwrap_or(&target_image)).await?;
    let vids = video_devices();
    let dris = if enable_gpu() { dri_devices() } else { Vec::new() };
    let mut binds = vec![format!("{}:/config", inst.volume_name)];
    if !shared_dir().is_empty() {
        let shared_host = if shared_isolation() == "user" {
            format!("{}/{}", shared_dir(), inst.created_by)
        } else {
            shared_dir()
        };
        match ensure_shared_dir(&shared_host, image_override.as_deref().unwrap_or(&target_image)).await {
            Ok(_) => binds.push(format!("{shared_host}:/shared{}", if shared_ro() { ":ro" } else { "" })),
            Err(e) => {
                // 成因定位修正：预备失败绝不静默 bind——明确配置错误入日志（面板可见），跳过挂载。
                journal::append_instance(&inst.id, &format!(
                    "[shared] 配置错误：宿主共享目录 {shared_host} 预备失败（{e}），本次 recreate 不挂载 /shared；请修正共享设置或权限后重建应用"));
            }
        }
    }
    let mut host_config = HostConfig {
        binds: Some(binds),
        network_mode: net.clone(),
        // 统一注入宿主别名：应用内访问 NAS 本机服务一律写 host.docker.internal（经 docker 网关 IP，
        // 规避宿主 LAN IP 的 hairpin 丢包；host-gateway 由 dockerd 解析为该容器网络的网关地址）。
        extra_hosts: Some(vec![crate::docker_shared::host_alias_entry()]),
        security_opt: Some(vec!["seccomp=unconfined".into()]),
        shm_size: Some(SHM_SIZE),
        restart_policy: Some(bollard::models::RestartPolicy {
            name: Some(bollard::models::RestartPolicyNameEnum::UNLESS_STOPPED),
            maximum_retry_count: None,
        }),
        log_config: Some(bollard::models::HostConfigLogConfig {
            typ: Some("json-file".into()),
            config: Some(HashMap::from([("max-size".into(), "20m".into()), ("max-file".into(), "2".into())])),
        }),
        ..Default::default()
    };
    let mut group_add: Vec<String> = Vec::new();
    let mut devices: Vec<bollard::models::DeviceMapping> = Vec::new();
    if !vids.is_empty() {
        devices.extend(vids.iter().map(|dev| bollard::models::DeviceMapping {
            path_on_host: Some(dev.clone()),
            path_in_container: Some(dev.clone()),
            cgroup_permissions: Some("rwm".into()),
        }));
        group_add.push("video".into());
        journal::append_panel("INFO", &format!("[docker] 应用 {} 挂载摄像头设备: {}", inst.id, vids.join(", ")));
    }
    if !dris.is_empty() {
        devices.extend(dris.iter().map(|dev| bollard::models::DeviceMapping {
            path_on_host: Some(dev.clone()),
            path_in_container: Some(dev.clone()),
            cgroup_permissions: Some("rwm".into()),
        }));
        group_add.push("render".into());
        group_add.push("video".into());
        group_add.extend(dri_device_gids(&dris));
        group_add.dedup();
        journal::append_panel("INFO", &format!("[docker] 应用 {} 挂载 GPU 渲染设备: {}", inst.id, dris.join(", ")));
    }
    if !devices.is_empty() {
        host_config.devices = Some(devices);
    }
    if !group_add.is_empty() {
        host_config.group_add = Some(group_add);
    }
    if instance_mem() > 0 {
        host_config.memory = Some(instance_mem());
        host_config.memory_swap = Some(instance_mem());
    }
    if instance_cpu_quota() > 0 {
        host_config.cpu_quota = Some(instance_cpu_quota());
        host_config.cpu_period = Some(100000);
    }
    let mac = realistic_mac(&inst.id);
    // 自定义网络时 MAC 放 endpoint；默认 bridge 无名字可挂，省略（Node 行为一致地为空网络时会设顶层 MAC，
    // 但 0.22 的 ContainerCreateBody 无顶层字段——默认 bridge 场景仅影响伪装效果，不影响功能）。
    // LAN 桥接（第二阶段）：应用开启 lan-bridge 且全局启用时附加 zhiwei-lan macvlan 第二网络，
    // 获得独立 LAN IP（静态指定或池内自动分配）。桥接网络预备失败降级为仅隔离网，不阻塞创建。
    let mut bridge_ip: Option<String> = None;
    let mut bridge_ready = false;
    if let Some(ip) = crate::lan_bridge::bridge_for_container(&inst.id) {
        match crate::lan_bridge::ensure_lan_network().await {
            Ok(()) => {
                bridge_ip = ip;
                bridge_ready = true;
            }
            Err(e) => {
                journal::append_instance(&inst.id, &format!("[lan-bridge] 桥接网络预备失败，本次创建仍走隔离网：{e}"));
            }
        }
    }
    let networking_config = net.map(|net_name| {
        let mut endpoints = HashMap::new();
        endpoints.insert(net_name, EndpointSettings { mac_address: Some(mac), ..Default::default() });
        if bridge_ready {
            let mut ep = EndpointSettings::default();
            if let Some(ip) = &bridge_ip {
                // 静态 IP 必须走 ipam_config.ipv4_address：直接设 ep.ip_address 字段 docker 会忽略
                // （实机踩坑：容器仍按池自动分配 201，IPAMConfig 为 null）
                ep.ipam_config = Some(bollard::models::EndpointIpamConfig {
                    ipv4_address: Some(ip.clone()),
                    ..Default::default()
                });
            }
            endpoints.insert(crate::lan_bridge::LAN_NETWORK.to_string(), ep);
        }
        bollard::models::NetworkingConfig { endpoints_config: Some(endpoints) }
    });
    let config = ContainerCreateBody {
        image: Some(target_image),
        hostname: Some(realistic_hostname(&inst.id)),
        env: Some(env_list(&inst)),
        exposed_ports: Some(vec!["3000/tcp".into()]),
        stop_timeout: Some(STOP_GRACE_SEC as i64),
        host_config: Some(host_config),
        networking_config,
        ..Default::default()
    };
    let created = d
        .create_container(
            Some(CreateContainerOptions { name: Some(inst.container_name.clone()), platform: String::new() }),
            config,
        )
        .await;
    let container_id = match created {
        Ok(resp) => resp.id,
        Err(e) => return Err(format!("创建容器失败：{e}")),
    };
    if !start {
        journal::append_instance(&inst.id, "容器已按原配置重建（保持停止，未启动）");
        invalidate_inspect(&inst.container_name);
        return Ok(());
    }
    invalidate_inspect(&inst.container_name);
    match d.start_container(&container_id, None).await {
        Ok(_) => {
            journal::append_instance(&inst.id, "容器已启动");
            invalidate_inspect(&inst.container_name);
            Ok(())
        }
        Err(e) => {
            // 启动失败但容器已创建（Created 态）→ 清理幽灵容器，否则占着卷名导致删除 409
            let _ = d
                .remove_container(&container_id, Some(RemoveContainerOptions { force: true, ..Default::default() }))
                .await;
            invalidate_inspect(&inst.container_name);
            Err(format!("启动容器失败：{e}"))
        }
    }
}

async fn restart_in_place(inst: &AppRecord, image: &str) -> Result<(), String> {
    let short: String = image.trim_start_matches("sha256:").chars().take(12).collect();
    journal::append_instance(&inst.id, &format!("原镜像 {short} 已不在本机（同名镜像被更新过），改为原地重启容器"));
    let _ = exec_capture(&inst.container_name, &["sh", "-c", "rm -f /tmp/.X[0-9]*-lock"], "root").await;
    docker()
        .restart_container(&inst.container_name, Some(RestartContainerOptions { signal: None, t: Some(10) }))
        .await
        .map_err(|e| format!("{e}"))?;
    invalidate_inspect(&inst.container_name);
    journal::append_instance(&inst.id, "容器已原地重启");
    Ok(())
}

// ---------- 确保运行（对齐 ensureRunning：404 才重建，瞬时故障不重建） ----------
/// 预期的 /shared bind（镜像 lifecycle 组装逻辑；共享未配置=None）。
pub fn expected_shared_bind(created_by: &str) -> Option<String> {
    let dir = crate::docker_shared::shared_dir();
    if dir.is_empty() {
        return None;
    }
    let host = if crate::docker_shared::shared_isolation() == "user" {
        format!("{dir}/{created_by}")
    } else {
        dir
    };
    Some(format!("{host}:/shared{}", if crate::docker_shared::shared_ro() { ":ro" } else { "" }))
}

/// 挂载漂移检测（纯函数，供单测）：容器实际 binds vs 预期 /shared。
/// 缺失/参数不符 → Some(说明)；一致 → None；共享未配置 → None（无预期=无漂移）。
pub fn shared_bind_drift(created_by: &str, binds: &[String]) -> Option<String> {
    let Some(expected) = expected_shared_bind(created_by) else { return None };
    let want = expected.split_once(':').map(|(_, d)| d).unwrap_or("/shared").to_string();
    let ro = want.contains(":ro");
    let dst = want.trim_end_matches(":ro");
    let have = binds.iter().any(|b| {
        b.split_once(':').map(|(_, rest)| rest).map(|rest| {
            let (d, mode) = rest.split_once(':').unwrap_or((rest, ""));
            d == dst && mode == if ro { "ro" } else { "" }
        }).unwrap_or(false)
    });
    if have { None } else { Some("共享目录挂载缺失或参数不符".into()) }
}

pub async fn ensure_running(inst: &AppRecord) -> Result<(), String> {
    let d = docker();
    match d.inspect_container(&inst.container_name, None).await {
        Err(e) => {
            let msg = format!("{e}");
            if msg.contains("404") || msg.to_lowercase().contains("no such container") {
                return run_instance(inst, false).await;
            }
            Err(msg)
        }
        Ok(info) => {
            if info.state.as_ref().and_then(|s| s.running) == Some(true) {
                return Ok(());
            }
            if d.start_container(&inst.container_name, None).await.is_err() {
                return run_instance(inst, false).await;
            }
            invalidate_inspect(&inst.container_name);
            Ok(())
        }
    }
}

// ---------- 升级（拉最新镜像后重建；对齐 upgradeInstance 的诚实上报） ----------
pub async fn upgrade_instance(inst: &AppRecord, skip_pull: bool) -> Result<(), String> {
    let target = instance_image(inst);
    // 说明：zhiwei-wechat 是全部应用共用的基础镜像（guest），名字里的 wechat 是历史仓库名，与「微信」应用无关。
    journal::append_instance(&inst.id, &format!("开始拉取应用镜像 {target}（应用基础镜像，全部应用共用；拉取进度每 30s 记录在面板日志）"));
    let mut pull_err: Option<String> = None;
    if !skip_pull {
        if let Err(e) = pull_image_for(&target).await {
            pull_err = Some(e.clone());
            tracing::warn!("升级时拉取镜像失败，改用本地镜像重建: {e}");
        }
    }
    let before = docker()
        .inspect_container(&inst.container_name, None)
        .await
        .ok()
        .and_then(|i| i.image.clone())
        .unwrap_or_default();
    if let Some(err) = &pull_err {
        if !before.is_empty() {
            let target = docker()
                .inspect_image(&target, None::<bollard::query_parameters::InspectImageOptions>)
                .await
                .ok()
                .and_then(|i| i.id)
                .unwrap_or_default();
            if target == before {
                return Err(format!("拉取新镜像失败（{err}），应用未改动（未升级）。请检查网络/镜像源后重试"));
            }
        }
    }
    let was_stopped = instance_runtime(&inst.container_name).await == "stopped";
    run_instance(inst, false).await?;
    if was_stopped {
        let _ = docker()
            .stop_container(&inst.container_name, Some(StopContainerOptions { signal: None, t: Some(STOP_GRACE_SEC) }))
            .await;
        journal::append_instance(&inst.id, "升级完成，恢复原有的停止状态");
        invalidate_inspect(&inst.container_name);
    }
    let after = docker()
        .inspect_container(&inst.container_name, None)
        .await
        .ok()
        .and_then(|i| i.image.clone())
        .unwrap_or_default();
    if let Some(err) = &pull_err {
        if !before.is_empty() && after == before {
            return Err(format!("拉取新镜像失败（{err}），应用仍在原镜像上重建（未升级）。请检查网络/镜像源后重试"));
        }
    }
    if !before.is_empty() && after != before {
        journal::append_instance(
            &inst.id,
            &format!("镜像已更换：{} → {}", &before[7..19.min(before.len())], &after[7..19.min(after.len())]),
        );
    } else if pull_err.is_none() {
        journal::append_instance(&inst.id, "镜像已是最新，无需更换");
    }
    Ok(())
}

// ---------- 停止 / 删除 ----------
pub async fn stop_instance(inst: &AppRecord) -> Result<(), String> {
    let d = docker();
    match d
        .stop_container(&inst.container_name, Some(StopContainerOptions { signal: None, t: Some(STOP_GRACE_SEC) }))
        .await
    {
        Ok(_) => {
            journal::append_instance(&inst.id, "容器已停止");
            invalidate_inspect(&inst.container_name);
            Ok(())
        }
        Err(_) => Ok(()), // 已停止或不存在
    }
}

pub async fn delete_app(inst: &AppRecord, purge_volume: bool) -> Result<(), String> {
    let d = docker();
    let container_result = async {
        if !purge_volume {
            let _ = d
                .stop_container(&inst.container_name, Some(StopContainerOptions { signal: None, t: Some(STOP_GRACE_SEC) }))
                .await;
        }
        d.remove_container(&inst.container_name, Some(RemoveContainerOptions { force: true, ..Default::default() }))
            .await
    }
    .await;
    if let Err(e) = container_result {
        let msg = format!("{e}");
        if !msg.contains("404") && !msg.to_lowercase().contains("no such container") {
            tracing::warn!("删除容器 {} 失败（忽略）: {}", inst.container_name, msg);
        }
    }
    invalidate_inspect(&inst.container_name);
    if purge_volume {
        let _ = remove_volume_with_data(&inst.volume_name).await;
        journal::delete_instance(&inst.id);
    }
    Ok(())
}

// ---------- 设备身份重置（对齐 regenInstanceMachineId） ----------
pub async fn regen_instance_machine_id(inst: &AppRecord) -> Result<(), String> {
    let has_hook = exec_capture(
        &inst.container_name,
        &["sh", "-c", "test -f /custom-cont-init.d/00-host-identity && echo yes || echo no"],
        "abc",
    )
    .await
    .unwrap_or_default();
    if has_hook.trim() != "yes" {
        return Err("该应用运行的是旧镜像（无设备身份模块），请先「升级应用」后再重置设备 ID".into());
    }
    exec_capture(&inst.container_name, &["sh", "-c", "rm -f /config/.zw-machine-id"], "abc").await?;
    stop_instance(inst).await?;
    run_instance(inst, true).await?; // 身份重置 = 恢复型操作，绝不隐式换镜像
    Ok(())
}

// ---------- 孤儿卷 / 残留容器 ----------
pub struct OrphanVolume {
    pub name: String,
    pub created_at: Option<String>,
    pub size_bytes: Option<i64>,
}

pub async fn list_orphan_volumes(referenced: &std::collections::HashSet<String>) -> Result<Vec<OrphanVolume>, String> {
    let d = docker();
    // 容器视图（含 Created 幽灵容器）也要算"被引用"
    let mut referenced = referenced.clone();
    if let Ok(all) = d.list_containers(Some(ListContainersOptions { all: true, ..Default::default() })).await {
        for c in &all {
            for name in mounted_volume_names(c) {
                referenced.insert(name);
            }
        }
    }
    let vols = d.list_volumes(None::<bollard::query_parameters::ListVolumesOptions>).await.map_err(|e| format!("{e}"))?;
    let mut out: Vec<OrphanVolume> = vols
        .volumes
        .unwrap_or_default()
        .into_iter()
        .filter(|v| is_volume_name(&v.name) && !referenced.contains(&v.name))
        .map(|v| OrphanVolume {
            name: v.name.clone(),
            created_at: v.created_at.map(|ts| format!("{ts}")),
            size_bytes: v.usage_data.as_ref().filter(|u| u.size >= 0).map(|u| u.size),
        })
        .collect();
    out.sort_by(|a, b| match (&a.created_at, &b.created_at) {
        (Some(x), Some(y)) => y.cmp(x),
        _ => std::cmp::Ordering::Equal,
    });
    Ok(out)
}

pub async fn remove_volume(name: &str) -> Result<(), String> {
    remove_volume_with_data(name).await
}

pub struct OrphanContainer {
    pub id: String,
    pub name: String,
    pub status: String,
    pub volume_name: Option<String>,
}

/// 只识别 zhiwei-app-* / zhiwei-wx-* 两个历史前缀（避免误伤同机其它项目）。
pub async fn list_orphan_containers(known: &std::collections::HashSet<String>) -> Result<Vec<OrphanContainer>, String> {
    let all = docker()
        .list_containers(Some(ListContainersOptions { all: true, ..Default::default() }))
        .await
        .map_err(|e| format!("{e}"))?;
    let mut out = Vec::new();
    for c in all {
        let names: Vec<String> =
            c.names.clone().unwrap_or_default().into_iter().map(|n| n.trim_start_matches('/').to_string()).collect();
        let Some(name) = names.into_iter().find(|n| {
            (n.starts_with("zhiwei-app-") || n.starts_with("zhiwei-wx-")) && {
                let rest = &n["zhiwei-app-".len().min(n.len())..];
                // 尾段须是 hex
                rest.chars().all(|ch| ch.is_ascii_hexdigit()) && !rest.is_empty()
            }
        }) else {
            continue;
        };
        if known.contains(&name) {
            continue;
        }
        let vol = mounted_volume_names(&c).into_iter().next();
        out.push(OrphanContainer {
            id: c.id.clone().unwrap_or_default(),
            name,
            status: c
                .status
                .clone()
                .unwrap_or_else(|| c.state.clone().map(|s| s.to_string()).unwrap_or_default()),
            volume_name: vol,
        });
    }
    Ok(out)
}

pub async fn remove_container_by_id(id_or_name: &str) -> Result<(), String> {
    docker()
        .remove_container(id_or_name, Some(RemoveContainerOptions { force: true, ..Default::default() }))
        .await
        .map_err(|e| format!("{e}"))
}

#[allow(dead_code)] // P6b-3c 引擎接入后消费
// ---------- 应用内存占用视图缓存 ----------
pub async fn instance_memory_view(inst: &AppRecord) -> i64 {
    instance_memory_for_view(&inst.id, &inst.container_name).await
}

#[cfg(test)]
mod drift_tests {
    use super::*;

    #[test]
    fn drift_detect_missing_and_ok() {
        // 共享配置是进程级全局态：持锁串行，避免与其它涉共享配置的并行测试互相覆盖
        let _g = crate::docker_shared::SHARED_CFG_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // 共享未配置 → 无预期=无漂移（静默）
        std::env::remove_var("ZW_SHARED_DIR");
        crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg { dir: None, isolation: None, ro: None });
        assert!(shared_bind_drift("u1", &[]).is_none(), "未配置=静默");
        // 配置后：缺 /shared → 报待重建
        crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg {
            dir: Some("/srv/shared".into()), isolation: Some("global".into()), ro: Some(false),
        });
        let binds: Vec<String> = vec!["vol-x:/config".into()];
        assert!(shared_bind_drift("u1", &binds).is_some(), "缺失=待重建");
        // 齐 → 静默
        let ok = vec!["vol-x:/config".into(), "/srv/shared:/shared".into()];
        assert!(shared_bind_drift("u1", &ok).is_none(), "齐=静默");
        // ro 参数不符 → 漂移
        crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg {
            dir: Some("/srv/shared".into()), isolation: Some("global".into()), ro: Some(true),
        });
        assert!(shared_bind_drift("u1", &ok).is_some(), "ro 不符=待重建");
        let okro = vec!["vol-x:/config".into(), "/srv/shared:/shared:ro".into()];
        assert!(shared_bind_drift("u1", &okro).is_none(), "ro 齐=静默");
        crate::docker_shared::set_shared_override(crate::docker_shared::SharedCfg { dir: None, isolation: None, ro: None });
    }
}
