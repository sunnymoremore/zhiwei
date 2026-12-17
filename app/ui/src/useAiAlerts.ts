// [1.8.0] AI failure alerts: subscribes to the backend SSE (event: ai-alert); on receipt shows a desktop notification + alert sound,
// so you know "auto-reply / link fetching failed repeatedly" even while away from the panel. Independent channel from unread notifications.
import { useEffect, useRef, useState } from 'react';
import { api } from './client';

export interface AiAlert {
  instanceId: string;
  instanceName: string;
  kind: 'reply' | 'link';
  reason: string;
  failures: number;
  at: number;
}

export interface AiAlertsState {
  supported: boolean;
  last: AiAlert | null;
  grant: () => Promise<void>;
  test: () => Promise<void>; // system admins: send a test alert to verify the pipeline
  dismiss: () => void;
}

export function useAiAlerts(): AiAlertsState {
  const [supported] = useState(() => typeof window !== 'undefined' && 'Notification' in window);
  const [perm, setPerm] = useState<NotificationPermission | 'unsupported'>(
    typeof window !== 'undefined' && 'Notification' in window ? Notification.permission : 'unsupported',
  );
  const [last, setLast] = useState<AiAlert | null>(null);
  const lastNotifRef = useRef<Notification | null>(null);

  useEffect(() => {
    let es: EventSource | null = null;
    let alive = true;
    // Delay subscription until the DOM is ready, avoiding contention with the first-screen load
    const timer = window.setTimeout(() => {
      if (!alive) return;
      es = new EventSource('/api/ai-alerts/events');
      es.addEventListener('ai-alert', (e) => {
        try {
          const d = JSON.parse((e as MessageEvent).data) as AiAlert;
          setLast(d);
          if (supported && Notification.permission === 'granted') {
            const title = d.kind === 'link' ? `${d.instanceName} 链接打开异常` : `${d.instanceName} AI 辅助回复异常`;
            try {
              lastNotifRef.current?.close();
              lastNotifRef.current = new Notification(title, {
                body: `连续失败 ${d.failures} 次：${d.reason}。点开面板查看设置 → AI 辅助。`,
                tag: 'zhiwei-ai-alert',
              } as NotificationOptions);
            } catch {
              /* ignore */
            }
          }
        } catch {
          /* ignore */
        }
      });
      es.onerror = () => {
        /* EventSource reconnects automatically */
      };
    }, 400);
    return () => {
      alive = false;
      window.clearTimeout(timer);
      es?.close();
      try {
        lastNotifRef.current?.close();
      } catch {
        /* ignore */
      }
    };
  }, [supported]);

  const grant = async () => {
    if (!supported) return;
    try {
      setPerm(await Notification.requestPermission());
    } catch {
      /* ignore */
    }
  };
  const test = async () => {
    try {
      await api.aiAlertTest();
    } catch {
      /* ignore */
    }
  };
  const dismiss = () => {
    setLast(null);
    try {
      lastNotifRef.current?.close();
    } catch {
      /* ignore */
    }
    lastNotifRef.current = null;
  };

  return { supported: supported && perm !== 'denied', last, grant, test, dismiss };
}
