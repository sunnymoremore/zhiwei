// Link prompt dialog (0.6.4): subscribes to /api/apps/:id/link-prompt/events; on link-found it prompts the user to decide
// whether to view it in Chromium. EventSource cannot send custom headers, so cookie auth is used (consistent with the existing unread SSE).
import { useCallback, useEffect, useRef, useState } from 'react';
import { api } from './client';

export interface LinkFound {
  instanceId: string;
  token: string;
  url: string;
  host: string;
  at: number;
}

export interface LinkPromptState {
  found: LinkFound | null;
  busy: boolean;
  confirm: () => Promise<void>;
  dismiss: () => void;
}

export function useLinkPrompt(
  id: string | undefined,
  notify: (msg: string, kind?: 'ok' | 'error') => void,
  onOpen?: (browserId: string) => void,
): LinkPromptState {
  const [found, setFound] = useState<LinkFound | null>(null);
  const [busy, setBusy] = useState(false);
  const notifyRef = useRef(notify);
  notifyRef.current = notify;

  useEffect(() => {
    if (!id) return;
    let es: EventSource | null = null;
    let alive = true;
    es = new EventSource(`/api/apps/${id}/link-prompt/events`);
    es.addEventListener('link-found', (e) => {
      try {
        const d = JSON.parse((e as MessageEvent).data) as LinkFound;
        if (alive) setFound(d);
      } catch {
        /* ignore */
      }
    });
    es.onerror = () => {
      /* EventSource reconnects automatically */
    };
    return () => {
      alive = false;
      es?.close();
      setFound(null);
    };
  }, [id]);

  const dismiss = useCallback(() => {
    const cur = found;
    setFound(null);
    if (cur && id) void api.linkPromptDismiss(id, cur.token).catch(() => undefined);
  }, [found, id]);

  const confirm = useCallback(async () => {
    const cur = found;
    if (!cur || !id || busy) return;
    setBusy(true);
    try {
      const r = await api.linkPromptConfirm(id, cur.token);
      if (r.ok) {
        // 自动把视图从微信切到刚打开链接的 Chromium 应用，让用户直接看到页面，而不是停在微信里手动切。
        const switched = !!r.browserId && !!onOpen;
        if (switched && r.browserId) onOpen(r.browserId);
        notifyRef.current(switched ? '已在浏览器应用打开该链接，已切到浏览器' : '已在浏览器应用打开该链接，请切到浏览器查看', 'ok');
        setFound(null);
      } else {
        notifyRef.current(r.error || '打开失败', 'error');
        setFound(null);
      }
    } catch (e: any) {
      notifyRef.current(e?.message || '打开失败', 'error');
      setFound(null);
    } finally {
      setBusy(false);
    }
  }, [found, id, busy, onOpen]);

  return { found, busy, confirm, dismiss };
}
