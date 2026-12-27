// 文件库 →「打开方式」面板里的内置 Office 编辑器卡片：
// 启用开关（localStorage 记忆）+ 安装状态 + 一键安装（拉 ghcr.io/ranuts/document 镜像解包静态资源）。
// 安装为后台任务（进度轮询），安装完成即时生效，无需重启面板。
import { useEffect, useRef, useState } from 'react';
import { api } from '../../client';
import { prefetchOfficeEditor } from './officeEditorPrefetch';

const ENABLE_KEY = 'zw-office-editor';

export function officeEditorEnabled(): boolean {
  try {
    return localStorage.getItem(ENABLE_KEY) !== '0';
  } catch {
    return true;
  }
}

export function setOfficeEditorEnabled(v: boolean): void {
  try {
    localStorage.setItem(ENABLE_KEY, v ? '1' : '0');
  } catch {
    /* 无痕模式下记忆失效，仅当前会话 */
  }
}

/** 供 /file-view 门控：启用且已安装才内嵌编辑器（installed 结果带短时缓存）。 */
let installedCache: { value: boolean; at: number } | null = null;
export async function officeEditorUsable(): Promise<boolean> {
  if (!officeEditorEnabled()) return false;
  if (installedCache && Date.now() - installedCache.at < 60_000) return installedCache.value;
  try {
    const r = await api.officeEditorStatus();
    installedCache = { value: !!r.installed, at: Date.now() };
    return !!r.installed;
  } catch {
    return false;
  }
}

export function OfficeEditorCard({ toast }: { toast: (m: string, t?: 'ok' | 'error' | 'info') => void }) {
  const [installed, setInstalled] = useState<boolean | null>(null);
  const [enabled, setEnabled] = useState(officeEditorEnabled());
  const [job, setJob] = useState<{
    state: string;
    stage: string;
    error: string | null;
    progress: { pct: number | null; layersTotal: number; layersDone: number; bytesCurrent: number; bytesTotal: number } | null;
  } | null>(null);
  const timer = useRef<ReturnType<typeof setInterval> | null>(null);

  const load = async () => {
    try {
      const r = await api.officeEditorStatus();
      setInstalled(!!r.installed);
    } catch {
      setInstalled(false);
    }
  };
  useEffect(() => {
    void load();
    return () => {
      if (timer.current) clearInterval(timer.current);
    };
  }, []);

  const poll = (jobId: string) => {
    if (timer.current) clearInterval(timer.current);
    timer.current = setInterval(async () => {
      try {
        const r = await api.officeEditorJob(jobId);
        setJob({ state: r.state, stage: r.stage, error: r.error, progress: r.progress });
        if (r.state !== 'running') {
          if (timer.current) clearInterval(timer.current);
          timer.current = null;
          if (r.state === 'done') {
            installedCache = { value: true, at: Date.now() };
            setInstalled(true);
            // 安装完成立即预热引擎资源，首次打开 Office 文件不等下载
            prefetchOfficeEditor(true);
            toast('内置 Office 编辑器安装完成，Office 文件新标签页即可在线编辑', 'ok');
          } else {
            toast(`内置编辑器安装失败：${r.error || '未知错误'}`, 'error');
          }
        }
      } catch {
        /* 轮询失败下次再试 */
      }
    }, 2000);
  };

  const install = async () => {
    try {
      const r = await api.officeEditorInstall();
      setJob({ state: 'running', stage: '拉取编辑器镜像', error: null, progress: null });
      poll(r.job);
    } catch (e) {
      toast((e as Error)?.message || '启动安装失败', 'error');
    }
  };

  // 拉取进度条（镜像 431MB，按层/字节聚合，与面板升级进度条同款样式）
  const fmtMB = (n: number) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)}MB` : `${Math.max(1, Math.round(n / 1024))}KB`);
  const p = job?.state === 'running' && job.stage === '拉取编辑器镜像' ? job.progress : null;
  const pullBar = p && (p.pct != null || p.layersTotal > 0) && (
    <div role="status" aria-live="polite" style={{ marginTop: 8 }}>
      <div style={{ height: 6, borderRadius: 999, background: 'var(--line, rgba(127,127,127,.25))', overflow: 'hidden' }}>
        <div
          style={{
            width: `${p.pct ?? 4}%`,
            height: '100%',
            borderRadius: 999,
            background: 'var(--accent-fill)',
            transition: 'width .6s ease',
          }}
        />
      </div>
      <div className="muted small" style={{ marginTop: 4 }}>
        拉取编辑器镜像
        {p.pct != null ? ` ${p.pct}%` : ''}
        {p.bytesTotal > 0 && `（${fmtMB(p.bytesCurrent)}/${fmtMB(p.bytesTotal)}`}
        {p.layersTotal > 0 && (p.bytesTotal > 0 ? `，层 ${p.layersDone}/${p.layersTotal}）` : `（层 ${p.layersDone}/${p.layersTotal}）`)}
        {p.bytesTotal === 0 && p.layersTotal === 0 && '…'}
      </div>
    </div>
  );

  return (
    <div className="panel-card" style={{ marginTop: 14 }}>
      <h2>内置 Office 编辑器</h2>
      <p className="muted small" style={{ lineHeight: 1.7 }}>
        基于 OnlyOffice 本地版（开源 ranuts/document，AGPL-3.0）：docx / xlsx / pptx / pdf 等在浏览器内直接编辑保存，
        局域网与远程（隧道）一致可用，不依赖 NAS 应用深链。静态资源约 430MB，首次安装需拉取镜像，安装后可随时关闭开关停用入口。
      </p>
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <label style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <input
            type="checkbox"
            checked={enabled}
            onChange={(e) => {
              setEnabled(e.target.checked);
              setOfficeEditorEnabled(e.target.checked);
              // 点开关即预热（用户明确表达了要用编辑器的意图）
              if (e.target.checked && installed) prefetchOfficeEditor(true);
            }}
          />
          启用（Office 文件在新标签页内直接编辑）
        </label>
        <span className="muted small">{installed === null ? '' : installed ? '已安装' : '未安装'}</span>
        {!installed && (
          <button type="button" className="btn small" disabled={!!job && job.state === 'running'} onClick={() => void install()}>
            {job && job.state === 'running' ? '安装中…' : '下载安装'}
          </button>
        )}
      </div>
      {pullBar}
      {job && job.state === 'running' && !pullBar && (
        <div className="muted small" style={{ marginTop: 8 }}>
          {job.stage}…
        </div>
      )}
      {job?.error && (
        <div className="muted small" style={{ color: 'var(--danger)', marginTop: 8 }}>
          安装失败：{job.error}
        </div>
      )}
    </div>
  );
}
