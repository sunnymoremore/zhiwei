// Split out of Admin.tsx (P1-7).
import { useEffect, useState } from 'react';
import { api } from '../../client';
import { useUI } from '../../overlays';
import { fmtBytes, fmtDate } from '../adminUtils.js';

export function ChatBackupPanel({ instId, disabled }: { instId: string; disabled: boolean }) {
  const { toast, confirm } = useUI();
  const [chain, setChain] = useState<import('../../client').ChatChain | null>(null);
  const [loadErr, setLoadErr] = useState('');
  const [busy, setBusy] = useState('');

  const load = async () => {
    try {
      setChain(await api.chatBackupList(instId));
      setLoadErr('');
    } catch (e: any) {
      setLoadErr(e?.message || '读取备份列表失败');
    }
  };
  useEffect(() => {
    load(); /* eslint-disable-next-line react-hooks/exhaustive-deps */
  }, [instId]);

  // Poll background task progress
  const waitJob = async (job: string): Promise<any> => {
    for (let i = 0; i < 900; i++) {
      const r = await api.chatBackupJob(instId, job);
      if (r.state === 'done') return r.result;
      if (r.state === 'error') throw new Error(r.error || '任务失败');
      if (r.stage) setBusy(`${r.stage}…`);
      await new Promise((res) => setTimeout(res, 1000));
    }
    throw new Error('任务超时，请在备份列表查看结果');
  };

  const runBackup = async (mode: 'full' | 'inc') => {
    if (mode === 'inc' && chain && chain.entries.length === 0) {
      toast('请先执行一次全量备份', 'error');
      return;
    }
    const ok = await confirm({
      title: mode === 'full' ? '执行全量聊天备份？' : '执行增量聊天备份？',
      body: '备份期间会短暂冻结应用（约几秒，暂停写入以保证聊天库快照一致），随后自动恢复，桌面不重启。产物保存在 NAS 面板数据目录，可随时下载。',
      confirmText: mode === 'full' ? '开始全量备份' : '开始增量备份',
    });
    if (!ok) return;
    setBusy(mode === 'full' ? '准备全量备份…' : '准备增量备份…');
    try {
      const { job } = await api.chatBackupRun(instId, mode);
      await waitJob(job);
      toast(mode === 'full' ? '全量备份完成' : '增量备份完成', 'ok');
      await load();
    } catch (e: any) {
      toast(e?.message || '备份失败', 'error');
    } finally {
      setBusy('');
    }
  };

  const doRestore = async (e: import('../../client').ChatBackupEntry) => {
    const ok = await confirm({
      title: '恢复到此备份？',
      body: `将恢复到 ${fmtDate(e.createdAt)} 的${kindName(e.kind)}备份${
        e.kind === 'inc' ? '（会从其全量基线依次回放增量）' : ''
      }。恢复前会先自动备份当前聊天数据（列表里会新增一条「恢复前」备份，可随时用它退回）；恢复期间应用会停止后自动启动。`,
      danger: true,
      confirmText: '覆盖恢复',
    });
    if (!ok) return;
    setBusy('恢复中…');
    try {
      const { job } = await api.chatBackupRestore(instId, e.id);
      await waitJob(job);
      toast('恢复完成，应用已重新启动', 'ok');
    } catch (err: any) {
      toast(err?.message || '恢复失败', 'error');
    } finally {
      setBusy('');
    }
  };

  const doDelete = async (e: import('../../client').ChatBackupEntry) => {
    const ok = await confirm({
      title: '删除此备份？',
      body: `删除 ${fmtDate(e.createdAt)} 的备份文件。注意：若其它增量依赖它作为基线，那些增量将无法单独恢复。`,
      danger: true,
      confirmText: '删除',
    });
    if (!ok) return;
    setBusy('删除中…');
    try {
      await api.chatBackupDelete(instId, e.id);
      toast('已删除', 'ok');
      await load();
    } catch (err: any) {
      toast(err?.message || '删除失败', 'error');
    } finally {
      setBusy('');
    }
  };

  // guard = 恢复前自动保护备份（同样含全部文件，可当基线用）
  const isBase = (k: string) => k === 'full' || k === 'guard';
  const kindName = (k: string) => (k === 'full' ? '全量' : k === 'guard' ? '恢复前' : '增量');

  const entries = chain?.entries || [];
  const offline = disabled || !!busy;

  return (
    <div className="vol-sec">
      <div className="vol-section-label">聊天消息备份（全量 / 增量）</div>
      <div className="vol-topbar">
        <button type="button" className="btn" disabled={offline} onClick={() => runBackup('full')}>
          全量备份
        </button>
        <button type="button" className="btn" disabled={offline || entries.length === 0} onClick={() => runBackup('inc')}>
          增量备份
        </button>
        <button type="button" className="btn" disabled={!!busy} onClick={load}>
          刷新列表
        </button>
      </div>
      <div className="vol-hint">
        只备份聊天数据（聊天库 / 资源 / 收到的文件 / 解密机器 ID），不含程序本体。库为加密格式，需在原环境恢复才可解密阅读。
      </div>
      {busy && <div className="vol-busy">{busy}</div>}
      {loadErr && <div className="vol-warn">{loadErr}</div>}
      {entries.length > 0 && (
        <ul className="entry-table no-av" aria-label="聊天备份列表">
          {[...entries].reverse().map((e) => (
            <li key={e.id} className="entry">
              <div className="entry-main">
                <div className="entry-body">
                  <span className="entry-name mono">
                    <span className={`chatbk-tag ${e.kind}`}>{kindName(e.kind)}</span>
                    {fmtDate(e.createdAt)}
                  </span>
                  <div className="entry-meta">
                    <span>{fmtBytes(e.bytes)}</span>
                    <span>{e.fileCount} 个文件</span>
                  </div>
                </div>
              </div>
              <div className="entry-state">
                <span className={`tag ${isBase(e.kind) ? 'tag-busy' : 'tag-muted'}`}>
                  {isBase(e.kind) ? '基线' : `基于 ${e.base?.slice(0, 13) || '—'}`}
                </span>
              </div>
              <div className="entry-act">
                <a className="btn entry-btn" href={api.chatBackupDownloadUrl(instId, e.id)} target="_blank" rel="noreferrer">
                  下载
                </a>
                <button type="button" className="btn entry-btn" disabled={offline} onClick={() => doRestore(e)}>
                  恢复
                </button>
                <button type="button" className="btn entry-btn chatbk-del" disabled={offline} onClick={() => doDelete(e)}>
                  删除
                </button>
              </div>
            </li>
          ))}
        </ul>
      )}
      {!loadErr && entries.length === 0 && <div className="vol-hint">暂无备份。先执行一次全量备份。</div>}
    </div>
  );
}

// Data volume management (admins only): whole-volume backup/restore + a file browser (browse/upload/extract/download/rename/move/delete).
// Main scenarios: migrating PC WeChat data up, migrating across apps, offline backups. File browsing operates on a "running" app
// (browse/rename/delete rely on docker exec, so the container must be running). Whole-volume restore overwrites data and warns strongly; after server-side validation it automatically stops → writes → relaunches the app.
