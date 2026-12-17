// Split out of Admin.tsx (P1-7).
import { useRef, useState } from 'react';
import { cropToDataUrl } from './InstanceAdminCard';
import Cropper from 'react-easy-crop';
import { api, type AppWithStatus } from '../../client';
import { APP_GLYPH_CHOICES, InstanceIcon } from '../../AppGlyph';
import { Modal, useUI } from '../../overlays';

export function InstanceIconEditor({ inst, onClose, onDone }: { inst: AppWithStatus; onClose: () => void; onDone: () => void }) {
  const { toast } = useUI();
  const [sel, setSel] = useState<string>(inst.icon || ''); // '' = app default
  const [busy, setBusy] = useState(false);
  const [cropSrc, setCropSrc] = useState(''); // non-empty = cropping mode
  const [crop, setCrop] = useState({ x: 0, y: 0 });
  const [zoom, setZoom] = useState(1);
  const [area, setArea] = useState<{ x: number; y: number; width: number; height: number } | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  const onPickFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const f = e.target.files?.[0];
    e.target.value = '';
    if (!f) return;
    if (!f.type.startsWith('image/')) return toast('请选择图片文件', 'error');
    if (f.size > 8 * 1024 * 1024) return toast('图片过大（>8MB）', 'error');
    const r = new FileReader();
    r.onload = () => {
      setCropSrc(String(r.result));
      setCrop({ x: 0, y: 0 });
      setZoom(1);
    };
    r.readAsDataURL(f);
  };

  const confirmCrop = async () => {
    if (!cropSrc || !area) return;
    try {
      setSel(await cropToDataUrl(cropSrc, area));
      setCropSrc('');
    } catch {
      toast('裁剪失败', 'error');
    }
  };

  const save = async () => {
    setBusy(true);
    try {
      await api.setAppIcon(inst.id, sel || null);
      onDone();
      onClose();
    } catch (e: any) {
      toast(e?.message || '保存失败', 'error');
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal onClose={onClose} maxWidth={460}>
      <h2>图标 · {inst.name}</h2>
      {cropSrc ? (
        <>
          <div className="icon-crop">
            <Cropper
              image={cropSrc}
              crop={crop}
              zoom={zoom}
              aspect={1}
              showGrid={false}
              onCropChange={setCrop}
              onZoomChange={setZoom}
              onCropComplete={(_, a) => setArea(a)}
            />
          </div>
          <input
            type="range"
            aria-label="图标缩放"
            min={1}
            max={3}
            step={0.01}
            value={zoom}
            onChange={(e) => setZoom(Number(e.target.value))}
          />
          <div className="modal-actions">
            <button type="button" className="btn" onClick={() => setCropSrc('')}>
              返回
            </button>
            <button type="button" className="btn btn-primary" onClick={confirmCrop}>
              裁剪并使用
            </button>
          </div>
        </>
      ) : (
        <>
          <div className="icon-edit-top">
            <InstanceIcon icon={sel || undefined} appType={inst.kind} size={56} radius={14} />
            <div className="muted small">
              预览（{sel.startsWith('data:') ? '自定义图片' : sel.startsWith('builtin:') ? '内置图标' : '按应用默认'}）
            </div>
          </div>
          <div className="field-label">内置图标</div>
          <div className="icon-grid">
            <button type="button" className={'icon-pick' + (sel === '' ? ' sel' : '')} onClick={() => setSel('')}>
              <InstanceIcon appType={inst.kind} size={38} radius={11} />
              <span>默认</span>
            </button>
            {APP_GLYPH_CHOICES.map((c) => (
              <button
                type="button"
                key={c.key}
                className={'icon-pick' + (sel === `builtin:${c.key}` ? ' sel' : '')}
                onClick={() => setSel(`builtin:${c.key}`)}
              >
                <InstanceIcon icon={`builtin:${c.key}`} size={38} radius={11} />
                <span>{c.label}</span>
              </button>
            ))}
          </div>
          <button type="button" className="btn" onClick={() => fileRef.current?.click()}>
            上传图片并裁剪…
          </button>
          <input ref={fileRef} type="file" accept="image/*" hidden onChange={onPickFile} />
          <div className="modal-actions">
            <button type="button" className="btn" onClick={onClose} disabled={busy}>
              取消
            </button>
            <button type="button" className="btn btn-primary" onClick={save} disabled={busy}>
              保存
            </button>
          </div>
        </>
      )}
    </Modal>
  );
}

// Chat message backup (full + incremental): backs up only chat data (WeChat xwechat_files/.xwechat/machine-id/Desktop; QQ .config/QQ),
// not the program itself or core dumps. The app is briefly stopped before backup to merge WAL, then automatically resumed.
