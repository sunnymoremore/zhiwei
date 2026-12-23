// 懒加载 CodeMirror 6：仅进入编辑态时动态 import codeMirrorSetup，
// 主包不含编辑器代码（vite 自动拆分独立 chunk）。
import { useEffect, useRef, useState } from 'react';
import type { EditorView } from '@codemirror/view';

export default function CodeEditor({
  value,
  name,
  onChange,
  onSave,
}: {
  value: string;
  name: string;
  onChange: (v: string) => void;
  onSave: () => void;
}) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const cb = useRef({ onChange, onSave });
  cb.current = { onChange, onSave };
  const [err, setErr] = useState('');

  useEffect(() => {
    let alive = true;
    let inst: EditorView | null = null;
    void import('./codeMirrorSetup')
      .then(({ mountCodeEditor }) => {
        if (!alive || !host.current) return;
        inst = mountCodeEditor(
          host.current,
          value,
          name,
          (v) => cb.current.onChange(v),
          () => cb.current.onSave(),
        );
        view.current = inst;
      })
      .catch((e: any) => alive && setErr(`编辑器加载失败：${e?.message || e}`));
    return () => {
      alive = false;
      inst?.destroy();
      view.current = null;
    };
    // 仅在切换文件/首次进入时挂载；外部值变化由父组件通过 key 控制
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [name]);

  return err ? (
    <div className="muted small" style={{ padding: 16, color: 'crimson' }}>
      {err}
    </div>
  ) : (
    <div className="file-cm-host" ref={host} />
  );
}
