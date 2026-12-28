// 局域网桥接（第二阶段，系统管理 → 运维 → 镜像与网络下方）：
// - 全局：一次性配置 macvlan 桥接网络（网卡 / 子网 / 网关 / 地址池），保存即创建 zhiwei-lan 网络；
// - 按应用：列表里逐个切换「隔离网 / 局域网桥接」与 IP（自动从池分配或手动指定），重建应用后生效。
// 安全提示：开启桥接的应用获得独立局域网 IP，等于一台局域网设备——出站直连局域网、
// 局域网设备可主动访问该容器；macvlan 特性决定 NAS 宿主无法直接访问桥接容器（仍可经隔离网 IP）。
import { useEffect, useState } from 'react';
import { api, type LanBridgeConfig } from '../../client';

export function LanBridgeSection() {
  const [cfg, setCfg] = useState<LanBridgeConfig | null>(null);
  const [busy, setBusy] = useState(false);
  const [savingApp, setSavingApp] = useState('');
  const [msg, setMsg] = useState('');

  const say = (m: string) => setMsg(m);

  const load = async () => {
    try {
      setCfg(await api.lanBridgeGet());
    } catch (e: any) {
      say(e?.message || '读取桥接配置失败');
    }
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const saveGlobal = async () => {
    if (!cfg) return;
    setBusy(true);
    try {
      const saved = await api.lanBridgeSave({
        enabled: cfg.enabled,
        interface: cfg.interface.trim(),
        subnet: cfg.subnet.trim(),
        gateway: cfg.gateway.trim(),
        poolStart: cfg.poolStart.trim(),
        poolEnd: cfg.poolEnd.trim(),
      });
      setCfg(saved);
      say(
        saved.enabled
          ? '桥接配置已保存，zhiwei-lan 网络就绪；给应用开启桥接并重建后接入局域网'
          : '桥接已关闭（已存在的 zhiwei-lan 网络不受影响，可手动删除）',
      );
    } catch (e: any) {
      say(e?.message || '保存失败');
    } finally {
      setBusy(false);
    }
  };

  const saveApp = async (id: string, mode: 'isolated' | 'lan-bridge', ip: string) => {
    setSavingApp(id);
    try {
      await api.appNetworkSave(id, { mode, ip });
      say(mode === 'lan-bridge' ? '已开启桥接，重建该应用后生效' : '已切回隔离网，重建该应用后生效');
      void load();
    } catch (e: any) {
      say(e?.message || '保存失败');
    } finally {
      setSavingApp('');
    }
  };

  if (!cfg) return null;
  const f = (label: string, key: keyof LanBridgeConfig, placeholder: string) => (
    <label className="muted small" style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 180, flex: 1 }}>
      {label}
      <input
        type="text"
        className="input"
        style={{ fontFamily: 'ui-monospace, monospace', fontSize: 12 }}
        value={String(cfg[key] ?? '')}
        placeholder={placeholder}
        onChange={(e) => setCfg({ ...cfg, [key]: e.target.value })}
      />
    </label>
  );

  return (
    <section className="panel-card" aria-label="局域网桥接">
      <div className="section-row">
        <span className="section-title">局域网桥接（高级）</span>
        <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 13 }}>
          <input type="checkbox" checked={cfg.enabled} onChange={(e) => setCfg({ ...cfg, enabled: e.target.checked })} />
          启用
        </label>
      </div>
      <div className="muted small" style={{ marginBottom: 10 }}>
        开启后可给单个应用接入家庭局域网（macvlan，独立 IP，与 NAS 平级）。应用内访问 NAS 本机服务**无需**桥接——统一用
        <span className="mono"> host.docker.internal:&lt;端口&gt; </span>即可。
        {cfg.networkStatus?.exists && <> 桥接网络已就绪，当前接入 {cfg.networkStatus.containers?.length ?? 0} 个容器。</>}
      </div>
      {cfg.enabled && (
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10, marginBottom: 10 }}>
          {f('NAS 物理网卡名', 'interface', '如 eno1 / eth0 / enp3s0')}
          {f('局域网子网', 'subnet', '192.168.31.0/24')}
          {f('网关', 'gateway', '192.168.31.1')}
          {f('地址池起', 'poolStart', '192.168.31.201')}
          {f('地址池止', 'poolEnd', '192.168.31.210')}
        </div>
      )}
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap', marginBottom: 6 }}>
        <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void saveGlobal()}>
          {busy ? '保存中…' : '保存桥接配置'}
        </button>
        {msg && <span className="muted small">{msg}</span>}
        {(cfg.usedIps?.length ?? 0) > 0 && (
          <span className="muted small">
            已占用静态 IP：<span className="mono">{cfg.usedIps!.join('、')}</span>
          </span>
        )}
      </div>
      {(cfg.apps?.length ?? 0) > 0 && (
        <div style={{ marginTop: 8 }}>
          <div className="muted small" style={{ marginBottom: 6 }}>
            应用接入模式（变更后需重建应用生效；桥接等于把应用直接暴露在局域网，请只对可信应用开启）：
          </div>
          {cfg.apps!.map((a) => (
            <AppBridgeRow key={a.id} app={a} busy={savingApp === a.id} onSave={(mode, ip) => void saveApp(a.id, mode, ip)} />
          ))}
        </div>
      )}
    </section>
  );
}

function AppBridgeRow({
  app,
  busy,
  onSave,
}: {
  app: { id: string; name: string; kind: string; mode: 'isolated' | 'lan-bridge'; ip: string };
  busy: boolean;
  onSave: (mode: 'isolated' | 'lan-bridge', ip: string) => void;
}) {
  const [mode, setMode] = useState<'isolated' | 'lan-bridge'>(app.mode);
  const [ip, setIp] = useState(app.mode === 'lan-bridge' ? app.ip : 'auto');
  const dirty = mode !== app.mode || (mode === 'lan-bridge' && ip !== app.ip);
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', marginBottom: 6 }}>
      <span style={{ minWidth: 140, fontSize: 13 }}>{app.name}</span>
      <select
        className="input"
        style={{ width: 130, fontSize: 12 }}
        value={mode}
        onChange={(e) => {
          const m = e.target.value as 'isolated' | 'lan-bridge';
          setMode(m);
          if (m === 'isolated') setIp('auto');
        }}
        aria-label={`${app.name} 网络模式`}
      >
        <option value="isolated">隔离网（默认）</option>
        <option value="lan-bridge">局域网桥接</option>
      </select>
      {mode === 'lan-bridge' && (
        <input
          type="text"
          className="input"
          style={{ width: 150, fontFamily: 'ui-monospace, monospace', fontSize: 12 }}
          value={ip}
          placeholder="auto 或 静态 IP"
          onChange={(e) => setIp(e.target.value.trim())}
          aria-label={`${app.name} 桥接 IP`}
        />
      )}
      <button type="button" className="btn btn-small" disabled={busy || !dirty} onClick={() => onSave(mode, ip)}>
        {busy ? '保存中…' : '保存'}
      </button>
      {app.mode === 'lan-bridge' && <span className="muted small mono">当前：{app.ip === 'auto' ? '池内自动分配' : app.ip}</span>}
    </div>
  );
}

export default LanBridgeSection;
