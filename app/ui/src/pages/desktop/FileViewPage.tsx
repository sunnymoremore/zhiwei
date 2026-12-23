// /file-view 全屏标签页：大文件、Office 文档及弹窗内「新标签页打开」的落地页。
// Office 文件在内置编辑器（ranuts/document 同源 iframe，open-buffer 注入 + 保存回传）可用且启用时
// 走内置编辑器；未安装/未启用时回退 FilePreviewModal（NAS 应用深链等分层入口）。
// 其余类型沿用 FilePreviewModal（layout='page'），继承在线编辑、历史回滚与未保存守卫。
import { useEffect, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import { api } from '../../client';
import FilePreviewModal from './FilePreviewModal';
import OfficeEditorEmbed from './OfficeEditorEmbed';
import { officeEditorUsable } from './OfficeEditorCard';
import { previewKind } from '../desktopUtils';

export default function FileViewPage() {
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const [size, setSize] = useState(0);
  const [embedReady, setEmbedReady] = useState<boolean | null>(null); // null=判定中
  const [closed, setClosed] = useState(false);
  const id = params.get('app') || '';
  const name = params.get('name') || '';
  const scope = params.get('scope') === 'shared' ? 'shared' : 'desktop';
  const isOffice = previewKind(name) === 'office';

  useEffect(() => {
    if (!id || !name) return;
    let alive = true;
    const req = scope === 'shared' ? api.sharedFiles(id) : api.listFiles(id);
    req
      .then((r) => {
        const f = r.files.find((x) => x.name === name);
        if (alive && f) setSize(f.size);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [id, name, scope]);

  useEffect(() => {
    if (!isOffice) return;
    let alive = true;
    officeEditorUsable().then((ok) => {
      if (alive) setEmbedReady(ok);
    });
    return () => {
      alive = false;
    };
  }, [isOffice]);

  // /file-view 是独立的全屏标签页（由 rel=noopener 打开，window.opener 为 null）。
  // 关闭时只尝试关闭本标签页，绝不 navigate('/i/:id')：那会让这个标签页变成第二个工作台并抢占 VNC 通道。
  const handleClose = () => {
    setClosed(true);
    window.close();
  };

  if (closed) {
    return (
      <div className="center-screen">
        <div className="muted small">已关闭，请直接关闭此标签页。</div>
        <button type="button" className="btn" style={{ marginTop: 12 }} onClick={() => window.close()}>
          关闭标签页
        </button>
      </div>
    );
  }

  if (!id || !name) {
    return (
      <div className="center-screen">
        <div className="muted small">缺少文件参数，请从文件库重新打开。</div>
        <button type="button" className="btn" style={{ marginTop: 12 }} onClick={() => navigate('/')}>
          返回工作台
        </button>
      </div>
    );
  }

  // 内置编辑器可用性判定中（null）：只显示加载占位，绝不先渲染 FilePreviewModal，
  // 否则会闪现「选择万能编辑器 / SMB / 下载」的旧打开方式页再跳到 Office 编辑器。
  if (isOffice && embedReady === null) {
    return (
      <div className="center-screen">
        <div className="muted small">正在准备 Office 编辑器…</div>
      </div>
    );
  }

  const url = scope === 'shared' ? api.sharedFileUrl(id, name) : api.downloadFileUrl(id, name);
  if (isOffice && embedReady) {
    return <OfficeEditorEmbed id={id} name={name} scope={scope} url={url} size={size} onClose={handleClose} />;
  }
  return (
    <FilePreviewModal
      id={id}
      name={name}
      size={size}
      scope={scope}
      url={url}
      layout="page"
      onClose={handleClose}
      onChanged={() => {}}
      toast={() => {}}
    />
  );
}
