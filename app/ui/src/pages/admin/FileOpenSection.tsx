// 外部文件打开配置（系统管理 → 运维 → 文件打开方式）：
// - 三类深链模板：网页（飞牛文件管理 / 万能编辑器等）、Mac SMB、Windows 资源管理器；
// - 占位符：{path}=绝对路径（http 模板自动 URL 编码）、{rel}=去前导 / 的路径、{name}=文件名；
// - 预设按钮基于当前面板访问地址自动推导 NAS 主机（面板与 NAS 同机部署）；
//   已实测探明：万能编辑器 SPA 读取 ?path=（app/all.editor/index.cgi），系统文件管理读取 hash ?path=（#/trim.file-manager）。
import { useEffect, useState } from 'react';
import { api } from '../../client';

type Cfg = { webTemplate: string; smbTemplate: string; fileTemplate: string; envFallback?: boolean };

const nasOrigin = () => `${window.location.protocol}//${window.location.host}`;
const nasAddr = () => window.location.host || '192.168.1.1:5666';
const nasHost = () => window.location.hostname || '192.168.1.1';

const PRESETS: { label: string; hint: string; pick: (c: Cfg) => Partial<Cfg> }[] = [
  {
    label: '飞牛 · 万能编辑器（推荐）',
    hint: '支持预览+编辑 doc/docx/xls/xlsx/ppt/pptx、pdf、文本/代码/md/html 等几十种格式（已安装则一键可用）',
    pick: () => ({ webTemplate: `${nasOrigin()}/app/all.editor/index.cgi?path={path}` }),
  },
  {
    label: '飞牛 · 系统文件管理',
    hint: '跳到飞牛 web 桌面的文件管理并定位到该文件（预览为主，Office 编辑依赖飞牛文档应用）',
    pick: () => ({ webTemplate: `${nasOrigin()}/#/trim.file-manager?path={path}` }),
  },
  {
    label: 'Mac · SMB 打开',
    hint: 'Finder 经 SMB 直开文件所在目录，本机 Office/WPS 编辑后保存即回写 NAS',
    pick: () => ({ smbTemplate: `smb://${nasHost()}/{rel}` }),
  },
  {
    label: 'Windows · 资源管理器',
    hint: 'file:// UNC 路径，资源管理器直开；浏览器可能拦截，可复制到地址栏',
    pick: () => ({ fileTemplate: `file://${nasHost()}/{rel}` }),
  },
];

export function FileOpenSection() {
  const [cfg, setCfg] = useState<Cfg>({ webTemplate: '', smbTemplate: '', fileTemplate: '', envFallback: false });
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
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 14 }}>
            {PRESETS.map((p) => (
              <button
                key={p.label}
                type="button"
                className="btn"
                title={p.hint}
                onClick={() => {
                  setCfg({ ...cfg, ...p.pick(cfg) });
                  setMsg(`已填入「${p.label}」预设，确认后点击保存`);
                }}
              >
                {p.label}
              </button>
            ))}
          </div>
          {field('网页深链', 'webTemplate', `${nasOrigin()}/app/all.editor/index.cgi?path={path}`, '在面板新标签页打开 NAS 的编辑应用')}
          {field('Mac SMB', 'smbTemplate', `smb://${nasHost()}/{rel}`, 'Finder / Safari 协议唤起，需已配置 SMB 共享')}
          {field('Windows', 'fileTemplate', `file://${nasHost()}/{rel}`, '资源管理器 UNC 路径，部分浏览器会拦截')}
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
