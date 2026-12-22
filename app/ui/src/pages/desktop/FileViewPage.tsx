// /file-view 全屏标签页：大文件、Office 文档及弹窗内「新标签页打开」的落地页。
// 与弹窗共用同一个 FilePreviewModal 组件（layout='page'），继承在线编辑、历史回滚与未保存守卫。
import { useEffect, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import { api } from '../../client';
import FilePreviewModal from './FilePreviewModal';

export default function FileViewPage() {
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const [size, setSize] = useState(0);
  const id = params.get('app') || '';
  const name = params.get('name') || '';
  const scope = params.get('scope') === 'shared' ? 'shared' : 'desktop';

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

  const url = scope === 'shared' ? api.sharedFileUrl(id, name) : api.downloadFileUrl(id, name);
  return (
    <FilePreviewModal
      id={id}
      name={name}
      size={size}
      scope={scope}
      url={url}
      layout="page"
      onClose={() => {
        if (window.opener) window.close();
        else navigate(`/i/${encodeURIComponent(id)}`);
      }}
      onChanged={() => {}}
      toast={() => {}}
    />
  );
}
