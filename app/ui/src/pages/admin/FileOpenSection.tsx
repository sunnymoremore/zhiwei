// 外部文件打开配置（系统管理 → 运维 → 文件打开方式）：
// - 三类深链模板：网页（飞牛文件管理 / 万能编辑器等）、Mac SMB、Windows 资源管理器；
// - 占位符：{path}=绝对路径（http 模板自动 URL 编码）、{rel}=去前导 / 的路径、{name}=文件名；
// - 预设基于「NAS 地址」输入框推导。三类可用地址（实测结论）：
//   · NAS 局域网 IP：http://<IP>:5666/…，局域网内最直接；
//   · FN Connect 桌面主域名 <user>.fnos.net：统一代理整个 5666 网关，外网深链可用（浏览器需已登录该域名的飞牛桌面）；
//   · 面板应用隧道子域名 <hash>-<n>.<user>.fnos.net：只代理面板，深链必然 403——自动降级为桌面主域名；
//   网页深链指向飞牛 web 网关（默认 5666），不是面板端口——面板端口上的 /app/* 会落到面板 SPA；
// - 已实测探明：万能编辑器 SPA 读取 ?path=（app/all.editor/index.cgi），系统文件管理读取 hash ?path=（#/trim.file-manager）。
import { useEffect, useMemo, useState } from 'react';
import { api } from '../../client';
import { desktopDomainFrom, isAppTunnelHost, isFnosHost } from '../fnConnect';

type Cfg = { webTemplate: string; smbTemplate: string; fileTemplate: string; envFallback?: boolean };

const FNOS_GATEWAY_PORT = 5666;

const currentHostname = () => window.location.hostname || '192.168.1.1';
/** 记住可用作深链的主机名（局域网 IP 或 FN Connect 桌面主域名），隧道子域名不记。 */
const NAS_HOST_KEY = 'zw-nas-lan-host';
const rememberNasHost = (h: string) => {
  if (h && !isAppTunnelHost(h)) {
    try {
      localStorage.setItem(NAS_HOST_KEY, h);
    } catch {
      /* 隐私模式等场景忽略 */
    }
  }
};
const initialNasAddr = () => {
  const cur = currentHostname();
  // 面板应用隧道子域名：自动降级为桌面主域名（外网深链可用），其次用记住的地址
  const derived = desktopDomainFrom(cur) || cur;
  const pick = isAppTunnelHost(cur) ? derived : cur;
  rememberNasHost(pick);
  return pick;
};
/** 网页深链 origin：fnos.net 桌面主域名走 FN Connect 的 https 443 代理（不能拼 :5666，隧道只收 https）；
 * 其余（局域网 IP 等）不带端口时自动补飞牛网关 5666。 */
