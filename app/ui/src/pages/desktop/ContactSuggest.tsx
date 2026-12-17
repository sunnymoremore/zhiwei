import { useEffect, useRef, useState } from 'react';
import { api } from '../../client';

type Option = { name: string; chatType: 'direct' | 'group' };

// Chat-name suggestions (read-only bridge): type keywords → fetch candidate names → click to fill back. Candidates exist only when WeChat + bridge are ready;
// otherwise no candidates, silently — the typing/manual-entry path is completely unaffected. Only names are returned, never message bodies/accounts.
export function ContactSuggest({
  id,
  kind,
  onPick,
  placeholder = '输入会话名关键词，从候选中选择（也可直接手输）',
}: {
  id: string;
  kind?: 'direct' | 'group';
  onPick: (name: string) => void;
  placeholder?: string;
}) {
  const [q, setQ] = useState('');
  const [items, setItems] = useState<Option[]>([]);
  const [open, setOpen] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const seq = useRef(0);

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );

  const change = (v: string) => {
    setQ(v);
    if (timer.current) clearTimeout(timer.current);
    const token = v.trim();
    if (!token) {
      setItems([]);
      setOpen(false);
      return;
    }
    timer.current = setTimeout(() => {
      const mine = ++seq.current;
      void api
        .contacts(id, token, kind)
        .then((r) => {
          if (mine !== seq.current) return; // discard stale responses
          setItems(r.items || []);
          setOpen(true);
        })
        .catch(() => {
          if (mine !== seq.current) return;
          setItems([]);
          setOpen(false);
        });
    }, 250);
  };

  return (
    <div className="contact-suggest">
      <input
        className="input"
        aria-label="搜索会话名"
        value={q}
        placeholder={placeholder}
        onChange={(e) => change(e.target.value)}
        onFocus={() => items.length && setOpen(true)}
      />
      {open && items.length > 0 && (
        <div className="contact-suggest-list" role="listbox">
          {items.map((it) => (
            <button
              type="button"
              role="option"
              aria-selected={false}
              key={`${it.chatType}:${it.name}`}
              className="contact-suggest-item"
              onClick={() => {
                onPick(it.name);
                setQ('');
                setItems([]);
                setOpen(false);
              }}
            >
              <span className="contact-suggest-kind">{it.chatType === 'group' ? '群' : '友'}</span>
              <span>{it.name}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