const webOriginOf = (addr: string) => {
  const a = addr
    .trim()
    .replace(/^https?:\/\//, '')
    .replace(/\/+$/, '');
  if (!a) return '';
  if (a.includes(':')) return `http://${a}`;
  if (isFnosHost(a)) return `https://${a}`;
  return `http://${a}:${FNOS_GATEWAY_PORT}`;
};
const hostOf = (addr: string) =>
  addr
    .trim()
    .replace(/^https?:\/\//, '')
    .replace(/\/+$/, '')
    .split(':')[0] || '192.168.1.1';

export function FileOpenSection() {
  const [cfg, setCfg] = useState<Cfg>({ webTemplate: '', smbTemplate: '', fileTemplate: '', envFallback: false });
  const [nasAddr, setNasAddr] = useState(initialNasAddr);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState('');

  useEffect(() => {
    api
      .fileOpenConfigGet()
      .then((r) => setCfg(r))
      .catch(() => setMsg('读取配置失败'))
      .finally(() => setLoading(false));
  }, []);

  const tunnelWarn = useMemo(() => isAppTunnelHost(nasAddr), [nasAddr]);
  const fnosDesktop = useMemo(() => isFnosHost(nasAddr) && !tunnelWarn, [nasAddr, tunnelWarn]);

  // 用户填入可用地址后记住，下次（包括隧道子域名访问时）默认沿用
  useEffect(() => {
    rememberNasHost(nasAddr);
  }, [nasAddr]);

  const buildPresets = (a: string) => {
    const webOrigin = webOriginOf(a);
    const host = hostOf(a);
    return [
      {
        label: '飞牛 · 万能编辑器（推荐）',
        hint: '支持预览+编辑 doc/docx/xls/xlsx/ppt/pptx、pdf、文本/代码/md/html 等几十种格式（已安装则一键可用）',
        pick: (): Partial<Cfg> => (webOrigin ? { webTemplate: `${webOrigin}/app/all.editor/index.cgi?path={path}` } : {}),
      },
      {
        label: '飞牛 · 系统文件管理',
        hint: '跳到飞牛 web 桌面的文件管理并定位到该文件（预览为主，Office 编辑依赖飞牛文档应用）',
        pick: (): Partial<Cfg> => (webOrigin ? { webTemplate: `${webOrigin}/#/trim.file-manager?path={path}` } : {}),
      },
      {
        label: 'Mac · SMB 打开',
        hint: 'Finder 经 SMB 直开文件所在目录，本机 Office/WPS 编辑后保存即回写 NAS',
        pick: (): Partial<Cfg> => ({ smbTemplate: `smb://${host}/{rel}` }),
      },
      {
        label: 'Windows · 资源管理器',
        hint: 'file:// UNC 路径，资源管理器直开；浏览器可能拦截，可复制到地址栏',
        pick: (): Partial<Cfg> => ({ fileTemplate: `file://${host}/{rel}` }),
      },
    ];
  };
  const presets = buildPresets(nasAddr);

  const save = async () => {
    setBusy(true);
    setMsg('');
    try {
      await api.fileOpenConfigSet({ webTemplate: cfg.webTemplate, smbTemplate: cfg.smbTemplate, fileTemplate: cfg.fileTemplate });
      setMsg('已保存，文件预览里的外部打开入口即刻生效');
    } catch (e: any) {
      setMsg(`保存失败：${e?.message || e}`);
    } finally {
      setBusy(false);
    }
  };

  const field = (label: string, key: 'webTemplate' | 'smbTemplate' | 'fileTemplate', placeholder: string, desc: string) => (
    <div style={{ marginBottom: 12 }}>
      <div className="muted small" style={{ marginBottom: 4 }}>
        <b>{label}</b> · {desc}
      </div>
      <input
        type="text"
        className="input"
        style={{ width: '100%', fontFamily: 'ui-monospace, monospace', fontSize: 12 }}
        value={cfg[key] || ''}
        placeholder={placeholder}
        onChange={(e) => setCfg({ ...cfg, [key]: e.target.value })}
      />
    </div>
  );

  const webPlaceholder = `${webOriginOf(desktopDomainFrom(currentHostname()) || '192.168.1.1')}/app/all.editor/index.cgi?path={path}`;

  return (
    <section className="panel-card" aria-label="文件打开方式">
      <div className="section-row">
        <span className="section-title">文件打开方式</span>
        <span className="muted small">
          文件库中 Office 等文件的「外部编辑器」入口；占位符 {'{path}'}=绝对路径、{'{rel}'}=去前导 / 的路径、{'{name}'}=文件名
        </span>
      </div>
      {loading ? (
        <div className="muted small">读取中…</div>
      ) : (
        <>
          <div style={{ marginBottom: 12 }}>
            <div className="muted small" style={{ marginBottom: 4 }}>
              <b>NAS 地址</b> · 预设按此推导：局域网 IP（如 192.168.31.160）或 FN Connect 桌面主域名（如 zx6658.fnos.net，外网可用）
            </div>
            <input
              type="text"
              className="input"
              style={{ width: '100%', fontFamily: 'ui-monospace, monospace', fontSize: 12 }}
              value={nasAddr}
              placeholder="如 192.168.31.160（局域网）或 your.fnos.net（外网）"
              onChange={(e) => setNasAddr(e.target.value)}
            />
            {tunnelWarn && (
              <div className="muted small" style={{ marginTop: 4, color: 'var(--danger)' }}>
                当前是面板应用的 FN Connect 隧道子域名，只代理面板、深链必然 403。已自动改用桌面主域名{' '}
                <b>{desktopDomainFrom(nasAddr) || '…'}</b>（它代理整个飞牛 web 网关，外网深链可用，浏览器需先登录该域名的飞牛桌面）；也可改
                NAS <b>局域网 IP</b>。
              </div>
            )}
            {fnosDesktop && (
              <div className="muted small" style={{ marginTop: 4 }}>
                当前是 FN Connect 桌面主域名，网页深链在外网同样可用；前提是浏览器已登录此域名的飞牛桌面。SMB / file:// 模板仅局域网有效。
              </div>
            )}
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 14 }}>
            {presets.map((p) => (
              <button
                key={p.label}
                type="button"
                className="btn"
                title={p.hint}
                onClick={() => {
                  setCfg({ ...cfg, ...p.pick() });
                  setMsg(`已按 NAS 地址「${nasAddr}」填入「${p.label}」预设，确认后点击保存`);
                }}
              >
                {p.label}
              </button>
            ))}
          </div>
          {field('网页深链', 'webTemplate', webPlaceholder, '指向飞牛 web 网关（默认端口 5666），不是面板端口')}
          {field('Mac SMB', 'smbTemplate', `smb://${hostOf(currentHostname())}/{rel}`, 'Finder / Safari 协议唤起，需已配置 SMB 共享')}
          {field('Windows', 'fileTemplate', `file://${hostOf(currentHostname())}/{rel}`, '资源管理器 UNC 路径，部分浏览器会拦截')}
          <div style={{ display: 'flex', alignItems: 'center', gap: 12 }}>
            <button type="button" className="btn btn-primary" disabled={busy} onClick={() => void save()}>
              {busy ? '保存中…' : '保存'}
            </button>
            {cfg.envFallback && <span className="muted small">已配置环境变量 ZW_HOST_FILEAPP_URL，网页深链留空时按其兜底</span>}
            {msg && <span className="muted small">{msg}</span>}
          </div>
        </>
      )}
    </section>
  );
}

export default FileOpenSection;
